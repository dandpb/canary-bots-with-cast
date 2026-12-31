use super::tests::fixture;
use super::*;

fn issavi() -> Value {
    json!({
        "version":1, "type":"observation", "world":"local","mode":"active",
        "autonomous":true,"party":null,"lease":"solo","sequence":1,"objective_generation":1,
        "captured_ms":1000,"nearby":[],"messages":[],
        "bot":{"id":7,"name":"Test","level":168,"vocation":4,"state":"IDLE","town_id":22,
            "position":[33921,31477,5],"health":100,"mana":70,"xp":76484081,"potions":40,
            "alive":true,"objective":"follow","objective_running":false,"objective_defeats":0},
        "actions":[{"id":"continue","action":"continue","description":"wait","ttl_ms":1500},
                   {"id":"hold","action":"hold","description":"hold","ttl_ms":1500},
                   {"id":"retreat","action":"retreat","description":"home","ttl_ms":1500},
                   {"id":"travel:12","action":"travel","description":"Farmine","ttl_ms":5000},
                   {"id":"travel:17","action":"travel","description":"Yalahar","ttl_ms":5000}]
    })
}

fn receive(peer: &UnixDatagram) -> Result<Value> {
    let mut buf = [0; MAX_PACKET];
    let n = peer.recv(&mut buf)?;
    Ok(serde_json::from_slice(&buf[..n])?)
}

#[test]
fn travel_reports_capability_and_learns_only_from_an_available_destination() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut w = fixture(root.path())?;
    w.cfg["brain_policy"] = "combined".into();
    let peer = UnixDatagram::bind(&w.endpoint.peer)?;
    peer.set_nonblocking(true)?;
    w.heartbeat();
    let heartbeat = receive(&peer)?;
    assert_eq!(heartbeat["travel_v1"], true);
    let key = "7:travel-v1:3:4:22";
    put(
        &w.db,
        "policy",
        key,
        &json!({"version":"bandit-v1","actions":{
            "travel:12":{"count":3,"mean":0.2,"updated":1.0},
            "travel:17":{"count":3,"mean":0.8,"updated":1.0}
        }}),
    )?;
    w.cfg["exploration"] = 0.into();
    w.packet(issavi())?;
    assert!(w.tasks.is_empty());
    let intent = receive(&peer)?;
    assert_eq!(intent["candidate_id"], "travel:17");
    let id = text(&intent["action_id"]);
    let ep = get::<Value>(&w.db, "episode", id)?.unwrap();
    assert_eq!(ep["context"], "travel-v1:3:4:22");
    assert_eq!(
        ep["selection"]["offered"],
        json!(["travel:12", "travel:17"])
    );
    assert_eq!(ep["selection"]["probability"], 1.);
    let receipt = json!({"type":"outcome","world":"local","action_id":id,"bot_id":7,"status":"completed",
        "reason":"hunt_available","metrics":{"travel_origin":22,"travel_destination":17,
        "hunt_options":2,"progress":1,"elapsed_seconds":45,"danger":0}});
    w.packet(receipt.clone())?;
    w.packet(receipt)?;
    let p = get::<Value>(&w.db, "policy", key)?.unwrap();
    assert_eq!(p["actions"]["travel:17"]["count"], 4);
    assert_eq!(p["actions"]["travel:12"]["count"], 3);
    assert!(
        get::<Value>(&w.db, "episode", id)?.unwrap()["reward"]
            .as_f64()
            .unwrap()
            > 0.5
    );
    assert!(get::<Value>(&w.db, "recent", "7")?.is_none());
    Ok(())
}

