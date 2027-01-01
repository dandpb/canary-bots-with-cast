//! Runtime JSON shared by the CLI, provider router and worker. Error strings
//! deliberately omit user input, including unknown fields and file contents.
use crate::gateway::GatewayConfiguration;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{self, OpenOptions},
    io::Read,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};

#[cfg(test)]
mod tests;

/// Parse worker.json without logging paths, key names or parse diagnostics.
pub fn load(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|_| "cannot read worker configuration")?;
    validate(serde_json::from_slice(&bytes).map_err(|_| "invalid worker JSON")?)
}

fn populated(input: &Value, mut defaults: Value) -> Result<Value, String> {
    for (key, value) in input.as_object().ok_or("configuration object required")? {
        *defaults.get_mut(key).ok_or("unknown configuration field")? = value.clone();
    }
    Ok(defaults)
}

fn integer(cfg: &Value, key: &str, lo: i64, hi: i64) -> Result<(), String> {
    if cfg[key].as_i64().is_some_and(|v| (lo..=hi).contains(&v)) {
        Ok(())
    } else {
        Err(format!("invalid {key}"))
    }
}

fn choice(cfg: &Value, key: &str, allowed: &[&str]) -> Result<(), String> {
    if cfg[key].as_str().is_some_and(|v| allowed.contains(&v)) {
        Ok(())
    } else {
        Err(format!("invalid {key}"))
    }
}

fn pin(value: &Value, len: usize) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == len
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

fn normalize_path(cfg: &mut Value, key: &str, required: bool) -> Result<(), String> {
    if !required && cfg[key].is_null() {
        return Ok(());
    }
    let raw = cfg[key]
        .as_str()
        .filter(|s| !s.is_empty() && !s.contains('\0'))
        .ok_or_else(|| format!("invalid {key}"))?;
    let path = Path::new(raw)
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect::<PathBuf>();
    cfg[key] = json!(if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        &path
    });
    Ok(())
}

fn monitor(value: &Value) -> Result<Value, String> {
    let mut c = populated(
        value,
        json!({"game_status_host":null,"game_status_port":7173,"world_map_url":null,"game_logs":null,"cast_endpoint":null}),
    )?;
    if !c["game_status_host"].is_null() {
        choice(&c, "game_status_host", &["127.0.0.1", "localhost", "game"])?;
    }
    integer(&c, "game_status_port", 1, 65535)?;
    normalize_path(&mut c, "game_logs", false)?;
    for k in ["world_map_url", "cast_endpoint"] {
        if !c[k].is_null() && !c[k].is_string() {
            return Err(format!("invalid {k}"));
        }
    }
    Ok(c)
}

// The runtime parser and provider constructor must agree on the recording
// exception. Full path, roster and manifest checks live in check_recording.
pub(crate) fn decision2_recording_allowed(c: &Value) -> bool {
    c["benchmark_supervision"] != true
        && (c["recording"].is_null()
            || (c["recording"]["focus_bot"].as_u64().is_some_and(|id| {
                id > 0
                    && c["bots"]
                        .as_array()
                        .is_some_and(|bots| bots.iter().any(|b| b.as_u64() == Some(id)))
            }) && c["run_seconds"].is_null()
                && c["run_cap_nanousd"].is_null()
                && (c["recording"]["manifests"].is_null()
                    || c["recording"]["manifests"] == json!([]))))
}

fn routes(c: &mut Value) -> Result<(), String> {
    for k in ["gateway", "responses_gateway"] {
        if !c[k].is_null() {
            let g: GatewayConfiguration =
                serde_json::from_value(c[k].take()).map_err(|_| "invalid gateway settings")?;
            g.validate().map_err(|_| "invalid gateway mapping")?;
            c[k] = serde_json::to_value(g).map_err(|_| "invalid gateway fields")?;
        }
    }
    let direct = c["provider"] == "openai";
    let proxy = c["provider"] == "litellm";
    if c["brain_policy"] == "combined" && !(direct || proxy) {
        return Err("combined policy requires an OpenAI or LiteLLM provider".into());
    }
    if (proxy && c["gateway"].is_null()) || (direct && !c["gateway"].is_null()) {
        return Err("gateway incompatible with selected provider".into());
    }
    let decisions = proxy && c["gateway"]["decision_api"] == "decisions";
    if !c["responses_gateway"].is_null()
        && !(decisions && c["responses_gateway"]["decision_api"] == "responses")
    {
        return Err("invalid split gateway routes".into());
    }
    if !c["decision2"].is_null() {
        let d = populated(
            &c["decision2"],
            json!({"mode":null,"configuration_sha256":null}),
        )?;
        choice(&d, "mode", &["shadow", "active"])?;
        let digest = &d["configuration_sha256"];
        if !(direct && digest.is_null() || decisions && pin(digest, 64))
            || !decision2_recording_allowed(c)
        {
            return Err(
                "Decision 2 requires direct SDKs or pinned LiteLLM Decisions outside benchmarks"
                    .into(),
            );
        }
        c["decision2"] = d;
    }
    Ok(())
}

