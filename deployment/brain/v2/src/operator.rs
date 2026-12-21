//! Local HTTP console for supervision, replay and read-only monitoring.
//! Only worker-owned code consumes control requests and mutates game state.
mod cli;
mod http;
mod routes;
#[cfg(test)]
mod tests;

pub use cli::run_monitor;
pub use http::OperatorServerHandle;

use crate::monitor::Analytics;
use regex::Regex;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, mpsc};
use std::time::{Duration, Instant};

/// Project public model identity and rollout settings, never the complete configuration.
pub fn monitor_details(worker: &Value, game: &Value) -> Value {
    static PRINTABLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[\p{L}\p{M}\p{N}\p{P}\p{S} ]+$").unwrap());
    let mut public = json!({});
    if matches!(worker["mode"].as_str(), Some("active" | "shadow")) {
        public["mode"] = worker["mode"].clone();
    }
    let provider = worker["provider"].as_str();
    if matches!(provider, Some("openai" | "litellm" | "native" | "fake")) {
        public["provider"] = worker["provider"].clone();
    }
    if provider == Some("openai") {
        public["model"] = json!(crate::providers::MODEL);
        public["upstream_provider"] = json!("openai");
        public["decision_api"] = json!("decisions");
    } else if provider == Some("litellm") {
        for (name, key) in [
            ("model", "effective_model"),
            ("upstream_provider", "provider"),
            ("decision_api", "decision_api"),
        ] {
            if let Some(text) = worker["gateway"][key]
                .as_str()
                .filter(|s| s.chars().take(97).count() <= 96 && PRINTABLE.is_match(s))
            {
                public[name] = json!(text);
            }
        }
    }
    for key in ["max_awake_bots", "awake_model_interval_seconds"] {
        if worker[key].is_i64() || worker[key].is_u64() {
            public[key] = worker[key].clone();
        }
    }
    if worker["awake_autonomy"].is_boolean() {
        public["awake_autonomy"] = worker["awake_autonomy"].clone();
    }
    if let Some(percent @ 0..=100) = game["awake_autonomy_percent"].as_u64() {
        public["awake_autonomy_percent"] = json!(percent);
    }
    public
}

#[derive(Debug)]
pub enum OperatorAction {
    View,
    Samples(u64),
    Command(u64, String, Value),
    Chat(u64, String, bool),
}

/// Worker must discard expired requests. Only send a public validation message
/// as Err for command/chat conflicts. Drop the sender on internal errors.
pub struct OperatorRequest {
    pub action: OperatorAction,
    pub reply: mpsc::Sender<Result<Value, String>>,
    pub deadline: Instant,
}

pub struct OperatorControl(mpsc::SyncSender<OperatorRequest>);

pub struct OperatorServer {
    port: u16,
    control: Option<OperatorControl>,
    token: String,
    busy: Mutex<BTreeSet<u64>>,
    monitor: Option<Arc<Analytics>>,
    configuration: Value,
    cast_endpoint: Option<String>,
    supervision_url: Option<String>,
    replay: Option<PathBuf>,
    replay_port: Option<String>,
    stop: AtomicBool,
}

impl OperatorServer {
    pub fn new(port: u16) -> Self {
        use rand::RngCore;
        let mut token = [0; 32];
        rand::rng().fill_bytes(&mut token);
        Self {
            port,
            control: None,
            token: token.iter().map(|b| format!("{b:02x}")).collect(),
            busy: Mutex::new(BTreeSet::new()),
            monitor: None,
            configuration: json!({}),
            cast_endpoint: None,
            supervision_url: None,
            replay: None,
            replay_port: None,
            stop: AtomicBool::new(false),
        }
    }

    pub fn channel() -> (OperatorControl, mpsc::Receiver<OperatorRequest>) {
        let (tx, rx) = mpsc::sync_channel(http::MAX_CONNECTIONS);
        (OperatorControl(tx), rx)
    }

    pub fn with_control(mut self, control: OperatorControl) -> Self {
        self.control = Some(control);
        self.supervision_url = Some("/".into());
        self
    }

    pub fn with_monitor(mut self, monitor: Arc<Analytics>, configuration: Value) -> Self {
        self.monitor = Some(monitor);
        self.configuration = configuration;
        self
    }

    pub fn with_replay(mut self, path: PathBuf) -> Self {
        self.replay = Some(path);
        self
    }

    pub fn with_replay_port(mut self, port: String) -> Self {
        self.replay_port = Some(port);
        self
    }

    pub fn with_cast_endpoint(mut self, endpoint: String) -> Self {
        self.cast_endpoint = Some(endpoint);
        self
    }

    fn ask(&self, action: OperatorAction, deadline: Instant) -> http::Result<Value> {
        use http::Response;
        if self.stop.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err(Response::internal());
        }
        let control = self.control.as_ref().ok_or_else(Response::internal)?;
        let (reply, rx) = mpsc::channel();
        let write = matches!(
            action,
            OperatorAction::Chat(..) | OperatorAction::Command(..)
        );
        control
            .0
            .try_send(OperatorRequest {
                action,
                reply,
                deadline,
            })
            .map_err(|_| Response::internal())?;
        while !self.stop.load(Ordering::Acquire) && Instant::now() < deadline {
            let interval = deadline
                .saturating_duration_since(Instant::now())
                .min(Duration::from_millis(100));
            match rx.recv_timeout(interval) {
                Ok(Ok(value)) => return Ok(value),
                Ok(Err(message)) if write => {
                    return Err(crate::supervision::public_conflict(&message)
                        .map_or_else(Response::internal, |msg| Response::error(409, msg)));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                _ => break,
            }
        }
        Err(Response::internal())
    }
}
