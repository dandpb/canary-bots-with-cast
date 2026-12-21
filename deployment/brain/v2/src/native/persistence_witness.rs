//! Opt-in, fixture-owned zero-death shutdown audit. This never changes native
//! qualification and never opens a game database or requests a process exit.
use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, SeqAccess, Visitor},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    time::SystemTime,
};

pub const PROFILE: &str = "fixture_shutdown_v1";
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
const KEYS: [&str; 8] = [
    "run_id",
    "stop_nonce",
    "bot_id",
    "native_source",
    "worker_source",
    "fixture_sha256",
    "canary_sha256",
    "engine_sha256",
];
type Result<T> = std::result::Result<T, String>;
fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn digest(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

// A normal Value deserializer silently overwrites duplicate object members.
// Reject them recursively, including in embedded native_status_json.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Strict;
        impl<'de> Visitor<'de> for Strict {
            type Value = Unique;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("strict JSON")
            }
            fn visit_map<M: MapAccess<'de>>(
                self,
                mut input: M,
            ) -> std::result::Result<Unique, M::Error> {
                let mut obj = serde_json::Map::new();
                while let Some(k) = input.next_key::<String>()? {
                    if obj.contains_key(&k) {
                        return Err(de::Error::custom("duplicate JSON key"));
                    }
                    obj.insert(k, input.next_value::<Unique>()?.0);
                }
                Ok(Unique(Value::Object(obj)))
            }
            fn visit_seq<S: SeqAccess<'de>>(
                self,
                mut input: S,
            ) -> std::result::Result<Unique, S::Error> {
                let mut list = vec![];
                while let Some(v) = input.next_element::<Unique>()? {
                    list.push(v.0)
                }
                Ok(Unique(Value::Array(list)))
            }
            fn visit_i64<E>(self, v: i64) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Unique, E> {
                if !v.is_finite() {
                    return Err(E::custom("nonfinite JSON"));
                }
                Ok(Unique(v.into()))
            }
            fn visit_bool<E>(self, v: bool) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_str<E>(self, v: &str) -> std::result::Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_unit<E>(self) -> std::result::Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
        }
        d.deserialize_any(Strict)
    }
}
pub fn strict_json(data: impl AsRef<[u8]>) -> Result<Value> {
    serde_json::from_slice::<Unique>(data.as_ref())
        .map(|v| v.0)
        .map_err(error)
}
fn integer(v: &Value) -> Result<u64> {
    v.as_u64()
        .filter(|n| *n < (1u64 << 53))
        .ok_or_else(|| "expected exact nonnegative integer".into())
}
fn finite(v: &Value) -> Result<f64> {
    v.as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| "expected finite timestamp".into())
}
pub fn binding_bytes(b: &Value) -> Result<Vec<u8>> {
    if b.as_object().is_none_or(|m| m.len() != KEYS.len()) || integer(&b["bot_id"])? == 0 {
        return Err("invalid persistence binding".into());
    }
    for k in KEYS {
        if k == "bot_id" {
            continue;
        }
        let v = b[k].as_str().ok_or("missing binding")?;
        let valid = if k == "run_id" {
            (1..=160).contains(&v.len())
                && v.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b":_-".contains(&c))
        } else {
            v.len()
                == if matches!(k, "native_source" | "worker_source") {
                    40
                } else {
                    64
                }
                && v.bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        };
        if !valid {
            return Err(format!("invalid binding {k}"));
        }
    }
    Ok(crate::recording::canonical(b).into_bytes())
}
fn open_private(path: &Path, maximum: usize) -> Result<(File, Vec<u8>)> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(error)?;
    let meta = file.metadata().map_err(error)?;
    if !meta.is_file() || meta.len() > maximum as u64 {
        return Err("invalid or oversized persistence file".into());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take((maximum as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() > maximum {
        return Err("oversized persistence file".into());
    }
    Ok((file, bytes))
}
pub fn read_private(path: &Path, maximum: usize) -> Result<Vec<u8>> {
    Ok(open_private(path, maximum)?.1)
}
fn sync_directory(dir: &Path) -> Result<()> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(dir)
        .and_then(|d| d.sync_all())
        .map_err(error)
}
fn publish(dir: &Path, name: &str, data: &[u8]) -> Result<()> {
    let partial = dir.join(format!("{name}.partial"));
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&partial)
        .map_err(error)?;
    file.write_all(data)
        .and_then(|_| file.sync_all())
        .map_err(error)?;
    std::fs::hard_link(&partial, dir.join(name)).map_err(error)?;
    std::fs::remove_file(&partial).map_err(error)?;
    sync_directory(dir)
}
fn timestamp() -> Result<Value> {
    let wall = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(error)?
        .as_secs_f64();
    Ok(json!({"wall":wall,"monotonic":crate::mono()}))
}
fn request_bytes(b: &Value) -> Vec<u8> {
    format!(
        "q72-stop-v1\n{}\n{}\n",
        b["run_id"].as_str().unwrap(),
        b["stop_nonce"].as_str().unwrap()
    )
    .into_bytes()
}

