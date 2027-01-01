use super::*;
use crate::learning::{Draw, Policy};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
pub(super) struct Live {
    pub snapshot: Value,
    pub received: f64,
    since: f64,
    navigation_since: f64,
    origin: Value,
    last_retreat_seen: f64,
    last_sample: Option<f64>,
    next_slot: u16,
}

fn nearby(s: &Value) -> bool {
    s["nearby"].as_array().is_some_and(|v| !v.is_empty())
}
fn navigating(s: &Value) -> bool {
    s["bot"]["objective_running"] == true && s["bot"]["objective"] == "retreat"
}
impl Live {
    fn diagnosis(&self, now: f64) -> &'static str {
        let s = &self.snapshot;
        if now - self.received > 3. {
            "stale"
        } else if navigating(s) && now - self.navigation_since >= 300. {
            "retreat_stalled"
        } else if nearby(s) {
            "combat"
        } else if now - self.since >= 300.
            && s["bot"]["objective_running"] == true
            && s["bot"]["objective"] != "hold"
        {
            "stalled"
        } else {
            "observing"
        }
    }
}

impl Supervisor<'_> {
    fn progress(&self, s: &Value, bot: u64) -> Result<Live> {
        let now = self.at;
        let b = &s["bot"];
        let pos = &b["position"];
        let mut live = self.live(bot)?.unwrap_or_else(|| Live {
            snapshot: Value::Null,
            received: now,
            since: now,
            navigation_since: now,
            origin: pos.clone(),
            last_retreat_seen: 0.,
            last_sample: None,
            next_slot: 0,
        });
        let old = &live.snapshot["bot"];
        let gap =
            live.snapshot["world"] != s["world"] || !(0.0..=10.0).contains(&(now - live.received));
        let defeats = b["objective_defeats"].as_u64().unwrap_or(0);
        if gap
            || old["position"] != *pos
            || old["xp"] != b["xp"]
            || defeats > old["objective_defeats"].as_u64().unwrap_or(0)
        {
            live.since = now;
        }
        // Combat may continue while navigation is stuck. Keep a separate
        // clock for displacement, even across brief retreat renewals.
        if gap
            || !guards::close(&live.origin, pos)
            || (b["objective"] == "retreat"
                && old["objective"] != "retreat"
                && now - live.last_retreat_seen > 60.)
        {
            live.navigation_since = now;
            live.origin = pos.clone();
        }
        if b["objective"] == "retreat" {
            live.last_retreat_seen = now;
        }
        if live.last_sample.is_none_or(|t| now - t >= 5.) {
            remember(
                self.db,
                "sample",
                &format!("{bot}:{}", live.next_slot),
                &json!({"at":now,"position":pos,"xp":b["xp"],"health":b["health"],"defeats":defeats,"objective":b["objective"]}),
            )?;
            live.next_slot = (live.next_slot + 1) % 360;
            live.last_sample = Some(now);
        }
        live.snapshot = s.clone();
        live.received = now;
        remember(self.db, "live", &bot.to_string(), &live)?;
        Ok(live)
    }
    pub fn samples(&self, bot: u64) -> Result<Vec<Value>> {
        ensure_live(self.db)?;
        let mut stmt = self.db.prepare_cached(
            "SELECT data FROM temp.supervisor WHERE kind='sample' AND key GLOB ?
             ORDER BY json_extract(data,'$.at')",
        )?;
        let rows = stmt.query_map([format!("{bot}:*")], |r| r.get::<_, String>(0))?;
        rows.map(|r| Ok(serde_json::from_str(&r?)?)).collect()
    }
    pub fn observe(&self, s: &Value) -> Result<Option<Request>> {
        self.observe_with(
            s,
            0.15,
            Draw {
                explore: rand::random(),
                pick: rand::random(),
            },
        )
    }
    pub fn observe_with(&self, s: &Value, epsilon: f64, draw: Draw) -> Result<Option<Request>> {
        let bot = bot_id(s)?;
        let live = self.progress(s, bot)?;
        let b = &s["bot"];
        if !solo(s) || b["alive"] != true {
            return Ok(None);
        }
        let mut state = self.state(bot)?;
        if !state["world"].is_null() && state["world"] != s["world"] {
            if state["phase"] != "idle" {
                guards::fail(&mut state, "world_changed");
            }
            state["world"] = s["world"].clone();
            self.save(bot, &state)?;
        }
        if state["phase"] == "waiting_hold" || state["phase"] == "waiting_action" {
            if self.at - state["sent_at"].as_f64().unwrap_or(self.at) > 12. {
                guards::fail(&mut state, "ack_timeout");
                self.save(bot, &state)?;
                self.event(
                    bot,
                    "failure",
                    "Sem confirmação do servidor; recuperação interrompida.",
                    json!({}),
                )?;
            }
            return Ok(None);
        }
        let active = self.active && s["mode"] == "active";
        if state["paused"] == true {
            let renew = active
                && state["phase"] != "failed"
                && self.at >= number(&state["next_hold"])
                && offered(s, "hold");
            return Ok(renew.then(|| Request::new(s.clone(), "hold", Purpose::Renew)));
        }
        if state["phase"] == "choose" {
            if !active
                || (b["objective"] == "hold"
                    && s["objective_generation"].as_u64() <= state["generation"].as_u64())
            {
                return Ok(None);
            }
            let request = self.choose(s, bot, epsilon, draw)?;
            if request.is_none() && (b["objective"] != "hold" || b["objective_running"] != true) {
                state["phase"] = "idle".into();
                self.save(bot, &state)?;
                self.event(
                    bot,"waiting",
                    "Nenhuma rota alternativa disponível; autonomia retomada com as restrições atuais.",
                    json!({}),
                )?;
            }
            return Ok(request);
        }
        let stuck = navigating(s) && self.at - live.navigation_since >= 300.;
        if stuck && self.at - number(&state["last_navigation_alert"]) >= 300. {
            state["last_navigation_alert"] = self.at.into();
            self.save(bot, &state)?;
            self.event(
                bot,
                "retreat_stall",
                "Retirada sem avanço de posição por cinco minutos, mesmo que haja combate ou XP.",
                json!({}),
            )?;
        }
        let working = b["objective_running"] == true
            && (stuck || b["objective"] == "hunt" || b["objective"] == "resupply");
        if working && self.at - live.since >= 300. && self.at - number(&state["last_alert"]) >= 300.
        {
            state["last_alert"] = self.at.into();
            self.save(bot, &state)?;
            self.event(
                bot,
                "stall",
                "Cinco minutos sem movimento, XP ou novos abates; verificar a tarefa.",
                json!({}),
            )?;
            if state["automatic"] != false
                && !nearby(s)
                && number(&b["health"]) >= 80.
                && self.at - number(&state["last_recovery"]) >= 600.
                && recent(&state["automatic_recoveries"], self.at).len() < 2
            {
                if stuck {
                    self.block_retreat(&mut state, s, &Value::Null);
                    self.save(bot, &state)?;
                }
                if active && offered(s, "hold") {
                    let previous = self.current_candidate(bot, &s["world"])?;
                    return Ok(Some(Request::new(
                        s.clone(),
                        "hold",
                        Purpose::Recover {
                            automatic: true,
                            previous,
                        },
                    )));
                }
                self.waiting(bot)?;
            }
        }
        Ok(None)
    }

    fn choose(&self, s: &Value, bot: u64, epsilon: f64, draw: Draw) -> Result<Option<Request>> {
        let offers = self.offers(s, false)?;
        let retreat = offered(&offers, "retreat");
        let request = |candidate: &str| Request::new(s.clone(), candidate, Purpose::Choose);
        if number(&s["bot"]["health"]) < 80. && retreat {
            return Ok(Some(request("retreat")));
        }
        if offered(&offers, "resupply") && number(&s["bot"]["potions"]) < 20. {
            return Ok(Some(request("resupply")));
        }
        let hunts = offers["actions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["action"] == "hunt")
            .filter_map(|v| v["id"].as_str())
            .collect::<Vec<_>>();
        if hunts.is_empty() {
            return Ok(retreat.then(|| request("retreat")));
        }
        let b = &s["bot"];
        let context = format!(
            "v1:{}:{}:1:{}:{}:{}",
            b["level"].as_u64().unwrap_or(0) / 50,
            b["vocation"],
            b["position"][2],
            b["position"][0].as_i64().unwrap_or(0).div_euclid(128),
            b["position"][1].as_i64().unwrap_or(0).div_euclid(128)
        );
        let policy = Policy {
            actions: serde_json::from_value(self.actions(bot, &context)?)?,
            recent: get(self.db, "recent", &bot.to_string())?.unwrap_or_default(),
        };
        let choice = policy.choose(&hunts, None, epsilon, self.at, draw)?;
        let mut r = request(&choice.candidate_id);
        r.selection = Some(
            json!({"version":choice.version,"probability":choice.probability,"exploring":choice.exploring,"offered":hunts}),
        );
        r.source = "recovery_policy";
        Ok(Some(r))
    }
    pub fn events(&self, bot: u64) -> Result<Vec<Value>> {
        let mut seen = std::collections::HashSet::new();
        Ok(self
            .rows("operator_event", bot, 200)?
            .into_iter()
            .filter(|r| {
                r["kind"] != "outcome" || seen.insert((r["action_id"].clone(), r["text"].clone()))
            })
            .take(30)
            .map(|mut r| {
                if let Some(m) = r.as_object_mut() {
                    m.remove("id");
                }
                r
            })
            .collect())
    }
    pub fn view(&self) -> Result<Value> {
        ensure_live(self.db)?;
        let mut stmt = self
            .db
            .prepare("SELECT data FROM temp.supervisor WHERE kind='live' ORDER BY rowid")?;
        let mut bots = Vec::new();
        for row in stmt.query_map([], |r| r.get::<_, String>(0))? {
            let live: Live = serde_json::from_str(&row?)?;
            let s = &live.snapshot;
            if s["autonomous"] != true {
                continue;
            }
            let bot = bot_id(s)?;
            let state = self.state(bot)?;
            let mut b = s["bot"].clone();
            b["world"] = s["world"].clone();
            b["observation_age"] =
                (((self.at - live.received) * 100.).round_ties_even() / 100.).into();
            b["no_progress_seconds"] = ((self.at - live.since).round_ties_even() as i64).into();
            b["no_navigation_progress_seconds"] =
                ((self.at - live.navigation_since).round_ties_even() as i64).into();
            b["diagnosis"] = live.diagnosis(self.at).into();
            b["candidate"] = json!(self.current_candidate(bot, &s["world"])?);
            // The dashboard presents the explicit operator command, which
            // can retry a native retreat even when automatic recall is blocked.
            b["actions"] = self.offers(s, true)?["actions"].take();
            b["avoided"] = self.avoided(s, &state).into();
            b["control"] = state;
            b["history"] = self.samples(bot)?.into();
            b["chat"] = self.entries(bot)?.into();
            b["notes"] = self.rows("guidance", bot, 100)?.into();
            b["events"] = self.events(bot)?.into();
            let mut episodes = self.rows("episode", bot, 60)?;
            episodes.truncate(12);
            b["episodes"] = episodes.into();
            bots.push(b);
        }
        Ok(json!({"at":self.at,"mode":if self.active {"active"} else {"shadow"},"bots":bots}))
    }
}
