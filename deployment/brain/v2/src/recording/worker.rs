use super::*;
use std::sync::{
    Arc, Condvar, Mutex,
    mpsc::{Receiver, SyncSender, sync_channel},
};
use std::time::Instant;

#[derive(Default)]
struct Progress {
    pending: usize,
    queued: usize,
    dropped: HashMap<u64, u64>,
    errors: u64,
    timed_out: bool,
    interrupted: bool,
    stopped: bool,
}
#[derive(Default)]
struct Signals {
    state: Mutex<Progress>,
    changed: Condvar,
}
#[derive(Clone)]
struct Run {
    name: String,
    offset: i64,
    period: u64,
}
struct Clock {
    runs: HashMap<u64, Run>,
    segment: String,
    start: Instant,
}
impl Clock {
    fn ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn event(&self, bot: u64, key: &str, kind: &str, data: Value) -> Value {
        let run = &self.runs[&bot];
        json!({"run":run.name,"key":key,"kind":kind,"segment":self.segment,"wall":now(),"t_ms":run.offset.saturating_add(self.ms() as i64),"data":data})
    }
}
struct Sample {
    world: String,
    sequence: u64,
    seen: u64,
    sampled: Option<u64>,
    level: u64,
    state: Value,
}

pub struct Recorder {
    pub config: Value,
    pub(super) focus_mode: Option<String>,
    pub manifests: HashMap<u64, Value>,
    pub native: HashMap<u64, (String, u64)>,
    pub delivery: HashMap<u64, Value>,
    pub delivery_invalid: HashSet<u64>,
    pub horizons: HashMap<u64, Value>,
    samples: HashMap<u64, Sample>,
    signals: Arc<Signals>,
    clock: Arc<Clock>,
    tx: Option<SyncSender<(u64, Value)>>,
}
impl Recorder {
    pub fn new(config: &Value, manifests: &[Value]) -> Result<Self> {
        let config = configuration(config)?;
        let mut by_bot = HashMap::new();
        let mut names = HashSet::new();
        for raw in manifests {
            let m = manifest(raw)?;
            if !names.insert(m["run_id"].clone())
                || by_bot.insert(m["bot_id"].as_u64().unwrap(), m).is_some()
            {
                return Err("duplicate recording bot or run".into());
            }
        }
        if let Some(id) = config["focus_bot"].as_u64()
            && (by_bot.len() != 1 || !by_bot.contains_key(&id))
        {
            return Err("unexpected focused manifest".into());
        }
        let path = PathBuf::from(config["path"].as_str().unwrap());
        let store = RecordingStore::open(&path)?;
        let mut runs = HashMap::new();
        let mut starts = Vec::new();
        for raw in manifests {
            let bot = raw["bot_id"].as_u64().unwrap();
            let m = &by_bot[&bot];
            let (end, previous) = store.begin(m)?;
            let gap = previous
                .map(|p| ((now() - p) * 1000.) as i64)
                .map(|n| n.max(0));
            runs.insert(
                bot,
                Run {
                    name: m["run_id"].as_str().unwrap().to_owned(),
                    offset: end.saturating_add(gap.unwrap_or(0)),
                    period: m["sample_ms"].as_u64().unwrap(),
                },
            );
            starts.push((bot, gap));
        }
        let clock = Arc::new(Clock {
            runs,
            segment: uid(),
            start: Instant::now(),
        });
        let signals = Arc::new(Signals::default());
        let (tx, rx) = sync_channel(config["queue_size"].as_u64().unwrap() as usize);
        let max = config["max_bytes"].as_u64().unwrap();
        let mut recorder = Self {
            config,
            manifests: by_bot,
            native: HashMap::new(),
            delivery: HashMap::new(),
            delivery_invalid: HashSet::new(),
            horizons: HashMap::new(),
            samples: HashMap::new(),
            signals: signals.clone(),
            focus_mode: None,
            clock: clock.clone(),
            tx: Some(tx),
        };
        std::thread::Builder::new()
            .name("brain-recorder".into())
            .spawn(move || write_loop(store, path, max, rx, signals, clock))
            .map_err(err)?;
        for (bot, gap) in starts {
            recorder.emit(
                bot,
                "segment",
                json!({"phase":"started","recording_begins_midlife":true}),
                None,
            );
            if let Some(duration) = gap {
                recorder.emit(
                    bot,
                    "gap",
                    json!({"reason":"worker_restart","duration_ms":duration}),
                    None,
                );
            }
        }
        Ok(recorder)
    }

