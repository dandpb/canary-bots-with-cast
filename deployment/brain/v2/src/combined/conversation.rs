//! Adapt a standard Responses body before authorization and discard unsafe
//! proposals (including the correlated tool call) after provider validation.
use super::*;
use router::{CONFLICT, excluded, valid_hunt};

pub struct Dialogue<'a> {
    pub snapshot: &'a Value,
    pub text: &'a str,
    pub memory: &'a Value,
    pub authorized: bool,
    pub deep: bool,
    pub internal: bool,
}

pub fn advisory_only(text: &str) -> bool {
    text.contains('?') || lang::advice().is_match(&fold(text))
}

fn measures(offers: &[Route], command: &str) -> Value {
    let mut result = json!({});
    if lang::rate().is_match(command) {
        result["last_xp_per_minute"] = Value::Object(
            offers
                .iter()
                .map(|r| (r.key.to_owned(), json!(r.xp_min)))
                .collect(),
        );
    }
    if re!(r"\b(?:andares?|andar|pisos?|escadas?)\b").is_match(command) {
        result["entry_floors"] = Value::Object(
            offers
                .iter()
                .map(|r| (r.key.to_owned(), json!(r.floor)))
                .collect(),
        );
        if let [a, b] = offers {
            result["floor_gap"] = json!(a.floor.abs_diff(b.floor))
        }
    }
    if command.contains("ida e volta") {
        result["round_trip_same_path_tiles"] = Value::Object(
            offers
                .iter()
                .map(|r| (r.key.to_owned(), json!(r.distance.checked_mul(2))))
                .collect(),
        );
    }
    if let [a, b] = offers
        && a.distance != b.distance
        && re!(r"\b(?:economiz\w*|diferenca|mais curt[ao])\b").is_match(command)
    {
        result["shorter_route"] = json!(if a.distance < b.distance {
            a.key
        } else {
            b.key
        });
        result["tiles_saved"] = json!(a.distance.abs_diff(b.distance));
    }
    result
}
fn facts(o: &Value, mut offers: Vec<Route>, command: &str) -> Value {
    offers.sort_by_key(|r| (r.distance, r.key));
    let mut result = json!({});
    for (i, r) in offers.iter().enumerate() {
        let savings = Value::Object(
            offers
                .iter()
                .skip(i + 1)
                .take(4)
                .filter(|s| s.distance > r.distance)
                .map(|s| (s.name.to_owned(), json!(s.distance - r.distance)))
                .collect(),
        );
        result[r.key] = json!({"name":r.name,"casas":r.distance,"savings_vs":savings,"xp_per_minute":r.xp_min,"conflict":excluded(o,command,r)});
    }
    result
}
fn floors(o: &Value) -> Value {
    let z = floor(o);
    let mut result = json!({});
    for a in actions(o).iter().filter(|a| kind(a) == "hunt") {
        if let Some(c) = re!(r", dist \d+, (?:same floor|floor (\d+))[,)]").captures(description(a))
        {
            let dest = match c.get(1) {
                Some(m) => match m.as_str().parse::<i64>() {
                    Ok(v) => v,
                    Err(_) => continue,
                },
                None => z,
            };
            let direction = if dest > z { "descer" } else { "subir" };
            result[id(a)] = json!(if dest == z {
                format!("mesmo andar ({z})")
            } else {
                format!("{direction} do andar {z} para o {dest}")
            });
        }
    }
    result
}
fn present(v: &Value) -> bool {
    v.as_object().is_some_and(|obj| !obj.is_empty())
}
impl Dialogue<'_> {
    fn offers(&self) -> Vec<Route<'_>> {
        let events: Vec<_> = array(self.memory)
            .iter()
            .filter(|e| e["kind"] == "observed_episode")
            .collect();
        routes(self.snapshot, &events)
    }
    fn can_wait(&self) -> bool {
        actions(self.snapshot).iter().any(|a| id(a) == "continue")
    }
    fn effort(&self) -> (&'static str, u64) {
        if self.authorized && self.deep {
            if re!(r"(?i)\beffort\s+max\b").is_match(self.text) {
                ("max", 4096)
            } else {
                ("high", 2048)
            }
        } else if self.authorized && (self.internal || signals(self.text).1) {
            ("low", 768)
        } else {
            ("none", 384)
        }
    }
    pub fn prepare(&self, body: &mut Value) -> Result<(), String> {
        self.prepare_variant(Policy::Combined, body)
    }
    pub fn prepare_variant(&self, policy: Policy, body: &mut Value) -> Result<(), String> {
        let mut context: Value =
            serde_json::from_str(body["input"].as_str().ok_or("missing input")?)
                .map_err(|_| "invalid input")?;
        let bot = context["state"]["bot"]
            .as_object_mut()
            .ok_or("missing bot")?;
        for field in ["health", "mana"] {
            let amount = bot.remove(field).ok_or("missing health or mana")?;
            bot.insert(format!("{field}_percent"), amount);
        }
        let mut instructions = body["instructions"]
            .as_str()
            .ok_or("missing instructions")?
            .to_owned();
        instructions.push_str(lang::STYLE);
        if !self.authorized {
            instructions.push_str(" Explicitly decline unauthorized orders. Only the registered leader can issue them.");
        } else if !self.internal {
            instructions.push_str(lang::PLAYER);
        }
        if policy != Policy::E && self.authorized && self.deep {
            let floors = floors(self.snapshot);
            if present(&floors) {
                context["route_floors"] = floors;
                instructions.push_str(lang::COMPARE);
            }
        }
        if !self.internal && policy == Policy::G {
            instructions.push_str(lang::G_FACTS);
            if self.deep && self.authorized {
                let facts = facts(self.snapshot, self.offers(), &fold(self.text));
                if present(&facts) {
                    context["route_facts"] = facts;
                    instructions.push_str(lang::G_COMPARE);
                }
            }
        }
        if !self.internal && policy == Policy::Combined {
            if !self.deep {
                instructions.push_str(lang::FACTS)
            }
            if !self.authorized || advisory_only(self.text) {
                if self.authorized && !self.can_wait() {
                    return Err("advice requires an offered continue action".into());
                }
                instructions.push_str(lang::READ_ONLY);
                *body
                    .pointer_mut("/tools/0/parameters/properties/candidate_id/enum")
                    .ok_or("missing objective tool")? = json!(["continue"]);
            }
            let measurements = measures(&self.offers(), &fold(self.text));
            if present(&measurements) {
                context["route_measurements"] = measurements;
            }
        }
        let (effort, limit) = self.effort();
        body["instructions"] = json!(instructions);
        body["input"] = json!(crate::providers::json_text(&context));
        body["reasoning"] = json!({"effort":effort});
        body["max_output_tokens"] = json!(limit);
        Ok(())
    }
    fn advisory_reply(&self, command: &str) -> String {
        if lang::rate().is_match(command) {
            let mut rates: Vec<_> = self
                .offers()
                .into_iter()
                .filter_map(|r| Some((r.xp_min?, r.name)))
                .collect();
            rates.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| b.1.cmp(a.1)));
            if !rates.is_empty() {
                let measured = rates
                    .iter()
                    .map(|(rate, name)| format!("{name} ({} XP/min)", number(*rate, false)))
                    .collect::<Vec<_>>()
                    .join(", ");
                let report = format!("Em ordem de rendimento observado: {measured}.");
                if report.chars().count() <= 600 {
                    return report;
                }
            }
        }
        "Não vou iniciar uma ação. Pode esclarecer o que deseja comparar?".into()
    }
    fn guard_g(&self, command: &str, key: &str) -> Option<String> {
        if lang::advice_only().is_match(command) {
            return Some("Vou manter o objetivo atual. Quer que eu detalhe a comparação?".into());
        }
        if !key.starts_with("hunt:") {
            return None;
        }
        let conflict = self
            .offers()
            .iter()
            .find(|r| r.key == key)
            .map(|r| excluded(self.snapshot, command, r))
            .unwrap_or_else(|| "dados da rota incompletos".into());
        if !conflict.is_empty() {
            return Some(format!(
                "Não vou iniciar essa caçada ({conflict}). Quer escolher outra rota?"
            ));
        }
        (!valid_hunt(self.snapshot, self.text, key)).then(|| CONFLICT.into())
    }
    fn guard_combined(&self, command: &str, key: &str) -> Option<String> {
        if !self.authorized || advisory_only(self.text) {
            return Some(self.advisory_reply(command));
        }
        if !key.starts_with("hunt:") {
            return None;
        }
        let mut step = command.to_owned();
        if signals(self.text).1 {
            let first = re!(r"\b(?:depois|em seguida|na sequencia|antes de)\b")
                .split(command)
                .next()
                .unwrap_or_default();
            step = re!(r"\bcacar (em |na |no )")
                .replace_all(first, "$1")
                .into_owned();
            if re!(r"\b(?:reabastec\w*|abastec\w*|compr\w*|recu\w*|espere|aguarde|siga|segue)\b")
                .is_match(&step)
            {
                return Some("A caçada deve esperar a primeira etapa.".into());
            }
        }
        (!valid_hunt(self.snapshot, &step, key)).then(|| CONFLICT.into())
    }
    pub fn guard(&self, proposal: Value) -> Result<Value, String> {
        self.guard_variant(Policy::Combined, proposal)
    }
    pub fn guard_variant(&self, policy: Policy, mut proposal: Value) -> Result<Value, String> {
        let key = proposal["candidate_id"]
            .as_str()
            .ok_or("missing candidate")?;
        if self.authorized && !actions(self.snapshot).iter().any(|a| id(a) == key)
            || !self.authorized && key != "continue"
        {
            return Err("response proposed an unavailable objective".into());
        }
        if proposal["reply"]
            .as_str()
            .is_none_or(|s| s.chars().count() > 600)
        {
            return Err("response reply is invalid".into());
        }
        let effort = self.effort().0;
        if !self.internal && key != "continue" {
            let command = fold(self.text);
            let refusal = match policy {
                Policy::G => self.guard_g(&command, key),
                Policy::Combined => self.guard_combined(&command, key),
                _ => None,
            };
            if let Some(reply) = refusal {
                if !self.can_wait() {
                    return Err(
                        "proposal conflicts with request and continue is unavailable".into(),
                    );
                }
                return Ok(
                    json!({"candidate_id":"continue","reply":reply,"effort":effort,"tool_call":{}}),
                );
            }
        }
        proposal["effort"] = json!(effort);
        Ok(proposal)
    }
}