pub fn publish_request(dir: &Path, binding: &Value) -> Result<Value> {
    binding_bytes(binding)?;
    let started = timestamp()?;
    let data = request_bytes(binding);
    publish(dir, "stop.request", &data)?;
    Ok(json!({"started":started,"published":timestamp()?,"request_sha256":digest(&data)}))
}

pub fn parse_journal(raw: &[u8], binding: &Value, world: &str) -> Result<Vec<Value>> {
    binding_bytes(binding)?;
    if raw.len() > MAX_BYTES || !raw.ends_with(b"\n") {
        return Err("truncated or oversized audit".into());
    }
    let lines: Vec<_> = raw.split_inclusive(|b| *b == b'\n').take(8193).collect();
    if !(3..=8192).contains(&lines.len()) {
        return Err("missing audit coverage".into());
    }
    let rows = lines.iter().map(strict_json).collect::<Result<Vec<_>>>()?;
    let id = integer(&rows[0]["runtime_id"])?;
    if id == 0 {
        return Err("missing runtime identity".into());
    }
    let n = rows.len();
    for (i, row) in rows.iter().enumerate() {
        if row["version"] != 1
            || &row["binding"] != binding
            || row["sequence"] != i + 1
            || row["runtime_id"] != id
            || row["clock"] != "unix_epoch_ms"
        {
            return Err("audit identity/schema/sequence changed".into());
        }
        let kind = match n - i {
            1 => "post_remove",
            2 => "pre_shutdown",
            _ if i == 0 => "attached",
            _ => "heartbeat",
        };
        if row["kind"] != kind || row["removed"] != (kind == "post_remove") {
            return Err("unexpected lifecycle or reattachment".into());
        }
        if row["deaths"] != 0 {
            return Err("zero-death persistence profile violated".into());
        }
        for key in ["epoch_ms", "xp", "level"] {
            let value = integer(&row[key])?;
            if i > 0 {
                let elapsed = value
                    .checked_sub(integer(&rows[i - 1][key])?)
                    .ok_or("audit clock/progression reset")?;
                if key == "epoch_ms" && elapsed > if kind == "post_remove" { 210000 } else { 5000 }
                {
                    return Err("audit coverage gap".into());
                }
            }
        }
        if kind != "attached" {
            let status = strict_json(
                row["native_status_json"]
                    .as_str()
                    .ok_or("missing native status")?,
            )?;
            if status["world"] != world
                || status["roster"] != json!([binding["bot_id"]])
                || status["mode"] != "shadow"
            {
                return Err("native world/roster changed".into());
            }
        }
    }
    let (pre, post) = (&rows[n - 2], &rows[n - 1]);
    if pre["game_state"] != "normal"
        || post["game_state"] != "shutdown"
        || post["roster_absent"] != true
        || post["pre_sequence"] != pre["sequence"]
        || post["pre_sha256"] != digest(lines[n - 2])
        || post["xp"] != pre["xp"]
        || post["level"] != pre["level"]
    {
        return Err("shutdown changed character or lacks removed-player seal".into());
    }
    Ok(rows)
}

