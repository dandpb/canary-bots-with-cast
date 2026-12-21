//! Operator controls over already validated native observations and receipts.
//! The worker admits and persists any Request, then calls finish in the same
//! transaction. Preparing a proposal cannot interrupt an existing objective.
use crate::session::{Result, get, put};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

mod chat;
mod guards;
mod progress;
pub use chat::Chat;
#[cfg(test)]
mod tests;

const STALE: &str = "Observação indisponível ou antiga; aguarde o servidor.";
const NOT_SOLO: &str = "O controle local exige um bot autônomo fora de party humana.";
const NOT_ACTIVE: &str = "O personagem precisa estar vivo e a IA ativa.";
const AUTOMATIC: &str = "Informe se a recuperação automática está habilitada.";
const NOTE_LIMIT: &str = "Escreva uma orientação de até 1.000 caracteres.";
const NOTE_MISSING: &str = "Orientação não encontrada.";
const NO_HUNT: &str = "Não há uma caça ativa confirmada para evitar.";
const NOT_OFFERED: &str = "Essa ação não foi oferecida pelo servidor.";
const UNKNOWN: &str = "Operação desconhecida.";
const CHAT_LIMIT: &str = "Escreva uma mensagem de até 1.024 caracteres.";
const CHAT_MANAGED: &str = "Retome a autonomia antes de enviar uma ordem pela conversa.";
const CHAT_BUSY: &str = "O bot já está respondendo; aguarde.";
const CHAT_ENDED: &str = "Conversa encerrada.";
const CHAT_FAILED: &str = "A IA não respondeu agora; tente novamente. Nenhuma ordem foi aplicada.";

/// Return only fixed, localized validation messages at the HTTP boundary.
/// A database or provider error must never become an operator response.
pub fn public_conflict(message: &str) -> Option<&'static str> {
    [
        STALE,
        NOT_SOLO,
        NOT_ACTIVE,
        AUTOMATIC,
        NOTE_LIMIT,
        NOTE_MISSING,
        NO_HUNT,
        NOT_OFFERED,
        UNKNOWN,
        CHAT_LIMIT,
        CHAT_MANAGED,
        CHAT_BUSY,
        CHAT_ENDED,
        CHAT_FAILED,
    ]
    .into_iter()
    .find(|allowed| *allowed == message)
}

pub struct Supervisor<'a> {
    pub db: &'a Connection,
    pub at: f64,
    pub active: bool,
    pub frozen: bool,
}

#[derive(Debug)]
pub enum Decision {
    Reply(Value),
    Send(Request),
}

#[derive(Debug)]
pub struct Request {
    pub snapshot: Value,
    pub candidate: String,
    pub selection: Option<Value>,
    pub source: &'static str,
    pub retry_retreat: bool,
    purpose: Purpose,
}

#[derive(Debug)]
enum Purpose {
    Pause,
    Renew,
    Recover {
        automatic: bool,
        previous: Option<String>,
    },
    Retreat,
    Choose,
    Chat {
        reply: String,
        observed_at: f64,
    },
}

impl Request {
    fn new(snapshot: Value, candidate: &str, purpose: Purpose) -> Self {
        Self {
            snapshot,
            candidate: candidate.into(),
            selection: None,
            source: "operator",
            retry_retreat: false,
            purpose,
        }
    }
}

fn id() -> String {
    Uuid::new_v4().simple().to_string()
}
fn bot_id(snapshot: &Value) -> Result<u64> {
    snapshot["bot"]["id"]
        .as_u64()
        .filter(|v| *v > 0)
        .ok_or_else(|| "missing bot".into())
}
fn solo(s: &Value) -> bool {
    s["autonomous"] == true && s["party"].is_null()
}
fn offered(s: &Value, candidate: &str) -> bool {
    s["actions"]
        .as_array()
        .is_some_and(|a| a.iter().any(|v| v["id"] == candidate))
}
fn managed(state: &Value) -> bool {
    state["paused"] == true || state["phase"].as_str().unwrap_or("idle") != "idle"
}
fn number(value: &Value) -> f64 {
    value.as_f64().unwrap_or_default()
}
fn recent(times: &Value, at: f64) -> Vec<f64> {
    times
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .filter(|t| at - t < 3600.)
        .collect()
}

