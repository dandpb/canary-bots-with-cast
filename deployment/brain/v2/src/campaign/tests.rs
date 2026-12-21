use super::docker::{Executor, Fixture, INVALID};
use super::*;
use std::{
    cell::{Cell, RefCell},
    os::unix::{fs::symlink, net::UnixDatagram},
};
use tempfile::{TempDir, tempdir};

fn experiment() -> Result<(TempDir, Experiment)> {
    let tmp = tempdir()?;
    let dir = tmp.path();
    let fixture = dir.join("input");
    mkdir(&fixture)?;
    fs::write(fixture.join("database.sql"), "-- synthetic\n")?;
    publish_json(
        &fixture.join("character.json"),
        &json!({"id":7,"level":8,"experience":4200,"posx":100,"posy":100,"posz":7}),
    )?;
    let world = dir.join("map");
    fs::write(&world, "synthetic")?;
    let e = serde_json::from_value(
        json!({"name":"qa","output":dir.join("runs"),"fixture":fixture,"world_map":world,"budget_file":dir.join("ledger.db"),
        "bot_id":7,"repetitions":1,"seconds":10,"participants":[{"name":"native","kind":"native"}],"source_revision":"a".repeat(40),"expected_initial_sha256":fixture_hash(&fixture,&world)?}),
    )?;
    Ok((tmp, e))
}
#[derive(Default)]
struct Fake {
    compose: RefCell<Vec<String>>,
    conflict: Cell<bool>,
    running: Cell<bool>,
    fail: Cell<&'static str>,
}
impl Executor for Fake {
    fn command(&self, program: &str, args: &[&str], _: u32) -> Result<(bool, String, String)> {
        let ok = |s: &str| Ok((true, s.to_owned(), String::new()));
        if program == "openssl" {
            return ok("");
        }
        assert_eq!(program, "docker");
        if args[0] != "compose" {
            if self.conflict.get() && args[0] == "container" {
                return ok(if args[1] == "ls" { "foreign" } else { "{}" });
            }
            return ok("");
        }
        assert!(args[2].starts_with("canary-bench-"));
        let op = args[7];
        self.compose.borrow_mut().push(op.to_owned());
        if op == self.fail.get() {
            return Ok((false, "sk-not-a-key".into(), "Bearer simulated".into()));
        }
        match op {
            "up" if args.last() == Some(&"game") => {
                self.running.set(true);
                ok("")
            }
            "exec" => ok("7\t8\t4200\t100\t100\t7\n"),
            "ps" if self.running.get() => ok("game"),
            "kill" => {
                assert_eq!(&args[8..], ["-s", "SIGTERM", "game"]);
                ok("")
            }
            "wait" => {
                self.running.set(false);
                ok("")
            }
            "logs" => ok("sk-test Bearer xyz"),
            "down" => {
                assert!(!self.running.get());
                ok("")
            }
            _ => ok(""),
        }
    }
}
fn worker(config: Value, _stop: Arc<AtomicBool>) -> std::result::Result<(), String> {
    let socket = Path::new(config["socket_directory"].as_str().unwrap()).join("worker.sock");
    let _sock = UnixDatagram::bind(socket).unwrap();
    let db = crate::storage::open(Path::new(config["state_file"].as_str().unwrap())).unwrap();
    let rec = &config["recording"];
    let id = &rec["manifests"][0]["run_id"];
    let store = RecordingStore::open(rec["path"].as_str().unwrap())?;
    for i in [0, 10_000] {
        store.append(&json!({"run":id,"key":i.to_string(),"segment":"s","t_ms":i,"wall":1800000000.0+i as f64/1000.,"kind":"sample","data":{"world":"fixture","bot":{"id":7,"level":8,"xp":4200,"position":[1,2,3],"alive":true}}}))?
    }
    put(
        &db,
        "run_clock",
        "start",
        json!({"monotonic":crate::mono()-11.}),
    );
    put(
        &db,
        "run_stop",
        "end",
        json!({"reason":"completed","observed_seconds":10,"elapsed_seconds":10}),
    );
    Ok(())
}
fn put(db: &Connection, kind: &str, key: &str, row: Value) {
    db.execute(
        "INSERT OR REPLACE INTO records(kind,key,data)VALUES(?,?,?)",
        [kind, key, &row.to_string()],
    )
    .unwrap();
}
#[test]
fn python_configuration_fingerprint() -> Result<()> {
    let e: Experiment = serde_json::from_value(
        json!({"name":"qa","output":"/tmp/out","fixture":"/tmp/in","world_map":"/tmp/map","budget_file":"/tmp/db","bot_id":7,
        "participants":[{"name":"native","kind":"native"}],"source_revision":"a","expected_initial_sha256":"0".repeat(64)}),
    )?;
    assert_eq!(
        e.fingerprint()?,
        "baa7110c4bd02a6882ae5d6c0413911fba941be297fd4b8515e4445e14234b92"
    );
    Ok(())
}
#[test]
fn offline_guards_and_immutable_inputs() -> Result<()> {
    let (_tmp, e) = experiment()?;
    assert_eq!(preflight(&e)?["runs"], 1);
    assert!(run_campaign(&e, false, worker).is_err());
    assert!(!e.output.exists() && !e.budget_file.exists());
    symlink(&e.world_map, e.fixture.join("map"))?;
    assert!(fixture_hash(&e.fixture, &e.world_map).is_err());
    fs::remove_file(e.fixture.join("map"))?;
    fs::write(e.fixture.join("private.env"), "")?;
    assert!(fixture_hash(&e.fixture, &e.world_map).is_err());
    fs::remove_file(e.fixture.join("private.env"))?;
    fs::write(e.fixture.join("database.sql"), "altered")?;
    assert!(preflight(&e).unwrap_err().to_string().contains("hash"));
    Ok(())
}
#[test]
fn complete_resume_rotate_and_preserve_evidence() -> Result<()> {
    let (_tmp, mut e) = experiment()?;
    e.participants.push(Participant {
        name: "other".into(),
        kind: "fake".into(),
        gateway: None,
    });
    e.repetitions = 2;
    let fake = Fake::default();
    let stop = AtomicBool::new(false);
    let names = std::sync::Mutex::new(vec![]);
    let result = runner::run(
        &e,
        &fake,
        &|c, s| {
            names
                .lock()
                .unwrap()
                .push(c["recording"]["manifests"][0]["run_id"].clone());
            worker(c, s)
        },
        &stop,
    )?;
    assert_eq!(
        &*names.lock().unwrap(),
        &["qa:native:0", "qa:other:0", "qa:other:1", "qa:native:1"]
    );
    assert_eq!(result["verdict"], "descriptive_only");
    let dir = e.output.join("native-0");
    assert_eq!(
        read_json(&dir.join("saved-character.json"))?["experience"],
        4200
    );
    let logs = fs::read_to_string(dir.join("services.log"))?;
    assert!(!logs.contains("xyz") && !logs.contains("sk-test"));
    let plan = read_json(&e.output.join("experiment.json"))?;
    assert!(
        plan["plan"].get("budget_file").is_none()
            && plan["plan"].get("gateway_credential").is_none()
    );
    fake.compose.borrow_mut().clear();
    runner::run(&e, &fake, &|_, _| panic!("restarted"), &stop)?;
    assert!(!fake.compose.borrow().iter().any(|s| s == "up"));
    e.seconds += 1;
    assert!(preflight(&e).is_err());
    Ok(())
}
#[test]
fn bad_owner_file_labels_or_mounts_block_compose() -> Result<()> {
    for fault in [
        "missing",
        "copied",
        "labels",
        "permissions",
        "mount",
        "symlink",
    ] {
        let (_tmp, e) = experiment()?;
        let _lease = runner::lease(&e.output)?;
        assert!(runner::lease(&e.output).is_err());
        let fake = Fake::default();
        let mut h = Fixture::new(&e, &e.participants[0], 0, &fake);
        h.prepare()?;
        let receipt = h.dir.join("compose-ownership.json");
        let spec = h.dir.join("compose.json");
        let mut doc = read_json(&spec)?;
        assert!(doc.get("volumes").is_none());
        for service in doc["services"].as_object().unwrap().values() {
            assert!(service.get("ports").is_none());
        }
        assert_eq!(
            read_json(&h.dir.join("config/server.json"))?["mode"],
            "shadow"
        );
        assert_eq!(receipt.metadata()?.mode() & 0o777, 0o600);
        match fault {
            "missing" => fs::remove_file(&receipt)?,
            "copied" => {
                let mut v = read_json(&receipt)?;
                v["output_path_sha256"] = json!("0".repeat(64));
                publish_json(&receipt, &v)?
            }
            "labels" => fake.conflict.set(true),
            "permissions" => fs::set_permissions(&receipt, fs::Permissions::from_mode(0o644))?,
            "mount" => {
                doc["services"]["game"]["volumes"] = json!(["/tmp:/foreign"]);
                publish_json(&spec, &doc)?
            }
            _ => {
                let saved = h.dir.join("other");
                fs::rename(&receipt, &saved)?;
                symlink(saved, &receipt)?
            }
        }
        assert_eq!(h.database().unwrap_err().to_string(), INVALID);
        assert!(fake.compose.borrow().is_empty());
    }
    Ok(())
}
#[test]
fn legacy_and_torn_preparations_never_authorize_cleanup() -> Result<()> {
    let (_tmp, e) = experiment()?;
    let _lease = runner::lease(&e.output)?;
    let fake = Fake::default();
    let mut h = Fixture::new(&e, &e.participants[0], 0, &fake);
    h.recover(true, true)?;
    assert!(h.recover(true, false).is_err());
    h.prepare()?;
    fs::write(h.dir.join("compose.json"), "{")?;
    h.recover(true, true)?;
    fake.conflict.set(true);
    assert_eq!(h.recover(true, true).unwrap_err().to_string(), INVALID);
    fs::remove_file(h.dir.join("compose-ownership.json"))?;
    fs::write(h.dir.join("compose.json"), "{}")?;
    assert_eq!(
        h.recover(false, true).unwrap_err().to_string(),
        "legacy_cleanup_required"
    );
    assert!(fake.compose.borrow().is_empty());
    Ok(())
}
#[test]
fn failed_final_save_preserves_project_and_marks_gap() -> Result<()> {
    let (_tmp, e) = experiment()?;
    let fake = Fake::default();
    fake.fail.set("wait");
    let stopped = AtomicBool::new(false);
    assert!(runner::run(&e, &fake, &worker, &stopped).is_err());
    assert!(fake.running.get() && !fake.compose.borrow().iter().any(|op| op == "down"));
    let run = ReplayReader::open(e.recording())?.run("qa:native:0")?;
    assert_eq!(run["status"], "failed");
    assert_eq!(run["incomplete"], true);
    let errors = fs::read_to_string(e.output.join("native-0/command-errors.log"))?;
    assert!(!errors.contains("not-a-key") && !errors.contains("simulated"));
    Ok(())
}
#[test]
fn critical_stop_precedes_budget_and_skips_next_trial() -> Result<()> {
    let (_tmp, mut e) = experiment()?;
    e.repetitions = 2;
    let fake = Fake::default();
    let stop = AtomicBool::new(false);
    let run = runner::run(
        &e,
        &fake,
        &|c, s| {
            worker(c.clone(), s)?;
            let db = crate::storage::open(Path::new(c["state_file"].as_str().unwrap())).unwrap();
            put(&db, "run_stop", "end", json!({"reason":"world_changed"}));
            put(&db, "budget_stop", "7", json!({"at":1}));
            Ok(())
        },
        &stop,
    );
    assert!(run.is_err());
    assert!(!e.output.join("native-1").exists());
    assert_eq!(
        ReplayReader::open(e.recording())?.run("qa:native:0")?["status"],
        "failed"
    );
    Ok(())
}
#[test]
fn synthetic_replay_and_fake_choices_are_non_billing() -> Result<()> {
    let tmp = tempdir()?;
    let p = tmp.path().join("recording.db");
    let ids = demo(&p)?;
    let reader = ReplayReader::open(&p)?;
    for id in &ids {
        let run = reader.run(id)?;
        assert_eq!(run["manifest"]["synthetic"], true);
        assert_eq!(run["duration_ms"], 600000);
        assert_eq!(run["event_count"], 65);
    }
    let fixture = json!({"observation":{"world":"qa","lease":"bound","sequence":1,"objective_generation":1,"captured_ms":123,
        "actions":[{"id":"continue","action":"continue","ttl_ms":100,"description":"ok"}],
        "bot":{"id":7,"name":"test","level":8,"vocation":4,"state":"awake","position":[1,2,3],"health":100,"mana":100,"potions":10,"xp":100,"alive":true}},"expected":"continue"});
    let rows = [fixture];
    let result = evaluate_decisions(&rows, false, None)?;
    let row = &result["decisions"][0];
    assert_eq!(row["matches_expected"], true);
    assert!(row.get("xp").is_none() && row.get("survival").is_none());
    assert!(evaluate_decisions(&rows, true, None).is_err());
    Ok(())
}
#[test]
fn preflight_pins_before_credentials_and_skips_recorded_liabilities() -> Result<()> {
    let (tmp, mut e) = experiment()?;
    let example: Value = serde_json::from_str(include_str!("../../../experiment.example.json"))?;
    e.participants = vec![serde_json::from_value(example["participants"][1].clone())?];
    e.repetitions = 2;
    e.run_cap_nanousd = 2_000_000_000;
    e.campaign_cap_nanousd = 4_000_000_000;
    assert!(
        preflight(&e)
            .unwrap_err()
            .to_string()
            .contains("immutable image")
    );
    e.game_image = format!("sha256:{}", "a".repeat(64));
    e.database_image = format!("mariadb@sha256:{}", "b".repeat(64));
    assert!(
        preflight(&e)
            .unwrap_err()
            .to_string()
            .contains("credential")
    );
    let path = tmp.path().join("fake.env");
    publish(&path, b"LITELLM_API_KEY=simulated-only\n")?;
    e.gateway_credential = Some(path);
    let db = crate::storage::open(&e.budget_file)?;
    db.execute(
        "INSERT INTO requests(id,month,reserved)VALUES('unsettled','2020-01',47000000000)",
        [],
    )?;
    assert!(
        preflight(&e)
            .unwrap_err()
            .to_string()
            .contains("monthly budget")
    );
    let rec = RecordingStore::open(e.recording())?;
    rec.begin(&json!({"run_id":"qa:luna:0","lineage":"qa:0","bot_id":7,"configuration_sha256":e.fingerprint()?}))?;
    rec.finish("qa:luna:0", "interrupted")?;
    let check = preflight(&e)?;
    assert_eq!(check["remaining_nanousd"], 2_000_000_000);
    assert_eq!(check["worst_case_nanousd"], 4_000_000_000i64);
    e.campaign_cap_nanousd -= 1;
    assert!(
        preflight(&e)
            .unwrap_err()
            .to_string()
            .contains("campaign budget")
    );
    Ok(())
}
#[test]
fn cleanup_failure_keeps_running_attempt_retryable() -> Result<()> {
    let (_tmp, e) = experiment()?;
    mkdir(&e.output)?;
    let fake = Fake::default();
    let mut h = Fixture::new(&e, &e.participants[0], 0, &fake);
    let rec = RecordingStore::open(e.recording())?;
    rec.begin(
        &json!({"run_id":h.id,"lineage":"qa:0","bot_id":7,"configuration_sha256":e.fingerprint()?}),
    )?;
    h.prepare()?;
    fake.fail.set("down");
    let stopped = AtomicBool::new(false);
    assert!(runner::run(&e, &fake, &worker, &stopped).is_err());
    assert_eq!(
        ReplayReader::open(e.recording())?.run(&h.id)?["status"],
        "running"
    );
    fake.fail.set("");
    runner::run(&e, &fake, &|_, _| panic!("retried attempt"), &stopped)?;
    assert_eq!(
        ReplayReader::open(e.recording())?.run(&h.id)?["status"],
        "interrupted"
    );
    Ok(())
}
#[test]
fn short_observations_never_complete_and_late_gaps_override_budget() -> Result<()> {
    let (tmp, e) = experiment()?;
    let rec = RecordingStore::open(e.recording())?;
    let id = "qa:native:0";
    rec.begin(&json!({"run_id":id,"lineage":"qa:0","bot_id":7}))?;
    let db = crate::storage::open(&tmp.path().join("state.db"))?;
    put(
        &db,
        "run_clock",
        "start",
        json!({"monotonic":crate::mono()-11.}),
    );
    put(
        &db,
        "run_stop",
        "end",
        json!({"reason":"completed","elapsed_seconds":10,"observed_seconds":10}),
    );
    for t in [0, 9999] {
        rec.append(&json!({"run":id,"segment":"qa","key":t.to_string(),"kind":"sample","data":{},"wall":1.0,"t_ms":t}))?
    }
    assert!(runner::classify(&e, &db, id).is_err());
    put(&db, "budget_stop", "7", json!({"at":1}));
    assert_eq!(runner::classify(&e, &db, id)?, "budget_stop");
    rec.append(&json!({"run":id,"segment":"qa","key":"late","kind":"gap","data":{"reason":"storage_limit"},"wall":1.0,"t_ms":10000}))?;
    assert!(
        runner::classify(&e, &db, id)
            .unwrap_err()
            .to_string()
            .contains("recording_gap")
    );
    Ok(())
}
#[test]
fn operator_stop_reaches_worker_while_game_start_blocks() -> Result<()> {
    struct Interrupt {
        fake: Fake,
        stop: AtomicBool,
        drained: AtomicBool,
    }
    impl Executor for Interrupt {
        fn command(
            &self,
            program: &str,
            args: &[&str],
            timeout: u32,
        ) -> Result<(bool, String, String)> {
            let result = self.fake.command(program, args, timeout)?;
            if args.first() == Some(&"compose")
                && args.get(7) == Some(&"up")
                && args.last() == Some(&"game")
            {
                self.stop.store(true, Ordering::SeqCst);
                let limit = Instant::now() + Duration::from_secs(3);
                while !self.drained.load(Ordering::SeqCst) && Instant::now() < limit {
                    thread::sleep(Duration::from_millis(5));
                }
                assert!(self.drained.load(Ordering::SeqCst));
            }
            Ok(result)
        }
    }
    let (_tmp, mut e) = experiment()?;
    e.repetitions = 2;
    let exec = Interrupt {
        fake: Fake::default(),
        stop: AtomicBool::new(false),
        drained: AtomicBool::new(false),
    };
    let run = runner::run(
        &e,
        &exec,
        &|config, stop| {
            let socket =
                Path::new(config["socket_directory"].as_str().unwrap()).join("worker.sock");
            let _sock = UnixDatagram::bind(socket).unwrap();
            while !stop.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(5));
            }
            assert!(runner::lease(&e.output).is_err());
            exec.drained.store(true, Ordering::SeqCst);
            Ok(())
        },
        &exec.stop,
    );
    assert!(run.unwrap_err().to_string().contains("operator"));
    assert_eq!(
        ReplayReader::open(e.recording())?.run("qa:native:0")?["status"],
        "interrupted"
    );
    assert!(!e.output.join("native-1").exists());
    assert!(exec.fake.compose.borrow().iter().any(|op| op == "down"));
    Ok(())
}

#[test]
fn worker_seed_cannot_import_accounting_or_command_state() -> Result<()> {
    for kind in ["pending", "budget_stop", "operator"] {
        let (_tmp, mut e) = experiment()?;
        publish_json(
            &e.fixture.join("worker-state.json"),
            &json!([
                {"kind":"policy","key":"prior","data":{}},{"kind":kind,"key":"invalid","data":{}}
            ]),
        )?;
        e.expected_initial_sha256 = fixture_hash(&e.fixture, &e.world_map)?;
        let fake = Fake::default();
        let err = runner::run(
            &e,
            &fake,
            &|_, _| panic!("seeded forbidden records"),
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(err.to_string().contains("learning records"));
        let db = read_db(&e.output.join("native-0/worker.sqlite3"))?;
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM records", [], |r| r.get::<_, i64>(0))?,
            0
        );
    }
    Ok(())
}