// Like Path.resolve(strict=False), resolve existing parent links even when
// the destination DB does not exist. Never open a live SQLite file here.
fn resolved(raw: &str) -> Result<PathBuf, String> {
    let mut out = std::env::current_dir().map_err(|_| "cannot resolve working directory")?;
    for part in Path::new(raw).components() {
        match part {
            Component::CurDir => continue,
            Component::ParentDir => {
                out.pop();
                continue;
            }
            _ => out.push(part),
        }
        match out.symlink_metadata() {
            Ok(m) if m.is_symlink() => {
                out = out
                    .canonicalize()
                    .map_err(|_| "unresolved database symlink")?
            }
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err("unresolved database path".into());
            }
            _ => {}
        }
    }
    Ok(out)
}

fn check_recording(c: &mut Value, bots: &HashSet<u64>) -> Result<(), String> {
    let supervised = c["benchmark_supervision"] == true;
    if supervised && (c["run_seconds"].is_null() || c["recording"].is_null() || bots.len() != 1) {
        return Err("benchmark supervision requires a timed, recorded single-bot run".into());
    }
    if c["recording"].is_null() {
        if !c["run_cap_nanousd"].is_null() {
            return Err("run budget requires recording identities".into());
        }
        return Ok(());
    }
    let mut rec = crate::recording::configuration(&c["recording"])?;
    if rec["focus_bot"].is_u64() {
        if c["decision2"].is_null() || !decision2_recording_allowed(c) {
            return Err(
                "focused recording requires a pinned Decision 2 bot outside experiments".into(),
            );
        }
    } else if c["awake_autonomy"] == true || c["dynamic_human_party"] == true {
        return Err("recording incompatible with rotating or dynamic roster".into());
    }
    normalize_path(&mut rec, "path", true)?;
    let destination = resolved(rec["path"].as_str().ok_or("recording path required")?)?;
    for k in ["state_file", "budget_file"] {
        let Some(raw) = c[k].as_str() else { continue };
        let db = resolved(raw)?;
        if destination == db
            || matches!((destination.metadata(),db.metadata()),(Ok(a),Ok(b)) if a.dev()==b.dev() && a.ino()==b.ino())
        {
            return Err("recording must not share the state or budget database".into());
        }
    }
    let manifests = rec["manifests"]
        .as_array()
        .ok_or("invalid recording manifests")?;
    if !manifests.is_empty() {
        let ids: HashSet<_> = manifests
            .iter()
            .filter_map(|m| m["bot_id"].as_u64())
            .collect();
        if &ids != bots || manifests.len() != bots.len() {
            return Err("recording manifests must match the pilot roster exactly".into());
        }
    }
    if supervised {
        if c["native_source_revision"].is_null()
            && let Some(m) = manifests.first()
        {
            c["native_source_revision"] = m["source_revision"].clone();
        }
        if !pin(&c["native_source_revision"], 40)
            || manifests
                .iter()
                .any(|m| m["source_revision"] != c["native_source_revision"])
        {
            return Err("supervised admission requires matching source pins".into());
        }
    }
    c["recording"] = rec;
    Ok(())
}

