use super::*;
use rusqlite::{Statement, TransactionBehavior};
const BRAIN_SECONDS: i64 = 4 * 3600;
const MAP_SECONDS: i64 = 24 * 3600;
const MAX_POINTS: usize = 360;
const MAX_TRACKS: usize = 256;

pub(super) struct History {
    db: Connection,
    last_map: i64,
    next_prune: i64,
}

impl History {
    pub fn open(path: &Path, config: &MonitorConfig) -> Fallible<Self> {
        let path = snapshot::destination(path)?;
        for source in std::iter::once(&config.state).chain(config.ledger.as_ref()) {
            if snapshot::same(&path, source)
                || snapshot::destination(source).is_ok_and(|s| s == path)
            {
                return Err("history must differ from state and ledger".into());
            }
        }
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(Duration::from_millis(250))?;
        db.execute_batch("PRAGMA synchronous=NORMAL;")?;
        let id: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if (id, version) != (0x43414E4D, 1) {
            if id != 0
                || version != 0
                || db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master)", [], |r| {
                    r.get::<_, bool>(0)
                })?
            {
                return Err("unrelated history database".into());
            }
            db.execute_batch(
                "PRAGMA journal_mode=WAL;
                 BEGIN IMMEDIATE;
                 PRAGMA application_id=0x43414E4D;
                 PRAGMA user_version=1;
                 CREATE TABLE points(
                     source TEXT NOT NULL, bot TEXT NOT NULL, slot INTEGER NOT NULL,
                     at REAL NOT NULL, x INTEGER NOT NULL, y INTEGER NOT NULL, z INTEGER NOT NULL,
                     xp INTEGER, health INTEGER, objective TEXT, defeats INTEGER,
                     PRIMARY KEY(source,bot,slot)
                 ) WITHOUT ROWID;
                 CREATE INDEX points_expiration ON points(source,slot);
                 COMMIT;",
            )?;
        }
        Ok(Self {
            db,
            last_map: 0,
            next_prune: 0,
        })
    }

    fn capture(&mut self, bots: &[Value], frame: Option<&Frame>, at: f64) -> Fallible<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut q = tx.prepare("INSERT OR IGNORE INTO points VALUES (?,?,?,?,?,?,?,?,?,?,?)")?;
        for bot in fresh(bots).take(MAX_TRACKS) {
            insert(
                &mut q,
                "brain",
                &bot["id"].to_string(),
                10,
                bot["last_observation"].as_f64().unwrap(),
                bot,
            )?;
        }
        let mut latest = self.last_map;
        if let Some(f) =
            frame.filter(|v| current(Some(v.at), at, 120.) && v.at as i64 / 60 > self.last_map)
        {
            latest = f.at as i64 / 60;
            for (key, item) in &f.bots {
                insert(&mut q, "map", key, 60, f.at, item)?;
            }
        }
        drop(q);
        let prune = at as i64 >= self.next_prune;
        if prune {
            for (source, expire) in [
                ("brain", (at as i64 - BRAIN_SECONDS) / 10),
                ("map", (at as i64 - MAP_SECONDS) / 60),
            ] {
                tx.execute(
                    "DELETE FROM points WHERE source=? AND slot<?",
                    params![source, expire],
                )?;
            }
        }
        tx.commit()?;
        self.last_map = latest;
        if prune {
            self.next_prune = at as i64 + 300
        }
        Ok(())
    }

    fn points(&self, source: &str, bot: &str, at: f64) -> Fallible<Vec<Value>> {
        let (retention, interval) = if source == "brain" {
            (BRAIN_SECONDS, 10)
        } else {
            (MAP_SECONDS, 60)
        };
        let start = at - retention as f64;
        let mut q = self.db.prepare(
            "SELECT at,x,y,z,xp,health,objective,defeats FROM points
             WHERE source=? AND bot=? AND slot>=? AND at>=? AND at<=? ORDER BY slot LIMIT ?",
        )?;
        let rows = q.query_map(
            params![
                source,
                bot,
                start as i64 / interval,
                start,
                at + 1.,
                retention / interval + 1
            ],
            |r| {
                Ok(json!({
                    "at": r.get::<_, f64>(0)?,
                    "position": [r.get::<_, u16>(1)?, r.get::<_, u16>(2)?, r.get::<_, u8>(3)?],
                    "xp": r.get::<_, Option<i64>>(4)?,
                    "health": r.get::<_, Option<i64>>(5)?,
                    "objective": r.get::<_, Option<String>>(6)?,
                    "defeats": r.get::<_, Option<i64>>(7)?
                }))
            },
        )?;
        Ok(rows
            .collect::<rusqlite::Result<Vec<_>>>()?
            .iter()
            .filter_map(|v| point(v, "at"))
            .collect())
    }
}

