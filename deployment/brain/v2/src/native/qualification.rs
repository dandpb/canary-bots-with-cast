use crate::{Observation, identifier};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

type Packet = Result<Value, String>;

fn defaults(value: &mut Value, fields: Value) {
    if let Value::Object(fields) = fields
        && let Some(dst) = value.as_object_mut()
    {
        for (k, v) in fields {
            dst.entry(k).or_insert(v);
        }
    }
}

/// Fill protocol defaults before comparing retransmissions or recording evidence.
fn observation(packet: &Value) -> Packet {
    let o: Observation =
        serde_json::from_value(packet.clone()).map_err(|_| "invalid_observation")?;
    if !o.valid() {
        return Err("invalid_observation".into());
    }
    serde_json::to_value(o).map_err(|_| "invalid_observation".into())
}

fn base(
    packet: &Value,
    kind: &str,
    optional: Value,
    integers: &[&str],
    strings: &[&str],
    other: &[&str],
) -> Packet {
    let mut p = packet.clone();
    defaults(&mut p, json!({"type":kind,"version":1}));
    defaults(&mut p, optional);
    if p.as_object()
        .is_none_or(|obj| obj.len() != 4 + integers.len() + strings.len() + other.len())
        || p["type"] != kind
        || p["version"] != 1
        || p["world"].as_str().is_none_or(|w| !identifier(w))
        || p["bot_id"].as_u64().unwrap_or_default() == 0
        || integers.iter().any(|k| p[*k].as_u64().is_none())
        || strings
            .iter()
            .any(|k| p[*k].as_str().is_none_or(|s| s.chars().count() > 80))
        || other.iter().any(|k| p.get(*k).is_none())
    {
        return Err(format!("invalid {kind}"));
    }
    Ok(p)
}

