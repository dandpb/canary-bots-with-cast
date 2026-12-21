//! Offline, single-world shadow of the autonomous awake fallback. No game writer.
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const MAX_PACKET: usize = 32768;
const MAX_BOTS: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    #[serde(default = "one")]
    version: u8,
    #[serde(default = "kind", rename = "type")]
    kind: String,
    world: String,
    lease: String,
    sequence: u64,
    captured_ms: u64,
    objective_generation: u64,
    #[serde(default = "shadow")]
    mode: String,
    #[serde(default)]
    autonomous: bool,
    bot: Bot,
    party: Option<serde_json::Value>,
    actions: Vec<Candidate>,
    #[serde(default)]
    nearby: Vec<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    messages: Vec<serde_json::Value>,
}
fn one() -> u8 {
    1
}
fn kind() -> String {
    "observation".into()
}
fn shadow() -> String {
    "shadow".into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Bot {
    id: u64,
    name: String,
    level: u32,
    #[serde(rename = "vocation")]
    _vocation: u32,
    state: String,
    #[serde(rename = "position")]
    _position: [i32; 3],
    health: u8,
    mana: u8,
    potions: u32,
    #[serde(rename = "xp")]
    _xp: u64,
    alive: bool,
    #[serde(default, rename = "objective")]
    _objective: String,
    #[serde(default)]
    objective_running: bool,
    #[serde(default, rename = "objective_defeats")]
    _defeats: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Candidate {
    id: String,
    action: String,
    description: String,
    ttl_ms: u64,
}

#[derive(Serialize, Debug)]
pub struct Intent {
    version: u8,
    #[serde(rename = "type")]
    kind: &'static str,
    world: String,
    action_id: String,
    pub bot_id: u64,
    lease: String,
    objective_generation: u64,
    pub observation_sequence: u64,
    pub candidate_id: String,
    pub expires_ms: u64,
}

#[derive(Serialize, Debug)]
pub struct Decision {
    pub reason: &'static str,
    pub intent: Option<Intent>,
}
fn skip(reason: &'static str) -> Decision {
    Decision {
        reason,
        intent: None,
    }
}

fn identifier(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= 80
}

impl Observation {
    fn validate(&self) -> bool {
        let bot = &self.bot;
        let mut ids = HashSet::new();
        self.version == 1
            && self.kind == "observation"
            && self.mode == "shadow"
            && self.party.is_none()
            && self.messages.is_empty()
            && self.autonomous
            && identifier(&self.world)
            && identifier(&self.lease)
            && bot.id > 0
            && bot.level > 0
            && bot.health <= 100
            && bot.mana <= 100
            && bot.name.chars().count() <= 64
            && bot.state.chars().count() <= 32
            && self.nearby.len() <= 24
            && (1..=32).contains(&self.actions.len())
            && self.actions.iter().all(|a| {
                identifier(&a.id)
                    && ids.insert(&a.id)
                    && matches!(
                        a.action.as_str(),
                        "continue" | "follow" | "hold" | "target" | "hunt" | "retreat" | "resupply"
                    )
                    && a.description.chars().count() <= 400
                    && (100..=30000).contains(&a.ttl_ms)
                    && self.captured_ms.checked_add(a.ttl_ms).is_some()
            })
    }

    fn choose(&self) -> Option<&Candidate> {
        let order = if self.bot.potions < 20 {
            ["resupply", "hunt", "retreat"]
        } else {
            ["hunt", "resupply", "retreat"]
        };
        order
            .iter()
            .find_map(|action| self.actions.iter().find(|a| a.action == *action))
    }
}

#[derive(Default)]
pub struct Brain {
    world: Option<String>,
    last: HashMap<u64, (u64, u64, u64, String)>,
}

impl Brain {
    pub fn step(&mut self, packet: &[u8]) -> Result<Decision, &'static str> {
        self.step_after(packet, 0)
    }

    /// Simulated processing delay on the recorded game clock, in milliseconds.
    pub fn step_after(&mut self, packet: &[u8], delay: u64) -> Result<Decision, &'static str> {
        if packet.len() > MAX_PACKET {
            return Err("oversize");
        }
        let o: Observation = serde_json::from_slice(packet).map_err(|_| "invalid")?;
        if !o.validate() {
            return Err("unsupported");
        }
        if self.world.get_or_insert_with(|| o.world.clone()) != &o.world {
            return Err("world_changed");
        }
        let id = o.bot.id;
        if let Some((seq, at, generation, lease)) = self.last.get(&id) {
            if *lease != o.lease {
                return Err("lease_changed");
            }
            if *seq >= o.sequence || *at > o.captured_ms || *generation > o.objective_generation {
                return Ok(skip("stale"));
            }
        } else if self.last.len() >= MAX_BOTS {
            return Err("roster_full");
        }
        self.last.insert(
            id,
            (
                o.sequence,
                o.captured_ms,
                o.objective_generation,
                o.lease.clone(),
            ),
        );
        if !o.bot.alive || o.bot.objective_running {
            return Ok(skip("unavailable"));
        }
        let Some(choice) = o.choose() else {
            return Ok(skip("no_offer"));
        };
        if delay > choice.ttl_ms {
            return Ok(skip("expired"));
        }
        let candidate_id = choice.id.clone();
        let expires_ms = o.captured_ms + choice.ttl_ms;
        Ok(Decision {
            reason: "proposed",
            intent: Some(Intent {
                version: 1,
                kind: "intent",
                world: o.world,
                action_id: format!("shadow-{id}-{}", o.sequence),
                bot_id: id,
                lease: o.lease,
                objective_generation: o.objective_generation,
                observation_sequence: o.sequence,
                candidate_id,
                expires_ms,
            }),
        })
    }
}
