use brain_v2::session::Session;
use serde_json::{Value, json};

fn run(s: &mut Session, e: Value) -> Value {
    s.process(e.to_string().as_bytes()).unwrap()
}
fn hold(id: &str, month: &str, cost: u64) -> Value {
    json!({"event":"reserve","id":id,"amount":cost,"month":month,"endpoint":"responses"})
}
fn balance(s: &mut Session) -> Value {
    run(s, json!({"event":"budget","month":"2026-11"}))
}

#[test]
fn pending_liabilities_survive_month_changes_and_policy_restore() {
    let mut s = Session::memory().unwrap();
    run(&mut s, json!({"event":"checkpoint","name":"test"}));
    run(&mut s, hold("a", "2026-10", 35_000_000_000));
    let blocked = run(&mut s, hold("b", "2026-11", 16_000_000_000));
    assert_eq!(blocked["reason"], "budget_exceeded");
    run(&mut s, json!({"event":"rollback","name":"test"}));
    assert_eq!(balance(&mut s)["available"], 15_000_000_000_u64);
    let settle = json!({"event":"settle","id":"a","spent":15});
    run(&mut s, settle.clone());
    run(&mut s, settle);
    assert_eq!(balance(&mut s)["available"], 50_000_000_000_u64);
    assert!(
        s.process(br#"{"event":"settle","id":"a","spent":0}"#)
            .is_err()
    );
}

#[test]
fn mismatched_summary_blocks_reopen() {
    let path = std::env::temp_dir().join(format!("ledger-{}.db", std::process::id()));
    let mut s = Session::create(&path).unwrap();
    run(&mut s, hold("a", "2026-11", 100));
    drop(s);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("DELETE FROM brain_monthly", []).unwrap();
    drop(db);
    assert!(Session::resume(&path).is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn usage_is_priced_once_and_bad_usage_keeps_the_reservation() {
    let mut s = Session::memory().unwrap();
    run(&mut s, hold("bill", "2026-11", 10000));
    let mut event = json!({"event":"usage","id":"bill","input_tokens":10,"cached_tokens":3,
        "cache_write_tokens":8,"output_tokens":2});
    assert!(s.process(event.to_string().as_bytes()).is_err());
    assert_eq!(balance(&mut s)["reserved"], 10000);
    event["cache_write_tokens"] = json!(2);
    run(&mut s, event.clone());
    assert_eq!(run(&mut s, event)["spent"], 1780);
    assert_eq!(balance(&mut s)["reserved"], 0);
}

#[test]
fn per_campaign_cap_is_distinct_from_the_monthly_cap() {
    let mut s = Session::memory().unwrap();
    let mut p = hold("one", "2026-10", 90);
    p["run_id"] = json!("campaign");
    p["run_cap"] = json!(160);
    run(&mut s, p.clone());
    p["id"] = json!("two");
    p["month"] = json!("2026-11");
    assert_eq!(run(&mut s, p)["reason"], "run_exceeded");
    assert_eq!(balance(&mut s)["reserved"], 90);
}

#[test]
fn two_sessions_cannot_promise_the_same_budget() {
    let path = std::env::temp_dir().join(format!("parallel-{}.db", std::process::id()));
    drop(Session::create(&path).unwrap());
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let jobs = ["first", "second"].map(|id| {
        let path = path.clone();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            let mut s = Session::resume(&path).unwrap();
            barrier.wait();
            run(&mut s, hold(id, "2026-11", 30_000_000_000))
        })
    });
    let results = jobs.map(|j| j.join().unwrap());
    assert_eq!(
        results
            .iter()
            .filter(|r| r["reason"] == "budget_exceeded")
            .count(),
        1
    );
    let mut session = Session::resume(&path).unwrap();
    assert_eq!(balance(&mut session)["reserved"], 30_000_000_000_u64);
    drop(session);
    std::fs::remove_file(path).unwrap();
}
