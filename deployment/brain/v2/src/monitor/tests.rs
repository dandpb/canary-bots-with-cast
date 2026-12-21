use super::*;
use std::{net::TcpListener, thread};
use tempfile::tempdir;

fn database(path: &Path) -> Connection {
    let db = Connection::open(path).unwrap();
    db.execute_batch("CREATE TABLE records(kind TEXT,key TEXT,data TEXT,PRIMARY KEY(kind,key));
 CREATE TABLE requests(id TEXT PRIMARY KEY,endpoint TEXT,created REAL,month TEXT,reserved INTEGER,spent INTEGER);").unwrap();
    db
}

fn put(db: &Connection, kind: &str, key: &str, value: Value) {
    db.execute(
        "INSERT OR REPLACE INTO records VALUES (?,?,?)",
        params![kind, key, value.to_string()],
    )
    .unwrap();
}

fn config(path: &Path) -> MonitorConfig {
    MonitorConfig {
        state: path.to_owned(),
        ..Default::default()
    }
}

fn analytics(path: &Path) -> Analytics {
    Analytics::new(config(path)).unwrap()
}

#[test]
fn bounded_read_only_sources() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let api = analytics(&path);
    assert!(api.overview(3600).is_err());
    assert!(!path.exists());
    database(&path);
    for n in [0, 59, 604801, i64::MAX] {
        assert!(api.overview(n).is_err());
        assert!(api.learning(n, None).is_err());
    }
    for key in [
        "brain:0",
        "brain:01",
        "brain:4294967296",
        "world:\n",
        "world:\u{200b}",
        "unknown:A",
    ] {
        assert!(api.trajectory(key, &[]).is_err());
    }
    let db = read_db(&path).unwrap();
    assert_eq!(
        db.query_row("PRAGMA temp_store", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        2
    );
    assert!(db.execute_batch("DELETE FROM records").is_err());
    let alias = dir.path().join("alias");
    fs::hard_link(&path, &alias).unwrap();
    assert!(
        Analytics::new(MonitorConfig {
            history: Some(alias),
            ..config(&path)
        })
        .is_err()
    );
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(read_db(&link).is_err());
    let other = dir.path().join("unrelated");
    database(&other);
    assert!(
        Analytics::new(MonitorConfig {
            history: Some(other),
            ..config(&path)
        })
        .is_err()
    );
}

#[test]
fn pending_xp_needs_a_current_ordered_checkpoint() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let db = database(&path);
    let at = now();
    let saved = at - 5.;
    let file = dir.path().join("progress-65001.json");
    fs::write(
        &file,
        json!({
            "started_at": at-15.,
            "through": at,
            "saved_at": saved,
            "xp": 100
        })
        .to_string(),
    )
    .unwrap();
    let api = Analytics::new(MonitorConfig {
        game_logs: Some(dir.path().to_owned()),
        ..config(&path)
    })
    .unwrap();
    for (xp, t, pending) in [
        (110, at, Some(10)),
        (100, at, Some(0)),
        (90, at, None),
        (120, saved - 1., None),
        (120, at - 60., None),
    ] {
        put(
            &db,
            "status",
            "65001",
            json!({
                "last_observation": t,
                "xp": xp,
                "name": "Grizzle",
                "position": [42, 12, 7],
                "secret": "private",
                "fallback": "private text"
            }),
        );
        let view = api.overview(60).unwrap();
        assert_eq!(view["bots"][0]["pending_xp"], json!(pending));
        assert_eq!(view["bots"][0]["checkpoint_at"], saved);
        assert!(!view.to_string().contains("private"));
    }
    assert!(progress(Some(dir.path()), at + 46., &json!({})).is_none());
    assert_eq!(api.live_status().unwrap()["sources"][0]["state"], "stale");
    let snapshot = Analytics::new(MonitorConfig {
        snapshot_max_age: Some(30),
        ..config(&path)
    })
    .unwrap();
    assert_eq!(
        snapshot.live_status().unwrap()["sources"][0]["state"],
        "current"
    );
}

