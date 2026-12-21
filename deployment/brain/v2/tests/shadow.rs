use brain_v2::Brain;
use serde_json::json;

fn observation() -> serde_json::Value {
    json!({"world":"test","lease":"a","sequence":1,"captured_ms":250,"objective_generation":0,
           "autonomous":true,"bot":{"id":7,"name":"Ash","level":30,"vocation":2,"state":"idle",
           "position":[32,42,7],"health":100,"mana":50,"potions":19,"xp":4000,"alive":true},
           "actions":[{"id":"hunt:1","action":"hunt","description":"","ttl_ms":5000},
                      {"id":"buy","action":"resupply","description":"","ttl_ms":3000}]})
}

#[test]
fn low_supplies_keep_original_deadline() {
    let mut brain = Brain::default();
    let result = brain.step(observation().to_string().as_bytes()).unwrap();
    let intent = result.intent.unwrap();
    assert_eq!(intent.candidate_id, "buy");
    assert_eq!(intent.expires_ms, 3250);
}

#[test]
fn malformed_or_active_packets_cannot_advance_the_cursor() {
    let mut brain = Brain::default();
    for (key, value) in [
        ("version", json!(2)),
        ("mode", json!("active")),
        ("party", json!({})),
        ("extra", json!(0)),
        ("messages", json!([{}])),
    ] {
        let mut packet = observation();
        packet[key] = value;
        assert!(brain.step(packet.to_string().as_bytes()).is_err());
    }
    let mut packet = observation();
    packet["actions"][0]["id"] = json!("buy");
    assert!(brain.step(packet.to_string().as_bytes()).is_err());
    let bytes = observation().to_string();
    assert_eq!(
        brain.step_after(bytes.as_bytes(), 3001).unwrap().reason,
        "expired"
    );
    assert_eq!(brain.step(bytes.as_bytes()).unwrap().reason, "stale");
}

#[test]
fn generation_and_lease_are_fenced() {
    let mut b = Brain::default();
    let mut p = observation();
    p["bot"]["potions"] = json!(20);
    p["objective_generation"] = json!(3);
    assert_eq!(
        b.step(p.to_string().as_bytes())
            .unwrap()
            .intent
            .unwrap()
            .candidate_id,
        "hunt:1"
    );
    p["sequence"] = json!(2);
    p["objective_generation"] = json!(2);
    assert_eq!(b.step(p.to_string().as_bytes()).unwrap().reason, "stale");
    p["lease"] = json!("old");
    assert!(b.step(p.to_string().as_bytes()).is_err());
}

#[test]
fn replay_survives_bad_frames_and_refuses_to_reopen_a_journal() {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let journal = std::env::temp_dir().join(format!("brain-test-{}.sqlite", std::process::id()));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_brain-v2"));
    cmd.arg("--journal")
        .arg(&journal)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    writeln!(
        child.stdin.take().unwrap(),
        "{}\n{}",
        "x".repeat(33000),
        observation()
    )
    .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let lines = String::from_utf8(out.stdout).unwrap();
    assert_eq!(lines.lines().count(), 2);
    assert!(lines.contains("oversize"));
    assert!(!cmd.output().unwrap().status.success());
    let db = rusqlite::Connection::open(&journal).unwrap();
    assert_eq!(
        db.query_row("select count(*) from decisions", [], |r| r.get::<_, u32>(0))
            .unwrap(),
        2
    );
    drop(db);
    std::fs::remove_file(journal).unwrap();
}

#[test]
fn native_rotation_accepts_a_new_epoch_but_never_revives_an_old_one() {
    let mut b = Brain::default();
    let mut p = observation();
    for (seq, lease, generation, ok) in [
        (10, "test:7:0:1", 0, true),
        (11, "test:7:1:1", 1, true),
        (1, "test:7:0:2", 0, true),
        (12, "test:7:1:1", 1, false),
        (2, "test:7:1:2", 1, true),
        (3, "test:7:1:3", 2, false),
        (4, "test:8:1:4", 1, false),
    ] {
        p["sequence"] = json!(seq);
        p["lease"] = json!(lease);
        p["objective_generation"] = json!(generation);
        let result = b.step(p.to_string().as_bytes());
        assert_eq!(result.is_ok_and(|d| d.intent.is_some()), ok, "{lease}");
    }
}