fn insert(
    q: &mut Statement,
    source: &str,
    key: &str,
    interval: i64,
    at: f64,
    bot: &Value,
) -> Fallible<()> {
    let [x, y, z] = position(&bot["position"]).ok_or("invalid point")?;
    q.execute(params![
        source,
        key,
        at as i64 / interval,
        at,
        x,
        y,
        z,
        number(&bot["xp"]),
        number(&bot["health"]),
        code(&bot["objective"]),
        number(&bot["defeats"])
    ])?;
    Ok(())
}

fn fresh(bots: &[Value]) -> impl Iterator<Item = &Value> {
    bots.iter()
        .filter(|v| v["fresh"] == true && !v["position"].is_null())
}

fn point(v: &Value, time: &str) -> Option<Value> {
    let mut p = json!({
        "at": timestamp(&v[time])?,
        "position": position(&v["position"])?,
        "xp": number(&v["xp"]),
        "health": int(&v["health"], 0, 100),
        "objective": code(&v["objective"])
    });
    if time == "at" {
        p["defeats"] = json!(number(&v["defeats"]));
    }
    Some(p)
}

pub(super) struct Tracks {
    history: Option<History>,
    available: bool,
    tracks: HashMap<i64, VecDeque<Value>>,
    lru: VecDeque<i64>,
}

impl Tracks {
    pub fn new(history: Option<History>) -> Self {
        Self {
            available: history.is_some(),
            history,
            tracks: HashMap::new(),
            lru: VecDeque::new(),
        }
    }

    pub fn capture(&mut self, bots: &[Value], frame: Option<&Frame>, at: f64) -> Value {
        for bot in fresh(bots) {
            let id = bot["id"].as_i64().unwrap();
            let stamp = bot["last_observation"].as_f64().unwrap();
            if self
                .tracks
                .get(&id)
                .and_then(|q| q.back())
                .is_some_and(|p| stamp - p["at"].as_f64().unwrap() < 4.)
            {
                continue;
            }
            self.lru.retain(|&v| v != id);
            self.lru.push_back(id);
            if self.lru.len() > MAX_TRACKS
                && let Some(key) = self.lru.pop_front()
            {
                self.tracks.remove(&key);
            }
            let q = self.tracks.entry(id).or_default();
            if q.len() >= MAX_POINTS {
                q.pop_front();
            }
            let mut p = point(bot, "last_observation").unwrap();
            p["defeats"] = bot["defeats"].clone();
            q.push_back(p);
        }
        if let Some(history) = self.history.as_mut() {
            self.available = history.capture(bots, frame, at).is_ok();
        }
        let enabled = self.history.is_some();
        json!({
            "brain_track_bots": self.tracks.values().filter(|q|q.len()>1).count(),
            "history_enabled": enabled,
            "history_available": self.available,
            "brain_history_seconds": enabled.then_some(BRAIN_SECONDS),
            "world_map_history_seconds": enabled.then_some(MAP_SECONDS)
        })
    }

    fn stored(&mut self, source: &str, key: &str, at: f64) -> Vec<Value> {
        let Some(h) = self.history.as_ref() else {
            return vec![];
        };
        h.points(source, key, at).unwrap_or_else(|_| {
            self.available = false;
            vec![]
        })
    }
}