#[test]
fn travel_cancellation_cannot_teach_and_failure_blocks_retry() -> Result<()> {
    for status in ["failed", "cancelled", "expired", "rejected"] {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        let peer = UnixDatagram::bind(&w.endpoint.peer)?;
        peer.set_nonblocking(true)?;
        let o = issavi();
        w.packet(o.clone())?;
        let intent = receive(&peer)?;
        let candidate = text(&intent["candidate_id"]);
        let target = candidate.strip_prefix("travel:").unwrap().parse::<u32>()?;
        w.packet(json!({"type":"outcome","world":"local","action_id":intent["action_id"],"bot_id":7,
            "status":status,"reason":"travel_failed","metrics":{"travel_origin":22,"travel_destination":target,
            "hunt_options":0,"progress":0,"elapsed_seconds":80}}))?;
        let policy = get::<Value>(&w.db, "policy", "7:travel-v1:3:4:22")?;
        assert_eq!(policy.is_some(), status == "failed");
        let available = w.supervisor().offers(&o, false)?;
        assert_eq!(offered(&available, candidate), status != "failed");
    }
    Ok(())
}

#[test]
fn travel_admission_prioritizes_explicit_work_health_and_local_hunts() -> Result<()> {
    let root = tempfile::tempdir()?;
    let w = fixture(root.path())?;
    let sup = w.supervisor();
    let base = issavi();
    assert!(offered(&sup.offers(&base, false)?, "travel:12"));
    for (key, value) in [
        ("health", json!(79)),
        ("potions", json!(9)),
        ("objective_running", json!(true)),
        ("objective", json!("hold")),
        ("state", json!("TRAVELING")),
        ("alive", json!(false)),
    ] {
        let mut o = base.clone();
        o["bot"][key] = value;
        assert!(!offered(&sup.offers(&o, false)?, "travel:12"), "{key}");
    }
    let mut threat = base.clone();
    threat["nearby"] = json!([{"id":9}]);
    assert!(!offered(&sup.offers(&threat, false)?, "travel:12"));
    let mut party = base.clone();
    party["party"] = json!({"leader_id":1});
    assert!(!offered(&w.automatic(party, false), "travel:12"));
    assert!(!offered(&w.automatic(base.clone(), true), "travel:12"));
    let mut local = base.clone();
    local["actions"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"hunt:80","action":"hunt","description":"hunt","ttl_ms":1000}));
    let choices = w.automatic(sup.offers(&local, false)?, false);
    assert!(offered(&choices, "hunt:80") && !offered(&choices, "travel:12"));
    let mut running = local.clone();
    running["bot"]["objective"] = "travel".into();
    running["bot"]["objective_running"] = true.into();
    assert!(w.automatic(sup.offers(&running, false)?, false).is_null());
    put(
        &w.db,
        "supervision",
        "7",
        &json!({"paused":true,"phase":"paused"}),
    )?;
    assert!(!offered(&sup.offers(&base, false)?, "travel:12"));
    put(
        &w.db,
        "supervision",
        "7",
        &json!({"avoided":{"hunt:80":{"until":wall()+60.}}}),
    )?;
    assert!(!offered(&sup.offers(&local, false)?, "travel:12"));
    Ok(())
}

#[test]
fn travel_legacy_observations_and_malformed_destinations() -> Result<()> {
    let mut old = issavi();
    old["actions"].as_array_mut().unwrap().truncate(3);
    old["bot"].as_object_mut().unwrap().remove("town_id");
    let legacy: Observation = serde_json::from_value(old.clone())?;
    assert!(legacy.valid());
    assert_eq!(serde_json::to_value(legacy)?, old);
    for id in [
        "travel:0",
        "travel:01",
        "travel:22",
        "travel:-1",
        "travel:4294967296",
        "hunt:3",
    ] {
        let mut bad = issavi();
        bad["actions"][3]["id"] = json!(id);
        assert!(!serde_json::from_value::<Observation>(bad)?.valid(), "{id}");
    }
    let mut bad = issavi();
    bad["actions"][3]["action"] = "hunt".into();
    assert!(!serde_json::from_value::<Observation>(bad)?.valid());
    Ok(())
}