    pub fn emit(&mut self, bot: u64, kind: &str, data: Value, key: Option<&str>) -> bool {
        let Some(tx) = self.tx.as_ref() else {
            return false;
        };
        if !self.clock.runs.contains_key(&bot) || !kind_valid(kind) || !data.is_object() {
            return false;
        }
        let mut cleaned = if self.config["focus_bot"].is_null() {
            public_data(&data)
        } else {
            let mut event = focused_data(kind, &data);
            if kind == "sample" {
                event["mode"] = json!(self.focus_mode);
            }
            event
        };
        let kind = if self.horizons.contains_key(&bot)
            && matches!(kind, "sample" | "level" | "outcome")
        {
            cleaned = json!({"phase":format!("post_horizon_{kind}"),"data":cleaned,"temporal_attribution":if kind=="outcome"{"unknown"}else{"after_target"}});
            "lifecycle"
        } else {
            kind
        };
        if canonical(&cleaned).len() > 65536 {
            *self
                .signals
                .state
                .lock()
                .unwrap()
                .dropped
                .entry(bot)
                .or_default() += 1;
            return false;
        }
        let key = key
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(uid);
        let event = self.clock.event(bot, &key, kind, cleaned);
        let mut state = self.signals.state.lock().unwrap();
        if tx.try_send((bot, event)).is_err() {
            *state.dropped.entry(bot).or_default() += 1;
            return false;
        }
        state.pending += 1;
        state.queued += 1;
        true
    }
    pub fn health(&self) -> Value {
        let p = self.signals.state.lock().unwrap();
        json!({"queued":p.queued,"dropped":p.dropped.values().sum::<u64>(),"errors":p.errors,"closed":self.tx.is_none(),"shutdown_timed_out":p.timed_out,"shutdown_interrupted":p.interrupted})
    }
    pub fn failure(&self) -> Option<&'static str> {
        self.failure_with_native(|_| false)
    }
    pub fn failure_with_native(
        &self,
        only_transport_gap: impl Fn(&[Value]) -> bool,
    ) -> Option<&'static str> {
        let h = self.health();
        if h["errors"] != 0 || h["dropped"] != 0 {
            return Some("recorder_error");
        }
        let Some(path) = self.config["path"].as_str() else {
            return Some("recorder_error");
        };
        let Ok(reader) = ReplayReader::open(path) else {
            return Some("recorder_error");
        };
        let mut result = None;
        for run in self.clock.runs.values() {
            let Ok(meta) = reader.run(&run.name) else {
                return Some("recorder_error");
            };
            if meta["incomplete"] == true {
                // The native exception requires exactly one transport gap.
                // A second gap disqualifies it regardless of the rest of the run.
                let mut events = Vec::new();
                if reader.stream("SELECT id,event_key,segment,t_ms,wall,kind,data FROM replay_events WHERE run=? AND kind='gap' LIMIT 2", [&run.name], |gap|{events.push(gap);Ok(())}).is_err() {
                    return Some("recorder_error");
                };
                if !only_transport_gap(&events) {
                    return Some("recording_gap");
                }
                result = Some("native_transport_unconfirmed");
            }
        }
        result
    }
    pub fn flush(&self, timeout: Duration) -> Result<()> {
        let (p, _) = self
            .signals
            .changed
            .wait_timeout_while(self.signals.state.lock().unwrap(), timeout, |p| {
                p.pending != 0
            })
            .unwrap();
        if p.pending != 0 {
            return Err("recorder flush timed out".into());
        }
        Ok(())
    }
    /// Dropping the only sender seals admission. The writer drains accepted work
    /// even when the caller's total shutdown budget expires.
    pub fn close(&mut self, timeout: Duration) -> bool {
        if self.tx.is_none() {
            let p = self.signals.state.lock().unwrap();
            return p.stopped && !p.timed_out && !p.interrupted;
        }
        let start = Instant::now();
        for bot in self.clock.runs.keys().copied().collect::<Vec<_>>() {
            let errors = self.signals.state.lock().unwrap().errors;
            self.emit(
                bot,
                "segment",
                json!({"phase":"stopped","errors":errors}),
                None,
            );
        }
        let p = self.signals.state.lock().unwrap();
        drop(self.tx.take());
        let (mut p, _) = self
            .signals
            .changed
            .wait_timeout_while(p, timeout.saturating_sub(start.elapsed()), |p| !p.stopped)
            .unwrap();
        if !p.stopped {
            p.timed_out = true;
            p.errors += 1;
            return false;
        }
        !p.interrupted
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        if self.tx.is_some() {
            let mut state = self.signals.state.lock().unwrap();
            state.interrupted = true;
            state.errors += 1;
            drop(self.tx.take());
        }
    }
}