/// Only after the fixture-owned game exits. The synced descriptor is the one
/// read and validated, even if somebody subsequently replaces the path.
pub fn durable_complete(
    dir: &Path,
    binding: &Value,
    world: &str,
    request: &Value,
    exit_code: i32,
) -> Result<Value> {
    if exit_code != 0 {
        return Err("unclean game exit".into());
    }
    let stopped = timestamp()?;
    let (file, raw) = open_private(&dir.join("audit.jsonl"), MAX_BYTES)?;
    let rows = parse_journal(&raw, binding, world)?;
    let body = request_bytes(binding);
    if read_private(&dir.join("stop.request"), 512)? != body
        || request["request_sha256"] != digest(&body)
    {
        return Err("stop request changed".into());
    }
    file.sync_all().map_err(error)?;
    sync_directory(dir)?;
    let receipt = json!({"version":1,"profile":PROFILE,"binding_sha256":digest(&binding_bytes(binding)?),"journal_sha256":digest(&raw),
        "journal_bytes":raw.len(),"terminal_sequence":rows.len(),"game_exit_code":exit_code,"request":request,"stopped":stopped,"durable":timestamp()?});
    let mut bytes = serde_json::to_vec(&receipt).map_err(error)?;
    bytes.push(b'\n');
    publish(dir, "durable-complete.json", &bytes)?;
    Ok(receipt)
}

/// Inspect all native diagnostics, in recorded order, including events after
/// the scored window. A later counter may contradict the independent audit.
pub fn verify_native_zero_deaths(events: &[Value], admitted: &Value) -> Result<()> {
    let world = admitted["world"].as_str().ok_or("missing native world")?;
    let bot_id = integer(&admitted["bot_id"])?;
    let prefix = format!("native:{world}:{bot_id}:");
    let mut previous = None;
    let mut frame: Option<u64> = None;
    let mut seen = HashMap::new();
    for event in events {
        let mut data = &event["data"];
        let wrapped = data["phase"] == "post_horizon_telemetry";
        if wrapped || data["phase"] == "post_horizon_sample" {
            data = &data["data"]
        }
        if !data.is_object() {
            return Err("native evidence must be an object".into());
        }
        let key = event["key"].as_str().unwrap_or_default();
        let unavailable = matches!(
            data["phase"].as_str(),
            Some("dead" | "hibernated" | "unavailable")
        );
        let native_frame =
            wrapped || key.starts_with("native:") || unavailable || data["phase"] == "alive";
        let bot = &data["bot"];
        if bot.get("deaths").is_some()
            && (bot["deaths"] != 0
                || data["world"] != world
                || bot["id"] != bot_id
                || integer(&data["captured_ms"]).is_err())
        {
            return Err("native observation contradicts zero-death audit".into());
        }
        if data.get("deaths").is_none() && !native_frame {
            continue;
        }
        let captured = integer(&data["captured_ms"])?;
        let wall = finite(&event["wall"])?;
        if data["world"] != world || data.get("bot_id").is_some_and(|b| *b != bot_id) || wall < 0. {
            return Err("native zero-death evidence invalid".into());
        }
        if data["deaths"] != 0 || unavailable {
            return Err("native death evidence contradicts zero-death audit".into());
        }
        if previous.is_some_and(|(ms, time)| captured < ms || wall < time) {
            return Err("native death evidence chronology regressed".into());
        }
        previous = Some((captured, wall));
        if native_frame {
            let seq = key
                .strip_prefix(&prefix)
                .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or("native telemetry identity missing")?;
            if let Some(v) = data.get("sequence")
                && integer(v)? != seq
            {
                return Err("native telemetry sequence conflict".into());
            }
            if let Some(prev) = seen.insert(seq, data) {
                if prev != data {
                    return Err("native telemetry identity conflict".into());
                }
                continue;
            }
            if frame.is_some_and(|prev| prev.checked_add(1) != Some(seq)) {
                return Err("native telemetry chronology/gap conflict".into());
            }
            frame = Some(seq)
        }
    }
    Ok(())
}
fn ordered(values: &[&Value]) -> Result<()> {
    let mut prev = f64::NEG_INFINITY;
    for v in values {
        let time = finite(v)?;
        if time < prev {
            return Err("host stop timing invalid".into());
        }
        prev = time
    }
    Ok(())
}

