//! Host-side publisher. Only the host has Docker access, never the HTTP dashboard.
use brain_v2::monitor::parse_census;
use chrono::{DateTime, SecondsFormat, Utc};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Component, Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const GAME: &str = "canary-bots-wsl-game-1";

fn read(path: &Path, max: u64) -> Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err("not a regular file".into());
    }
    let mut data = String::new();
    file.take(max + 1).read_to_string(&mut data)?;
    if data.len() as u64 > max {
        return Err("oversized input".into());
    }
    Ok(data)
}
fn withdraw(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}
fn publish(dir: &Path, name: &str, data: &str) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(data.as_bytes())?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?;
    temp.persist(dir.join(name))?;
    Ok(())
}
fn publish_json(dir: &Path, name: &str, v: &Value) -> Result<()> {
    publish(dir, name, &format!("{v}\n"))
}
fn relative(value: &Value) -> Option<String> {
    let s = value.as_str()?;
    if s.contains('\0') {
        return None;
    }
    let p = Path::new(s).strip_prefix("/var/lib/canary-brain").ok()?;
    if p.as_os_str().is_empty() || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return None;
    }
    Some(p.components().collect::<PathBuf>().to_str()?.to_owned())
}
fn settings(path: &Path) -> Result<Value> {
    let data: Value = serde_json::from_str(&read(path, 1024 * 1024)?)?;
    if !data.is_object() {
        return Err("invalid settings".into());
    }
    Ok(data)
}
fn sources(dir: &Path, config: &Path) -> Result<Value> {
    let worker = match settings(&config.join("worker.json")) {
        Ok(w) => w,
        Err(e) => {
            withdraw(&dir.join("snapshot-sources.json"))?;
            return Err(e);
        }
    };
    let state = relative(&worker["state_file"]);
    let budget = if worker["budget_file"].is_null() {
        state.clone()
    } else {
        relative(&worker["budget_file"])
    };
    if let Err(e) = publish_json(
        dir,
        "snapshot-sources.json",
        &json!({"version":1,"state_file":state,"budget_file":budget}),
    ) {
        withdraw(&dir.join("snapshot-sources.json"))?;
        return Err(e);
    }
    Ok(worker)
}
fn select(data: &Value, keys: &[&str]) -> Value {
    let mut out = json!({});
    for &k in keys {
        if let Some(v) = data.get(k).filter(|v| !v.is_object() && !v.is_array()) {
            out[k] = v.clone();
        }
    }
    out
}
fn prepare(dir: &Path, config: &Path) -> Result<()> {
    let worker = sources(dir, config)?;
    let server = settings(&config.join("server.json"))?;
    let mut visible = select(
        &worker,
        &[
            "mode",
            "provider",
            "monthly_usd",
            "awake_autonomy",
            "max_awake_bots",
            "awake_model_interval_seconds",
        ],
    );
    if worker["gateway"].is_object() {
        visible["gateway"] = select(
            &worker["gateway"],
            &["provider", "effective_model", "decision_api"],
        );
    }
    publish_json(dir, "worker-public.json", &visible)?;
    publish_json(
        dir,
        "server-public.json",
        &select(&server, &["awake_autonomy_percent"]),
    )
}
fn stamp(s: &str) -> Option<i64> {
    Some(DateTime::parse_from_rfc3339(s).ok()?.timestamp_micros())
}
fn rows(log: &str) -> impl Iterator<Item = (i64, &str)> {
    log.lines().filter_map(|line| {
        let (ts, msg) = line.split_once(' ')?;
        if !ts.ends_with('Z') {
            return None;
        }
        Some((stamp(ts)?, msg))
    })
}
fn census(previous: &str, log: &str, now: i64) -> String {
    let mut best = None;
    for (at, text) in rows(previous).chain(rows(log)) {
        if at <= 0 || at > now + 10_000_000 {
            continue;
        }
        let Some(pos) = text
            .rfind("[BotPopulation]")
            .max(text.rfind("[BotHibernation]"))
        else {
            continue;
        };
        let message = text[pos..].trim_end();
        let Some(counts) = parse_census(message) else {
            continue;
        };
        let current = now - at <= 120_000_000;
        let rank = (
            current,
            if current {
                counts["version"].as_u64().unwrap_or(0)
            } else {
                0
            },
            at,
        );
        if best.is_none_or(|(key, _)| rank > key) {
            best = Some((rank, message));
        }
    }
    let Some(((_, _, at), message)) = best else {
        return String::new();
    };
    let dt = DateTime::<Utc>::from_timestamp_micros(at).unwrap();
    let precision = if at % 1_000_000 == 0 {
        SecondsFormat::Secs
    } else {
        SecondsFormat::Micros
    };
    format!("{} {message}\n", dt.to_rfc3339_opts(precision, true))
}
fn progress(dir: &Path, log: &str, started: i64, now: i64) -> Result<()> {
    let path = dir.join("progress-65001.json");
    if started <= 0 {
        return Ok(withdraw(&path)?);
    }
    let save = Regex::new(
        r"^(?:\[[0-9:. -]+\] \[info\] )?\[ProgressSave\] guid=65001 level=[1-9][0-9]{0,9} xp=([0-9]{1,20})$",
    )?;
    let (mut first, mut last, mut saved, mut xp) = (now, 0, 0, 0_u64);
    for (at, msg) in rows(log).filter(|(at, _)| started <= *at && *at <= now) {
        first = first.min(at);
        last = last.max(at);
        if at >= saved
            && let Some(c) = save.captures(msg.trim_end())
            && let Ok(value) = c[1].parse()
        {
            saved = at;
            xp = value;
        }
    }
    let sec = |t: i64| t as f64 / 1e6;
    if last > 0
        && saved == 0
        && let Ok(raw) = read(&path, 512)
        && let Ok(v) = serde_json::from_str::<Value>(&raw)
        && v["started_at"].as_f64() == Some(sec(started))
        && let (Some(through), Some(time), Some(value)) = (
            v["through"].as_f64(),
            v["saved_at"].as_f64(),
            v["xp"].as_u64(),
        )
        && (sec(first)..=sec(last)).contains(&through)
        && (sec(started)..=through).contains(&time)
    {
        saved = (time * 1e6).round() as i64;
        xp = value;
    }
    if saved == 0 || now - last > 45_000_000 {
        return Ok(withdraw(&path)?);
    }
    publish_json(
        dir,
        "progress-65001.json",
        &json!({"started_at":sec(started),"through":sec(last),"saved_at":sec(saved),"xp":xp}),
    )
}
fn docker(args: &[&str]) -> Result<String> {
    let out = Command::new("timeout")
        .args(["-k", "1s", "7s", "docker"])
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err("docker read failed".into());
    }
    let mut buf = out.stdout;
    buf.extend(out.stderr);
    Ok(String::from_utf8_lossy(&buf).into_owned())
}
fn tick(dir: &Path, config: &Path) -> Result<()> {
    let manifest = sources(dir, config);
    if docker(&[
        "inspect",
        "--format",
        "{{.State.Running}}",
        "canary-bots-wsl-monitor-1",
    ])?
    .trim()
        != "true"
    {
        return Err("monitor stopped".into());
    }
    let logs = docker(&["logs", "--timestamps", "--tail", "350", GAME])?;
    let boot = docker(&[
        "inspect",
        "--format",
        "{{if .State.Running}}{{.State.StartedAt}}{{end}}",
        GAME,
    ]);
    let start = boot
        .as_ref()
        .ok()
        .and_then(|s| stamp(s.trim()))
        .unwrap_or(0);
    let previous = read(&dir.join("population.log"), 512).unwrap_or_default();
    let now = Utc::now().timestamp_micros();
    let receipt = progress(dir, &logs, start, now);
    publish(dir, "population.log", &census(&previous, &logs, now))?;
    receipt?;
    boot?;
    manifest?;
    Ok(())
}
fn run() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let (mut directory, mut config, mut init, mut once) = (None, None, false, false);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--directory") => {
                directory = Some(PathBuf::from(args.next().ok_or("missing directory")?))
            }
            Some("--config-dir") => {
                config = Some(PathBuf::from(args.next().ok_or("missing config")?))
            }
            Some("--prepare") => init = true,
            Some("--once") => once = true,
            _ => {
                return Err(
                    "expected --directory DIR [--config-dir DIR] [--prepare | --once]".into(),
                );
            }
        }
    }
    if init && once {
        return Err("incompatible modes".into());
    }
    let dir = directory.ok_or("missing --directory")?;
    let config = config.unwrap_or_else(|| dir.join("../config"));
    fs::create_dir_all(&dir)?;
    let lock = OpenOptions::new()
        .create(true)
        .append(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(dir.join("population.lock"))?;
    lock.try_lock()?;
    if init {
        return prepare(&dir, &config);
    }
    loop {
        let result = tick(&dir, &config);
        if once {
            return result;
        }
        if result.is_err() {
            eprintln!("Census update incomplete");
        }
        thread::sleep(Duration::from_secs(15));
    }
}
fn main() -> Result<()> {
    run()
}

