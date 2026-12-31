//! Private synthetic replay state. No game socket or production database support.
use crate::{Cursor, Intent, MAX_BOTS, MAX_PACKET, Observation, identifier, learning::*};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::HashMap, fs::OpenOptions, os::unix::fs::OpenOptionsExt, path::Path};

pub(crate) type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const APP_ID: u32 = 0x42525632;

pub struct Session(Connection);

#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
enum Event {
    Dialogue(Box<crate::plans::Turn>),
    Replan(Box<crate::plans::Turn>),
    Route {
        snapshot: Box<Observation>,
        message_id: String,
        response: Value,
    },
    Tick {
        at: f64,
    },
    Admit {
        snapshot: Box<Observation>,
        latest: Box<Observation>,
        game_ms: u64,
        response: Value,
        message_id: Option<String>,
    },
    Reserve {
        id: String,
        amount: i64,
        month: String,
        endpoint: String,
        #[serde(default)]
        run_id: String,
        run_cap: Option<i64>,
    },
    Usage {
        id: String,
        input_tokens: u64,
        #[serde(default)]
        cached_tokens: u64,
        #[serde(default)]
        cache_write_tokens: u64,
        output_tokens: Option<u64>,
    },
    Settle {
        id: String,
        spent: i64,
    },
    Budget {
        month: String,
    },
    Observe {
        at: f64,
        observation: Box<Observation>,
        draw: Draw,
        preferred: Option<String>,
        #[serde(default)]
        frozen: bool,
        #[serde(default)]
        delay_ms: u64,
    },
    Receipt {
        at: f64,
        outcome: Outcome,
    },
    Checkpoint {
        name: String,
    },
    Rollback {
        name: String,
    },
    Inspect {
        bot: u64,
        context: String,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Outcome {
    #[serde(default = "crate::one")]
    version: u8,
    #[serde(rename = "type")]
    kind: String,
    world: String,
    action_id: String,
    bot_id: u64,
    status: String,
    #[serde(default)]
    metrics: HashMap<String, f64>,
    #[serde(default)]
    reason: String,
}

#[derive(Serialize, Deserialize)]
struct Activity {
    candidate: String,
    id: String,
    at: f64,
}

#[derive(Serialize, Deserialize)]
struct Episode {
    bot: u64,
    world: String,
    candidate: String,
    context: String,
    confirmed: bool,
    terminal: bool,
    frozen: bool,
    position: [i32; 3],
    status: String,
    reward: Option<f64>,
}

pub(crate) fn get<T: DeserializeOwned>(
    db: &Connection,
    kind: &str,
    key: &str,
) -> Result<Option<T>> {
    let data: Option<String> = db
        .query_row(
            "SELECT data FROM records WHERE kind=? AND key=?",
            [kind, key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(data.map(|s| serde_json::from_str(&s)).transpose()?)
}

pub(crate) fn put(db: &Connection, kind: &str, key: &str, value: &impl Serialize) -> Result<()> {
    db.execute(
        "INSERT INTO records VALUES(?,?,?) ON CONFLICT(kind,key) DO UPDATE SET data=excluded.data",
        params![kind, key, serde_json::to_string(value)?],
    )?;
    Ok(())
}

fn policy(db: &Connection, bot: u64, context: &str) -> Result<Policy> {
    Ok(Policy {
        actions: get(db, "policy", &format!("{bot}:{context}"))?.unwrap_or_default(),
        recent: get(db, "recent", &bot.to_string())?.unwrap_or_default(),
    })
}

impl Session {
    pub fn memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?, None)
    }
    pub fn create(path: &Path) -> Result<Self> {
        Self::create_with(path, None)
    }
    pub fn from_v1(source: &Path, path: &Path) -> Result<Self> {
        Self::create_with(path, Some(source))
    }
    fn create_with(path: &Path, source: Option<&Path>) -> Result<Self> {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        Self::init(Self::open(path)?, source)
    }
    fn open(path: &Path) -> Result<Connection> {
        Ok(Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?)
    }
    fn init(db: Connection, source: Option<&Path>) -> Result<Self> {
        db.execute_batch("BEGIN IMMEDIATE;
            CREATE TABLE records(kind TEXT,key TEXT,data TEXT NOT NULL,PRIMARY KEY(kind,key));
            CREATE TABLE snapshots(name TEXT,kind TEXT,key TEXT,data TEXT NOT NULL,PRIMARY KEY(name,kind,key));
            PRAGMA user_version=1;")?;
        crate::ledger::init(&db)?;
        crate::pending::init(&db)?;
        if let Some(path) = source {
            crate::import::load(path, &db)?;
        }
        db.pragma_update(None, "application_id", APP_ID)?;
        db.execute_batch("COMMIT")?;
        Ok(Self(db))
    }
    pub fn resume(path: &Path) -> Result<Self> {
        let db = Self::open(path)?;
        if db.query_row("PRAGMA application_id", [], |r| r.get::<_, u32>(0))? != APP_ID
            || db.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0))? != 1
        {
            return Err("incompatible replay".into());
        }
        crate::ledger::audit(&db)?;
        Ok(Self(db))
    }
    pub fn process(&mut self, frame: &[u8]) -> Result<Value> {
        if frame.len() > MAX_PACKET {
            return Err("oversize".into());
        }
        let event: Event = serde_json::from_slice(frame)?;
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let reply = match event {
            Event::Dialogue(q) => crate::plans::apply(&tx, *q, false)?,
            Event::Replan(q) => crate::plans::apply(&tx, *q, true)?,
            Event::Route {
                snapshot,
                message_id,
                response,
            } => crate::dialogue::route(&snapshot, &message_id, &response)?,
            Event::Tick { at } => {
                advance(&tx, at)?;
                crate::pending::tick(&tx, at, get(&tx, "clock", "world")?)?
            }
            Event::Admit {
                snapshot,
                latest,
                game_ms,
                response,
                message_id,
            } => crate::admission::evaluate(
                &snapshot,
                &latest,
                game_ms,
                &response,
                message_id.as_deref(),
            )?,
            Event::Budget { month } => crate::ledger::budget(&tx, &month)?,
            Event::Reserve {
                id,
                amount,
                month,
                endpoint,
                run_id,
                run_cap,
            } => crate::ledger::reserve(&tx, &id, amount, &month, &endpoint, &run_id, run_cap)?,
            Event::Usage {
                id,
                input_tokens,
                cached_tokens,
                cache_write_tokens,
                output_tokens,
            } => crate::ledger::usage(
                &tx,
                &id,
                input_tokens,
                cached_tokens,
                cache_write_tokens,
                output_tokens,
            )?,
            Event::Settle { id, spent } => crate::ledger::settle(&tx, &id, spent)?,
            Event::Observe {
                at,
                observation,
                draw,
                preferred,
                frozen,
                delay_ms,
            } => {
                advance(&tx, at)?;
                observe(&tx, *observation, at, draw, preferred, frozen, delay_ms)?
            }
            Event::Receipt { at, outcome } => {
                advance(&tx, at)?;
                receipt(&tx, outcome, at)?
            }
            Event::Inspect { bot, context } => {
                let p = policy(&tx, bot, &context)?;
                json!({"actions":p.actions,"recent":p.recent})
            }
            Event::Checkpoint { name } => {
                validate_name(&name)?;
                tx.execute("DELETE FROM snapshots WHERE name=?", [&name])?;
                tx.execute("INSERT INTO snapshots SELECT ?,kind,key,data FROM records WHERE kind IN ('policy','recent')",[&name])?;
                put(&tx, "checkpoint", &name, &true)?;
                json!({"reason":"saved"})
            }
            Event::Rollback { name } => {
                validate_name(&name)?;
                if get::<bool>(&tx, "checkpoint", &name)? != Some(true) {
                    return Err("unknown checkpoint".into());
                }
                tx.execute("DELETE FROM records WHERE kind IN ('policy','recent')", [])?;
                tx.execute(
                    "INSERT INTO records SELECT kind,key,data FROM snapshots WHERE name=?",
                    [name],
                )?;
                json!({"reason":"restored"})
            }
        };
        tx.commit()?;
        Ok(reply)
    }
}

fn validate_name(name: &str) -> Result<()> {
    if name.is_empty() || name.chars().count() > 64 {
        return Err("bad checkpoint".into());
    }
    Ok(())
}

pub(crate) fn advance(db: &Connection, at: f64) -> Result<()> {
    if !at.is_finite() || at < get::<f64>(db, "clock", "at")?.unwrap_or(0.) {
        return Err("clock regression".into());
    }
    put(db, "clock", "at", &at)
}

pub(crate) fn context(o: &Observation) -> String {
    let [x, y, z] = o.bot.position;
    let size = o.party.as_ref().map_or(1, |p| p.members.len());
    format!(
        "v1:{}:{}:{size}:{z}:{}:{}",
        o.bot.level / 50,
        o.bot.vocation,
        x.div_euclid(128),
        y.div_euclid(128)
    )
}

pub(crate) fn persist(
    db: &Connection,
    o: &Observation,
    intent: &Intent,
    context: String,
    frozen: bool,
) -> Result<()> {
    if get::<Episode>(db, "episode", &intent.action_id)?.is_some() {
        return Err("episode id collision".into());
    }
    let episode = Episode {
        bot: o.bot.id,
        world: o.world.clone(),
        context,
        candidate: intent.candidate_id.clone(),
        confirmed: false,
        terminal: false,
        frozen,
        position: o.bot.position,
        status: "proposed".into(),
        reward: None,
    };
    put(db, "episode", &intent.action_id, &episode)
}

fn observe(
    db: &Connection,
    mut o: Observation,
    at: f64,
    draw: Draw,
    preferred: Option<String>,
    frozen: bool,
    delay: u64,
) -> Result<Value> {
    if !o.validate() {
        return Err("invalid observation".into());
    }
    let next = Cursor::from_packet(&o)?;
    match get::<String>(db, "clock", "world")? {
        None => put(db, "clock", "world", &o.world)?,
        Some(w) if w != o.world => return Err("world changed".into()),
        _ => {}
    }
    let bot = o.bot.id;
    let key = bot.to_string();
    if let Some(prev) = get::<Cursor>(db, "cursor", &key)? {
        if !next.advances(&prev)? {
            return Ok(json!({"reason":"stale"}));
        }
    } else if db.query_row(
        "SELECT count(*) FROM records WHERE kind='cursor'",
        [],
        |r| r.get::<_, usize>(0),
    )? >= MAX_BOTS
    {
        return Err("roster full".into());
    }
    put(db, "cursor", &key, &next)?;
    if !o.bot.alive || o.bot.objective_running {
        return Ok(json!({"reason":"unavailable"}));
    }
    let guards: Guards = get(db, "guards", &key)?.unwrap_or_default();
    guards.filter(&mut o, at, frozen);
    let Some(proposal) = o.choose() else {
        return Ok(json!({"reason":"no_offer"}));
    };
    let travel = proposal.action == "travel";
    let context = if travel {
        o.travel_context()
    } else {
        context(&o)
    };
    let mut choice = proposal;
    if !travel
        && o.actions.len() > 1
        && let Some(id) = preferred.as_deref()
    {
        let Some(offer) = o.actions.iter().find(|a| a.id == id) else {
            return Ok(json!({"reason":"unknown_candidate"}));
        };
        choice = offer;
    }
    if choice.id == "resupply"
        && get::<Activity>(db, "activity", &key)?
            .is_some_and(|last| last.candidate == choice.id && at - last.at < 120.)
    {
        return Ok(json!({"reason":"recent_activity"}));
    }
    let mut selection = None;
    if (choice.action == "hunt" || travel) && !frozen {
        let options: Vec<_> = o
            .actions
            .iter()
            .filter(|a| a.action == choice.action)
            .map(|a| a.id.as_str())
            .collect();
        let picked = policy(db, bot, &context)?.choose(
            &options,
            if travel { None } else { preferred.as_deref() },
            0.15,
            at,
            draw,
        )?;
        choice = o
            .actions
            .iter()
            .find(|a| a.id == picked.candidate_id)
            .ok_or("unknown route")?;
        selection = Some(picked);
    }
    if delay > choice.ttl_ms {
        return Ok(json!({"reason":"expired"}));
    }
    let id = next.action_id(bot);
    let intent = Intent {
        version: 1,
        kind: "intent",
        world: o.world.clone(),
        action_id: id.clone(),
        bot_id: bot,
        lease: o.lease.clone(),
        objective_generation: o.objective_generation,
        observation_sequence: o.sequence,
        candidate_id: choice.id.clone(),
        expires_ms: o.captured_ms + choice.ttl_ms,
    };
    if let Some(reason) = crate::pending::enqueue(db, &intent, at, choice.ttl_ms - delay)? {
        return Ok(json!({"reason":reason}));
    }
    put(
        db,
        "activity",
        &key,
        &Activity {
            candidate: choice.id.clone(),
            id: id.clone(),
            at,
        },
    )?;
    persist(db, &o, &intent, context.clone(), frozen)?;
    Ok(json!({"reason":"proposed","context":context,"intent":intent,"selection":selection}))
}

fn receipt(db: &Connection, out: Outcome, at: f64) -> Result<Value> {
    let status = out.status.as_str();
    if out.kind != "outcome"
        || out.version != 1
        || !identifier(&out.action_id)
        || !matches!(
            status,
            "accepted" | "running" | "cancelled" | "expired" | "rejected" | "completed" | "failed"
        )
    {
        return Err("invalid outcome".into());
    }
    let Some(mut ep) = get::<Episode>(db, "episode", &out.action_id)? else {
        return Ok(json!({"reason":"ignored"}));
    };
    if ep.world != out.world || ep.bot != out.bot_id || ep.terminal {
        return Ok(json!({"reason":"ignored"}));
    }
    let key = ep.bot.to_string();
    let mut p = policy(db, ep.bot, &ep.context)?;
    ep.terminal = !matches!(status, "accepted" | "running");
    ep.status = out.status.clone();
    crate::pending::receipt(db, &out.action_id, at, ep.terminal)?;
    if !ep.frozen
        && !ep.confirmed
        && ep.candidate.starts_with("hunt:")
        && matches!(status, "accepted" | "running" | "completed")
    {
        p.recent.confirm(&ep.candidate, at)?;
        put(db, "recent", &key, &p.recent)?;
        ep.confirmed = true;
    }
    if !ep.frozen && ep.terminal {
        ep.reward = crate::travel::reward(
            status,
            &out.reason,
            &out.metrics,
            &ep.candidate,
            &ep.context,
        );
        if let Some(reward) = ep.reward {
            p.learn(&ep.candidate, reward, at)?;
            put(
                db,
                "policy",
                &format!("{}:{}", ep.bot, ep.context),
                &p.actions,
            )?;
        }
    }
    if matches!(status, "cancelled" | "expired" | "rejected")
        && get::<Activity>(db, "activity", &key)?.is_some_and(|last| last.id == out.action_id)
    {
        db.execute(
            "DELETE FROM records WHERE kind='activity' AND key=?",
            [&key],
        )?;
    }
    if ep.terminal {
        crate::plans::complete(
            db,
            ep.bot,
            &out.action_id,
            status,
            &out.reason,
            &out.metrics,
        )?;
        let mut guards: Guards = get(db, "guards", &key)?.unwrap_or_default();
        guards.update(&out, &ep, &p, at);
        put(db, "guards", &key, &guards)?;
    }
    put(db, "episode", &out.action_id, &ep)?;
    Ok(
        json!({"reason":status,"terminal":ep.terminal,"reward":ep.reward,"stat":p.actions.get(&ep.candidate),"recent":p.recent.actions}),
    )
}

#[derive(Default, Serialize, Deserialize)]
struct Guards {
    avoided: HashMap<String, f64>,
    failed: HashMap<String, f64>,
    offenses: HashMap<String, u32>,
    retreat: Option<[i32; 3]>,
}
impl Guards {
    fn filter(&self, o: &mut Observation, now: f64, frozen: bool) {
        let blocked = self.retreat.is_some_and(|[x, y, z]| {
            let [a, b, c] = o.bot.position;
            o.bot.health >= 80 && c == z && a.abs_diff(x).max(b.abs_diff(y)) <= 3
        });
        let travel = o.can_travel();
        o.actions.retain(|a| {
            (matches!(a.action.as_str(), "hunt" | "resupply" | "retreat")
                || travel && a.action == "travel")
                && (a.action == "hunt") == a.id.starts_with("hunt:")
                && !(blocked && a.action == "retreat")
                && self.avoided.get(&a.id).is_none_or(|v| *v <= now)
                && (frozen || self.failed.get(&a.id).is_none_or(|v| *v <= now))
        });
        if o.bot.health >= 80
            && o.nearby.is_empty()
            && o.actions.iter().any(|a| a.action != "retreat")
        {
            o.actions.retain(|a| a.action != "retreat");
        }
    }
    fn update(&mut self, out: &Outcome, ep: &Episode, p: &Policy, now: f64) {
        self.failed.retain(|_, until| *until > now);
        self.avoided.retain(|_, until| *until > now);
        let id = &ep.candidate;
        if crate::travel::destination(id).is_some() && out.status == "failed" {
            self.avoided.insert(id.clone(), now + 300.);
        }
        if id == "retreat" && out.status == "failed" && out.reason == "return_route_unavailable" {
            let position = ["retreat_x", "retreat_y", "retreat_z"]
                .map(|axis| out.metrics.get(axis).copied().unwrap_or(-1.));
            let [x, y, z] = position;
            self.retreat = Some(
                if (1.0..=65535.).contains(&x)
                    && (1.0..=65535.).contains(&y)
                    && (0.0..16.).contains(&z)
                    && position.iter().all(|v| v.fract() == 0.)
                {
                    position.map(|v| v as i32)
                } else {
                    ep.position
                },
            );
        }
        if !id.starts_with("hunt:") || !matches!(out.status.as_str(), "completed" | "failed") {
            return;
        }
        if out.status == "failed" {
            if !ep.frozen
                && matches!(
                    out.reason.as_str(),
                    "route_unavailable" | "floor_route_unavailable"
                )
            {
                self.failed.insert(id.clone(), now + 300.);
            }
            let metric = |key: &str| out.metrics.get(key).copied().unwrap_or_default();
            if matches!(
                out.reason.as_str(),
                "objective_timeout" | "no_confirmed_combat_progress"
            ) && metric("elapsed_seconds") >= 300.
                && metric("xp_delta") <= 0.
                && metric("defeats_delta") <= 0.
            {
                self.avoided.insert(id.clone(), now + 1800.);
            }
        }
        if ep.frozen {
            return;
        }
        if let Some(s) = p.actions.get(id).filter(|s| s.count >= 8) {
            if s.mean >= 0.5 {
                self.offenses.remove(id);
            } else if s.mean <= 0.25 {
                let level = self.offenses.entry(id.clone()).or_default();
                let seconds = 1800_u32 << (*level).min(2);
                *level = level.saturating_add(1);
                self.avoided.insert(id.clone(), now + f64::from(seconds));
            }
        }
    }
}
