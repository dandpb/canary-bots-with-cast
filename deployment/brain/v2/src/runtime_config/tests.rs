use super::*;
use std::fs;

fn fixture() -> Value {
    json!({"socket_directory":"/tmp/pilot","state_file":"/tmp/state.sqlite3","bots":[7]})
}

#[test]
fn defaults_and_invalid_scalars() {
    let cfg = validate(fixture()).unwrap();
    assert_eq!(cfg["mode"], "shadow");
    assert_eq!(cfg["provider"], "openai");
    assert_eq!(cfg["decision_timeout"], 1.2);
    assert_eq!(cfg["max_awake_bots"], 6);
    assert_eq!(cfg["monthly_usd"], 50);
    assert_eq!(cfg["exploration"], 0.15);
    assert_eq!(cfg["memory_mode"], "existing");
    assert_eq!(cfg["operator_host"], "127.0.0.1");
    assert_eq!(validate(cfg.clone()).unwrap(), cfg);
    for (key, value) in [
        ("extra", json!("secret-marker")),
        ("provider", json!("unsupported")),
        ("mode", json!("ACTIVE")),
        ("bots", json!([])),
        ("bots", json!([7, 8, 9, 10])),
        ("bots", json!([7, 7])),
        ("bots", json!([0])),
        ("decision_timeout", json!(3.1)),
        ("exploration", json!(0.51)),
        ("operator_port", json!(1023)),
        ("operator_host", json!("10.0.0.1")),
        ("learning", json!("false")),
        ("monthly_usd", json!(51)),
        ("run_cap_nanousd", json!(100)),
        ("max_human_party_bots", json!(11)),
        ("native_source_revision", json!("A".repeat(40))),
        (
            "operator_monitor",
            json!({"game_status_host":"invalid.example"}),
        ),
        ("operator_monitor", json!({"game_status_port":0})),
    ] {
        let mut input = fixture();
        input[key] = value;
        let err = validate(input).unwrap_err();
        assert!(!err.contains("secret-marker"));
    }
}

#[test]
fn roster_rules_and_direct_orders() {
    let mut cfg = fixture();
    cfg["bots"] = json!([]);
    cfg["awake_autonomy"] = json!(true);
    cfg["decision2"] = json!({"mode":"active"});
    cfg["brain_policy"] = json!("combined");
    cfg["operator_monitor"] = json!({"game_status_host":"game"});
    let parsed = validate(cfg.clone()).unwrap();
    assert_eq!(parsed["operator_monitor"]["game_status_port"], 7173);
    assert!(parsed["decision2"]["configuration_sha256"].is_null());
    cfg["decision2"]["configuration_sha256"] = json!("0".repeat(64));
    assert!(validate(cfg.clone()).is_err());
    cfg["decision2"] = Value::Null;
    cfg["provider"] = json!("native");
    assert!(validate(cfg.clone()).is_err());
    cfg["brain_policy"] = json!("standard");
    assert!(validate(cfg.clone()).is_ok());
    cfg["recording"] = json!({"path":"/tmp/recording.db","namespace":"x"});
    assert!(validate(cfg).is_err());
}

#[test]
fn private_file_named_variables_and_redacted_errors() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture");
    fs::write(
        &path,
        "OPENAI_API_KEY=invalid\nOPENAI_API_KEY=sk-test-only\r\nGEMINI_API_KEY=value=2\n",
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        read_credential(&path, "OPENAI_API_KEY").unwrap(),
        "sk-test-only"
    );
    assert_eq!(read_credential(&path, "GEMINI_API_KEY").unwrap(), "value=2");
    assert!(
        !read_credential(&path, "LITELLM_API_KEY")
            .unwrap_err()
            .contains("test-only")
    );
    symlink(&path, dir.path().join("alias")).unwrap();
    assert!(read_credential(&dir.path().join("alias"), "OPENAI_API_KEY").is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    assert!(read_credential(&path, "OPENAI_API_KEY").is_err());
    assert!(read_credential(dir.path(), "OPENAI_API_KEY").is_err());
}

