use super::*;
use std::{
    fs,
    io::{Read, Write},
    net::TcpStream,
    thread,
};

fn exchange(port: u16, request: &str) -> (u16, String, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream.write_all(request.as_bytes()).unwrap();
    let mut text = String::new();
    stream.read_to_string(&mut text).unwrap();
    let (header, body) = text.split_once("\r\n\r\n").unwrap();
    let status = header.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(header.contains(&format!("Content-Length: {}\r\n", body.len())));
    for required in [
        "X-Frame-Options: DENY",
        "Cache-Control: no-store",
        "Referrer-Policy: no-referrer",
        "X-Content-Type-Options: nosniff",
        "Content-Security-Policy: default-src 'self'",
        "frame-ancestors 'none'",
    ] {
        assert!(header.contains(required));
    }
    (status, header.to_owned(), body.to_owned())
}

fn get(port: u16, path: &str) -> (u16, String, String) {
    exchange(
        port,
        &format!("GET {path} HTTP/1.1\r\nHost: localhost:{port}\r\n\r\n"),
    )
}

fn post(port: u16, token: &str, body: &str) -> String {
    format!(
        "POST /api/command HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nX-Operator-Token: {token}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn json_body(response: (u16, String, String)) -> Value {
    assert_eq!(response.0, 200, "{}", response.2);
    serde_json::from_str(&response.2).unwrap()
}

#[test]
fn only_public_identity_is_projected() {
    let worker = json!({"mode":"shadow","provider":"litellm","api_key":"secret","gateway":{"effective_model":"modelo","provider":"openai","decision_api":"decisions","key":"secret"},"max_awake_bots":32,"awake_autonomy":true,"awake_model_interval_seconds":15});
    let game = json!({"awake_autonomy_percent":10,"other":"secret"});
    assert_eq!(
        monitor_details(&worker, &game),
        json!({"mode":"shadow","provider":"litellm","model":"modelo","upstream_provider":"openai","decision_api":"decisions","max_awake_bots":32,"awake_autonomy":true,"awake_model_interval_seconds":15,"awake_autonomy_percent":10})
    );
    let invalid = json!({"mode":"unknown","provider":"litellm","gateway":{"effective_model":"a\nb","provider":"long".repeat(30),"decision_api":"\u{200b}"},"max_awake_bots":true,"awake_autonomy":1});
    assert_eq!(
        monitor_details(&invalid, &json!({"awake_autonomy_percent":101})),
        json!({"provider":"litellm"})
    );
    assert_eq!(
        monitor_details(&json!({"provider":"openai"}), &Value::Null)["model"],
        crate::providers::MODEL
    );
}

#[test]
fn command_checks_precede_worker_dispatch() {
    let (control, rx) = OperatorServer::channel();
    let server = OperatorServer::new(0).with_control(control);
    let token = server.token.clone();
    let server = server.start("127.0.0.1").unwrap();
    let port = server.port;
    let body = r#"{"operation":"pause","bot":7}"#;
    let valid = post(port, &token, body);
    for (request, status) in [
        (valid.replace("Host: localhost:", "Host: foreign:"), 403),
        (valid.replace("http://localhost:", "http://foreign:"), 403),
        (
            valid.replace("http://localhost:", "https://localhost:"),
            403,
        ),
        (valid.replace("Origin:", "Absent:"), 403),
        (valid.replace(&token, "wrong"), 403),
        (valid.replace("X-Operator-Token:", "Absent:"), 403),
        (valid.replace("Host:", "hOsT: localhost\r\nHost:"), 400),
        (
            valid.replace("Host:", "Transfer-Encoding: chunked\r\nHost:"),
            400,
        ),
        (valid.replace("HTTP/1.1", "HTTP/1.0"), 400),
        (valid.replace("application/json", "text/plain"), 400),
        (
            valid.replace(
                &format!("Content-Length: {}", body.len()),
                "Content-Length: 4097",
            ),
            400,
        ),
        (
            post(port, &token, r#"{"operation":"pause","bot":true}"#),
            400,
        ),
        (
            post(
                port,
                &token,
                r#"{"operation":"chat","bot":7,"text":"oi","act":1}"#,
            ),
            409,
        ),
        (post(port, &token, "["), 400),
        (post(port, &token, ""), 400),
    ] {
        assert_eq!(exchange(port, &request).0, status);
    }
    assert!(rx.try_recv().is_err());
    let worker = thread::spawn(move || {
        let req = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(req.action, OperatorAction::View));
        req.reply.send(Ok(json!({"bots":[]}))).unwrap();
        let req = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(
            matches!(req.action,OperatorAction::Command(7,op,data) if op=="pause" && data["bot"]==7)
        );
        assert!(req.deadline > Instant::now());
        req.reply.send(Ok(json!({"paused":true}))).unwrap();
    });
    let view = json_body(get(port, "/api/state"));
    assert_eq!(view["token"], token);
    assert_eq!(view["chat_busy"], json!([]));
    assert_eq!(json_body(exchange(port, &valid)), json!({"paused":true}));
    worker.join().unwrap();
    assert_eq!(get(port, "/api/state").0, 500);
    server.close().unwrap();
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
}

#[test]
fn chat_reservation_is_per_bot_and_released_on_worker_failure() {
    let (control, rx) = OperatorServer::channel();
    let server = OperatorServer::new(0).with_control(control);
    let token = server.token.clone();
    let server = server.start("127.0.0.1").unwrap();
    let port = server.port;
    let cmd = post(
        port,
        &token,
        r#"{"operation":"chat","bot":7,"text":"Olá!"}"#,
    );
    thread::scope(|scope| {
        let first = scope.spawn(|| exchange(port, &cmd));
        let req = rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(matches!(req.action,OperatorAction::Chat(7,text,false) if text=="Olá!"));
        assert_eq!(exchange(port, &cmd).0, 409);
        let view = scope.spawn(|| json_body(get(port, "/api/state")));
        rx.recv_timeout(Duration::from_secs(3))
            .unwrap()
            .reply
            .send(Ok(json!({})))
            .unwrap();
        assert_eq!(view.join().unwrap()["chat_busy"], json!([7]));
        drop(req.reply);
        assert_eq!(first.join().unwrap().0, 500);
        let retry = scope.spawn(|| exchange(port, &cmd));
        rx.recv_timeout(Duration::from_secs(3))
            .unwrap()
            .reply
            .send(Ok(json!({"ok":true})))
            .unwrap();
        assert_eq!(retry.join().unwrap().0, 200);
    });
}

#[test]
fn replay_assets_and_routes_have_no_control() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("replay.db");
    let store = crate::recording::RecordingStore::open(&file).unwrap();
    store
        .begin(&json!({"run_id":"demo","bot_id":7,"lineage":"test","synthetic":true}))
        .unwrap();
    drop(store);
    let server = OperatorServer::new(0)
        .with_replay(file)
        .start("127.0.0.1")
        .unwrap();
    let port = server.port;
    assert_eq!(get(port, "/"), get(port, "/replay"));
    assert_eq!(get(port, "/favicon.ico").0, 204);
    assert_eq!(get(port, "/api/state").0, 404);
    assert_eq!(exchange(port, &post(port, "", "{}")).0, 405);
    for path in [
        "/monitor",
        "/monitor.js",
        "/api/monitor",
        "/api/monitor/live",
        "/api/monitor/learning",
        "/api/monitor/learning/lesson",
        "/../README.md",
        "/api/replay/unknown",
    ] {
        assert_eq!(get(port, path).0, 404, "{path}");
    }
    for path in [
        "/api/replays",
        "/api/replay?run=demo",
        "/api/replay/events?run=demo",
        "/api/replay/track?run=demo",
        "/api/replay/seek?run=demo",
        "/api/replay/timeline?run=demo",
        "/api/replay/summary?run=demo",
    ] {
        assert!(!json_body(get(port, path))["data"].is_null(), "{path}");
    }
    for path in [
        "/api/replay/seek?run=missing&at=-1",
        "/api/replays?limit=1&limit=2",
        "/api/replay/events?run=demo&after=invalid",
    ] {
        assert_eq!(get(port, path).0, 400);
    }
}