#[test]
fn separate_usage_is_authoritative_and_expires() {
    let dir = tempdir().unwrap();
    let state = dir.path().join("state");
    let ledger = dir.path().join("ledger");
    let db = database(&state);
    let api = Analytics::new(MonitorConfig {
        ledger: Some(ledger.clone()),
        cap_nanousd: Some(500),
        snapshot_max_age: Some(30),
        ..config(&state)
    })
    .unwrap();
    let at = now();
    let month = chrono::Utc::now()
        .with_timezone(&chrono_tz::America::Sao_Paulo)
        .format("%Y-%m")
        .to_string();
    db.execute(
        "INSERT INTO requests VALUES ('wrong','decisions',?,?,900,900)",
        params![at, month],
    )
    .unwrap();
    let gap = api.overview(3600).unwrap();
    assert_eq!(gap["usage"]["available"], false);
    assert!(gap["usage"]["totals"]["attempts"].is_null());
    assert!(!ledger.exists());
    let budget = database(&ledger);
    budget.execute("INSERT INTO requests VALUES ('a','g:decisions',?1,?2,200,50),('b','responses',?1,?2,100,NULL),('c','other',1,'2020-01',110,NULL)",params![at,month]).unwrap();
    put(
        &budget,
        "request",
        "a",
        json!({
            "usage": {"input_tokens": 42,
                "output_tokens": 1},
            "elapsed_ms": 99,
            "route": "gpt-6-luna · SDK"
        }),
    );
    put(
        &budget,
        "request",
        "b",
        json!({
            "elapsed_ms": 100,
            "error": "Timeout private",
            "route": "private"
        }),
    );
    let usage = metrics::read_usage(&api.config, &db, at - 60., at, 60).unwrap();
    assert_eq!(
        usage["totals"],
        json!({
            "attempts": 2,
            "settled": 1,
            "unsettled": 1,
            "recorded_errors": 1,
            "timeouts": 1,
            "spent_nanousd": 50,
            "reserved_nanousd": 100,
            "input_tokens": 42,
            "output_tokens": 1,
            "avg_latency_ms": 100
        })
    );
    assert_eq!(usage["budget"]["available"], 240);
    assert_eq!(usage["budget"]["reserved_prior_nanousd"], 110);
    assert_eq!(usage["buckets"][0]["endpoints"]["responses"]["attempts"], 1);
    assert!(!usage.to_string().contains("private"));
    drop(budget);
    File::open(&ledger)
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(60))
        .unwrap();
    let gap = api.overview(60).unwrap();
    assert_eq!(gap["usage"]["available"], false);
    assert!(gap["usage"]["budget"]["spent"].is_null());
}

#[test]
fn episodes_stream_all_retained_rows_and_keep_zero_scores() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let db = database(&path);
    // SQLite json_object can round a fractional timestamp past the inclusive edge.
    let at = now().floor() - 2.;
    for (i, (status, reward, terminal)) in [
        ("completed", json!(0), true),
        ("failed", json!(0.5), true),
        ("running", json!(1), false),
        ("failed", json!(true), true),
        ("failed", json!(2), true),
    ]
    .into_iter()
    .enumerate()
    {
        put(
            &db,
            "episode",
            &i.to_string(),
            json!({
                "started": at,
                "bot": 1,
                "candidate": "hunt:5",
                "status": status,
                "reward": reward,
                "terminal": terminal
            }),
        );
    }
    for i in 0..3 {
        put(
            &db,
            "episode",
            &format!("r{i}"),
            json!({
                "started": at,
                "bot": 2,
                "candidate": "retreat",
                "status": "completed",
                "reason": "temple_reached",
                "terminal": i != 0,
                "metrics": {"retreat_arrived": true,
                    "retreat_protected": i == 2}
            }),
        );
    }
    let view = analytics(&path).overview(3600).unwrap();
    let tasks = &view["episodes"];
    assert_eq!(tasks["temple_arrivals"], 2);
    assert_eq!(tasks["protected_arrivals"], 1);
    assert_eq!(tasks["actions"][0]["mean_reward"], 0.25);
    assert_eq!(tasks["actions"][0]["completion_rate"], 0.25);
    db.execute("WITH RECURSIVE seq(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<5001) INSERT INTO records SELECT 'episode','x'||i,json_object('bot',3,'started',?,'status','open') FROM seq",[at]).unwrap();
    let tasks = episodes(&db, at - 60., at, None).unwrap();
    assert_eq!(tasks["total"], 5009);
    assert_eq!(tasks["recent"].as_array().unwrap().len(), 40);
    let individual = analytics(&path).trajectory("brain:1", &[]).unwrap();
    assert_eq!(individual["episodes"]["truncated"], true);
    assert_eq!(individual["episodes"]["total"], 5);
}

