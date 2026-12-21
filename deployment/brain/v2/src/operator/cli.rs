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
                config.snapshot_max_age = Some(value.parse().map_err(|_| "invalid age")?)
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
    if !config.state.is_file() {
        return Err("monitor database unavailable".into());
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
