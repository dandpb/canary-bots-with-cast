//! Player requests and follow-up rounds. Model completions come back to the
//! socket thread and must still match the live order and its offered actions.
use super::state::{Proposal, archive};
use super::*;

fn stale_order(o: &Value, m: &Value, live: &Live) -> bool {
    if m["channel"] != "brain" || !authorized(o, m) {
        return false;
    }
    let latest = &live.snapshot;
    live.order != m["id"]
        || latest["bot"]["alive"] != true
        || ["world", "lease", "objective_generation"]
            .iter()
            .any(|k| latest[*k] != o[*k])
        || latest["bot"]["position"][2] != o["bot"]["position"][2]
        || leader(latest) != leader(o)
        || !authorized(latest, m)
        || !list(&latest["messages"])
            .iter()
            .any(|msg| msg["id"] == m["id"])
}

fn observed(episodes: Vec<(String, Value)>, o: &Value, limit: usize, combined: bool) -> Vec<Value> {
    let mut facts = episodes
        .into_iter()
        .filter(|(_, e)| {
            if e["bot"] != bot(o) || e["terminal"] != true {
                return false;
            }
            !combined
                || (e["world"] == o["world"]
                    && matches!(
                        text(&e["status"]),
                        "completed" | "failed" | "rejected" | "expired" | "cancelled"
                    ))
        })
        .take(limit)
        .map(|(key, e)| {
            json!({
                "kind":"observed_episode", "source":key, "candidate":e["candidate"],
                "status":e["status"], "reason":text(&e["reason"]),
                "factual_summary":facts::summary(&e),
                "metrics":e.get("metrics").cloned().unwrap_or_else(|| json!({}))
            })
        })
        .collect::<Vec<_>>();
    // The combined policy uses the last observation of each candidate.
    if combined {
        facts.reverse();
    }
    facts
}

fn candidate<'a>(data: &Value, answer: &'a Value) -> Option<&'a str> {
    // A clarification can mention a candidate without proposing it.
    if data["advisory"] == true || (answer["source"].is_string() && answer["decision"] != "act") {
        return None;
    }
    answer["candidate_id"].as_str()
}

fn tool_call(answer: &Value) -> Value {
    answer["tool_call"].clone()
}

fn memory_key(o: &Value, m: &Value) -> String {
    format!("{}:{}", bot(o), number(&m["player_id"]))
}

impl Worker {
    pub(super) fn facts(&self, o: &Value, limit: usize) -> Result<Vec<Value>> {
        Ok(observed(
            records(&self.db, "episode", 50)?,
            o,
            limit,
            self.combined(),
        ))
    }

    pub(super) fn strategy(&mut self, o: &Value) -> Result<()> {
        let b = bot(o);
        if self.tasks.contains_key(&(b, "strategy")) {
            return Ok(());
        }
        let mut actions = list(&o["actions"])
            .iter()
            .filter(|a| !matches!(text(&a["action"]), "continue" | "hold"))
            .map(|a| text(&a["id"]))
            .collect::<Vec<_>>();
        if actions.len() < 2 {
            return Ok(());
        }
        actions.sort_unstable();
        let latest = records(&self.db, "episode", 20)?
            .into_iter()
            .find(|(_, e)| {
                e["bot"] == b
                    && e["terminal"] == true
                    && (!self.combined() || e["world"] == o["world"])
            })
            .map(|(k, _)| k);
        let fingerprint = json!([o["world"], actions, latest]).to_string();
        let key = b.to_string();
        let mut profile = get::<Value>(&self.db, "profile", &key)?.unwrap_or_else(|| json!({}));
        let cooldown = if profile["last_autonomous_strategy_key"] == fingerprint {
            3600.
        } else {
            600.
        };
        let now = wall();
        if now - profile["last_autonomous_plan"].as_f64().unwrap_or_default() < cooldown {
            return Ok(());
        }
        let mut memory = self.facts(o, 6)?;
        memory.extend(self.supervisor().advice(b)?);
        profile["last_autonomous_plan"] = json!(now);
        profile["last_autonomous_strategy_key"] = json!(fingerprint);
        put(&self.db, "profile", &key, &profile)?;
        self.submit(b, "strategy", o.clone(), json!({"memory":memory}), None)?;
        Ok(())
    }