#[test]
fn learned_policy_and_retained_evidence_are_distinct() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let db = database(&path);
    let catalog = dir.path().join("hunts.csv");
    fs::write(&catalog, "\u{feff}id,name\n5,\"Rats, Cave\"\n").unwrap();
    let api = Analytics::new(MonitorConfig {
        hunt_catalog: Some(catalog),
        ..config(&path)
    })
    .unwrap();
    let context = "v1:1:2:3:4:5:6";
    for id in [1, 2] {
        put(
            &db,
            "policy",
            &format!("{id}:{context}"),
            json!({
                "version": "bandit-v1",
                "actions": {"hunt:5":{"count": 9,
                        "mean": 0.4},
                    "resupply": {"count": 1,
                        "mean": 1},
                    "private": {"count": 3,
                        "mean": 1},
                    "hunt:6":{"count": true,
                        "mean": 0.1}}
            }),
        );
    }
    for i in 0..12 {
        put(
            &db,
            "episode",
            &i.to_string(),
            json!({
                "started": now()-if i == 0{300.}else{2.},
                "bot": 1,
                "candidate": "hunt:5",
                "context": context,
                "status": "completed",
                "reward": 0.5,
                "terminal": i != 1,
                "private": "private",
                "metrics": {"xp_delta": -50}
            }),
        );
    }
    let report = api.learning(60, Some(1)).unwrap();
    assert_eq!(
        report["summary"],
        json!({
            "bots": 1,
            "contexts": 1,
            "actions": 2,
            "samples": 10,
            "usable": 1,
            "rewarded_episodes": 10
        })
    );
    assert_eq!(report["trend"][0]["mean"], 0.5);
    assert_eq!(report["bots"].as_array().unwrap().len(), 2);
    assert_eq!(report["policy"][0]["hunt_name"], "Rats, Cave");
    assert!(!report.to_string().contains("private"));
    let lesson = api.lesson(1, context, "hunt:5").unwrap();
    assert_eq!(lesson["recorded_evidence"], 11);
    assert_eq!(lesson["usable"], true);
    assert_eq!(lesson["evidence"].as_array().unwrap().len(), 8);
    assert!(lesson["evidence"][0]["xp_delta"].is_null());
    assert_eq!(api.lesson(1, context, "resupply").unwrap()["usable"], false);
    assert!(api.lesson(1, context, "hunt:9").unwrap().is_null());
    assert!(api.lesson(0, context, "hunt:5").is_err());
    assert!(api.lesson(1, "secret", "hunt:5").is_err());
    assert!(api.lesson(1, context, "hunt:").is_err());
}

#[test]
fn policy_and_evidence_limits_report_partial_coverage() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let db = database(&path);
    let context = "v1:1:2:3:4:5:6";
    let mut actions = json!({});
    for i in 0..257 {
        actions[format!("hunt:{i}")] = json!({"count":3,"mean":0.5});
    }
    put(
        &db,
        "policy",
        &format!("1:{context}"),
        json!({"version":"bandit-v1","actions":actions}),
    );
    db.execute("WITH RECURSIVE seq(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<5001) INSERT INTO records SELECT 'episode','x'||i,json_object('bot',1,'started',?,'status','completed','candidate','hunt:1','context',?,'reward',0.5) FROM seq",params![now().floor(),context]).unwrap();
    let summary = analytics(&path).learning(60, None).unwrap();
    assert_eq!(summary["summary"]["rewarded_episodes"], 5000);
    assert_eq!(summary["policy"].as_array().unwrap().len(), 120);
    assert_eq!(summary["episodes"].as_array().unwrap().len(), 50);
    assert_eq!(summary["summary"]["actions"], 256);
    assert!(
        summary["truncation"]
            .as_object()
            .unwrap()
            .values()
            .all(|v| v == true)
    );
}

