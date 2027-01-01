//! Automatic proposals share a single model interval across the awake pool.
//! Both local fallback and learning must stay inside the original filtered offers.
use super::*;
use state::{Proposal, context, offered, policy};

fn fingerprint(o: &Value, awake: bool) -> Value {
    let ids = |items: &Value| {
        list(items)
            .iter()
            .map(|v| v["id"].clone())
            .collect::<Vec<_>>()
    };
    json!([
        o["world"],
        o["bot"]["town_id"],
        leader(o),
        o["objective_generation"],
        number(&o["bot"]["health"]) / 25,
        number(&o["bot"]["potions"]) < 10,
        ids(&o["nearby"]),
        ids(&o["actions"]),
        o["bot"]["objective_running"],
        if awake { text(&o["lease"]) } else { "" }
    ])
}

fn automatic_offers(mut o: Value, awake: bool, guide: bool) -> Value {
    let running = o["bot"]["objective_running"] == true;
    let health = number(&o["bot"]["health"]);
    let clear = list(&o["nearby"]).is_empty();
    if running && (awake || o["bot"]["objective"] == "retreat" || clear && health >= 50) {
        return Value::Null;
    }
    let solo = !running && o["autonomous"] == true && o["party"].is_null();
    let Some(actions) = o["actions"].as_array_mut() else {
        return Value::Null;
    };
    if solo && !awake && actions.iter().any(|a| a["action"] == "travel") {
        // Travel is admitted by the server and supervisor. Never ask a
        // model to override its destination or choose a redundant retreat.
        actions.retain(|a| a["action"] == "travel");
        return o;
    }
    actions.retain(|a| a["action"] != "travel");
    let work = actions
        .iter()
        .any(|a| matches!(text(&a["action"]), "hunt" | "resupply"));
    let retreat = actions.iter().any(|a| a["action"] == "retreat");
    actions.retain(|a| {
        let kind = text(&a["action"]);
        if running {
            return matches!(kind, "continue" | "target" | "retreat");
        }
        match kind {
            "hold" => false,
            "hunt" => guide,
            "continue" => !(solo && (work || retreat)),
            "retreat" => !(solo && work && health >= 80 && clear),
            _ => true,
        }
    });
    if actions.is_empty()
        || awake
            && !actions
                .iter()
                .any(|a| matches!(text(&a["action"]), "hunt" | "resupply" | "retreat"))
    {
        return Value::Null;
    }
    o
}

fn fallback<'a>(o: &'a Value, allowed: &HashSet<&str>) -> Option<&'a str> {
    let order = if number(&o["bot"]["potions"]) < 20 {
        ["resupply", "hunt", "retreat"]
    } else {
        ["hunt", "resupply", "retreat"]
    };
    order.iter().find_map(|kind| {
        list(&o["actions"])
            .iter()
            .find(|a| a["action"] == *kind && allowed.contains(text(&a["id"])))
            .map(|a| text(&a["id"]))
    })
}

impl Arrival {
    pub(super) fn ready(&self, o: &Value) -> bool {
        let bot = &o["bot"];
        mono() < self.expires
            && self.world == o["world"]
            && self.generation == o["objective_generation"]
            && self.town == bot["town_id"]
            && o["party"].is_null()
            && o["autonomous"] == true
            && bot["objective_running"] == false
            && bot["objective"] == "follow"
            && matches!(text(&bot["state"]), "IDLE" | "DWELLING")
            && number(&bot["health"]) >= 80
            && number(&bot["potions"]) >= 10
            && list(&o["messages"]).is_empty()
            && list(&o["nearby"]).is_empty()
            && list(&o["actions"]).iter().any(|a| a["action"] == "hunt")
            && !list(&o["actions"]).iter().any(|a| {
                a["action"] == "target"
                    || a["action"] == "travel"
                    || a["action"] == "resupply" && number(&bot["potions"]) < 20
            })
    }
}