#[test]
fn travel_replay_keeps_the_origin_and_learns_failure_once() -> Result<()> {
    let mut s = session::Session::memory()?;
    let mut o = issavi();
    o["mode"] = "shadow".into();
    let mut event =
        json!({"event":"observe","at":1000.,"observation":o,"draw":{"pick":0.1,"explore":0.9}});
    let decision = s.process(&serde_json::to_vec(&event)?)?;
    assert_eq!(decision["context"], "travel-v1:3:4:22");
    assert_eq!(decision["intent"]["candidate_id"], "travel:12");
    let receipt = serde_json::to_vec(&json!({"event":"receipt","at":1005.,"outcome":{
        "type":"outcome","action_id":decision["intent"]["action_id"],"bot_id":7,"world":"local",
        "status":"failed","reason":"travel_route_unavailable","metrics":{"travel_origin":22,"travel_destination":12}}}))?;
    assert_eq!(s.process(&receipt)?["reward"], 0.);
    assert_eq!(s.process(&receipt)?["reason"], "ignored");
    event["at"] = 1006.into();
    event["observation"]["sequence"] = 2.into();
    event["observation"]["captured_ms"] = 7000.into();
    assert_eq!(
        s.process(&serde_json::to_vec(&event)?)?["intent"]["candidate_id"],
        "travel:17"
    );
    Ok(())
}

fn farmine() -> Value {
    let mut o = issavi();
    o["sequence"] = 3.into();
    o["objective_generation"] = 2.into();
    o["lease"] = "arrived".into();
    o["bot"]["town_id"] = 12.into();
    o["bot"]["position"] = json!([33023, 31521, 11]);
    o["actions"][3] = json!({"id":"hunt:1223","action":"hunt","description":"Golem","ttl_ms":1500});
    o["actions"][4] =
        json!({"id":"hunt:2090","action":"hunt","description":"Gozzlers","ttl_ms":1500});
    o
}

fn sail_to_farmine(w: &mut Worker, peer: &UnixDatagram) -> Result<Value> {
    let mut start = issavi();
    start["actions"].as_array_mut().unwrap().pop();
    w.packet(start.clone())?;
    let intent = receive(peer)?;
    assert_eq!(intent["candidate_id"], "travel:12");
    let mut receipt = json!({"type":"outcome","world":"local","action_id":intent["action_id"],"bot_id":7,
        "status":"accepted","reason":"objective_started","metrics":{}});
    w.packet(receipt.clone())?;
    start["sequence"] = 2.into();
    start["objective_generation"] = 2.into();
    start["lease"] = "arrived".into();
    start["bot"]["objective_running"] = true.into();
    start["bot"]["objective"] = "travel".into();
    start["bot"]["state"] = "TRAVELING".into();
    start["actions"].as_array_mut().unwrap().truncate(3);
    w.live.get_mut(&7).unwrap().decision.as_mut().unwrap().1 -= 1.;
    w.packet(start)?;
    receipt["status"] = "completed".into();
    receipt["reason"] = "hunt_available".into();
    receipt["metrics"] = json!({"travel_origin":22,"travel_destination":12,
        "hunt_options":2,"progress":1,"elapsed_seconds":45,"danger":0});
    w.packet(receipt.clone())?;
    Ok(receipt)
}

#[test]
fn travel_arrival_chooses_one_hunt_locally_despite_fake_continue() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut w = fixture(root.path())?;
    let peer = UnixDatagram::bind(&w.endpoint.peer)?;
    peer.set_nonblocking(true)?;
    let receipt = sail_to_farmine(&mut w, &peer)?;
    w.live.get_mut(&7).unwrap().decision.as_mut().unwrap().1 -= 1.;
    let o = farmine();
    w.packet(o.clone())?;
    assert!(
        w.tasks.is_empty(),
        "shouldn't need a provider after confirmed arrival"
    );
    let hunt = receive(&peer)?;
    assert!(matches!(
        text(&hunt["candidate_id"]),
        "hunt:1223" | "hunt:2090"
    ));
    let ep = get::<Value>(&w.db, "episode", text(&hunt["action_id"]))?.unwrap();
    assert_eq!(
        ep["selection"]["offered"],
        json!(["hunt:1223", "hunt:2090"])
    );
    assert_eq!(ep["context"], "v1:3:4:1:11:257:246");
    w.packet(receipt)?;
    w.packet(o)?;
    assert!(peer.recv(&mut [0; MAX_PACKET]).is_err());
    Ok(())
}

