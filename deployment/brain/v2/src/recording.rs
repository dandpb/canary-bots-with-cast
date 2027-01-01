//! Worker recording and offline playback. One read-only WAL snapshot per reader.
use regex::Regex;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
    time::{Duration, SystemTime},
};
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn now() -> f64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}
fn uid() -> String {
    Uuid::new_v4().simple().to_string()
}
mod sample;
pub(crate) use sample::{RecordedBot, focus_id, sample};

fn kind_valid(kind: &str) -> bool {
    matches!(
        kind,
        "sample"
            | "decision"
            | "proposal"
            | "intent"
            | "outcome"
            | "request"
            | "operator"
            | "lifecycle"
            | "gap"
            | "segment"
            | "level"
            | "configuration"
    )
}
fn terminal(status: &str) -> bool {
    matches!(
        status,
        "completed" | "failed" | "budget_stop" | "interrupted"
    )
}

/// Match json.dumps(sort_keys=True, separators=(",", ":"), ensure_ascii=True).
pub fn canonical(value: &Value) -> String {
    fn encode(v: &Value, out: &mut String) {
        use std::fmt::Write;
        match v {
            Value::Object(map) => {
                out.push('{');
                let mut keys: Vec<_> = map.keys().collect();
                keys.sort_unstable();
                for (i, k) in keys.into_iter().enumerate() {
                    if i != 0 {
                        out.push(',');
                    }
                    encode(&Value::String(k.clone()), out);
                    out.push(':');
                    encode(&map[k], out);
                }
                out.push('}');
            }
            Value::Array(values) => {
                out.push('[');
                for (i, x) in values.iter().enumerate() {
                    if i != 0 {
                        out.push(',');
                    }
                    encode(x, out);
                }
                out.push(']');
            }
            Value::String(_) => {
                for u in v.to_string().encode_utf16() {
                    if u < 127 {
                        out.push(u as u8 as char);
                    } else {
                        write!(out, "\\u{u:04x}").unwrap();
                    }
                }
            }
            Value::Number(n) if n.is_f64() => {
                // serde_json uses shortest, ties-to-even formatting. Debug
                // rounds some halfway cases differently from Python. Python
                // also switches to scientific notation one decade earlier.
                let repr = n.to_string();
                let positive = repr.trim_start_matches('-');
                if let Some(sig) = positive
                    .strip_prefix("0.0000")
                    .filter(|s| !s.is_empty() && !s.starts_with('0'))
                {
                    if repr.starts_with('-') {
                        out.push('-');
                    }
                    out.push_str(&sig[..1]);
                    if sig.len() > 1 {
                        out.push('.');
                        out.push_str(&sig[1..]);
                    }
                    out.push_str("e-05");
                    return;
                }
                if let Some((base, exp)) = repr.split_once('e') {
                    write!(out, "{base}e{:+03}", exp.parse::<i32>().unwrap()).unwrap();
                } else {
                    out.push_str(&repr);
                }
            }
            _ => out.push_str(&v.to_string()),
        }
    }
    let mut out = String::new();
    encode(value, &mut out);
    out
}
pub fn digest(value: &Value) -> String {
    format!("{:x}", Sha256::digest(canonical(value)))
}
pub fn public_data(value: &Value) -> Value {
    static SECRET: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?:sk-|lzl_)[A-Za-z0-9_.-]+|Bearer\s+\S+").unwrap());
    match value {
        Value::Object(obj) => Value::Object(
            obj.iter()
                .filter(|(k, _)| {
                    !matches!(
                        k.to_ascii_lowercase().as_str(),
                        "secret"
                            | "credential"
                            | "authorization"
                            | "api_key"
                            | "token"
                            | "lease"
                            | "credential_file"
                            | "master_key"
                            | "gateway_key"
                    )
                })
                .map(|(k, v)| (k.clone(), public_data(v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.iter().map(public_data).collect()),
        Value::String(s) => Value::String(SECRET.replace_all(s, "[redacted]").into_owned()),
        _ => value.clone(),
    }
}

pub fn manifest(input: &Value) -> Result<Value> {
    static ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w.:-]{1,128}$").unwrap());
    let mut m = json!({"version":1,"run_id":null,"bot_id":null,"lineage":null,"experiment":null,"scenario":"lifetime","participant":"existing-controller","model":"gpt-6-luna","provider":"openai","memory_mode":"existing","initial_sha256":null,"configuration_sha256":null,"source_revision":"unknown","sample_ms":1000,"synthetic":false});
    for (key, v) in input.as_object().ok_or("invalid manifest")? {
        *m.get_mut(key).ok_or("unknown manifest field")? = v.clone();
    }
    if m["version"] != 1
        || !m["run_id"].as_str().is_some_and(|s| ID.is_match(s))
        || m["bot_id"].as_u64().unwrap_or(0) == 0
        || m["lineage"] == ""
        || !matches!(
            m["memory_mode"].as_str(),
            Some("existing" | "frozen" | "independent")
        )
        || !matches!(m["sample_ms"].as_u64(), Some(250..=60000))
        || !m["synthetic"].is_boolean()
    {
        return Err("invalid manifest".into());
    }
    for k in [
        "lineage",
        "experiment",
        "scenario",
        "participant",
        "model",
        "provider",
        "source_revision",
    ] {
        if !(k == "experiment" && m[k].is_null())
            && !m[k].as_str().is_some_and(|s| s.chars().count() <= 128)
        {
            return Err("invalid manifest text".into());
        }
    }
    for k in ["initial_sha256", "configuration_sha256"] {
        if !m[k].is_null()
            && !m[k].as_str().is_some_and(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|x| x.is_ascii_hexdigit() && !x.is_ascii_uppercase())
            })
        {
            return Err("invalid manifest hash".into());
        }
    }
    Ok(m)
}

