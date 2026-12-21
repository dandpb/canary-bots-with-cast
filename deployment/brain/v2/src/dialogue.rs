//! Offline routing. Classifier outputs are advice, never game commands.
use crate::{Candidate, Observation, admission::authorized, session::Result};
use regex::Regex;
use serde_json::{Value, json};
use std::{collections::HashSet, sync::LazyLock};

macro_rules! pattern {
    ($source:literal) => {{
        static EXPRESSION: LazyLock<Regex> =
            LazyLock::new(|| Regex::new($source).expect("static pattern"));
        &*EXPRESSION
    }};
}

pub(crate) fn signals(text: &str) -> (bool, bool) {
    let lower = text.to_lowercase();
    let normalized = lower.split_whitespace().collect::<Vec<_>>().join(" ");
    let request = pattern!(
        r"\b(?:estrat[eé]gi\w*|planej\w*|pense com calma|effort max|(?:mont\w*|traç\w*|bol\w*|suger\w*) (?:um |uma )?(?:roteiro|plano|rota|ordem))\b"
    );
    let negated = pattern!(r"\b(?:n[aã]o|nem|nunca|se|mais tarde)\b");
    let deep = pattern!(r"[,.!?;]|\bmas\b")
        .split(&normalized)
        .any(|clause| {
            request.find(clause).is_some_and(|m| {
                !negated.is_match(clause)
                    && !clause.contains("depois")
                    && !pattern!(r"\bsem\b").is_match(&clause[..m.start()])
            })
        });
    if normalized.contains('?') || pattern!(r"\b(?:se|mais tarde)\b").is_match(&normalized) {
        return (deep, false);
    }
    let simple = pattern!(r"^(?:n[aã]o|nem|nunca)\b[^,.;!]*[,.;!]\s*").replace(&normalized, "");
    if negated.is_match(&simple) {
        return (deep, false);
    }
    if let Some((before, after)) = simple.split_once("antes de ") {
        return (
            deep,
            if before.trim().is_empty() {
                pattern!(r"\w+,\s*\w+").is_match(after)
            } else {
                pattern!(r"^(?:caçar|seguir|recuar|comprar|reabastecer)\b").is_match(after)
            },
        );
    }
    if pattern!(r"\w[.;,] (?:quando|assim que) [^,]+,\s*\w+").is_match(&simple)
        || pattern!(r"\bprimeiro\b.+\bassim que\b").is_match(&simple)
    {
        return (deep, true);
    }
    let Some(step) = pattern!(r"\b(?:depois|em seguida|na sequ[eê]ncia)\b").find(&simple) else {
        return (deep, false);
    };
    let strip = [' ', '.', ',', ';', '!'];
    let mut first = simple[..step.start()].trim_matches(strip);
    let mut second = simple[step.end()..].trim_matches(strip);
    if second.is_empty()
        && step.as_str() == "na sequência"
        && let Some(parts) = first.split_once(',')
    {
        (first, second) = parts;
    }
    (
        deep,
        !first.is_empty()
            && !second.is_empty()
            && !request.is_match(first)
            && !pattern!(r"^d[aeo]s?\b").is_match(second),
    )
}

fn label(item: &Candidate) -> String {
    let desc = item.description.trim();
    let desc = desc
        .strip_prefix("Guide a prudent party hunt: ")
        .unwrap_or(desc)
        .trim();
    if desc.is_empty() {
        item.id.clone()
    } else {
        format!("{} ({desc})", item.id)
    }
}
fn clarify(text: &str, actions: &[Candidate], target: Option<&Candidate>) -> String {
    let lower = text.to_lowercase();
    if ["quando", "depois", "se ", "mais tarde", "assim que"]
        .iter()
        .any(|w| lower.contains(w))
    {
        return "Quer que eu faça isso agora ou só depois da atividade atual?".into();
    }
    if let Some(item) = target {
        return format!("Você quer confirmar agora a ação {}?", label(item));
    }
    let hunts = actions
        .iter()
        .filter(|a| a.action == "hunt")
        .take(3)
        .map(label)
        .collect::<Vec<_>>();
    if hunts.len() >= 2 {
        return format!(
            "Qual destas hunts elegíveis você prefere agora: {}?",
            hunts.join("; ")
        );
    }
    let choices = actions
        .iter()
        .filter(|a| a.action != "continue")
        .take(3)
        .map(label)
        .collect::<Vec<_>>();
    if choices.is_empty() {
        return "Não há nenhuma ação elegível agora além de continuar; quer aguardar ou mudar de posição?".into();
    }
    format!(
        "Qual destas ações disponíveis você quer iniciar agora: {}?",
        choices.join("; ")
    )
}

fn act(item: &Candidate, prob: f64) -> Value {
    let title = label(item);
    let reply = if item.id.starts_with("hunt:") {
        format!("Bora! Vou propor agora a hunt {title}; pode me seguir.")
    } else {
        format!("Entendido, vou propor agora: {title}.")
    };
    json!({"decision":"act","probability":prob,"candidate_id":item.id,"reply":reply.chars().take(600).collect::<String>()})
}

