use super::*;
use constraints::{constraints, reserve_f};

fn context<'a>(memory: &'a Value, policy: Policy) -> (String, Vec<&'a Value>) {
    let mut advice = Vec::new();
    let mut events = Vec::new();
    // Supervisor guidance is newest first, observed episodes oldest first.
    let mut record = |entry: &'a Value| match string(&entry["kind"]) {
        "operator_advice" => advice.push(string(&entry["text"])),
        "observed_episode" => events.push(entry),
        _ => (),
    };
    for entry in array(&memory["episodes"]) {
        record(entry);
    }
    let records = array(&memory["operator_advice"]);
    if policy == Policy::Combined {
        records.iter().rev().for_each(record);
    } else {
        records.iter().for_each(record);
    }
    if let Some(text) = memory["operator_advice"].as_str() {
        advice.push(text);
    }
    let separator = if policy == Policy::F { " " } else { "\n" };
    (fold(&advice.join(separator)), events)
}

fn safe(o: &Value) -> bool {
    o["bot"]["alive"] == true
        && o["bot"]["health"].as_u64().is_some_and(|n| n >= 80)
        && array(&o["messages"]).is_empty()
        && (!o["party"].is_null() || o["autonomous"] == true)
        && !array(&o["party"]["status"])
            .iter()
            .any(|m| m["online"] == true && m["health"].as_u64().is_some_and(|n| n < 50))
}
fn fighting(o: &Value) -> bool {
    !array(&o["nearby"]).is_empty() || actions(o).iter().any(|a| kind(a) == "target")
}
fn nearest(o: &Value, advice: &str) -> HashSet<String> {
    let Some(request)=re!(r"\b(?:foque|foca|priorize|prioriza|ataque|ataca|mire|mira) (?:primeiro )?(?:[oa] |n[oa] )?([\w -]+?) (?:mais perto|mais proxim[ao]|de menor distancia)\b").captures(advice) else{return HashSet::new()};
    if re!(r"\b(?:nao|evite|exceto|se|sem)\b").is_match(advice) {
        return HashSet::new();
    }
    let distances: HashMap<_, _> = array(&o["nearby"])
        .iter()
        .filter_map(|m| {
            let key = format!("target:{}", m["id"].as_u64()?);
            let name = m["name"].as_str()?;
            let distance = position_distance(o, m)?;
            (distance <= 6
                && actions(o).iter().any(|a| {
                    kind(a) == "target"
                        && id(a) == key
                        && description(a) == format!("Prioritize visible monster {name}")
                })
                && aliases(name).iter().any(|t| *t == request[1]))
            .then_some((key, distance))
        })
        .collect();
    let best = distances.values().min().copied();
    distances
        .into_iter()
        .filter_map(|(k, d)| (Some(d) == best).then_some(k))
        .collect()
}

fn usable(r: &Route, o: &Value, events: &[&Value]) -> bool {
    let mut recent = events.iter().rev().filter(|e| e["candidate"] == r.key);
    r.accepts(level(o))
        && !(0..2).all(|_| {
            recent.next().is_some_and(|e| {
                e["status"] == "failed"
                    && matches!(
                        string(&e["reason"]),
                        "route_unavailable" | "floor_route_unavailable" | "walk_desync"
                    )
            })
        })
}
fn rotate(pool: &mut Vec<&Route>, advice: &str, events: &[&Value]) -> bool {
    if pool.len() < 2 || !re!(r"\b(?:alterne|alternar|varie|variar)\b").is_match(advice) {
        return false;
    }
    let Some(c) =
        re!(r"\b(um|uma|duas|dois|tres|[1-9]\d?) (?:visitas?|vezes?|cacadas?)\b").captures(advice)
    else {
        return false;
    };
    let count = match &c[1] {
        "um" | "uma" => 1,
        "dois" | "duas" => 2,
        "tres" => 3,
        n => n.parse().unwrap_or(100),
    };
    let visits: Vec<_> = events
        .iter()
        .rev()
        .filter(|e| e["status"] == "completed")
        .map(|e| string(&e["candidate"]))
        .filter(|s| s.starts_with("hunt:"))
        .take(count)
        .collect();
    if visits.len() == count && visits.iter().all(|k| *k == visits[0]) {
        pool.retain(|r| r.key != visits[0]);
        return true;
    }
    false
}
fn rank(pool: &mut Vec<&Route>, advice: &str, events: &[&Value], combined: bool) {
    let efficiency = combined && lang::per_potion().is_match(advice);
    if !efficiency {
        if pool.len() < 2 {
            return;
        }
        if re!(r"\b(?:deu certo|dado certo|ja funcionou|com sucesso)\b").is_match(advice) {
            pool.retain(|r| latest(events, r.key).is_some_and(|e| e["status"] == "completed"));
        }
        if re!(r"\b(?:mais perto|mais curt[ao]|mais proxim[ao]|menor distancia)\b").is_match(advice)
        {
            let best = pool.iter().map(|r| r.distance).min();
            pool.retain(|r| Some(r.distance) == best);
            return;
        }
        if !re!(r"\b(?:mais|maior|melhor) (?:ganho de )?xp\b").is_match(advice) {
            return;
        }
    }
    let per_min = re!(r"xp *(?:por |/)min").is_match(advice);
    let scores: HashMap<_, _> = pool
        .iter()
        .filter_map(|r| {
            let e = latest(events, r.key).filter(|e| e["status"] == "completed")?;
            let score = if efficiency {
                rate(e, true)
            } else if per_min {
                r.xp_min
            } else {
                e["metrics"]["xp_delta"].as_f64()
            }?;
            Some((r.key, score))
        })
        .collect();
    if let Some(best) = scores.values().copied().reduce(f64::max) {
        pool.retain(|r| scores.get(r.key) == Some(&best));
    } else if efficiency {
        pool.clear()
    }
}