fn connect(path: &Path, write: bool) -> Result<Connection> {
    if !path.symlink_metadata().map_err(err)?.is_file() {
        return Err("recording unavailable".into());
    }
    let flags = if write {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    };
    let db =
        Connection::open_with_flags(path, flags | OpenFlags::SQLITE_OPEN_NOFOLLOW).map_err(err)?;
    db.busy_timeout(Duration::from_millis(200)).map_err(err)?;
    db.execute_batch(if write {
        "PRAGMA foreign_keys=ON;"
    } else {
        "BEGIN;"
    })
    .map_err(err)?;
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(err)?;
    if version != 1 && !(write && version == 0) {
        return Err("unsupported recording schema".into());
    }
    let (tables,recording):(i64,bool)=db.query_row(
        "SELECT COUNT(*),COUNT(CASE WHEN name='replay_runs' THEN 1 END)>0 FROM sqlite_master WHERE type='table'",[],
        |r|Ok((r.get(0)?,r.get(1)?))).map_err(err)?;
    if (tables != 0 || version == 1) && !recording {
        return Err("destination is not a recording database".into());
    }
    Ok(db)
}

pub struct RecordingStore {
    db: Connection,
}
impl RecordingStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        crate::storage::prepare(path).map_err(err)?;
        let db = connect(path, true)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
            BEGIN IMMEDIATE;
            CREATE TABLE IF NOT EXISTS replay_runs(
                id TEXT PRIMARY KEY, manifest TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'running',
                incomplete INTEGER NOT NULL DEFAULT 0,
                started REAL NOT NULL, updated REAL NOT NULL
            );
            CREATE TABLE IF NOT EXISTS replay_events(
                id INTEGER PRIMARY KEY AUTOINCREMENT, run TEXT NOT NULL,
                event_key TEXT NOT NULL, segment TEXT NOT NULL,
                t_ms INTEGER NOT NULL, wall REAL NOT NULL,
                kind TEXT NOT NULL, data TEXT NOT NULL,
                UNIQUE(run,event_key),
                FOREIGN KEY(run) REFERENCES replay_runs(id)
            );
            CREATE INDEX IF NOT EXISTS replay_time ON replay_events(run,t_ms,id);
            PRAGMA user_version=1; COMMIT;",
        )
        .map_err(err)?;
        Ok(Self { db })
    }

    pub fn begin(&self, input: &Value) -> Result<(i64, Option<f64>)> {
        let m = manifest(input)?;
        let id = m["run_id"].as_str().unwrap();
        let encoded = canonical(&m);
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )
        .map_err(err)?;
        if let Some((old, status)) = tx
            .query_row(
                "SELECT manifest,status FROM replay_runs WHERE id=?",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(err)?
        {
            let existing: Value = serde_json::from_str(&old).map_err(err)?;
            if status != "running"
                || existing["bot_id"] != m["bot_id"]
                || existing["lineage"] != m["lineage"]
                || ((m["experiment"].as_str().is_some_and(|s| !s.is_empty())
                    || existing["experiment"]
                        .as_str()
                        .is_some_and(|s| !s.is_empty()))
                    && encoded != old)
            {
                return Err("run identity already has a different manifest or is closed".into());
            }
        } else {
            let wall = now();
            tx.execute(
                "INSERT INTO replay_runs(id,manifest,started,updated) VALUES(?,?,?,?)",
                params![id, encoded, wall, wall],
            )
            .map_err(err)?;
        }
        let previous=tx.query_row("SELECT t_ms,wall FROM replay_events WHERE run=? ORDER BY t_ms DESC,id DESC LIMIT 1",[id],|r|Ok((r.get(0)?,Some(r.get(1)?)))).optional().map_err(err)?;
        tx.commit().map_err(err)?;
        Ok(previous.unwrap_or((0, None)))
    }
    pub fn append(&self, e: &Value) -> Result<()> {
        let tx = self.db.unchecked_transaction().map_err(err)?;
        let run = e["run"].as_str().ok_or("missing run")?;
        let changed = insert(&tx, run, e, true)?;
        if changed != 0 {
            let changed=tx.execute(
                "UPDATE replay_runs SET updated=?,incomplete=MAX(incomplete,?) WHERE id=? AND status='running'",
                params![e["wall"].as_f64(),e["kind"]=="gap",run]).map_err(err)?;
            if changed != 1 {
                return Err("invalid run transition".into());
            }
        }
        tx.commit().map_err(err)
    }
    pub fn finish(&self, run: &str, status: &str) -> Result<()> {
        if !terminal(status) || self.db.execute("UPDATE replay_runs SET status=?1,updated=?2 WHERE id=?3 AND status IN ('running',?1)",params![status,now(),run]).map_err(err)?!=1 {return Err("invalid run transition".into());}
        Ok(())
    }
}
// Raw fixtures and imported archives can bypass Recorder::observe. Keep
// sample privacy at the storage boundary and when exporting older snapshots.
fn event_data(kind: &Value, data: &Value) -> Value {
    let mut v = public_data(data);
    if kind == "sample"
        && let Some(obj) = v.as_object_mut()
    {
        obj.remove("messages");
    }
    v
}
fn insert(db: &Connection, run: &str, e: &Value, dedup: bool) -> Result<usize> {
    let sql = "INSERT INTO replay_events(run,event_key,segment,t_ms,wall,kind,data) VALUES(?,?,?,?,?,?,?)";
    let sql = if dedup {
        format!("{sql} ON CONFLICT(run,event_key) DO NOTHING")
    } else {
        sql.to_owned()
    };
    db.execute(
        &sql,
        params![
            run,
            e["key"].as_str(),
            e["segment"].as_str(),
            e["t_ms"].as_i64(),
            e["wall"].as_f64(),
            e["kind"].as_str(),
            canonical(&event_data(&e["kind"], &e["data"]))
        ],
    )
    .map_err(err)
}