/// Accept worker JSON scalars with their declared types, without silently
/// coercing ambiguous values (e.g. a string in place of an enable flag).
pub fn validate(input: Value) -> Result<Value, String> {
    let mut c = populated(
        &input,
        json!({
            "mode":"shadow","provider":"openai","brain_policy":"standard",
            "socket_directory":null,"state_file":null,"budget_file":null,"credential_file":null,
            "bots":null,"dynamic_human_party":false,"max_human_party_bots":10,
            "awake_autonomy":false,"max_awake_bots":6,"awake_model_interval_seconds":15,
            "monthly_usd":50,"decision_timeout":1.2,"learning":false,"exploration":0.15,
            "operator_port":null,"operator_host":"127.0.0.1","operator_monitor":null,"operator_replay_file":null,
            "recording":null,"gateway":null,"responses_gateway":null,"decision2":null,
            "memory_mode":"existing","policy_seed":0,"run_cap_nanousd":null,
            "run_seconds":null,"benchmark_supervision":false,"native_source_revision":null
        }),
    )?;
    choice(&c, "mode", &["active", "shadow"])?;
    choice(&c, "provider", &["openai", "fake", "litellm", "native"])?;
    choice(&c, "brain_policy", &["standard", "combined"])?;
    choice(&c, "memory_mode", &["existing", "frozen", "independent"])?;
    choice(&c, "operator_host", &["127.0.0.1", "0.0.0.0"])?;
    for k in [
        "dynamic_human_party",
        "awake_autonomy",
        "learning",
        "benchmark_supervision",
    ] {
        if !c[k].is_boolean() {
            return Err(format!("invalid {k}"));
        }
    }
    for k in ["socket_directory", "state_file"] {
        normalize_path(&mut c, k, true)?;
    }
    for k in ["budget_file", "credential_file", "operator_replay_file"] {
        normalize_path(&mut c, k, false)?;
    }
    for (k, lo, hi) in [
        ("max_human_party_bots", 1, 10),
        ("max_awake_bots", 1, 10),
        ("awake_model_interval_seconds", 5, 300),
        ("monthly_usd", 1, 50),
        ("policy_seed", i64::MIN, i64::MAX),
    ] {
        integer(&c, k, lo, hi)?;
    }
    for (k, lo, hi) in [
        ("operator_port", 1024, 65535),
        ("run_seconds", 10, 86400),
        ("run_cap_nanousd", 1, i64::MAX),
    ] {
        if !c[k].is_null() {
            integer(&c, k, lo, hi)?;
        }
    }
    let timeout = if c["provider"] == "litellm" {
        30.0
    } else {
        3.0
    };
    for (k, lo, hi) in [
        ("decision_timeout", 0.1, timeout),
        ("exploration", 0.05, 0.5),
    ] {
        let v = c[k]
            .as_f64()
            .filter(|x| (lo..=hi).contains(x))
            .ok_or_else(|| format!("invalid {k}"))?;
        c[k] = json!(v);
    }
    if !c["native_source_revision"].is_null() && !pin(&c["native_source_revision"], 40) {
        return Err("invalid source pin".into());
    }
    if !c["operator_monitor"].is_null() {
        c["operator_monitor"] = monitor(&c["operator_monitor"])?;
    }
    let roster = c["bots"]
        .as_array()
        .filter(|v| v.len() <= 3)
        .ok_or("invalid bot roster")?;
    let mut bots = HashSet::new();
    for id in roster {
        if !bots.insert(id.as_u64().filter(|id| *id > 0).ok_or("invalid bot id")?) {
            return Err("duplicate bot id".into());
        }
    }
    if bots.is_empty() && c["awake_autonomy"] != true {
        return Err("no fixed bots or awake autonomy".into());
    }
    routes(&mut c)?;
    check_recording(&mut c, &bots)?;
    Ok(c)
}

/// Open once and check the opened file. A FIFO or symlink must never block
/// startup or redirect the read after a separate permission check.
pub fn read_credential(path: &Path, variable: &str) -> Result<String, String> {
    const PRIVATE: &str = "credential file must be private and must not be a symlink";
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| PRIVATE)?;
    let m = file.metadata().map_err(|_| PRIVATE)?;
    if !m.is_file() || (m.mode() & 0o077) != 0 {
        return Err(PRIVATE.into());
    }
    let mut text = String::new();
    const LIMIT: u64 = 1024 * 1024;
    if file
        .take(LIMIT + 1)
        .read_to_string(&mut text)
        .map_err(|_| PRIVATE)? as u64
        > LIMIT
    {
        return Err("credential file too large".into());
    }
    for line in text.lines() {
        if let Some((name, value)) = line.split_once('=')
            && name == variable
            && !value.trim().is_empty()
            && (variable != "OPENAI_API_KEY" || value.starts_with("sk-"))
        {
            return Ok(value.trim().to_owned());
        }
    }
    Err("credential file has no configured key".into())
}

mod commands;
mod probes;
pub use commands::admin;