fn pools<'a, 'b>(
    o: &Value,
    offers: &'a [Route<'b>],
    advice: &str,
    events: &[&Value],
    combined: bool,
) -> (Vec<&'a Route<'b>>, bool, u64) {
    let rules = constraints(advice, offers, floor(o), combined);
    let mut ready = vec![];
    let mut eligible = false;
    for r in offers {
        if rules.eligible.contains(r.key) && usable(r, o, events) {
            eligible = true;
            if stock(o) >= *rules.minima.get(r.key).unwrap_or(&rules.default) {
                ready.push(r)
            }
        }
    }
    (ready, eligible, rules.default)
}

/// IDs used for both provider admission and local exploration or fallback.
pub fn allowed_actions(snapshot: &Value, memory: &Value) -> HashSet<String> {
    let o = snapshot;
    let bot = &o["bot"];
    if bot["alive"] != true {
        return HashSet::new();
    }
    let ids = |kinds: &[&str]| {
        actions(o)
            .iter()
            .filter(|a| kinds.contains(&kind(a)))
            .map(|a| id(a).to_owned())
            .collect::<HashSet<_>>()
    };
    let running = bot["objective_running"] == true;
    if running && bot["objective"] == "retreat" {
        return ids(&["continue"]);
    }
    if bot["health"].as_u64().is_some_and(|h| h < 40) && !ids(&["retreat"]).is_empty() {
        return ids(&["retreat"]);
    }
    let (advice, events) = context(memory, Policy::Combined);
    let safe = safe(o);
    if !safe || fighting(o) {
        if safe {
            let selected = nearest(o, &advice);
            if !selected.is_empty() {
                return selected;
            }
        }
        return ids(&["target", "retreat", "continue"]);
    }
    if running {
        return ids(&["continue"]);
    }
    let offers = routes(o, &events);
    let (mut ready, eligible, default) = pools(o, &offers, &advice, &events, true);
    if ready.is_empty() {
        if advice.is_empty() && stock(o) >= default && offers.is_empty() {
            let legacy: HashSet<_> = actions(o)
                .iter()
                .filter(|a| {
                    kind(a) == "hunt" && !description(a).starts_with("Guide a prudent party hunt:")
                })
                .map(|a| id(a).to_owned())
                .collect();
            if !legacy.is_empty() {
                return legacy;
            }
        }
        let low = eligible
            || ids(&["hunt"]).is_empty()
                && (stock(o) < default || (o["autonomous"] == true && o["party"].is_null()));
        if low && !lang::no_buy().is_match(&advice) && !ids(&["resupply"]).is_empty() {
            return ids(&["resupply"]);
        }
        if ids(&["continue", "hunt", "resupply"]).is_empty() {
            return ids(&["retreat"]);
        }
        return ids(&["continue"]);
    }
    rotate(&mut ready, &advice, &events);
    rank(&mut ready, &advice, &events, true);
    if ready.is_empty() {
        ids(&["continue"])
    } else {
        ready.iter().map(|r| r.key.to_owned()).collect()
    }
}

/// The comparison can stop locally, delegate to the standard decision provider,
/// or produce a bounded benchmark request. No transport or budget is opened.
#[derive(Debug)]
pub enum Decision {
    Local(String),
    Standard(Value),
    Request(Value),
}
impl Decision {
    pub fn resolve(&self, answer: &Value) -> Result<String, String> {
        let choice = match self {
            Self::Local(s) => return Ok(s.to_owned()),
            Self::Standard(o) => answer
                .as_str()
                .filter(|s| actions(o).iter().any(|a| id(a) == *s)),
            Self::Request(body) => {
                let answers = array(&answer["answers"]);
                if answers.len() != 1
                    || answers[0]["name"] != "action"
                    || answers[0]["type"] != "choice"
                {
                    return Err("invalid action answer".into());
                }
                answers[0]["choice"].as_str().filter(|s| {
                    array(&body["questions"][0]["choices"])
                        .iter()
                        .any(|a| a["value"] == *s)
                })
            }
        };
        choice
            .map(str::to_owned)
            .ok_or_else(|| "provider selected a filtered action".into())
    }
}

