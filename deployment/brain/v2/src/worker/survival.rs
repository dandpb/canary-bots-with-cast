//! Local safety preemption for solo hunts. Use the game clock, never provider latency.
use super::*;
use state::Proposal;

#[derive(Default)]
pub(super) struct Pressure {
    observed: bool,
    since: u64,
    last: u64,
    previous: u64,
    low_peak: u64,
    low_peak_at: u64,
    peak: u64,
    peak_at: u64,
    sent: Option<u64>,
}

// Health is an integer percentage. Treat the next second as exposed:
// neither current spell cooldowns nor a guaranteed heal are on the wire.
fn reserve(enemies: usize, scarce: bool) -> u64 {
    40 + if enemies >= 2 { 5 } else { 0 } + if scarce { 10 } else { 0 }
}

fn forecast(peak: u64, hp: u64, elapsed: u64) -> Option<u64> {
    let loss = peak.checked_sub(hp)?;
    // Ignore quantization noise and duplicate or stale publications.
    if loss < 3 || !(100..=1000).contains(&elapsed) {
        return None;
    }
    Some(hp.saturating_sub(loss * 1000 / elapsed))
}

fn danger(o: &Value) -> Option<usize> {
    let b = &o["bot"];
    if o["autonomous"] != true
        || !o["party"].is_null()
        || b["alive"] != true
        || b["objective"] != "hunt"
        || b["objective_running"] != true
        || b["health"].as_u64()? > 100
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
        let exhausted = b["potions"].as_u64() == Some(0);
        let low_mana = b["mana"].as_u64().is_some_and(|m| m <= 5);
        let scarce = exhausted || low_mana;
        if self.observed && now <= self.last {
            return self.sent.map(|_| "pending");
        }
        if !self.observed || now - self.last > 1000 {
            *self = Self {
                observed: true,
                since: now,
                peak: hp,
                peak_at: now,
                ..Self::default()
            };
        }
        if hp >= 40 || self.previous >= 40 {
            self.since = now;
        }
        // Keep the low-health damage window independent of the wider forecast.
        if hp >= 40 {
            self.low_peak = 0;
        } else if hp >= self.low_peak || now - self.low_peak_at > 1200 {
            self.low_peak = hp;
            self.low_peak_at = now;
        }
        // A partial heal cancels the old slope, but cannot hide sustained low HP.
        if hp >= self.peak || hp > self.previous {
            self.peak = hp;
            self.peak_at = now;
        } else if now - self.peak_at > 1000 {
            // The peak expired, but the last pair can still span a valid hit.
            self.peak = self.previous;
            self.peak_at = self.last;
        }
        self.last = now;
        self.previous = hp;
        if self.sent.is_some_and(|t| now.saturating_sub(t) < 1500) {
            return Some("pending");
        }
        // Budget one spell cycle plus the next 200 ms sampling slot. Keep
        // high observations for the slope, never assume a heal will land.
        let elapsed = now - self.peak_at;
        let projected = forecast(self.peak, hp, elapsed);
        let dynamic = projected.map_or(0, |_| 10 + ((self.peak - hp) * 1200).div_ceil(elapsed));
        if hp <= 15 {
            return Some("critical");
        }
        // The last potion may restore only mana. Leave while escape is still
        // possible, even if a recent heal obscured damage in the HP samples.
        let depleted = b["potions"].as_u64().is_some_and(|n| n <= 1)
            && b["mana"].as_u64().is_some_and(|m| m <= 10);
        if depleted {
            return Some("depletion");
        }
        if hp > reserve(enemies, scarce).max(dynamic).min(75) {
            return None;
        }
        if low_mana && hp <= 30 && enemies >= 2 {
            return Some("mana");
        }
        // Do not wait for a second hit when outnumbered without a recovery resource.
        if enemies >= 2 && scarce {
            return Some("reserve");
        }
        if hp < dynamic {
            return Some("forecast");
        }
        if hp >= 40 {
            return projected.filter(|&next| next < 40).map(|_| "reserve");
        }
        if self.low_peak - hp >= if enemies >= 2 { 8 } else { 12 } {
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
    fn survival_living_below_one_percent() {
        let mut o = json!({"bot":{"alive":true,"health":0,"position":[1,2,3],
            "objective":"hunt","objective_running":true},"autonomous":true,
            "actions":[{"id":"retreat","action":"retreat"}],"captured_ms":100,
            "nearby":[{"position":[2,2,3]}]});
        let mut state = Pressure::default();
        assert_eq!(danger(&o), Some(1));
        assert_eq!(state.update(&o, 1), Some("critical"));
        assert_eq!(state.update(&o, 1), None);
        o["bot"]["alive"] = json!(false);
        assert_eq!(danger(&o), None);
        o["bot"]["alive"] = json!(true);
        o["bot"]["health"] = Value::Null;
        assert_eq!(danger(&o), None);
    }

    #[test]
    fn survival_last_potion_requires_both_readings_and_proximity() {
        let mut o = json!({"bot":{"alive":true,"health":96,"position":[1,2,3],
            "objective":"hunt","objective_running":true,"mana":8,"potions":1},"party":null,"messages":[],"autonomous":true,
            "actions":[{"id":"retreat","action":"retreat"}],"captured_ms":100,
            "nearby":[{"position":[5,2,3]}]});
        assert_eq!(danger(&o), Some(1));
        assert_eq!(Pressure::default().update(&o, 1), Some("depletion"));
        for (path, value) in [
            ("/nearby", json!([])),
            ("/nearby/0/position", json!([6, 2, 3])),
            ("/nearby/0/position", json!([1, 2, 4])),
            ("/bot/objective", json!("travel")),
            ("/bot/objective_running", json!(false)),
            ("/bot/alive", json!(false)),
            ("/actions", json!([])),
            ("/autonomous", json!(false)),
            ("/messages", json!([{}])),
            ("/party", json!({"leader":3})),
        ] {
            let mut protected = o.clone();
            *protected.pointer_mut(path).expect("fixture field") = value;
            assert_eq!(danger(&protected), None, "{path}");
        }
        for field in ["mana", "potions"] {
            let mut incomplete = o.clone();
            incomplete["bot"][field] = Value::Null;
            assert_eq!(Pressure::default().update(&incomplete, 1), None);
        }
        o["bot"]["health"] = json!(10);
        assert_eq!(Pressure::default().update(&o, 1), Some("critical"));
    }

    #[test]
    fn survival_risk_boundaries() {
        let mut o = json!({"bot":{"health":30,"mana":6,"potions":2},"captured_ms":1000});
        let mut state = Pressure::default();
        assert_eq!(state.update(&o, 2), None);
        o["captured_ms"] = json!(1600);
        o["bot"]["health"] = json!(22);
        assert_eq!(state.update(&o, 2), Some("forecast"));
        o["captured_ms"] = json!(2900);
        assert_eq!(state.update(&o, 2), None);
        o["bot"]["mana"] = json!(5);
        o["captured_ms"] = json!(3000);
        assert_eq!(state.update(&o, 1), None);
        o["captured_ms"] = json!(3100);
        assert_eq!(state.update(&o, 2), Some("mana"));
        o["bot"]["potions"] = json!(0);
        o["captured_ms"] = json!(3200);
        assert_eq!(state.update(&o, 1), Some("depletion"));
        o["bot"]["mana"] = json!(80);
        o["captured_ms"] = json!(3900);
        assert_eq!(state.update(&o, 1), Some("sustained"));
        o["bot"]["health"] = json!(15);
        o["captured_ms"] = json!(4000);
        assert_eq!(state.update(&o, 1), Some("critical"));
    }

    #[test]
    fn survival_keeps_damage_window_when_crossing_forty() {
        let mut state = Pressure::default();
        for (t, hp, expected) in [(100, 45, None), (500, 39, None), (1100, 31, Some("damage"))] {
            let o = json!({"bot":{"health":hp,"mana":90,"potions":20},"captured_ms":t});
            assert_eq!(state.update(&o, 2), expected);
        }
    }

    #[test]
    fn survival_forecast_respects_sample_time_healing_and_reserve() {
        assert_eq!(forecast(30, 26, 200), Some(6));
        assert_eq!(forecast(30, 26, 250), Some(10));
        assert_eq!(forecast(30, 29, 100), None);
        assert_eq!(forecast(30, 24, 0), None);
        assert_eq!(forecast(30, 20, 1001), None);
        assert_eq!(forecast(21, 23, 200), None);
        assert_eq!(
            [
                reserve(1, false),
                reserve(2, false),
                reserve(1, true),
                reserve(2, true)
            ],
            [40, 45, 50, 55]
        );
        let mut state = Pressure::default();
        let mut o = json!({"bot":{"health":45,"mana":90,"potions":20},"captured_ms":100});
        for (t, hp, expected) in [
            (100, 45, None),
            (300, 42, Some("reserve")),
            (400, 44, None),
            (400, 21, None),
            (250, 15, None),
            (1600, 25, None),
            (1800, 21, Some("forecast")),
        ] {
            o["captured_ms"] = json!(t);
            o["bot"]["health"] = json!(hp);
            assert_eq!(state.update(&o, 2), expected);
        }
    }

    #[test]
    fn dynamic_reserve_requires_recent_uninterrupted_loss() {
        let mut state = Pressure::default();
        for (t, hp, expected) in [
            (100, 75, None),
            (200, 74, None),
            (200, 55, None),
            (400, 60, Some("forecast")),
            (500, 64, None),
            (600, 63, None),
            (1700, 48, None),
            (1900, 40, Some("forecast")),
        ] {
            let o = json!({"bot":{"health":hp,"mana":90,"potions":20},"captured_ms":t});
            assert_eq!(state.update(&o, 1), expected, "at {t}");
        }
    }

    #[test]
    fn expired_peak_does_not_mask_a_recent_hit() {
        for end in [1101, 1200, 1300, 1301] {
            let mut state = Pressure::default();
            for (t, hp, expected) in [
                (100, 70, None),
                (900, 69, None),
                (end, 45, Some("forecast")),
            ] {
                let o = json!({"bot":{"health":hp,"mana":90,"potions":20},"captured_ms":t});
                assert_eq!(state.update(&o, 1), expected, "at {t}");
            }
        }
    }

    #[test]
    fn survival_one_more_sample_can_cross_nine() {
        let mut state = Pressure::default();
        let mut o = json!({"bot":{"health":29,"mana":90,"potions":20},"captured_ms":100});
        assert_eq!(state.update(&o, 1), None);
        o["captured_ms"] = json!(500);
        o["bot"]["health"] = json!(24);
        assert_eq!(state.update(&o, 1), Some("forecast"));
    }

    #[test]
    fn survival_observes_high_health_without_preempting() {
        let mut state = Pressure::default();
        for (t, hp, expected) in [
            (100, 100, None),
            (300, 80, None),
            (500, 60, Some("forecast")),
            (600, 64, None),
            (800, 63, None),
        ] {
            let o = json!({"bot":{"health":hp,"mana":90,"potions":20},"captured_ms":t});
            assert_eq!(state.update(&o, 1), expected);
        }
    }
}
