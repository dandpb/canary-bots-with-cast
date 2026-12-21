//! Local combined policy and offline E/F/G comparisons on validated protocol snapshots.
//! Request adapters are pure: the worker still owns admission, grants and transport.
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use unicode_normalization::{UnicodeNormalization, char::canonical_combining_class};

macro_rules! re {
    ($source:literal) => {{
        static PATTERN: std::sync::LazyLock<regex::Regex> =
            std::sync::LazyLock::new(|| regex::Regex::new($source).expect("static policy regex"));
        &*PATTERN
    }};
}
mod actions;
mod constraints;
mod conversation;
mod language;
mod router;
use crate::dialogue::signals;
pub use actions::{Decision, allowed_actions, decision};
pub use conversation::{Dialogue, advisory_only, reflect};
use language as lang;
pub use router::{route_dialogue, route_variant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    E,
    F,
    G,
    Combined,
}

fn array(v: &Value) -> &[Value] {
    v.as_array().map(Vec::as_slice).unwrap_or_default()
}
fn string(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn id(a: &Value) -> &str {
    string(&a["id"])
}
fn kind(a: &Value) -> &str {
    string(&a["action"])
}
fn description(a: &Value) -> &str {
    string(&a["description"])
}
fn actions(o: &Value) -> &[Value] {
    array(&o["actions"])
}
fn floor(o: &Value) -> i64 {
    o["bot"]["position"][2].as_i64().unwrap_or(-1)
}
fn level(o: &Value) -> u64 {
    o["bot"]["level"].as_u64().unwrap_or(0)
}
fn stock(o: &Value) -> u64 {
    o["bot"]["potions"].as_u64().unwrap_or(0)
}
fn fold(s: &str) -> String {
    s.to_lowercase()
        .replace('ß', "ss")
        .nfd()
        .filter(|c| canonical_combining_class(*c) == 0)
        .collect()
}
fn compact(s: &str) -> String {
    fold(s).split_whitespace().collect::<Vec<_>>().join(" ")
}
fn aliases(name: &str) -> Vec<String> {
    let name = fold(name.trim());
    let mut result = lang::aliases(&name)
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>();
    if !name.ends_with('s') && name != "wolf" {
        result.push(format!("{name}s"));
    }
    result.push(name);
    result
}

// Match whole phrases from the native offers, longest first, without building
// regular expressions out of names received from the game.
fn phrases<'a>(s: &str, mut names: Vec<&'a str>) -> Vec<(usize, usize, &'a str)> {
    names.retain(|n| !n.is_empty());
    names.sort_unstable_by_key(|n| std::cmp::Reverse(n.len()));
    let mut result = vec![];
    let mut end = 0;
    let word = |c: char| c.is_alphanumeric() || c == '_';
    for (i, c) in s.char_indices() {
        if i < end || word(c) == s[..i].chars().next_back().is_some_and(word) {
            continue;
        }
        if let Some(&name) = names.iter().find(|n| {
            s[i..].starts_with(**n)
                && n.chars().next_back().is_some_and(word)
                    != s[i + n.len()..].chars().next().is_some_and(word)
        }) {
            end = i + name.len();
            result.push((i, end, name));
        }
    }
    result
}

fn position_distance(o: &Value, item: &Value) -> Option<u64> {
    let p = array(&item["position"]);
    let b = array(&o["bot"]["position"]);
    if b.len() != 3 || p.len() != 3 || b[2].as_i64()? != p[2].as_i64()? {
        return None;
    }
    Some(
        b[0].as_i64()?
            .abs_diff(p[0].as_i64()?)
            .max(b[1].as_i64()?.abs_diff(p[1].as_i64()?)),
    )
}
fn latest<'a>(events: &[&'a Value], key: &str) -> Option<&'a Value> {
    events.iter().rev().copied().find(|e| e["candidate"] == key)
}
fn rate(e: &Value, per_potion: bool) -> Option<f64> {
    if e["status"] != "completed" {
        return None;
    }
    let m = &e["metrics"];
    let xp = m["xp_delta"].as_f64()?;
    let (scale, units) = if per_potion {
        (1., -m["supply_delta"].as_f64()?)
    } else {
        (60., m["elapsed_seconds"].as_f64()?)
    };
    let score = xp * scale / units;
    (xp >= 0. && units > 0. && score.is_finite()).then_some(score)
}
#[derive(Debug)]
struct Route<'a> {
    key: &'a str,
    name: &'a str,
    targets: Vec<&'a str>,
    distance: u64,
    floor: i64,
    same: bool,
    low: Option<u64>,
    high: Option<u64>,
    xp_min: Option<f64>,
}
impl<'a> Route<'a> {
    fn parse(a: &'a Value, z: i64, events: &[&Value], strict: bool) -> Option<Self> {
        if kind(a) != "hunt" {
            return None;
        }
        let m = lang::hunt().captures(description(a))?;
        let name = m.get(1)?.as_str().trim();
        let low = m.get(2).map(|v| v.as_str().parse()).transpose().ok()?;
        let high = m
            .get(3)
            .or_else(|| m.get(4))
            .map(|v| v.as_str().parse())
            .transpose()
            .ok()?;
        let same = &m[6] == "same floor";
        let floor = if same {
            z
        } else {
            m[6].strip_prefix("floor ")?.parse().ok()?
        };
        let targets: Vec<_> = m
            .get(7)
            .map(|v| v.as_str().split(',').map(str::trim).collect())
            .unwrap_or_default();
        if strict
            && (name.is_empty()
                || low == Some(0)
                || high == Some(0)
                || low.zip(high).is_some_and(|(l, h)| l > h)
                || !(0..=15).contains(&floor)
                || targets.len() > 3
                || targets.iter().any(|t| t.is_empty()))
        {
            return None;
        }
        Some(Self {
            key: id(a),
            name,
            targets,
            distance: m[5].parse().ok()?,
            floor,
            same,
            low,
            high,
            xp_min: latest(events, id(a)).and_then(|e| rate(e, false)),
        })
    }
    fn accepts(&self, level: u64) -> bool {
        self.low.is_none_or(|n| level >= n) && self.high.is_none_or(|n| level <= n)
    }
    fn target(&self, target: &str) -> bool {
        let term = fold(target.trim());
        self.targets.iter().any(|t| aliases(t).contains(&term))
    }
    fn matches(&self, term: &str) -> bool {
        compact(self.name) == term || self.target(term)
    }
}
fn routes<'a>(o: &'a Value, events: &[&Value]) -> Vec<Route<'a>> {
    actions(o)
        .iter()
        .filter_map(|a| Route::parse(a, floor(o), events, true))
        .collect()
}

#[cfg(test)]
mod tests;
