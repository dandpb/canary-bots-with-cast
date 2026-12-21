use super::telemetry_status;
use serde_json::{Value, json};
use std::collections::HashMap;

/// First quiescent producer watermark at or beyond the frozen observation.
pub struct TelemetryTail {
    pub observation: Value,
    pub deadline: f64,
    pub required_sequence: Option<u64>,
    pub cutoff: Option<Value>,
}
impl TelemetryTail {
    pub fn new(observation: Value, deadline: f64) -> Self {
        Self {
            observation,
            deadline,
            required_sequence: None,
            cutoff: None,
        }
    }
    pub fn confirm(
        &mut self,
        status: Option<&Value>,
        received: Option<(&str, u64)>,
        invalid: bool,
    ) -> bool {
        let Some(status) = status.and_then(|p| telemetry_status(p).ok()) else {
            return false;
        };
        let obs = &self.observation;
        if invalid
            || status["world"] != obs["world"]
            || status["bot_id"] != obs["bot"]["id"]
            || status["overflow_frames"] != 0
            || status["discarded_frames"] != 0
            || status["fault"] != ""
        {
            return false;
        }
        if self.required_sequence.is_none() {
            if status["captured_ms"].as_u64() < obs["captured_ms"].as_u64()
                || obs["captured_ms"].as_u64().is_none()
                || status["pending_frames"] != 0
                || status["issued_sequence"] == 0
                || status["issued_sequence"] != status["accepted_sequence"]
            {
                return false;
            }
            self.required_sequence = status["issued_sequence"].as_u64();
            self.cutoff = Some(status);
        }
        received
            .is_some_and(|(world, n)| obs["world"] == world && Some(n) >= self.required_sequence)
    }
}

pub struct Stops {
    pub horizon: f64,
    pub proposal_seconds: f64,
    pub stall_seconds: f64,
    pub stale_seconds: f64,
    pub deaths_limit: u64,
    pub model: bool,
    pub start: Option<f64>,
    pub last: Option<f64>,
    pub progress_at: Option<f64>,
    pub signature: Option<Value>,
    pub opportunity: Option<f64>,
    pub world: Option<String>,
    pub deaths_base: Option<u64>,
    pub native_start_ms: Option<u64>,
    pub native_last_ms: Option<u64>,
    pub cutoff_ms: Option<u64>,
    pub cutoff_reason: Option<String>,
    pub deaths: u64,
    pub reason: Option<String>,
    pub sequences: HashMap<String, u64>,
}

impl Default for Stops {
    fn default() -> Self {
        Self {
            horizon: 1800.,
            proposal_seconds: 30.,
            stall_seconds: 600.,
            stale_seconds: 5.,
            deaths_limit: 3,
            model: true,
            start: None,
            last: None,
            progress_at: None,
            signature: None,
            opportunity: None,
            world: None,
            deaths_base: None,
            native_start_ms: None,
            native_last_ms: None,
            cutoff_ms: None,
            cutoff_reason: None,
            deaths: 0,
            reason: None,
            sequences: HashMap::new(),
        }
    }
}
impl Stops {
    /// Only validated packets enter this policy. Receipt time is monotonic seconds.
    pub fn observe(&mut self, packet: &Value, now: f64) {
        let (Some(world), Some(kind)) = (packet["world"].as_str(), packet["type"].as_str()) else {
            return;
        };
        if self.world.as_deref().is_some_and(|w| w != world) {
            self.reason = Some("world_changed".into())
        }
        self.world = Some(world.to_owned());
        if let Some(sequence) = packet["sequence"].as_u64() {
            if self.sequences.get(kind).is_some_and(|s| *s >= sequence) {
                return;
            }
            self.sequences.insert(kind.into(), sequence);
        }
        let captured = packet["captured_ms"].as_u64();
        if kind == "telemetry" {
            if self
                .cutoff_ms
                .is_some_and(|c| captured.is_some_and(|ms| ms > c))
            {
                return;
            }
            if let Some(value) = packet["deaths"].as_u64() {
                let base = *self.deaths_base.get_or_insert(value);
                self.deaths = self.deaths.max(value.saturating_sub(base))
            }
            return;
        }
        if kind != "observation" {
            return;
        }
        self.start.get_or_insert(now);
        self.last = Some(now);
        if self.cutoff_ms.is_some() {
            return;
        }
        self.native_last_ms = captured;
        let bot = &packet["bot"];
        let signature = json!([
            bot["position"],
            bot["xp"],
            bot["potions"],
            bot["objective_defeats"].as_u64().unwrap_or_default()
        ]);
        if self.signature.as_ref() != Some(&signature) {
            self.signature = Some(signature);
            self.progress_at = Some(now);
        }
        if bot["objective_running"] == true
            || bot["alive"] != true
            || packet["autonomous"] != true
            || packet["actions"]
                .as_array()
                .is_none_or(|a| a.iter().filter(|x| x["action"] != "hold").count() < 2)
        {
            self.opportunity = None;
        }
    }
    pub fn freeze_window(&mut self, captured_ms: u64, now: f64) {
        if self.cutoff_ms.is_none() {
            self.cutoff_reason = self
                .check(now)
                .filter(|r| *r != "completed")
                .map(String::from);
            self.cutoff_ms = Some(captured_ms);
        }
    }
    pub fn decision(&mut self, data: &Value, now: f64) {
        if !self.model || self.cutoff_ms.is_some() {
            return;
        }
        match data["phase"].as_str() {
            Some("requested")
                if data["observation"]["actions"]
                    .as_array()
                    .is_some_and(|a| a.len() > 1) =>
            {
                self.opportunity.get_or_insert(now);
            }
            Some("requested" | "selected") => self.opportunity = None,
            _ => {}
        }
    }
    pub fn check(&self, now: f64) -> Option<&str> {
        if self.reason.is_some() {
            return self.reason.as_deref();
        }
        let start = self.start?;
        if self.last.is_some_and(|t| now - t > self.stale_seconds) {
            return Some("observation_stale");
        }
        if self.deaths >= self.deaths_limit {
            return Some("deaths_limit");
        }
        if self.cutoff_ms.is_some() {
            return self.cutoff_reason.as_deref().or(Some("completed"));
        }
        if self
            .progress_at
            .is_some_and(|t| now - t >= self.stall_seconds)
        {
            return Some("stalled");
        }
        if self
            .opportunity
            .is_some_and(|t| now - t > self.proposal_seconds)
        {
            return Some("proposal_timeout");
        }
        let done = if let Some(base) = self.native_start_ms {
            self.native_last_ms.is_some_and(|ms| {
                ms.saturating_sub(base) as f64 >= (self.horizon * 1000.).max(1_800_000.)
            })
        } else {
            self.last.is_some_and(|t| t - start >= self.horizon)
        };
        done.then_some("completed")
    }
}