#[test]
fn recording_paths_and_supervision() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("db");
    let alias = dir.path().join("alias");
    fs::write(&file, []).unwrap();
    fs::hard_link(&file, &alias).unwrap();
    let mut input = fixture();
    input["state_file"] = json!(file);
    input["recording"] = json!({"path":alias,"namespace":"pair"});
    assert!(validate(input.clone()).is_err());
    input["recording"]["path"] = json!(dir.path().join("absent/../db"));
    assert!(validate(input.clone()).is_err());
    let linked_parent = dir.path().join("to-state");
    std::os::unix::fs::symlink(dir.path(), &linked_parent).unwrap();
    input["budget_file"] = json!(dir.path().join("future.sqlite"));
    input["recording"]["path"] = json!(linked_parent.join("future.sqlite"));
    assert!(validate(input.clone()).is_err());
    input["recording"]["path"] = json!(dir.path().join("event.sqlite"));
    input["benchmark_supervision"] = json!(true);
    input["run_seconds"] = json!(10);
    assert!(validate(input.clone()).is_err());
    let pin = "a".repeat(40);
    input["recording"]["manifests"] =
        json!([{"run_id":"test","lineage":"a","bot_id":7,"source_revision":pin}]);
    let result = validate(input.clone()).unwrap();
    assert_eq!(result["native_source_revision"], pin);
    assert_eq!(result["recording"]["sample_ms"], 1000);
    input["native_source_revision"] = json!("b".repeat(40));
    assert!(validate(input.clone()).is_err());
    input["native_source_revision"] = Value::Null;
    input["recording"]["manifests"][0]["bot_id"] = json!(8);
    assert!(validate(input).is_err());
}

#[test]
fn example_files_and_split_decision_routes() {
    let fixture = load(Path::new("../worker.example.json")).unwrap();
    assert_eq!(fixture["provider"], "openai");
    let mut cfg = load(Path::new("../worker-replay.example.json")).unwrap();
    assert_eq!(cfg["provider"], "litellm");
    cfg["recording"] = Value::Null;
    cfg["responses_gateway"] = cfg["gateway"].clone();
    assert!(validate(cfg.clone()).is_err());
    cfg["gateway"]["decision_api"] = json!("decisions");
    cfg["gateway"]["decisions_output_nanousd"] = json!(0);
    cfg["decision2"] = json!({"mode":"shadow"});
    assert!(validate(cfg.clone()).is_err());
    cfg["decision2"]["configuration_sha256"] = json!("f".repeat(64));
    assert!(validate(cfg).is_ok());
}

fn call(file: &Path, args: &[&str]) -> Result<String, String> {
    let mut options: Vec<String> = args.iter().map(|v| v.to_string()).collect();
    options.extend(["--state".into(), file.to_str().unwrap().into()]);
    admin(&options)
}

#[test]
fn admin_checkpoint_keeps_costs_and_rejects_duplicate_charges() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("state.sqlite3");
    let db = crate::storage::open(&file).unwrap();
    let original = json!({"version":"bandit-v1","actions":{}});
    crate::session::put(&db, "policy", "7:town", &original).unwrap();
    crate::session::put(&db, "recent", "7", &json!({"actions":["hunt:a"]})).unwrap();
    call(&file, &["checkpoint", "--name", "baseline"]).unwrap();
    call(&file, &["forget", "--kind", "policy", "--key", "7:town"]).unwrap();
    let month = chrono::Utc::now()
        .with_timezone(&chrono_tz::America::Sao_Paulo)
        .format("%Y-%m")
        .to_string();
    let cost = [
        "record-cost",
        "--month",
        &month,
        "--id",
        "probe",
        "--nanousd",
        "7",
    ];
    call(&file, &cost).unwrap();
    assert!(call(&file, &cost).is_err());
    assert!(call(&file, &["forget", "--kind", "request", "--key", "probe"]).is_err());
    let before: Value = serde_json::from_str(&call(&file, &["inspect"]).unwrap()).unwrap();
    assert_eq!(before["policy"], json!([]));
    call(&file, &["rollback", "--name", "baseline"]).unwrap();
    let after: Value = serde_json::from_str(&call(&file, &["status"]).unwrap()).unwrap();
    assert_eq!(after["budget_nanousd"]["spent"], 7);
    assert_eq!(after["budget_nanousd"]["reserved"], 0);
    assert_eq!(after["policy"], json!([["7:town", original]]));
    assert_eq!(after["recent"][0][0], "7");
}

