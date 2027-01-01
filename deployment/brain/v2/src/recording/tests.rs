use super::*;
use std::{
    os::unix::fs::{PermissionsExt, symlink},
    time::Instant,
};
use tempfile::tempdir;

const ID: &str = "demo:7";
const WAIT: Duration = Duration::from_secs(5);
fn raw() -> Value {
    json!({"run_id":ID,"lineage":"x","bot_id":7,"synthetic":true,"provider":"fake","sample_ms":60000})
}
fn config(path: &Path) -> Value {
    json!({"path":path,"namespace":"demo","queue_size":16})
}
fn sample(seq: u64, xp: u64) -> Value {
    json!({"world":"test","sequence":seq,"captured_ms":seq*10,"lease":"private","messages":[{"text":"private"}],"objective_generation":0,
    "bot":{"id":7,"level":8,"vocation":4,"alive":true,"name":"Demonstração","state":"awake","objective":"hunt","objective_running":true,"position":[10,20,7],"xp":xp,"potions":40,"health":99,"mana":80}})
}
fn entry(key: &str, t: i64, kind: &str, d: Value) -> Value {
    json!({"run":ID,"key":key,"segment":"A","t_ms":t,"wall":123.0+t as f64/1000.,"kind":kind,"data":d})
}

#[test]
fn python_canonical_json_and_public_data() {
    assert_eq!(
        canonical(&json!([
            9084514041876.312,
            1139596273308.6562,
            78902793253075.62,
            1e-5,
            -5.12e-5,
            1e-4
        ])),
        "[9084514041876.312,1139596273308.6562,78902793253075.62,1e-05,-5.12e-05,0.0001]"
    );
    let v = json!({"á":"Ω😀\u{7f}","a":[1e-6,1e16,-0.0,1.0]});
    assert_eq!(
        canonical(&v),
        r#"{"a":[1e-06,1e+16,-0.0,1.0],"\u00e1":"\u03a9\ud83d\ude00\u007f"}"#
    );
    assert_eq!(
        digest(&json!({})),
        "44136fa355b3678a1146ad16f7e8649e94fb4fc21fe77e8310c060f61caaff8a"
    );
    assert_eq!(
        public_data(&json!({"ToKen":"abc","d":[{"lease":"l","t":"sk-test Bearer abc lzl_42"}]})),
        json!({"d":[{"t":"[redacted] [redacted] [redacted]"}]})
    );
}

#[test]
fn recording_contract_and_private_read_only_snapshots() -> Result<()> {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test");
    assert!(ReplayReader::open(&path).is_err() && !path.exists());
    let mut cfg = config(&path);
    cfg["queue_size"] = json!(15);
    assert!(Recorder::new(&cfg, &[raw()]).is_err());
    assert!(Recorder::new(&config(&path), &[raw(), raw()]).is_err());
    assert!(!path.exists());
    let db = RecordingStore::open(&path)?;
    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    let link = dir.path().join("link");
    symlink(&path, &link).unwrap();
    assert!(RecordingStore::open(&link).is_err() && ReplayReader::open(&link).is_err());
    db.begin(&raw())?;
    let mut other = raw();
    other["bot_id"] = json!(8);
    assert!(db.begin(&other).is_err());
    let reader = ReplayReader::open(&path)?;
    assert!(
        reader
            .connection()
            .execute("DELETE FROM replay_runs", [])
            .is_err()
    );
    db.append(&entry("a", 9, "decision", json!({})))?;
    db.append(&entry("a", 10, "decision", json!({})))?;
    db.append(&entry("b", 1, "decision", json!({})))?;
    assert_eq!(reader.run(ID)?["event_count"], 0);
    let fresh = ReplayReader::open(&path)?;
    assert_eq!(fresh.run(ID)?["event_count"], 2);
    assert_eq!(fresh.events(ID, 0, 1, None)?[0]["key"], "a");
    assert_eq!(fresh.events(ID, 1, 100, None)?[0]["key"], "b");
    let mut keys = Vec::new();
    fresh.ordered_events(ID, 10, |e| {
        keys.push(e["key"].clone());
        Ok(())
    })?;
    assert_eq!(keys, ["b", "a"]);
    db.finish(ID, "completed")?;
    db.finish(ID, "completed")?;
    assert!(db.finish(ID, "failed").is_err() && db.begin(&raw()).is_err());
    assert!(
        db.append(&entry("late", 100, "decision", json!({})))
            .is_err()
    );
    Ok(())
}