fn prob(v: &Value) -> Option<f64> {
    v.as_f64().filter(|p| (0.0..=1.0).contains(p))
}
struct Answers<'a> {
    plan: f64,
    sequence: f64,
    actionable: f64,
    choice: &'a Value,
    item: Option<&'a Candidate>,
    confidence: Option<f64>,
}
impl<'a> Answers<'a> {
    fn parse(actions: &'a [Candidate], data: &'a Value) -> Option<Self> {
        let list = data["answers"].as_array()?;
        if list.len() != 4 {
            return None;
        }
        let find =
            |kind: &str, name: &str| list.iter().find(|v| v["type"] == kind && v["name"] == name);
        let predicate = |key: &str| prob(&find("predicate", key)?["probability"]);
        let choice = find("choice", "action")?;
        Some(Self {
            plan: predicate("plan")?,
            sequence: predicate("sequence")?,
            actionable: predicate("actionable")?,
            choice,
            item: actions
                .iter()
                .find(|a| a.id != "continue" && choice["choice"] == a.id),
            confidence: prob(&choice["confidence"]),
        })
    }
    fn standard(&self, actions: &[Candidate], text: &str) -> Value {
        let p = self.actionable;
        if self.plan >= 0.5 || self.sequence >= 0.5 || p <= 0.3 {
            return json!({"decision":"converse","candidate_id":null,"probability":p,"reply":""});
        }
        let ask = |target: Option<&Candidate>, probability: Option<f64>| json!({"decision":"clarify","probability":probability,"candidate_id":target.map(|a|&a.id),"reply":clarify(text,actions,target)});
        let Some(conf) = self.confidence else {
            return ask(None, None);
        };
        if p >= 0.7 {
            let Some(item) = self.item else {
                return ask(None, Some(p));
            };
            if conf >= 0.7 {
                return act(item, p.min(conf));
            }
            return ask(self.item.filter(|_| conf >= 0.5), Some(conf));
        }
        ask(self.item.filter(|_| conf >= 0.55), Some(p))
    }

    fn orders(&self, actions: &[Candidate], text: &str) -> Option<Value> {
        let lower = text.to_lowercase();
        if text.trim().is_empty()
            || text.chars().count() > 300
            || text.chars().any(|c| c < ' ')
            || [
                "estratég",
                "estrateg",
                "planej",
                "pense com calma",
                "effort max",
                "depois",
                "antes",
                "em seguida",
            ]
            .iter()
            .any(|w| lower.contains(w))
        {
            return None;
        }
        let conf = self.confidence?;
        let item = self.item?;
        if self.plan > 0.3
            || self.sequence > 0.3
            || self.actionable < 0.7
            || conf < 0.7
            || !matches!(item.id.as_str(), "follow" | "hold")
        {
            return None;
        }
        let mut allowed: HashSet<_> = actions
            .iter()
            .filter(|a| {
                a.action == a.id
                    && matches!(a.id.as_str(), "follow" | "hold" | "retreat" | "resupply")
            })
            .map(|a| a.id.as_str())
            .collect();
        if allowed.len() < 2 || !allowed.contains(item.id.as_str()) {
            return None;
        }
        let mut sum = 0.;
        for entry in self.choice["probabilities"].as_array()? {
            let key = entry["value"].as_str()?;
            let value = prob(&entry["probability"])?;
            if !allowed.remove(key)
                || (key == item.id && (value < 0.7 || (value - conf).abs() > 1e-5))
            {
                return None;
            }
            sum += value;
        }
        if !allowed.is_empty() || (sum - 1.).abs() > 0.02 {
            return None;
        }
        Some(act(item, self.actionable.min(conf)))
    }
}

pub(crate) fn route(o: &Observation, message_id: &str, response: &Value) -> Result<Value> {
    if !o.valid_shadow() {
        return Err("invalid snapshot".into());
    }
    let m = o
        .messages
        .iter()
        .find(|m| m.id == message_id)
        .ok_or("missing message")?;
    let (planning, sequence) = signals(&m.text);
    let mut result =
        json!({"planning":planning,"sequence":sequence,"standard":null,"decision2":null});
    if !planning
        && !sequence
        && authorized(o, m)
        && o.actions.len() > 1
        && o.actions.iter().any(|a| a.action != "continue")
        && let Some(answers) = Answers::parse(&o.actions, response)
    {
        result["standard"] = answers.standard(&o.actions, &m.text);
        if m.channel == "brain" {
            result["decision2"] = answers.orders(&o.actions, &m.text).unwrap_or_default();
        }
    }
    Ok(result)
}

pub(crate) fn parse(snapshot: &Value, text: &str, data: &Value, decision2: bool) -> Option<Value> {
    let actions: Vec<Candidate> = serde_json::from_value(snapshot["actions"].clone()).ok()?;
    if actions.len() < 2 || signals(text) != (false, false) {
        return None;
    }
    let answers = Answers::parse(&actions, data)?;
    if decision2 {
        answers.orders(&actions, text)
    } else {
        Some(answers.standard(&actions, text))
    }
}