fn write_loop(
    store: RecordingStore,
    path: PathBuf,
    max: u64,
    rx: Receiver<(u64, Value)>,
    signals: Arc<Signals>,
    clock: Arc<Clock>,
) {
    let mut wal = path.as_os_str().to_owned();
    wal.push("-wal");
    for (bot, mut event) in rx {
        let lost = {
            let mut p = signals.state.lock().unwrap();
            p.queued -= 1;
            p.dropped.remove(&bot).unwrap_or(0)
        };
        let result =
            (|| -> Result<()> {
                if lost > 0 {
                    let mut gap = event.clone();
                    gap["key"] = json!(uid());
                    gap["kind"] = json!("gap");
                    gap["data"] = json!({"reason":"recorder_loss","count":lost});
                    store.append(&gap)?;
                }
                let size = fs::metadata(&path).map_err(err)?.len().saturating_add(
                    match fs::metadata(&wal) {
                        Ok(m) => m.len(),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
                        Err(e) => return Err(err(e)),
                    },
                );
                if size >= max && event["kind"] != "gap" {
                    event["key"] = json!(format!("storage_limit:{}", clock.segment));
                    event["kind"] = json!("gap");
                    event["data"] = json!({"reason":"storage_limit"});
                }
                store.append(&event)
            })();
        let mut p = signals.state.lock().unwrap();
        if result.is_err() {
            p.errors += 1;
            *p.dropped.entry(bot).or_default() += 1;
        }
        p.pending -= 1;
        if p.pending == 0 {
            signals.changed.notify_all();
        }
    }
    // Never hold the state lock across SQLite or filesystem calls.
    for &bot in clock.runs.keys() {
        let lost = signals
            .state
            .lock()
            .unwrap()
            .dropped
            .remove(&bot)
            .unwrap_or(0);
        if lost > 0
            && store
                .append(&clock.event(
                    bot,
                    &uid(),
                    "gap",
                    json!({"reason":"recorder_loss","count":lost}),
                ))
                .is_err()
        {
            signals.state.lock().unwrap().errors += 1;
        }
    }
    let reason = {
        let mut p = signals.state.lock().unwrap();
        if p.timed_out {
            "recorder_shutdown_timeout"
        } else if p.interrupted {
            "recorder_shutdown_interrupted"
        } else {
            p.stopped = true;
            signals.changed.notify_all();
            return;
        }
    };
    for &bot in clock.runs.keys() {
        if store
            .append(&clock.event(
                bot,
                &format!("shutdown-timeout:{}", clock.segment),
                "gap",
                json!({"reason":reason}),
            ))
            .is_err()
        {
            signals.state.lock().unwrap().errors += 1;
        }
    }
    let mut p = signals.state.lock().unwrap();
    p.stopped = true;
    signals.changed.notify_all();
}

// Focused live diagnostics never copy dialogue, memory, provider payloads,
// credentials, nearby players or whole snapshots into the replay queue.
fn focused_data(kind: &str, data: &Value) -> Value {
    fn fields(data: &Value, names: &[&str]) -> Value {
        let mut out = json!({});
        for &name in names {
            if let Some(v) = data.get(name)
                && (v.is_number()
                    || v.is_boolean()
                    || v.as_str().is_some_and(|s| {
                        s.len() <= 128
                            && s.bytes()
                                .all(|c| c.is_ascii_alphanumeric() || b":_-.".contains(&c))
                    }))
            {
                out[name] = v.clone();
            }
        }
        out
    }
    let mut out = fields(
        data,
        &[
            "world",
            "sequence",
            "captured_ms",
            "objective_generation",
            "phase",
            "mode",
            "decision_id",
            "action_id",
            "request_id",
            "source",
            "status",
            "reason",
            "candidate_id",
            "candidate",
            "proposed",
            "selected",
            "observation_sequence",
            "latest_sequence",
            "bot_id",
            "provider",
            "configuration_sha256",
            "from",
            "to",
            "xp",
            "missing",
            "elapsed_ms",
        ],
    );
    // Keep the typed inputs used by replay summaries, never raw provider
    // usage, operator notes or the identities of nearby creatures.
    if kind == "request" {
        for key in ["spent_nanousd", "reserved_nanousd"] {
            if let Some(amount) = data[key].as_i64().filter(|v| *v >= 0) {
                out[key] = json!(amount);
            }
        }
    }
    if kind == "lifecycle" && data["deaths"].is_u64() {
        out["deaths"] = data["deaths"].clone();
        if let Some(owned) = data["model_owned"].as_bool() {
            out["model_owned"] = json!(owned);
        }
    }
    if kind == "operator" {
        out["operation"] = fields(data, &["operation"])["operation"].clone();
        out["automatic"] = json!(data["automatic"] == true);
    }
    if kind == "outcome"
        && let Some(delta) = data["metrics"]["defeats_delta"].as_u64()
    {
        out["metrics"] = json!({"defeats_delta":delta});
    }
    if kind == "sample" {
        out["occupied"] = json!(data["nearby"].as_array().is_some_and(|v| !v.is_empty()));
        let bot = &data["bot"];
        out["bot"] = fields(
            bot,
            &[
                "id",
                "level",
                "xp",
                "alive",
                "health",
                "objective",
                "objective_running",
                "objective_defeats",
            ],
        );
        if let Some(pos) = bot["position"].as_array()
            && pos.len() == 3
            && pos.iter().all(Value::is_u64)
        {
            out["bot"]["position"] = bot["position"].clone();
        }
    }
    out
}

