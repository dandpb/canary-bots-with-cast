//! Associate player-specified stock minima with routes before ranking them.
use super::*;
pub(super) struct Requirements<'a> {
    pub eligible: HashSet<&'a str>,
    pub minima: HashMap<&'a str, u64>,
    pub default: u64,
}
fn mask(s: &str) -> String {
    const DIGITS: [char; 10] = ['⓪', '①', '②', '③', '④', '⑤', '⑥', '⑦', '⑧', '⑨'];
    s.chars()
        .map(|c| c.to_digit(10).map_or(c, |d| DIGITS[d as usize]))
        .collect()
}

fn normalize(advice: &str, offers: &[Route]) -> String {
    let mut text = advice.to_owned();
    for r in offers {
        let name = fold(r.name);
        if name.chars().any(|c| c.is_ascii_digit()) {
            for (start, end, _) in phrases(&text, vec![&name]).into_iter().rev() {
                text.replace_range(start..end, &mask(&name));
            }
        }
    }
    let text = re!(r"\b(?:andar|piso) em que estamos\b").replace_all(&text, "mesmo andar");
    // Never add a distance, XP amount or duration to the stock margin.
    let mut merged=re!(r"\b(?:consumo de|gastar|consumir) (\d{1,5}) pocoes\b[^.;\n\d]{0,60}?(?:reserve|reservar|guarde|margem de|reserva de) (?:mais )?(\d{1,5})\b").replace_all(&text,|m:&regex::Captures|{
        let rest=&text[m.get(0).unwrap().end()..];
        if !re!(r"^\s*(?:xp|casas|tiles|minutos|segundos|%)").is_match(rest)
            &&let (Ok(a),Ok(b))=(m[1].parse::<u64>(),m[2].parse::<u64>()){
            return format!("minimo de {} pocoes",a+b)
        }
        m[0].to_owned()
    }).into_owned();
    for r in offers {
        let name = mask(&fold(r.name));
        let wait = format!("{name} pode esperar");
        for (a, b, _) in phrases(&merged, vec![&wait]).into_iter().rev() {
            merged.replace_range(a..b, &format!("evite {name}"));
        }
    }
    merged
}
pub(super) fn constraints<'a>(
    advice: &str,
    offers: &[Route<'a>],
    floor: i64,
    combined: bool,
) -> Requirements<'a> {
    let normalized = combined.then(|| normalize(advice, offers));
    let advice = normalized.as_deref().unwrap_or(advice);
    let route_name = |r: &Route| {
        if combined {
            mask(&fold(r.name))
        } else {
            fold(r.name)
        }
    };
    let mut rules = Requirements {
        eligible: HashSet::new(),
        minima: HashMap::new(),
        default: 20,
    };
    let mut vocabulary: HashMap<String, HashSet<&str>> = HashMap::new();
    let same = lang::same().is_match(advice);
    for r in offers {
        for term in std::iter::once(route_name(r)).chain(r.targets.iter().flat_map(|t| aliases(t)))
        {
            vocabulary.entry(term).or_default().insert(r.key);
        }
        if same && r.floor != floor {
            continue;
        }
        if re!(r"\b(?:andar|piso) (\d{1,2})\b")
            .captures_iter(advice)
            .any(|m| {
                let avoid = lang::negated().is_match(&advice[..m.get(0).unwrap().start()]);
                (m[1].parse().ok() == Some(r.floor)) == avoid
            })
        {
            continue;
        }
        if combined
            && lang::units().captures_iter(advice).any(|m| {
                !(m[1].parse().unwrap_or(u64::MAX)..=m[2].parse().unwrap_or(0))
                    .contains(&r.distance)
            })
        {
            continue;
        }
        rules.eligible.insert(r.key);
    }
    for sentence in advice
        .split(['.', ';', '!', '\n'])
        .filter(|s| !s.trim().is_empty())
    {
        let stock = re!(r"\b(?:pocoes|pocao|pots?|reserva|estoque)\b").is_match(sentence);
        let limits:Vec<_>=lang::minimum().captures_iter(sentence).filter_map(|c|{
            let m=c.get(0)?;
            if !(stock||(sentence.contains("exijo")&&advice.contains("pocoes")&&c[0]!=c[1]))
                ||re!(r"\b(?:andar|piso|nivel|distancia) $").is_match(&sentence[..m.start()])
                ||re!(r"^\s*(?:xp|casas?|tiles?|metros?|minutos?|segundos?|visitas?|vezes|%|monstros?|derrotas?)\b").is_match(&sentence[m.end()..]){
                return None
            }
            let threshold=c[1].parse::<u64>().ok()?+u64::from(c[0].starts_with("mais de "));
            Some((m.start(),m.end(),threshold))
        }).collect();
        let mentions = phrases(sentence, vocabulary.keys().map(String::as_str).collect());
        if let Some(pair)=re!(r"\b(?:rota |vamos a |vamos para |ir a |ir para )(.+?) (?:pra|para) (?:cacar|enfrentar|alvo) (.+?)(?:,|$| (?:no|na|sem|com|agora|e) )").captures(sentence){
            let place=pair[1].strip_prefix("a rota ").unwrap_or(&pair[1]);
            let place=place.strip_prefix("rota ").unwrap_or(place);
            for r in offers{
                if route_name(r)!=place||!r.target(&pair[2]){rules.eligible.remove(r.key);}
            }
        }
        let mut chosen: Option<HashSet<&str>> = None;
        let mut last_end = 0;
        for &(start, end, term) in &mentions {
            let scope = &vocabulary[term];
            let prefix = &sentence[..start];
            if lang::negated().is_match(prefix){
                rules.eligible.retain(|k|!scope.contains(k));
            }else if (limits.is_empty()&&!re!(r"\b(?:aceito|pode ter|tambem serve|tanto faz)\b").is_match(prefix))
                ||re!(r"\b(?:vamos|quero|prefiro|escolha|priorize|parta|va)(?: (?:ir|a|ao|para|por|cacar|na|no|em|a rota))* $").is_match(prefix){
                match &mut chosen{
                    None=>chosen=Some(scope.clone()),
                    Some(set) if re!(r"\bou\b").is_match(&sentence[last_end..start])=>set.extend(scope),
                    Some(set)=>set.retain(|k|scope.contains(k))
                }
                last_end=end;
            }
        }
        if let Some(chosen) = chosen {
            rules.eligible.retain(|k| chosen.contains(k));
        }
        for (i, &(start, end, threshold)) in limits.iter().enumerate() {
            let left = if i > 0 { limits[i - 1].1 } else { 0 };
            let right = limits.get(i + 1).map_or(sentence.len(), |l| l.0);
            let before = mentions.iter().rev().find(|m| (left..start).contains(&m.0));
            let after = mentions.iter().find(|m| (end..right).contains(&m.0));
            let general = before.is_none()
                && re!(r"\b(?:geral|normal|padrao|todas)\b").is_match(&sentence[left..start]);
            if !general && let Some((_, _, name)) = before.or(after) {
                for k in &vocabulary[*name] {
                    rules.minima.insert(*k, threshold);
                }
            } else {
                rules.default = threshold;
            }
        }
    }
    rules
}

pub(super) fn reserve_f(r: &Route, advice: &str) -> u64 {
    let limits: HashSet<_> = lang::reserve()
        .captures_iter(advice)
        .filter_map(|m| m.get(1).map(|v| v.as_str()))
        .collect();
    if limits.len() != 1 {
        return 20;
    }
    let named = !phrases(advice, vec![&fold(r.name)]).is_empty();
    let cognate = re!(r"[a-z]{5,}")
        .find_iter(&fold(&r.targets.join(", ")))
        .any(|m| {
            let word = m.as_str();
            let alt = word.strip_suffix("er").map(|s| format!("{s}re"));
            std::iter::once(word).chain(alt.as_deref()).any(|w| {
                let stem = w.trim_end_matches(['a', 'e', 'o']);
                re!(r"\b\w+\b").find_iter(advice).any(|m| {
                    m.as_str().strip_prefix(stem).is_some_and(|s| {
                        matches!(s, "" | "s" | "a" | "e" | "o" | "as" | "es" | "os")
                    })
                })
            })
        });
    if named || cognate {
        limits
            .iter()
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|v| *v > 0)
            .unwrap_or(20)
    } else {
        20
    }
}
