use super::*;

// Never change the live Bot wire contract to accommodate redacted replays.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecordedBot {
    id: u64,
    pub position: [i32; 3],
    pub level: u32,
    pub health: u8,
    pub xp: u64,
    #[serde(rename = "alive")]
    _alive: bool,
    #[serde(default, rename = "objective")]
    _objective: String,
    #[serde(default, rename = "objective_running")]
    _running: bool,
    #[serde(default, rename = "objective_defeats")]
    _defeats: u64,
    #[serde(skip)]
    pub details: Option<crate::Bot>,
}

pub(crate) fn focus_id(manifest: &Value) -> Option<u64> {
    (manifest["participant"] == "decision2-focus").then(|| manifest["bot_id"].as_u64().unwrap_or(0))
}

pub(crate) fn sample(event: &Value, focus: Option<u64>) -> Result<RecordedBot> {
    let raw = event["data"]["bot"].clone();
    let bot = if let Some(id) = focus {
        let b: RecordedBot = serde_json::from_value(raw).map_err(err)?;
        if b.id != id {
            return Err("focused sample does not match manifest".into());
        }
        b
    } else {
        let b: crate::Bot = serde_json::from_value(raw).map_err(err)?;
        if b.mana > 100 || b.name.chars().count() > 64 || b.state.chars().count() > 32 {
            return Err("invalid sampled bot".into());
        }
        RecordedBot {
            id: b.id,
            position: b.position,
            level: b.level,
            health: b.health,
            xp: b.xp,
            _alive: b.alive,
            _objective: b.objective.clone(),
            _running: b.objective_running,
            _defeats: b.objective_defeats,
            details: Some(b),
        }
    };
    if bot.id == 0 || bot.level == 0 || bot.health > 100 {
        return Err("invalid sampled bot".into());
    }
    Ok(bot)
}
