use brain_v2::session::Session;
use serde_json::{Value, json};

fn proposal() -> Value {
    let packet = json!({"world":"lab","sequence":3,"captured_ms":1000,"lease":"lab:7:1","objective_generation":1,
        "bot":{"id":7,"name":"Pilot","level":30,"vocation":2,"state":"party","position":[100,100,7],"health":80,"mana":50,"potions":10,"xp":1000,"alive":true},
        "actions":[{"id":"continue","action":"continue","description":"Keep going","ttl_ms":1500},
                   {"id":"target:1","action":"target","description":"Attack","ttl_ms":1000}],
        "party":{"leader_id":42,"members":[7,42,8]},
        "messages":[{"id":"question","player_id":42,"text":"Focus","channel":"brain"}]});
    json!({"event":"admit","snapshot":packet,"latest":packet,"game_ms":1800,
        "response":{"output":[{"type":"function_call","name":"propose_objective","call_id":"reply",
        "arguments":r#"{"candidate_id":"target:1","reply":"OK"}"#}]},"message_id":"question"})
}

fn evaluate(p: Value) -> Value {
    Session::memory()
        .unwrap()
        .process(p.to_string().as_bytes())
        .unwrap()
}

#[test]
fn proposed_action_cannot_extend_a_deadline_or_bypass_authority() {
    let mut p = proposal();
    p["latest"]["sequence"] = json!(4);
    p["latest"]["captured_ms"] = json!(1600);
    assert_eq!(evaluate(p.clone())["expires_ms"], 2000);
    p["game_ms"] = json!(2001);
    assert_eq!(evaluate(p.clone())["reason"], "expired");
    p["latest"]["party"]["leader_id"] = json!(8);
    assert_eq!(evaluate(p)["reason"], "authority_changed");
}

#[test]
fn untrusted_replies_do_not_create_new_actions() {
    let mut p = proposal();
    p["response"]["output"][0]["arguments"] = json!(r#"{"candidate_id":"hunt:999","reply":"OK"}"#);
    assert_eq!(evaluate(p)["reason"], "unknown_candidate");
    let mut p = proposal();
    p["latest"]["messages"] = json!([]);
    assert_eq!(evaluate(p)["reason"], "order_superseded");
    let mut p = proposal();
    p["message_id"] = Value::Null;
    p["response"] = json!({"answers":[{"name":"action","type":"choice","choice":"target:1"}]});
    assert_eq!(evaluate(p.clone())["reason"], "eligible");
    p["latest"]["actions"].as_array_mut().unwrap().pop();
    assert_eq!(evaluate(p)["reason"], "candidate_no_longer_eligible");
}

#[test]
fn inactive_obsolete_or_ambiguous_requests_are_not_eligible() {
    let mut p = proposal();
    p["latest"]["objective_generation"] = json!(2);
    assert_eq!(evaluate(p)["reason"], "obsolete_generation");
    let mut p = proposal();
    p["latest"]["bot"]["alive"] = json!(false);
    assert_eq!(evaluate(p)["reason"], "bot_unavailable");
    let mut p = proposal();
    p["latest"]["mode"] = json!("active");
    let mut duplicate = proposal();
    let call = duplicate["response"]["output"][0].clone();
    duplicate["response"]["output"]
        .as_array_mut()
        .unwrap()
        .push(call);
    let mut extra = proposal();
    extra["response"]["output"][0]["arguments"] =
        json!(r#"{"candidate_id":"target:1","reply":"ok","write":true}"#);
    for input in [p, duplicate, extra] {
        assert!(
            Session::memory()
                .unwrap()
                .process(input.to_string().as_bytes())
                .is_err()
        );
    }
}