impl Worker {
    pub(super) fn automatic(&self, o: Value, awake: bool) -> Value {
        if awake && o["bot"]["objective_running"] == true {
            return Value::Null;
        }
        let now = mono();
        let guide = o["party"].is_null()
            || !self.live.iter().any(|(b, l)| {
                *b < bot(&o)
                    && !l.snapshot["party"].is_null()
                    && leader(&l.snapshot) == leader(&o)
                    && (self.cfg["dynamic_human_party"] != true
                        || self.roster.contains(b)
                        || now - l.seen <= 10.)
            });
        automatic_offers(o, awake, guide)
    }

    pub(super) fn schedule(
        &mut self,
        o: Value,
        awake: bool,
        arrival: Option<Arrival>,
    ) -> Result<()> {
        let b = bot(&o);
        for m in list(&o["messages"]) {
            if authorized(&o, m) {
                self.live.get_mut(&b).ok_or("missing live bot")?.order = m["id"].clone();
            }
            let key = text(&m["id"]);
            if self.messages.iter().any(|s| s == key) || self.tasks.contains_key(&(b, "dialogue")) {
                continue;
            }
            if self.messages.len() >= 512 {
                self.messages.pop_front();
            }
            self.messages.push_back(key.to_owned());
            self.dialogue(&o, m)?;
        }
        let solo = o["party"].is_null();
        if (solo && o["autonomous"] != true) || o["bot"]["alive"] != true {
            return Ok(());
        }
        // Deduplicate the admitted actions: the native list can remain
        // unchanged when a safe arrival guard expires or danger returns.
        let offers = self.supervisor().offers(&o, false)?;
        // Pressure can grow while model offers and HP buckets stay identical.
        if self.survival(&offers, awake)? {
            return Ok(());
        }
        let arrival_hunt = !awake
            && arrival.is_some_and(|a| a.ready(&offers))
            && self.supervisor().state(b)?["automatic"] != false
            && !["operator", "dialogue", "replan", "decision"]
                .iter()
                .any(|k| self.tasks.contains_key(&(b, *k)))
            && get::<Value>(&self.db, "plan", &b.to_string())?.is_none();
        if !arrival_hunt
            && !awake
            && solo
            && o["bot"]["objective_running"] != true
            && !self.frozen()
            && !list(&offers["actions"])
                .iter()
                .any(|a| a["action"] == "travel")
        {
            self.strategy(&offers)?;
        }
        self.schedule_plan(&o)?;
        let current = fingerprint(&offers, awake);
        let now = mono();
        let live = self.live.get_mut(&b).ok_or("missing live bot")?;
        if self.tasks.contains_key(&(b, "decision"))
            || !arrival_hunt
                && live.decision.as_ref().is_some_and(|(previous, time)| {
                    now - *time < if *previous == current { 60. } else { 0.5 }
                })
        {
            return Ok(());
        }
        live.decision = Some((current, now));
        let snapshot = self.automatic(offers, awake);
        if snapshot.is_null() {
            return Ok(());
        }
        self.decide(snapshot, awake, arrival_hunt)
    }

