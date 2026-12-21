//! Restricted output for the WSL service supervisor and status probes.
//! Never initialize a worker, open credentials, or run the store migration.
use crate::{
    recording::public_data,
    session::{Result, get},
};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::{fs, os::unix::fs::MetadataExt, path::Path, time::Duration};

const FIELDS: [&str; 14] = [
    "position",
    "objective",
    "state",
    "health",
    "potions",
    "xp",
    "level",
    "objective_defeats",
    "last_observation",
    "eligible",
    "kills",
    "target",
    "waypoint",
    "script",
];

pub(super) fn read(config: &Path, bot: Option<u64>) -> Result<String> {
    let cfg: Value = serde_json::from_slice(&fs::read(config)?)?;
    if !cfg.is_object() {
        return Err("invalid worker configuration".into());
    }
    if let Some(bot) = bot {
        let state = cfg["state_file"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or("missing worker state")?;
        let mut status = bot_status(Path::new(state), bot)?;
        status
            .as_object_mut()
            .ok_or("invalid status")?
            .retain(|field, _| FIELDS.contains(&field.as_str()));
        return Ok(public_data(&status).to_string());
    }
    let provider = match cfg.get("provider") {
        None => "openai",
        Some(Value::String(s))
            if matches!(s.as_str(), "openai" | "fake" | "litellm" | "native") =>
        {
            s
        }
        _ => return Err("unrecognized provider".into()),
    };
    let mut decisions = match &cfg["decision2"] {
        Value::Null => false,
        Value::Object(v) => !v.is_empty(),
        _ => return Err("invalid decision route".into()),
    };
    for key in ["gateway", "responses_gateway"] {
        if cfg[key].is_null() {
            continue;
        }
        let gateway = cfg[key].as_object().ok_or("invalid gateway")?;
        if let Some(url) = gateway.get("base_url") {
            decisions |= url
                .as_str()
                .ok_or("invalid base URL")?
                .contains("litellm-decisions");
        }
    }
    Ok(format!("{provider} {}", u8::from(decisions)))
}

fn bot_status(path: &Path, bot: u64) -> Result<Value> {
    let file = std::path::absolute(path)?;
    let path = file.to_str().ok_or("invalid path")?;
    let wal = std::path::PathBuf::from(format!("{path}-wal"));
    let shm = std::path::PathBuf::from(format!("{path}-shm"));
    let journal = std::path::PathBuf::from(format!("{path}-journal"));
    let version = || -> Result<_> {
        let meta = file.symlink_metadata()?;
        if !meta.is_file() || journal.try_exists()? {
            return Err("worker state unavailable".into());
        }
        Ok((
            meta.dev(),
            meta.ino(),
            meta.ctime(),
            meta.ctime_nsec(),
            meta.len(),
        ))
    };
    let before = version()?;
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let live = wal.try_exists()?;
    if live != shm.try_exists()? {
        return Err("worker WAL is transitioning".into());
    }
    let db = if live {
        // An active writer's committed data may exist only in its WAL.
        Connection::open_with_flags(&file, flags)?
    } else {
        // On a closed WAL database even mode=ro can create -wal and -shm.
        // Use a sidecar-free read only while the main file is unchanged, and
        // discard the result if a writer started during the observation.
        let encoded = path
            .replace('%', "%25")
            .replace('?', "%3F")
            .replace('#', "%23");
        Connection::open_with_flags(
            format!("file:{encoded}?immutable=1"),
            flags | OpenFlags::SQLITE_OPEN_URI,
        )?
    };
    db.busy_timeout(Duration::from_millis(200))?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY")?;
    let status =
        get::<Value>(&db, "status", &bot.to_string())?.unwrap_or_else(|| serde_json::json!({}));
    if !live && (wal.try_exists()? || shm.try_exists()? || version()? != before) {
        return Err("worker state changed during read".into());
    }
    Ok(status)
}
