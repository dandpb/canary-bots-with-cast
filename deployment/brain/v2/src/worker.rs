//! The worker owns game state and the Unix socket on one thread. Model threads
//! return proposals over a channel and cannot send packets or own authority.
mod control;
mod conversation;
mod decisions;
mod facts;
mod lifecycle;
mod model;
mod native_run;
mod state;
mod survival;
use crate::{
    native::{NativeHost, Stops, SupervisedNative},
    operator::OperatorRequest,
    recording::Recorder,
    session::{Result, get, put},
    supervision::Supervisor,
    *,
};
use model::Job;
use rand::{Rng, SeedableRng, rngs::StdRng};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        net::UnixDatagram,
    },
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime},
};
use uuid::Uuid;

fn wall() -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
fn id() -> String {
    Uuid::new_v4().simple().to_string()
}
fn number(v: &Value) -> u64 {
    v.as_u64().unwrap_or_default()
}
fn bot(o: &Value) -> u64 {
    number(&o["bot"]["id"])
}
fn leader(o: &Value) -> u64 {
    number(&o["party"]["leader_id"])
}
fn authorized(o: &Value, m: &Value) -> bool {
    if o["party"].is_null() {
        o["autonomous"] == true
    } else {
        leader(o) == number(&m["player_id"])
    }
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn list(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn path(v: &Value) -> Result<&Path> {
    Ok(Path::new(v.as_str().ok_or("missing path")?))
}
fn records(db: &Connection, kind: &str, limit: i64) -> Result<Vec<(String, Value)>> {
    let mut q =
        db.prepare_cached("SELECT key,data FROM records WHERE kind=? ORDER BY rowid DESC LIMIT ?")?;
    let mut rows = q.query(rusqlite::params![kind, limit])?;
    let mut result = vec![];
    while let Some(row) = rows.next()? {
        result.push((
            row.get(0)?,
            serde_json::from_str(&row.get::<_, String>(1)?)?,
        ));
    }
    Ok(result)
}
fn remove(db: &Connection, kind: &str, key: &str) -> Result<()> {
    db.execute("DELETE FROM records WHERE kind=? AND key=?", [kind, key])?;
    Ok(())
}

struct Endpoint {
    sock: UnixDatagram,
    peer: PathBuf,
    local: PathBuf,
    inode: u64,
    _lock: File,
}
impl Endpoint {
    fn bind(directory: &Path) -> Result<Self> {
        if !directory.is_absolute() {
            return Err("absolute path required".into());
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(directory)?;
        let dir = directory.symlink_metadata()?;
        if !dir.is_dir() || dir.permissions().mode() & 0o002 != 0 {
            return Err("unsafe socket directory".into());
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(directory.join("worker.lock"))?;
        if !lock.metadata()?.is_file() {
            return Err("invalid lock".into());
        }
        lock.try_lock()?;
        let local = directory.join("worker.sock");
        if let Ok(meta) = local.symlink_metadata() {
            if !meta.file_type().is_socket() {
                return Err("invalid endpoint".into());
            }
            fs::remove_file(&local)?;
        }
        let sock = UnixDatagram::bind(&local)?;
        let inode = local.symlink_metadata()?.ino();
        let endpoint = Self {
            sock,
            local,
            inode,
            peer: directory.join("server.sock"),
            _lock: lock,
        };
        endpoint.sock.set_nonblocking(true)?;
        Ok(endpoint)
    }
    fn send(&self, v: &Value) -> bool {
        serde_json::to_vec(v)
            .is_ok_and(|b| b.len() <= MAX_PACKET && self.sock.send_to(&b, &self.peer).is_ok())
    }
}
impl Drop for Endpoint {
    fn drop(&mut self) {
        if self
            .local
            .symlink_metadata()
            .is_ok_and(|m| m.ino() == self.inode && m.file_type().is_socket())
        {
            let _ = fs::remove_file(&self.local);
        }
    }
}

// A single fresh observation after a confirmed voyage may choose a hunt
// locally. Live is keyed by bot and discarded on eviction or world switch.
struct Arrival {
    world: String,
    town: u32,
    generation: u64,
    expires: f64,
}

struct Live {
    pressure: survival::Pressure,
    arrival: Option<Arrival>,
    snapshot: Value,
    seen: f64,
    awake: bool,
    order: Value,
    decision: Option<(Value, f64)>,
}
struct Worker {
    cfg: Value,
    db: Connection,
    endpoint: Endpoint,
    roster: HashSet<u64>,
    max_bots: usize,
    live: HashMap<u64, Live>,
    world: String,
    messages: VecDeque<String>,
    offset: f64,
    next_model: f64,
    rng: StdRng,
    tasks: HashMap<(u64, &'static str), model::Ticket>,
    models: model::Pool,
    recorder: Option<Recorder>,
    traces: tracing::Tracer,
    stops: Stops,
    closed: bool,
    bridge: bool,
    operator: Option<mpsc::Receiver<OperatorRequest>>,
}
impl Worker {
    fn active(&self) -> bool {
        self.cfg["mode"] == "active"
    }
    fn frozen(&self) -> bool {
        self.cfg["memory_mode"] == "frozen"
    }
    fn combined(&self) -> bool {
        self.cfg["brain_policy"] == "combined"
    }
    fn supervised(&self) -> bool {
        self.cfg["benchmark_supervision"] == true
    }
    fn supervisor(&self) -> Supervisor<'_> {
        Supervisor {
            db: &self.db,
            at: wall(),
            active: self.active(),
            frozen: self.frozen(),
        }
    }
    fn draw(&mut self) -> learning::Draw {
        learning::Draw {
            explore: self.rng.random(),
            pick: self.rng.random(),
        }
    }
    fn epsilon(&self) -> f64 {
        self.cfg["exploration"].as_f64().unwrap_or(0.15)
    }
    fn game_now(&self) -> f64 {
        mono() * 1000. + self.offset
    }
    fn emit(&mut self, b: u64, kind: &str, data: Value, key: Option<&str>) {
        if self.supervised() && kind == "decision" {
            self.stops.decision(&data, mono())
        }
        if let Some(r) = &mut self.recorder {
            r.emit(b, kind, data, key);
        }
    }
    fn forget(&mut self, b: u64) -> Result<()> {
        self.live.remove(&b);
        self.tasks.retain(|(bot, _), _| *bot != b);
        self.supervisor().forget_bot(b)
    }
    fn switch(&mut self, world: &str) -> Result<()> {
        if world == self.world {
            return Ok(());
        }
        self.live.clear();
        self.messages.clear();
        self.tasks.clear();
        self.offset = f64::NEG_INFINITY;
        supervision::reset_live(&self.db)?;
        self.world = world.into();
        self.heartbeat();
        for (action, p) in records(&self.db, "pending", 1000)? {
            let intent = &p["intent"];
            if intent["world"] != world {
                self.outcome(json!({"version":1,"type":"outcome","world":intent["world"],"action_id":action,"bot_id":intent["bot_id"],"status":"cancelled","reason":"engine_changed","metrics":{}}))?;
            }
        }
        Ok(())
    }
    fn heartbeat(&self) {
        if !self.world.is_empty() {
            self.endpoint
                .send(&json!({"version":1,"type":"heartbeat","world":self.world,"travel_v1":true}));
        }
    }
    fn packet(&mut self, p: Value) -> Result<()> {
        match text(&p["type"]) {
            "hello" if p["version"] == 1 && identifier(text(&p["world"])) => {
                let caps = &p["capabilities"];
                if self.supervised()
                    || list(&self.cfg["recording"]["manifests"])
                        .iter()
                        .any(|m| !m["experiment"].is_null())
                {
                    self.bridge = caps["lifecycle_telemetry"] == 1
                        && caps["keep_awake"] == true
                        && (!self.supervised() || caps["telemetry_delivery"] == 1);
                    put(
                        &self.db,
                        "bridge",
                        "benchmark",
                        &json!({"ready":self.bridge}),
                    )?;
                }
                self.switch(text(&p["world"]))
            }
            "outcome" => {
                let parsed: session::Outcome = serde_json::from_value(p)?;
                let p = serde_json::to_value(parsed)?;
                if p["version"] != 1
                    || !matches!(
                        text(&p["status"]),
                        "accepted"
                            | "running"
                            | "completed"
                            | "failed"
                            | "rejected"
                            | "expired"
                            | "cancelled"
                    )
                {
                    return Err("bad status".into());
                }
                self.emit(
                    number(&p["bot_id"]),
                    "outcome",
                    p.clone(),
                    Some(&format!(
                        "outcome:{}:{}:{}",
                        text(&p["world"]),
                        text(&p["action_id"]),
                        text(&p["status"])
                    )),
                );
                if !self.closed {
                    self.outcome(p)?
                }
                Ok(())
            }
            "telemetry" | "telemetry_status" => self.telemetry(p),
            "observation" if self.bridge => {
                let o: Observation = serde_json::from_value(p)?;
                if !o.valid() {
                    return Err("invalid observation".into());
                }
                self.observe(serde_json::to_value(&o)?)
            }
            _ => Ok(()),
        }
    }
    fn observe(&mut self, o: Value) -> Result<()> {
        let b = bot(&o);
        let fixed = self.roster.contains(&b);
        let party = self.cfg["dynamic_human_party"] == true && leader(&o) > 0;
        let awake = self.cfg["awake_autonomy"] == true
            && !fixed
            && o["autonomous"] == true
            && o["party"].is_null()
            && o["bot"]["alive"] == true;
        if !(fixed || party || awake) {
            return self.forget(b);
        }
        self.switch(text(&o["world"]))?;
        let now = mono();
        let captured = number(&o["captured_ms"]);
        if let Some(l) = self.live.get(&b) {
            if captured < number(&l.snapshot["captured_ms"])
                || (self.supervised() && number(&o["sequence"]) <= number(&l.snapshot["sequence"]))
            {
                return Ok(());
            }
            if l.awake != awake {
                self.forget(b)?
            }
        }
        if !self.live.contains_key(&b) {
            self.evict(now)?;
            if self.live.len() >= self.max_bots
                || (awake
                    && self.live.values().filter(|l| l.awake).count()
                        >= number(&self.cfg["max_awake_bots"]) as usize)
            {
                return Ok(());
            }
        }
        self.offset = self.offset.max(captured as f64 - now * 1000.);
        let live = self.live.entry(b).or_insert_with(|| Live {
            snapshot: Value::Null,
            seen: now,
            awake,
            order: Value::Null,
            decision: None,
            arrival: None,
            pressure: survival::Pressure::default(),
        });
        let arrival = live.arrival.take();
        if o["bot"]["alive"] != true
            || o["autonomous"] != true
            || ["lease", "objective_generation"]
                .iter()
                .any(|k| live.snapshot[*k] != o[*k])
            || live.snapshot["bot"]["position"][2] != o["bot"]["position"][2]
        {
            live.pressure = survival::Pressure::default();
        }
        live.seen = now;
        live.snapshot = o.clone();
        if self.supervised() {
            self.stops.observe(&o, now)
        }
        if get::<Value>(&self.db, "run_clock", "start")?.is_none() {
            put(
                &self.db,
                "run_clock",
                "start",
                &json!({"monotonic":now,"wall":wall()}),
            )?;
        }
        if let Some(r) = &mut self.recorder {
            r.observe(&o);
        }
        let mut status = json!({});
        for k in [
            "name",
            "level",
            "state",
            "objective",
            "position",
            "potions",
            "xp",
            "objective_defeats",
            "health",
        ] {
            status[k] = o["bot"][k].clone();
        }
        for k in ["party", "autonomous", "sequence", "nearby"] {
            status[k] = o[k].clone();
        }
        status["mode"] = self.cfg["mode"].clone();
        status["last_observation"] = json!(wall());
        status["leader"] = o["party"]["leader_id"].clone();
        status["learning"] = json!(self.cfg["learning"] == true || o["autonomous"] == true);
        status["eligible"] = json!(
            list(&o["actions"])
                .iter()
                .map(|a| &a["id"])
                .collect::<Vec<_>>()
        );
        put(&self.db, "status", &b.to_string(), &status)?;
        if self.cfg["provider"] == "native" || self.closed {
            return Ok(());
        }
        let draw = self.draw();
        if let Some(req) = self.supervisor().observe_with(&o, self.epsilon(), draw)? {
            self.intervene(req)?;
            self.emit(
                b,
                "operator",
                json!({"operation":"recover","automatic":true}),
                None,
            );
        }
        if self.supervisor().managed(b)? && o["autonomous"] == true && o["party"].is_null() {
            self.live.get_mut(&b).ok_or("missing live bot")?.pressure =
                survival::Pressure::default();
            return Ok(());
        }
        self.schedule(o, awake, arrival)
    }
    fn evict(&mut self, now: f64) -> Result<()> {
        let expired = self
            .live
            .iter()
            .filter(|(b, l)| {
                !self.roster.contains(b) && now - l.seen > if l.awake { 4. } else { 10. }
            })
            .map(|(b, _)| *b)
            .collect::<Vec<_>>();
        for b in expired {
            self.forget(b)?
        }
        Ok(())
    }
}
pub fn run(config: Value, stop: Arc<AtomicBool>) -> std::result::Result<(), String> {
    let cfg = runtime_config::validate(config)?;
    lifecycle::serve(cfg, stop).map_err(|_| "worker failed".to_owned())
}