#[test]
fn only_valid_loopback_replay_links_are_rendered() {
    let (control, _) = OperatorServer::channel();
    let mut server = OperatorServer::new(8091).with_control(control);
    for invalid in [
        "",
        "1023",
        "65536",
        "8092/path",
        "8091",
        "08092",
        "+8092",
        "8092\n",
        "remote",
    ] {
        server.replay_port = Some(invalid.into());
        assert!(!server.replay_link().contains("href"));
    }
    server.port = 0;
    let server = server
        .with_replay_port("18092".into())
        .start("127.0.0.1")
        .unwrap();
    assert!(
        get(server.port, "/")
            .2
            .contains("href=\"http://127.0.0.1:18092/replay\"")
    );
}

#[test]
fn read_only_monitor_keeps_secrets_and_mutations_out() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("state.sqlite3");
    let db = rusqlite::Connection::open(&file).unwrap();
    db.execute_batch("CREATE TABLE records(kind TEXT, key TEXT, data TEXT);
        CREATE TABLE requests(id TEXT,month TEXT,endpoint TEXT,created REAL,spent INTEGER,reserved INTEGER);").unwrap();
    db.execute("INSERT INTO records VALUES('status','65001',?)",[json!({"name":"Grizzle","last_observation":chrono::Utc::now().timestamp(),"position":[33000,32000,7],"secret":"private-value"}).to_string()]).unwrap();
    db.execute(
        "INSERT INTO records VALUES('policy','65001:v1:0:1:2:3:4:5',?)",
        [
            json!({"version":"bandit-v1","actions":{"hunt:12":{"count":3,"mean":0.75}}})
                .to_string(),
        ],
    )
    .unwrap();
    drop(db);
    let before = fs::read(&file).unwrap();
    let cfg = dir.path().join("worker.json");
    fs::write(&cfg,r#"{"provider":"litellm","monthly_usd":25,"gateway":{"effective_model":"modelo","api_key":"private-value"}}"#).unwrap();
    let (mut server, host) = cli::configured_server(&[
        "--state".into(),
        file.display().to_string(),
        "--worker-config".into(),
        cfg.display().to_string(),
        "--supervision-url=http://127.0.0.1:8091/".into(),
    ])
    .unwrap();
    server.port = 0;
    let server = server.start(&host).unwrap();
    let port = server.port;
    assert_eq!(get(port, "/"), get(port, "/monitor"));
    assert_eq!(get(port, "/api/state").0, 404);
    assert_eq!(exchange(port, &post(port, "", "{}")).0, 405);
    let response = get(port, "/api/monitor?window=3600");
    assert!(!response.2.contains("private-value") && !response.2.contains("\"token\""));
    let view = &json_body(response)["data"];
    assert_eq!(view["configuration"]["model"], "modelo");
    assert_eq!(view["links"]["supervision"], "http://127.0.0.1:8091/");
    assert_eq!(view["usage"]["budget"]["cap"], 25_000_000_000_i64);
    assert_eq!(view["bots"][0]["name"], "Grizzle");
    assert_eq!(view["sources"], json!({"casts":false,"replays":false}));
    assert_eq!(get(port, "/api/monitor/casts").0, 404);
    assert_eq!(get(port, "/api/replays").0, 404);
    assert_eq!(get(port, "/api/monitor/live").0, 200);
    assert_eq!(get(port, "/api/monitor/track?bot=brain%3A65001").0, 200);
    assert_eq!(
        get(port, "/api/monitor/learning?bot=65001&window=3600").0,
        200
    );
    let lesson = "/api/monitor/learning/lesson?bot=65001&context=v1%3A0%3A1%3A2%3A3%3A4%3A5&action=hunt%3A12";
    assert_eq!(json_body(get(port, lesson))["data"]["policy"]["count"], 3);
    assert_eq!(get(port, &lesson.replace("A12", "A99")).0, 404);
    for path in [
        "/api/monitor?window=3600&window=",
        "/api/monitor?window=0",
        "/api/monitor/track?bot=oops",
        "/api/monitor/learning?bot=",
        "/api/monitor/learning?bot=65001&bot=65002",
        "/api/monitor/learning?bot=1.5",
        "/api/monitor/learning/lesson?bot=7",
        "/api/monitor?a&b&c&d&e&f&g&h&i&j&k&l&m",
    ] {
        assert_eq!(get(port, path).0, 400, "{path}");
    }
    server.close().unwrap();
    assert_eq!(fs::read(&file).unwrap(), before);
}

#[test]
fn monitor_configuration_rejects_unsafe_or_invalid_values() {
    let state = tempfile::NamedTempFile::new().unwrap();
    let args = vec!["--state".to_owned(), state.path().display().to_string()];
    let parse =
        |extra: &str| cli::configured_server(&[args.clone(), vec![extra.to_string()]].concat());
    for arg in [
        "--port=1023",
        "--port=65536",
        "--game-status-port=0",
        "--host=remote",
        "--game-status-host=remote",
        "--budget-usd=51",
        "--budget-usd=0",
        "--snapshot-max-age=0",
        "--supervision-url=http://127.0.0.1.evil:8091/",
        "--supervision-url=http://localhost:8091/api/command",
        "--unknown=true",
    ] {
        assert!(parse(arg).is_err(), "{arg}");
    }
    assert!(
        OperatorServer::new(0)
            .with_cast_endpoint("https://remote/login.php".into())
            .start("127.0.0.1")
            .is_err()
    );
    assert!(parse("--budget-usd=50").is_ok());
    assert!(parse("--ledger=missing-ledger.sqlite3").is_ok());
}

#[test]
fn connection_limit_applies_before_receiving_headers() {
    let server = OperatorServer::new(0).start("127.0.0.1").unwrap();
    let clients: Vec<_> = (0..http::MAX_CONNECTIONS)
        .map(|_| TcpStream::connect(("127.0.0.1", server.port)).unwrap())
        .collect();
    let mut overflow = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
    overflow
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut text = String::new();
    overflow.read_to_string(&mut text).unwrap();
    assert!(text.starts_with("HTTP/1.1 429 "));
    let started = Instant::now();
    server.close().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    drop(clients);
}
