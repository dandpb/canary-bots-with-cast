//! Bounded human orders in the private replay. The caller supplies recorded model outputs.
use crate::{
    Intent, Observation, admission, dialogue, pending,
    session::{self, Result, get, put},
};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Turn {
    at: f64,
    snapshot: Observation,
    latest: Observation,
    game_ms: u64,
    message_id: String,
    response: Value,
    classifier: Option<Classifier>,
    #[serde(default)]
    frozen: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Classifier {
    Standard,
    Decision2,
}

#[derive(Serialize, Deserialize)]
struct Plan {
    id: String,
    world: String,
    leader: Option<u64>,
    text: String,
    started: f64,
    remaining: u8,
    failures: u8,
    ready: bool,
    action_id: String,
    outcomes: Vec<Value>,
}

fn archive(db: &Connection, bot: &str, plan: &Plan, reason: &str) -> Result<()> {
    put(
        db,
        "plan_history",
        &plan.action_id,
        &json!({"plan":plan,"reason":reason}),
    )?;
    db.execute("DELETE FROM records WHERE kind='plan' AND key=?", [bot])?;
    Ok(())
}

pub(crate) fn complete(
    db: &Connection,
    bot: u64,
    id: &str,
    status: &str,
    reason: &str,
    metrics: &HashMap<String, f64>,
) -> Result<()> {
    let key = bot.to_string();
    let Some(mut p) = get::<Plan>(db, "plan", &key)?.filter(|v| v.action_id == id && !v.ready)
    else {
        return Ok(());
    };
    p.outcomes
        .push(json!({"status":status,"reason":reason,"metrics":metrics,"action_id":id}));
    if matches!(status, "cancelled" | "expired" | "rejected") {
        return archive(db, &key, &p, reason);
    }
    if p.remaining == 0 {
        return archive(db, &key, &p, "step_limit");
    }
    if status == "failed" {
        p.failures += 1;
    }
    if p.failures >= 2 {
        return archive(db, &key, &p, "repeated_failure");
    }
    p.ready = true;
    put(db, "plan", &key, &p)
}

#[derive(Serialize, Deserialize, Default)]
struct History {
    at: f64,
    entries: Vec<Value>,
}

fn remember(db: &Connection, bot: u64, m: &admission::Message, reply: &str, at: f64) -> Result<()> {
    let key = format!("{bot}:{}", m.player_id);
    let mut h = get::<History>(db, "memory", &key)?
        .filter(|h| at - h.at < 86400.)
        .unwrap_or_default();
    h.at = at;
    h.entries.extend([
        json!({"speaker":"human","text":m.text}),
        json!({"speaker":"bot","text":reply}),
    ]);
    h.entries.drain(..h.entries.len().saturating_sub(8));
    put(db, "memory", &key, &h)
}

pub(crate) fn apply(db: &Connection, turn: Turn, replan: bool) -> Result<Value> {
    let Turn {
        at,
        snapshot: o,
        latest,
        game_ms,
        message_id,
        response,
        classifier,
        frozen,
    } = turn;
    if !o.valid_shadow() || !latest.valid_shadow() || !crate::identifier(&message_id) {
        return Err("invalid request".into());
    }
    session::advance(db, at)?;
    match get::<String>(db, "clock", "world")? {
        None => put(db, "clock", "world", &o.world)?,
        Some(w) if w != o.world => return Err("world changed".into()),
        _ => {}
    }
    let bot = o.bot.id;
    let key = bot.to_string();
    let mut plan = get::<Plan>(db, "plan", &key)?;
    let seen = format!("{bot}:{message_id}");
    let mut sequence = false;
    let mut message = None;
    if replan {
        let Some(p) = plan.as_ref().filter(|p| p.id == message_id && p.ready) else {
            return Ok(json!({"reason":"not_ready"}));
        };
        if p.world != o.world || p.leader != admission::leader(&o) || at - p.started > 7200. {
            archive(db, &key, p, "plan_context_expired")?;
            return Ok(json!({"reason":"plan_context_expired"}));
        }
        if o.messages
            .iter()
            .chain(&latest.messages)
            .any(|m| admission::authorized(&o, m) && m.id != p.id)
        {
            archive(db, &key, p, "order_superseded")?;
            return Ok(json!({"reason":"order_superseded"}));
        }
        if classifier.is_some() {
            return Err("replanning needs a tool proposal".into());
        }
    } else {
        if get::<bool>(db, "seen", &seen)?.is_some() {
            return Ok(json!({"reason":"duplicate"}));
        }
        let m = o
            .messages
            .iter()
            .find(|m| m.id == message_id)
            .ok_or("missing order")?;
        if !admission::authorized(&o, m) {
            return Ok(json!({"reason":"authority_changed"}));
        }
        put(db, "seen", &seen, &true)?;
        sequence = dialogue::signals(&m.text).1;
        message = Some(m);
    }
    let (candidate, reply) = if let Some(kind) = classifier {
        let decision = dialogue::route(&o, &message_id, &response)?;
        let route = &decision[match kind {
            Classifier::Standard => "standard",
            Classifier::Decision2 => "decision2",
        }];
        match route["decision"].as_str() {
            Some("act") => (
                route["candidate_id"]
                    .as_str()
                    .ok_or("missing action")?
                    .to_owned(),
                route["reply"].as_str().unwrap_or_default().to_owned(),
            ),
            Some("clarify") => {
                let check = admission::check(&o, &latest, game_ms, "continue", Some(&message_id))?;
                if !matches!(
                    check["reason"].as_str(),
                    Some("continue" | "unknown_candidate")
                ) {
                    return Ok(check);
                }
                let text = route["reply"].as_str().ok_or("missing reply")?;
                remember(db, bot, message.ok_or("missing message")?, text, at)?;
                return Ok(json!({"reason":"clarify","reply":text}));
            }
            _ => return Ok(json!({"reason":"converse"})),
        }
    } else {
        let Ok(args) = admission::tool_call(&response) else {
            if let Some(p) = plan.as_ref().filter(|_| replan) {
                archive(db, &key, p, "provider_unavailable")?;
            }
            return Ok(json!({"reason":"provider_unavailable"}));
        };
        (args.candidate_id, args.reply)
    };
    let verdict = admission::check(
        &o,
        &latest,
        game_ms,
        &candidate,
        message.map(|m| m.id.as_str()),
    )?;
    if verdict["reason"] != "eligible" {
        if let Some(p) = plan.as_ref().filter(|_| replan) {
            archive(db, &key, p, verdict["reason"].as_str().unwrap_or("vetoed"))?;
        }
        if verdict["reason"] == "continue"
            && let Some(m) = message
        {
            remember(db, bot, m, &reply, at)?;
            return Ok(json!({"reason":"continue","reply":reply}));
        }
        return Ok(verdict);
    }
    let expires = verdict["expires_ms"].as_u64().ok_or("missing expiry")?;
    let number = get::<u64>(db, "dialogue", "counter")?
        .unwrap_or_default()
        .checked_add(1)
        .ok_or("overflow")?;
    let id = format!("order-{bot}-{number}");
    let intent = Intent {
        version: 1,
        kind: "intent",
        world: o.world.clone(),
        bot_id: bot,
        lease: o.lease.clone(),
        observation_sequence: o.sequence,
        objective_generation: o.objective_generation,
        candidate_id: candidate,
        action_id: id.clone(),
        expires_ms: expires,
    };
    if let Some(reason) = pending::enqueue(db, &intent, at, expires - game_ms)? {
        if let Some(p) = plan.as_ref().filter(|_| replan) {
            archive(db, &key, p, reason)?;
        }
        return Ok(json!({"reason":reason}));
    }
    put(db, "dialogue", "counter", &number)?;
    session::persist(db, &o, &intent, session::context(&o), frozen)?;
    if let Some(m) = message {
        remember(db, bot, m, &reply, at)?;
        if let Some(previous) = plan {
            archive(db, &key, &previous, "order_superseded")?;
        }
        if sequence {
            let p = Plan {
                id: message_id,
                world: o.world.clone(),
                leader: admission::leader(&o),
                text: m.text.clone(),
                started: at,
                remaining: 2,
                failures: 0,
                ready: false,
                action_id: id,
                outcomes: vec![],
            };
            put(db, "plan", &key, &p)?;
        }
    } else if let Some(p) = plan.as_mut() {
        p.remaining = p.remaining.checked_sub(1).ok_or("step limit")?;
        p.ready = false;
        p.action_id = id;
        put(db, "plan", &key, p)?;
    }
    Ok(json!({"reason":"proposed","intent":intent,"reply":reply}))
}