#[test]
fn travel_arrival_requires_matching_safe_context_and_expires() {
    let mut arrival = Arrival {
        world: "local".into(),
        town: 12,
        generation: 2,
        expires: mono() + 5.,
    };
    assert!(arrival.ready(&farmine()));
    for (path, value) in [
        ("/world", json!("another")),
        ("/objective_generation", json!(3)),
        ("/bot/town_id", json!(17)),
        ("/bot/health", json!(79)),
        ("/bot/potions", json!(9)),
        ("/bot/state", json!("TRAVELING")),
        ("/bot/objective_running", json!(true)),
        ("/bot/objective", json!("hold")),
        ("/messages", json!([{"id":"wait"}])),
        ("/nearby", json!([{"id":1}])),
        ("/party", json!({"leader_id":1})),
        ("/actions", json!([])),
    ] {
        let mut o = farmine();
        *o.pointer_mut(path).unwrap() = value;
        assert!(!arrival.ready(&o), "{path}");
    }
    arrival.expires = mono();
    assert!(!arrival.ready(&farmine()));
}

#[test]
fn travel_arrival_respects_veto_and_an_operator_pause() -> Result<()> {
    for paused in [true, false] {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        let peer = UnixDatagram::bind(&w.endpoint.peer)?;
        peer.set_nonblocking(true)?;
        sail_to_farmine(&mut w, &peer)?;
        put(
            &w.db,
            "supervision",
            "7",
            &json!({
               "paused":paused,"phase":if paused {"paused"} else {"idle"},
               "next_hold":wall()+100., "avoided":{"hunt:1223":{"until":wall()+300.}}
            }),
        )?;
        w.packet(farmine())?;
        assert!(w.live[&7].arrival.is_none());
        if paused {
            assert!(peer.recv(&mut [0; MAX_PACKET]).is_err());
        } else {
            let hunt = receive(&peer)?;
            assert_eq!(hunt["candidate_id"], "hunt:2090");
            let ep = get::<Value>(&w.db, "episode", text(&hunt["action_id"]))?.unwrap();
            assert_eq!(ep["selection"]["offered"], json!(["hunt:2090"]));
        }
        assert!(w.tasks.is_empty());
    }
    Ok(())
}

#[test]
fn travel_arrival_respects_a_higher_operator_stock_minimum() -> Result<()> {
    for forbid_buy in [false, true] {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        w.cfg["brain_policy"] = "combined".into();
        let peer = UnixDatagram::bind(&w.endpoint.peer)?;
        peer.set_nonblocking(true)?;
        sail_to_farmine(&mut w, &peer)?;
        let advice = if forbid_buy {
            "Para todas as caças são necessárias 25 poções. Não compre poções."
        } else {
            "Para todas as caças são necessárias 25 poções."
        };
        put(
            &w.db,
            "guidance",
            "stock",
            &json!({"bot":7,"text":advice,"at":wall()}),
        )?;
        let mut o = farmine();
        o["bot"]["potions"] = 22.into();
        o["actions"][3]["description"] = concat!(
            "Guide a prudent party hunt: Stone Golem Farmine ",
            "(lvl 50-200, dist 6, same floor, targets: Stone Golem)"
        )
        .into();
        o["actions"][4]["description"] = concat!(
            "Guide a prudent party hunt: Farmine Gozzlers ",
            "(lvl 150-200, dist 6, same floor, targets: Gozzler)"
        )
        .into();
        o["actions"].as_array_mut().unwrap().push(
            json!({"id":"resupply","action":"resupply","description":"restock","ttl_ms":5000}),
        );
        let memory = json!({"operator_advice":w.supervisor().advice(7)?});
        assert_eq!(
            combined::allowed_actions(&o, &memory),
            HashSet::from([if forbid_buy { "continue" } else { "resupply" }.to_owned()])
        );
        w.packet(o)?;
        assert!(w.tasks.is_empty());
        if forbid_buy {
            assert_eq!(
                peer.recv(&mut [0; MAX_PACKET]).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        } else {
            let intent = receive(&peer)?;
            assert_eq!(intent["candidate_id"], "resupply");
        }
    }
    Ok(())
}
