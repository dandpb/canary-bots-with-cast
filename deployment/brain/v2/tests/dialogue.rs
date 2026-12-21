use brain_v2::session::Session;
use serde_json::{Value, json};

fn order(seq: u64, name: &str) -> Value {
    let obs = json!({"world":"play","lease":format!("play:7:{seq}"),"objective_generation":seq,
        "sequence":seq,"captured_ms":seq*1000,
        "bot":{"id":7,"name":"Pilot","level":30,"vocation":2,"state":"party","position":[100,100,7],"health":80,"mana":50,"potions":10,"xp":1000,"alive":true},
        "actions":(["continue","hold","follow","resupply"].map(|a|json!({"id":a,"action":a,"description":a,"ttl_ms":2000}))),
        "party":{"leader_id":42,"members":[7,42]},
        "messages":[{"id":"m","player_id":42,"text":"Compre e depois espere.","channel":"brain"}]});
    let arguments = json!({"candidate_id":name,"reply":"Vou propor."}).to_string();
    json!({"event":"dialogue","at":1000+seq,"snapshot":obs,"latest":obs,"game_ms":seq*1000+1,
        "message_id":"m","response":{"output":[{"type":"function_call","call_id":"test","arguments":arguments,"name":"propose_objective"}]}})
}
fn step(s: &mut Session, input: Value) -> Value {
    s.process(input.to_string().as_bytes()).unwrap()
}
fn replan(seq: u64, name: &str) -> Value {
    let mut evt = order(seq, name);
    evt["event"] = json!("replan");
    evt["snapshot"]["messages"] = json!([]);
    evt["latest"]["messages"] = json!([]);
    evt
}
fn outcome(id: &Value, at: u64, status: &str) -> Value {
    json!({"event":"receipt","at":at,"outcome":{"type":"outcome","world":"play","bot_id":7,"action_id":id,"status":status}})
}

#[test]
fn plans_wait_for_a_matching_terminal_and_stop_on_repeated_failure() {
    let mut s = Session::memory().unwrap();
    let first = step(&mut s, order(1, "resupply"));
    assert_eq!(first["intent"]["candidate_id"], "resupply");
    let id = &first["intent"]["action_id"];
    step(&mut s, outcome(id, 1002, "accepted"));
    assert_eq!(step(&mut s, replan(3, "hold"))["reason"], "not_ready");
    step(&mut s, outcome(id, 1004, "failed"));
    let second = step(&mut s, replan(5, "hold"));
    assert_eq!(second["intent"]["candidate_id"], "hold");
    assert_eq!(
        step(&mut s, outcome(id, 1006, "completed"))["reason"],
        "ignored"
    );
    step(
        &mut s,
        outcome(&second["intent"]["action_id"], 1007, "failed"),
    );
    assert_eq!(step(&mut s, replan(8, "follow"))["reason"], "not_ready");
}

#[test]
fn stale_or_duplicate_orders_cannot_leave_an_executable_plan() {
    for reason in ["authority_changed", "expired", "order_superseded"] {
        let mut s = Session::memory().unwrap();
        let mut q = order(1, "resupply");
        match reason {
            "authority_changed" => q["latest"]["party"]["leader_id"] = json!(7),
            "expired" => q["game_ms"] = json!(4001),
            _ => q["latest"]["messages"] = json!([]),
        }
        let veto = step(&mut s, q);
        assert_eq!(veto["reason"], reason);
        assert!(veto.get("intent").is_none());
        assert_eq!(step(&mut s, replan(2, "hold"))["reason"], "not_ready");
    }
    let mut s = Session::memory().unwrap();
    step(&mut s, order(1, "resupply"));
    assert_eq!(step(&mut s, order(2, "resupply"))["reason"], "duplicate");
}

#[test]
fn only_an_authorized_move_can_follow_a_decision_two_hint() {
    let mut s = Session::memory().unwrap();
    let mut q = order(1, "resupply");
    q["snapshot"]["messages"][0]["text"] = json!("Me siga.");
    q["latest"] = q["snapshot"].clone();
    q["response"] = json!({"answers":[
        {"type":"predicate","name":"plan","probability":0.1},
        {"type":"predicate","name":"sequence","probability":0.0},
        {"type":"predicate","name":"actionable","probability":0.95},
        {"type":"choice","name":"action","choice":"follow","confidence":0.9,
         "probabilities":[{"value":"follow","probability":0.9},{"value":"hold","probability":0.05},{"value":"resupply","probability":0.05}]}
    ]});
    q["classifier"] = json!("decision2");
    let mut stale = q.clone();
    stale["latest"]["party"]["leader_id"] = json!(7);
    assert_eq!(step(&mut s, stale)["reason"], "authority_changed");
    assert_eq!(
        step(&mut Session::memory().unwrap(), q)["intent"]["candidate_id"],
        "follow"
    );
}