fn narrow(o: &Value, allowed: &HashSet<String>) -> Value {
    let mut result = o.clone();
    result["actions"] = Value::Array(
        actions(o)
            .iter()
            .filter(|a| allowed.contains(id(a)))
            .cloned()
            .collect(),
    );
    result
}
fn request(o: &Value, experience: Value, allowed: &HashSet<&str>, instructions: &str) -> Decision {
    let mut data = o.clone();
    if let Some(map) = data.as_object_mut() {
        for k in ["messages", "actions", "lease"] {
            map.remove(k);
        }
        map.insert("experience".into(), experience);
    }
    let choices: Vec<_> = actions(o)
        .iter()
        .filter(|a| allowed.contains(id(a)))
        .map(|a| json!({"value":id(a),"description":description(a)}))
        .collect();
    Decision::Request(
        json!({"model":crate::providers::MODEL,"input":[{"role":"user","content":[{"type":"input_json","data":data}]}],"questions":[{"type":"choice","name":"action","instructions":instructions,"choices":choices}]}),
    )
}

pub fn decision(policy: Policy, o: &Value, memory: &Value) -> Result<Decision, String> {
    if policy == Policy::Combined {
        let allowed = allowed_actions(o, memory);
        return match allowed.len() {
            0 => Err("no compatible action".into()),
            1 => Ok(Decision::Local(allowed.into_iter().next().unwrap())),
            _ => Ok(Decision::Standard(narrow(o, &allowed))),
        };
    }
    let by_kind = |k: &str| actions(o).iter().rev().find(|a| kind(a) == k).map(id);
    let local = |k: &str| Ok(Decision::Local(k.to_owned()));
    let running = o["bot"]["objective_running"] == true;
    if policy == Policy::E {
        if let [a] = actions(o) {
            return local(id(a));
        }
        if running
            && o["bot"]["objective"] == "retreat"
            && let Some(k) = by_kind("continue")
        {
            return local(k);
        }
        if o["bot"]["health"].as_u64().is_some_and(|h| h < 40)
            && let Some(k) = by_kind("retreat")
        {
            return local(k);
        }
        if !safe(o) || fighting(o) {
            return Ok(Decision::Standard(o.clone()));
        }
        if running {
            return by_kind("continue").map_or_else(|| Ok(Decision::Standard(o.clone())), local);
        }
        if stock(o) < 20
            && let Some(k) = by_kind("resupply")
        {
            return local(k);
        }
        if by_kind("hunt").is_none() {
            return Ok(Decision::Standard(o.clone()));
        }
        let ids: HashSet<_> = actions(o)
            .iter()
            .filter(|a| matches!(kind(a), "hunt" | "continue"))
            .map(id)
            .collect();
        if ids.len() == 1 {
            return local(ids.iter().next().unwrap());
        }
        return Ok(request(
            o,
            if memory.is_null() {
                json!({})
            } else {
                memory.clone()
            },
            &ids,
            lang::IDLE,
        ));
    }
    if by_kind("hunt").is_none() || running || !safe(o) || fighting(o) {
        return decision(Policy::E, o, memory);
    }
    let (advice, events) = context(memory, policy);
    let idle = || {
        by_kind("continue")
            .ok_or_else(|| "no eligible idle proposal".to_owned())
            .and_then(local)
    };
    if policy == Policy::F {
        let offers: Vec<_> = actions(o)
            .iter()
            .filter_map(|a| Route::parse(a, floor(o), &events, false))
            .collect();
        let mut ready = vec![];
        let mut needs = false;
        for r in &offers {
            if !usable(r, o, &events) || lang::same_f().is_match(&advice) && !r.same {
                continue;
            }
            if stock(o) < reserve_f(r, &advice) {
                needs = true
            } else {
                ready.push(r)
            }
        }
        let rotated = rotate(&mut ready, &advice, &events);
        if ready.is_empty() {
            if needs && let Some(k) = by_kind("resupply") {
                return local(k);
            }
            return idle();
        }
        if ready.len() == 1
            && (rotated || advice.is_empty() || stock(o) < 20 || by_kind("continue").is_none())
        {
            return local(ready[0].key);
        }
        let allowed = ready
            .iter()
            .map(|r| r.key)
            .chain(actions(o).iter().filter(|a| kind(a) == "continue").map(id))
            .collect();
        return Ok(request(
            o,
            json!({"operator_preferences":advice,"observed_episodes":events}),
            &allowed,
            lang::IDLE_F,
        ));
    }
    let offers = routes(o, &events);
    let (mut pool, eligible, _) = pools(o, &offers, &advice, &events, false);
    let low = eligible && pool.is_empty();
    rank(&mut pool, &advice, &events, false);
    match pool.len() {
        0 => {
            if low
                && !lang::no_buy().is_match(&advice)
                && let Some(k) = by_kind("resupply")
            {
                return local(k);
            }
            idle()
        }
        1 => local(pool[0].key),
        _ => {
            let allowed = pool
                .iter()
                .map(|r| r.key)
                .chain(by_kind("continue"))
                .map(str::to_owned)
                .collect();
            decision(
                if stock(o) < 20 { Policy::E } else { Policy::F },
                &narrow(o, &allowed),
                memory,
            )
        }
    }
}
