//! Only native receipts can change learned route guards. A guard removes
//! offers; the server remains authoritative when a guard is lifted.
use super::*;
use serde_json::Map;

pub(super) fn close(a: &Value, b: &Value) -> bool {
    let Ok([x, y, z]) = serde_json::from_value::<[i32; 3]>(a.clone()) else {
        return false;
    };
    let Ok([p, q, r]) = serde_json::from_value::<[i32; 3]>(b.clone()) else {
        return false;
    };
    z == r && x.abs_diff(p).max(y.abs_diff(q)) <= 3
}
// A completed retreat can hand control back to native movement at the
// edge of a temple. A short walk or a single stair is not a new journey.
const ARRIVAL_SECONDS: f64 = 45.0;
const TEMPLE_RADIUS: u32 = 6;
// Keep a real departure (including a hunt on a deeper floor) eligible.
// The explorer reports its town while native activities are enabled.
const LOCAL_WALK_RADIUS: u32 = 60;
// The game acknowledges even an immediate return after five seconds.
// Allow a second for tick jitter and four for the next idle departure.
const SHORT_RETURN_SECONDS: f64 = 6.;
const REPEAT_SECONDS: f64 = SHORT_RETURN_SECONDS + 4.;

fn native_position(metrics: &Value, keys: [&str; 3]) -> Option<Value> {
    let axes = keys.map(|k| metrics[k].as_f64().unwrap_or(-1.));
    let [x, y, z] = axes;
    ((1.0..=65535.).contains(&x)
        && (1.0..=65535.).contains(&y)
        && (0.0..16.).contains(&z)
        && axes.iter().all(|v| v.fract() == 0.))
    .then(|| json!(axes.map(|v| v as i32)))
}

fn protected_temple(metrics: &Value) -> Option<Value> {
    if number(&metrics["retreat_arrived"]) != 1. || number(&metrics["retreat_protected"]) != 1. {
        return None;
    }
    let at = native_position(metrics, ["retreat_x", "retreat_y", "retreat_z"])?;
    let temple = native_position(metrics, ["temple_x", "temple_y", "temple_z"])?;
    close(&at, &temple).then_some(temple)
}

// Native admission increments the proposed generation exactly once.
// A queried receipt can arrive after another objective has taken over.
fn accepted_retreat(pending: &Value, out: &Value) -> Option<u64> {
    let intent = &pending["intent"];
    if intent["candidate_id"] != "retreat"
        || ["world", "bot_id", "action_id"]
            .iter()
            .any(|k| intent[*k] != out[*k])
    {
        return None;
    }
    intent["objective_generation"].as_u64()?.checked_add(1)
}