// These rows correspond to the in-process maps of the reference worker.
// Keep them connection-local: no WAL write on every observation and no
// possibility of reusing an old chat token or snapshot after a restart.
fn ensure_live(db: &Connection) -> Result<()> {
    db.prepare_cached(
        "CREATE TEMP TABLE IF NOT EXISTS supervisor(
        kind TEXT NOT NULL, key TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY(kind,key)
    )",
    )?
    .execute([])?;
    Ok(())
}
pub fn reset_live(db: &Connection) -> Result<()> {
    ensure_live(db)?;
    db.execute("DELETE FROM temp.supervisor", [])?;
    Ok(())
}
fn remember(db: &Connection, kind: &str, key: &str, data: &impl serde::Serialize) -> Result<()> {
    db.prepare_cached(
        "INSERT INTO temp.supervisor VALUES(?,?,?)
        ON CONFLICT(kind,key) DO UPDATE SET data=excluded.data",
    )?
    .execute(params![kind, key, serde_json::to_string(data)?])?;
    Ok(())
}
fn recall<T: serde::de::DeserializeOwned>(
    db: &Connection,
    kind: &str,
    bot: u64,
) -> Result<Option<T>> {
    ensure_live(db)?;
    let data: Option<String> = db
        .prepare_cached("SELECT data FROM temp.supervisor WHERE kind=? AND key=?")?
        .query_row(params![kind, bot.to_string()], |row| row.get(0))
        .optional()?;
    Ok(data.map(|s| serde_json::from_str(&s)).transpose()?)
}

