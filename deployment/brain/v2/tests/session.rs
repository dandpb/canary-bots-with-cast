use brain_v2::session::Session;
use serde_json::{Value, json};

fn obs(seq: u64) -> Value {
    json!({"event":"observe","at":1000.+seq as f64,
      "draw":{"explore":0.9,"pick":0.1},"observation":{
      "world":"test","lease":"test:7:0:1","sequence":seq,"captured_ms":seq*1000,
      "objective_generation":0,"autonomous":true,
      "bot":{"id":7,"name":"Ash","level":130,"vocation":2,"state":"idle","position":[300,500,7],
      "health":100,"mana":50,"potions":20,"xp":4000,"alive":true},
      "actions":[{"id":"hunt:1","action":"hunt","description":"","ttl_ms":5000},
                 {"id":"hunt:2","action":"hunt","description":"","ttl_ms":5000}]}})
}
fn step(s: &mut Session, q: Value) -> Value {
    s.process(q.to_string().as_bytes()).unwrap()
}
fn receipt(id: &Value, status: &str) -> Value {
    json!({"event":"receipt","at":1001.5,"outcome":{"type":"outcome","world":"test","bot_id":7,
      "action_id":id,"status":status,"metrics":{"elapsed_seconds":60,"progress":1,"defeats_delta":1}}})
}

