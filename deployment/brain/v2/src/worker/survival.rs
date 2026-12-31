//! Local safety preemption for solo hunts. Use the game clock, never provider latency.
use super::*;
use state::Proposal;

#[derive(Default)]
pub(super) struct Pressure {
    since: u64,
    last: u64,
    peak: u64,
    peak_at: u64,
    sent: Option<u64>,
}

fn danger(o: &Value) -> Option<usize> {
    let b = &o["bot"];
    if o["autonomous"] != true
        || !o["party"].is_null()
        || b["alive"] != true
        || b["objective"] != "hunt"
        || b["objective_running"] != true
        || !(1..40).contains(&b["health"].as_u64()?)
        || !list(&o["messages"]).is_empty()
        || !list(&o["actions"])
            .iter()
            .any(|a| a["id"] == "retreat" && a["action"] == "retreat")
    {
        return None;
    }
    let p = &b["position"];
    let count = list(&o["nearby"])
        .iter()
        .filter(|enemy| {
            let q = &enemy["position"];
            p[2] == q[2]
                && (0..2).all(|i: usize| {
                    p[i].as_i64()
                        .zip(q[i].as_i64())
                        .is_some_and(|(a, b)| a.abs_diff(b) <= 4)
                })
        })
        .count();
    (count > 0).then_some(count)
}

impl Pressure {
    fn update(&mut self, o: &Value, enemies: usize) -> Option<&'static str> {
        let now = number(&o["captured_ms"]);
        let b = &o["bot"];
        let hp = number(&b["health"]);
        if self.peak == 0 || now.saturating_sub(self.last) > 1000 {
            *self = Self {
                since: now,
                peak: hp,
                peak_at: now,
                ..Self::default()
            };
        }
        self.last = now;
        if self.sent.is_some_and(|t| now.saturating_sub(t) < 1500) {
            return Some("pending");
        }
        // Compare only low-health samples. A single hit from full HP permits one heal cycle.
        if hp >= self.peak || now.saturating_sub(self.peak_at) > 1200 {
            self.peak = hp;
            self.peak_at = now;
        }
        let exhausted = b["potions"].as_u64() == Some(0);
        let low_mana = b["mana"].as_u64().is_some_and(|m| m <= 5);
        if hp <= 15 {
            return Some("critical");
        }
        if low_mana && (exhausted || (hp <= 30 && enemies >= 2)) {
            return Some("mana");
        }
        if self.peak - hp >= if enemies >= 2 { 8 } else { 12 } {
            return Some("damage");
        }
        let grace = if exhausted || low_mana {
            1000
        } else if enemies >= 2 {
            1800
        } else {
            2400
        };
        (now.saturating_sub(self.since) >= grace).then_some("sustained")
    }
}

impl Worker {
    pub(super) fn survival(&mut self, o: &Value, awake: bool) -> Result<bool> {
        let b = bot(o);
        let threats = danger(o).filter(|_| !awake);
        let allowed = threats.is_some()
            && self.supervisor().state(b)?["automatic"] != false
            && !["operator", "dialogue", "replan"]
                .iter()
                .any(|kind| self.tasks.contains_key(&(b, *kind)));
        let pressure = &mut self.live.get_mut(&b).ok_or("missing live bot")?.pressure;
        let Some(enemies) = threats.filter(|_| allowed) else {
            *pressure = Pressure::default();
            return Ok(false);
        };
        let Some(reason) = pressure.update(o, enemies) else {
            return Ok(false);
        };
        if reason == "pending" {
            return Ok(true);
        }
        let key = id();
        self.emit(
            b,
            "decision",
            json!({"decision_id":key,"phase":"selected","source":"survival",
                "selected":"retreat","reason":reason}),
            None,
        );
        let result = self.apply(Proposal {
            snapshot: o,
            decision_id: Some(&key),
            candidate: "retreat",
            source: "survival",
            selection: Value::Null,
            tool: Value::Null,
            operator: None,
            awake: Some(false),
        })?;
        if result["action_id"].is_string() {
            // Dropping the ticket invalidates replies from before the emergency.
            self.tasks.remove(&(b, "decision"));
            self.live
                .get_mut(&b)
                .ok_or("missing live bot")?
                .pressure
                .sent = Some(number(&o["captured_ms"]));
            eprintln!(
                "survival retreat bot={b} reason={reason} hp={} mana={} enemies={enemies} status={}",
                o["bot"]["health"], o["bot"]["mana"], result["status"]
            );
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn survival_risk_boundaries() {
        let mut o = json!({"bot":{"health":30,"mana":6,"potions":1},"captured_ms":1000});
        let mut state = Pressure::default();
        assert_eq!(state.update(&o, 2), None);
        o["captured_ms"] = json!(1600);
        o["bot"]["health"] = json!(22);
        assert_eq!(state.update(&o, 1), None);
        assert_eq!(state.update(&o, 2), Some("damage"));
        o["captured_ms"] = json!(2900);
        assert_eq!(state.update(&o, 2), None);
        o["bot"]["mana"] = json!(5);
        assert_eq!(state.update(&o, 2), Some("mana"));
        assert_eq!(state.update(&o, 1), None);
        o["bot"]["potions"] = json!(0);
        assert_eq!(state.update(&o, 1), Some("mana"));
        o["bot"]["mana"] = json!(80);
        o["captured_ms"] = json!(3900);
        assert_eq!(state.update(&o, 1), Some("sustained"));
        o["bot"]["health"] = json!(15);
        assert_eq!(state.update(&o, 1), Some("critical"));
    }
}