#[test]
fn restarts_and_critical_samples_preserve_timeline() -> Result<()> {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test");
    let cfg = config(&path);
    let mut r = Recorder::new(&cfg, &[raw()])?;
    r.observe(&sample(1, 10));
    r.observe(&sample(1, 0));
    r.observe(&sample(2, 20));
    let mut o = sample(5, 40);
    o["bot"]["level"] = json!(9);
    r.observe(&o);
    assert!(r.close(WAIT) && r.close(WAIT));
    assert!(!r.emit(7, "decision", json!({}), None));
    let mut r = Recorder::new(&cfg, &[raw()])?;
    r.observe(&sample(7, 60));
    assert!(r.close(WAIT));
    assert_eq!(r.failure(), Some("recording_gap"));
    let read = ReplayReader::open(&path)?;
    assert_eq!(read.summary(ID)?["metrics"]["xp_delta"], 50);
    assert_eq!(read.summary(ID)?["metrics"]["levels"][0]["to"], 9);
    assert_eq!(read.seek(ID, 99999)?["sample"]["data"]["bot"]["xp"], 60);
    assert_eq!(
        read.seek(ID, 99999)?["gap"]["data"]["reason"],
        "worker_restart"
    );
    assert_eq!(
        read.timeline(ID, 99999, 100)?[0]["data"]["phase"],
        "stopped"
    );
    assert!(read.track(ID, 2000)?[0]["data"]["messages"].is_null());
    let events = read.all_events(ID)?;
    assert_eq!(events.iter().filter(|e| e["kind"] == "sample").count(), 3);
    assert!(!canonical(&json!(events)).contains("private"));
    Ok(())
}

#[test]
fn native_boundary_loss_and_frozen_result() -> Result<()> {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test");
    let mut r = Recorder::new(&config(&path), &[raw()])?;
    let admission =
        json!({"bot_id":7,"world":"test","observation":sample(1,10),"begin_sequence":5,"deaths":2});
    r.admit_native(&admission)?;
    assert!(r.admit_native(&admission).is_err());
    let target = sample(3, 30);
    assert!(
        r.freeze_horizon(&target) && r.freeze_horizon(&target) && !r.freeze_horizon(&sample(4, 50))
    );
    r.native_event(
        7,
        "test",
        6,
        json!({"deaths":3,"phase":"alive","captured_ms":30}),
    );
    r.native_event(
        7,
        "test",
        6,
        json!({"deaths":4,"phase":"dead","captured_ms":30}),
    );
    r.native_event(
        7,
        "test",
        7,
        json!({"deaths":7,"phase":"dead","captured_ms":40}),
    );
    r.emit(
        7,
        "outcome",
        json!({"action_id":"a","status":"completed"}),
        None,
    );
    let mut status = json!({"world":"test","bot_id":7,"issued_sequence":7,"accepted_sequence":6,"overflow_frames":1,"discarded_frames":0,"captured_ms":41});
    r.native_delivery(&status);
    status["captured_ms"] = json!(40);
    r.native_delivery(&status);
    assert!(r.delivery_invalid.contains(&7) && r.close(WAIT));
    let reader = ReplayReader::open(path)?;
    let m = &reader.summary(ID)?["metrics"];
    assert_eq!(m["xp_delta"], 20);
    assert_eq!(m["deaths"], 1);
    assert_eq!(m["completed_actions"], 0);
    assert_eq!(m["gaps"], 2);
    assert_eq!(
        r.failure_with_native(|_| true),
        Some("native_transport_unconfirmed")
    );
    Ok(())
}

