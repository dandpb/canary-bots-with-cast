//! Resolve explicit orders before a classifier; validate route constraints again
//! on the classifier's proposal. A missing result delegates to conversation.
use super::*;

fn route(decision: &str, key: Option<&str>, reply: &str) -> Value {
    json!({"decision":decision,"candidate_id":key,"probability":null,"reply":reply})
}
fn act(key: &str, reply: &str) -> Value {
    route("act", Some(key), reply)
}
fn clarify(reply: &str) -> Value {
    route("clarify", None, reply)
}
fn converse(reply: &str) -> Value {
    route("converse", None, reply)
}
fn propose<'a>(mut options: impl Iterator<Item = &'a Value>, reply: &str) -> Value {
    match (options.next(), options.next()) {
        (None, _) => converse("Essa opção não está disponível agora."),
        (Some(a), None) => act(id(a), reply),
        _ => clarify("Qual das opções você quer seguir?"),
    }
}
fn pick(options: &[(&str, &str)], goal: &str, empty: &str) -> Value {
    match options {
        [] => converse(empty),
        [(key, name)] => act(
            key,
            &format!("Vou te guiar até {name}{goal}. Pode me seguir."),
        ),
        _ => {
            let mut names: Vec<_> = options.iter().map(|o| o.1).collect();
            names.sort_unstable();
            clarify(&format!(
                "Qual dessas rotas você prefere: {}?",
                names.join(", ")
            ))
        }
    }
}
fn legacy_offer(a: &Value) -> (&str, Vec<String>) {
    let description = description(a)
        .strip_prefix("Guide a prudent party hunt: ")
        .unwrap_or(description(a));
    let (name, meta) = description.split_once(" (").unwrap_or((description, ""));
    let targets = meta
        .strip_suffix(')')
        .and_then(|m| m.split_once(", targets: "))
        .map(|(_, raw)| compact(raw).split(", ").map(str::to_owned).collect())
        .unwrap_or_default();
    (name, targets)
}
fn family(term: &str) -> &str {
    match lang::family(term) {
        "" => term,
        k => k,
    }
}
fn target_f(targets: &[String], term: &str) -> bool {
    let key = family(term);
    targets.iter().any(|t| {
        key == t
            || key == format!("{t}s")
            || matches!(key, "pirate" | "dwarf") && t.starts_with(&format!("{key} "))
    })
}
fn order(o: &Value, command: &str) -> Option<Value> {
    let (kind_name, reply) = lang::order(command)?;
    Some(propose(
        actions(o).iter().filter(|a| kind(a) == kind_name),
        reply,
    ))
}
fn normalize(text: &str) -> String {
    let folded = compact(text);
    let command = re!(r"^por favor,? |,? por favor$")
        .replace_all(folded.trim_end_matches(['!', '.', ' ']), "");
    command
        .strip_suffix(" agora")
        .unwrap_or(&command)
        .to_owned()
}
fn route_e(o: &Value, text: &str, fallback: Option<&Value>) -> Option<Value> {
    let folded = compact(text);
    let command = re!(r"^por favor,? |,? por favor$")
        .replace_all(folded.trim_end_matches(['!', '.', ' ']), "");
    let command = re!(r"^nao planej(?:a|e)(?: nada)? agora, (?:so|apenas) ").replace(&command, "");
    let command = command.strip_suffix(", bora").unwrap_or(&command);
    let command = command.strip_suffix(" agora").unwrap_or(command);
    if let Some(choice) = order(o, command) {
        return Some(choice);
    }
    let hunts = actions(o).iter().filter(|a| kind(a) == "hunt");
    if command.contains('?')
        || re!(r"\b(?:se|quando|amanha|depois|mais tarde|nunca)\b").is_match(command)
    {
        return Some(converse(""));
    }
    if lang::reference().is_match(command) && hunts.clone().count() > 1 {
        return Some(clarify("Qual é o nome da rota que você quer?"));
    }
    if lang::generic().is_match(command) {
        return Some(propose(hunts, "Vou guiar a caçada. Pode me seguir."));
    }
    if let Some(c) = lang::named().captures(command) {
        let choices: Vec<_> = hunts
            .filter(|a| {
                let (name, targets) = legacy_offer(a);
                let matches = |s: &str| {
                    compact(name) == s || targets.iter().any(|t| s == t || s == format!("{t}s"))
                };
                matches(&c[1]) && c.get(2).is_none_or(|m| !matches(m.as_str()))
            })
            .collect();
        if choices.is_empty() {
            return Some(converse(
                "Não encontrei uma rota disponível para esse destino.",
            ));
        }
        return Some(propose(
            choices.into_iter(),
            "Vou guiar a caçada até lá. Pode me seguir.",
        ));
    }
    if re!(r"\b(?:nao|nem|sem)\b").is_match(command) {
        return Some(converse(""));
    }
    fallback.filter(|f| f.is_object()).cloned()
}
fn route_f(o: &Value, text: &str, fallback: Option<&Value>) -> Option<Value> {
    let folded = compact(text);
    let command = folded.trim_end_matches(['!', '.', ' ']);
    if command.contains('?') || lang::deferred().is_match(command) {
        return Some(converse(""));
    }
    let command = re!(r"^(?:mudei de ideia|pensando melhor|por favor)[,.!]? |,? por favor$")
        .replace_all(command, "");
    let mut command = command.strip_suffix(" agora").unwrap_or(&command);
    if re!(r"^(?:fica|fique|espera|espere) (?:ai|aqui) mesmo$").is_match(command) {
        command = command.strip_suffix(" mesmo").unwrap_or(command);
    }
    if let Some(focus) = lang::focus().captures(command) {
        let target = family(&focus[1]);
        let choices = actions(o)
            .iter()
            .filter(|a| kind(a) == "target" && compact(monster(a)) == target);
        return Some(propose(choices, &format!("Vou priorizar {target}.")));
    }
    if !lang::generic().is_match(command)
        && !lang::reference().is_match(command)
        && let Some(c) = lang::guide().captures(command)
    {
        let choices: Vec<_> = actions(o)
            .iter()
            .filter(|a| kind(a) == "hunt")
            .filter_map(|a| {
                let (name, targets) = legacy_offer(a);
                let place = compact(name);
                if c.get(3)
                    .is_some_and(|m| place == m.as_str() || target_f(&targets, m.as_str()))
                {
                    return None;
                }
                let matches = if let Some(m) = c.get(2) {
                    place == c[1] && target_f(&targets, m.as_str())
                } else {
                    place == c[1] || target_f(&targets, &c[1])
                };
                matches.then_some((id(a), name))
            })
            .collect();
        let goal = c
            .get(2)
            .map(|m| format!(" para caçar {}", m.as_str()))
            .unwrap_or_default();
        return Some(pick(
            &choices,
            &goal,
            "Não encontrei uma rota disponível para esse pedido.",
        ));
    }
    order(o, command).or_else(|| route_e(o, text, fallback))
}
fn monster(a: &Value) -> &str {
    description(a)
        .strip_prefix("Prioritize visible monster ")
        .unwrap_or(description(a))
}
pub(super) fn excluded(o: &Value, command: &str, r: &Route) -> String {
    if !r.accepts(level(o)) {
        return "nível incompatível".into();
    }
    if r.floor != floor(o) && lang::same_router().is_match(command) {
        return "mudança de andar".into();
    }
    if lang::limit()
        .captures_iter(command)
        .any(|c| c[1].parse::<u64>().is_ok_and(|n| r.distance > n))
    {
        return "distância acima do limite".into();
    }
    for target in &r.targets {
        for alias in aliases(target) {
            if re!(r"\b(?:sem|evite|evitar|exceto) ")
                .find_iter(command)
                .any(|m| {
                    command[m.end()..].strip_prefix(&alias).is_some_and(|tail| {
                        re!(r"^(?:$|[,.!?;]| (?:e|mas|no|na|em|ate|com|por)\b)").is_match(tail)
                    })
                })
            {
                return format!("alvo excluído: {target}");
            }
        }
    }
    String::new()
}
pub(super) const CONFLICT: &str =
    "Não encontrei uma rota disponível que combine o destino e o alvo pedidos.";
