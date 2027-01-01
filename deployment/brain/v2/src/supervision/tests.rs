use super::*;

fn database() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE records(kind TEXT,key TEXT,data TEXT NOT NULL,PRIMARY KEY(kind,key))",
    )
    .unwrap();
    db
}
fn fixture(db: &Connection) -> (Supervisor<'_>, Value) {
    let sup = Supervisor {
        db,
        at: 10_000.,
        active: true,
        frozen: false,
    };
    let s = json!({"world":"A","objective_generation":2,"lease":"token","mode":"active","autonomous":true,
        "bot":{"id":7,"alive":true,"position":[100,100,7],"health":80,"potions":20,"xp":1000,
        "objective_defeats":2,"level":100,"vocation":2,"objective":"hunt","objective_running":true},
        "actions":[{"id":"hold","action":"hold"},{"id":"retreat","action":"retreat"},
        {"id":"hunt:1","action":"hunt"},{"id":"hunt:2","action":"hunt"},{"id":"resupply","action":"resupply"}]});
    assert!(sup.observe(&s).unwrap().is_none());
    (sup, s)
}
fn request(d: Decision) -> Request {
    let Decision::Send(r) = d else {
        panic!("expected intent")
    };
    r
}
fn reply(d: Decision) -> Value {
    let Decision::Reply(r) = d else {
        panic!("expected response")
    };
    r
}
fn episode(db: &Connection, action: &str, candidate: &str) {
    put(
        db,
        "episode",
        action,
        &json!({"world":"A","bot":7,"candidate":candidate,"context":"ctx","terminal":false}),
    )
    .unwrap();
}
fn receipt(sup: &Supervisor, action: &str, status: &str, reason: &str, metrics: Value) {
    sup.outcome(&json!({"bot_id":7,"world":"A","action_id":action,"status":status,"reason":reason,"metrics":metrics})).unwrap()
}
fn apply(sup: &Supervisor, r: &Request, action: &str) -> Value {
    episode(sup.db, action, &r.candidate);
    sup.finish(r, Some(action)).unwrap()
}
#[test]
fn recovery_waits_for_ack_and_new_hold_generation_then_uses_only_alternative() {
    let db = database();
    let (sup, mut s) = fixture(&db);
    episode(&db, "active", "hunt:1");
    let r = request(sup.command(7, "recover", &Value::Null).unwrap());
    assert_eq!(r.candidate, "hold");
    assert_eq!(apply(&sup, &r, "A1")["phase"], "waiting_hold");
    assert!(!offered(&sup.offers(&s, false).unwrap(), "hunt:1"));
    assert!(sup.observe(&s).unwrap().is_none());
    receipt(&sup, "A1", "accepted", "hold", Value::Null);
    s["bot"]["objective"] = "hold".into();
    assert!(sup.observe(&s).unwrap().is_none());
    s["objective_generation"] = 3.into();
    let pick = sup.observe(&s).unwrap().unwrap();
    assert_eq!(pick.candidate, "hunt:2");
    assert_eq!(
        pick.selection.as_ref().unwrap()["offered"],
        json!(["hunt:2"])
    );
    assert_eq!(pick.source, "recovery_policy");
    assert_eq!(apply(&sup, &pick, "A2")["phase"], "waiting_action");
    receipt(&sup, "A2", "running", "hunt", Value::Null);
    assert!(!sup.managed(7).unwrap());
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM records WHERE kind='policy'",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}
#[test]
fn veto_keeps_plans_and_retransmissions_but_committed_pause_interrupts_only_its_bot() {
    let db = database();
    let (mut sup, s) = fixture(&db);
    for (id, bot) in [("old", 7), ("new", 7), ("other", 8)] {
        put(
            &db,
            "pending",
            id,
            &json!({"intent":{"bot_id":bot},"status":"proposed","attempts":1}),
        )
        .unwrap();
    }
    put(&db, "plan", "7", &json!({"id":"p"})).unwrap();
    let r = request(sup.command(7, "pause", &Value::Null).unwrap());
    assert_eq!(sup.finish(&r, None).unwrap()["status"], "not_applied");
    assert!(!sup.managed(7).unwrap());
    assert!(get::<Value>(&db, "plan", "7").unwrap().is_some());
    let pending = |k| get::<Value>(&db, "pending", k).unwrap().unwrap()["status"].clone();
    assert_eq!(pending("old"), "proposed");
    apply(&sup, &r, "new");
    assert_eq!(pending("old"), "querying");
    assert_eq!(pending("new"), "proposed");
    assert_eq!(pending("other"), "proposed");
    assert_eq!(sup.revision(7).unwrap(), 1);
    assert!(get::<Value>(&db, "plan", "7").unwrap().is_none());
    assert_eq!(
        get::<Value>(&db, "plan_history", "p").unwrap().unwrap()["phase"],
        "paused"
    );
    for _ in 0..5 {
        receipt(&sup, "new", "accepted", "hold", Value::Null);
    }
    assert_eq!(
        sup.events(7)
            .unwrap()
            .iter()
            .filter(|r| r["kind"] == "outcome")
            .count(),
        1
    );
    sup.at += 19.;
    assert!(sup.observe(&s).unwrap().is_none());
    sup.at += 1.;
    assert_eq!(sup.observe(&s).unwrap().unwrap().candidate, "hold");
    assert_eq!(
        reply(sup.command(7, "resume", &Value::Null).unwrap())["phase"],
        "choose"
    );
}
#[test]
fn command_requires_recent_active_solo_alive_and_offered() {
    let db = database();
    let (mut sup, mut s) = fixture(&db);
    sup.at += 3.;
    assert!(sup.command(7, "pause", &Value::Null).is_ok());
    sup.at += 0.01;
    assert!(sup.command(7, "pause", &Value::Null).is_err());
    for (ptr, bad) in [
        ("/party", json!({"leader_id":9})),
        ("/autonomous", false.into()),
        ("/bot/alive", false.into()),
        ("/mode", "shadow".into()),
        ("/actions", json!([])),
    ] {
        let mut t = s.clone();
        t["party"] = Value::Null;
        *t.pointer_mut(ptr).unwrap() = bad;
        sup.observe(&t).unwrap();
        assert!(sup.command(7, "pause", &Value::Null).is_err());
    }
    s["party"] = Value::Null;
    sup.observe(&s).unwrap();
    assert!(sup.command(7, "admin", &Value::Null).is_err());
    assert!(sup.command(7, "automatic", &json!({"enabled":1})).is_err());
    sup.active = false;
    assert!(sup.command(7, "pause", &Value::Null).is_err());
}
#[test]
fn recovery_stops_on_timeout_rejection_and_world_swap() {
    for cause in ["ack_timeout", "rejected", "world_changed"] {
        let db = database();
        let (mut sup, mut s) = fixture(&db);
        let r = request(sup.command(7, "recover", &Value::Null).unwrap());
        apply(&sup, &r, "hold");
        match cause {
            "rejected" => receipt(&sup, "hold", "rejected", "rejected", Value::Null),
            "world_changed" => s["world"] = "B".into(),
            _ => {
                sup.at += 12.;
                sup.observe(&s).unwrap();
                assert_eq!(sup.state(7).unwrap()["phase"], "waiting_hold");
                sup.at += 0.01;
            }
        }
        assert!(sup.observe(&s).unwrap().is_none());
        receipt(&sup, "hold", "accepted", "hold", Value::Null);
        let state = sup.state(7).unwrap();
        assert_eq!(state["phase"], "failed");
        assert_eq!(state["paused"], true);
        assert_eq!(state["error"], cause);
    }
}
#[test]
fn automatic_recovery_requires_full_stall_and_no_combat_or_low_health() {
    for case in [
        "recover",
        "xp",
        "nearby",
        "hp",
        "disabled",
        "recent",
        "limited",
        "missing_hold",
        "counter_reset",
    ] {
        let db = database();
        let (mut sup, mut s) = fixture(&db);
        match case {
            "disabled" => {
                sup.command(7, "automatic", &json!({"enabled":false}))
                    .unwrap();
            }
            "recent" | "limited" => {
                let mut state = sup.state(7).unwrap();
                if case == "recent" {
                    state["last_recovery"] = 9999.into()
                } else {
                    state["automatic_recoveries"] = json!([7000, 8500])
                }
                sup.save(7, &state).unwrap();
            }
            "nearby" => s["nearby"] = json!([{"id":2}]),
            "hp" => s["bot"]["health"] = 79.into(),
            "missing_hold" => s["actions"] = json!([]),
            _ => {}
        }
        for step in 1..=60 {
            sup.at += 5.;
            if step == 50 && case == "xp" {
                s["bot"]["xp"] = 1100.into();
            }
            if step == 50 && case == "counter_reset" {
                s["bot"]["objective_defeats"] = 0.into();
            }
            let next = sup.observe(&s).unwrap();
            if step == 60 && matches!(case, "recover" | "counter_reset") {
                let r = next.unwrap();
                assert_eq!(r.candidate, "hold");
                apply(&sup, &r, "automatic");
                assert_eq!(
                    sup.state(7).unwrap()["automatic_recoveries"],
                    json!([10300.])
                );
            } else {
                assert!(next.is_none(), "{case} at {step}");
            }
        }
    }
}
#[test]
fn retreat_navigation_uses_displacement_and_survives_brief_renewals_and_combat() {
    for case in [
        "combat",
        "renew",
        "movement",
        "floor",
        "gap",
        "no_alternative",
    ] {
        let db = database();
        let (mut sup, mut s) = fixture(&db);
        s["bot"]["objective"] = "retreat".into();
        if case == "no_alternative" {
            s["actions"].as_array_mut().unwrap().truncate(2);
        }
        sup.observe(&s).unwrap();
        for step in 1..=60 {
            sup.at += 5.;
            if step == 40 {
                match case {
                    "movement" => s["bot"]["position"][0] = 104.into(),
                    "floor" => s["bot"]["position"][2] = 8.into(),
                    "gap" => sup.at += 6.,
                    "renew" => s["bot"]["objective"] = "follow".into(),
                    _ => {}
                }
            }
            if step == 44 && case == "renew" {
                s["bot"]["objective"] = "retreat".into();
            }
            if case == "combat" {
                s["nearby"] = json!([{"id":3}]);
                s["bot"]["xp"] = (1000 + step).into();
            }
            let r = sup.observe(&s).unwrap();
            if step == 60 && matches!(case, "renew" | "no_alternative") {
                let r = r.unwrap();
                assert_eq!(r.candidate, "hold");
                assert!(!offered(&sup.offers(&s, false).unwrap(), "retreat"));
                apply(&sup, &r, "H");
                receipt(&sup, "H", "accepted", "hold", Value::Null);
                s["bot"]["objective"] = "hold".into();
                s["bot"]["objective_running"] = false.into();
                s["objective_generation"] = 3.into();
                let pick = sup.observe(&s).unwrap();
                if case == "renew" {
                    assert!(pick.unwrap().candidate.starts_with("hunt:"));
                } else {
                    assert!(pick.is_none());
                    assert!(!sup.managed(7).unwrap());
                }
            } else {
                assert!(r.is_none());
            }
        }
        if case == "combat" {
            assert_eq!(
                sup.view().unwrap()["bots"][0]["diagnosis"],
                "retreat_stalled"
            );
        }
    }
}

#[test]
fn failed_routes_have_independent_expiry_respect_mode_and_operator_override() {
    let db = database();
    let (mut sup, mut s) = fixture(&db);
    for (id, candidate, reason) in [
        ("a", "hunt:1", "route_unavailable"),
        ("b", "hunt:2", "floor_route_unavailable"),
    ] {
        episode(&db, id, candidate);
        receipt(&sup, id, "failed", reason, Value::Null);
        sup.at += 100.;
    }
    reset_live(&db).unwrap();
    assert!(sup.command(7, "pause", &Value::Null).is_err());
    let both = sup.offers(&s, false).unwrap();
    assert!(!offered(&both, "hunt:1") && !offered(&both, "hunt:2"));
    s["party"] = json!({"leader_id":8});
    assert_eq!(sup.offers(&s, false).unwrap(), s);
    s["party"] = Value::Null;
    s["world"] = "B".into();
    assert_eq!(sup.offers(&s, false).unwrap(), s);
    s["world"] = "A".into();
    sup.frozen = true;
    assert_eq!(sup.offers(&s, false).unwrap(), s);
    sup.frozen = false;
    sup.at += 100.;
    sup.observe(&s).unwrap();
    let remaining = sup.offers(&s, false).unwrap();
    assert!(offered(&remaining, "hunt:1") && !offered(&remaining, "hunt:2"));
    sup.command(7, "automatic", &json!({"enabled":false}))
        .unwrap();
    assert_eq!(sup.offers(&s, false).unwrap(), s);
    assert_eq!(
        reply(sup.command(7, "avoid", &Value::Null).unwrap())["candidate"],
        "hunt:2"
    );
    assert!(!offered(&sup.offers(&s, false).unwrap(), "hunt:2"));
    sup.command(7, "allow_route", &json!({"candidate":"hunt:2"}))
        .unwrap();
    sup.command(7, "automatic", &json!({"enabled":true}))
        .unwrap();
    assert_eq!(sup.offers(&s, false).unwrap(), s);
}

#[test]
fn failed_retreat_trusts_only_complete_native_positions_and_has_no_clock_expiration() {
    for (metrics, x) in [
        (
            json!({"retreat_x":120.0,"retreat_y":100,"retreat_z":7}),
            120,
        ),
        (
            json!({"retreat_x":120.5,"retreat_y":100,"retreat_z":7}),
            100,
        ),
        (json!({"retreat_x":120,"retreat_z":7}), 100),
        (json!({"retreat_x":120,"retreat_y":100,"retreat_z":16}), 100),
        (
            json!({"retreat_x":65536,"retreat_y":100,"retreat_z":7}),
            100,
        ),
    ] {
        let db = database();
        let (mut sup, mut s) = fixture(&db);
        episode(&db, "R", "retreat");
        receipt(&sup, "R", "failed", "return_route_unavailable", metrics);
        sup.at += 301.;
        for (d, z, h, blocked) in [
            (3, 7, 80, true),
            (4, 7, 80, false),
            (0, 8, 80, false),
            (0, 7, 79, false),
        ] {
            s["bot"]["position"] = json!([x + d, 100, z]);
            s["bot"]["health"] = h.into();
            assert_ne!(offered(&sup.offers(&s, false).unwrap(), "retreat"), blocked);
            if blocked {
                sup.observe(&s).unwrap();
                assert!(request(sup.command(7, "retreat", &Value::Null).unwrap()).retry_retreat);
                assert!(offered(&sup.offers(&s, true).unwrap(), "retreat"));
            }
        }
    }
}

#[test]
fn hiatus_uses_post_learning_mean_and_resets_only_after_recovery() {
    let db = database();
    let (mut sup, s) = fixture(&db);
    for (i, (count, mean, seconds)) in [
        (7, 0.1, 0),
        (8, 0.26, 0),
        (8, 0.25, 1800),
        (9, 0.1, 3600),
        (10, 0.2, 7200),
        (11, 0.2, 7200),
        (12, 0.5, 0),
        (13, 0.1, 1800),
    ]
    .into_iter()
    .enumerate()
    {
        let action = i.to_string();
        episode(&db, &action, "hunt:1");
        put(&db,"policy","7:ctx",&json!({"version":"bandit-v1","actions":{"hunt:1":{"count":count,"mean":mean,"updated":sup.at}}})).unwrap();
        for _ in 0..2 {
            receipt(&sup, &action, "completed", "ok", Value::Null);
        }
        assert_eq!(
            offered(&sup.offers(&s, false).unwrap(), "hunt:1"),
            seconds == 0
        );
        if seconds > 0 {
            assert_eq!(
                number(&sup.state(7).unwrap()["avoided"]["hunt:1"]["until"]),
                sup.at + seconds as f64
            );
        }
        sup.at += seconds as f64;
        assert!(offered(&sup.offers(&s, false).unwrap(), "hunt:1"));
    }
}
#[test]
fn unsuccessful_hunt_requires_five_minutes_without_positive_results() {
    for (elapsed, xp, defeats, blocked) in [
        (299., 0, 0, false),
        (300., 1, 0, false),
        (300., 0, 1, false),
        (300., 0, 0, true),
    ] {
        let db = database();
        let (sup, s) = fixture(&db);
        episode(&db, "F", "hunt:1");
        receipt(
            &sup,
            "F",
            "failed",
            "no_confirmed_combat_progress",
            json!({"elapsed_seconds":elapsed,"xp_delta":xp,"defeats_delta":defeats}),
        );
        assert_ne!(offered(&sup.offers(&s, false).unwrap(), "hunt:1"), blocked);
        assert_eq!(
            reply(sup.command(7, "resume", &Value::Null).unwrap())["status"],
            "already_running"
        );
    }
}
#[test]
fn chat_is_read_only_by_default_and_never_overrides_a_new_context() {
    for case in [
        "ask",
        "lease",
        "floor",
        "generation",
        "lost",
        "paused",
        "veto",
        "send",
    ] {
        let db = database();
        let (sup, mut s) = fixture(&db);
        sup.command(7, "note", &json!({"text":"Proteger suprimentos"}))
            .unwrap();
        put(
            &db,
            "episode",
            "old",
            &json!({"bot":7,"candidate":"hunt:2","status":"failed","terminal":true}),
        )
        .unwrap();
        let chat = sup.begin_chat(7, "Fique aqui.", case != "ask").unwrap();
        assert_eq!(chat.memory[0]["kind"], "operator_advice");
        assert_eq!(chat.memory[1]["kind"], "observed_episode");
        assert!(sup.begin_chat(7, "Outra", false).is_err());
        match case {
            "lease" => s["lease"] = "new".into(),
            "generation" => s["objective_generation"] = 3.into(),
            "floor" => s["bot"]["position"][2] = 8.into(),
            "lost" => s["actions"] = json!([]),
            "paused" => {
                apply(
                    &sup,
                    &request(sup.command(7, "pause", &Value::Null).unwrap()),
                    "H",
                );
            }
            _ => {}
        }
        sup.observe(&s).unwrap();
        let result = sup.end_chat(&chat, "hold", "Proposta.").unwrap();
        if matches!(case, "send" | "veto") {
            let r = request(result);
            assert_eq!(r.source, "operator_chat");
            if case == "send" {
                assert_eq!(apply(&sup, &r, "C")["action_id"], "C");
                assert_eq!(sup.state(7).unwrap()["phase"], "waiting_action");
            } else {
                assert_eq!(sup.finish(&r, None).unwrap()["status"], "not_applied");
                assert!(!sup.managed(7).unwrap());
            }
        } else {
            let v = reply(result);
            assert_eq!(
                v["status"],
                if case == "ask" {
                    "conversation_only"
                } else {
                    "not_applied"
                }
            );
            assert!(v["action_id"].is_null());
        }
        assert!(sup.end_chat(&chat, "hold", "Replay").is_err());
        assert_eq!(
            sup.view().unwrap()["bots"][0]["chat"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }
}

#[test]
fn chat_concurrency_is_bounded_and_notes_are_scoped_to_bot() {
    let db = database();
    let (sup, mut s) = fixture(&db);
    for bot in 8..=10 {
        s["bot"]["id"] = bot.into();
        sup.observe(&s).unwrap();
    }
    let note = reply(
        sup.command(7, "note", &json!({"text":" á ".repeat(333)}))
            .unwrap(),
    );
    let key = json!({"id":note["id"]});
    assert!(sup.command(8, "forget_note", &key).is_err());
    assert!(sup.advice(8).unwrap().is_empty());
    assert_eq!(sup.advice(7).unwrap().len(), 1);
    sup.command(7, "forget_note", &key).unwrap();
    assert!(sup.advice(7).unwrap().is_empty());
    let first = sup.begin_chat(7, "A", false).unwrap();
    let other = sup.begin_chat(8, "B", false).unwrap();
    sup.begin_chat(9, "C", false).unwrap();
    assert!(sup.begin_chat(10, "D", false).is_err());
    sup.fail_chat(&first).unwrap();
    sup.begin_chat(10, "D", false).unwrap();
    sup.forget_bot(8).unwrap();
    assert!(sup.end_chat(&other, "hold", "old").is_err());
    assert!(sup.samples(8).unwrap().is_empty());
}

#[test]
fn history_is_a_bounded_ring_and_stale_state_cannot_issue_commands() {
    let db = database();
    let (mut sup, mut s) = fixture(&db);
    for i in 1..=365 {
        sup.at += 5.;
        s["bot"]["xp"] = (1000 + i).into();
        sup.observe(&s).unwrap();
    }
    let history = sup.samples(7).unwrap();
    assert_eq!(history.len(), 360);
    assert_eq!(history[0]["xp"], 1006);
    assert_eq!(history[359]["xp"], 1365);
    sup.at += 4.;
    assert_eq!(sup.view().unwrap()["bots"][0]["diagnosis"], "stale");
    assert!(sup.command(7, "resume", &Value::Null).is_err());
}

#[test]
fn public_conflicts_only_allow_exact_static_messages() {
    let db = database();
    let (sup, _) = fixture(&db);
    let err = sup.command(7, "unexpected", &Value::Null).unwrap_err();
    assert_eq!(public_conflict(&err.to_string()), Some(UNKNOWN));
    assert_eq!(public_conflict(&format!("{err} private information")), None);
    assert_eq!(public_conflict("database error"), None);
}

#[test]
fn recovery_prioritizes_emergency_then_supplies_then_learned_hunt() {
    let db = database();
    let (sup, mut s) = fixture(&db);
    s["bot"]["objective"] = "hold".into();
    sup.observe(&s).unwrap();
    sup.command(7, "resume", &Value::Null).unwrap();
    put(
        &db,
        "policy",
        "7:v1:2:2:1:7:0:0",
        &json!({"version":"bandit-v1","actions":{"hunt:2":{"mean":0.9,"count":4,"updated":9900}}}),
    )
    .unwrap();
    for (hp, potions, expected) in [
        (79, 19, "retreat"),
        (80, 19, "resupply"),
        (80, 20, "hunt:2"),
    ] {
        s["bot"]["health"] = hp.into();
        s["bot"]["potions"] = potions.into();
        let r = sup
            .observe_with(
                &s,
                0.,
                crate::learning::Draw {
                    explore: 0.5,
                    pick: 0.,
                },
            )
            .unwrap()
            .unwrap();
        assert_eq!(r.candidate, expected);
    }
}
#[test]
fn chat_continue_does_not_start_an_acknowledgement_timer() {
    let db = database();
    let (sup, mut s) = fixture(&db);
    s["actions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"continue","action":"continue"}));
    sup.observe(&s).unwrap();
    let chat = sup.begin_chat(7, "Pode continuar.", true).unwrap();
    let message = reply(sup.end_chat(&chat, "continue", "Continuando.").unwrap());
    assert_eq!(message["status"], "not_applied");
    assert_eq!(
        sup.view().unwrap()["bots"][0]["chat"][1]["execution"],
        "not_applied"
    );
    assert!(!sup.managed(7).unwrap());
}

#[test]
fn observing_alone_writes_no_persistent_state_and_reset_invalidates_tokens() {
    let db = database();
    let (sup, s) = fixture(&db);
    sup.observe(&s).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM main.records", [], |r| r
            .get::<_, u64>(0))
            .unwrap(),
        0
    );
    let chat = sup.begin_chat(7, "Aguarde", true).unwrap();
    reset_live(&db).unwrap();
    assert_eq!(sup.view().unwrap()["bots"], json!([]));
    sup.observe(&s).unwrap();
    assert!(sup.end_chat(&chat, "hold", "Resposta antiga.").is_err());
}

fn pending_retreat(db: &Connection, action: &str) {
    episode(db, action, "retreat");
    put(db,"pending",action,&json!({"intent":{"action_id":action,"world":"A","bot_id":7,"candidate_id":"retreat","objective_generation":1}})).unwrap();
}

fn arrival_metrics() -> Value {
    json!({"retreat_arrived":1.0,"retreat_protected":1.0,
           "retreat_x":102.0,"retreat_y":97.0,"retreat_z":7.0,
           "temple_x":100.0,"temple_y":100.0,"temple_z":7.0})
}

#[test]
fn delayed_arrival_cannot_block_a_later_objective() {
    let db = database();
    let (sup, mut s) = fixture(&db);
    pending_retreat(&db, "home");
    s["objective_generation"] = json!(3);
    s["bot"]["state"] = json!("IDLE");
    s["bot"]["objective_running"] = json!(false);
    s["nearby"] = json!([]);
    sup.observe(&s).unwrap();
    receipt(
        &sup,
        "home",
        "completed",
        "temple_reached",
        arrival_metrics(),
    );
    assert!(offered(&sup.offers(&s, false).unwrap(), "retreat"));
}

#[test]
fn protected_arrival_does_not_restart_retreat_on_the_temple_stairs() {
    let db = database();
    let (mut sup, mut s) = fixture(&db);
    s["bot"]["objective"] = json!("retreat");
    s["bot"]["state"] = json!("IDLE");
    s["bot"]["position"] = json!([102, 97, 7]);
    s["nearby"] = json!([]);
    sup.observe(&s).unwrap();
    pending_retreat(&db, "home");
    receipt(
        &sup,
        "home",
        "completed",
        "temple_reached",
        arrival_metrics(),
    );
    s["bot"]["objective"] = json!("follow");
    s["bot"]["objective_running"] = json!(false);
    for (seconds, position) in [
        (1., json!([103, 98, 8])),
        (8., json!([104, 98, 7])),
        (15., json!([100, 100, 7])),
        (22., json!([103, 98, 8])),
    ] {
        sup.at = 10_000. + seconds;
        s["bot"]["position"] = position;
        sup.observe(&s).unwrap();
        let offers = sup.offers(&s, false).unwrap();
        assert!(
            !offered(&offers, "retreat"),
            "redundant retreat at {seconds}s"
        );
        assert!(offered(&offers, "hunt:1") && offered(&offers, "resupply"));
    }
    // Retry by explicit operator request still requires a real native offer.
    assert!(request(sup.command(7, "retreat", &Value::Null).unwrap()).retry_retreat);
    assert!(offered(&sup.offers(&s, true).unwrap(), "retreat"));
    for (pointer, value) in [
        ("/bot/health", json!(79)),
        ("/bot/state", json!("COMBAT")),
        ("/bot/objective_running", json!(true)),
        ("/nearby", json!([{"id":11}])),
        ("/bot/position", json!([107, 100, 7])),
        ("/bot/position", json!([100, 100, 9])),
        ("/objective_generation", json!(3)),
        ("/world", json!("other")),
    ] {
        let mut changed = s.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert!(
            offered(&sup.offers(&changed, false).unwrap(), "retreat"),
            "{pointer}"
        );
    }
    let mut party = s.clone();
    party["party"] = json!({"leader_id":9});
    assert!(offered(&sup.offers(&party, false).unwrap(), "retreat"));
    sup.at = 10_045.;
    assert!(offered(&sup.offers(&s, false).unwrap(), "retreat"));
}

#[test]
fn only_a_short_trip_protects_the_same_floor_departure() {
    for (elapsed, origin, allowed) in [
        (6., json!([93, 105, 7]), false),
        (6.001, json!([93, 105, 7]), true),
        (0., json!([93, 105, 7]), true),
        (5.106, json!([93, 105, 8]), true),
        (5.106, Value::Null, true),
    ] {
        let db = database();
        let (mut sup, mut s) = fixture(&db);
        pending_retreat(&db, "home");
        let mut pending = get::<Value>(&db, "pending", "home").unwrap().unwrap();
        pending["retreat_from"] = origin;
        put(&db, "pending", "home", &pending).unwrap();
        let mut metrics = arrival_metrics();
        metrics["elapsed_seconds"] = json!(elapsed);
        receipt(&sup, "home", "completed", "temple_reached", metrics);
        sup.at += 2.701;
        s["bot"]["state"] = json!("IDLE");
        s["bot"]["objective_running"] = json!(false);
        s["bot"]["position"] = json!([93, 105, 7]);
        s["nearby"] = json!([]);
        sup.observe(&s).unwrap();
        assert_eq!(offered(&sup.offers(&s, false).unwrap(), "retreat"), allowed);
        assert!(offered(&sup.offers(&s, true).unwrap(), "retreat"));
        s["bot"]["health"] = json!(79);
        assert!(offered(&sup.offers(&s, false).unwrap(), "retreat"));
    }
}

#[test]
fn retreat_guard_needs_a_correlated_protected_arrival() {
    for (status, reason, field, value) in [
        ("accepted", "temple_reached", "retreat_arrived", json!(1)),
        ("failed", "objective_timeout", "retreat_arrived", json!(1)),
        ("completed", "party_rejoined", "retreat_arrived", json!(1)),
        ("completed", "temple_reached", "retreat_arrived", json!(0)),
        ("completed", "temple_reached", "retreat_protected", json!(0)),
        ("completed", "temple_reached", "temple_y", Value::Null),
        ("completed", "temple_reached", "temple_x", json!(100.5)),
        ("completed", "temple_reached", "retreat_z", json!(8)),
        ("completed", "temple_reached", "retreat_y", json!(104)),
    ] {
        let db = database();
        let (sup, mut s) = fixture(&db);
        pending_retreat(&db, "home");
        let mut m = json!({"retreat_arrived":1,"retreat_protected":1,
            "retreat_x":100,"retreat_y":100,"retreat_z":7,
            "temple_x":100,"temple_y":100,"temple_z":7});
        m[field] = value;
        receipt(&sup, "home", status, reason, m);
        s["bot"]["state"] = json!("IDLE");
        s["bot"]["objective_running"] = json!(false);
        s["nearby"] = json!([]);
        assert!(
            offered(&sup.offers(&s, false).unwrap(), "retreat"),
            "{status} {reason} {field}"
        );
    }
}

fn return_pair(
    db: &Connection,
    next: u64,
    temple: i32,
    gap: f64,
    duration: f64,
) -> (Supervisor<'_>, Value) {
    let (mut sup, mut s) = fixture(db);
    s["party"] = Value::Null;
    s["bot"]["state"] = json!("IDLE");
    s["bot"]["objective"] = json!("follow");
    s["bot"]["objective_running"] = json!(false);
    s["bot"]["position"] = json!([93, 105, 7]);
    s["bot"]["health"] = json!(100);
    s["nearby"] = json!([]);
    for (generation, action, x) in [(2, "first", 100), (next, "repeat", temple)] {
        s["objective_generation"] = json!(generation);
        sup.observe(&s).unwrap();
        episode(db, action, "retreat");
        put(
            db,
            "pending",
            action,
            &json!({"intent":{"action_id":action,"world":"A",
            "bot_id":7,"candidate_id":"retreat","objective_generation":generation-1}}),
        )
        .unwrap();
        let mut metrics = arrival_metrics();
        metrics["elapsed_seconds"] = json!(if generation == 2 { 5.105 } else { duration });
        metrics["temple_x"] = json!(x);
        metrics["retreat_x"] = json!(x);
        receipt(&sup, action, "completed", "temple_reached", metrics);
        if generation == 2 {
            sup.at += 3.;
            assert!(offered(&sup.offers(&s, false).unwrap(), "retreat"));
            sup.at += gap - 3.;
        }
    }
    sup.at += 3.;
    (sup, s)
}

#[test]
fn repeated_arrival_requires_same_temple_adjacent_generation_and_quick_trip() {
    for (next, temple, gap, duration, allowed) in [
        (3, 100, 10., 6., false),
        (4, 100, 10., 6., true),
        (3, 101, 10., 6., true),
        (3, 100, 10.001, 6., true),
        (3, 100, 10., 6.001, true),
        (3, 100, 10., 0., true),
    ] {
        let db = database();
        let (sup, s) = return_pair(&db, next, temple, gap, duration);
        assert_eq!(
            offered(&sup.offers(&s, false).unwrap(), "retreat"),
            allowed,
            "generation {next}, temple {temple}, gap {gap}, duration {duration}"
        );
    }
}

#[test]
fn rapid_return_breaks_the_idle_loop_beyond_the_stairs() {
    let db = database();
    let (mut sup, mut s) = return_pair(&db, 3, 100, 8.105, 5.105);

    for x in [93, 92, 88, 80] {
        s["bot"]["position"] = json!([x, 105, 7]);
        let offers = sup.offers(&s, false).unwrap();
        assert!(!offered(&offers, "retreat"), "loop at x={x}");
        assert!(offered(&offers, "hunt:1") && offered(&offers, "resupply"));
    }
    assert!(offered(&sup.offers(&s, true).unwrap(), "retreat"));
    for (pointer, value) in [
        ("/bot/health", json!(78)),
        ("/bot/state", json!("COMBAT")),
        ("/nearby", json!([{"id":11}])),
        ("/bot/objective_running", json!(true)),
        ("/bot/position", json!([93, 105, 8])),
        ("/objective_generation", json!(4)),
        ("/world", json!("other")),
        ("/party", json!({"leader_id":9})),
    ] {
        let mut changed = s.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert!(
            offered(&sup.offers(&changed, false).unwrap(), "retreat"),
            "{pointer}"
        );
    }
    sup.at += 42.;
    assert!(offered(&sup.offers(&s, false).unwrap(), "retreat"));
}

#[test]
fn thais_idle_walk_after_a_long_return_is_not_an_emergency() {
    let db = database();
    let (mut sup, mut s) = fixture(&db);
    s["bot"]["town_id"] = json!(8);
    s["bot"]["objective"] = json!("retreat");
    s["bot"]["state"] = json!("IDLE");
    s["nearby"] = json!([]);
    s["actions"] = json!([{"id":"continue","action":"continue"},{"id":"hold","action":"hold"},{"id":"retreat","action":"retreat"}]);
    sup.observe(&s).unwrap();
    pending_retreat(&db, "thais");
    receipt(
        &sup,
        "thais",
        "completed",
        "temple_reached",
        json!({
            "elapsed_seconds":13.512, "retreat_arrived":1, "retreat_protected":1,
            "retreat_x":32367,"retreat_y":32238,"retreat_z":7,
            "temple_x":32369,"temple_y":32241,"temple_z":7
        }),
    );
    s["bot"]["objective_running"] = json!(false);
    s["bot"]["objective"] = json!("follow");
    for (delay, state, position) in [
        (43.553, "IDLE", [32354, 32235, 6]),
        (75., "DWELLING", [32348, 32238, 7]),
        (300., "IDLE", [32309, 32241, 8]),
    ] {
        sup.at = 10_000. + delay;
        s["bot"]["state"] = json!(state);
        s["bot"]["position"] = json!(position);
        sup.observe(&s).unwrap();
        let auto = sup.offers(&s, false).unwrap();
        assert!(!offered(&auto, "retreat"), "idle recall at {delay}s");
        assert!(offered(&auto, "continue"));
        assert!(offered(&sup.view().unwrap()["bots"][0], "retreat"));
        assert!(request(sup.command(7, "retreat", &Value::Null).unwrap()).retry_retreat);
    }
    for (ptr, value) in [
        ("/bot/health", json!(79)),
        ("/bot/potions", json!(19)),
        ("/nearby", json!([{"id":9}])),
        ("/bot/state", json!("COMBAT")),
        ("/bot/objective_running", json!(true)),
        ("/bot/objective", json!("hunt")),
        ("/party", json!({"leader_id":4})),
        ("/bot/town_id", json!(9)),
        ("/bot/town_id", Value::Null),
        ("/world", json!("other")),
        ("/objective_generation", json!(3)),
        ("/bot/position", json!([32308, 32241, 7])),
        ("/bot/position", json!([32369, 32241, 10])),
    ] {
        let mut changed = s.clone();
        changed["party"] = Value::Null;
        *changed.pointer_mut(ptr).unwrap() = value;
        assert!(
            offered(&sup.offers(&changed, false).unwrap(), "retreat"),
            "{ptr}"
        );
    }
    s["actions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"action":"target","id":"target:9"}));
    assert!(offered(&sup.offers(&s, false).unwrap(), "retreat"));
}