#[test]
fn terminal_receipt_is_atomic_and_idempotent_across_restarts() {
    let path = std::env::temp_dir().join(format!("rust-policy-{}.db", std::process::id()));
    let mut s = Session::create(&path).unwrap();
    let p = step(&mut s, obs(1));
    assert_eq!(p["intent"]["candidate_id"], "hunt:1");
    assert_eq!(p["context"], "v1:2:2:1:7:2:3");
    let id = &p["intent"]["action_id"];
    drop(s);
    assert!(Session::create(&path).is_err());
    let mut s = Session::resume(&path).unwrap();
    let mut bad = receipt(id, "completed");
    bad["outcome"]["bot_id"] = json!(8);
    assert_eq!(step(&mut s, bad)["reason"], "ignored");
    step(&mut s, receipt(id, "accepted"));
    step(&mut s, receipt(id, "running"));
    let result = step(&mut s, receipt(id, "completed"));
    assert_eq!(result["stat"]["count"], 1);
    assert!((result["reward"].as_f64().unwrap() - 0.95).abs() < 1e-12);
    assert_eq!(result["recent"], json!(["hunt:1"]));
    drop(s);
    let mut s = Session::resume(&path).unwrap();
    assert_eq!(step(&mut s, receipt(id, "completed"))["reason"], "ignored");
    assert_eq!(step(&mut s, obs(2))["intent"]["candidate_id"], "hunt:2");
    drop(s);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn rollback_restores_learning_without_reopening_episodes() {
    let mut s = Session::memory().unwrap();
    let p = step(&mut s, obs(1));
    let id = &p["intent"]["action_id"];
    step(&mut s, json!({"event":"checkpoint","name":"a"}));
    step(&mut s, receipt(id, "completed"));
    step(&mut s, json!({"event":"rollback","name":"a"}));
    let audit = step(
        &mut s,
        json!({"event":"inspect","bot":7,"context":p["context"]}),
    );
    assert_eq!(audit["actions"], json!({}));
    assert_eq!(audit["recent"]["actions"], json!([]));
    assert_eq!(step(&mut s, receipt(id, "completed"))["reason"], "ignored");
    let mut replay = obs(1);
    replay["at"] = json!(1002.);
    assert_eq!(step(&mut s, replay)["reason"], "stale");
}

#[test]
fn failed_routes_are_temporarily_removed_and_frozen_runs_do_not_train() {
    let mut s = Session::memory().unwrap();
    let p = step(&mut s, obs(1));
    let mut fail = receipt(&p["intent"]["action_id"], "failed");
    fail["outcome"]["reason"] = json!("route_unavailable");
    step(&mut s, fail);
    assert_eq!(step(&mut s, obs(2))["intent"]["candidate_id"], "hunt:2");
    let mut f = obs(3);
    f["frozen"] = json!(true);
    let p = step(&mut s, f);
    assert_eq!(p["intent"]["candidate_id"], "hunt:1");
    let mut outcome = receipt(&p["intent"]["action_id"], "completed");
    outcome["at"] = json!(1004.);
    let result = step(&mut s, outcome);
    assert!(result["reward"].is_null());
    assert_eq!(result["stat"]["count"], 1);
    assert_eq!(step(&mut s, obs(302))["intent"]["candidate_id"], "hunt:1");
}

#[test]
fn unrelated_database_cannot_be_adopted_as_a_session() {
    let path = std::env::temp_dir().join(format!("unrelated-{}.db", std::process::id()));
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute("CREATE TABLE unrelated(k)", []).unwrap();
    drop(db);
    assert!(Session::resume(&path).is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn single_eligible_action_bypasses_a_stale_preference() {
    let mut s = Session::memory().unwrap();
    let mut input = obs(1);
    input["preferred"] = json!("hunt:3");
    input["observation"]["actions"] =
        json!([{"id":"resupply","action":"resupply","description":"","ttl_ms":5000}]);
    assert_eq!(step(&mut s, input)["intent"]["candidate_id"], "resupply");
}

fn only(seq: u64, candidate: &str) -> Value {
    let mut p = obs(seq);
    p["observation"]["lease"] = json!(format!("test:7:{seq}:1"));
    p["observation"]["objective_generation"] = json!(seq);
    p["observation"]["actions"] =
        json!([{"id":candidate,"action":candidate,"description":"","ttl_ms":5000}]);
    p
}
#[test]
fn only_the_matching_interruption_clears_the_resupply_timer() {
    let mut s = Session::memory().unwrap();
    let id = step(&mut s, only(1, "resupply"))["intent"]["action_id"].clone();
    assert_eq!(
        step(&mut s, only(120, "resupply"))["reason"],
        "recent_activity"
    );
    let next = step(&mut s, only(121, "resupply"))["intent"]["action_id"].clone();
    for (which, seq, expected) in [(&id, 122, "recent_activity"), (&next, 123, "proposed")] {
        let mut cancelled = receipt(which, "cancelled");
        cancelled["at"] = json!(1000 + seq);
        step(&mut s, cancelled);
        assert_eq!(step(&mut s, only(seq, "resupply"))["reason"], expected);
    }
}

#[test]
fn failed_retreat_uses_only_complete_native_positions() {
    for z in [7., 7.1] {
        let mut s = Session::memory().unwrap();
        let first = step(&mut s, only(1, "retreat"));
        let mut fail = receipt(&first["intent"]["action_id"], "failed");
        fail["outcome"]["reason"] = json!("return_route_unavailable");
        fail["outcome"]["metrics"] = json!({"retreat_x":200,"retreat_y":201,"retreat_z":z});
        step(&mut s, fail);
        let mut near = only(2, "retreat");
        near["observation"]["bot"]["position"] = json!([203, 201, 7]);
        assert_eq!(
            step(&mut s, near)["reason"],
            if z == 7. { "no_offer" } else { "proposed" }
        );
        let mut emergency = only(3, "retreat");
        emergency["observation"]["bot"]["health"] = json!(79);
        assert_eq!(step(&mut s, emergency)["reason"], "proposed");
    }
}

#[test]
fn lost_receipts_trigger_bounded_retries_then_queries() {
    let mut s = Session::memory().unwrap();
    let proposal = step(&mut s, obs(1));
    let mut same = obs(2);
    same["at"] = json!(1001.1);
    assert_eq!(step(&mut s, same)["reason"], "already_pending");
    for (at, kind) in [
        (1001.49, ""),
        (1001.5, "intent"),
        (1002., "intent"),
        (1002.5, "query"),
        (1007.4, ""),
        (1007.5, "query"),
    ] {
        let reply = step(&mut s, json!({"event":"tick","at":at}));
        assert_eq!(reply["heartbeat"]["world"], "test");
        if kind.is_empty() {
            assert_eq!(reply["retry"], json!([]));
        } else {
            assert_eq!(reply["retry"][0]["type"], kind);
            assert_eq!(
                reply["retry"][0]["action_id"],
                proposal["intent"]["action_id"]
            );
        }
    }
    let mut done = receipt(&proposal["intent"]["action_id"], "completed");
    done["at"] = json!(1008.);
    step(&mut s, done);
    assert_eq!(
        step(&mut s, json!({"event":"tick","at":1014.}))["retry"],
        json!([])
    );
}
