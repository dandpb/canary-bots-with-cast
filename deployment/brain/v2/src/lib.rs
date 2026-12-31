//! Shared Brain types and offline fallback. The live socket owner is in worker.
mod admission;
mod dialogue;
mod import;
pub mod learning;
mod ledger;
mod pending;
mod plans;
pub mod session;
mod travel;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const MAX_PACKET: usize = 32768;
const MAX_BOTS: usize = 4096;

#[derive(Serialize, Deserialize)]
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
    party: Option<admission::Party>,
    actions: Vec<Candidate>,
    #[serde(default)]
    nearby: Vec<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    messages: Vec<admission::Message>,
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

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Bot {
    id: u64,
    #[serde(default, skip_serializing_if = "is_zero")]
    town_id: u32,
    name: String,
    level: u32,
    vocation: u32,
    state: String,
    position: [i32; 3],
    health: u8,
    mana: u8,
    potions: u32,
    xp: u64,
    alive: bool,
    #[serde(default = "default_objective")]
    objective: String,
    #[serde(default)]
    objective_running: bool,
    #[serde(default)]
    objective_defeats: u64,
}

#[derive(Serialize, Deserialize)]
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

fn is_zero(id: &u32) -> bool {
    *id == 0
}

fn identifier(s: &str) -> bool {
    !s.is_empty() && s.chars().count() <= 80
}

impl Observation {
    fn validate(&self) -> bool {
        self.party.is_none() && self.messages.is_empty() && self.autonomous && self.valid_shadow()
    }
    fn valid_shadow(&self) -> bool {
        self.mode == "shadow" && self.valid()
    }
    fn valid(&self) -> bool {
        let bot = &self.bot;
        let mut ids = HashSet::new();
        self.version == 1
            && self.kind == "observation"
            && matches!(self.mode.as_str(), "shadow" | "active")
            && self.party.as_ref().is_none_or(|p| p.valid())
            && self.messages.len() <= 8
            && self.messages.iter().all(|m| m.valid())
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
                    && match a.action.as_str() {
                        "travel" => {
                            bot.town_id > 0
                                && travel::destination(&a.id).is_some_and(|id| id != bot.town_id)
                        }
                        "continue" | "follow" | "hold" | "target" | "hunt" | "retreat"
                        | "resupply" => !a.id.starts_with("travel:"),
                        _ => false,
                    }
                    && a.description.chars().count() <= 400
                    && (100..=30000).contains(&a.ttl_ms)
                    && self.captured_ms.checked_add(a.ttl_ms).is_some()
            })
    }

    fn choose(&self) -> Option<&Candidate> {
        if self.can_travel()
            && let Some(a) = self.actions.iter().find(|a| a.action == "travel")
        {
            return Some(a);
        }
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

#[derive(Debug, Serialize, Deserialize)]
struct Cursor {
    sequence: u64,
    captured_ms: u64,
    generation: u64,
    lease: String,
    // Native awake sessions start a fresh sequence on each admission.
    epoch: Option<u64>,
}
impl Cursor {
    fn from_packet(o: &Observation) -> Result<Self, &'static str> {
        let prefix = format!("{}:", o.world);
        let epoch = if let Some(rest) = o.lease.strip_prefix(&prefix) {
            let mut parts = rest.split(':');
            if parts.next() != Some(o.bot.id.to_string().as_str())
                || parts.next() != Some(o.objective_generation.to_string().as_str())
            {
                return Err("invalid_lease");
            }
            let epoch = parts
                .next()
                .map(str::parse::<u64>)
                .transpose()
                .map_err(|_| "invalid_lease")?
                .unwrap_or(0);
            if parts.next().is_some() {
                return Err("invalid_lease");
            }
            Some(epoch)
        } else {
            None
        };
        Ok(Self {
            sequence: o.sequence,
            captured_ms: o.captured_ms,
            generation: o.objective_generation,
            lease: o.lease.clone(),
            epoch,
        })
    }

    fn advances(&self, prev: &Self) -> Result<bool, &'static str> {
        if self.captured_ms < prev.captured_ms {
            return Ok(false);
        }
        if self.lease != prev.lease {
            match (prev.epoch, self.epoch) {
                (Some(old), Some(new)) if new > old && old > 0 => return Ok(true),
                (Some(old), Some(new)) if old == new && self.generation > prev.generation => {}
                _ => return Err("lease_changed"),
            }
        }
        Ok(self.sequence > prev.sequence && self.generation >= prev.generation)
    }

    fn action_id(&self, bot: u64) -> String {
        match self.epoch {
            Some(epoch) => format!("shadow-{bot}-{epoch}-{}", self.sequence),
            None => format!("shadow-{bot}-{}", self.sequence),
        }
    }
}

#[derive(Default)]
pub struct Brain {
    world: Option<String>,
    last: HashMap<u64, Cursor>,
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
        let next = Cursor::from_packet(&o)?;
        if self.world.get_or_insert_with(|| o.world.clone()) != &o.world {
            return Err("world_changed");
        }
        let id = o.bot.id;
        if let Some(prev) = self.last.get(&id) {
            if !next.advances(prev)? {
                return Ok(skip("stale"));
            }
        } else if self.last.len() >= MAX_BOTS {
            return Err("roster_full");
        }
        let action_id = next.action_id(id);
        self.last.insert(id, next);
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
                action_id,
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
pub mod campaign;
pub mod combined;
pub mod gateway;
pub mod monitor;
pub mod native;
pub mod operator;
pub mod providers;
pub mod recording;
pub mod runtime_config;
pub mod storage;
pub mod supervision;
pub mod tracing;
pub mod visual;

fn default_objective() -> String {
    "follow".into()
}
pub(crate) fn mono() -> f64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: ts is initialized and valid for the entire synchronous OS call.
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) },
        0
    );
    ts.tv_sec as f64 + ts.tv_nsec as f64 * 1e-9
}
pub mod worker;
