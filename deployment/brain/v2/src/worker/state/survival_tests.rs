use super::tests::fixture;
use super::*;

fn hunt() -> Value {
    json!({
        "version":1, "type":"observation", "world":"local","mode":"active",
        "autonomous":true,"party":null,"lease":"solo","sequence":1,"objective_generation":1,
        "captured_ms":1000,"messages":[],
        "nearby":[{"id":10,"position":[100,101,7]},{"id":11,"position":[104,100,7]}],
        "bot":{"id":7,"name":"Test","level":161,"vocation":4,"state":"IDLE",
            "position":[100,100,7],"health":30,"mana":70,"xp":100,"potions":40,
            "alive":true,"objective":"hunt","objective_running":true,"objective_defeats":0},
        "actions":[{"id":"continue","action":"continue","description":"wait","ttl_ms":1500},
                   {"id":"retreat","action":"retreat","description":"home","ttl_ms":1500}]
    })
}

#[test]
fn survival_preempts_pending_decision_once_despite_unchanged_offers() -> Result<()> {
    let root = tempfile::tempdir()?;
    let mut w = fixture(root.path())?;
    let peer = UnixDatagram::bind(&w.endpoint.peer)?;
    peer.set_nonblocking(true)?;
    let mut o = hunt();
    let mut buf = [0; MAX_PACKET];
    for seq in 1..=5 {
        o["sequence"] = json!(seq);
        o["captured_ms"] = json!(1000 + (seq - 1) * 600);
        w.observe(o.clone())?;
        if seq == 4 {
            let n = peer.recv(&mut buf)?;
            let intent: Value = serde_json::from_slice(&buf[..n])?;
            assert_eq!(intent["candidate_id"], "retreat");
            assert_eq!(intent["observation_sequence"], 4);
            assert!(intent.get("reason").is_none());
            assert!(!w.tasks.contains_key(&(7, "decision")));
        } else {
            assert_eq!(
                peer.recv(&mut buf).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }
    Ok(())
}

#[test]
fn survival_recovery_and_context_changes_clear_the_clock() -> Result<()> {
    for (path, value) in [
        ("/bot/health", json!(40)),
        ("/bot/alive", json!(false)),
        ("/bot/objective", json!("travel")),
        ("/bot/objective_running", json!(false)),
        ("/nearby", json!([])),
        ("/lease", json!("different")),
        ("/objective_generation", json!(2)),
        ("/bot/position/2", json!(6)),
        ("/party", json!({"leader_id":8})),
        ("/autonomous", json!(false)),
    ] {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        for seq in 1..=5 {
            let mut o = hunt();
            o["sequence"] = json!(seq);
            o["captured_ms"] = json!(1000 + 600 * (seq - 1));
            if seq == 3 {
                *o.pointer_mut(path).unwrap() = value.clone();
            }
            w.observe(o)?;
        }
        assert!(records(&w.db, "pending", 4)?.is_empty(), "{path}");
    }
    Ok(())
}

#[test]
fn survival_respects_operator_and_missing_offer() -> Result<()> {
    for field in ["automatic", "paused", "actions", "awake"] {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        let mut o = hunt();
        o["bot"]["mana"] = json!(0);
        match field {
            "actions" => o["actions"].as_array_mut().unwrap().truncate(1),
            "awake" => {
                w.roster.clear();
                w.cfg["awake_autonomy"] = json!(true);
                w.cfg["max_awake_bots"] = json!(1);
            }
            _ => put(
                &w.db,
                "supervision",
                "7",
                &json!({"automatic":field!="automatic","paused":field=="paused","phase":"idle"}),
            )?,
        }
        w.observe(o)?;
        assert!(records(&w.db, "pending", 4)?.is_empty(), "{field}");
    }
    Ok(())
}

// Synthetic observations exercise admission at the seven ramp approaches.
// Landing, damage and healing in a real game require a separate pilot.
#[test]
fn survival_seven_origins_and_four_profiles() -> Result<()> {
    for (x, y) in [
        (33072, 32170),
        (33072, 32171),
        (33072, 32172),
        (33073, 32170),
        (33073, 32171),
        (33073, 32172),
        (33073, 32173),
    ] {
        for (profile, health, mana, expected) in [
            ("normal", [30, 30, 30, 68, 93], 70, None),
            ("limited", [30, 32, 32, 32, 32], 70, Some(4)),
            ("depleted", [30, 30, 30, 30, 30], 0, Some(1)),
            ("loss", [30, 21, 18, 18, 18], 70, Some(2)),
        ] {
            let root = tempfile::tempdir()?;
            let mut w = fixture(root.path())?;
            let peer = UnixDatagram::bind(&w.endpoint.peer)?;
            peer.set_nonblocking(true)?;
            let mut o = hunt();
            o["bot"]["position"] = json!([x, y, 4]);
            o["bot"]["mana"] = json!(mana);
            o["nearby"] = json!([{"id":10,"position":[33073,32169,4]},
                               {"id":11,"position":[33074,32170,4]}]);
            let mut sent = None;
            for (i, hp) in health.into_iter().enumerate() {
                o["bot"]["health"] = json!(hp);
                o["sequence"] = json!(i + 1);
                o["captured_ms"] = json!(1000 + i * 600);
                w.observe(o.clone())?;
                let mut buf = [0; MAX_PACKET];
                if let Ok(n) = peer.recv(&mut buf) {
                    let intent: Value = serde_json::from_slice(&buf[..n])?;
                    assert_eq!(intent["candidate_id"], "retreat");
                    sent = Some(i + 1);
                    break;
                }
            }
            assert_eq!(sent, expected, "{profile} ({x},{y})");
        }
    }
    Ok(())
}

#[test]
fn survival_reserve_only_preempts_exposed_autonomous_hunts() -> Result<()> {
    for (hp, stock, expected) in [
        (56, 0, false),
        (55, 0, true),
        (55, 40, false),
        (45, 40, false),
        (30, 0, true),
    ] {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        let peer = UnixDatagram::bind(&w.endpoint.peer)?;
        peer.set_nonblocking(true)?;
        let mut o = hunt();
        o["bot"]["health"] = json!(hp);
        o["bot"]["potions"] = json!(stock);
        w.observe(o)?;
        let mut buf = [0; MAX_PACKET];
        match peer.recv(&mut buf) {
            Ok(n) => {
                assert!(expected);
                assert_eq!(
                    serde_json::from_slice::<Value>(&buf[..n])?["candidate_id"],
                    "retreat"
                );
            }
            Err(e) => {
                assert!(!expected);
                assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock);
            }
        }
    }
    Ok(())
}

#[test]
fn survival_exits_before_the_last_potion_even_at_full_health() -> Result<()> {
    for (mana, stock, expected) in [
        (10, 1, true),
        (0, 0, true),
        (11, 0, false),
        (9, 2, false),
        (70, 0, false),
    ] {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        let peer = UnixDatagram::bind(&w.endpoint.peer)?;
        peer.set_nonblocking(true)?;
        let mut o = hunt();
        o["nearby"].as_array_mut().unwrap().truncate(1);
        o["bot"]["health"] = json!(100);
        o["bot"]["mana"] = json!(mana);
        o["bot"]["potions"] = json!(stock);
        let mut buf = [0; MAX_PACKET];
        for seq in 1..=2 {
            o["sequence"] = json!(seq);
            o["captured_ms"] = json!(1000 + seq * 200);
            w.observe(o.clone())?;
            if expected && seq == 1 {
                let n = peer.recv(&mut buf)?;
                let intent: Value = serde_json::from_slice(&buf[..n])?;
                assert_eq!(intent["candidate_id"], "retreat");
                assert_eq!(intent["observation_sequence"], 1);
            } else {
                assert_eq!(
                    peer.recv(&mut buf).unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
            }
        }
    }
    Ok(())
}