#[cfg(test)]
mod tests {
    use super::*;
    const LEGACY: &str = "[BotHibernation] 2 bots: hibernated=1 awake=1";
    const LIVE: &str = "[BotPopulation] v2 registered=2 active=2 awake=1 hibernated=1 materialized=1 humans=0 watched_bots=0 viewers=0 anchors=0";
    #[test]
    fn census_precedence_outage_age_and_redaction() {
        let a = "2026-12-01T12:00:00Z";
        let t = stamp(a).unwrap();
        let v2 = format!("{a} sensitive {LIVE}\n");
        let v1 = format!("2026-12-01T12:00:01Z {LEGACY}\n");
        let prev = census("", &v2, t);
        assert_eq!(prev, format!("{a} {LIVE}\n"));
        assert_eq!(census(&prev, &v1, t + 120_000_000), prev);
        assert_eq!(census(&prev, &v1, t + 121_000_000), v1);
        let down = "2026-12-01T12:00:02Z [BotPopulation] v2 unavailable\n";
        assert_eq!(census(&prev, down, t + 3_000_000), down);
        assert_eq!(census("", &v2.replace("awake=1", "awake=2"), t), "");
        assert_eq!(census("", &v2, t - 11_000_000), "");
        assert_eq!(census(&prev, "unrelated", t + 121_000_000), prev);
    }

