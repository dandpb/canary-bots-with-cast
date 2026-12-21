use super::*;
use crate::recording::{Recorder, ReplayReader};
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};

pub(crate) struct Scratch(pub(crate) PathBuf);
impl Scratch {
    pub(crate) fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        let dir = std::env::temp_dir().join(format!("brain-native-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        Self(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn source() -> String {
    "a".repeat(40)
}
pub(crate) fn observation(seq: u64, ms: u64) -> Value {
    json!({"version":1,"type":"observation","world":"w","sequence":seq,"captured_ms":ms,"lease":"local","objective_generation":2,"autonomous":true,
         "bot":{"id":7,"name":"bot","level":80,"vocation":1,"state":"PARTY","position":[100,100,7],"health":90,"mana":60,"potions":3,"xp":1000,"alive":true},
         "actions":[{"id":"continue","action":"continue","description":"Continue","ttl_ms":1500},{"id":"shop","action":"resupply","description":"Shop","ttl_ms":5000}]})
}
pub(crate) fn admitted(nonce: &str) -> Value {
    json!({"type":"telemetry_admitted","world":"w","bot_id":7,"nonce":nonce,"captured_ms":1000,"deaths":2,"begin_sequence":220,"observation":observation(10,1000),"source":source(),"source_dirty":false,"fault":""})
}
pub(crate) fn frame(seq: u64, nonce: &str) -> Value {
    json!({"type":"telemetry","world":"w","bot_id":7,"sequence":seq,"captured_ms":1000,"deaths":2,"phase":"alive","run_nonce":nonce})
}
pub(crate) fn watermark(seq: u64) -> Value {
    json!({"type":"telemetry_status","world":"w","bot_id":7,"issued_sequence":seq,"accepted_sequence":seq,"captured_ms":1801000,"pending_bytes":0,"pending_frames":0,"overflow_frames":0,"discarded_frames":0})
}
fn qualify() -> Qualification {
    Qualification::new(&admitted("a"), "a", "w", 7, &source(), 1).unwrap()
}

#[test]
fn normalized_wire_and_admission_identity() {
    let mut a = admitted("a");
    a["observation"]["party"] = json!({"members":[9,7],"leader_id":9});
    a["observation"]["mode"] = json!("active");
    let normalized = admission(&a).unwrap();
    assert_eq!(normalized["observation"]["mode"], "active");
    assert_eq!(normalized["observation"]["party"]["status"], json!([]));
    assert_eq!(normalized["observation"]["bot"]["objective"], "follow");
    for (key, v) in [
        ("nonce", json!("b")),
        ("world", json!("b")),
        ("source", json!("b".repeat(40))),
        ("bot_id", json!(8)),
        ("source_dirty", json!(true)),
        ("fault", json!("bad")),
        ("begin_sequence", json!(0)),
        ("captured_ms", json!(1001)),
        ("other", json!(1)),
    ] {
        let mut bad = a.clone();
        bad[key] = v;
        assert!(
            Qualification::new(&bad, "a", "w", 7, &source(), 0).is_err(),
            "{key}"
        )
    }
    let mut bad = watermark(220);
    bad["pending_bytes"] = json!(5);
    assert!(telemetry_status(&bad).is_err());
    bad["pending_frames"] = json!(1);
    assert!(telemetry_status(&bad).is_err());
    bad["accepted_sequence"] = json!(219);
    assert!(telemetry_status(&bad).is_ok());
}
#[test]
fn frames_are_contiguous_and_retries_preserve_deaths() {
    let mut q = qualify();
    q.telemetry(&frame(219, ""));
    q.telemetry(&frame(220, "a"));
    let mut death = frame(221, "");
    death["deaths"] = json!(3);
    death["phase"] = json!("dead");
    q.telemetry(&death);
    q.telemetry(&frame(220, "a"));
    q.retry(&admitted("a"));
    assert_eq!(q.deaths(), 1);
    assert!(!q.complete(None));
    assert!(!q.complete(Some(&watermark(221))));
    q.observe(&observation(11, 1800999));
    assert!(!q.complete(Some(&watermark(221))));
    q.observe(&observation(12, 1801000));
    assert!(!q.complete(Some(&watermark(222))));
    assert!(q.complete(Some(&watermark(221))));
    death["deaths"] = json!(4);
    q.telemetry(&death);
    assert_eq!(q.failure(), Some("telemetry_changed"));
    assert!(!q.complete(Some(&watermark(221))));
}
#[test]
fn first_native_failure_is_sticky() {
    for (packet, expected) in [
        (frame(221, ""), "telemetry_gap"),
        (frame(220, "wrong"), "invalid_boundary"),
        (Value::Null, "invalid_telemetry"),
    ] {
        let mut q = qualify();
        q.telemetry(&packet);
        q.telemetry(&frame(220, "a"));
        q.abort("later");
        assert_eq!(q.failure(), Some(expected));
    }
    for (key, v, expected) in [
        ("deaths", json!(1), "native_regression"),
        ("captured_ms", json!(999), "native_regression"),
        ("phase", json!("unavailable"), "bot_unavailable"),
        ("run_nonce", json!("a"), "unexpected_boundary"),
        ("bot_id", json!(9), "identity_changed"),
    ] {
        let mut q = qualify();
        q.telemetry(&frame(220, "a"));
        let mut p = frame(221, "");
        p[key] = v;
        q.telemetry(&p);
        assert_eq!(q.failure(), Some(expected));
    }
    for (key, v) in [
        ("world", json!("other")),
        ("fault", json!("loss")),
        ("overflow_frames", json!(1)),
        ("discarded_frames", json!(1)),
        ("accepted_sequence", json!(221)),
    ] {
        let mut q = qualify();
        q.telemetry(&frame(220, "a"));
        let mut p = watermark(220);
        p[key] = v;
        assert!(!q.complete(Some(&p)));
        q.observe(&observation(11, 1801000));
        assert!(!q.complete(Some(&watermark(220))));
        assert!(q.failure().is_some());
    }
    let mut q = qualify();
    q.retry(&admitted("b"));
    assert_eq!(q.failure(), Some("admission_changed"));
}
#[test]
fn observations_compare_entire_payload_and_do_not_evict() {
    let mut q = qualify();
    q.observe(&observation(9, 0));
    q.observe(&observation(11, 1000));
    q.observe(&observation(12, 1001));
    q.observe(&observation(10, 1000));
    assert_eq!(q.failure(), None);
    let mut altered = observation(11, 1000);
    altered["bot"]["xp"] = json!(1001);
    q.observe(&altered);
    assert_eq!(q.failure(), Some("observation_changed"));
    let mut q = qualify();
    q.observe(&observation(12, 1050));
    q.observe(&observation(11, 1050));
    assert_eq!(q.failure(), Some("observation_regression"));
    let mut q = qualify();
    q.telemetry(&frame(220, "a"));
    for i in 1..8192 {
        q.telemetry(&frame(220 + i, ""))
    }
    assert_eq!(q.failure(), None);
    q.telemetry(&frame(220 + 8192, ""));
    assert_eq!(q.failure(), Some("coverage_limit"));
}
#[test]
fn watchdogs_use_receipt_time_and_freeze_scoring() {
    let mut s = Stops::default();
    let ask = json!({"phase":"requested","observation":observation(10,1000)});
    assert_eq!(s.check(900.), None);
    s.observe(&observation(10, 1000), 1000.);
    s.decision(&ask, 1000.);
    s.decision(&ask, 1020.);
    s.decision(&json!({"phase":"model_proposed"}), 1029.);
    s.observe(&observation(11, 1001), 1030.);
    assert_eq!(s.check(1030.), None);
    assert_eq!(s.check(1030.01), Some("proposal_timeout"));
    s.decision(&json!({"phase":"selected"}), 1031.);
    assert_eq!(s.check(1035.), None);
    assert_eq!(s.check(1035.01), Some("observation_stale"));
    s.observe(&observation(12, 1002), 1600.);
    assert_eq!(s.check(1600.), Some("stalled"));
    s.freeze_window(1002, 1600.);
    let mut f = frame(221, "");
    f["deaths"] = json!(5);
    f["captured_ms"] = json!(1003);
    s.observe(&f, 1601.);
    assert_eq!(s.deaths_base, None);
    let mut moved = observation(13, 1100);
    moved["bot"]["xp"] = json!(10000);
    s.observe(&moved, 1604.);
    assert_eq!(s.check(1607.), Some("stalled"));
    moved["world"] = json!("other");
    s.observe(&moved, 1608.);
    assert_eq!(s.check(1608.), Some("world_changed"));
}
#[test]
fn telemetry_tail_pins_first_clean_cutoff() {
    let mut tail = TelemetryTail::new(observation(11, 1801000), 3.);
    assert!(!tail.confirm(None, None, false));
    assert!(!tail.confirm(Some(&watermark(220)), None, true));
    assert!(tail.cutoff.is_none());
    assert!(!tail.confirm(Some(&watermark(220)), Some(("w", 219)), false));
    assert!(!tail.confirm(Some(&watermark(221)), Some(("other", 220)), false));
    assert!(tail.confirm(Some(&watermark(221)), Some(("w", 220)), false));
    assert_eq!(tail.required_sequence, Some(220));
}

#[derive(Default)]
struct Host {
    stops: Stops,
    now: f64,
    closed: bool,
    received: Vec<Value>,
    sent: Vec<Value>,
    records: Vec<Value>,
    recorder: Option<Recorder>,
    admit_error: Option<String>,
    admit_delay: f64,
}
impl NativeHost for Host {
    fn now(&self) -> f64 {
        self.now
    }
    fn stops(&mut self) -> &mut Stops {
        &mut self.stops
    }
    fn send(&mut self, p: Value) {
        self.sent.push(p)
    }
    fn dispatch(&mut self, p: Value) -> Result<(), String> {
        if p["type"] == "observation" || p["type"] == "telemetry" {
            self.stops.observe(&p, self.now)
        }
        if let Some(r) = &mut self.recorder {
            match p["type"].as_str().unwrap() {
                "observation" => r.observe(&p),
                "telemetry_status" => r.native_delivery(&p),
                "telemetry" => {
                    let mut data = p.clone();
                    for k in ["version", "world", "sequence", "bot_id", "type"] {
                        data.as_object_mut().unwrap().remove(k);
                    }
                    r.native_event(7, "w", p["sequence"].as_u64().unwrap(), data)
                }
                _ => {}
            }
        }
        self.received.push(p);
        Ok(())
    }
    fn admit(&mut self, a: &Value) -> Result<(), String> {
        self.now += self.admit_delay;
        if let Some(e) = &self.admit_error {
            return Err(e.clone());
        }
        if let Some(r) = &mut self.recorder {
            r.admit_native(a)?
        }
        Ok(())
    }
    fn set_ready(&mut self) {
        self.closed = false
    }
    fn close_admission(&mut self) {
        self.closed = true
    }
    fn freeze_horizon(&mut self, o: &Value) -> bool {
        assert!(self.closed);
        self.recorder.as_mut().is_none_or(|r| r.freeze_horizon(o))
    }
    fn delivery_invalid(&self) -> bool {
        self.recorder
            .as_ref()
            .is_some_and(|r| r.delivery_invalid.contains(&7))
    }
    fn record(&mut self, kind: &str, data: Value, key: &str) {
        if let Some(r) = &mut self.recorder {
            assert!(r.emit(7, kind, data.clone(), Some(key)))
        }
        self.records
            .push(json!({"kind":kind,"data":data,"key":key}))
    }
}
pub(crate) fn hello() -> Value {
    json!({"version":1,"type":"hello","world":"w","capabilities":{"keep_awake":true,"lifecycle_telemetry":1,"telemetry_delivery":1,"telemetry_fence":1,"telemetry_admission":1}})
}
fn supervise(h: &mut Host) -> SupervisedNative {
    h.closed = true;
    let mut n = SupervisedNative::new(&source(), 7, 1800.);
    n.handle(observation(11, 1100), h);
    assert!(h.received.is_empty());
    n.handle(hello(), h);
    assert_eq!(h.sent[0]["nonce"], n.nonce);
    n.handle(admitted(&n.nonce), h);
    assert!(h.closed && h.stops.start.is_none());
    n.handle(frame(220, &n.nonce), h);
    assert!(n.ready && !h.closed);
    assert_eq!(h.received[1]["type"], "telemetry");
    assert_eq!(h.received[2]["sequence"], 10);
    assert_eq!(h.received[3]["sequence"], 11);
    n.handle(observation(12, 1801000), h);
    assert!(h.closed && !n.confirmed);
    assert_eq!(h.sent[1]["nonce"], n.fence_nonce);
    assert_eq!(h.stops.check(h.now), Some("completed"));
    n
}

#[test]
fn recorder_round_trip_and_exact_reconciliation() {
    let scratch = Scratch::new();
    let path = scratch.0.join("record.sqlite");
    let recorder = Recorder::new(
        &json!({"path":path,"namespace":"native"}),
        &[json!({"run_id":"run","bot_id":7,"lineage":"test","synthetic":true})],
    )
    .unwrap();
    let mut h = Host {
        recorder: Some(recorder),
        ..Default::default()
    };
    let mut n = supervise(&mut h);
    let mut tail = frame(221, "");
    tail["captured_ms"] = json!(1801100);
    n.handle(tail, &mut h);
    let mut fence = watermark(221);
    fence["captured_ms"] = json!(1801200);
    n.handle(fence.clone(), &mut h);
    assert!(!n.confirmed);
    fence["fence_nonce"] = json!(n.fence_nonce);
    n.handle(fence, &mut h);
    assert!(n.confirmed && n.request().is_none());
    assert!(h.recorder.as_mut().unwrap().close(Duration::from_secs(3)));
    let reader = ReplayReader::open(&path).unwrap();
    let run = reader.run("run").unwrap();
    let events = reader.all_events("run").unwrap();
    assert!(
        n.durable_complete(run["incomplete"] == true, &events),
        "{events:?}"
    );
    assert!(!n.durable_complete(true, &events));
    for key in [
        "native-admission",
        "sample:w:10",
        "native:w:7:220",
        "native:w:7:221",
        "horizon-final-sample",
        "native-terminal-fence",
    ] {
        let mut altered = events.clone();
        altered.iter_mut().find(|e| e["key"] == key).unwrap()["data"]["forged"] = json!(1);
        assert!(!n.durable_complete(false, &altered), "{key}")
    }
}
#[test]
fn late_or_changed_fence_cannot_qualify() {
    for late in [true, false] {
        let mut h = Host::default();
        let mut n = supervise(&mut h);
        let mut p = watermark(220);
        p["fence_nonce"] = if late {
            h.now = n.deadline.unwrap();
            json!(n.fence_nonce)
        } else {
            json!("forged")
        };
        n.handle(p, &mut h);
        assert!(!n.confirmed);
        assert_eq!(
            n.failure.as_deref(),
            Some(if late {
                "native_transport_unconfirmed"
            } else {
                "native_fence_changed"
            })
        );
        assert_eq!(n.only_transport_gap(&h.records), late);
        h.records.push(h.records[0].clone());
        assert!(!n.only_transport_gap(&h.records));
    }
}
#[test]
fn admission_backlog_and_durable_failure_never_open_model() {
    let mut h = Host {
        closed: true,
        ..Default::default()
    };
    let mut n = SupervisedNative::new(&source(), 7, 1.);
    for _ in 0..256 {
        n.handle(Value::Null, &mut h)
    }
    assert!(n.failure.is_none());
    n.handle(Value::Null, &mut h);
    assert_eq!(n.failure.as_deref(), Some("native_admission_backlog"));
    for error in [Some("worker_restart".to_string()), None] {
        let mut h = Host {
            closed: true,
            admit_delay: 1.5,
            admit_error: error.clone(),
            ..Default::default()
        };
        let mut n = SupervisedNative::new(&source(), 7, 1.);
        n.handle(hello(), &mut h);
        n.handle(frame(220, &n.nonce), &mut h);
        n.handle(admitted(&n.nonce), &mut h);
        assert_eq!(
            n.failure.as_deref(),
            Some(error.as_deref().unwrap_or("native_admission_invalid"))
        );
        assert!(h.closed && !n.ready && h.stops.start.is_none());
    }
}
#[test]
fn pin_peer_and_reject_replaced_socket_or_symlink() {
    use std::os::unix::{fs::symlink, net::UnixDatagram};
    let dir = Scratch::new();
    let path = dir.0.join("socket");
    let link = dir.0.join("link");
    let mut h = Host::default();
    let mut n = SupervisedNative::new(&source(), 7, 1.);
    let _original = UnixDatagram::bind(&path).unwrap();
    assert!(n.check_peer(&path, &mut h));
    std::fs::remove_file(&path).unwrap();
    let _other = UnixDatagram::bind(&path).unwrap();
    assert!(!n.check_peer(&path, &mut h));
    symlink(&path, &link).unwrap();
    let mut n = SupervisedNative::new(&source(), 7, 1.);
    assert!(!n.check_peer(&link, &mut h));
}

use super::persistence_witness as witness;
fn binding() -> Value {
    json!({"run_id":"fresh:native:0","stop_nonce":"a".repeat(64),"bot_id":7,"native_source":source(),
        "worker_source":"8".repeat(40),"fixture_sha256":"b".repeat(64),"canary_sha256":"d".repeat(64),"engine_sha256":"e".repeat(64)})
}
fn journal() -> String {
    let mut raw = String::new();
    let mut hash = String::new();
    for (i, kind) in ["attached", "heartbeat", "pre_shutdown", "post_remove"]
        .into_iter()
        .enumerate()
    {
        let mut row = json!({"version":1,"binding":binding(),"sequence":i+1,"runtime_id":99,"clock":"unix_epoch_ms","epoch_ms":1000000+i*1000,"xp":100433,
           "level":20,"deaths":0,"kind":kind,"removed":i==3});
        if kind != "attached" {
            row["native_status_json"] = json!({"world":"w","mode":"shadow","roster":[7]})
                .to_string()
                .into();
        }
        if i >= 2 {
            row["game_state"] = json!(if i == 3 { "shutdown" } else { "normal" })
        }
        if i == 3 {
            row["pre_sha256"] = json!(hash);
            row["pre_sequence"] = json!(3);
            row["roster_absent"] = json!(true);
        }
        let line = format!("{row}\n");
        hash = witness::digest(line.as_bytes());
        raw.push_str(&line)
    }
    raw
}
#[test]
fn witness_rejects_ambiguous_or_malformed_journal() {
    let raw = journal();
    assert_eq!(
        witness::parse_journal(raw.as_bytes(), &binding(), "w")
            .unwrap()
            .len(),
        4
    );
    assert!(witness::strict_json(br#"{"a":[{"x":0,"x":1}]}"#).is_err());
    assert!(witness::strict_json(b"[1e599]").is_err());
    assert!(witness::parse_journal(raw.trim_end().as_bytes(), &binding(), "w").is_err());
    assert!(witness::parse_journal(raw.as_bytes(), &binding(), "other").is_err());
    for (a, b) in [
        (r#""deaths":0"#, r#""deaths":1"#),
        ("heartbeat", "death"),
        ("1001000", "1011000"),
        (r#""pre_sequence":3"#, r#""pre_sequence":2"#),
        ("pre_shutdown", "attached"),
        ("1003000", "9999999"),
        ("shadow", "active"),
    ] {
        let bad = raw.replacen(a, b, 1);
        assert_ne!(bad, raw);
        assert!(
            witness::parse_journal(bad.as_bytes(), &binding(), "w").is_err(),
            "{a}"
        );
    }
    for (k, v) in [
        ("run_id", json!("unsafe/name")),
        ("bot_id", json!(true)),
        ("stop_nonce", json!("A".repeat(64))),
        ("unexpected", json!(1)),
    ] {
        let mut b = binding();
        b[k] = v;
        assert!(witness::binding_bytes(&b).is_err())
    }
}
#[test]
fn durable_receipt_is_exclusive_private_and_matches_saved_pair() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let scratch = Scratch::new();
    let dir = &scratch.0;
    let raw = journal();
    let req = witness::publish_request(dir, &binding()).unwrap();
    assert!(witness::publish_request(dir, &binding()).is_err());
    std::fs::write(dir.join("audit.jsonl"), raw.as_bytes()).unwrap();
    symlink(dir.join("audit.jsonl"), dir.join("link")).unwrap();
    assert!(witness::read_private(&dir.join("link"), witness::MAX_BYTES).is_err());
    assert!(witness::read_private(&dir.join("audit.jsonl"), 10).is_err());
    assert!(witness::durable_complete(dir, &binding(), "w", &req, 1).is_err());
    let mut receipt = witness::durable_complete(dir, &binding(), "w", &req, 0).unwrap();
    let path = dir.join("durable-complete.json");
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(
        receipt,
        witness::strict_json(std::fs::read(&path).unwrap()).unwrap()
    );
    assert!(witness::durable_complete(dir, &binding(), "w", &req, 0).is_err());
    receipt["request"]["started"] = json!({"wall":1001.5,"monotonic":40.});
    receipt["request"]["published"] = json!({"wall":1001.6,"monotonic":40.1});
    receipt["stopped"] = json!({"wall":1003.1,"monotonic":41.});
    receipt["durable"] = json!({"wall":1003.2,"monotonic":41.1});
    let mut events = vec![
        json!({"key":"native-admission","wall":1000,"data":{"world":"w","bot_id":7,"deaths":0,"captured_ms":200,"source":source(),"source_dirty":false,"nonce":"admit"}}),
        json!({"key":"native:w:7:220","wall":1000,"data":{"world":"w","captured_ms":200,"deaths":0,"phase":"alive"}}),
        json!({"key":"horizon-final-sample","wall":1001,"data":{"captured_ms":1800200}}),
        json!({"key":"native-terminal-fence","wall":1001,"data":{"world":"w","bot_id":7,"fence_nonce":"fence"}}),
        json!({"key":"supervisor-native-qualified","wall":1001,"data":{"after_flush":true,"reason":"completed"}}),
    ];
    let trial = json!({"persistence_run_id":binding()["run_id"],"persistence_fixture_sha256":binding()["fixture_sha256"],
       "saved_character":{"id":7,"level":20,"experience":100433},"persistence":{
        "world":"w","bot_id":7,"game_stop_started_wall":1001.5,"game_stopped_wall":1003.05,"sql_read_started_wall":1003.3,"sql_read_wall":1003.4,
        "game_stopped_monotonic":40.9,"sql_read_started_monotonic":41.2,"sql_read_monotonic":41.3,
        "terminal":{"binding":binding(),"journal":raw,"durable_complete":receipt}}});
    let result = witness::verify_terminal(&events, &trial).unwrap();
    assert_eq!(result["post"]["xp"], 100433);
    for (path, v) in [
        ("/saved_character/experience", json!(100432)),
        ("/saved_character/level", json!(21)),
        ("/persistence/sql_read_started_monotonic", json!(40.9)),
        ("/persistence/sql_read_wall", json!(1003.2)),
        ("/persistence_run_id", json!("bad")),
        (
            "/persistence/terminal/durable_complete/game_exit_code",
            json!(1),
        ),
    ] {
        let mut bad = trial.clone();
        *bad.pointer_mut(path).unwrap() = v;
        assert!(witness::verify_terminal(&events, &bad).is_err(), "{path}");
    }
    events.push(json!({"key":"native:w:7:221","wall":1001,"data":{"phase":"post_horizon_telemetry","data":{"world":"w","captured_ms":1800400,"deaths":1,"phase":"dead"}}}));
    assert!(witness::verify_terminal(&events, &trial).is_err());
    events.last_mut().unwrap()["data"]["data"] =
        json!({"world":"w","captured_ms":1800400,"deaths":0,"phase":"alive"});
    assert!(witness::verify_terminal(&events, &trial).is_ok());
    events.last_mut().unwrap()["key"] = json!("native:w:7:222");
    assert!(witness::verify_terminal(&events, &trial).is_err());
}

#[test]
fn native_clock_and_scored_deaths_are_independent_of_receipt_time() {
    let mut s = Stops {
        horizon: 10.,
        native_start_ms: Some(1000),
        stall_seconds: 99999.,
        model: false,
        ..Default::default()
    };
    s.observe(&observation(10, 1000), 100.);
    s.decision(
        &json!({"phase":"requested","observation":observation(10,1000)}),
        100.,
    );
    s.observe(&observation(11, 1800999), 1901.);
    assert_eq!(s.check(1901.), None);
    s.observe(&observation(12, 1801000), 1902.);
    assert_eq!(s.check(1902.), Some("completed"));
    s.observe(&frame(220, "a"), 1902.);
    s.freeze_window(1801000, 1902.);
    let mut late = frame(221, "");
    late["captured_ms"] = json!(1801000);
    late["deaths"] = json!(5);
    s.observe(&late, 1903.);
    assert_eq!(s.check(1903.), Some("deaths_limit"));
    late["deaths"] = json!(2);
    s.observe(&late, 1903.);
    assert_eq!(s.deaths, 3);
}

#[test]
fn first_horizon_freezes_despite_later_xp_and_missing_capabilities_abort() {
    let mut h = Host::default();
    let mut n = supervise(&mut h);
    let mut latest = observation(13, 1802000);
    latest["bot"]["xp"] = json!(999999);
    n.handle(latest, &mut h);
    assert_eq!(n.horizon.unwrap()["bot"]["xp"], 1000);
    assert_eq!(h.stops.cutoff_ms, Some(1801000));
    assert_eq!(h.stops.native_last_ms, Some(1801000));
    for cap in [
        "telemetry_delivery",
        "telemetry_fence",
        "telemetry_admission",
        "lifecycle_telemetry",
        "keep_awake",
    ] {
        let mut n = SupervisedNative::new(&source(), 7, 10.);
        let mut missing = hello();
        missing["capabilities"].as_object_mut().unwrap().remove(cap);
        n.handle(missing, &mut h);
        assert_eq!(n.failure.as_deref(), Some("native_capability_missing"));
        assert!(n.request().is_none());
    }
}
