//! Split the provider round trip in two so no SQLite transaction (or worker
//! lock) is held while the operator waits. Revalidate against the latest
//! observation, then let the worker enforce TTL and durable intent admission.
use super::*;

#[derive(Debug, Clone)]
pub struct Chat {
    pub snapshot: Value,
    pub memory: Vec<Value>,
    pub text: String,
    pub act: bool,
    observed_at: f64,
    revision: u64,
    token: String,
}

impl Supervisor<'_> {
    pub(super) fn entries(&self, bot: u64) -> Result<Vec<Value>> {
        let record = get::<Value>(self.db, "operator_chat", &bot.to_string())?.unwrap_or_default();
        Ok(record["entries"].as_array().cloned().unwrap_or_default())
    }
    fn append(&self, bot: u64, entry: Value) -> Result<()> {
        let mut entries = self.entries(bot)?;
        entries.push(entry);
        put(
            self.db,
            "operator_chat",
            &bot.to_string(),
            &json!({"entries":&entries[entries.len().saturating_sub(30)..]}),
        )
    }
    pub fn begin_chat(&self, bot: u64, text: &str, act: bool) -> Result<Chat> {
        let live = self.snapshot(bot)?;
        if text.trim().is_empty() || text.chars().count() > 1024 {
            return Err(CHAT_LIMIT.into());
        }
        if act && self.managed(bot)? {
            return Err(CHAT_MANAGED.into());
        }
        let history = self.entries(bot)?;
        let mut memory = history[history.len().saturating_sub(6)..].to_vec();
        memory.extend(self.advice(bot)?);
        for episode in self
            .rows("episode", bot, 60)?
            .iter()
            .filter(|v| v["terminal"] == true)
            .take(3)
        {
            memory.push(json!({
                "kind":"observed_episode",
                "candidate":episode["candidate"],
                "status":episode["status"],
                "metrics":episode.get("metrics").cloned().unwrap_or_else(||json!({})),
            }));
        }
        let chat = Chat {
            snapshot: self.offers(&live.snapshot, false)?,
            memory,
            text: text.into(),
            act,
            observed_at: live.received,
            revision: self.revision(bot)?,
            token: id(),
        };
        let reserved = self.db.execute(
            "INSERT OR IGNORE INTO temp.supervisor(kind,key,data)
             SELECT 'chat',?,json_quote(?)
             WHERE (SELECT count(*) FROM temp.supervisor WHERE kind='chat') < 3",
            params![bot.to_string(), chat.token],
        )?;
        if reserved != 1 {
            return Err(CHAT_BUSY.into());
        }
        self.append(bot, json!({"speaker":"human","text":text,"at":self.at}))?;
        Ok(chat)
    }
    fn release(&self, chat: &Chat) -> Result<u64> {
        let bot = bot_id(&chat.snapshot)?;
        if self.db.execute(
            "DELETE FROM temp.supervisor WHERE kind='chat' AND key=? AND data=json_quote(?)",
            params![bot.to_string(), chat.token],
        )? != 1
        {
            return Err(CHAT_ENDED.into());
        }
        Ok(bot)
    }
    pub fn fail_chat(&self, chat: &Chat) -> Result<()> {
        let bot = self.release(chat)?;
        self.event(
            bot,
            "failure",
            "Conversa indisponível; nenhuma ordem aplicada.",
            json!({}),
        )
    }
    pub fn end_chat(&self, chat: &Chat, candidate: &str, reply: &str) -> Result<Decision> {
        let bot = self.release(chat)?;
        let latest = self.snapshot(bot)?.snapshot;
        let s = &chat.snapshot;
        if chat.act
            && candidate != "continue"
            && latest["world"] == s["world"]
            && latest["lease"] == s["lease"]
            && latest["objective_generation"] == s["objective_generation"]
            && latest["bot"]["position"][2] == s["bot"]["position"][2]
            && self.revision(bot)? == chat.revision
            && !self.managed(bot)?
            && offered(s, candidate)
            && offered(&self.offers(&latest, false)?, candidate)
        {
            let mut request = Request::new(
                s.clone(),
                candidate,
                Purpose::Chat {
                    reply: reply.into(),
                    observed_at: chat.observed_at,
                },
            );
            request.source = "operator_chat";
            return Ok(Decision::Send(request));
        }
        Ok(Decision::Reply(self.chat_reply(
            bot,
            reply,
            candidate,
            chat.observed_at,
            None,
            chat.act,
        )?))
    }
    pub(super) fn chat_reply(
        &self,
        bot: u64,
        reply: &str,
        candidate: &str,
        observed_at: f64,
        action: Option<&str>,
        act: bool,
    ) -> Result<Value> {
        let execution = if action.is_some() {
            "requested"
        } else {
            "not_applied"
        };
        self.append(bot,json!({"speaker":"bot","text":reply,"at":self.at,"candidate":candidate,"action_id":action,
            "execution":execution,"observed_at":observed_at}))?;
        Ok(
            json!({"reply":reply,"action_id":action,"status":if act{execution}else{"conversation_only"}}),
        )
    }
}
