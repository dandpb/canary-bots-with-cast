//! Transactions shared by autonomous, player and operator decisions.
use super::*;
pub(super) struct Proposal<'a> {
    pub snapshot: &'a Value,
    pub decision_id: Option<&'a str>,
    pub candidate: &'a str,
    pub source: &'a str,
    pub selection: Value,
    pub tool: Value,
    pub operator: Option<&'a supervision::Request>,
    pub awake: Option<bool>,
}
pub(super) fn context(o: &Value) -> Result<String> {
    Ok(session::context(&serde_json::from_value(o.clone())?))
}
pub(super) fn offered(o: &Value, id: &str) -> bool {
    list(&o["actions"]).iter().any(|a| a["id"] == id)
}
pub(super) fn policy(db: &Connection, b: u64, ctx: &str) -> Result<learning::Policy> {
    let actions = get::<Value>(db, "policy", &format!("{b}:{ctx}"))?
        .map(|p| serde_json::from_value(p["actions"].clone()))
        .transpose()?
        .unwrap_or_default();
    Ok(learning::Policy {
        actions,
        recent: get(db, "recent", &b.to_string())?.unwrap_or_default(),
    })
}
pub(super) fn archive(
    db: &Connection,
    b: u64,
    mut plan: Value,
    phase: &str,
    reason: &str,
) -> Result<()> {
    plan["phase"] = json!(phase);
    plan["reason"] = json!(reason);
    plan["ended"] = json!(wall());
    put(db, "plan_history", &id(), &plan)?;
    remove(db, "plan", &b.to_string())
}
impl Worker {
    pub(super) fn reconcile(&mut self) -> Result<()> {
        let now = mono();
        self.evict(now)?;
        if self.closed {
            return Ok(());
        }
        for (key, mut pending) in records(&self.db, "pending", 1000)? {
            let intent = &pending["intent"];
            if intent["world"] != self.world {
                continue;
            }
            let fresh = pending["status"] == "proposed";
            let age = now - pending["at"].as_f64().unwrap_or_default();
            if age >= 0. && age < if fresh { 0.5 } else { 5. } {
                continue;
            }
            let attempts = number(&pending["attempts"]);
            if fresh
                && attempts < 3
                && now < pending["local_expires_at"].as_f64().unwrap_or_default()
            {
                self.endpoint.send(intent);
                pending["attempts"] = json!(attempts + 1);
            } else {
                self.endpoint.send(&json!({"version":1,"type":"query","world":self.world,"action_id":key,"bot_id":intent["bot_id"]}));
                pending["status"] = json!("querying");
            }
            pending["at"] = json!(now);
            put(&self.db, "pending", &key, &pending)?;
        }
        Ok(())
    }
    pub(super) fn check(&self, q: &Proposal<'_>) -> Result<std::result::Result<u64, &'static str>> {
        let o = q.snapshot;
        let b = bot(o);
        if self.closed {
            return Ok(Err("admission_closed"));
        }
        let Some(l) = self.live.get(&b) else {
            return Ok(Err("observation_unavailable"));
        };
        let latest = &l.snapshot;
        if ["world", "lease", "objective_generation"]
            .iter()
            .any(|k| o[*k] != latest[*k])
        {
            return Ok(Err("obsolete_generation"));
        }
        if leader(o) != leader(latest)
            || (leader(latest) == 0 && !(latest["autonomous"] == true && o["autonomous"] == true))
        {
            return Ok(Err("authority_changed"));
        }
        if latest["bot"]["alive"] != true {
            return Ok(Err("bot_unavailable"));
        }
        if o["bot"]["position"][2] != latest["bot"]["position"][2] {
            return Ok(Err("floor_changed"));
        }
        let mut expires = u64::MAX;
        for s in [o, latest] {
            let Some(a) = list(&s["actions"]).iter().find(|a| a["id"] == q.candidate) else {
                return Ok(Err("candidate_no_longer_eligible"));
            };
            expires = expires.min(
                number(&s["captured_ms"])
                    .checked_add(number(&a["ttl_ms"]))
                    .ok_or("invalid deadline")?,
            );
        }
        if self.game_now() > expires as f64 {
            return Ok(Err("expired"));
        }
        if latest["autonomous"] == true && leader(latest) == 0 {
            if q.operator.is_none() && self.supervisor().managed(b)? {
                return Ok(Err("blocked_by_supervision"));
            }
            let offers = self
                .supervisor()
                .offers(latest, q.operator.is_some_and(|r| r.retry_retreat))?;
            if !offered(&offers, q.candidate) {
                return Ok(Err("blocked_by_supervision"));
            }
        }
        if let Some(awake) = q.awake
            && !offered(&self.automatic(latest, awake)?, q.candidate)
        {
            return Ok(Err("candidate_no_longer_eligible"));
        }
        Ok(Ok(expires))
    }
    pub(super) fn apply(&mut self, q: Proposal<'_>) -> Result<Value> {
        let o = q.snapshot;
        let b = bot(o);
        let candidate = q.candidate;
        let decision_id = q.decision_id.map(str::to_owned).unwrap_or_else(id);
        self.emit(b,"proposal",json!({"decision_id":decision_id,"source":q.source,"candidate":candidate,"selection":q.selection,"observation_sequence":o["sequence"],"world":o["world"]}),None);
        let expires = match self.check(&q)? {
            Err(reason) => {
                self.emit(b,"decision",json!({"phase":"admission","status":"vetoed","candidate":candidate,"reason":reason,"decision_id":decision_id}),None);
                if let Some(r) = q.operator {
                    return self.supervisor().finish(r, None);
                }
                return Ok(json!({"status":"vetoed","reason":reason}));
            }
            Ok(e) => e,
        };
        if candidate == "continue" {
            if let Some(r) = q.operator {
                return self.supervisor().finish(r, None);
            }
            return Ok(json!({"status":"continue","reason":"no_new_command"}));
        }
        let active =
            self.active() && o["mode"] == "active" && self.live[&b].snapshot["mode"] == "active";
        let a = id();
        let intent = json!({"version":1,"type":"intent","world":o["world"],"action_id":a,"bot_id":b,
            "lease":o["lease"],"objective_generation":o["objective_generation"],"observation_sequence":o["sequence"],"candidate_id":candidate,"expires_ms":expires});
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        if active {
            let limit = (self.max_bots * 4).max(24) as i64;
            let pending = records(&tx, "pending", limit)?;
            if pending.len() >= limit as usize {
                drop(tx);
                if let Some(r) = q.operator {
                    return self.supervisor().finish(r, None);
                }
                return Ok(json!({"status":"vetoed","reason":"pending_limit"}));
            }
            if q.awake.is_some()
                && pending.iter().any(|(_, p)| {
                    ["bot_id", "lease", "objective_generation", "candidate_id"]
                        .iter()
                        .all(|k| intent[*k] == p["intent"][*k])
                })
            {
                drop(tx);
                if let Some(r) = q.operator {
                    return self.supervisor().finish(r, None);
                }
                return Ok(json!({"status":"vetoed","reason":"already_pending"}));
            }
            let remaining = (expires as f64 - self.game_now()) / 1000.;
            if remaining < 0. {
                drop(tx);
                if let Some(r) = q.operator {
                    return self.supervisor().finish(r, None);
                }
                return Ok(json!({"status":"vetoed","reason":"expired"}));
            }
            put(
                &tx,
                "pending",
                &a,
                &json!({"intent":intent,"attempts":1,"status":"proposed","at":mono(),"local_expires_at":mono()+remaining}),
            )?;
            if q.awake.is_some() {
                put(
                    &tx,
                    "activity_recent",
                    &b.to_string(),
                    &json!({"candidate":candidate,"at":wall(),"action_id":a}),
                )?;
            }
        }
        let episode = json!({"world":o["world"],"bot":b,"context":context(o)?,"candidate":candidate,"selection":q.selection,"started":wall(),
            "operator":q.operator.is_some(),"status":"proposed","terminal":!active,"policy_recency_pending":active&&candidate.starts_with("hunt:")&&q.selection["version"].is_string()&&!self.frozen(),"tool_call":q.tool});
        put(&tx, "episode", &a, &episode)?;
        let reply = if let Some(r) = q.operator {
            self.supervisor().finish(r, active.then_some(&a))?
        } else {
            json!({"status":if active{"persisted_for_send"}else{"shadow"},"reason":if active{"queued"}else{"shadow_mode"},"action_id":a})
        };
        tx.commit()?;
        self.emit(b,"intent",json!({"intent":intent,"decision_id":decision_id,"operator":q.operator.is_some(),"mode":if active{"active"}else{"shadow"}}),Some(&format!("intent:{a}")));
        self.emit(b,"decision",json!({"phase":"admission","status":reply["status"],"reason":reply["reason"],"candidate":candidate,"decision_id":decision_id,"action_id":a}),None);
        if active {
            self.traces.begin_action(&intent);
            if !self.endpoint.send(&intent) {
                self.emit(
                    b,
                    "lifecycle",
                    json!({"phase":"send_failed","action_id":a,"packet_type":"intent"}),
                    None,
                );
            }
        }
        Ok(reply)
    }

    pub(super) fn outcome(&mut self, o: Value) -> Result<()> {
        let b = number(&o["bot_id"]);
        let key = b.to_string();
        let action = text(&o["action_id"]);
        let status = text(&o["status"]);
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let Some(mut e) = get::<Value>(&tx, "episode", action)? else {
            return Ok(());
        };
        if e["world"] != o["world"] || e["bot"] != b || e["terminal"] == true {
            return Ok(());
        }
        self.traces.action_receipt(&o);
        let terminal = !matches!(status, "accepted" | "running");
        let interrupted = matches!(status, "cancelled" | "expired" | "rejected");
        for k in ["status", "metrics", "reason"] {
            e[k] = o[k].clone()
        }
        e["terminal"] = json!(terminal);
        let ctx = text(&e["context"]).to_owned();
        let candidate = text(&e["candidate"]).to_owned();
        let mut p = policy(&tx, b, &ctx)?;
        if e["policy_recency_pending"] == true
            && matches!(status, "accepted" | "running" | "completed")
        {
            if !self.frozen() {
                p.recent.confirm(&candidate, wall())?;
                put(&tx, "recent", &key, &p.recent)?;
            }
            e["policy_recency_pending"] = json!(false);
        }
        if terminal
            && !self.frozen()
            && (candidate.starts_with("hunt:") || candidate == "resupply")
            && let Some(reward) = learning::episode_reward(
                status,
                &serde_json::from_value(o["metrics"].clone())?,
                &candidate,
            )
        {
            p.learn(&candidate, reward, wall())?;
            put(
                &tx,
                "policy",
                &format!("{b}:{ctx}"),
                &json!({"version":"bandit-v1","actions":p.actions}),
            )?;
            e["reward"] = json!(reward);
        }
        put(&tx, "episode", action, &e)?;
        self.supervisor().outcome(&o)?;
        if terminal {
            if interrupted
                && get::<Value>(&tx, "activity_recent", &key)?
                    .is_some_and(|r| r["action_id"] == action)
            {
                remove(&tx, "activity_recent", &key)?;
            }
            remove(&tx, "pending", action)?;
            if let Some(mut plan) =
                get::<Value>(&tx, "plan", &key)?.filter(|p| p["action_id"] == action)
            {
                plan["outcomes"]
                    .as_array_mut()
                    .ok_or("invalid plan")?
                    .push(o.clone());
                if status == "completed" {
                    plan["last_confirmed_step"] = o.clone();
                }
                if interrupted {
                    archive(&tx, b, plan, "paused", text(&o["reason"]))?;
                } else if number(&plan["remaining"]) == 0 {
                    archive(&tx, b, plan, "step_limit", "step_limit")?;
                } else {
                    let failures = number(&plan["failures"]) + u64::from(status == "failed");
                    plan["failures"] = json!(failures);
                    if failures >= 2 {
                        archive(&tx, b, plan, "paused", "repeated_failure")?;
                    } else {
                        plan["phase"] = json!("ready");
                        put(&tx, "plan", &key, &plan)?;
                    }
                }
            }
        } else if let Some(mut pending) = get::<Value>(&tx, "pending", action)? {
            pending["status"] = json!(status);
            pending["at"] = json!(mono());
            put(&tx, "pending", action, &pending)?;
        }
        tx.commit()?;
        if terminal
            && !self.frozen()
            && e["tool_call"]
                .as_object()
                .is_some_and(|obj| !obj.is_empty())
            && self.live.contains_key(&b)
        {
            self.submit(
                b,
                "reflection",
                Value::Null,
                json!({"tool":e["tool_call"],"outcome":o}),
                None,
            )?;
        }
        Ok(())
    }
}