#[test]
fn queue_loss_and_timeout_are_never_certified() -> Result<()> {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test");
    let mut r = Recorder::new(&config(&path), &[raw()])?;
    r.flush(WAIT)?;
    let db = Connection::open(&path).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    for i in 0..100 {
        r.emit(7, "decision", json!({"index":i}), None);
    }
    assert!(r.health()["dropped"].as_u64().unwrap() > 0);
    assert!(r.flush(Duration::ZERO).is_err());
    assert!(!r.close(Duration::ZERO) && !r.close(WAIT));
    assert_eq!(r.health()["shutdown_timed_out"], true);
    assert_eq!(r.failure(), Some("recorder_error"));
    db.execute_batch("ROLLBACK").unwrap();
    let start = Instant::now();
    while !ReplayReader::open(&path)?
        .all_events(ID)?
        .iter()
        .any(|e| e["data"]["reason"] == "recorder_shutdown_timeout")
    {
        assert!(start.elapsed() < WAIT);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(ReplayReader::open(&path)?.run(ID)?["incomplete"], true);
    Ok(())
}

#[test]
fn archive_snapshot_integrity_atomic_import_and_report() -> Result<()> {
    let dir = tempdir().unwrap();
    let path = dir.path().join("test");
    let db = RecordingStore::open(&path)?;
    db.begin(&raw())?;
    db.append(&entry("a", 0, "sample", sample(1, 10)))?;
    let stored: String = db
        .db
        .query_row(
            "SELECT data FROM replay_events WHERE event_key='a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(!stored.contains("private"));
    // Older fixtures could have written an unfiltered sample directly.
    db.db
        .execute(
            "UPDATE replay_events SET data=? WHERE event_key='a'",
            [canonical(&sample(1, 10))],
        )
        .unwrap();
    db.append(&entry(
        "b",
        5,
        "decision",
        json!({"text":"</script>sk-test"}),
    ))?;
    let reader = ReplayReader::open(&path)?;
    db.append(&entry("c", 10, "decision", json!({})))?;
    let archive = dir.path().join("run.zip");
    export_archive(&reader, ID, &archive)?;
    assert!(export_archive(&reader, ID, &archive).is_err());
    let other = dir.path().join("other");
    assert_eq!(import_archive(&archive, &other)?, ID);
    assert_eq!(ReplayReader::open(&other)?.run(ID)?["event_count"], 2);
    let mut exported = zip::ZipArchive::new(fs::File::open(&archive).unwrap()).unwrap();
    let batch = std::io::read_to_string(exported.by_name("events-000000.json").unwrap()).unwrap();
    assert!(!batch.contains("private") && !batch.contains("sk-test"));
    assert!(import_archive(&archive, &other).is_err());
    let html = dir.path().join("report.html");
    export_report(&reader, &[ID.into()], &html)?;
    let page = fs::read_to_string(html).unwrap();
    assert!(
        page.contains("window.REPLAY_ARCHIVE=") && page.contains(r#"\u003c/script>[redacted]"#)
    );
    assert!(
        !page.contains("sk-test")
            && !page.contains("private\"")
            && !page.contains("href=\"/replay.css\"")
    );
    let dest = dir.path().join("fail");
    let db = RecordingStore::open(&dest)?;
    db.db.execute_batch("CREATE TRIGGER reject_second BEFORE INSERT ON replay_events WHEN NEW.event_key='b' BEGIN SELECT RAISE(ABORT,'failure'); END").unwrap();
    assert!(import_archive(&archive, &dest).is_err());
    assert_eq!(ReplayReader::open(&dest)?.runs(100, None)?, json!([]));
    let mut broken = fs::read(&archive).unwrap();
    let mut src = zip::ZipArchive::new(std::io::Cursor::new(&broken)).unwrap();
    let offset = src.by_name("events-000000.json").unwrap().data_start() as usize;
    drop(src);
    broken[offset] ^= 0xff;
    fs::write(&archive, broken).unwrap();
    let missing = dir.path().join("missing");
    assert!(import_archive(&archive, &missing).is_err() && !missing.exists());
    Ok(())
}

#[test]
fn metrics_do_not_infer_admission_or_fabricate_rates() -> Result<()> {
    let mut events = vec![
        entry("initial", 0, "sample", sample(1, 10)),
        entry("intent", 0, "intent", json!({"decision_id":"old"})),
    ];
    let m = summarize(&events, &json!({}))?;
    assert!(
        m["admission_outcomes"]["shadow"].is_null()
            && m["spent_nanousd"].is_null()
            && m["deaths"].is_null()
            && m["xp_per_wall_hour"].is_null()
    );
    for (id, status) in [
        ("a", "shadow"),
        ("a", "shadow"),
        ("b", "continue"),
        ("b", "vetoed"),
    ] {
        events.push(entry(
            id,
            5,
            "decision",
            json!({"decision_id":id,"phase":"admission","status":status}),
        ));
    }
    for (id, latency) in [("a", 10), ("b", 20)] {
        events.push(entry(id,5,"request",json!({"request_id":id,"phase":"finished","elapsed_ms":latency,"spent_nanousd":500000000})));
    }
    for _ in 0..2 {
        events.push(entry(
            "end",
            7,
            "outcome",
            json!({"action_id":"a","status":"completed","metrics":{"defeats_delta":2}}),
        ));
    }
    for t in 1..=61 {
        events.push(entry("tick", t * 5000, "sample", sample(t as u64, 10)));
    }
    events.push(entry("last", 310000, "sample", sample(62, 100)));
    let m = summarize(&events, &json!({}))?;
    assert_eq!(m["stalled_ms"], 5000);
    assert_eq!(
        m["admission_outcomes"],
        json!({"shadow":1,"persisted_for_send":0,"continue":0,"vetoed":0,"unknown":2})
    );
    assert_eq!(m["confirmed_objective_defeats"], 2);
    assert_eq!(m["latency_p50_ms"], 15.);
    assert_eq!(m["latency_p95_ms"], 20);
    assert_eq!(m["xp_per_dollar"], 90.);
    Ok(())
}

#[test]
fn runtime_defaults_and_redacted_configuration() -> Result<()> {
    assert!(from_config(&json!({"recording":null}))?.is_none());
    let dir = tempdir().unwrap();
    for gateway in [
        Value::Null,
        json!({"base_url":"http://private.invalid","provider":"native-fixture","effective_model":"fixture"}),
    ] {
        let proxy = !gateway.is_null();
        let path = dir.path().join(if proxy { "gateway" } else { "direct" });
        let mut cfg = json!({"recording":config(&path),"bots":[7],"provider":if proxy{"litellm"}else{"fake"},"memory_mode":"frozen","gateway":gateway,"credential_file":"private-path","native_source_revision":"rev"});
        let mut r = from_config(&cfg)?.unwrap();
        assert!(r.close(WAIT));
        let reader = ReplayReader::open(path)?;
        let run = "demo:7:life";
        let m = &reader.run(run)?["manifest"];
        assert_eq!(m["provider"], if proxy { "native-fixture" } else { "fake" });
        assert_eq!(m["model"], if proxy { "fixture" } else { "none" });
        assert_eq!(m["memory_mode"], "frozen");
        assert_eq!(m["lineage"], "demo:7");
        assert_eq!(m["source_revision"], "rev");
        let events = reader.all_events(run)?;
        assert_eq!(events[1]["kind"], "configuration");
        cfg.as_object_mut().unwrap().remove("credential_file");
        assert_eq!(events[1]["data"]["configuration_sha256"], digest(&cfg));
        assert!(!canonical(&json!(events)).contains("private"));
    }
    Ok(())
}

#[test]
fn storage_limit_and_oversized_payload_are_explicit_gaps() -> Result<()> {
    let dir = tempdir().unwrap();
    let path = dir.path().join("recording");
    let mut cfg = config(&path);
    cfg["max_bytes"] = json!(1048576);
    let mut r = Recorder::new(&cfg, &[raw()])?;
    assert!(!r.emit(7, "decision", json!({"s":"x".repeat(65537)}), None));
    for _ in 0..22 {
        assert!(r.emit(7, "decision", json!({"s":"x".repeat(64000)}), None));
        r.flush(WAIT)?;
    }
    assert!(r.close(WAIT));
    let events = ReplayReader::open(path)?.all_events(ID)?;
    for reason in ["storage_limit", "recorder_loss"] {
        assert_eq!(
            events
                .iter()
                .filter(|e| e["data"]["reason"] == reason)
                .count(),
            1
        );
    }
    assert_eq!(r.failure(), Some("recording_gap"));
    Ok(())
}

#[test]
fn focused_lifetime_keeps_decision_links_and_excludes_other_bots_and_chat() -> Result<()> {
    let dir = tempdir().unwrap();
    let path = dir.path().join("focus.db");
    let cfg = crate::runtime_config::validate(json!({
        "socket_directory":dir.path(),"state_file":dir.path().join("state.db"),
        "bots":[7,8],"mode":"active","decision2":{"mode":"active"},
        "awake_autonomy":true,"dynamic_human_party":true,
        "recording":{"path":path,"namespace":"focus","focus_bot":7}
    }))?;
    let mut r = from_config(&cfg)?.unwrap();
    let mut snapshot = sample(1, 50);
    snapshot["nearby"] = json!([{"name":"private"}]);
    r.observe(&snapshot);
    assert!(r.emit(
        7,
        "operator",
        json!({"operation":"pause","automatic":false,"note":"private"}),
        None
    ));
    for deaths in [2, 3] {
        assert!(r.emit(
            7,
            "lifecycle",
            json!({"world":"test","phase":"alive","deaths":deaths,"model_owned":false}),
            None
        ));
    }
    snapshot["bot"]["id"] = json!(8);
    r.observe(&snapshot);
    assert!(!r.emit(8, "decision", json!({"phase":"foreign"}), None));
    for (kind, mut data) in [
        (
            "decision",
            json!({"phase":"decision2","mode":"active","status":"proposed","candidate":"hunt:1","decision_id":"d1"}),
        ),
        ("proposal", json!({"candidate":"hunt:1","decision_id":"d1"})),
        (
            "decision",
            json!({"phase":"admission","candidate":"hunt:1","decision_id":"d1","action_id":"a1","status":"persisted_for_send"}),
        ),
        (
            "intent",
            json!({"candidate_id":"hunt:1","action_id":"a1","decision_id":"d1"}),
        ),
        (
            "outcome",
            json!({"action_id":"a1","status":"failed","reason":"blocked"}),
        ),
    ] {
        data["world"] = json!("test");
        data["memory"] = json!({"advice":"private"});
        data["reply"] = json!("private");
        data["lease"] = json!("private");
        assert!(r.emit(7, kind, data, None));
    }
    assert!(r.close(WAIT));
    let reader = ReplayReader::open(path)?;
    let runs = reader.runs(10, None)?;
    assert_eq!(runs.as_array().unwrap().len(), 1);
    assert_eq!(runs[0]["manifest"]["participant"], "decision2-focus");
    let events = reader.all_events("focus:7:life")?;
    let archive = dir.path().join("focused.zip");
    let copy = dir.path().join("imported.db");
    export_archive(&reader, "focus:7:life", &archive)?;
    assert_eq!(import_archive(&archive, &copy)?, "focus:7:life");
    assert_eq!(
        ReplayReader::open(&copy)?.all_events("focus:7:life")?,
        events
    );
    let raw = canonical(&json!(events));
    for marker in [
        "private",
        "nearby",
        "messages",
        "lease",
        "memory",
        "foreign",
        "Demonstra",
    ] {
        assert!(!raw.contains(marker), "{marker}");
    }
    let find = |kind: &str| &events.iter().find(|e| e["kind"] == kind).unwrap()["data"];
    let metrics = &reader.summary("focus:7:life")?["metrics"];
    assert_eq!(metrics["interventions"], 1);
    assert_eq!(metrics["deaths"], 1);
    assert_eq!(find("sample")["occupied"], true);
    assert_eq!(find("sample")["mode"], "active");
    assert_eq!(find("sample")["bot"]["id"], 7);
    assert_eq!(find("sample")["bot"]["position"], json!([10, 20, 7]));
    assert_eq!(find("decision")["decision_id"], "d1");
    assert_eq!(find("intent")["decision_id"], "d1");
    assert_eq!(find("intent")["action_id"], "a1");
    assert_eq!(find("outcome")["action_id"], "a1");
    Ok(())
}

#[test]
fn focused_request_summary_distinguishes_charges_and_open_reservations() -> Result<()> {
    let dir = tempdir().unwrap();
    let path = dir.path().join("requests.db");
    let cfg = crate::runtime_config::validate(json!({
        "socket_directory":dir.path(),"state_file":dir.path().join("state.db"),
        "bots":[7,8],"decision2":{"mode":"active"},
        "recording":{"path":path,"namespace":"focus","focus_bot":7}
    }))?;
    let mut recorder = from_config(&cfg)?.unwrap();
    for event in [
        json!({"request_id":"paid","phase":"reserved","reserved_nanousd":500}),
        json!({"request_id":"paid","phase":"finished","spent_nanousd":230,"reserved_nanousd":0,"usage":{"text":"private"}}),
        json!({"request_id":"pending","phase":"reserved","reserved_nanousd":800}),
        json!({"request_id":"pending","phase":"failed","reserved_nanousd":800,"spent_nanousd":"private"}),
    ] {
        assert!(!recorder.emit(8, "request", event.clone(), None));
        assert!(recorder.emit(7, "request", event, None));
    }
    assert!(recorder.close(WAIT));
    let reader = ReplayReader::open(path)?;
    let metrics = &reader.summary("focus:7:life")?["metrics"];
    assert_eq!(metrics["spent_nanousd"], 230);
    assert_eq!(metrics["reserved_nanousd"], 800);
    assert!(!canonical(&json!(reader.all_events("focus:7:life")?)).contains("private"));
    Ok(())
}
