use super::{Qualification, Stops, qualification::number, telemetry_status};
use crate::recording::public_data;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
};
use uuid::Uuid;

/// Synchronous host boundary. Construct with model admission closed. The host
/// owns the recorder, store and monotonic clock. Dispatch bypasses this gate.
pub trait NativeHost {
    fn now(&self) -> f64;
    fn stops(&mut self) -> &mut Stops;
    fn send(&mut self, packet: Value);
    fn dispatch(&mut self, packet: Value) -> Result<(), String>;
    /// Reject previous attempts with "worker_restart", then durably record
    /// the admission and its store marker, with a bounded write timeout.
    fn admit(&mut self, admission: &Value) -> Result<(), String>;
    fn set_ready(&mut self);
    fn close_admission(&mut self);
    fn freeze_horizon(&mut self, observation: &Value) -> bool;
    fn delivery_invalid(&self) -> bool;
    fn record(&mut self, kind: &str, data: Value, key: &str);
}

pub struct SupervisedNative {
    source: String,
    bot: u64,
    horizon_ms: u64,
    pub nonce: String,
    pub fence_nonce: String,
    abort_gap_key: String,
    pub world: String,
    pub failure: Option<String>,
    pub admission: Option<Value>,
    qualification: Option<Qualification>,
    pub horizon: Option<Value>,
    pub terminal: Option<Value>,
    pub deadline: Option<f64>,
    pub ready: bool,
    pub confirmed: bool,
    buffer: VecDeque<Value>,
    peer: Option<(u64, u64, u32)>,
}
fn nonce() -> String {
    Uuid::new_v4().simple().to_string()
}
fn phase(mut p: Value, name: &str) -> Value {
    p["phase"] = json!(name);
    p
}
fn sample(o: &Value) -> Value {
    let mut p = public_data(o);
    if let Some(obj) = p.as_object_mut() {
        obj.remove("messages");
    }
    p
}
fn replay_frame(frame: &Value, cutoff: u64) -> Value {
    let mut data = frame.clone();
    let obj = data.as_object_mut().expect("validated telemetry");
    for key in ["version", "type", "world", "sequence", "bot_id"] {
        obj.remove(key);
    }
    let mut data = public_data(&data);
    data["world"] = frame["world"].clone();
    if number(frame, "captured_ms") > cutoff {
        json!({"phase":"post_horizon_telemetry","data":data})
    } else {
        data
    }
}

