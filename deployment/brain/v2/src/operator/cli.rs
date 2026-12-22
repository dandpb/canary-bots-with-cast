use super::{OperatorServer, monitor_details};
use crate::monitor::{
    Analytics, MonitorConfig, load_configuration, local_supervision_url, run_snapshot,
};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

const HELP: &str = "Monitor local de Canary em modo leitura

canary-monitor --state SQLITE [--ledger SQLITE] [--history SQLITE]
  [--worker-config JSON] [--game-config JSON] [--hunt-catalog CSV]
  [--snapshot-max-age SEGUNDOS] [--budget-usd 1..50]
  [--host 127.0.0.1|0.0.0.0] [--port 8092]
  [--game-status-host 127.0.0.1|localhost|game] [--game-status-port 7173]
  [--world-map-url URL] [--game-logs CAMINHO] [--cast-endpoint URL]
  [--replay SQLITE] [--supervision-url URL]

canary-monitor snapshot ORIGEM DESTINO [--sources JSON --ledger SQLITE]";

// Docker may restart both containers concurrently after a host restart.
// Only a missing published snapshot is transient. Never create a database,
// accept a directory or relax the freshness check in Analytics.
fn wait_for_state(path: &Path, snapshot: bool, mut sleep: impl FnMut()) -> Result<(), String> {
    let retries = if snapshot { 40 } else { 0 };
    for attempt in 0..=retries {
        match std::fs::metadata(path) {
            Ok(entry) if entry.is_file() => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && attempt < retries => sleep(),
            _ => break,
        }
    }
    Err("monitor database unavailable".into())
}

pub(super) fn configured_server(args: &[String]) -> Result<(OperatorServer, String), String> {
    let mut config = MonitorConfig::default();
    let mut host = "127.0.0.1";
    let mut port = 8092_u16;
    let mut status_host = None;
    let mut status_port = 7173_u16;
    let mut budget = None;
    let mut worker = Value::Null;
    let mut game = Value::Null;
    let mut replay: Option<PathBuf> = None;
    let mut cast_endpoint = None;
    let mut supervision_url = None;
    let mut args = args.iter().map(String::as_str);
    while let Some(flag) = args.next() {
        let (key, value) = match flag.split_once('=') {
            Some(pair) => pair,
            None => (
                flag,
                args.next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or("missing argument")?,
            ),
        };
        match key {
            "--state" => config.state = value.into(),
            "--ledger" => config.ledger = Some(value.into()),
            "--history" => config.history = Some(value.into()),
            "--game-logs" => config.game_logs = Some(value.into()),
            "--worker-config" => worker = load_configuration(Path::new(value))?,
            "--game-config" => game = load_configuration(Path::new(value))?,
            "--hunt-catalog" => config.hunt_catalog = Some(value.into()),
            "--snapshot-max-age" => {
                let age = value.parse().map_err(|_| "invalid age")?;
                if age <= 0 {
                    return Err("invalid snapshot max age".into());
                }
                config.snapshot_max_age = Some(age);
            }
            "--budget-usd" => budget = Some(value.parse::<i64>().map_err(|_| "invalid budget")?),
            "--host" if matches!(value, "127.0.0.1" | "0.0.0.0") => host = value,
            "--port" => port = value.parse().map_err(|_| "invalid port")?,
            "--game-status-host" if matches!(value, "127.0.0.1" | "localhost" | "game") => {
                status_host = Some(value.to_owned())
            }
            "--game-status-port" => {
                status_port = value.parse().map_err(|_| "invalid game status port")?
            }
            "--world-map-url" => config.world_map_url = Some(value.to_owned()),
            "--cast-endpoint" => cast_endpoint = Some(value.to_owned()),
            "--replay" => replay = Some(value.into()),
            "--supervision-url" => supervision_url = Some(local_supervision_url(value)?),
            _ => return Err("invalid monitor argument".into()),
        }
    }
    if port < 1024 || status_port == 0 {
        return Err("port out of range".into());
    }
    if budget.is_none() && !worker["monthly_usd"].is_null() {
        budget = Some(worker["monthly_usd"].as_i64().ok_or("invalid budget")?);
    }
    if let Some(usd) = budget {
        if !(1..=50).contains(&usd) {
            return Err("invalid budget".into());
        }
        config.cap_nanousd = Some(usd * 1_000_000_000);
    }
    wait_for_state(&config.state, config.snapshot_max_age.is_some(), || {
        std::thread::sleep(std::time::Duration::from_millis(250));
    })?;
    config.status_address = status_host.map(|name| (name, status_port));
    // A missing separate ledger is recoverable; preserve its explicit path.
    let mut server = OperatorServer::new(port).with_monitor(
        Arc::new(Analytics::new(config)?),
        monitor_details(&worker, &game),
    );
    server.replay = replay;
    server.cast_endpoint = cast_endpoint;
    server.supervision_url = supervision_url;
    Ok((server, host.into()))
}

pub fn run_monitor(args: &[String]) -> Result<(), String> {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        println!("{HELP}");
        return Ok(());
    }
    if args.first().is_some_and(|arg| arg == "snapshot") {
        return run_snapshot(&args[1..]);
    }
    let (server, host) = configured_server(args)?;
    let handle = server.start(&host)?;
    println!(
        "Observatório Canary em http://127.0.0.1:{}/monitor",
        handle.port
    );
    handle.wait()
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn waits_for_first_snapshot_only() {
        let root = tempfile::tempdir().unwrap();
        let state = root.path().join("snapshot.sqlite3");
        assert!(wait_for_state(&state, false, || panic!("direct database")).is_err());
        assert!(wait_for_state(root.path(), true, || panic!("directory")).is_err());
        for arg in ["--snapshot-max-age=0", "--snapshot-max-age=-1"] {
            let result =
                configured_server(&[format!("--state={}", state.display()), arg.to_owned()]);
            assert!(matches!(result,Err(e) if e=="invalid snapshot max age"));
        }
        let mut waits = 0;
        assert!(wait_for_state(&state, true, || waits += 1).is_err());
        assert_eq!(waits, 40);
        assert!(!state.exists());
        let mut attempts = 0;
        wait_for_state(&state, true, || {
            attempts += 1;
            if attempts == 2 {
                std::fs::File::create(&state).unwrap();
            }
        })
        .unwrap();
        assert_eq!(attempts, 2);
        wait_for_state(&state, true, || panic!("already present")).unwrap();
    }
}