impl Analytics {
    pub fn trajectory(&self, bot: &str, samples: &[Value]) -> Result<Value, String> {
        self.track(bot, samples).map_err(|e| e.to_string())
    }

    fn track(&self, bot: &str, samples: &[Value]) -> Fallible<Value> {
        let (source, key) = bot.split_once(':').ok_or("invalid bot")?;
        let id = match source {
            "brain" => Some(guid(key).ok_or("invalid brain bot")?),
            "world" if printable(key) => None,
            _ => return Err("invalid analytics bot key".into()),
        };
        let at = now();
        let mut telemetry = Value::Null;
        let mut tasks = Value::Null;
        if id.is_some() {
            let db = read_db(&self.config.state)?;
            if let Some(raw) = db
                .query_row(
                    "SELECT data FROM records WHERE kind='status' AND key=?",
                    [key],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
            {
                telemetry = serde_json::from_str(&raw)?;
            }
            tasks = episodes(&db, at - 86400., at, id)?;
        }
        let label = if id.is_some() {
            name(&telemetry["name"])
        } else {
            Some(key)
        }
        .map(str::to_lowercase);
        let mut points: Vec<_> = samples
            .iter()
            .skip(samples.len().saturating_sub(MAX_POINTS))
            .filter_map(|v| point(v, "at"))
            .collect();
        points.sort_by(|a, b| time(a).total_cmp(&time(b)));
        let mut provenance = if points.is_empty() {
            "unavailable"
        } else {
            "brain_samples"
        };
        let mut stored = vec![];
        {
            let mut tracks = self.tracks.lock().map_err(|_| "tracks unavailable")?;
            if let Some(id) = id {
                if let Some(q) = tracks.tracks.get(&id)
                    && points.len() < 2
                    && q.len() > points.len()
                {
                    points = q.iter().cloned().collect();
                    provenance = "brain_poll";
                }
                stored = tracks.stored("brain", key, at);
                if !stored.is_empty() && points.is_empty() {
                    provenance = "brain_poll";
                }
            }
            if stored.is_empty()
                && points.is_empty()
                && let Some(label) = &label
            {
                stored = tracks.stored("map", label, at);
                if !stored.is_empty() {
                    provenance = "world_map_samples";
                }
            }
        }
        let persistent = !stored.is_empty();
        if let Some(last) = stored.last() {
            let t = time(last);
            stored.extend(points.into_iter().filter(|p| time(p) > t));
            points = stored;
        }
        if points.is_empty() {
            if let Some(label) = &label {
                self.feeds()?;
                let feeds = self.feeds.lock().map_err(|_| "feeds unavailable")?;
                for frame in &feeds.frames {
                    if let Some(item) = frame.bots.get(label) {
                        points.push(json!({
                            "at": frame.at,
                            "position": item["position"],
                            "xp": null,
                            "health": null,
                            "objective": null
                        }));
                        provenance = "world_map_samples";
                    }
                }
            }
            if points.is_empty()
                && let Some(p) = point(&telemetry, "last_observation")
            {
                points.push(p);
                provenance = "brain_last";
            }
        }
        let gap = if provenance == "world_map_samples" {
            120.
        } else {
            20.
        };
        for i in 1..points.len() {
            let a = position(&points[i - 1]["position"]).ok_or("invalid history point")?;
            let b = position(&points[i]["position"]).ok_or("invalid history point")?;
            let split = a[2] != b[2]
                || time(&points[i]) - time(&points[i - 1]) > gap
                || a[0].abs_diff(b[0]).max(a[1].abs_diff(b[1])) > 80;
            points[i]["break_before"] = json!(split);
        }
        let storage = if persistent {
            "monitor_history"
        } else {
            match points.len() {
                0 => "unavailable",
                1 => "single_observation",
                _ => "memory",
            }
        };
        Ok(json!({
            "bot": bot,
            "source": provenance,
            "storage": storage,
            "points": points,
            "sampled_at": at,
            "episodes": tasks
        }))
    }
}

fn time(p: &Value) -> f64 {
    p["at"].as_f64().unwrap()
}
