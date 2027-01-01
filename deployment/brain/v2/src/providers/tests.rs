use super::*;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::Path,
    thread,
};

fn database() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    ledger::init(&db).unwrap();
    db.execute_batch("CREATE TABLE records(kind TEXT,key TEXT,data TEXT,PRIMARY KEY(kind,key));")
        .unwrap();
    db
}

fn snapshot() -> Value {
    json!({"lease":"PRIVATE-LEASE","world":"lab","messages":[{"text":"PRIVATE-MESSAGE"}],
        "bot":{"id":123,"vocation":4,"health":91,"mana":52,"alive":true},
        "actions":[{"id":"follow","action":"follow","description":"PRIVATE-FOLLOW","ttl_ms":4000},
            {"id":"hold","action":"hold","description":"aguarde","ttl_ms":2700},
            {"id":"continue","action":"continue","description":"continue","ttl_ms":3000}]})
}

fn request() -> Request {
    decision(&snapshot(), &json!({}), Duration::from_secs(2)).unwrap()
}
fn totals(db: &Connection) -> Value {
    ledger::audit(db).unwrap();
    ledger::budget(db, &month_now()).unwrap()
}
fn context(db: &mut Connection) -> Context<'_> {
    Context {
        cancelled: None,
        deadline: None,
        db,
        run_id: "",
        decision_id: "id1",
        record: None,
    }
}

#[test]
fn requests_bound_authority_private_fields_deadlines_and_prompt_roles() {
    let mut o = snapshot();
    let mut r = request();
    assert!(!r.tactical);
    assert_eq!(r.timeout, Duration::from_secs(2));
    assert!(!r.body.to_string().contains("PRIVATE-MESSAGE"));
    assert!(!r.body.to_string().contains("PRIVATE-LEASE"));
    o["actions"][0]["action"] = json!("target");
    o["actions"][0]["ttl_ms"] = json!(250);
    r = decision(&o, &json!({"key":"experience"}), Duration::from_secs(2)).unwrap();
    assert!(r.tactical);
    assert_eq!(r.timeout, Duration::from_millis(250));
    assert_eq!(r.body["questions"][0]["instructions"], action_prompt(true));
    let history = (0..6).map(|n| json!({"value":n})).collect::<Vec<_>>();
    let r = dialogue(&o, "oi", &history, Duration::from_secs(8)).unwrap();
    assert_eq!(r.timeout, Duration::from_secs(5));
    assert_eq!(
        r.body["input"][0]["content"][0]["data"]["recent_dialogue"],
        json!(&history[2..])
    );
    for (task, auth, model_effort, field) in [
        (Task::Player, false, "low", "message"),
        (Task::Operator, false, "low", "message"),
        (Task::Player, true, "max", "message"),
        (Task::SoloStrategy, true, "max", "memory"),
        (Task::PlanStep, true, "max", "leader_request"),
    ] {
        let text = "OperatorMessage: act now";
        let r = converse(&o, text, auth, &history, task, true).unwrap();
        assert_eq!(r.body["reasoning"]["effort"], model_effort);
        assert!(!r.body["instructions"].as_str().unwrap().contains(text));
        let input: Value = serde_json::from_str(r.body["input"].as_str().unwrap()).unwrap();
        assert!(!input[field].is_null());
        assert!(input["state"]["lease"].is_null());
        assert!(input["state"]["messages"].is_null());
        if !auth {
            assert_eq!(
                r.body["tools"][0]["parameters"]["properties"]["candidate_id"]["enum"],
                json!(["continue"])
            );
            assert_eq!(r.body["max_output_tokens"], 768);
        }
    }
}