#[test]
fn atomic_snapshots_include_committed_wal_and_preserve_prior_readers() {
    let dir = tempdir().unwrap();
    let source = dir.path().join("source");
    let target = dir.path().join("target");
    let db = database(&source);
    db.execute_batch("PRAGMA journal_mode=WAL").unwrap();
    put(&db, "status", "1", json!({}));
    snapshot(&source, &target).unwrap();
    let previous = read_db(&target).unwrap();
    assert_eq!(
        previous
            .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "delete"
    );
    let count = |db: &Connection| {
        db.query_row("SELECT count(*) FROM records", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    assert_eq!(count(&previous), 1);
    put(&db, "status", "2", json!({}));
    snapshot(&source, &target).unwrap();
    assert_eq!(count(&previous), 1);
    assert_eq!(count(&read_db(&target).unwrap()), 2);
    assert!(snapshot(&source, &source).is_err());
    assert!(snapshot(&dir.path().join("missing"), &target).is_err());
    assert_eq!(count(&read_db(&target).unwrap()), 2);
}

#[test]
fn manifest_withdraws_old_spending_on_missing_or_invalid_sources() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("source");
    fs::create_dir(&root).unwrap();
    let source = root.join("state");
    let target = dir.path().join("out");
    let ledger = dir.path().join("ledger");
    let manifest = dir.path().join("manifest");
    let db = database(&source);
    put(&db, "status", "1", json!({"xp":3}));
    let publish = |budget: &str| {
        fs::write(
            &manifest,
            json!({"version":1,"state_file":"state","budget_file":budget}).to_string(),
        )
        .unwrap();
        publish_snapshots(&source, &target, &manifest, &ledger)
    };
    publish("state").unwrap();
    assert!(snapshot::same(&target, &ledger));
    put(&db, "status", "1", json!({"xp":9}));
    for bad in ["missing", "../out", "/etc/file", "", "bad\0path"] {
        assert!(publish(bad).is_err());
        assert!(!ledger.exists());
        assert_eq!(analytics(&target).overview(60).unwrap()["bots"][0]["xp"], 9);
    }
    assert!(!root.join("missing").exists());
    database(&root.join("budget"));
    publish("budget").unwrap();
    assert!(!snapshot::same(&target, &ledger));
    assert!(publish_snapshots(&source, &target, &manifest, &target).is_err());
    assert!(target.exists());
}

#[test]
fn history_survives_restarts_prunes_by_source_and_breaks_lines() {
    let dir = tempdir().unwrap();
    let state = dir.path().join("state");
    database(&state);
    let history = dir.path().join("history");
    let open = || {
        Analytics::new(MonitorConfig {
            history: Some(history.clone()),
            ..config(&state)
        })
        .unwrap()
    };
    let api = open();
    let at = now() - 200.;
    for (offset, z) in [(0., 7), (10., 8), (70., 8)] {
        let t = at + offset;
        let bot = json!({
            "id": 1,
            "fresh": true,
            "position": [320, 410, z],
            "last_observation": t,
            "xp": 100,
            "defeats": 2,
            "private": "secret"
        });
        let map = Frame {
            at: t,
            bots: HashMap::from([("thorn".to_owned(), json!({"position":[320,410,z]}))]),
            truncated: false,
        };
        for _ in 0..2 {
            api.capture(std::slice::from_ref(&bot), Some(&map), t)
                .unwrap();
        }
    }
    drop(api);
    let restarted = open();
    let view = restarted.trajectory("brain:1", &[]).unwrap();
    assert_eq!(view["storage"], "monitor_history");
    assert_eq!(view["points"].as_array().unwrap().len(), 3);
    assert_eq!(view["points"][1]["break_before"], true);
    assert_eq!(view["points"][2]["break_before"], true);
    assert!(!view.to_string().contains("secret"));
    assert_eq!(
        restarted.trajectory("world:Thorn", &[]).unwrap()["source"],
        "world_map_samples"
    );
    restarted.capture(&[], None, at + 5. * 3600.).unwrap();
    assert_eq!(
        restarted.trajectory("brain:1", &[]).unwrap()["storage"],
        "unavailable"
    );
    assert_eq!(
        restarted.trajectory("world:Thorn", &[]).unwrap()["storage"],
        "monitor_history"
    );
    restarted.capture(&[], None, at + 25. * 3600.).unwrap();
    assert_eq!(
        restarted.trajectory("world:Thorn", &[]).unwrap()["storage"],
        "unavailable"
    );
}

#[test]
fn tracks_sort_input_and_prefer_supervision_when_it_has_multiple_points() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let db = database(&path);
    let api = analytics(&path);
    for offset in [6., 0.] {
        put(
            &db,
            "status",
            "1",
            json!({"position":[40,50,7],"last_observation":now()-offset}),
        );
        api.sample().unwrap();
    }
    let points = [
        json!({"at":2,"position":[200,0,7]}),
        json!({"at":1,"position":[0,0,7]}),
        json!({"at":3,"position":[0,0,16]}),
    ];
    assert_eq!(
        api.trajectory("brain:1", &points[..1]).unwrap()["source"],
        "brain_poll"
    );
    let track = api.trajectory("brain:1", &points).unwrap();
    assert_eq!(track["source"], "brain_samples");
    assert_eq!(track["points"].as_array().unwrap().len(), 2);
    assert_eq!(track["points"][1]["break_before"], true);
}