    #[test]
    fn progress_cannot_cross_boot_gap_or_stale_tail() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let d = dir.path();
        let p = d.join("progress-65001.json");
        let boot = stamp("2026-12-01T12:00:00Z").unwrap();
        let save = "2026-12-01T12:00:08Z [ProgressSave] guid=65001 level=157 xp=720";
        let tail = "2026-12-01T12:00:12Z tick";
        let data = format!("{save}\n{tail}");
        let now = boot + 20_000_000;
        progress(d, &data, boot, now)?;
        progress(d, tail, boot, now)?;
        assert_eq!(settings(&p)?["xp"], 720);
        progress(d, tail, boot + 9_000_000, now)?;
        assert!(!p.exists());
        progress(d, &data, boot, now)?;
        progress(d, "2026-12-01T12:00:15Z other", boot, now)?;
        assert!(!p.exists());
        for invalid in [
            format!("{save} FAILED"),
            save.replace("65001", "65002"),
            save.replace("[ProgressSave]", "secret [ProgressSave]"),
        ] {
            progress(d, &invalid, boot, now)?;
            assert!(!p.exists());
        }
        progress(d, &data, boot, boot + 58_000_000)?;
        assert!(!p.exists());
        Ok(())
    }

    #[test]
    fn publish_restricts_settings_and_removes_invalid_sources() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let d = dir.path();
        let worker = d.join("worker.json");
        let manifest = d.join("snapshot-sources.json");
        fs::write(
            d.join("server.json"),
            r#"{"awake_autonomy_percent":50,"password":"secret"}"#,
        )?;
        fs::write(
            &worker,
            r#"{"gateway":{"provider":"local","token":"secret"},"mode":"test","state_file":"/var/lib/canary-brain/x.db","budget_file":"/var/lib/canary-brain/../secret"}"#,
        )?;
        prepare(d, d)?;
        assert_eq!(
            settings(&manifest)?,
            json!({"version":1,"state_file":"x.db","budget_file":null})
        );
        assert_eq!(
            settings(&d.join("worker-public.json"))?,
            json!({"gateway":{"provider":"local"},"mode":"test"})
        );
        assert_eq!(
            settings(&d.join("server-public.json"))?,
            json!({"awake_autonomy_percent":50})
        );
        fs::write(&worker, "{}")?;
        sources(d, d)?;
        assert!(settings(&manifest)?["state_file"].is_null());
        fs::write(&worker, "bad")?;
        assert!(sources(d, d).is_err());
        assert!(!manifest.exists());
        Ok(())
    }
}