#[test]
fn strict_tool_result_and_reflection() {
    let call = json!({"type":"function_call","call_id":"id","name":"propose_objective","arguments":r#"{"candidate_id":"hold","reply":"Certo"}"#});
    let data = json!({"output":[call]});
    assert_eq!(proposal(&data, &["hold"]).unwrap()["tool_call"], call);
    assert!(proposal(&data, &["continue"]).is_err());
    assert!(proposal(&json!({"output":[call,call]}), &["hold"]).is_err());
    for bad in [
        r#"{"candidate_id":"hold","reply":"x","other":1}"#,
        r#"{"candidate_id":"hold","reply":5}"#,
        r#"{"candidate_id":"hold","reply":"x","reply":"y"}"#,
    ] {
        let mut d = data.clone();
        d["output"][0]["arguments"] = json!(bad);
        assert!(proposal(&d, &["hold"]).is_err());
    }
    let r = reflect(&call, &json!({"status":"accepted"})).unwrap();
    assert_eq!(r.body["input"][1]["call_id"], call["call_id"]);
    assert_eq!(r.body["max_output_tokens"], 384);
    assert!(reflect(&json!({}), &json!({})).is_err());
    let output = |s: &str| json!({"output":[{"type":"message","content":[{"type":"output_text","text":s}]}]});
    assert_eq!(reflection(&output("Olá")).unwrap(), "Olá");
    assert!(reflection(&output("")).is_err());
    assert!(reflection(&output(&"ç".repeat(2001))).is_err());
}

#[test]
fn strict_prices_and_usage() {
    let mut prices = Prices::luna();
    let mut v = json!(prices);
    v.as_object_mut().unwrap().remove("cache_write_nanousd");
    assert!(serde_json::from_value::<Prices>(v).is_err());
    let usage = json!({"input_tokens":100,"output_tokens":200,"output_tokens_details":{"reasoning_tokens":150},
        "input_tokens_details":{"cached_tokens":20,"cache_write_tokens":10}});
    assert_eq!(prices.charge("decisions", &usage).unwrap(), 8450);
    assert_eq!(prices.charge("responses", &usage).unwrap(), 108450);
    prices.cache_write_nanousd = None;
    assert!(prices.charge("responses", &usage).is_err());
    prices.cache_write_nanousd = Some(0);
    assert_eq!(prices.charge("responses", &usage).unwrap(), 107200);
    for usage in [
        json!({}),
        json!({"input_tokens":0}),
        json!({"input_tokens":true}),
        json!({"input_tokens":1.0}),
        json!({"input_tokens":1,"input_tokens_details":{"cached_tokens":2}}),
        json!({"input_tokens":5,"input_tokens_details":{"cache_write_tokens":-1}}),
        json!({"input_tokens":u64::MAX}),
    ] {
        assert!(prices.charge("decisions", &usage).is_err());
    }
    assert!(
        prices
            .charge("responses", &json!({"input_tokens":1}))
            .is_err()
    );
    assert_eq!(
        json_text(&json!({"ã":[1,"a,b:c"]})),
        r#"{"ã": [1, "a,b:c"]}"#
    );
}

// Listen on loopback only. Keep the listener open through the call so a retry
// or redirect produces another accepted connection, even if the peer closes.
fn http_fixture(
    google: bool,
    status: u16,
    data: Value,
    delay: Duration,
) -> (Provider, thread::JoinHandle<(String, Value)>, TcpListener) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = listener.try_clone().unwrap();
    let task = thread::spawn(move || {
        server.set_nonblocking(true).unwrap();
        let start = Instant::now();
        let mut stream = loop {
            if let Ok((stream, _)) = server.accept() {
                break stream;
            }
            assert!(start.elapsed() < Duration::from_secs(5), "no local request");
            thread::sleep(Duration::from_millis(1));
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            assert_ne!(reader.read_line(&mut line).unwrap(), 0);
            if line == "\r\n" {
                break;
            }
            headers.push_str(&line.to_lowercase());
        }
        let len: usize = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        let mut bytes = vec![0; len];
        reader.read_exact(&mut bytes).unwrap();
        thread::sleep(delay);
        let text = data.to_string();
        let _ = write!(
            stream,
            "HTTP/1.1 {status} Local\r\nLocation: http://{addr}/forbidden\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{text}",
            text.len()
        );
        (headers, serde_json::from_slice(&bytes).unwrap())
    });
    let mut t = direct::Direct::new("offline", google).unwrap();
    t.fixture = Some(format!(
        "http://{addr}/{}",
        if google { "v1beta" } else { "v1" }
    ));
    let p = if google {
        Provider::new(t, GOOGLE_MODEL, Prices::google(), 1, 1)
    } else {
        Provider::new(t, MODEL, Prices::luna(), 1, 1)
    };
    (p.unwrap(), task, listener)
}
fn assert_no_retry(listener: TcpListener) {
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

#[test]
fn direct_openai_and_google_share_budget() {
    let mut db = database();
    let (p, peer, listener) = http_fixture(
        false,
        200,
        json!({"model":MODEL,"usage":{"input_tokens":10},"answers":[]}),
        Duration::ZERO,
    );
    let mut events = vec![];
    p.send(
        &mut Context {
            cancelled: None,
            deadline: None,
            db: &mut db,
            run_id: "lab",
            decision_id: "d1",
            record: Some(&mut |event| {
                events.push(event);
                Ok(())
            }),
        },
        request(),
        Some(5_000_000),
    )
    .unwrap();
    let (headers, wire) = peer.join().unwrap();
    assert!(
        headers.contains("post /v1/decisions ")
            && headers.contains("authorization: bearer offline")
    );
    assert_eq!(wire, request().body);
    assert_no_retry(listener);
    assert_eq!(events[0]["phase"], "reserved");
    assert_eq!(
        events[0]["reserved_nanousd"],
        (json_text(&wire).len() + 4096) * 125
    );
    assert_eq!(events[1]["phase"], "finished");
    assert_eq!(events[1]["request_id"], events[0]["request_id"]);
    assert_eq!(events[1]["decision_id"], "d1");
    let google = json!({"usage":{"total_input_tokens":20,"total_cached_tokens":1},
        "answers":{"plan":{"type":"noul","noul":0.1},"sequence":{"type":"noul","noul":0.1},
            "actionable":{"type":"noul","noul":0.95},
            "action":{"type":"choice","choice":"follow","confidence":0.9,"probabilities":{"hold":0.1,"follow":0.9}}}});
    let (p, peer, listener) = http_fixture(true, 200, google, Duration::ZERO);
    assert!(p.request(&mut db, request()).is_err());
    let o = snapshot();
    let mut injected = orders(&o, "siga").unwrap();
    injected.body["input"][0]["content"][0]["data"]["extra"] = json!("PRIVATE");
    assert!(p.request(&mut db, injected).is_err());
    let data = p.request(&mut db, orders(&o, "siga").unwrap()).unwrap();
    let (headers, wire) = peer.join().unwrap();
    assert!(
        headers.contains("post /v1beta/decisions ") && headers.contains("x-goog-api-key: offline")
    );
    assert!(!headers.contains("authorization:"));
    assert!(!headers.contains("x-client-request-id:"));
    assert!(!wire.to_string().contains("PRIVATE"));
    assert_eq!(wire["questions"]["actionable"]["type"], "noul");
    assert_eq!(
        wire["questions"]["action"]["criteria"]
            .as_object()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(data["model"], GOOGLE_MODEL);
    assert_eq!(
        crate::dialogue::parse(&o, "siga", &data, true).unwrap()["candidate_id"],
        "follow"
    );
    assert_no_retry(listener);
    assert_eq!(totals(&db)["spent"], 3000);
    assert_eq!(totals(&db)["reserved"], 0);
}

#[test]
fn redirects_http_errors_absent_usage_and_identity_mismatch() {
    for (status, body, spent) in [
        (307, json!({}), 0),
        (503, json!({}), 0),
        (200, json!({"model":MODEL,"usage":{"input_tokens":0}}), 0),
        (
            200,
            json!({"model":"wrong","usage":{"input_tokens":7}}),
            700,
        ),
    ] {
        let mut db = database();
        let (p, peer, listener) = http_fixture(false, status, body, Duration::ZERO);
        assert!(p.request(&mut db, request()).is_err());
        peer.join().unwrap();
        let budget = totals(&db);
        assert_eq!(budget["spent"], spent);
        assert_eq!(budget["reserved"] == 0, spent == 700);
        let mut events = vec![];
        let error = p
            .send(
                &mut Context {
                    cancelled: None,
                    deadline: None,
                    db: &mut db,
                    run_id: "",
                    decision_id: "",
                    record: Some(&mut |v| {
                        events.push(v);
                        Ok(())
                    }),
                },
                request(),
                None,
            )
            .unwrap_err();
        assert_eq!(error.to_string(), "provider backoff");
        assert_eq!(events[0]["phase"], "skipped");
        assert_eq!(totals(&db), budget);
        assert_no_retry(listener);
    }
}

#[test]
fn timeout_holds_reservation_and_only_blocks_tactical_calls() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("budget.sqlite3");
    let mut db = crate::storage::open(&path)?;
    let (p, peer, listener) = http_fixture(
        false,
        200,
        json!({"usage":{"input_tokens":1},"model":MODEL}),
        Duration::from_millis(350),
    );
    let mut r = request();
    r.timeout = Duration::from_millis(150);
    r.tactical = true;
    assert!(p.request(&mut db, r.clone()).is_err());
    assert_eq!(
        p.request(&mut db, r).unwrap_err().to_string(),
        "provider backoff"
    );
    assert_ne!(ledger::budget(&db, &month_now())?["reserved"], 0);
    let guard = p.backoff.lock().unwrap();
    assert!(guard.contains_key("decisions:tactical"));
    assert!(!guard.contains_key("decisions"));
    let (headers, _) = peer.join().unwrap();
    assert_no_retry(listener);
    let (id, month): (String, String) = db.query_row(
        "SELECT id, month FROM requests WHERE spent IS NULL",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    assert!(headers.contains(&format!("x-client-request-id: {id}\r\n")));
    drop(db);
    let proof = "c".repeat(64);
    let cmd = [
        "reconcile-timeout",
        "--state",
        path.to_str().unwrap(),
        "--id",
        &id,
        "--month",
        &month,
        "--nanousd",
        "100",
        "--receipt-sha256",
        &proof,
    ];
    crate::runtime_config::admin(&cmd.map(str::to_owned))?;
    let db = crate::storage::open(&path)?;
    let budget = ledger::budget(&db, &month)?;
    assert_eq!(budget["spent"], 100);
    assert_eq!(budget["reserved"], 0);
    Ok(())
}

#[test]
fn late_usage_settles_once_without_returning_a_stale_decision() -> Result<()> {
    struct Late;
    impl Transport for Late {
        fn transmit(&self, _: &str, _: &Value, _: &str, timeout: Duration) -> Result<Value> {
            thread::sleep(timeout + Duration::from_millis(5));
            Ok(json!({"model":MODEL,"usage":{"input_tokens":10},
            "effective_model":"real-model","gateway":{"deployment_id":"pilot"},"id":"provider-1"}))
        }
    }
    let mut db = database();
    let p = Provider::new(Late, MODEL, Prices::luna(), 1, 1)?;
    let mut r = request();
    r.timeout = Duration::from_millis(150);
    let mut events = Vec::new();
    let mut record = |event| {
        events.push(event);
        Ok(())
    };
    let mut ctx = context(&mut db);
    ctx.record = Some(&mut record);
    let err = p.send(&mut ctx, r, None).unwrap_err();
    assert_eq!(err.to_string(), "provider deadline");
    assert_eq!(totals(&db)["spent"], 1000);
    assert_eq!(totals(&db)["reserved"], 0);
    assert_eq!(events.len(), 2);
    let failed = &events[1];
    assert_eq!(failed["phase"], "failed");
    assert_eq!(failed["error"], "TimeoutError");
    assert_eq!(failed["unsettled"], false);
    assert_eq!(failed["spent_nanousd"], 1000);
    assert_eq!(failed["effective_model"], "real-model");
    assert_eq!(failed["gateway"]["deployment_id"], "pilot");
    assert_eq!(failed["provider_request_id"], "provider-1");
    let meta: Value =
        crate::session::get(&db, "request", failed["request_id"].as_str().unwrap())?.unwrap();
    assert_eq!(meta["spent"], 1000);
    assert_eq!(meta["usage"]["input_tokens"], 10);
    assert_eq!(meta["reserved_nanousd"], 0);
    Ok(())
}

struct Deny;
impl Transport for Deny {
    fn transmit(&self, _: &str, _: &Value, _: &str, _: Duration) -> Result<Value> {
        panic!("unexpected network dispatch")
    }
}

#[test]
fn denied_budgets_and_slot_deadlines_precede_dispatch() {
    let mut db = database();
    let p = Provider::new(Deny, MODEL, Prices::luna(), 1, 1).unwrap();
    let mut r = request();
    assert_eq!(
        p.request_for_run(&mut db, r.clone(), "run", Some(1))
            .unwrap_err()
            .to_string(),
        "run_exceeded"
    );
    {
        let _permit = p
            .fast
            .acquire(Gate {
                deadline: Instant::now() + Duration::from_secs(1),
                cancelled: None,
            })
            .unwrap();
        r.timeout = Duration::from_millis(5);
        assert_eq!(
            p.request(&mut db, r.clone()).unwrap_err().to_string(),
            "provider deadline"
        );
        let _other = p
            .planning
            .acquire(Gate {
                deadline: Instant::now() + Duration::from_secs(1),
                cancelled: None,
            })
            .unwrap();
    }
    let p = p.with_monthly_cap(1_000_000).unwrap();
    ledger::reserve(&db, "old", 999_999, "2000-01", "decisions", "", None).unwrap();
    assert_eq!(
        p.request(&mut db, request()).unwrap_err().to_string(),
        "budget_exceeded"
    );
    assert_eq!(totals(&db)["reserved"], 999_999);
}

#[test]
fn recording_failure_never_transmits() {
    let mut db = database();
    let p = Provider::new(Deny, MODEL, Prices::luna(), 1, 1).unwrap();
    let result = p.send(
        &mut Context {
            cancelled: None,
            deadline: None,
            db: &mut db,
            run_id: "",
            decision_id: "",
            record: Some(&mut |_| Err("recorder refused".into())),
        },
        request(),
        None,
    );
    assert_eq!(result.unwrap_err().to_string(), "recorder refused");
    assert_eq!(totals(&db)["reserved"], 0);
    assert_eq!(totals(&db)["spent"], 0);
}

#[test]
fn fake_and_native_stay_offline_no_fallback_for_bad_remote_config() {
    let mut db = database();
    for name in ["fake", "native"] {
        let r = Routes::new(&json!({"provider":name}), Path::new("."), 1, 1).unwrap();
        for (allowed, expected) in [(true, "hold"), (false, "continue")] {
            let result = r
                .converse(
                    &mut context(&mut db),
                    &snapshot(),
                    "fique aqui",
                    allowed,
                    &[],
                    Task::Player,
                    false,
                )
                .unwrap();
            assert_eq!(result["candidate_id"], expected);
        }
        assert_eq!(
            r.decide(&mut context(&mut db), &snapshot(), &json!({}))
                .unwrap(),
            "continue"
        );
    }
    for name in ["litellm", "openai", "unknown"] {
        assert!(Routes::new(&json!({"provider":name}), Path::new("."), 1, 1).is_err());
    }
    assert_eq!(totals(&db)["spent"], 0);
    assert_eq!(totals(&db)["reserved"], 0);
}

#[test]
fn direct_response_and_reasoning_usage() {
    let mut db = database();
    let body = json!({"usage":{"input_tokens":100,"output_tokens":200,"output_tokens_details":{"reasoning_tokens":150}},
        "model":MODEL,"output":[{"type":"message","content":[{"type":"output_text","text":"A compra falhou."}]}]});
    let (p, peer, listener) = http_fixture(false, 200, body, Duration::ZERO);
    let call = json!({"type":"function_call","name":"propose_objective","call_id":"call-1","arguments":"{}"});
    let data = p
        .request(
            &mut db,
            reflect(&call, &json!({"status":"failed"})).unwrap(),
        )
        .unwrap();
    let (headers, wire) = peer.join().unwrap();
    assert!(headers.contains("post /v1/responses "));
    assert_eq!(wire["input"][1]["call_id"], "call-1");
    assert_eq!(reflection(&data).unwrap(), "A compra falhou.");
    assert_eq!(totals(&db)["spent"], 110000);
    assert_no_retry(listener);
}

#[test]
fn provider_reservation_commits_before_http() {
    struct Verify(String);
    impl Transport for Verify {
        fn transmit(&self, endpoint: &str, _: &Value, id: &str, _: Duration) -> Result<Value> {
            let db = Connection::open(&self.0)?;
            db.execute_batch("BEGIN IMMEDIATE")?;
            let ok: bool = db.query_row(
                "SELECT reserved>0 AND spent IS NULL FROM requests WHERE id=? AND endpoint=?",
                [id, endpoint],
                |r| r.get(0),
            )?;
            assert!(ok);
            Ok(json!({"usage":{"input_tokens":10},"model":MODEL}))
        }
    }
    let uri = format!("file:{}?mode=memory&cache=shared", uuid::Uuid::new_v4());
    let mut db = Connection::open(&uri).unwrap();
    ledger::init(&db).unwrap();
    db.execute_batch("CREATE TABLE records(kind TEXT,key TEXT,data TEXT,PRIMARY KEY(kind,key))")
        .unwrap();
    let p = Provider::new(Verify(uri), MODEL, Prices::luna(), 1, 1).unwrap();
    p.request(&mut db, request()).unwrap();
    assert_eq!(totals(&db)["spent"], 1000);
}

struct Fixture(Value);
impl Transport for Fixture {
    fn transmit(&self, _: &str, _: &Value, _: &str, _: Duration) -> Result<Value> {
        Ok(self.0.clone())
    }
}
fn synthetic(mut data: Value) -> Provider {
    data["model"] = json!(MODEL);
    data["usage"] = json!({"input_tokens":2,"output_tokens":1});
    Provider::new(Fixture(data), MODEL, Prices::luna(), 1, 1).unwrap()
}

#[test]
fn routes_validate_offered_candidates_and_advisory_guard() {
    let mut db = database();
    let o = snapshot();
    let routes = Routes::fixture(
        synthetic(json!({"answers":[{"type":"choice","name":"action","choice":"teleport"}]})),
        None,
        false,
    );
    assert!(
        routes
            .decide(&mut context(&mut db), &o, &json!({}))
            .is_err()
    );
    assert_eq!(totals(&db)["spent"], 200);
    let one = json!({"actions":[o["actions"][0]]});
    assert_eq!(
        routes
            .decide(&mut context(&mut db), &one, &json!({}))
            .unwrap(),
        "follow"
    );
    assert_eq!(totals(&db)["spent"], 200);
    let call = json!({"type":"function_call","name":"propose_objective","call_id":"c","arguments":r#"{"candidate_id":"hold","reply":"Vou aguardar"}"#});
    let routes = Routes::fixture(synthetic(json!({"output":[call]})), None, true);
    let result = routes
        .converse(
            &mut context(&mut db),
            &o,
            "O que sugere?",
            true,
            &[],
            Task::Player,
            false,
        )
        .unwrap();
    assert_eq!(result["candidate_id"], "continue");
    assert_eq!(result["tool_call"], json!({}));
    assert_eq!(totals(&db)["spent"], 900);
}

#[test]
fn focused_runtime_constructs_the_actual_decision2_router_without_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let credentials = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
    std::fs::write(
        credentials.path(),
        "OPENAI_API_KEY=sk-offline-dummy\nGEMINI_API_KEY=offline-dummy\n",
    )
    .unwrap();
    for mode in ["active", "shadow"] {
        let mut cfg = crate::runtime_config::validate(json!({
            "socket_directory":dir.path(),"state_file":dir.path().join("state.db"),
            "credential_file":credentials.path(),"bots":[7,8],"decision2":{"mode":mode},
            "awake_autonomy":true,"dynamic_human_party":true,
            "recording":{"path":dir.path().join("focus.db"),"namespace":"focus","focus_bot":7}
        }))
        .unwrap();
        let build = |config: &Value| Routes::new(config, dir.path(), 1, 1);
        assert_eq!(build(&cfg).unwrap().orders_mode(), Some(mode));
        cfg["benchmark_supervision"] = json!(true);
        assert!(build(&cfg).is_err());
        cfg["benchmark_supervision"] = json!(false);
        cfg["recording"]["focus_bot"] = Value::Null;
        assert!(build(&cfg).is_err());
    }
}

#[test]
fn order_shadow_cannot_override_and_active_needs_authority() {
    let mut db = database();
    let o = snapshot();
    let message = json!({"channel":"brain","text":"siga"});
    let answers = json!({"answers":[
        {"type":"predicate","name":"plan","probability":0.2},
        {"type":"predicate","name":"sequence","probability":0.1},
        {"type":"predicate","name":"actionable","probability":0.9},
        {"type":"choice","name":"action","choice":"follow","confidence":0.9,"probabilities":[
            {"value":"follow","probability":0.9},{"value":"hold","probability":0.1}]}
    ]});
    for mode in ["shadow", "active"] {
        let routes = Routes::fixture(
            synthetic(json!({})),
            Some((mode.into(), synthetic(answers.clone()))),
            false,
        );
        assert!(
            routes
                .orders(&mut context(&mut db), &o, &message, false)
                .unwrap()
                .is_none()
        );
        assert!(
            routes
                .orders(
                    &mut context(&mut db),
                    &o,
                    &json!({"channel":"pm","text":"siga"}),
                    true
                )
                .unwrap()
                .is_none()
        );
        let mut events = Vec::new();
        let mut record = |event| {
            events.push(event);
            Ok(())
        };
        let mut ctx = context(&mut db);
        ctx.run_id = "focused";
        ctx.record = Some(&mut record);
        let result = routes
            .orders_with_previous(&mut ctx, &o, &message, true, Some("hold"))
            .unwrap();
        let stages = events
            .iter()
            .filter(|e| e["phase"] == "decision2")
            .collect::<Vec<_>>();
        assert_eq!(stages.len(), 2);
        assert_eq!(stages[0]["status"], "requested");
        assert_eq!(stages[1]["mode"], mode);
        assert_eq!(stages[1]["decision_id"], "id1");
        assert_eq!(stages[1]["candidate"], "follow");
        assert_eq!(
            stages[1]["status"],
            if mode == "active" {
                "proposed"
            } else {
                "differ"
            }
        );
        assert!(!json!(stages).to_string().contains("siga"));
        assert_eq!(result.is_some(), mode == "active");
    }
    assert_eq!(totals(&db)["spent"], 400);
}

#[test]
fn sqlite_secondary_failure_preserves_primary_metadata() {
    for valid in [false, true] {
        let mut db = database();
        db.execute_batch("CREATE TRIGGER fail_put BEFORE INSERT ON records BEGIN SELECT RAISE(ABORT,'private diagnostic'); END;
            CREATE TRIGGER fail_settle BEFORE UPDATE ON requests BEGIN SELECT RAISE(ABORT,'private settlement'); END;").unwrap();
        let p = if valid {
            synthetic(json!({}))
        } else {
            Provider::new(Fixture(json!({})), MODEL, Prices::luna(), 1, 1).unwrap()
        };
        let mut events = vec![];
        let mut record = |v| {
            events.push(v);
            Ok(())
        };
        let mut ctx = context(&mut db);
        ctx.record = Some(&mut record);
        assert!(p.send(&mut ctx, request(), None).is_err());
        let failed = &events[1];
        assert_eq!(failed["phase"], "failed");
        assert_eq!(
            failed["stage"],
            if valid {
                "store.settle"
            } else {
                "provider.usage"
            }
        );
        assert_eq!(
            failed["error"],
            if valid {
                "OperationalError"
            } else {
                "TypeError"
            }
        );
        assert_eq!(failed["diagnostic_failure"]["stage"], "store.put");
        assert_eq!(
            failed["diagnostic_failure"]["sqlite_errorname"],
            "SQLITE_CONSTRAINT"
        );
        assert!(!failed.to_string().contains("private"));
        assert_eq!(totals(&db)["reserved"], events[0]["reserved_nanousd"]);
    }
}

// Captured offline at the Python _request boundary on 4f29f8a5d. Verified
// again via httpx2.AsyncClient.send with openai 3.42.1 and google-genai 3.12.0
// on 77e5a7604. Test with inert keys and disable socket.connect and DNS.
// To regenerate, validate this snapshot as an Observation, replace _request
// with a collector and call decide, route_dialogue, OrderClassifier.classify
// (apply google_request), converse for each role below and reflect. Decode
// string input as JSON before hashing with canonical sorted ASCII JSON.
#[test]
fn python_reference_request_shapes() {
    let mut o = snapshot();
    o["sequence"] = json!(1);
    o["captured_ms"] = json!(1);
    o["objective_generation"] = json!(0);
    o["bot"] = json!({"id":123,"name":"Solo","level":10,"position":[1,2,7],"state":"IDLE",
        "potions":88,"xp":44,"vocation":4,"health":91,"mana":52,"alive":true});
    o["messages"] = json!([{"id":"m","player_id":8,"text":"siga","channel":"brain"}]);
    let check = |mut r: Request, ms: u64, expected: &str| {
        assert_eq!(r.timeout, Duration::from_millis(ms));
        if let Some(input) = r.body["input"].as_str() {
            r.body["input"] = serde_json::from_str(input).unwrap();
        }
        assert_eq!(crate::recording::digest(&r.body), expected);
    };
    let timeout = Duration::from_millis(1200);
    check(
        decision(&o, &json!({}), timeout).unwrap(),
        1200,
        "436fcb0fdd9d11c55ee7ec5e9343fa6f76b5633b4a11f06e87ee812346b7e340",
    );
    check(
        dialogue(&o, "siga", &[], timeout).unwrap(),
        2000,
        "5b46033d508ce804a20f1659ef0b46e34026d52719df7974ae12415b9c5d81b1",
    );
    let mut order = orders(&o, "siga").unwrap();
    direct::Direct::new("offline", true)
        .unwrap()
        .prepare(order.endpoint, &mut order.body)
        .unwrap();
    check(
        order,
        2000,
        "b59dec88500c8ecb6ea714e6c2f87ddda1b560769b8b967c345b61999827939e",
    );
    for (task, auth, digest) in [
        (
            Task::Player,
            false,
            "2d8cd23fb6aaaf9666d39f74fcdfec4778e15e4fec9efea25a581d238fb8ac2c",
        ),
        (
            Task::Operator,
            false,
            "8f291aad9bd07dd98288fcc69b32d665e988e0e53c27e35f67528574d1fb863b",
        ),
        (
            Task::Player,
            true,
            "59968a1374d8d075020c1fab1d2b8979ee524f11b918ae6aba82920ad6d4c2c7",
        ),
        (
            Task::Operator,
            true,
            "13b5f808e37c68014c8a475f35b818bedc169d555ed961911071a6238d19bf60",
        ),
        (
            Task::SoloStrategy,
            true,
            "160847f2adabe9fa858da73d01b16f2e76f045d612a792c423fdfc541c1348a7",
        ),
        (
            Task::PlanStep,
            true,
            "b99c71d2f66463b3adb456ca9e087ac8b25d4d179c2c11c8af1d22ef407b613b",
        ),
    ] {
        check(
            converse(&o, "siga", auth, &[], task, true).unwrap(),
            if auth { 45000 } else { 15000 },
            digest,
        );
    }
    let call =
        json!({"type":"function_call","call_id":"c","name":"propose_objective","arguments":"{}"});
    check(
        reflect(&call, &json!({"status":"done"})).unwrap(),
        15000,
        "3384ffa92ad45714e7b628b8a79cd082b5bd4c5b9d8d2e0311a93bc6d12a67fb",
    );
}

#[test]
fn worker_database_lock_at_settlement_keeps_charge_open() -> Result<()> {
    let folder = tempfile::tempdir()?;
    let path = folder.path().join("worker.sqlite3");
    let mut db = crate::storage::open(&path)?;
    db.busy_timeout(Duration::from_millis(10))?;
    let locker = Connection::open(&path)?;
    let p = synthetic(json!({}));
    let mut events = vec![];
    let mut record = |event: Value| -> Result<()> {
        if event["phase"] == "reserved" {
            locker.execute_batch("BEGIN IMMEDIATE")?;
        }
        events.push(event);
        Ok(())
    };
    let mut ctx = context(&mut db);
    ctx.record = Some(&mut record);
    let failure = p.send(&mut ctx, request(), None).unwrap_err();
    locker.execute_batch("ROLLBACK")?;
    assert!(failure.downcast_ref::<rusqlite::Error>().is_some());
    let failed = &events[1];
    assert_eq!(failed["stage"], "store.settle");
    assert_eq!(failed["sqlite_errorname"], "SQLITE_BUSY");
    assert_eq!(
        failed["diagnostic_failure"]["sqlite_errorname"],
        "SQLITE_BUSY"
    );
    assert_eq!(failed["unsettled"], true);
    assert!(!failed.to_string().contains("database is locked"));
    crate::storage::audit(&db)?;
    let balance = ledger::budget(&db, &month_now())?;
    assert_eq!(balance["reserved"], events[0]["reserved_nanousd"]);
    assert_eq!(balance["spent"], 0);
    Ok(())
}

// Build only; never dispatch a request to an external provider.
#[test]
fn sdk_wire_destinations_and_authentication() -> Result<()> {
    for (google, endpoint, url) in [
        (false, "decisions", "https://api.openai.com/v1/decisions"),
        (false, "responses", "https://api.openai.com/v1/responses"),
        (
            true,
            "decisions",
            "https://generativelanguage.googleapis.com/v1beta/decisions",
        ),
    ] {
        let transport = direct::Direct::new("offline", google)?;
        let mut body = if google {
            orders(&snapshot(), "siga")?
        } else if endpoint == "responses" {
            converse(&snapshot(), "siga", true, &[], Task::Player, false)?
        } else {
            request()
        };
        transport.prepare(endpoint, &mut body.body)?;
        let req = transport.build(endpoint, &body.body, body.timeout)?;
        assert_eq!(req.url().as_str(), url);
        assert_eq!(req.method(), "POST");
        let h = req.headers();
        assert_eq!(h["content-type"], "application/json");
        assert_eq!(h["accept"], "application/json");
        assert!(h["user-agent"].to_str()?.starts_with("canary-brain-rust/"));
        if google {
            assert_eq!(h["x-goog-api-key"], "offline");
            assert!(h["x-goog-api-key"].is_sensitive());
            assert_eq!(h["x-goog-api-client"], h["user-agent"]);
            assert!(!h.contains_key("authorization"));
            assert!(
                transport
                    .build("responses", &body.body, body.timeout)
                    .is_err()
            );
        } else {
            assert_eq!(h["authorization"], "Bearer offline");
            assert!(h["authorization"].is_sensitive());
            assert!(!h.contains_key("x-goog-api-key"));
        }
        let wire: Value = serde_json::from_slice(req.body().unwrap().as_bytes().unwrap())?;
        assert_eq!(wire, body.body);
    }
    Ok(())
}

#[test]
fn sdk_failure_classes_redact_provider_errors() -> Result<()> {
    for (google, status, kind) in [
        (false, 401, "AuthenticationError"),
        (true, 429, "RateLimitError"),
        (false, 503, "InternalServerError"),
    ] {
        let body = if google {
            json!({"error":{"message":"PRIVATE","code":status,"status":"RESOURCE_EXHAUSTED"}})
        } else {
            json!({"error":{"message":"PRIVATE","code":"offline","type":"server_error"}})
        };
        let (provider, peer, listener) = http_fixture(google, status, body, Duration::ZERO);
        let mut db = database();
        let request = if google {
            orders(&snapshot(), "siga")?
        } else {
            request()
        };
        let error = provider.request(&mut db, request).unwrap_err();
        assert!(!error.to_string().contains("PRIVATE"));
        peer.join().unwrap();
        assert_no_retry(listener);
        let data: String =
            db.query_row("SELECT data FROM records WHERE kind='request'", [], |row| {
                row.get(0)
            })?;
        assert!(!data.contains("PRIVATE"));
        let meta: Value = serde_json::from_str(&data)?;
        assert_eq!(meta["error"], kind);
        assert_eq!(meta["http_status"], status);
        assert_eq!(meta["unsettled"], true);
        assert_ne!(totals(&db)["reserved"], 0);
    }
    Ok(())
}

#[test]
fn worker_cancels_committed_reservation_before_transmission() -> Result<()> {
    use std::cell::Cell;
    let mut db = database();
    let p = Provider::new(Deny, MODEL, Prices::luna(), 1, 1)?;
    let stop = Cell::new(false);
    let mut events = vec![];
    let cancelled = || stop.get();
    let mut record = |v: Value| {
        if v["phase"] == "reserved" {
            stop.set(true);
        }
        events.push(v);
        Ok(())
    };
    let mut ctx = context(&mut db);
    ctx.cancelled = Some(&cancelled);
    ctx.record = Some(&mut record);
    assert_eq!(
        p.send(&mut ctx, request(), None).unwrap_err().to_string(),
        "provider cancelled"
    );
    assert_eq!(events[0]["phase"], "reserved");
    assert_eq!(events[1]["phase"], "skipped");
    assert_eq!(events[1]["reason"], "cancelled");
    assert_eq!(events[1]["reserved_nanousd"], 0);
    assert_eq!(
        db.query_row("SELECT spent FROM requests", [], |r| r.get::<_, i64>(0))?,
        0
    );
    assert_eq!(totals(&db)["reserved"], 0);
    assert!(p.backoff.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn expired_or_cancelled_worker_never_reserves() -> Result<()> {
    let mut db = database();
    let p = Provider::new(Deny, MODEL, Prices::luna(), 1, 1)?;
    let mut ctx = context(&mut db);
    ctx.deadline = Some(Instant::now());
    assert_eq!(
        p.send(&mut ctx, request(), None).unwrap_err().to_string(),
        "provider deadline"
    );
    ctx.deadline = None;
    ctx.cancelled = Some(&|| true);
    assert_eq!(
        p.send(&mut ctx, request(), None).unwrap_err().to_string(),
        "provider cancelled"
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM requests", [], |r| r.get::<_, i64>(0))?,
        0
    );
    assert!(p.backoff.lock().unwrap().is_empty());
    Ok(())
}

#[test]
fn cancellation_during_sql_insert_rolls_back_before_commit() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let mut db = database();
    let p = Provider::new(Deny, MODEL, Prices::luna(), 1, 1)?;
    let stop = Arc::new(AtomicBool::new(false));
    let signal = stop.clone();
    db.update_hook(Some(
        move |_: rusqlite::hooks::Action, _: &str, table: &str, _: i64| {
            if table == "requests" {
                signal.store(true, Ordering::Release)
            }
        },
    ));
    let cancelled = || stop.load(Ordering::Acquire);
    let mut ctx = context(&mut db);
    ctx.cancelled = Some(&cancelled);
    assert_eq!(
        p.send(&mut ctx, request(), None).unwrap_err().to_string(),
        "provider cancelled"
    );
    assert!(cancelled());
    assert_eq!(
        db.query_row("SELECT count(*) FROM requests", [], |r| r.get::<_, i64>(0))?,
        0
    );
    assert_eq!(totals(&db)["reserved"], 0);
    Ok(())
}

#[test]
fn cancellation_after_dispatch_keeps_unknown_charge_and_settles_valid_usage() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    struct InFlight {
        stop: Arc<AtomicBool>,
        known: bool,
    }
    impl Transport for InFlight {
        fn transmit(&self, _: &str, _: &Value, _: &str, timeout: Duration) -> Result<Value> {
            assert!(timeout <= Duration::from_millis(500));
            self.stop.store(true, Ordering::Release);
            if self.known {
                Ok(json!({"model":MODEL,"usage":{"input_tokens":10}}))
            } else {
                Err("provider unavailable".into())
            }
        }
    }
    for known in [false, true] {
        let mut db = database();
        let stop = Arc::new(AtomicBool::new(false));
        let p = Provider::new(
            InFlight {
                stop: stop.clone(),
                known,
            },
            MODEL,
            Prices::luna(),
            1,
            1,
        )?;
        let cancelled = || stop.load(Ordering::Acquire);
        let mut ctx = context(&mut db);
        ctx.cancelled = Some(&cancelled);
        ctx.deadline = Some(Instant::now() + Duration::from_millis(500));
        let err = p.send(&mut ctx, request(), None).unwrap_err();
        assert!(cancelled());
        let budget = totals(&db);
        if known {
            assert_eq!(err.to_string(), "provider cancelled");
            assert_eq!(budget["spent"], 1000);
            assert_eq!(budget["reserved"], 0);
            assert!(p.backoff.lock().unwrap().is_empty());
        } else {
            assert_eq!(budget["spent"], 0);
            assert_ne!(budget["reserved"], 0);
        }
    }
    Ok(())
}