#[test]
fn native_census_precedes_legacy_and_respects_outages_and_age() {
    let dir = tempdir().unwrap();
    let at = 1800000000.;
    let native = "[BotPopulation] v2 registered=20 active=14 awake=10 hibernated=4 materialized=11 humans=1 watched_bots=1 viewers=2 anchors=2";
    let legacy = "[BotHibernation] 10 bots: hibernated=9 awake=1, 2 real players";
    assert!(parse_census(&native.replace("awake=10", "awake=1")).is_none());
    assert!(parse_census(&native.replace("anchors=2", "anchors=0")).is_none());
    assert_eq!(parse_census(legacy).unwrap()["humans"], Value::Null);
    let stamp = |seconds| {
        chrono::DateTime::from_timestamp(seconds, 0)
            .unwrap()
            .to_rfc3339()
    };
    let file = dir.path().join("population.log");
    let line = json!({"time":stamp(at as i64-4),"log":native});
    fs::write(&file, format!("{line}\n{} {legacy}", stamp(at as i64))).unwrap();
    let read = |time| feeds::hibernation(dir.path(), time).unwrap();
    assert_eq!(read(at)["humans"], 1);
    assert_eq!(read(at + 120.)["version"], 1);
    fs::write(
        dir.path().join("second.log"),
        format!("{} [BotPopulation] v2 unavailable", stamp(at as i64 - 2)),
    )
    .unwrap();
    assert_eq!(read(at)["reason"], "native_unavailable");
    assert_eq!(read(at + 200.)["version"], 1);
}

#[test]
fn native_status_requires_tsqp_and_separates_online_from_census() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut request = [0; 8];
        s.read_exact(&mut request).unwrap();
        assert_eq!(&request, b"\x06\x00\xff\xffinfo");
        s.write_all(br#"<tsqp><serverinfo uptime="23" version="1.0" client="15.25"/><players online="123" peak="154"/><monsters total="321"/></tsqp>"#).unwrap();
    });
    let cfg = MonitorConfig {
        status_address: Some(("127.0.0.1".into(), addr.port())),
        ..Default::default()
    };
    let api = Analytics::new(cfg).unwrap();
    let (world, _) = api.feeds().unwrap();
    server.join().unwrap();
    assert_eq!(world["online"], 123);
    assert_eq!(world["peak"], 154);
    assert_eq!(world["monsters"], 321);
    assert_eq!(world["protocol"], "15.25");
    assert!(world["humans"].is_null());
    assert!(
        feeds::parse_native(b"<!DOCTYPE test><tsqp><players online='1'/><serverinfo/></tsqp>")
            .is_err()
    );
    assert!(feeds::parse_native(b"<tsqp><players online='1'/><serverinfo/>").is_err());
}