#[test]
fn reconcile_timeout_is_atomic_and_bound_to_a_single_request() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("budget.sqlite3");
    let db = crate::storage::open(&file).unwrap();
    let month = "2026-11";
    let proof = "a".repeat(64);
    let other = "b".repeat(64);
    for id in ["charged", "free", "inflight"] {
        crate::ledger::reserve(&db, id, 1000, month, "decisions", "", None).unwrap();
        if id != "inflight" {
            let diagnostic = json!({"error":"TimeoutError", "stage":"provider.transmit",
                "endpoint":"decisions","unsettled":true,"reserved_nanousd":1000});
            crate::session::put(&db, "request", id, &diagnostic).unwrap();
        }
    }
    let reconcile = |id: &str, month: &str, amount: &str, receipt: &str| {
        call(
            &file,
            &[
                "reconcile-timeout",
                "--id",
                id,
                "--month",
                month,
                "--nanousd",
                amount,
                "--receipt-sha256",
                receipt,
            ],
        )
    };
    let totals = |m| crate::ledger::budget(&db, m).unwrap();
    assert!(reconcile("inflight", month, "0", &proof).is_err());
    assert!(reconcile("charged", month, "0", "unknown").is_err());
    assert!(reconcile("charged", "2026-12", "0", &proof).is_err());
    assert!(reconcile("charged", month, "-1", &proof).is_err());
    assert!(reconcile("charged", month, "1001", &proof).is_err());
    db.execute_batch("CREATE TRIGGER fail_receipt BEFORE INSERT ON records WHEN NEW.kind='timeout_receipt' BEGIN SELECT RAISE(ABORT,'forced'); END;").unwrap();
    assert!(reconcile("charged", month, "80", &proof).is_err());
    assert_eq!(totals(month)["reserved"], 3000);
    db.execute_batch("DROP TRIGGER fail_receipt").unwrap();
    reconcile("charged", month, "80", &proof).unwrap();
    assert!(reconcile("charged", month, "80", &proof).is_err());
    assert!(reconcile("charged", month, "0", &other).is_err());
    assert!(reconcile("free", month, "0", &proof).is_err());
    reconcile("free", month, "0", &other).unwrap();
    assert_eq!(totals(month)["spent"], 80);
    assert_eq!(totals(month)["reserved"], 1000);
    assert_eq!(totals("2026-12")["spent"], 0);
    assert_eq!(totals("2026-12")["reserved"], 1000);
    let meta: Value = crate::session::get(&db, "request", "charged")
        .unwrap()
        .unwrap();
    assert_eq!(meta["error"], "TimeoutError");
    assert_eq!(meta["unsettled"], false);
    assert_eq!(meta["reserved_nanousd"], 0);
    assert_eq!(meta["spent"], 80);
    let receipt: Value = crate::session::get(&db, "timeout_receipt", &proof)
        .unwrap()
        .unwrap();
    assert_eq!(receipt["id"], "charged");
    assert_eq!(receipt["reserved_nanousd"], 1000);
    assert_eq!(receipt["spent_nanousd"], 80);
}

#[test]
fn invalid_admin_flags_never_open_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("missing");
    for args in [
        &["forget", "--kind", "episode", "--key", "1"][..],
        &["rollback"],
        &["checkpoint", "--name", ""],
        &["status", "--name", "unsupported"],
        &["inspect", "--state", "unwanted"],
        &["record-cost", "--month=2026-11", "--id=a", "--nanousd=0"],
        &[
            "reconcile-timeout",
            "--month=2026-11",
            "--id=a",
            "--nanousd=0",
            "--receipt-sha256=missing",
        ],
        &["unknown"],
    ] {
        assert!(call(&db, args).is_err());
    }
    assert!(!db.exists());
}