    pub(super) fn dialogue(&mut self, o: &Value, m: &Value) -> Result<()> {
        let snapshot = self.supervisor().offers(o, false)?;
        let b = bot(o);
        let auth = authorized(o, m);
        let now = wall();
        let record = get::<Value>(&self.db, "memory", &memory_key(o, m))?.unwrap_or_default();
        let entries = list(&record["entries"]);
        let history = if now - record["at"].as_f64().unwrap_or_default() < 86400. {
            &entries[entries.len().saturating_sub(6)..]
        } else {
            &[]
        };
        let request = text(&m["text"]);
        let (planning, sequence) = dialogue::signals(request);
        let key = b.to_string();
        let mut profile = get::<Value>(&self.db, "profile", &key)?.unwrap_or_else(|| json!({}));
        let deep =
            auth && planning && now - profile["last_max"].as_f64().unwrap_or_default() > 600.;
        if deep {
            profile["last_max"] = json!(now);
            put(&self.db, "profile", &key, &profile)?;
        }
        let advisory = self.combined() && combined::advisory_only(request);
        let immediate = auth && !planning && !sequence && !advisory;
        let mut memory = history.to_vec();
        memory.extend(self.facts(&snapshot, 3)?);
        memory.extend(
            records(&self.db, "reflection", 20)?
                .into_iter()
                .filter(|(_, e)| e["bot"] == b)
                .take(2)
                .map(|(key, e)| {
                    json!({"kind":"model_hypothesis","source":key,
            "text":text(&e["text"]).chars().take(600).collect::<String>()})
                }),
        );
        memory.extend(self.supervisor().advice(b)?);
        let data = json!({"message":m,"history":history,"memory":memory,"deep":deep,
            "immediate":immediate,"combined":self.combined(),"advisory":advisory,"sequence":sequence});
        if !self.submit(b, "dialogue", snapshot, data, None)? {
            self.reply(o, m, "Não consegui consultar o modelo agora.");
        }
        Ok(())
    }

    pub(super) fn reply(&self, o: &Value, m: &Value, reply: &str) {
        let Some(live) = self.live.get(&bot(o)) else {
            return;
        };
        if self.closed
            || !self.active()
            || live.snapshot["mode"] != "active"
            || o["mode"] != "active"
            || live.snapshot["world"] != o["world"]
        {
            return;
        }
        let reply = if stale_order(o, m, live) { "" } else { reply };
        self.endpoint
            .send(&json!({"version":1,"type":"reply","world":o["world"],
            "bot_id":bot(o),"message_id":m["id"],"text":reply}));
    }

