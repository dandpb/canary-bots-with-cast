//! Recheck recorded model outputs against the snapshot and a newer offer set.
//! This is an offline validation verdict, never a game packet.
use crate::{Observation, identifier, session::Result};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Party {
    leader_id: u64,
    members: Vec<u64>,
    #[serde(default)]
    status: Vec<Member>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    id: u64,
    health: u8,
    #[serde(rename = "online")]
    _online: bool,
    #[serde(rename = "position")]
    _position: [i32; 3],
}
impl Party {
    pub(crate) fn valid(&self) -> bool {
        self.leader_id > 0
            && self.members.len() <= 20
            && self.status.len() <= 20
            && self.status.iter().all(|m| m.id > 0 && m.health <= 100)
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Message {
    id: String,
    player_id: u64,
    text: String,
    #[serde(default = "pm")]
    channel: String,
}
fn pm() -> String {
    "pm".into()
}
impl Message {
    pub(crate) fn valid(&self) -> bool {
        identifier(&self.id)
            && self.player_id > 0
            && self.text.chars().count() <= 1024
            && matches!(self.channel.as_str(), "pm" | "party" | "local" | "brain")
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Arguments {
    candidate_id: String,
    reply: String,
}

fn tool_call(response: &Value) -> Result<Arguments> {
    let mut calls = response["output"]
        .as_array()
        .ok_or("missing output")?
        .iter()
        .filter(|a| a["type"] == "function_call");
    let call = calls.next().ok_or("missing proposal")?;
    if calls.next().is_some()
        || call["name"] != "propose_objective"
        || call["call_id"].as_str().is_none_or(str::is_empty)
    {
        return Err("invalid proposal".into());
    }
    let args: Arguments =
        serde_json::from_str(call["arguments"].as_str().ok_or("invalid arguments")?)?;
    if args.reply.chars().count() > 600 {
        return Err("reply too long".into());
    }
    Ok(args)
}

fn leader(o: &Observation) -> Option<u64> {
    o.party.as_ref().map(|p| p.leader_id)
}
fn authorized(o: &Observation, m: &Message) -> bool {
    leader(o).map_or(o.autonomous, |id| id == m.player_id)
}

pub(crate) fn evaluate(
    o: &Observation,
    latest: &Observation,
    now: u64,
    response: &Value,
    message: Option<&str>,
) -> Result<Value> {
    if !o.valid_shadow()
        || !latest.valid_shadow()
        || latest.sequence < o.sequence
        || latest.captured_ms < o.captured_ms
        || now < latest.captured_ms
    {
        return Err("invalid observation pair".into());
    }
    if o.bot.id != latest.bot.id
        || o.world != latest.world
        || o.lease != latest.lease
        || o.objective_generation != latest.objective_generation
    {
        return Ok(json!({"reason":"obsolete_generation"}));
    }
    if leader(o) != leader(latest)
        || (latest.party.is_none() && !(o.autonomous && latest.autonomous))
    {
        return Ok(json!({"reason":"authority_changed"}));
    }
    if !latest.bot.alive || !o.bot.alive {
        return Ok(json!({"reason":"bot_unavailable"}));
    }
    if o.bot.position[2] != latest.bot.position[2] {
        return Ok(json!({"reason":"floor_changed"}));
    }
    let candidate = if let Some(message_id) = message {
        let m = o
            .messages
            .iter()
            .find(|m| m.id == message_id)
            .ok_or("missing message")?;
        if !authorized(o, m) || !authorized(latest, m) {
            return Ok(json!({"reason":"authority_changed"}));
        }
        if !latest
            .messages
            .iter()
            .rev()
            .find(|q| authorized(latest, q))
            .is_some_and(|q| {
                q.id == m.id
                    && q.player_id == m.player_id
                    && q.text == m.text
                    && q.channel == m.channel
            })
        {
            return Ok(json!({"reason":"order_superseded"}));
        }
        tool_call(response)?.candidate_id
    } else {
        let answers = response["answers"].as_array().ok_or("missing answers")?;
        let Some(id) = answers
            .iter()
            .filter(|a| a["type"] == "choice" && a["name"] == "action")
            .filter_map(|a| a["choice"].as_str())
            .find(|id| o.actions.iter().any(|a| a.id == *id))
        else {
            return Ok(json!({"reason":"unknown_candidate"}));
        };
        id.to_owned()
    };
    let Some(original) = o.actions.iter().find(|a| a.id == candidate) else {
        return Ok(json!({"reason":"unknown_candidate"}));
    };
    let Some(current) = latest
        .actions
        .iter()
        .find(|a| a.id == candidate && a.action == original.action)
    else {
        return Ok(json!({"reason":"candidate_no_longer_eligible"}));
    };
    let expires = (o.captured_ms + original.ttl_ms).min(latest.captured_ms + current.ttl_ms);
    if now > expires {
        return Ok(json!({"reason":"expired"}));
    }
    Ok(
        json!({"reason":if candidate=="continue" {"continue"}else{"eligible"},"expires_ms":expires,"candidate_id":candidate}),
    )
}