impl Supervisor<'_> {
    pub fn state(&self, bot: u64) -> Result<Value> {
        Ok(get(self.db, "supervision", &bot.to_string())?
            .unwrap_or_else(|| json!({"paused":false,"automatic":true,"phase":"idle"})))
    }
    fn save(&self, bot: u64, state: &Value) -> Result<()> {
        put(self.db, "supervision", &bot.to_string(), state)
    }
    pub fn managed(&self, bot: u64) -> Result<bool> {
        Ok(managed(&self.state(bot)?))
    }
    pub fn revision(&self, bot: u64) -> Result<u64> {
        Ok(recall(self.db, "revision", bot)?.unwrap_or(0))
    }
    fn rows(&self, kind: &str, bot: u64, limit: usize) -> Result<Vec<Value>> {
        // The reference first limits the global timeline and then filters by bot.
        let mut stmt = self.db.prepare_cached(
            "SELECT key,data FROM (
                SELECT key,data,rowid AS seq FROM records WHERE kind=? ORDER BY rowid DESC LIMIT ?
             ) WHERE json_extract(data,'$.bot')=? ORDER BY seq DESC",
        )?;
        let rows = stmt.query_map(params![kind, limit, bot], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (key, data) = row?;
            let mut record: Value = serde_json::from_str(&data)?;
            record["id"] = key.into();
            Ok(record)
        })
        .collect()
    }
    fn event(&self, bot: u64, kind: &str, text: &str, mut details: Value) -> Result<()> {
        details["bot"] = bot.into();
        details["kind"] = kind.into();
        details["text"] = text.into();
        details["at"] = self.at.into();
        put(self.db, "operator_event", &id(), &details)
    }
    pub fn advice(&self, bot: u64) -> Result<Vec<Value>> {
        Ok(self
            .rows("guidance", bot, 100)?
            .iter()
            .take(8)
            .map(|r| json!({"kind":"operator_advice","text":r["text"],"at":r["at"]}))
            .collect())
    }
    fn current_candidate(&self, bot: u64, world: &Value) -> Result<Option<String>> {
        Ok(self
            .rows("episode", bot, 100)?
            .iter()
            .filter(|r| r["terminal"] != true && r["world"] == *world)
            .filter_map(|r| r["candidate"].as_str())
            .find(|v| v.starts_with("hunt:"))
            .map(str::to_owned))
    }
    fn live(&self, bot: u64) -> Result<Option<progress::Live>> {
        recall(self.db, "live", bot)
    }
    fn snapshot(&self, bot: u64) -> Result<progress::Live> {
        let live = self
            .live(bot)?
            .filter(|l| (0.0..=3.0).contains(&(self.at - l.received)))
            .ok_or(STALE)?;
        let s = &live.snapshot;
        if !solo(s) {
            return Err(NOT_SOLO.into());
        }
        if !self.active || s["mode"] != "active" || s["bot"]["alive"] != true {
            return Err(NOT_ACTIVE.into());
        }
        Ok(live)
    }
    fn interrupt(&self, bot: u64, keep: Option<&str>) -> Result<()> {
        let key = bot.to_string();
        remember(
            self.db,
            "revision",
            &key,
            &self
                .revision(bot)?
                .checked_add(1)
                .ok_or("revision overflow")?,
        )?;
        if let Some(mut plan) = get::<Value>(self.db, "plan", &key)? {
            plan["phase"] = "paused".into();
            plan["reason"] = "operator_intervention".into();
            put(
                self.db,
                "plan_history",
                plan["id"].as_str().ok_or("missing plan id")?,
                &plan,
            )?;
            self.db
                .execute("DELETE FROM records WHERE kind='plan' AND key=?", [&key])?;
        }
        self.db.execute(
            "UPDATE records SET data=json_set(data, '$.status', 'querying', '$.at', ?)
             WHERE kind='pending' AND json_extract(data,'$.intent.bot_id')=? AND key IS NOT ?",
            params![crate::mono(), bot, keep],
        )?;
        Ok(())
    }
    /// Forget transient observations when a slot returns to the rotating pool.
    pub fn forget_bot(&self, bot: u64) -> Result<()> {
        ensure_live(self.db)?;
        self.db.execute(
            "DELETE FROM temp.supervisor WHERE (kind IN ('live','chat','revision','arrival') AND key=?)
             OR (kind='sample' AND key GLOB ?)",
            params![bot.to_string(), format!("{bot}:*")],
        )?;
        Ok(())
    }
    pub fn command(&self, bot: u64, op: &str, data: &Value) -> Result<Decision> {
        let s = self.snapshot(bot)?.snapshot;
        let mut state = self.state(bot)?;
        let reply = match op {
            "automatic" => {
                state["automatic"] = data["enabled"].as_bool().ok_or(AUTOMATIC)?.into();
                self.save(bot, &state)?;
                json!({"status":"saved"})
            }
            "note" => {
                let text = data["text"].as_str().unwrap_or("").trim();
                if text.is_empty() || text.chars().count() > 1000 {
                    return Err(NOTE_LIMIT.into());
                }
                let key = id();
                put(
                    self.db,
                    "guidance",
                    &key,
                    &json!({"bot":bot,"text":text,"kind":"operator_advice","at":self.at,"position":s["bot"]["position"]}),
                )?;
                self.event(
                    bot,
                    "advice",
                    "Orientação guardada para as próximas decisões.",
                    json!({}),
                )?;
                json!({"status":"saved","id":key})
            }
            "forget_note" => {
                let key = data["id"].as_str().unwrap_or("");
                let removed = self.db.execute(
                    "DELETE FROM records WHERE kind='guidance' AND key=? AND json_extract(data,'$.bot')=?",
                    params![key,bot],
                )?;
                if removed != 1 {
                    return Err(NOTE_MISSING.into());
                }
                json!({"status":"removed"})
            }
            "allow_route" => {
                let candidate = data["candidate"].as_str().unwrap_or("");
                for kind in ["avoided", "failed_hunts"] {
                    if let Some(entries) = state[kind].as_object_mut() {
                        entries.remove(candidate);
                    }
                }
                self.save(bot, &state)?;
                json!({"status":"removed"})
            }
            "avoid" => {
                let candidate = self.current_candidate(bot, &s["world"])?.ok_or(NO_HUNT)?;
                self.avoid(bot, &mut state, &candidate, 1800, "Orientação do operador")?;
                self.save(bot, &state)?;
                json!({"status":"saved","candidate":candidate})
            }
            "resume" => {
                if !managed(&state) && s["bot"]["objective"] != "hold" {
                    json!({"status":"already_running","phase":"idle"})
                } else {
                    self.interrupt(bot, None)?;
                    state["paused"] = false.into();
                    state["phase"] = "choose".into();
                    state["world"] = s["world"].clone();
                    self.save(bot, &state)?;
                    self.event(
                        bot,
                        "resume",
                        "Retomada solicitada; aguardando uma oferta atual.",
                        json!({}),
                    )?;
                    json!({"status":"requested","phase":"choose"})
                }
            }
            "pause" | "recover" | "retreat" => {
                let candidate = if op == "retreat" { "retreat" } else { "hold" };
                if !offered(&s, candidate) {
                    return Err(NOT_OFFERED.into());
                }
                let purpose = match op {
                    "pause" => Purpose::Pause,
                    "recover" => Purpose::Recover {
                        automatic: false,
                        previous: self.current_candidate(bot, &s["world"])?,
                    },
                    _ => Purpose::Retreat,
                };
                let mut r = Request::new(s, candidate, purpose);
                r.retry_retreat = op == "retreat";
                return Ok(Decision::Send(r));
            }
            _ => return Err(UNKNOWN.into()),
        };
        Ok(Decision::Reply(reply))
    }

    /// Call immediately after admission, inside the transaction that wrote the
    /// intent. A veto must not pause the bot or count as an attempted recovery.
    pub fn finish(&self, r: &Request, action_id: Option<&str>) -> Result<Value> {
        let bot = bot_id(&r.snapshot)?;
        if let Some(action) = action_id {
            let mut state = self.state(bot)?;
            if !matches!(r.purpose, Purpose::Renew | Purpose::Choose) {
                self.interrupt(bot, Some(action))?;
            }
            let hold = matches!(
                r.purpose,
                Purpose::Renew | Purpose::Pause | Purpose::Recover { .. }
            );
            state["phase"] = if hold {
                "waiting_hold"
            } else {
                "waiting_action"
            }
            .into();
            state["action_id"] = action.into();
            state["sent_at"] = self.at.into();
            state["generation"] = r.snapshot["objective_generation"].clone();
            state["world"] = r.snapshot["world"].clone();
            state["paused"] = matches!(r.purpose, Purpose::Renew | Purpose::Pause).into();
            self.event(
                bot,
                "proposed",
                &format!(
                    "Pedido registrado para {}. Aguardando confirmação do servidor.",
                    r.candidate
                ),
                json!({"action_id":action,"candidate":r.candidate}),
            )?;
            if let Purpose::Recover {
                automatic,
                previous,
            } = &r.purpose
            {
                if let Some(candidate) = previous {
                    self.avoid(bot, &mut state, candidate, 1800, "Rota em recuperação")?;
                }
                state["last_recovery"] = self.at.into();
                let mut times = recent(&state["recoveries"], self.at);
                times.push(self.at);
                state["recoveries"] = json!(&times[times.len().saturating_sub(12)..]);
                if *automatic {
                    let mut times = recent(&state["automatic_recoveries"], self.at);
                    times.push(self.at);
                    state["automatic_recoveries"] = json!(times);
                }
                state["recovery_count"] = state["recovery_count"]
                    .as_u64()
                    .unwrap_or_default()
                    .saturating_add(1)
                    .into();
                self.event(
                    bot,
                    "recovery",
                    "Recuperação iniciada: pausa, nova observação e outra ação elegível.",
                    json!({}),
                )?;
            }
            self.save(bot, &state)?;
            if !matches!(r.purpose, Purpose::Chat { .. }) {
                return Ok(json!({"status":"requested","phase":state["phase"]}));
            }
        }
        if let Purpose::Chat { reply, observed_at } = &r.purpose {
            return self.chat_reply(bot, reply, &r.candidate, *observed_at, action_id, true);
        }
        if matches!(
            r.purpose,
            Purpose::Recover {
                automatic: true,
                ..
            }
        ) {
            self.waiting(bot)?;
        }
        Ok(json!({"status":"not_applied"}))
    }
    fn waiting(&self, bot: u64) -> Result<()> {
        self.event(
            bot,
            "waiting",
            "A recuperação aguarda uma ação segura oferecida pelo servidor.",
            json!({}),
        )
    }
}