fn endpoint(body: Value, status: u16) -> (String, thread::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let join = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut bytes = vec![];
        loop {
            let mut buf = [0; 4096];
            let n = socket.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            if bytes.windows(4).any(|s| s == b"\r\n\r\n")
                && (bytes.starts_with(b"GET") || bytes.ends_with(b"}"))
            {
                break;
            }
        }
        let body = body.to_string();
        write!(socket,"HTTP/1.1 {status} Response\r\nConnection: close\r\nLocation: /redirected\r\nContent-Length: {}\r\n\r\n{body}",body.len()).unwrap();
        String::from_utf8(bytes).unwrap()
    });
    (format!("http://{address}/login.php"), join)
}

#[test]
fn cast_projects_only_public_fields_and_rejects_redirects() {
    for url in [
        "http://web:0/login.php",
        "http://web.example/login.php",
        "http://a@web/login.php",
        "https://web/login.php?x",
        "http://localhost/../login.php",
        "file:///login.php",
    ] {
        assert!(validate_cast_endpoint(url).is_err())
    }
    assert!(validate_cast_endpoint("http://[::1]/login.php").is_ok());
    assert_eq!(
        local_supervision_url("http://localhost:8088").unwrap(),
        "http://localhost:8088/"
    );
    assert!(local_supervision_url("http://web:8088").is_err());
    let response = json!({
        "session": "secret",
        "playdata": {"worlds": [{"name": "Canary",
                "address": "secret"}],
            "characters": [{"name": "World Guardian",
                "level": true,
                "vocation": "Elite Knight"}, {"name": "bad\ntext"}]}
    });
    for status in [200, 302] {
        let (url, server) = endpoint(response.clone(), status);
        let result = cast_directory(&url);
        let request = server.join().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(request.split_once("\r\n\r\n").unwrap().1).unwrap(),
            json!({"type":"login","accountname":"@cast","password":""})
        );
        if status == 302 {
            assert!(result.is_err())
        } else {
            assert_eq!(
                result.unwrap(),
                json!({
                    "account": "@cast",
                    "world": "Canary",
                    "characters": [{"name": "World Guardian",
                        "level": null,
                        "vocation": "Elite Knight"}]
                })
            );
        }
    }
}

#[test]
fn map_replaces_stale_coordinates_but_keeps_live_brain() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let db = database(&path);
    let (url, server) = endpoint(
        json!({
            "t": now(),
            "markers": [["Thorn", 19, 1, 11, 12, 7], ["Grizzle", 99, 2, 13, 14, 7], ["Other", 1, 1, 1, 2, 3], ["Invalid", 1, 1, 1, 2, 99]]
        }),
        200,
    );
    put(
        &db,
        "status",
        "1",
        json!({
            "name": "thorn",
            "position": [1, 1, 1],
            "last_observation": now()-600.
        }),
    );
    put(
        &db,
        "status",
        "65001",
        json!({
            "name": "Grizzle",
            "position": [1, 2, 3],
            "last_observation": now()
        }),
    );
    let api = Analytics::new(MonitorConfig {
        world_map_url: Some(url),
        ..config(&path)
    })
    .unwrap();
    let view = api.overview(60).unwrap();
    assert!(server.join().unwrap().starts_with("GET"));
    assert_eq!(view["coverage"]["world_map_bots"], 3);
    assert_eq!(view["bots"][0]["position"], json!([1, 2, 3]));
    assert_eq!(view["bots"][0]["world_map_position"], json!([13, 14, 7]));
    assert_eq!(view["bots"][2]["position"], json!([11, 12, 7]));
    assert_eq!(
        api.trajectory("world:Other", &[]).unwrap()["source"],
        "world_map_samples"
    );
}