pub fn verify_terminal(events: &[Value], trial: &Value) -> Result<Value> {
    let clock = &trial["persistence"];
    let bundle = &clock["terminal"];
    let binding = &bundle["binding"];
    let encoded = binding_bytes(binding)?;
    let receipt = &bundle["durable_complete"];
    let event = |key: &str| {
        events
            .iter()
            .find(|e| e["key"] == key)
            .ok_or("missing native evidence")
    };
    let admitted_event = event("native-admission")?;
    let a = &admitted_event["data"];
    let frozen = &event("horizon-final-sample")?["data"];
    let fence = &event("native-terminal-fence")?["data"];
    let seal = event("supervisor-native-qualified")?;
    let world = a["world"].as_str().ok_or("missing native world")?;
    if a["source"] != binding["native_source"]
        || a["source_dirty"] != false
        || a["bot_id"] != binding["bot_id"]
        || a["deaths"] != 0
        || seal["data"]["after_flush"] != true
        || seal["data"]["reason"] != "completed"
        || fence["world"] != world
        || fence["bot_id"] != binding["bot_id"]
        || fence["fence_nonce"].as_str().is_none_or(str::is_empty)
        || fence["fence_nonce"] == a["nonce"]
        || integer(&frozen["captured_ms"])?.saturating_sub(integer(&a["captured_ms"])?) < 1_800_000
    {
        return Err("native completion prerequisite missing".into());
    }
    verify_native_zero_deaths(events, a)?;
    if binding["run_id"] != trial["persistence_run_id"]
        || binding["fixture_sha256"] != trial["persistence_fixture_sha256"]
    {
        return Err("replay/fixture identity mismatch".into());
    }
    let raw = bundle["journal"]
        .as_str()
        .ok_or("journal must be raw UTF8 text")?
        .as_bytes();
    let rows = parse_journal(raw, binding, world)?;
    let request = &receipt["request"];
    if (integer(&rows[0]["epoch_ms"])? as f64) > (finite(&admitted_event["wall"])? * 1000.).ceil() {
        return Err("death audit attached after admission".into());
    }
    if finite(&request["started"]["wall"])? < finite(&seal["wall"])? {
        return Err("shutdown requested before native post-close seal".into());
    }
    if receipt["version"] != 1
        || receipt["profile"] != PROFILE
        || receipt["binding_sha256"] != digest(&encoded)
        || receipt["journal_sha256"] != digest(raw)
        || receipt["journal_bytes"] != raw.len()
        || receipt["terminal_sequence"] != rows.len()
        || receipt["game_exit_code"] != 0
    {
        return Err("durability receipt mismatch".into());
    }
    if request["request_sha256"] != digest(&request_bytes(binding)) {
        return Err("request hash mismatch".into());
    }
    let (start, publish, stopped, durable) = (
        &request["started"],
        &request["published"],
        &receipt["stopped"],
        &receipt["durable"],
    );
    ordered(&[
        &start["wall"],
        &publish["wall"],
        &stopped["wall"],
        &durable["wall"],
    ])?;
    ordered(&[
        &start["monotonic"],
        &publish["monotonic"],
        &clock["game_stopped_monotonic"],
        &stopped["monotonic"],
        &durable["monotonic"],
        &clock["sql_read_started_monotonic"],
        &clock["sql_read_monotonic"],
    ])?;
    ordered(&[
        &clock["game_stopped_wall"],
        &stopped["wall"],
        &durable["wall"],
        &clock["sql_read_started_wall"],
        &clock["sql_read_wall"],
    ])?;
    let (pre, post) = (&rows[rows.len() - 2], &rows[rows.len() - 1]);
    if finite(&start["wall"])? != finite(&clock["game_stop_started_wall"])?
        || (integer(&pre["epoch_ms"])? as f64)
            < (finite(&clock["game_stop_started_wall"])? * 1000.).floor()
        || (integer(&post["epoch_ms"])? as f64)
            > (finite(&clock["game_stopped_wall"])? * 1000.).ceil()
        || clock["world"] != world
        || clock["bot_id"] != binding["bot_id"]
    {
        return Err("witness/stop/SQL timing invalid".into());
    }
    let saved = &trial["saved_character"];
    if saved["id"] != binding["bot_id"]
        || saved["experience"] != post["xp"]
        || saved["level"] != post["level"]
    {
        return Err("saved_progress_mismatch".into());
    }
    Ok(json!({"source":PROFILE,"pre":pre,"post":post,"durable_complete":receipt}))
}