#[test]
fn reconciliation_leaves_unrelated_files_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("other");
    for content in [b"ordinary".as_slice(), b""] {
        std::fs::write(&file, content).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(
            call(
                &file,
                &[
                    "reconcile-timeout",
                    "--month=2026-11",
                    "--id=abc",
                    "--nanousd=0",
                    "--receipt-sha256",
                    &"a".repeat(64)
                ]
            )
            .is_err()
        );
        assert_eq!(std::fs::read(&file).unwrap(), content);
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
    let db = rusqlite::Connection::open(&file).unwrap();
    db.execute_batch("CREATE TABLE requests(id TEXT)").unwrap();
    drop(db);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let before = std::fs::read(&file).unwrap();
    assert!(
        call(
            &file,
            &[
                "reconcile-timeout",
                "--month=2026-11",
                "--id=abc",
                "--nanousd=0",
                "--receipt-sha256",
                &"a".repeat(64)
            ]
        )
        .is_err()
    );
    assert_eq!(std::fs::read(&file).unwrap(), before);
}

#[test]
fn reconciliation_never_creates_a_missing_ledger() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("missing");
    assert!(
        call(
            &file,
            &[
                "reconcile-timeout",
                "--month=2026-11",
                "--id=abc",
                "--nanousd=0",
                "--receipt-sha256",
                &"a".repeat(64)
            ]
        )
        .is_err()
    );
    assert!(!file.exists());
}

#[test]
fn rollback_on_malformed_recent_does_not_delete_live_policy() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("state.sqlite3");
    let db = crate::storage::open(&file).unwrap();
    let live = json!({"version":"bandit-v1","actions":{"rest":1}});
    crate::session::put(&db, "policy", "known", &live).unwrap();
    let invalid = json!({"version":"bandit-v1","policy":[],"recent":[["bot",null]]});
    crate::session::put(&db, "checkpoint", "broken", &invalid).unwrap();
    assert!(call(&file, &["rollback", "--name=broken"]).is_err());
    let after: Value = serde_json::from_str(&call(&file, &["inspect"]).unwrap()).unwrap();
    assert_eq!(after["policy"], json!([["known", live]]));
}

#[test]
fn admin_reports_hide_private_fields_and_preserve_stored_records() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("state.sqlite3");
    let db = crate::storage::open(&file).unwrap();
    let data = json!({"lease":"example","nested":{"api_key":"example","issue":"Bearer example"}});
    for (kind, command) in [("status", "status"), ("memory", "inspect")] {
        crate::session::put(&db, kind, "bot", &data).unwrap();
        let text = call(&file, &[command]).unwrap();
        assert!(!text.contains("example"));
        assert!(text.contains("[redacted]"));
        let stored: Value = crate::session::get(&db, kind, "bot").unwrap().unwrap();
        assert_eq!(stored, data);
    }
}

#[test]
fn record_cost_respects_remaining_budget_without_partial_reserve() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("state.sqlite3");
    let cost = |id: &str, amount: &str| {
        call(
            &file,
            &[
                "record-cost",
                "--month=2025-12",
                "--id",
                id,
                "--nanousd",
                amount,
            ],
        )
    };
    assert!(cost("first", "49999999999").is_ok());
    assert!(cost("other", "2").is_err());
    assert!(cost("other", "1").is_ok());
    let db = crate::storage::open(&file).unwrap();
    let totals = crate::ledger::budget(&db, "2025-12").unwrap();
    assert_eq!(totals["spent"], 50_000_000_000i64);
    assert_eq!(totals["reserved"], 0);
    assert_eq!(totals["available"], 0);
}

#[test]
fn checkpoint_overflow_keeps_the_previous_snapshot_and_all_live_rows() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("state.sqlite3");
    let db = crate::storage::open(&file).unwrap();
    call(&file, &["checkpoint", "--name=baseline"]).unwrap();
    db.execute_batch("WITH RECURSIVE ids(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM ids WHERE n<1001)
                      INSERT INTO records(kind,key,data) SELECT 'policy',CAST(n AS TEXT),'{}' FROM ids").unwrap();
    assert!(call(&file, &["checkpoint", "--name=baseline"]).is_err());
    assert!(call(&file, &["rollback", "--name=baseline"]).is_err());
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM records WHERE kind='policy'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1001);
    let saved: Value = crate::session::get(&db, "checkpoint", "baseline")
        .unwrap()
        .unwrap();
    assert_eq!(saved["policy"], json!([]));
}

