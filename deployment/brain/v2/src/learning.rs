//! Contextual bandit v1. The caller stores statistics per bot/context and recency per bot.
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Draw {
    pub explore: f64,
    pub pick: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Stat {
    pub count: u64,
    pub mean: f64,
    pub updated: f64,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Recent {
    pub actions: Vec<String>,
    pub last: HashMap<String, f64>,
}
impl Recent {
    pub fn confirm(&mut self, candidate: &str, now: f64) -> Result<(), &'static str> {
        if !candidate.starts_with("hunt:") || !now.is_finite() {
            return Err("bad_confirmation");
        }
        self.actions.push(candidate.into());
        self.actions.drain(..self.actions.len().saturating_sub(12));
        self.last.insert(candidate.into(), now);
        self.last.retain(|_, v| now - *v < 86400.);
        Ok(())
    }
}

#[derive(Default, Debug)]
pub struct Policy {
    pub actions: HashMap<String, Stat>,
    pub recent: Recent,
}

#[derive(Debug, Serialize)]
pub struct Selection {
    pub candidate_id: String,
    pub probability: f64,
    pub exploring: bool,
    pub version: &'static str,
}

impl Policy {
    pub fn learn(&mut self, action: &str, reward: f64, now: f64) -> Result<(), &'static str> {
        if !(0.0..=1.0).contains(&reward) || !now.is_finite() {
            return Err("invalid_reward");
        }
        let s = self.actions.entry(action.into()).or_insert(Stat {
            count: 0,
            mean: 0.5,
            updated: now,
        });
        s.count = s.count.checked_add(1).ok_or("count_overflow")?;
        s.mean += (reward - s.mean) / (s.count.min(30) as f64);
        s.updated = now;
        Ok(())
    }

    pub fn choose(
        &self,
        offers: &[&str],
        preferred: Option<&str>,
        epsilon: f64,
        now: f64,
        draw: Draw,
    ) -> Result<Selection, &'static str> {
        let mut ids = HashSet::new();
        if offers.is_empty()
            || offers.len() > 32
            || offers
                .iter()
                .any(|id| !ids.insert(*id) || !super::identifier(id))
        {
            return Err("invalid_offers");
        }
        if !(0.0..=0.5).contains(&epsilon)
            || ![draw.explore, draw.pick]
                .iter()
                .all(|d| (0.0..1.0).contains(d))
            || !now.is_finite()
        {
            return Err("invalid_draw");
        }
        let recent = &self.recent.actions[self.recent.actions.len().saturating_sub(12)..];
        let mut pool: Vec<_> = offers
            .iter()
            .copied()
            .filter(|id| now - self.recent.last.get(*id).copied().unwrap_or(0.) >= 120.)
            .collect();
        if pool.is_empty() {
            pool.extend_from_slice(offers)
        }
        if pool.len() > 1
            && let [.., a, b, c] = recent
            && a == b
            && b == c
        {
            pool.retain(|id| *id != a)
        }
        let mut best = Vec::new();
        let mut quality = None;
        let mut weights = Vec::new();
        let mut total = 0.;
        for (i, &id) in pool.iter().enumerate() {
            let n = recent.iter().filter(|v| *v == id).count();
            let mean = self
                .actions
                .get(id)
                .filter(|s| s.count >= 3)
                .map_or(0.5, |s| s.mean);
            if !(0.0..=1.0).contains(&mean) {
                return Err("invalid_mean");
            }
            let score = (
                mean - 0.06 * n as f64,
                Some(id) == preferred,
                std::cmp::Reverse(n),
            );
            if quality.is_none_or(|q| score > q) {
                quality = Some(score);
                best.clear()
            }
            if quality == Some(score) {
                best.push(i)
            }
            let weight = 1. / (1 + n) as f64;
            weights.push(weight);
            total += weight;
        }
        let exploring = pool.len() > 1 && draw.explore < epsilon;
        let index = if exploring {
            let mut cumulative = 0.;
            weights
                .iter()
                .position(|w| {
                    cumulative += w;
                    cumulative > draw.pick * total
                })
                .unwrap_or(pool.len() - 1)
        } else {
            best[(draw.pick * best.len() as f64) as usize]
        };
        let mut probability = epsilon * weights[index] / total;
        if best.contains(&index) {
            probability += (1. - epsilon) / best.len() as f64
        }
        if pool.len() == 1 {
            probability = 1.;
        }
        Ok(Selection {
            candidate_id: pool[index].into(),
            probability,
            exploring,
            version: "bandit-v1",
        })
    }
}

pub fn episode_reward(
    status: &str,
    metrics: &HashMap<String, f64>,
    objective: &str,
) -> Option<f64> {
    let get = |key: &str| metrics.get(key).copied().unwrap_or(0.);
    if matches!(status, "cancelled" | "expired" | "rejected") {
        return None;
    }
    if get("deaths") > 0. {
        return Some(0.);
    }
    if status != "completed" {
        return (status == "failed").then_some(0.1);
    }
    let progress = get("progress").clamp(0., 1.);
    let elapsed = get("elapsed_seconds");
    if progress == 0. || elapsed < 5. {
        return None;
    }
    let default_efficiency = if objective.starts_with("hunt:") {
        let level = get("level").max(1.);
        let party = get("party_size").max(1.);
        let xp = get("xp_delta").max(0.);
        let defeats = get("defeats_delta").max(0.);
        if xp == 0. && defeats == 0. {
            return None;
        }
        let rate = (xp / (level * level * elapsed / 60. * party).max(1.))
            .max(defeats / (elapsed / 60. * party).max(1.))
            .min(1.);
        rate / (1. + (-get("supply_delta")).max(0.) / level)
    } else {
        1. / (1. + elapsed / 300.)
    };
    let efficiency = metrics
        .get("efficiency")
        .copied()
        .unwrap_or(default_efficiency)
        .clamp(0., 1.);
    let cohesion = 1. / (1. + get("party_distance").max(0.) / 12.);
    Some(
        (0.5 * progress
            + 0.3 * (1. - get("danger").clamp(0., 1.))
            + 0.1 * cohesion
            + 0.05 * efficiency
            + 0.05 * get("novelty").clamp(0., 1.))
        .clamp(0., 1.),
    )
}