    fn decide(&mut self, o: Value, awake: bool, arrival_hunt: bool) -> Result<()> {
        let b = bot(&o);
        let travel = list(&o["actions"]).iter().all(|a| a["action"] == "travel");
        let ctx = context(&o)?;
        let mut stats = policy(&self.db, b, &ctx)?.actions;
        stats.retain(|key, _| offered(&o, key));
        let mut strategy = if o["autonomous"] == true {
            get::<Value>(&self.db, "autonomous_strategy", &b.to_string())?.unwrap_or_default()
        } else {
            Value::Null
        };
        if self.combined() && strategy["world"] != o["world"] {
            strategy = Value::Null
        }
        let mut memory = json!({"operator_advice":self.supervisor().advice(b)?,"actions":stats,"strategy_hypothesis":strategy});
        let items = list(&o["actions"]);
        let mut allowed = items.iter().map(|a| text(&a["id"])).collect::<Vec<_>>();
        if self.combined() && !travel {
            memory["episodes"] = json!(self.facts(&o, 6)?);
            let compatible = combined::allowed_actions(&o, &memory);
            allowed.retain(|k| compatible.contains(*k));
            if allowed.is_empty() {
                return Ok(());
            }
        }
        let decision_id = id();
        if self
            .recorder
            .as_ref()
            .is_some_and(|r| r.manifests.contains_key(&b) && !r.config["focus_bot"].is_null())
        {
            self.emit(
                b,
                "decision",
                json!({"decision_id":decision_id,"phase":"requested",
                "world":o["world"],"observation_sequence":o["sequence"]}),
                None,
            );
        } else if self
            .recorder
            .as_ref()
            .is_some_and(|r| r.manifests.contains_key(&b))
            || self.supervised()
        {
            let mut observation = o.clone();
            let public = observation.as_object_mut().ok_or("invalid observation")?;
            public.remove("lease");
            public.remove("messages");
            self.emit(
                b,
                "decision",
                json!({
                    "decision_id":decision_id,"phase":"requested",
                    "observation":observation,"memory":memory
                }),
                None,
            );
        }
        let data = json!({"decision_id":decision_id,"awake":awake,"memory":memory,"allowed":allowed,"context":ctx,"arrival_hunt":arrival_hunt});
        // The local fallback ranks only admitted IDs. An operator's stock
        // minimum can make resupply the only legal action after a voyage.
        if travel || arrival_hunt {
            return self.select(&o, &data, &Value::Null);
        }
        if let [only] = items {
            return self.select(&o, &data, &json!({"candidate_id":only["id"]}));
        }
        if awake {
            let now = mono();
            if now < self.next_model {
                return self.select(&o, &data, &Value::Null);
            }
            self.next_model = now
                + self.cfg["awake_model_interval_seconds"]
                    .as_f64()
                    .unwrap_or(15.);
        }
        // Only awake jobs can fall back locally when the bounded queue is full.
        let backup = awake.then(|| (o.clone(), data.clone()));
        if !self.submit(b, "decision", o, data, None)? {
            self.emit(b,"lifecycle",json!({"phase":if awake{"local_policy_fallback"}else{"native_fallback"},"reason":"queue_full"}),None);
            if let Some((snapshot, request)) = backup {
                return self.select(&snapshot, &request, &Value::Null);
            }
        }
        Ok(())
    }