fn unexpired(entries: &Value, at: f64, world: Option<&Value>) -> Map<String, Value> {
    entries
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, r)| number(&r["until"]) > at && world.is_none_or(|w| r["world"] == *w))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}
impl Supervisor<'_> {
    pub(super) fn avoided(&self, s: &Value, state: &Value) -> Map<String, Value> {
        let mut avoided = if state["automatic"] == false || self.frozen {
            Map::new()
        } else {
            unexpired(&state["failed_hunts"], self.at, Some(&s["world"]))
        };
        avoided.extend(unexpired(&state["avoided"], self.at, None));
        avoided
    }

    fn near_arrival(&self, s: &Value) -> Result<bool> {
        let b = &s["bot"];
        if b["objective_running"] != false
            || !matches!(b["state"].as_str(), Some("IDLE" | "DWELLING"))
            || !s["nearby"].as_array().is_some_and(Vec::is_empty)
            || !offered(s, "retreat")
        {
            return Ok(false);
        }
        let Some(arrival) = recall::<Value>(self.db, "arrival", bot_id(s)?)? else {
            return Ok(false);
        };
        let Ok([x, y, z]) = serde_json::from_value::<[i32; 3]>(b["position"].clone()) else {
            return Ok(false);
        };
        let [tx, ty, tz]: [i32; 3] = serde_json::from_value(arrival["temple"].clone())?;
        if arrival["world"] != s["world"] || arrival["generation"] != s["objective_generation"] {
            return Ok(false);
        }
        let age = self.at - number(&arrival["at"]);
        let distance = x.abs_diff(tx).max(y.abs_diff(ty));
        let adjacent_floor = z.abs_diff(tz) <= 1;
        if (0.0..ARRIVAL_SECONDS).contains(&age)
            && ((adjacent_floor && distance <= TEMPLE_RADIUS)
                || (z == tz
                    && (arrival["repeated"] == true
                        || close(&b["position"], &arrival["retreat_from"]))))
        {
            return Ok(true);
        }
        // Idle walkers can leave the temple radius while waiting for work.
        // Do not let retreat become the sole automatic choice on that walk.
        Ok(age >= 0.
            && adjacent_floor
            && distance <= LOCAL_WALK_RADIUS
            && b["town_id"]
                .as_u64()
                .is_some_and(|town| town > 0 && arrival["town_id"] == town)
            && b["objective"] == "follow"
            && number(&b["potions"]) >= 20.
            && !s["actions"]
                .as_array()
                .is_some_and(|actions| actions.iter().any(|a| a["action"] == "target")))
    }

    pub fn offers(&self, s: &Value, retry_retreat: bool) -> Result<Value> {
        if !solo(s) {
            return Ok(s.clone());
        }
        let state = self.state(bot_id(s)?)?;
        // Check before stripping vetoed hunts. A temporary veto must not
        // turn a level-compatible city into a reason to leave.
        let travel = s["actions"]
            .as_array()
            .is_some_and(|actions| actions.iter().any(|a| a["action"] == "travel"))
            && !managed(&state)
            && state["automatic"] != false
            && serde_json::from_value::<crate::Observation>(s.clone())?.can_travel();
        let avoided = self.avoided(s, &state);
        let failed = &state["retreat_route_failure"];
        // The legacy until field is informational. An unchanged location
        // remains blocked even once its nominal deadline has elapsed.
        let blocked = !retry_retreat
            && number(&s["bot"]["health"]) >= 80.
            && ((s["world"] == failed["world"]
                && close(&s["bot"]["position"], &failed["position"]))
                || self.near_arrival(s)?);
        let mut result = s.clone();
        result["actions"]
            .as_array_mut()
            .ok_or("missing actions")?
            .retain(|a| {
                (travel || a["action"] != "travel")
                    && !avoided.contains_key(a["id"].as_str().unwrap_or(""))
                    && !(blocked && a["action"] == "retreat")
            });
        Ok(result)
    }

    pub(super) fn block_retreat(&self, state: &mut Value, s: &Value, metrics: &Value) {
        let pos = native_position(metrics, ["retreat_x", "retreat_y", "retreat_z"])
            .unwrap_or_else(|| s["bot"]["position"].clone());
        state["retreat_route_failure"] =
            json!({"world":s["world"],"position":pos,"until":self.at+300.});
    }
    pub(super) fn avoid(
        &self,
        bot: u64,
        state: &mut Value,
        candidate: &str,
        seconds: u32,
        reason: &str,
    ) -> Result<()> {
        state["avoided"] = Value::Object(unexpired(&state["avoided"], self.at, None));
        state["avoided"][candidate] = json!({"until":self.at+f64::from(seconds),"reason":reason});
        self.event(
            bot,
            "avoid",
            &format!("{candidate} será evitada por {} minutos.", seconds / 60),
            json!({"candidate":candidate}),
        )
    }
    pub(super) fn actions(&self, bot: u64, context: &str) -> Result<Value> {
        let record = get::<Value>(self.db, "policy", &format!("{bot}:{context}"))?
            .unwrap_or_else(|| json!({}));
        Ok(record.get("actions").cloned().unwrap_or(record))
    }
    fn hiatus(&self, bot: u64, state: &mut Value, candidate: &str, episode: &Value) -> Result<()> {
        let Some(context) = episode["context"].as_str() else {
            return Ok(());
        };
        let actions = self.actions(bot, context)?;
        let stat = &actions[candidate];
        if stat["count"].as_u64().unwrap_or(0) < 8 {
            return Ok(());
        }
        let mean = stat["mean"].as_f64().unwrap_or(0.5);
        let offenses = &mut state["reward_hiatus_offenses"];
        if mean >= 0.5 {
            if let Some(map) = offenses.as_object_mut() {
                map.remove(candidate);
            }
        } else if mean <= 0.25 {
            let prior = offenses[candidate].as_u64().unwrap_or(0);
            offenses[candidate] = prior.saturating_add(1).into();
            let seconds = 1800 << prior.min(2);
            self.avoid(
                bot,
                state,
                candidate,
                seconds,
                &format!(
                    "Recompensa aprendida baixa ({mean:.2}); hiato de {} min",
                    seconds / 60
                ),
            )?;
        }
        Ok(())
    }
    fn guard_hunt(
        &self,
        state: &mut Value,
        s: &Value,
        out: &Value,
        episode: &Value,
        candidate: &str,
    ) -> Result<()> {
        let bot = bot_id(s)?;
        let reason = out["reason"].as_str().unwrap_or_default();
        if out["status"] == "failed" {
            if !self.frozen && matches!(reason, "route_unavailable" | "floor_route_unavailable") {
                let mut failed = unexpired(&state["failed_hunts"], self.at, Some(&s["world"]));
                failed.insert(
                    candidate.into(),
                    json!({"world":s["world"],"until":self.at+300.,"reason":reason}),
                );
                state["failed_hunts"] = failed.into();
            }
            let m = &out["metrics"];
            if matches!(reason, "no_confirmed_combat_progress" | "objective_timeout")
                && number(&m["elapsed_seconds"]) >= 300.
                && number(&m["xp_delta"]) <= 0.
                && number(&m["defeats_delta"]) <= 0.
            {
                self.avoid(
                    bot,
                    state,
                    candidate,
                    1800,
                    "Caça encerrada pelo servidor sem resultado após cinco minutos",
                )?;
            }
        }
        if !self.frozen && (out["status"] == "completed" || out["status"] == "failed") {
            self.hiatus(bot, state, candidate, episode)?;
        }
        Ok(())
    }
    /// Called after the worker correlates the receipt and settles any reward.
    pub fn outcome(&self, out: &Value) -> Result<()> {
        let bot = out["bot_id"].as_u64().ok_or("missing bot")?;
        let action = out["action_id"].as_str().ok_or("missing action")?;
        let Some(ep) = get::<Value>(self.db, "episode", action)? else {
            return Ok(());
        };
        if ep["bot"] != bot || ep["world"] != out["world"] {
            return Ok(());
        }
        let status = out["status"].as_str().ok_or("missing status")?;
        let reason = out["reason"].as_str().unwrap_or_default();
        ensure_live(self.db)?;
        let ack = serde_json::to_string(&(bot, action, status, reason))?;
        if self.db.execute(
            "INSERT OR IGNORE INTO temp.supervisor(kind,key,data) VALUES('ack',?,'true')",
            [ack],
        )? == 0
        {
            return Ok(());
        }
        self.db.execute(
            "DELETE FROM temp.supervisor WHERE rowid IN (
                SELECT rowid FROM temp.supervisor WHERE kind='ack' ORDER BY rowid DESC LIMIT -1 OFFSET 512
            )",[],
        )?;
        let prior = self.state(bot)?;
        let mut state = prior.clone();
        let candidate = ep["candidate"].as_str().unwrap_or_default();
        if ep["operator"] == true
            || ep["selection"]["source"] == "operator"
            || state["action_id"] == action
        {
            self.event(
                bot,
                "outcome",
                &format!("Ação: {status} ({reason})."),
                json!({"action_id":action,"candidate":candidate}),
            )?;
        }
        if let Some(live) = self
            .live(bot)?
            .filter(|l| solo(&l.snapshot) && l.snapshot["world"] == out["world"])
        {
            if candidate == "retreat"
                && status == "completed"
                && reason == "temple_reached"
                && let Some(temple) = protected_temple(&out["metrics"])
                && let Some(pending) = get::<Value>(self.db, "pending", action)?
                && let Some(generation) = accepted_retreat(&pending, out)
                && live.snapshot["objective_generation"] == generation
            {
                // A second quick return can be caused by the normal idle
                // walk crossing the radius. Moving the boundary just moves
                // the loop. Let native idle movement continue on this floor.
                let elapsed = number(&out["metrics"]["elapsed_seconds"]);
                let short = elapsed > 0. && elapsed <= SHORT_RETURN_SECONDS;
                let repeated = short
                    && recall::<Value>(self.db, "arrival", bot)?.is_some_and(|previous| {
                        previous["world"] == out["world"]
                            && previous["generation"] == generation - 1
                            && previous["temple"] == temple
                            && (0.0..=REPEAT_SECONDS).contains(&(self.at - number(&previous["at"])))
                    });
                remember(
                    self.db,
                    "arrival",
                    &bot.to_string(),
                    &json!({
                        "world": out["world"], "generation": generation,
                        "town_id": live.snapshot["bot"]["town_id"],
                        "temple": temple, "at": self.at, "repeated": repeated,
                        "retreat_from": short.then_some(&pending["retreat_from"])
                    }),
                )?;
            }
            if candidate == "retreat" && status == "failed" && reason == "return_route_unavailable"
            {
                self.block_retreat(&mut state, &live.snapshot, &out["metrics"]);
            }
            if candidate.starts_with("hunt:") && state["automatic"] != false {
                self.guard_hunt(&mut state, &live.snapshot, out, &ep, candidate)?;
            }
        }
        if status == "failed"
            && crate::travel::destination(candidate).is_some()
            && self
                .live(bot)?
                .is_none_or(|l| l.snapshot["world"] == out["world"])
        {
            self.avoid(
                bot,
                &mut state,
                candidate,
                300,
                "Viagem sem caça disponível no destino",
            )?;
        }
        let holding = state["phase"] == "waiting_hold";
        if state["world"] == out["world"]
            && state["action_id"] == action
            && (holding || state["phase"] == "waiting_action")
        {
            match status {
                "accepted" | "running" | "completed" => {
                    state["phase"] = if !holding {
                        "idle"
                    } else if state["paused"] == true {
                        "paused"
                    } else {
                        "choose"
                    }
                    .into();
                    state["next_hold"] = (self.at + 20.).into();
                }
                "failed" | "rejected" | "expired" | "cancelled" => fail(&mut state, reason),
                _ => return Err("invalid outcome".into()),
            }
        }
        if state != prior {
            self.save(bot, &state)?;
        }
        Ok(())
    }
}

pub(super) fn fail(state: &mut Value, reason: &str) {
    state["phase"] = "failed".into();
    state["paused"] = true.into();
    state["error"] = reason.into();
}