pub fn configuration(input: &Value) -> Result<Value> {
    static NS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w.-]{1,64}$").unwrap());
    let mut c = json!({"path":null,"namespace":null,"focus_bot":null,"sample_ms":1000,"queue_size":2048,"max_bytes":536870912,"manifests":[]});
    for (k, v) in input.as_object().ok_or("invalid recording configuration")? {
        *c.get_mut(k).ok_or("unknown recording option")? = v.clone();
    }
    if !c["path"]
        .as_str()
        .is_some_and(|p| !p.is_empty() && !p.contains('\0'))
        || !c["namespace"].as_str().is_some_and(|s| NS.is_match(s))
        || (!c["focus_bot"].is_null()
            && (c["focus_bot"].as_u64().unwrap_or(0) == 0 || c["manifests"] != json!([])))
        || !matches!(c["sample_ms"].as_u64(), Some(250..=60000))
        || !matches!(c["queue_size"].as_u64(), Some(16..=65536))
        || c["max_bytes"].as_u64().unwrap_or(0) < 1048576
    {
        return Err("invalid recording configuration".into());
    }
    for m in c["manifests"]
        .as_array_mut()
        .filter(|a| a.len() <= 3)
        .ok_or("invalid recording manifests")?
    {
        *m = manifest(m)?;
    }
    Ok(c)
}

