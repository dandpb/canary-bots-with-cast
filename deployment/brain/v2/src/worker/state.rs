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
    let parsed: Observation = serde_json::from_value(o.clone())?;
    Ok(
        if !parsed.actions.is_empty() && parsed.actions.iter().all(|a| a.action == "travel") {
            parsed.travel_context()
        } else {
            session::context(&parsed)
        },
    )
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
    // A durable proposal survives process restarts, but its prior authority
    // does not. Without a matching active observation only ask for the receipt.
    fn can_retry(&self, pending: &Value) -> bool {
        let intent = &pending["intent"];
        if !self.active() || self.cfg["provider"] == "native" {
            return false;
        }
        let b = number(&intent["bot_id"]);
        let Some(live) = self.live.get(&b) else {
            return false;
        };
        let o = &live.snapshot;
        let party = leader(o) > 0;
        let solo = o["autonomous"] == true && o["party"].is_null();
        if solo
            && intent["candidate_id"] == "retreat"
            && pending["retry_retreat"] != true
            && !self
                .supervisor()
                .offers(o, false)
                .is_ok_and(|s| offered(&s, "retreat"))
        {
            return false;
        }
        if travel::destination(text(&intent["candidate_id"])).is_some()
            && (!solo
                || live.awake
                || !self
                    .supervisor()
                    .offers(o, false)
                    .is_ok_and(|s| offered(&s, text(&intent["candidate_id"]))))
        {
            return false;
        }
        let admitted = self.roster.contains(&b)
            || (self.cfg["dynamic_human_party"] == true && party)
            || (self.cfg["awake_autonomy"] == true && live.awake && solo);
        admitted
            && (party || solo)
            && o["mode"] == "active"
            && o["bot"]["alive"] == true
            && ["world", "lease", "objective_generation"]
                .iter()
                .all(|k| intent[*k] == o[*k])
            && self.game_now() <= number(&intent["expires_ms"]) as f64
            && offered(o, text(&intent["candidate_id"]))
    }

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
                && intent["action_id"] == key
                && self.can_retry(&pending)
            {
                self.send_pending(intent);
                pending["attempts"] = json!(attempts + 1);
            } else {
                self.send_pending(&json!({"version":1,"type":"query","world":self.world,"action_id":key,"bot_id":intent["bot_id"]}));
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
        if travel::destination(q.candidate).is_some()
            && (q.awake != Some(false)
                || !matches!(q.source, "policy" | "local_policy")
                || !latest["party"].is_null()
                || o["bot"]["town_id"] != latest["bot"]["town_id"])
        {
            return Ok(Err("candidate_no_longer_eligible"));
        }
        if latest["bot"]["alive"] != true {
            return Ok(Err("bot_unavailable"));
        }
        if o["bot"]["position"][2] != latest["bot"]["position"][2] {
            return Ok(Err("floor_changed"));
        }
        let mut expires = u64::MAX;
        for (s, reason) in [
            (o, "unknown_candidate"),
            (latest, "candidate_no_longer_eligible"),
        ] {
            let Some(a) = list(&s["actions"]).iter().find(|a| a["id"] == q.candidate) else {
                return Ok(Err(reason));
            };
            expires = expires.min(
                number(&s["captured_ms"])
                    .checked_add(number(&a["ttl_ms"]))
                    .ok_or("invalid deadline")?,
            );
        }
        if self.game_now().max(number(&latest["captured_ms"]) as f64) > expires as f64 {
            return Ok(Err("expired"));
        }
        let offers = self
            .supervisor()
            .offers(latest, q.operator.is_some_and(|r| r.retry_retreat))?;
        if latest["autonomous"] == true
            && leader(latest) == 0
            && ((q.operator.is_none() && self.supervisor().managed(b)?)
                || !offered(&offers, q.candidate))
        {
            return Ok(Err("blocked_by_supervision"));
        }
        if let Some(awake) = q.awake
            && !offered(&self.automatic(offers, awake), q.candidate)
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
        self.emit(
            b,
            "proposal",
            json!({
                "decision_id":decision_id, "source":q.source, "candidate":candidate,
                "selection":q.selection, "observation_sequence":o["sequence"], "world":o["world"]
            }),
            None,
        );

        // Operator replies describe the control request, not the outcome of
        // admission. Keep replay statuses independent of that response shape.
        let finish = |worker: &mut Self,
                      status: &str,
                      reason: &str,
                      action: Option<&str>|
         -> Result<Value> {
            let latest = worker.live.get(&b).map(|l| &l.snapshot["sequence"]);
            let mut event = json!({
                "phase":"admission", "decision_id":decision_id, "candidate":candidate,
                "source":q.source, "world":o["world"], "observation_sequence":o["sequence"],
                "latest_sequence":latest, "status":status, "reason":reason
            });
            let mut result = json!({"status":status,"reason":reason});
            if let Some(key) = action {
                event["action_id"] = json!(key);
                result["action_id"] = json!(key);
            }
            worker.emit(b, "decision", event, None);
            if action.is_none()
                && let Some(request) = q.operator
            {
                return worker.supervisor().finish(request, None);
            }
            Ok(result)
        };
        let expires = match self.check(&q)? {
            Err(reason) => return finish(self, "vetoed", reason, None),
            Ok(e) => e,
        };
        if candidate == "continue" {
            return finish(self, "continue", "no_new_command", None);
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
                return finish(self, "vetoed", "pending_limit", None);
            }
            if q.awake.is_some()
                && pending.iter().any(|(_, p)| {
                    ["bot_id", "lease", "objective_generation", "candidate_id"]
                        .iter()
                        .all(|k| intent[*k] == p["intent"][*k])
                })
            {
                drop(tx);
                return finish(self, "vetoed", "already_pending", None);
            }
            let remaining = (expires as f64 - self.game_now()) / 1000.;
            if remaining < 0. {
                drop(tx);
                return finish(self, "vetoed", "expired", None);
            }
            let mut record = json!({"intent":intent,"attempts":1,"status":"proposed",
                "at":mono(),"local_expires_at":mono()+remaining});
            // Keep the last observed departure with its action, off the wire.
            let latest = &self.live[&b].snapshot;
            if candidate == "retreat" && latest["autonomous"] == true && latest["party"].is_null() {
                record["retreat_from"] = latest["bot"]["position"].clone();
                if q.operator.is_some_and(|r| r.retry_retreat) {
                    record["retry_retreat"] = json!(true);
                }
            }
            put(&tx, "pending", &a, &record)?;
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
        // Supervision and pending writes must still commit atomically.
        let operator_reply = q
            .operator
            .map(|r| self.supervisor().finish(r, active.then_some(a.as_str())))
            .transpose()?;
        tx.commit()?;
        let (mode, status, reason) = if active {
            ("active", "persisted_for_send", "queued")
        } else {
            ("shadow", "shadow", "shadow_mode")
        };
        let result = finish(self, status, reason, Some(&a))?;
        // The recorder strips the lease. Keep metadata off the wire packet.
        let mut event = intent.clone();
        event["decision_id"] = json!(decision_id);
        event["operator"] = json!(q.operator.is_some());
        event["mode"] = json!(mode);
        self.emit(b, "intent", event, Some(&format!("intent:{a}")));
        if active {
            self.traces.begin_action(&intent);
            self.send_pending(&intent);
        }
        Ok(operator_reply.unwrap_or(result))
    }

    fn send_pending(&mut self, packet: &Value) {
        if !self.endpoint.send(packet) {
            self.emit(
                number(&packet["bot_id"]),
                "lifecycle",
                json!({"phase":"send_failed","action_id":packet["action_id"],"packet_type":packet["type"]}),
                None,
            );
        }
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
            && (candidate.starts_with("hunt:")
                || candidate == "resupply"
                || candidate.starts_with("travel:"))
            && let Some(reward) = travel::reward(
                status,
                text(&o["reason"]),
                &serde_json::from_value(o["metrics"].clone())?,
                &candidate,
                &ctx,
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
        // A late query may confirm a past voyage. Correlate the original
        // intent now and check its accepted generation on the next packet.
        let arrival = if status == "completed"
            && e["reward"].is_number()
            && let Some(town) = travel::destination(&candidate)
            && let Some(pending) = get::<Value>(&tx, "pending", action)?
            && let intent = &pending["intent"]
            && intent["candidate_id"] == candidate
            && ["bot_id", "world", "action_id"]
                .iter()
                .all(|k| intent[*k] == o[*k])
            && let Some(generation) = intent["objective_generation"]
                .as_u64()
                .and_then(|n| n.checked_add(1))
        {
            Some(Arrival {
                world: text(&o["world"]).into(),
                town,
                generation,
                expires: mono() + 5.,
            })
        } else {
            None
        };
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
        if let Some(arrival) = arrival
            && let Some(live) = self.live.get_mut(&b)
        {
            live.arrival = Some(arrival);
        }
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

#[cfg(test)]
mod survival_tests;
#[cfg(test)]
mod travel_tests;

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn fixture(root: &Path) -> Result<Worker> {
        let state = root.join("state.db");
        let cfg = json!({"provider":"fake","state_file":state,"mode":"active"});
        let db = storage::open(&state)?;
        let traces = tracing::Tracer::default();
        let models = model::Pool::new(&cfg, 1, traces.clone())?;
        let recorder = Recorder::new(
            &json!({"path":root.join("replay.db"),"namespace":"demo","queue_size":64}),
            &[
                json!({"run_id":"demo:7","lineage":"x","bot_id":7,"synthetic":true,"provider":"fake"}),
            ],
        )?;
        Ok(Worker {
            cfg,
            db,
            endpoint: Endpoint::bind(&root.join("ipc"))?,
            roster: HashSet::from([7]),
            max_bots: 1,
            live: HashMap::new(),
            world: "local".into(),
            messages: VecDeque::new(),
            offset: 1000. - mono() * 1000.,
            next_model: 0.,
            rng: StdRng::seed_from_u64(1),
            models,
            tasks: HashMap::new(),
            recorder: Some(recorder),
            traces,
            stops: Stops::default(),
            closed: false,
            bridge: true,
            operator: None,
        })
    }

    fn return_home(
        w: &mut Worker,
        peer: &UnixDatagram,
        town: Option<u32>,
        elapsed: f64,
    ) -> Result<Value> {
        let mut o = json!({
            "version":1, "type":"observation", "world":"local","mode":"active",
            "autonomous":true,"party":null,"lease":"solo","sequence":1,"objective_generation":1,
            "captured_ms":1000,"nearby":[],"messages":[],
            "bot":{"id":7,"name":"Test","level":80,"vocation":1,"state":"IDLE",
                "position":[93,105,7],"health":80,"mana":70,"xp":100,"potions":40,
                "alive":true,"objective":"follow","objective_running":false,"objective_defeats":0},
            "actions":[{"id":"continue","action":"continue","description":"wait","ttl_ms":1500},
                       {"id":"hold","action":"hold","description":"hold","ttl_ms":1500},
                       {"id":"retreat","action":"retreat","description":"home","ttl_ms":1500}]
        });
        if let Some(town) = town {
            o["bot"]["town_id"] = json!(town);
        }
        let mut buf = [0; MAX_PACKET];
        w.observe(o.clone())?;
        let n = peer.recv(&mut buf)?;
        let first: Value = serde_json::from_slice(&buf[..n])?;
        assert_eq!(first["candidate_id"], "retreat");
        assert!(first.get("retreat_from").is_none());
        o["objective_generation"] = json!(2);
        o["lease"] = json!("solo2");
        o["bot"]["objective_running"] = json!(true);
        o["bot"]["objective"] = json!("retreat");
        o["bot"]["position"] = json!([103, 100, 7]);
        o["sequence"] = json!(2);
        w.observe(o.clone())?;
        w.outcome(json!({"bot_id":7,"world":"local","action_id":first["action_id"],"status":"completed",
            "reason":"temple_reached","metrics":{"retreat_arrived":1,"retreat_protected":1,"elapsed_seconds":elapsed,
            "retreat_x":103,"retreat_y":100,"retreat_z":7,"temple_x":100,"temple_y":100,"temple_z":7}}))?;
        o["bot"]["objective_running"] = json!(false);
        o["bot"]["objective"] = json!("follow");
        Ok(o)
    }

    #[test]
    fn thais_idle_walk_sends_nothing_but_danger_still_authorizes_a_retreat() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        let peer = UnixDatagram::bind(&w.endpoint.peer)?;
        peer.set_nonblocking(true)?;
        let mut o = return_home(&mut w, &peer, Some(8), 13.512)?;
        let mut buf = [0; MAX_PACKET];
        o["sequence"] = json!(3);
        o["bot"]["position"] = json!([85, 94, 6]);
        w.live.get_mut(&7).unwrap().decision.as_mut().unwrap().1 -= 2.;
        w.observe(o.clone())?;
        assert_eq!(
            peer.recv(&mut buf).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        // A drop from 80% to 79% stays in the same health bucket.
        o["sequence"] = json!(4);
        o["bot"]["health"] = json!(79);
        w.live.get_mut(&7).unwrap().decision.as_mut().unwrap().1 -= 2.;
        w.observe(o.clone())?;
        let n = peer.recv(&mut buf)?;
        let intent: Value = serde_json::from_slice(&buf[..n])?;
        assert_eq!(intent["candidate_id"], "retreat");
        let key = text(&intent["action_id"]);
        let mut pending = get::<Value>(&w.db, "pending", key)?.unwrap();
        pending["at"] = json!(mono() - 0.6);
        put(&w.db, "pending", key, &pending)?;
        o["sequence"] = json!(5);
        o["bot"]["health"] = json!(80);
        w.observe(o)?;
        w.reconcile()?;
        let n = peer.recv(&mut buf)?;
        let query: Value = serde_json::from_slice(&buf[..n])?;
        assert_eq!(query["type"], "query");
        assert_eq!(query["action_id"], key);
        Ok(())
    }

    #[test]
    fn thais_idle_walk_blocks_a_late_decision_but_keeps_manual_retry() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        let peer = UnixDatagram::bind(&w.endpoint.peer)?;
        peer.set_nonblocking(true)?;
        let mut o = return_home(&mut w, &peer, Some(8), 14.)?;
        o["sequence"] = json!(3);
        o["bot"]["position"] = json!([85, 94, 6]);
        w.observe(o.clone())?;
        let mut stale = o.clone();
        stale["bot"]["health"] = json!(79);
        let result = w.apply(Proposal {
            snapshot: &stale,
            decision_id: None,
            candidate: "retreat",
            source: "model",
            selection: Value::Null,
            tool: Value::Null,
            operator: None,
            awake: Some(false),
        })?;
        assert_eq!(result["reason"], "blocked_by_supervision");
        let supervision::Decision::Send(req) =
            w.supervisor().command(7, "retreat", &Value::Null)?
        else {
            panic!()
        };
        assert_eq!(w.intervene(req)?["status"], "requested");
        let mut buf = [0; MAX_PACKET];
        let n = peer.recv(&mut buf)?;
        let intent: Value = serde_json::from_slice(&buf[..n])?;
        assert_eq!(intent["candidate_id"], "retreat");
        assert!(intent.get("retry_retreat").is_none());
        let key = text(&intent["action_id"]);
        let mut pending = get::<Value>(&w.db, "pending", key)?.unwrap();
        pending["at"] = json!(mono() - 0.6);
        put(&w.db, "pending", key, &pending)?;
        w.reconcile()?;
        let n = peer.recv(&mut buf)?;
        assert_eq!(serde_json::from_slice::<Value>(&buf[..n])?, intent);
        Ok(())
    }

    #[test]
    fn short_retreat_does_not_recall_idle_walkers_back_at_their_departure() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        let peer = UnixDatagram::bind(&w.endpoint.peer)?;
        peer.set_nonblocking(true)?;
        let mut o = return_home(&mut w, &peer, None, 5.106)?;
        let mut buf = [0; MAX_PACKET];
        // Krailos idle walk crossed the six-tile radius at (-7, +5).
        for (sequence, position) in [(3, [104, 100, 7]), (4, [93, 105, 7]), (5, [90, 105, 7])] {
            o["bot"]["position"] = json!(position);
            o["sequence"] = json!(sequence);
            w.live.get_mut(&7).unwrap().decision.as_mut().unwrap().1 -= 6.;
            w.observe(o.clone())?;
            match peer.recv(&mut buf) {
                Err(e) => assert_eq!(e.kind(), std::io::ErrorKind::WouldBlock),
                Ok(n) => {
                    let packet: Value = serde_json::from_slice(&buf[..n])?;
                    panic!("unexpected {} at {position:?}", packet["candidate_id"]);
                }
            }
        }
        // Same native offers and health bucket, well inside the 60s dedup interval.
        w.live.get_mut(&7).unwrap().decision.as_mut().unwrap().1 -= 2.;
        o["bot"]["position"] = json!([89, 105, 7]);
        o["sequence"] = json!(6);
        w.observe(o)?;
        let n = peer.recv(&mut buf)?;
        let away: Value = serde_json::from_slice(&buf[..n])?;
        assert_eq!(away["candidate_id"], "retreat");
        assert_eq!(away["observation_sequence"], 6);
        Ok(())
    }

    #[test]
    fn replay_correlates_each_admission_and_keeps_metadata_off_wire() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        let peer = UnixDatagram::bind(&w.endpoint.peer)?;
        peer.set_read_timeout(Some(Duration::from_secs(1)))?;
        let o = json!({
            "world":"local","mode":"active","autonomous":true,"lease":"private",
            "sequence":11,"objective_generation":2,"captured_ms":1000,
            "bot":{"id":7,"name":"Test","level":80,"vocation":1,"state":"awake",
                   "position":[100,100,7],"health":90,"mana":70,"xp":100,"potions":4,
                   "alive":true,"objective_running":false,"objective_defeats":0},
            "actions":[{"id":"continue","action":"continue","description":"wait","ttl_ms":30000},
                       {"id":"hold","action":"hold","description":"hold","ttl_ms":30000},
                       {"id":"resupply","action":"resupply","description":"stock","ttl_ms":30000}]
        });
        let mut latest = o.clone();
        latest["sequence"] = json!(12);
        w.live.insert(
            7,
            Live {
                snapshot: latest.clone(),
                seen: mono(),
                awake: false,
                order: Value::Null,
                decision: None,
                arrival: None,
                pressure: survival::Pressure::default(),
            },
        );
        let propose = |worker: &mut Worker, key: &str, candidate: &str| {
            worker.apply(Proposal {
                snapshot: &o,
                decision_id: Some(key),
                candidate,
                source: "model",
                selection: Value::Null,
                tool: Value::Null,
                operator: None,
                awake: (candidate == "resupply").then_some(false),
            })
        };
        assert_eq!(propose(&mut w, "wait", "continue")?["status"], "continue");
        assert_eq!(
            propose(&mut w, "missing", "hunt:3")?["reason"],
            "unknown_candidate"
        );
        w.cfg["mode"] = json!("shadow");
        assert_eq!(propose(&mut w, "offline", "resupply")?["status"], "shadow");
        w.cfg["mode"] = json!("active");
        let sent = propose(&mut w, "active", "resupply")?;
        assert_eq!(sent["status"], "persisted_for_send");
        let mut buf = [0; MAX_PACKET];
        let len = peer.recv(&mut buf)?;
        let wire: Value = serde_json::from_slice(&buf[..len])?;
        assert_eq!(wire["lease"], "private");
        assert_eq!(wire["action_id"], sent["action_id"]);
        for key in ["mode", "operator", "decision_id"] {
            assert!(wire.get(key).is_none())
        }
        assert_eq!(
            propose(&mut w, "duplicate", "resupply")?["reason"],
            "already_pending"
        );
        w.offset += 31_000.;
        assert_eq!(propose(&mut w, "stale", "resupply")?["reason"], "expired");
        w.offset -= 31_000.;
        w.supervisor().observe(&latest)?;
        let supervision::Decision::Send(req) = w.supervisor().command(7, "pause", &Value::Null)?
        else {
            panic!()
        };
        // The operator sees "requested", the replay sees "persisted_for_send".
        for n in 0..23 {
            put(
                &w.db,
                "pending",
                &format!("other-{n}"),
                &json!({"intent":{"bot_id":8}}),
            )?;
        }
        assert_eq!(
            propose(&mut w, "full", "resupply")?["reason"],
            "pending_limit"
        );
        remove(&w.db, "pending", "other-0")?;
        assert_eq!(w.intervene(req)?["status"], "requested");

        assert!(w.recorder.as_mut().unwrap().close(Duration::from_secs(5)));
        let replay = recording::ReplayReader::open(root.path().join("replay.db"))?;
        let events = replay.all_events("demo:7")?;
        let counts = &replay.summary("demo:7")?["metrics"]["admission_outcomes"];
        assert_eq!(
            *counts,
            json!({"unknown":0,"shadow":1,"persisted_for_send":2,"vetoed":4,"continue":1})
        );
        let relevant = events
            .iter()
            .filter(|e| matches!(text(&e["kind"]), "proposal" | "intent" | "decision"))
            .collect::<Vec<_>>();
        let mut stream = relevant.into_iter();
        while let Some(proposal) = stream.next() {
            assert_eq!(proposal["kind"], "proposal");
            let event = stream.next().unwrap();
            assert_eq!(event["kind"], "decision");
            let result = &event["data"];
            assert_eq!(result["phase"], "admission");
            assert_eq!(result["latest_sequence"], 12);
            for key in [
                "decision_id",
                "candidate",
                "source",
                "world",
                "observation_sequence",
            ] {
                assert_eq!(result[key], proposal["data"][key]);
            }
            if matches!(text(&result["status"]), "shadow" | "persisted_for_send") {
                let event = stream.next().unwrap();
                assert_eq!(event["kind"], "intent");
                let data = &event["data"];
                assert_eq!(data["action_id"], result["action_id"]);
                assert_eq!(data["candidate_id"], result["candidate"]);
                assert_eq!(data["decision_id"], result["decision_id"]);
                assert_eq!(data["operator"], result["source"] == "operator");
                assert!(data.get("intent").is_none() && data.get("lease").is_none());
            } else {
                assert!(result.get("action_id").is_none());
            }
        }
        Ok(())
    }

    #[test]
    fn retry_requires_current_admission_and_otherwise_only_queries() -> Result<()> {
        let root = tempfile::tempdir()?;
        let mut w = fixture(root.path())?;
        let peer = UnixDatagram::bind(&w.endpoint.peer)?;
        peer.set_read_timeout(Some(Duration::from_secs(1)))?;
        for (case, resend) in [
            ("active", true),
            ("shadow", false),
            ("native", false),
            ("removed", false),
            ("server_shadow", false),
            ("stale_lease", false),
            ("unobserved", false),
            ("dynamic", true),
            ("awake", true),
            ("expired", false),
            ("lost_offer", false),
        ] {
            let intent = json!({"version":1,"type":"intent","world":"local","bot_id":7,
                "action_id":case,"candidate_id":"resupply","objective_generation":1,
                "lease":"a","observation_sequence":10,"expires_ms":if case=="expired"{1000}else{31000}});
            let mut observation = json!({"mode":"active","world":"local","lease":"a","objective_generation":1,
                "autonomous":true,"bot":{"id":7,"alive":true},"actions":[{"id":"resupply"}]});
            w.cfg["mode"] = json!(if case == "shadow" { "shadow" } else { "active" });
            w.cfg["provider"] = json!(if case == "native" { "native" } else { "fake" });
            w.cfg["dynamic_human_party"] = json!(case == "dynamic");
            w.cfg["awake_autonomy"] = json!(case == "awake");
            w.roster = if matches!(case, "removed" | "dynamic" | "awake") {
                HashSet::new()
            } else {
                HashSet::from([7])
            };
            match case {
                "server_shadow" => observation["mode"] = json!("shadow"),
                "stale_lease" => observation["lease"] = json!("b"),
                "dynamic" => observation["party"] = json!({"leader_id":42}),
                "lost_offer" => observation["actions"] = json!([]),
                _ => (),
            }
            w.live.clear();
            if case != "unobserved" {
                w.live.insert(
                    7,
                    Live {
                        snapshot: observation,
                        seen: mono(),
                        awake: case == "awake",
                        order: Value::Null,
                        decision: None,
                        arrival: None,
                        pressure: survival::Pressure::default(),
                    },
                );
            }
            put(
                &w.db,
                "pending",
                case,
                &json!({"intent":intent,"status":"proposed","attempts":1,
                "at":mono()-1.,"local_expires_at":mono()+30.}),
            )?;
            w.reconcile()?;
            let mut buf = [0; MAX_PACKET];
            let n = peer.recv(&mut buf)?;
            let packet: Value = serde_json::from_slice(&buf[..n])?;
            let updated = get::<Value>(&w.db, "pending", case)?.unwrap();
            if resend {
                assert_eq!(packet, intent, "{case}");
                assert_eq!(updated["attempts"], 2);
            } else {
                assert_eq!(
                    packet,
                    json!({"version":1,"type":"query","world":"local","action_id":case,"bot_id":7}),
                    "{case}"
                );
                assert_eq!(updated["status"], "querying");
                assert_eq!(updated["attempts"], 1);
            }
            remove(&w.db, "pending", case)?;
        }
        assert!(w.recorder.as_mut().unwrap().close(Duration::from_secs(5)));
        Ok(())
    }
}