fn probe(path: &Path, command: &str, args: &[&str]) -> Result<String, String> {
    let mut options = vec![
        command.to_owned(),
        "--config".into(),
        path.to_string_lossy().into_owned(),
    ];
    options.extend(args.iter().map(|v| v.to_string()));
    admin(&options)
}

#[test]
fn route_reports_only_provider_and_decisions_dependency() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("worker.json");
    for (cfg, expected) in [
        (json!({"credential_file":"private"}), "openai 0"),
        (json!({"provider":"fake","gateway":null}), "fake 0"),
        (json!({"provider":"native"}), "native 0"),
        (json!({"decision2":{"mode":"shadow"}}), "openai 1"),
        (
            json!({"provider":"litellm","gateway":{"base_url":"http://litellm:4000/v1"}}),
            "litellm 0",
        ),
        (
            json!({"provider":"litellm","gateway":{"base_url":"http://litellm-decisions:4000/v1"}}),
            "litellm 1",
        ),
        (
            json!({"provider":"litellm","responses_gateway":{"base_url":"http://litellm-decisions:4000/v1"}}),
            "litellm 1",
        ),
    ] {
        fs::write(&path, cfg.to_string()).unwrap();
        assert_eq!(probe(&path, "route", &[]).unwrap(), expected);
    }
    fs::write(&path, r#"{"provider":"private"}"#).unwrap();
    assert!(probe(&path, "route", &[]).is_err());
    assert!(probe(&path, "route", &["--state", "other"]).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn bot_status_reads_live_wal_and_closed_state_without_migration() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("worker.json");
    let file = dir.path().join("state #1?version=2.sqlite");
    fs::write(&config, json!({"state_file":file}).to_string()).unwrap();
    let read = |id: &str| probe(&config, "bot-status", &["--bot", id]);
    assert!(read("65001").is_err());
    assert!(!file.exists());
    let db = rusqlite::Connection::open(&file).unwrap();
    db.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE records(kind TEXT, key TEXT, data TEXT, PRIMARY KEY(kind,key));").unwrap();
    let expected = json!({"position":[1,2,3],"objective":"hunt","state":"awake","health":23,
        "potions":3,"xp":50,"level":8,"objective_defeats":7,"last_observation":123.5,
        "eligible":false,"kills":8,"target":null,"waypoint":1,"script":"walk"});
    let mut value = expected.clone();
    value["credential"] = json!("private");
    value["lease"] = json!("private");
    value["bot_id"] = json!(65001);
    crate::session::put(&db, "status", "65001", &value).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&read("65001").unwrap()).unwrap(),
        expected
    );
    assert_eq!(read("65002").unwrap(), "{}");
    assert!(read("0").is_err());
    assert!(read("65001 OR 1").is_err());
    assert!(probe(&config, "bot-status", &[]).is_err());
    drop(db);
    let bytes = fs::read(&file).unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    assert_eq!(
        serde_json::from_str::<Value>(&read("65001").unwrap()).unwrap(),
        expected
    );
    assert_eq!(bytes, fs::read(&file).unwrap());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn decision2_focus_requires_a_fixed_bot_outside_benchmarks() {
    for mode in ["active", "shadow"] {
        let mut input = fixture();
        input["decision2"] = json!({"mode":mode});
        input["bots"] = json!([7, 8, 9]);
        input["awake_autonomy"] = json!(true);
        input["dynamic_human_party"] = json!(true);
        input["recording"] = json!({"path":"/tmp/focus.db","namespace":"focus","focus_bot":7});
        let normalized = validate(input.clone()).unwrap();
        assert_eq!(validate(normalized.clone()).unwrap(), normalized);
        for bad in [json!(10), json!("7"), json!(0), Value::Null] {
            let mut c = input.clone();
            c["recording"]["focus_bot"] = bad;
            assert!(validate(c).is_err());
        }
        for (key, value) in [
            ("run_seconds", json!(120)),
            ("run_cap_nanousd", json!(100)),
            ("benchmark_supervision", json!(true)),
            ("decision2", Value::Null),
        ] {
            let mut c = input.clone();
            c[key] = value;
            assert!(validate(c).is_err());
        }
        input["recording"]["manifests"] = json!([{"bot_id":7,"run_id":"test","lineage":"test"}]);
        assert!(validate(input).is_err());
    }
}