    pub(super) fn finish_dialogue(&mut self, job: Job, answer: Value) -> Result<()> {
        let b = job.b;
        let o = &job.snapshot;
        let m = &job.data["message"];
        let Some(live) = self.live.get(&b) else {
            return Ok(());
        };
        if self.closed || live.snapshot["world"] != o["world"] {
            return Ok(());
        }
        let allowed = authorized(o, m) && authorized(&live.snapshot, m) && live.order == m["id"];
        let route = answer["source"].is_string();
        let candidate = candidate(&job.data, &answer);
        let proposal = candidate.map(|candidate| Proposal {
            decision_id: Some(&job.token),
            snapshot: o,
            candidate,
            source: "dialogue",
            selection: if route {
                json!({"source":answer["source"],"probability":answer["probability"]})
            } else {
                Value::Null
            },
            tool: tool_call(&answer),
            operator: None,
            awake: None,
        });
        let invalid = match &proposal {
            Some(q) if m["channel"] == "brain" && allowed && q.candidate != "continue" => {
                self.check(q)?.is_err()
            }
            _ => false,
        };
        if stale_order(o, m, live) || invalid {
            if answer["source"] == "gemini_decision_2" {
                self.emit(b,"decision",json!({"phase":"admission","status":"vetoed",
                    "source":"dialogue","decision_id":job.token,"world":o["world"],
                    "candidate":candidate,"reason":if invalid {"candidate_no_longer_eligible"} else {"stale_order"}}),None);
            }
            self.reply(o, m, "");
            return Ok(());
        }
        let reply = text(&answer["reply"]);
        self.reply(o, m, reply);
        let mut entries = list(&job.data["history"]).to_vec();
        entries.push(json!({"speaker":"human","text":m["text"]}));
        entries.push(json!({"speaker":"bot","text":reply}));
        put(
            &self.db,
            "memory",
            &memory_key(o, m),
            &json!({"at":wall(),"entries":entries}),
        )?;
        if !allowed {
            return Ok(());
        }
        if job.data["immediate"] == true
            && m["channel"] == "brain"
            && self.cfg["decision2"]["mode"] == "shadow"
        {
            self.submit(
                b,
                "decision2_shadow",
                o.clone(),
                json!({"message":m,"candidate_id":candidate}),
                None,
            )?;
        }
        let Some(proposal) = proposal else {
            return Ok(());
        };
        let result = self.apply(proposal)?;
        if result["status"] != "persisted_for_send" {
            return Ok(());
        }
        let key = b.to_string();
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if let Some(previous) = get::<Value>(&tx, "plan", &key)? {
            archive(&tx, b, previous, "paused", "order_superseded")?;
        }
        if !route && job.data["sequence"] == true {
            put(
                &tx,
                "plan",
                &key,
                &json!({"id":m["id"],"world":o["world"],"leader":leader(o),
                "text":m["text"],"started":wall(),"remaining":2,"failures":0,
                "phase":"waiting","action_id":result["action_id"],"outcomes":[]}),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn schedule_plan(&mut self, o: &Value) -> Result<()> {
        let b = bot(o);
        let key = b.to_string();
        let Some(mut plan) = get::<Value>(&self.db, "plan", &key)? else {
            return Ok(());
        };
        if self.tasks.contains_key(&(b, "replan")) {
            return Ok(());
        }
        if plan["phase"] == "planning" {
            return self.archive_round(b, plan, "paused", "replan_interrupted");
        }
        if plan["phase"] != "ready" || self.tasks.contains_key(&(b, "dialogue")) {
            return Ok(());
        }
        if plan["world"] != o["world"]
            || plan["leader"] != leader(o)
            || wall() - plan["started"].as_f64().unwrap_or_default() > 7200.
        {
            return self.archive_round(b, plan, "paused", "plan_context_expired");
        }
        let snapshot = self.supervisor().offers(o, false)?;
        let attempts = number(&plan["attempts"]).saturating_add(1);
        plan["phase"] = json!("planning");
        plan["attempts"] = json!(attempts);
        if attempts > 3 {
            return self.archive_round(b, plan, "step_limit", "attempt_limit");
        }
        if number(&plan["remaining"]) == 0 {
            return self.archive_round(b, plan, "step_limit", "step_limit");
        }
        // Persist the attempt before admitting any billable work.
        put(&self.db, "plan", &key, &plan)?;
        if !self.submit(
            b,
            "replan",
            snapshot,
            json!({"plan":plan,"memory":plan["outcomes"]}),
            None,
        )? {
            self.archive_round(b, plan, "paused", "provider_unavailable")?;
        }
        Ok(())
    }

    fn archive_round(&self, b: u64, plan: Value, phase: &str, reason: &str) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        archive(&tx, b, plan, phase, reason)?;
        tx.commit()?;
        Ok(())
    }

    fn current_round(&self, job: &Job) -> Result<Option<Value>> {
        let pending = &job.data["plan"];
        Ok(
            get::<Value>(&self.db, "plan", &job.b.to_string())?.filter(|p| {
                p["phase"] == "planning"
                    && p["id"] == pending["id"]
                    && p["attempts"] == pending["attempts"]
            }),
        )
    }

    pub(super) fn stop_plan(&self, job: &Job, reason: &str) -> Result<()> {
        if let Some(plan) = self.current_round(job)? {
            self.archive_round(job.b, plan, "paused", reason)?;
        }
        Ok(())
    }

    pub(super) fn finish_plan(&mut self, job: Job, answer: Value) -> Result<()> {
        let Some(mut plan) = self.current_round(&job)? else {
            return Ok(());
        };
        let b = job.b;
        let live = self.live.get(&b);
        if live.is_some_and(|l| !l.order.is_null() && l.order != plan["id"]) {
            return self.archive_round(b, plan, "vetoed", "order_superseded");
        }
        if live.is_none_or(|l| {
            l.snapshot["world"] != plan["world"] || leader(&l.snapshot) != plan["leader"]
        }) {
            return self.archive_round(b, plan, "vetoed", "plan_context_changed");
        }
        let Some(candidate) = answer["candidate_id"].as_str() else {
            return self.archive_round(b, plan, "needs_clarification", "no_next_step");
        };
        let result = self.apply(Proposal {
            decision_id: Some(&job.token),
            snapshot: &job.snapshot,
            candidate,
            source: "replan",
            selection: Value::Null,
            tool: tool_call(&answer),
            operator: None,
            awake: None,
        })?;
        match text(&result["status"]) {
            "persisted_for_send" => {
                plan["action_id"] = result["action_id"].clone();
                plan["remaining"] = json!(number(&plan["remaining"]).saturating_sub(1));
                plan["phase"] = json!("waiting");
                put(&self.db, "plan", &b.to_string(), &plan)
            }
            "vetoed" => self.archive_round(b, plan, "vetoed", text(&result["reason"])),
            "continue" => self.archive_round(b, plan, "needs_clarification", "no_next_step"),
            _ => self.archive_round(b, plan, "paused", text(&result["reason"])),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leader_order_expires_with_message_authority_or_context() {
        let m = json!({"player_id":7,"id":"order","channel":"brain"});
        let o = json!({"world":"lab","lease":"l","objective_generation":3,
            "party":{"leader_id":7},"bot":{"alive":true,"position":[1,2,3]},"messages":[m]});
        let mut live = Live {
            snapshot: o.clone(),
            seen: 0.,
            awake: false,
            order: json!("order"),
            decision: None,
            arrival: None,
            pressure: survival::Pressure::default(),
        };
        assert!(!stale_order(&o, &m, &live));
        live.order = json!("new");
        assert!(stale_order(&o, &m, &live));
        live.order = m["id"].clone();
        for (pointer, value) in [
            ("/world", json!("other")),
            ("/lease", json!("rotated")),
            ("/objective_generation", json!(4)),
            ("/party/leader_id", json!(8)),
            ("/bot/alive", json!(false)),
            ("/bot/position/2", json!(4)),
            ("/messages", json!([])),
        ] {
            live.snapshot = o.clone();
            *live.snapshot.pointer_mut(pointer).unwrap() = value;
            assert!(stale_order(&o, &m, &live), "{pointer}");
        }
    }

    #[test]
    fn advice_and_clarification_never_start_an_objective() {
        let mut answer = json!({"candidate_id":"hunt:1","source":"dialogue_decisions","decision":"clarify","tool_call":{}});
        assert_eq!(candidate(&Value::Null, &answer), None);
        assert_eq!(tool_call(&answer), json!({}));
        answer["decision"] = json!("act");
        assert_eq!(candidate(&Value::Null, &answer), Some("hunt:1"));
        assert_eq!(candidate(&json!({"advisory":true}), &answer), None);
    }

    #[test]
    fn combined_history_uses_latest_local_terminal_results_in_time_order() {
        let o = json!({"world":"lab","bot":{"id":7}});
        let rows = [
            ("other", 8, "lab", "completed"),
            ("stale", 7, "old", "completed"),
            ("shadow", 7, "lab", "proposed"),
            ("last", 7, "lab", "failed"),
            ("first", 7, "lab", "completed"),
            ("older", 7, "lab", "cancelled"),
        ]
        .map(|(key, b, world, status)| {
            (
                key.to_owned(),
                json!({"bot":b,"world":world,
            "status":status,"terminal":true,"candidate":"hunt:1"}),
            )
        });
        let facts = observed(rows.to_vec(), &o, 2, true);
        assert_eq!(facts.len(), 2);
        assert_eq!(facts[0]["source"], "first");
        assert_eq!(facts[1]["source"], "last");
        assert_eq!(observed(rows.to_vec(), &o, 1, false)[0]["source"], "stale");
    }
}