// Python's default :g display uses six significant digits.
fn number(value: f64, signed: bool) -> String {
    let scientific = format!("{value:.5e}");
    let Some((mantissa, exp)) = scientific.split_once('e') else {
        return value.to_string();
    };
    let exponent = exp.parse::<i32>().unwrap_or_default();
    let sign = if signed && value.is_sign_positive() {
        "+"
    } else {
        ""
    };
    if !(-4..6).contains(&exponent) {
        format!(
            "{sign}{}e{exponent:+03}",
            mantissa.trim_end_matches('0').trim_end_matches('.')
        )
    } else {
        let s = format!("{value:.digits$}", digits = (5 - exponent) as usize);
        format!(
            "{sign}{}",
            if s.contains('.') {
                s.trim_end_matches('0').trim_end_matches('.')
            } else {
                &s
            }
        )
    }
}

/// Experimental E/F/G factual summaries. Combined has no model reflection.
pub fn reflect(policy: Policy, candidate: &str, outcome: &Value) -> Option<String> {
    if policy == Policy::Combined {
        return None;
    }
    let status = string(&outcome["status"]);
    let reason = string(&outcome["reason"]);
    let metrics = &outcome["metrics"];
    let extra = policy != Policy::E;
    let mut result = match status {
        "accepted" | "running" => {
            return Some("A ação está em andamento, ainda sem confirmação de conclusão.".into());
        }
        "completed" if extra && reason == "party_rejoined" => {
            return Some("Voltei ao grupo.".into());
        }
        "completed" if extra && reason == "hold_finished" => {
            return Some("O período de espera terminou.".into());
        }
        "completed" => "A ação foi concluída.",
        "rejected" => "A ação foi recusada.",
        "failed" => "A ação falhou.",
        "expired" => "O prazo da ação terminou.",
        "cancelled" => "A ação foi cancelada.",
        _ => return None,
    }
    .to_owned();
    if candidate == "retreat" && status == "completed" {
        if reason != "temple_reached" || metrics["retreat_arrived"].as_f64() != Some(1.) {
            return Some("O recuo terminou sem confirmação da posição final.".into());
        }
        let zone = if metrics["retreat_protected"].as_f64() == Some(1.) {
            " em zona de proteção"
        } else {
            ""
        };
        return Some(format!("Cheguei perto do templo{zone}."));
    }
    if candidate == "resupply" {
        match (status, reason) {
            ("completed", "supplies_bought_and_party_rejoined") => {
                result = "Concluí a compra e voltei ao grupo.".into()
            }
            ("completed", "supplies_bought") => result = "Concluí a compra em modo solo.".into(),
            ("completed", _) => {}
            (_, "return_route_unavailable") => {
                result = "Não consegui voltar ao grupo porque a rota estava indisponível.".into()
            }
            (_, "purchase_incomplete_or_insufficient_funds") => {
                result = "A compra ficou incompleta ou o saldo foi insuficiente.".into()
            }
            _ => {}
        }
        if let Some(delta) = metrics["supply_delta"].as_f64() {
            result += &format!(" Saldo de poções: {}.", number(delta, true))
        }
    }
    if candidate.starts_with("target:") && status == "completed" && reason == "preference_applied" {
        return Some("A preferência de alvo foi aplicada.".into());
    }
    let interrupted =
        candidate.starts_with("hunt:") && status == "cancelled" && reason == "authority_changed";
    if candidate.starts_with("hunt:") {
        if interrupted {
            result = "A caçada foi interrompida por mudança de autoridade.".into()
        }
        let mut gains = vec![];
        if let Some(xp) = metrics["xp_delta"].as_f64() {
            gains.push(format!("{} XP", number(xp, true)))
        }
        if let Some(n) = metrics["defeats_delta"].as_f64() {
            gains.push(format!(
                "{} derrota{}",
                number(n, false),
                if n == 1. { "" } else { "s" }
            ))
        }
        if !gains.is_empty() {
            result += &format!(" Variação registrada: {}.", gains.join(" e "))
        }
    }
    if extra
        && status != "completed"
        && !interrupted
        && !(candidate == "resupply" && reason == "return_route_unavailable")
    {
        let why = if candidate.starts_with("target:") && reason == "candidate_no_longer_eligible" {
            "O alvo deixou de ser elegível."
        } else {
            lang::reason(reason)
        };
        if !why.is_empty() {
            result.push(' ');
            result.push_str(why)
        }
    }
    Some(result)
}