pub struct ReplayReader {
    db: Connection,
}
fn decode(r: &rusqlite::Row<'_>, i: usize) -> rusqlite::Result<Value> {
    serde_json::from_str(&r.get::<_, String>(i)?).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(i, rusqlite::types::Type::Text, Box::new(e))
    })
}
fn metadata(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(
        json!({"id":r.get::<_,String>(0)?,"manifest":decode(r,1)?,"status":r.get::<_,String>(2)?,"incomplete":r.get::<_,bool>(3)?,"started":r.get::<_,f64>(4)?,"updated":r.get::<_,f64>(5)?}),
    )
}
fn event(r: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let kind = Value::String(r.get(5)?);
    let data = event_data(&kind, &decode(r, 6)?);
    Ok(
        json!({"id":r.get::<_,i64>(0)?,"key":r.get::<_,String>(1)?,"segment":r.get::<_,String>(2)?,"t_ms":r.get::<_,i64>(3)?,"wall":r.get::<_,f64>(4)?,"kind":kind,"data":data}),
    )
}
impl ReplayReader {
    pub fn connection(&self) -> &Connection {
        &self.db
    }
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self {
            db: connect(path.as_ref(), false)?,
        })
    }
    fn query(
        &self,
        sql: &str,
        args: impl rusqlite::Params,
        read: fn(&rusqlite::Row<'_>) -> rusqlite::Result<Value>,
    ) -> Result<Value> {
        let mut stmt = self.db.prepare(sql).map_err(err)?;
        let rows = stmt.query_map(args, read).map_err(err)?;
        Ok(Value::Array(
            rows.collect::<rusqlite::Result<_>>().map_err(err)?,
        ))
    }
    pub fn runs(&self, limit: i64, before: Option<f64>) -> Result<Value> {
        self.query("SELECT id,manifest,status,incomplete,started,updated FROM replay_runs WHERE updated<? ORDER BY updated DESC,id LIMIT ?",params![before.filter(|n|*n!=0.0).unwrap_or(1e20),limit.clamp(1,100)],metadata)
    }
    pub fn run(&self, run: &str) -> Result<Value> {
        let mut m = self
            .db
            .query_row(
                "SELECT id,manifest,status,incomplete,started,updated FROM replay_runs WHERE id=?",
                [run],
                metadata,
            )
            .optional()
            .map_err(err)?
            .ok_or("unknown recording")?;
        let (count, end): (i64, i64) = self
            .db
            .query_row(
                "SELECT COUNT(*),COALESCE(MAX(t_ms),0) FROM replay_events WHERE run=?",
                [run],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(err)?;
        m["event_count"] = json!(count);
        m["duration_ms"] = json!(end);
        Ok(m)
    }
    pub fn events(
        &self,
        run: &str,
        after: i64,
        limit: i64,
        until_ms: Option<i64>,
    ) -> Result<Value> {
        self.query("SELECT id,event_key,segment,t_ms,wall,kind,data FROM replay_events WHERE run=? AND id>? AND t_ms<=? ORDER BY id LIMIT ?",params![run,after.max(0),until_ms.unwrap_or(i64::MAX),limit.clamp(1,1000)],event)
    }
    fn stream(
        &self,
        sql: &str,
        args: impl rusqlite::Params,
        mut f: impl FnMut(Value) -> Result<()>,
    ) -> Result<()> {
        let mut stmt = self.db.prepare(sql).map_err(err)?;
        for row in stmt.query_map(args, event).map_err(err)? {
            f(row.map_err(err)?)?;
        }
        Ok(())
    }
    pub fn for_each_event(&self, run: &str, f: impl FnMut(Value) -> Result<()>) -> Result<()> {
        self.stream("SELECT id,event_key,segment,t_ms,wall,kind,data FROM replay_events WHERE run=? ORDER BY id",[run],f)
    }
    pub fn ordered_events(
        &self,
        run: &str,
        until_ms: i64,
        f: impl FnMut(Value) -> Result<()>,
    ) -> Result<()> {
        self.stream("SELECT id,event_key,segment,t_ms,wall,kind,data FROM replay_events WHERE run=? AND t_ms<=? ORDER BY t_ms,id",params![run,until_ms],f)
    }
    pub fn all_events(&self, run: &str) -> Result<Vec<Value>> {
        let mut events = Vec::new();
        self.for_each_event(run, |e| {
            events.push(e);
            Ok(())
        })?;
        Ok(events)
    }
    pub fn track(&self, run: &str, limit: i64) -> Result<Value> {
        let duration = self.run(run)?["duration_ms"].as_i64().unwrap_or(0);
        let bucket =
            (duration.saturating_add(limit).saturating_sub(1) / limit.clamp(1, 2000)).max(1);
        self.query("SELECT t_ms,data FROM replay_events WHERE id IN (SELECT MAX(id) FROM replay_events WHERE run=? AND kind='sample' GROUP BY CAST(t_ms/? AS INTEGER)) ORDER BY t_ms,id",params![run,bucket],|r|Ok(json!({"t_ms":r.get::<_,i64>(0)?,"data":decode(r,1)?})))
    }
    pub fn timeline(&self, run: &str, at_ms: i64, limit: i64) -> Result<Value> {
        self.query("SELECT id,t_ms,kind,data FROM replay_events WHERE run=? AND kind!='sample' AND t_ms<=? ORDER BY t_ms DESC,id DESC LIMIT ?",params![run,at_ms.max(0),limit.clamp(1,200)],|r|Ok(json!({"id":r.get::<_,i64>(0)?,"t_ms":r.get::<_,i64>(1)?,"kind":r.get::<_,String>(2)?,"data":decode(r,3)?})))
    }
    pub fn seek(&self, run: &str, t_ms: i64) -> Result<Value> {
        self.run(run)?;
        let mut result = json!({"at_ms":t_ms});
        for kind in ["sample", "gap"] {
            result[kind]=self.db.query_row("SELECT id,t_ms,data FROM replay_events WHERE run=? AND kind=? AND t_ms<=? ORDER BY t_ms DESC,id DESC LIMIT 1",params![run,kind,t_ms.max(0)],|r|{
                let mut row=json!({"t_ms":r.get::<_,i64>(1)?,"data":decode(r,2)?});
                if kind=="sample"{row["id"]=json!(r.get::<_,i64>(0)?);}
                Ok(row)
            }).optional().map_err(err)?.unwrap_or(Value::Null);
        }
        Ok(result)
    }
}

mod worker;
pub use worker::Recorder;

mod metrics;
pub use metrics::summarize;

mod archive;
pub use archive::{export_archive, export_report, import_archive};

/// Start from the normalized runtime configuration. The fingerprint covers
/// the configured manifests, not the synthesized lifetime identities.
pub fn from_config(cfg: &Value) -> Result<Option<Recorder>> {
    if cfg["recording"].is_null() {
        return Ok(None);
    }
    let rec = configuration(&cfg["recording"])?;
    let mut bots = cfg["bots"]
        .as_array()
        .ok_or("missing recording bots")?
        .iter()
        .map(|v| v.as_u64().ok_or("invalid recording bot"))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let focus = rec["focus_bot"].as_u64();
    if let Some(id) = focus {
        bots.retain(|&bot| bot == id);
        if bots.len() != 1 {
            return Err("invalid recording focus".into());
        }
    }
    let mut manifests = rec["manifests"].as_array().unwrap().clone();
    let mut gateway = cfg["gateway"].clone();
    if let Some(fields) = gateway.as_object_mut() {
        fields.remove("base_url");
    }
    if manifests.is_empty() {
        let namespace = rec["namespace"]
            .as_str()
            .ok_or("invalid recording namespace")?;
        let (provider, model) = if gateway.is_null() {
            let model = if matches!(cfg["provider"].as_str(), Some("fake" | "native")) {
                "none"
            } else {
                "gpt-6-luna"
            };
            (cfg["provider"].clone(), json!(model))
        } else {
            (
                gateway["provider"].clone(),
                gateway["effective_model"].clone(),
            )
        };
        for bot in &bots {
            manifests.push(json!({
                "run_id":format!("{namespace}:{bot}:life"),"bot_id":bot,
                "participant":if focus.is_some() {"decision2-focus"} else {"existing-controller"},
                "lineage":format!("{namespace}:{bot}"),"sample_ms":rec["sample_ms"],
                "provider":provider,"model":model,"memory_mode":cfg["memory_mode"],
                "source_revision":cfg["native_source_revision"].as_str().unwrap_or("unknown")
            }));
        }
    }
    let mut fingerprint = cfg.clone();
    fingerprint
        .as_object_mut()
        .ok_or("invalid recording configuration")?
        .remove("credential_file");
    let event = json!({"provider":cfg["provider"],"memory_mode":cfg["memory_mode"],"gateway":gateway,"configuration_sha256":digest(&fingerprint)});
    let mut recorder = Recorder::new(&rec, &manifests)?;
    if focus.is_some() {
        recorder.focus_mode = cfg["mode"].as_str().map(str::to_owned);
    }
    for bot in bots {
        recorder.emit(bot, "configuration", event.clone(), None);
    }
    Ok(Some(recorder))
}

#[cfg(test)]
mod tests;