    pub(super) fn select(&mut self, o: &Value, data: &Value, answer: &Value) -> Result<()> {
        let awake = data["awake"] == true;
        let b = bot(o);
        let allowed = list(&data["allowed"])
            .iter()
            .filter_map(Value::as_str)
            .collect::<HashSet<_>>();
        let items = list(&o["actions"]);
        let (proposed, mut source) =
            if answer.is_null() && items.first().is_some_and(|a| a["action"] == "travel") {
                (text(&items[0]["id"]), "local_policy")
            } else if answer.is_null() && (awake || data["arrival_hunt"] == true) {
                let Some(key) = fallback(o, &allowed) else {
                    return Ok(());
                };
                (key, "local_policy")
            } else {
                (
                    text(&answer["candidate_id"]),
                    if items.len() == 1 {
                        "single_candidate_rule"
                    } else {
                        "model"
                    },
                )
            };
        let decision = &data["decision_id"];
        self.emit(b,"decision",json!({"decision_id":decision,"phase":"model_proposed","candidate":proposed,"source":source}),None);
        let veto = if !allowed.contains(proposed) || !offered(o, proposed) {
            Some("unknown_candidate")
        } else if matches!(proposed, "follow" | "resupply")
            && get::<Value>(&self.db, "activity_recent", &b.to_string())?.is_some_and(|a| {
                a["candidate"] == proposed && wall() - a["at"].as_f64().unwrap_or_default() < 120.
            })
        {
            Some("recent_activity")
        } else if ["dialogue", "replan"]
            .iter()
            .any(|k| self.tasks.contains_key(&(b, *k)))
            && !items.iter().any(|a| {
                a["id"] == proposed
                    && matches!(text(&a["action"]), "target" | "retreat" | "continue")
            })
        {
            Some("player_order_pending")
        } else {
            None
        };
        if let Some(reason) = veto {
            self.emit(b,"decision",json!({"decision_id":decision,"phase":"admission","status":"vetoed","reason":reason,"candidate":proposed,"source":source}),None);
            return Ok(());
        }
        let mut selected = proposed.to_string();
        let mut selection = Value::Null;
        if !self.frozen()
            && (self.cfg["learning"] == true || o["autonomous"] == true)
            && (proposed.starts_with("hunt:") || travel::destination(proposed).is_some())
        {
            let kind = if proposed.starts_with("hunt:") {
                "hunt"
            } else {
                "travel"
            };
            let alternatives = items
                .iter()
                .filter(|a| a["action"] == kind && allowed.contains(text(&a["id"])))
                .map(|a| text(&a["id"]))
                .collect::<Vec<_>>();
            let preferred = (source != "local_policy").then_some(proposed);
            let chosen = policy(&self.db, b, text(&data["context"]))?.choose(
                &alternatives,
                preferred,
                self.epsilon(),
                wall(),
                self.draw(),
            )?;
            selected = chosen.candidate_id;
            selection = json!({"probability":chosen.probability,"exploring":chosen.exploring,"version":chosen.version,"offered":alternatives});
            if selected != proposed {
                source = "policy"
            }
        }
        self.emit(b,"decision",json!({"decision_id":decision,"phase":"selected","source":source,"proposed":proposed,"selected":selected,"selection":selection}),None);
        self.apply(Proposal {
            decision_id: decision.as_str(),
            snapshot: o,
            candidate: &selected,
            source,
            selection,
            tool: Value::Null,
            operator: None,
            awake: Some(awake),
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn idle() -> Value {
        json!({"bot":{"potions":20,"health":80,"objective_running":false},"autonomous":true,"party":null,"actions":[
            {"id":"continue","action":"continue"},{"id":"hold","action":"hold"},{"id":"retreat","action":"retreat"},{"id":"hunt:3","action":"hunt"},{"id":"resupply","action":"resupply"}
        ]})
    }
    #[test]
    fn awake_preserves_emergency_and_uses_only_admitted_actions() {
        let mut o = idle();
        let filtered = automatic_offers(o.clone(), true, true);
        assert_eq!(list(&filtered["actions"]).len(), 2);
        let allowed = HashSet::from(["hunt:3", "resupply"]);
        assert_eq!(fallback(&filtered, &allowed), Some("hunt:3"));
        o["bot"]["potions"] = json!(19);
        o["bot"]["health"] = json!(79);
        let filtered = automatic_offers(o, true, true);
        assert!(offered(&filtered, "retreat"));
        assert_eq!(fallback(&filtered, &allowed), Some("resupply"));
        assert_eq!(
            fallback(&filtered, &HashSet::from(["hunt:3"])),
            Some("hunt:3")
        );
        assert_eq!(fallback(&filtered, &HashSet::new()), None);
    }
    #[test]
    fn no_automatic_hunt_for_second_guide_or_running_objective() {
        let mut o = idle();
        o["party"] = json!({"leader_id":9});
        let other = automatic_offers(o.clone(), false, false);
        assert!(!offered(&other, "hunt:3") && !offered(&other, "hold"));
        o["bot"]["objective_running"] = json!(true);
        assert!(automatic_offers(o.clone(), false, true).is_null());
        o["bot"]["health"] = json!(49);
        let tactical = automatic_offers(o.clone(), false, true);
        assert!(offered(&tactical, "retreat") && !offered(&tactical, "resupply"));
        assert!(automatic_offers(o.clone(), true, true).is_null());
        o["bot"]["objective"] = json!("retreat");
        assert!(automatic_offers(o, false, true).is_null());
    }
    #[test]
    fn awake_lease_rotates_decision_fingerprint() {
        let a = idle();
        let mut b = a.clone();
        b["lease"] = json!("new");
        assert_eq!(fingerprint(&a, false), fingerprint(&b, false));
        assert_ne!(fingerprint(&a, true), fingerprint(&b, true));
    }
}