fn checkpoint(o: &Value) -> Value {
    let mut o = o.clone();
    if let Some(m) = o.as_object_mut() {
        m.remove("messages");
        m.remove("lease");
    }
    o
}

impl Recorder {
    pub fn admit_native(&mut self, a: &Value) -> Result<()> {
        let bot = a["bot_id"].as_u64().ok_or("invalid admission")?;
        let world = a["world"].as_str().ok_or("invalid admission")?;
        let baseline = a["begin_sequence"]
            .as_u64()
            .and_then(|n| n.checked_sub(1))
            .ok_or("invalid admission")?;
        if self.native.contains_key(&bot)
            || a["observation"]["bot"]["id"] != bot
            || a["observation"]["world"] != world
        {
            return Err("invalid or repeated native boundary".into());
        }
        let mut expected = public_data(a);
        expected["phase"] = json!("native_admitted");
        if !self.emit(bot, "lifecycle", expected.clone(), Some("native-admission")) {
            return Err("native admission recording failed".into());
        }
        self.observe(&a["observation"]);
        self.flush(Duration::from_secs(1))?;
        let r = ReplayReader::open(self.config["path"].as_str().ok_or("invalid path")?)?;
        let run = &self.clock.runs[&bot].name;
        let row =
            r.db.query_row(
                "SELECT data FROM replay_events WHERE run=? AND event_key='native-admission'",
                [run],
                |row| decode(row, 0),
            )
            .optional()
            .map_err(err)?;
        if self.failure().is_some() || row.as_ref() != Some(&expected) {
            return Err("native admission was not committed cleanly".into());
        }
        self.native.insert(bot, (world.to_owned(), baseline));
        Ok(())
    }
    pub fn freeze_horizon(&mut self, o: &Value) -> bool {
        let Some(bot) = o["bot"]["id"].as_u64() else {
            return false;
        };
        if let Some(old) = self.horizons.get(&bot) {
            return old == o;
        }
        if !self.emit(bot, "sample", checkpoint(o), Some("horizon-final-sample")) {
            return false;
        }
        self.horizons.insert(bot, o.clone());
        true
    }
    pub fn observe(&mut self, o: &Value) {
        let b = &o["bot"];
        let (Some(bot), Some(world), Some(sequence), Some(level)) = (
            b["id"].as_u64(),
            o["world"].as_str(),
            o["sequence"].as_u64(),
            b["level"].as_u64(),
        ) else {
            return;
        };
        let Some(run) = self.clock.runs.get(&bot) else {
            return;
        };
        let period = run.period;
        let seen = self.clock.ms();
        let state = json!([
            b["position"][2],
            b["alive"],
            o["objective_generation"],
            b["objective"]
        ]);
        let mut critical = true;
        let mut sampled = None;
        if let Some(prev) = self.samples.remove(&bot) {
            if world == prev.world && sequence <= prev.sequence {
                self.samples.insert(bot, prev);
                return;
            }
            if world != prev.world {
                self.emit(
                    bot,
                    "gap",
                    json!({"reason":"engine_generation_changed","world":world}),
                    None,
                );
            } else if sequence - prev.sequence > 1 {
                self.emit(bot,"lifecycle",json!({"phase":"observation_sequence_jump","jump":sequence-prev.sequence-1,"note":"Native validation also advances this counter; this is not proof of packet loss."}),None);
            }
            if seen - prev.seen > 5000 {
                self.emit(
                    bot,
                    "gap",
                    json!({"reason":"observation_timeout","duration_ms":seen-prev.seen}),
                    None,
                );
            }
            if level > prev.level {
                self.emit(
                    bot,
                    "level",
                    json!({"from":prev.level,"to":level,"xp":b["xp"]}),
                    None,
                );
            }
            critical = prev.state != state || prev.level != level;
            sampled = prev.sampled;
        }
        if (critical || sampled.is_none_or(|last| seen - last >= period))
            && self.emit(
                bot,
                "sample",
                checkpoint(o),
                Some(&format!("sample:{world}:{sequence}")),
            )
        {
            sampled = Some(seen);
        }
        self.samples.insert(
            bot,
            Sample {
                world: world.to_owned(),
                sequence,
                seen,
                sampled,
                level,
                state,
            },
        );
    }
    pub fn native_event(&mut self, bot: u64, world: &str, sequence: u64, mut data: Value) {
        if !self.clock.runs.contains_key(&bot) || !data.is_object() {
            return;
        }
        if let Some((w, prev)) = self.native.get(&bot)
            && w == world
        {
            if sequence <= *prev {
                return;
            }
            if sequence - prev > 1 {
                self.emit(
                    bot,
                    "gap",
                    json!({"reason":"native_telemetry_loss","missing":sequence-prev-1}),
                    None,
                );
            }
        }
        self.native.insert(bot, (world.to_owned(), sequence));
        data["world"] = json!(world);
        if let Some(cutoff) = self.horizons.get(&bot)
            && (cutoff["world"] != world
                || !matches!((data["captured_ms"].as_u64(),cutoff["captured_ms"].as_u64()),(Some(t),Some(end)) if t<=end))
        {
            data = json!({"phase":"post_horizon_telemetry","data":data});
        }
        self.emit(
            bot,
            "lifecycle",
            data,
            Some(&format!("native:{world}:{bot}:{sequence}")),
        );
    }
    pub fn native_delivery(&mut self, s: &Value) {
        let Some(bot) = s["bot_id"]
            .as_u64()
            .filter(|id| self.clock.runs.contains_key(id))
        else {
            return;
        };
        let Some(world) = s["world"].as_str() else {
            self.native_delivery_error(bot, "schema");
            return;
        };
        let fields = [
            "captured_ms",
            "issued_sequence",
            "accepted_sequence",
            "overflow_frames",
            "discarded_frames",
        ];
        if fields.iter().any(|k| !s[k].is_u64()) {
            self.native_delivery_error(bot, "schema");
            return;
        }
        let prev = self
            .delivery
            .insert(bot, s.clone())
            .filter(|old| old["world"] == world);
        let old = |k: &str| {
            prev.as_ref()
                .and_then(|p| p[k].as_u64())
                .unwrap_or_default()
        };
        if fields.iter().any(|k| s[k].as_u64().unwrap() < old(k)) {
            self.native_delivery_error(bot, "counter_regression");
        }
        let overflow = s["overflow_frames"]
            .as_u64()
            .unwrap()
            .saturating_sub(old("overflow_frames"));
        let discarded = s["discarded_frames"]
            .as_u64()
            .unwrap()
            .saturating_sub(old("discarded_frames"));
        if overflow > 0 || discarded > 0 {
            let key = format!(
                "native-delivery-loss:{world}:{bot}:{}:{}",
                s["overflow_frames"], s["discarded_frames"]
            );
            self.emit(bot,"gap",json!({"reason":"native_telemetry_delivery_loss","world":world,"overflow_frames":overflow,"discarded_frames":discarded}),Some(&key));
        }
        let mut payload = s.clone();
        payload.as_object_mut().unwrap().retain(|k, v| {
            !(matches!(k.as_str(), "version" | "type" | "bot_id")
                || matches!(k.as_str(), "fault" | "fence_nonce") && v == "")
        });
        payload["phase"] = json!("native_telemetry_status");
        self.emit(bot, "lifecycle", payload, None);
    }
    pub fn native_delivery_error(&mut self, bot: u64, reason: &str) {
        self.delivery_invalid.insert(bot);
        self.emit(
            bot,
            "lifecycle",
            json!({"phase":"native_telemetry_status_invalid","reason":reason}),
            None,
        );
    }
}