impl SupervisedNative {
    pub fn new(source: &str, bot: u64, horizon: f64) -> Self {
        Self {
            source: source.into(),
            bot,
            horizon_ms: (horizon * 1000.) as u64,
            nonce: nonce(),
            fence_nonce: nonce(),
            abort_gap_key: nonce(),
            world: String::new(),
            failure: None,
            admission: None,
            qualification: None,
            horizon: None,
            terminal: None,
            deadline: None,
            ready: false,
            confirmed: false,
            buffer: VecDeque::new(),
            peer: None,
        }
    }
    pub fn abort(&mut self, reason: &str, host: &mut impl NativeHost) {
        if self.failure.is_none() {
            self.failure = Some(reason.into());
            host.close_admission();
            host.stops().reason = self.failure.clone();
            host.record("gap", json!({"reason":reason}), &self.abort_gap_key);
        }
    }
    pub fn only_transport_gap(&self, events: &[Value]) -> bool {
        let mut gaps = events.iter().filter(|e| e["kind"] == "gap");
        self.failure.as_deref() == Some("native_transport_unconfirmed")
            && gaps.next().is_some_and(|e| e["key"] == self.abort_gap_key)
            && gaps.next().is_none()
    }
    pub fn check_peer(&mut self, path: &Path, host: &mut impl NativeHost) -> bool {
        if let Ok(info) = path.symlink_metadata()
            && info.file_type().is_socket()
        {
            let identity = (info.dev(), info.ino(), info.uid());
            if self.peer.is_none_or(|id| id == identity) {
                self.peer = Some(identity);
                return true;
            }
        }
        self.abort("native_peer_changed", host);
        false
    }
    pub fn request(&self) -> Option<Value> {
        if self.world.is_empty() || self.failure.is_some() || self.confirmed {
            return None;
        }
        if self.admission.is_none() {
            return Some(
                json!({"type":"telemetry_admit","version":1,"world":self.world,"bot_id":self.bot,"nonce":self.nonce}),
            );
        }
        self.horizon.as_ref().map(|_|json!({"type":"telemetry_fence","version":1,"world":self.world,"bot_id":self.bot,"nonce":self.fence_nonce,"admission_nonce":self.nonce}))
    }
    /// Serialized ingress. A reply can release the admission backlog and B can
    /// release queued observations. Process both without recursive callbacks.
    pub fn handle(&mut self, packet: Value, host: &mut impl NativeHost) {
        if self.failure.is_some() {
            return;
        }
        let mut queue = VecDeque::from([packet]);
        while let Some(p) = queue.pop_front() {
            match self.step(p, host) {
                Ok(true) => {
                    self.buffer.append(&mut queue);
                    std::mem::swap(&mut self.buffer, &mut queue);
                }
                Ok(false) => {}
                Err(reason) => {
                    self.abort(reason, host);
                    return;
                }
            }
        }
    }
    fn buffer(&mut self, p: Value) -> Result<bool, &'static str> {
        if self.buffer.len() >= 256 {
            return Err("native_admission_backlog");
        }
        self.buffer.push_back(p);
        Ok(false)
    }
    fn step(&mut self, p: Value, host: &mut impl NativeHost) -> Result<bool, &'static str> {
        const INVALID: &str = "native_admission_invalid";
        let kind = p["type"].as_str();
        if !self.world.is_empty() && p["world"] != self.world {
            return Err("world_changed");
        }
        if kind == Some("hello") {
            let caps = &p["capabilities"];
            if p["version"] != 1
                || p["world"].as_str().is_none_or(|s| !crate::identifier(s))
                || [
                    "lifecycle_telemetry",
                    "telemetry_delivery",
                    "telemetry_admission",
                    "telemetry_fence",
                ]
                .iter()
                .any(|k| caps[*k] != 1)
                || caps["keep_awake"] != true
            {
                return Err("native_capability_missing");
            }
            self.world = p["world"].as_str().unwrap().into();
            host.dispatch(p).map_err(|_| INVALID)?;
            if let Some(request) = self.request() {
                host.send(request)
            }
            return Ok(false);
        }
        if self.world.is_empty() {
            return self.buffer(p);
        }
        if *p.get("bot_id").unwrap_or(&p["bot"]["id"]) != self.bot {
            return Err("native_bot_changed");
        }
        if kind == Some("telemetry_admitted") {
            let a = super::admission(&p).map_err(|_| INVALID)?;
            if let Some(q) = self.qualification.as_mut() {
                q.retry(&a);
                return q.failure().map_or(Ok(false), Err);
            }
            let q = Qualification::new(
                &a,
                &self.nonce,
                &self.world,
                self.bot,
                &self.source,
                self.horizon_ms,
            )
            .map_err(|_| INVALID)?;
            let start = host.now();
            host.admit(&a).map_err(|e| {
                if e == "worker_restart" {
                    "worker_restart"
                } else {
                    INVALID
                }
            })?;
            if host.now() - start >= 1.5 {
                return Err(INVALID);
            }
            let stops = host.stops();
            stops.world = Some(self.world.clone());
            stops.deaths_base = a["deaths"].as_u64();
            stops.native_start_ms = a["captured_ms"].as_u64();
            self.admission = Some(a);
            self.qualification = Some(q);
            return Ok(true);
        }
        let (Some(a), Some(q)) = (&self.admission, &mut self.qualification) else {
            return self.buffer(p);
        };
        if !self.ready && !matches!(kind, Some("telemetry" | "telemetry_status")) {
            return self.buffer(p);
        }
        match kind {
            Some("telemetry") => {
                let seq = p["sequence"].as_u64().ok_or(INVALID)?;
                if seq < number(a, "begin_sequence") {
                    return Ok(false);
                }
                q.telemetry(&p);
                if let Some(reason) = q.failure() {
                    return Err(reason);
                }
                host.dispatch(q.frame(seq).ok_or(INVALID)?.clone())
                    .map_err(|_| INVALID)?;
                if !self.ready {
                    self.ready = true;
                    host.set_ready();
                    host.dispatch(a["observation"].clone())
                        .map_err(|_| INVALID)?;
                    return Ok(true);
                }
            }
            Some("telemetry_status") => {
                let complete = q.complete(Some(&p));
                if let Some(reason) = q.failure() {
                    return Err(reason);
                }
                let status = telemetry_status(&p).map_err(|_| INVALID)?;
                host.dispatch(status.clone()).map_err(|_| INVALID)?;
                if host.delivery_invalid() {
                    return Err("native_status_invalid");
                }
                if status["fence_nonce"] != ""
                    && (status["fence_nonce"] != self.fence_nonce || self.horizon.is_none())
                {
                    return Err("native_fence_changed");
                }
                if !self.confirmed && self.deadline.is_some_and(|t| host.now() >= t) {
                    return Err("native_transport_unconfirmed");
                }
                if !self.confirmed && status["fence_nonce"] == self.fence_nonce && complete {
                    self.confirmed = true;
                    self.terminal = Some(status.clone());
                    host.record(
                        "lifecycle",
                        phase(status, "native_terminal_fence"),
                        "native-terminal-fence",
                    );
                }
            }
            Some("observation") => {
                let seq = p["sequence"].as_u64().ok_or(INVALID)?;
                if seq < number(&a["observation"], "sequence") {
                    return Ok(false);
                }
                q.observe(&p);
                if let Some(reason) = q.failure() {
                    return Err(reason);
                }
                if self.horizon.is_none()
                    && let Some(o) = q.horizon()
                {
                    self.horizon = Some(o.clone());
                    self.deadline = Some(host.now() + 3.);
                    host.close_admission();
                    if !host.freeze_horizon(o) {
                        return Err("recorder_error");
                    }
                    host.send(self.request().ok_or(INVALID)?);
                }
                host.dispatch(p).map_err(|_| INVALID)?;
                if let Some(o) = &self.horizon
                    && o["sequence"] == seq
                {
                    let stops = host.stops();
                    stops.freeze_window(number(o, "captured_ms"), stops.last.ok_or(INVALID)?);
                }
            }
            _ => host.dispatch(p).map_err(|_| INVALID)?,
        }
        Ok(false)
    }
    /// Reconcile exact, ordered replay payloads from the committed run after close.
    pub fn durable_complete(&self, incomplete: bool, events: &[Value]) -> bool {
        let (Some(a), Some(q), Some(h), Some(t)) = (
            &self.admission,
            &self.qualification,
            &self.horizon,
            &self.terminal,
        ) else {
            return false;
        };
        if incomplete || self.failure.is_some() || !self.confirmed {
            return false;
        }
        let prefix = format!("native:{}:{}:", self.world, self.bot);
        let mut expected = number(a, "begin_sequence");
        let terminal = number(t, "issued_sequence");
        let initial = sample(&a["observation"]);
        let mut flags = [false; 4];
        let mut last = None;
        for e in events {
            let data = &e["data"];
            if e["kind"] == "sample" && *data == initial {
                flags[1] = true
            }
            match e["key"].as_str() {
                Some("native-admission") => {
                    flags[0] = *data == phase(public_data(a), "native_admitted")
                }
                Some("horizon-final-sample") => flags[2] = *data == sample(h),
                Some("native-terminal-fence") => {
                    flags[3] = *data == phase(t.clone(), "native_terminal_fence")
                }
                Some(key) if key.starts_with(&prefix) => {
                    let Ok(seq) = key[prefix.len()..].parse::<u64>() else {
                        return false;
                    };
                    if seq > terminal {
                        continue;
                    }
                    if seq != expected || last == Some(terminal) {
                        return false;
                    }
                    let Some(frame) = q.frame(seq) else {
                        return false;
                    };
                    if *data != replay_frame(frame, number(h, "captured_ms")) {
                        return false;
                    }
                    last = Some(seq);
                    expected = seq.saturating_add(1);
                }
                _ => {}
            }
        }
        flags == [true; 4] && last == Some(terminal)
    }
}