fn allowed<'a>(o: &'a Value, command: &str) -> (Vec<Route<'a>>, bool) {
    let offers = routes(o, &[]);
    let mut pieces = lang::exclude().split(command);
    let positive = pieces.next().unwrap_or_default();
    let negatives: Vec<_> = pieces.collect();
    let mut viable: Vec<_> = offers
        .iter()
        .filter(|r| {
            excluded(o, command, r).is_empty() && !negatives.iter().any(|term| r.matches(term))
        })
        .collect();
    let reverse = lang::reversed_order().captures(positive);
    let order = lang::location().captures(positive);
    let direct = if let Some(c) = reverse {
        viable.retain(|r| compact(r.name) == c[2] && r.target(&c[1]));
        c.get(3).is_some() || positive.starts_with("vamos ") || positive.starts_with("bora ")
    } else if !lang::generic().is_match(positive)
        && let Some(c) = order
    {
        viable.retain(|r| {
            if let Some(t) = c.get(2) {
                compact(r.name) == c[1] && r.target(t.as_str())
            } else {
                r.matches(&c[1])
            }
        });
        true
    } else {
        let names: Vec<_> = offers.iter().map(|r| compact(r.name)).collect();
        let mentioned = phrases(positive, names.iter().map(String::as_str).collect());
        if !mentioned.is_empty() {
            viable.retain(|r| mentioned.iter().any(|m| m.2 == compact(r.name)))
        }
        if let Some(target) =
            re!(r"\bcacar ([\w -]+?)(?: (?:em|na|no|por favor)\b|[,!.]|$)").captures(positive)
        {
            viable.retain(|r| r.target(&target[1]));
        }
        false
    };
    let ids: HashSet<_> = viable.into_iter().map(|r| r.key).collect();
    (
        offers.into_iter().filter(|r| ids.contains(r.key)).collect(),
        direct,
    )
}
pub(super) fn valid_hunt(o: &Value, text: &str, key: &str) -> bool {
    allowed(o, &normalize(text)).0.iter().any(|r| r.key == key)
}
fn route_g(o: &Value, text: &str, command: &str, fallback: Option<&Value>) -> Option<Value> {
    if let Some(switch) = lang::switch().captures(command) {
        return route_f(o, &format!("Foca {}", &switch[1]), fallback);
    }
    if o["bot"]["objective_running"] == true
        && o["bot"]["objective"] == "hold"
        && re!(r"\b(?:mantem|mantenha|continua) a pausa$").is_match(command)
    {
        return Some(converse("Vou manter a pausa atual."));
    }
    if !lang::reference().is_match(command) {
        let (options, direct) = allowed(o, command);
        if direct {
            let goal = re!(r"\bcacar ([\w -]+?)(?: (?:em|na|no) |,|$)")
                .captures(command)
                .map(|m| format!(" para caçar {}", &m[1]))
                .unwrap_or_default();
            return Some(pick(
                &options.iter().map(|r| (r.key, r.name)).collect::<Vec<_>>(),
                &goal,
                CONFLICT,
            ));
        }
    }
    let result = route_f(o, text, fallback)?;
    let key = string(&result["candidate_id"]);
    if result["decision"] == "act" && key.starts_with("hunt:") && !valid_hunt(o, text, key) {
        return Some(converse(CONFLICT));
    }
    Some(result)
}
fn focus(o: &Value, term: &str, direction: &str) -> Value {
    let mut choices = vec![];
    for a in actions(o).iter().filter(|a| kind(a) == "target") {
        let name = monster(a);
        if !aliases(name).iter().any(|n| n == term) {
            continue;
        }
        let mut visible = array(&o["nearby"]).iter().filter(|m| {
            m["id"]
                .as_u64()
                .is_some_and(|n| format!("target:{n}") == id(a))
        });
        let Some(distance) = visible
            .next()
            .filter(|m| m["name"] == name && visible.next().is_none())
            .and_then(|m| position_distance(o, m))
        else {
            return clarify("Não consigo comparar as posições. Qual alvo você quer?");
        };
        choices.push((distance, id(a), name));
    }
    let far = matches!(direction, "longe" | "distante");
    let Some(best) = choices
        .iter()
        .map(|c| c.0)
        .reduce(if far { u64::max } else { u64::min })
    else {
        return converse("Não vejo esse alvo entre os que posso priorizar.");
    };
    choices.retain(|c| c.0 == best);
    if let [(_, key, name)] = choices.as_slice() {
        let which = if far { "distante" } else { "perto" };
        act(key, &format!("Vou priorizar o {name} mais {which}."))
    } else {
        clarify("Há alvos à mesma distância. Qual deles você quer?")
    }
}
fn local(o: &Value, command: &str) -> Option<Value> {
    if let Some(c) = lang::focus().captures(command)
        && let Some(r) = lang::relative().captures(&c[1])
    {
        return Some(focus(o, &r[1], &r[2]));
    }
    let distance = lang::distance().captures(command);
    let pair = lang::pair().captures(command);
    if distance.is_none() && pair.is_none() {
        return None;
    }
    let options: Vec<_> = routes(o, &[])
        .into_iter()
        .filter(|r| {
            excluded(o, command, r).is_empty()
                && distance
                    .as_ref()
                    .is_none_or(|c| c[1].parse().ok() == Some(r.distance))
                && pair
                    .as_ref()
                    .is_none_or(|c| r.target(&c[1]) && r.target(&c[2]))
        })
        .map(|r| (r.key, r.name))
        .collect();
    if let [(_, name)] = options.as_slice()
        && distance.is_some_and(|c| c.get(2).is_some())
    {
        return Some(clarify(&format!("Você quer seguir para {name}?")));
    }
    Some(pick(
        &options,
        if pair.is_some() {
            " para caçar os dois alvos"
        } else {
            ""
        },
        "Não encontrei uma rota disponível que atenda ao pedido.",
    ))
}
fn player_reply(o: &Value, mut result: Value) -> Value {
    let reply = string(&result["reply"]);
    if !lang::internal().is_match(reply) && reply.chars().count() <= 600 {
        return result;
    }
    if result["decision"] == "clarify" {
        result["candidate_id"] = Value::Null;
        result["reply"] = json!("Pode confirmar qual opção você quer?");
    } else if result["decision"] == "act"
        && let Some(a) = actions(o)
            .iter()
            .find(|a| a["id"] == result["candidate_id"])
    {
        result["reply"] = json!(match kind(a) {
            "follow" => "Vou te acompanhar.",
            "hold" => "Vou manter a posição.",
            "retreat" => "Vou iniciar o recuo.",
            "resupply" => "Vou tentar repor as poções.",
            "target" => "Vou priorizar o alvo pedido.",
            "hunt" => "Vou guiar a caçada. Pode me seguir.",
            _ => "Vou tentar fazer isso.",
        });
    } else {
        return clarify("Pode especificar melhor o pedido?");
    }
    result
}

pub fn route_variant(
    policy: Policy,
    o: &Value,
    text: &str,
    authorized: bool,
    fallback: Option<&Value>,
) -> Option<Value> {
    if !authorized || signals(text) != (false, false) {
        return None;
    }
    match policy {
        Policy::E => return route_e(o, text, fallback),
        Policy::F => return route_f(o, text, fallback),
        _ => {}
    }
    let command = normalize(text);
    if command.contains('?')
        || lang::deferred().is_match(&command)
        || re!(r"\bnao agora\b").is_match(&compact(text))
    {
        return Some(converse(""));
    }
    if policy == Policy::G {
        return route_g(o, text, &command, fallback);
    }
    local(o, &command)
        .or_else(|| route_g(o, text, &command, fallback))
        .map(|r| player_reply(o, r))
}
pub fn route_dialogue(
    snapshot: &Value,
    text: &str,
    authorized: bool,
    fallback: Option<&Value>,
) -> Option<Value> {
    route_variant(Policy::Combined, snapshot, text, authorized, fallback)
}