pub fn telemetry(packet: &Value) -> Packet {
    let p = base(
        packet,
        "telemetry",
        json!({"model_owned":false,"run_nonce":""}),
        &["sequence", "captured_ms", "deaths"],
        &["phase", "run_nonce"],
        &["model_owned"],
    )?;
    if !p["model_owned"].is_boolean()
        || !matches!(
            p["phase"].as_str(),
            Some("alive" | "dead" | "unavailable" | "hibernated")
        )
    {
        return Err("invalid_telemetry".into());
    }
    Ok(p)
}
pub fn telemetry_status(packet: &Value) -> Packet {
    let p = base(
        packet,
        "telemetry_status",
        json!({"fence_nonce":"","fault":""}),
        &[
            "captured_ms",
            "issued_sequence",
            "accepted_sequence",
            "pending_frames",
            "pending_bytes",
            "overflow_frames",
            "discarded_frames",
        ],
        &["fence_nonce", "fault"],
        &[],
    )?;
    let delta = number(&p, "issued_sequence").checked_sub(number(&p, "accepted_sequence"));
    if (p["pending_frames"] == 0) != (p["pending_bytes"] == 0)
        || delta < p["pending_frames"].as_u64()
    {
        return Err("inconsistent telemetry delivery counters".into());
    }
    Ok(p)
}
pub fn admission(packet: &Value) -> Packet {
    let mut p = base(
        packet,
        "telemetry_admitted",
        Value::Null,
        &["begin_sequence", "captured_ms", "deaths"],
        &["nonce", "source", "fault"],
        &["observation", "source_dirty"],
    )?;
    let o = observation(&p["observation"])?;
    if p["begin_sequence"] == 0
        || p["nonce"] == ""
        || !p["source_dirty"].is_boolean()
        || p["source"].as_str().is_none_or(|s| {
            s.len() != 40
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
        || o["world"] != p["world"]
        || o["bot"]["id"] != p["bot_id"]
        || o["captured_ms"] != p["captured_ms"]
        || o["bot"]["alive"] != true
    {
        return Err("inconsistent admission baseline".into());
    }
    p["observation"] = o;
    Ok(p)
}

/// Numeric access is confined to validated wire packets.
pub(super) fn number(p: &Value, k: &str) -> u64 {
    p[k].as_u64().expect("validated native integer")
}

fn fingerprint(p: &Value) -> [u8; 32] {
    Sha256::digest(crate::recording::canonical(p).as_bytes()).into()
}

/// A single contiguous interval. No eviction, retry resets or process restoration.
pub struct Qualification {
    admitted: Value,
    horizon_ms: u64,
    failure: Option<&'static str>,
    deaths: u64,
    frames: Vec<Value>,
    captured: u64,
    observations: HashMap<u64, [u8; 32]>,
    latest: (u64, u64),
    horizon: Option<Value>,
}
impl Qualification {
    pub fn new(
        packet: &Value,
        nonce: &str,
        world: &str,
        bot: u64,
        source: &str,
        horizon_ms: u64,
    ) -> Result<Self, String> {
        let a = admission(packet)?;
        if a["nonce"] != nonce
            || a["world"] != world
            || a["bot_id"] != bot
            || a["source"] != source
            || a["source_dirty"] != false
            || a["fault"] != ""
        {
            return Err("admission identity or native fault".into());
        }
        let captured = number(&a, "captured_ms");
        let sequence = number(&a["observation"], "sequence");
        Ok(Self {
            horizon_ms: horizon_ms.max(1_800_000),
            failure: None,
            deaths: 0,
            frames: Vec::new(),
            captured,
            observations: HashMap::from([(sequence, fingerprint(&a["observation"]))]),
            latest: (sequence, captured),
            horizon: None,
            admitted: a,
        })
    }
    pub fn failure(&self) -> Option<&'static str> {
        self.failure
    }
    pub fn horizon(&self) -> Option<&Value> {
        self.horizon.as_ref()
    }
    pub fn deaths(&self) -> u64 {
        self.deaths
    }
    pub fn frame(&self, seq: u64) -> Option<&Value> {
        let index = seq.checked_sub(number(&self.admitted, "begin_sequence"))?;
        self.frames.get(usize::try_from(index).ok()?)
    }
    pub fn abort(&mut self, reason: &'static str) {
        self.failure.get_or_insert(reason);
    }
    pub fn retry(&mut self, packet: &Value) {
        if admission(packet).as_ref().ok() != Some(&self.admitted) {
            self.abort("admission_changed")
        }
    }
    pub fn telemetry(&mut self, packet: &Value) {
        if self.failure.is_some() {
            return;
        }
        let Ok(p) = telemetry(packet) else {
            return self.abort("invalid_telemetry");
        };
        let a = &self.admitted;
        if p["world"] != a["world"] || p["bot_id"] != a["bot_id"] {
            return self.abort("identity_changed");
        }
        let seq = number(&p, "sequence");
        let Some(index) = seq.checked_sub(number(a, "begin_sequence")) else {
            return;
        };
        if let Some(seen) = self.frame(seq) {
            if seen != &p {
                self.abort("telemetry_changed")
            }
            return;
        }
        if index != self.frames.len() as u64 {
            return self.abort("telemetry_gap");
        }
        if index == 0
            && (p["run_nonce"] != a["nonce"]
                || p["captured_ms"] != a["captured_ms"]
                || p["deaths"] != a["deaths"]
                || p["phase"] != "alive")
        {
            return self.abort("invalid_boundary");
        }
        if index > 0 && p["run_nonce"] != "" {
            return self.abort("unexpected_boundary");
        }
        let captured = number(&p, "captured_ms");
        let Some(deaths) = number(&p, "deaths").checked_sub(number(a, "deaths")) else {
            return self.abort("native_regression");
        };
        if captured < self.captured || deaths < self.deaths {
            return self.abort("native_regression");
        }
        if p["phase"] == "unavailable" || p["phase"] == "hibernated" {
            return self.abort("bot_unavailable");
        }
        if index >= 8192 {
            return self.abort("coverage_limit");
        }
        self.captured = captured;
        self.deaths = deaths;
        self.frames.push(p);
    }
    pub fn observe(&mut self, packet: &Value) {
        if self.failure.is_some() {
            return;
        }
        let Ok(p) = observation(packet) else {
            return self.abort("invalid_observation");
        };
        let a = &self.admitted;
        if p["world"] != a["world"] || p["bot"]["id"] != a["bot_id"] {
            return self.abort("identity_changed");
        }
        let seq = number(&p, "sequence");
        let hash = fingerprint(&p);
        if let Some(seen) = self.observations.get(&seq) {
            if *seen != hash {
                self.abort("observation_changed")
            }
            return;
        }
        if seq < number(&a["observation"], "sequence") {
            return;
        }
        if seq <= self.latest.0 {
            return self.abort("observation_regression");
        }
        let captured = number(&p, "captured_ms");
        if captured < self.latest.1 {
            return self.abort("native_regression");
        }
        if self.observations.len() >= 8192 {
            return self.abort("observation_coverage_limit");
        }
        self.observations.insert(seq, hash);
        self.latest = (seq, captured);
        if self.horizon.is_none() && captured - number(a, "captured_ms") >= self.horizon_ms {
            self.horizon = Some(p)
        }
    }
    pub fn complete(&mut self, packet: Option<&Value>) -> bool {
        let Some(packet) = packet else { return false };
        if self.failure.is_some() {
            return false;
        }
        let Ok(p) = telemetry_status(packet) else {
            self.abort("invalid_watermark");
            return false;
        };
        let a = &self.admitted;
        if p["world"] != a["world"]
            || p["bot_id"] != a["bot_id"]
            || p["overflow_frames"] != 0
            || p["discarded_frames"] != 0
            || p["fault"] != ""
        {
            self.abort("terminal_fault");
            return false;
        }
        self.horizon.as_ref().is_some_and(|o| {
            number(&p, "captured_ms") >= self.captured.max(number(o, "captured_ms"))
        }) && p["pending_frames"] == 0
            && p["issued_sequence"] == p["accepted_sequence"]
            && self
                .frames
                .last()
                .is_some_and(|last| p["issued_sequence"] == last["sequence"])
    }
}
