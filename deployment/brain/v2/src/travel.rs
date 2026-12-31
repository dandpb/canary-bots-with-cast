//! A town is an action only when supplied by the game. Its outcome measures
//! access to a hunt, not the XP of a later, separately credited hunt episode.
use super::Observation;
use std::collections::HashMap;

pub(crate) fn destination(id: &str) -> Option<u32> {
    let digits = id.strip_prefix("travel:")?;
    if digits.starts_with('0') || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

impl Observation {
    pub(crate) fn can_travel(&self) -> bool {
        let b = &self.bot;
        self.autonomous
            && self.party.is_none()
            && self.nearby.is_empty()
            && b.alive
            && b.health >= 80
            && b.potions >= 10
            && !b.objective_running
            && b.objective != "hold"
            && matches!(b.state.as_str(), "IDLE" | "DWELLING")
            && self.actions.iter().all(|a| match a.action.as_str() {
                "hunt" | "target" => false,
                "resupply" => b.potions >= 20,
                _ => true,
            })
    }

    pub(crate) fn travel_context(&self) -> String {
        format!(
            "travel-v1:{}:{}:{}",
            self.bot.level / 50,
            self.bot.vocation,
            self.bot.town_id
        )
    }
}

pub(crate) fn reward(
    status: &str,
    reason: &str,
    metrics: &HashMap<String, f64>,
    candidate: &str,
    context: &str,
) -> Option<f64> {
    if candidate.starts_with("hunt:") || candidate == "resupply" {
        return crate::learning::episode_reward(status, metrics, candidate);
    }
    let target = destination(candidate)?;
    let (_, origin) = context.strip_prefix("travel-v1:")?.rsplit_once(':')?;
    let origin = origin.parse::<u32>().ok()?;
    if origin == 0
        || origin == target
        || *metrics.get("travel_origin")? != f64::from(origin)
        || *metrics.get("travel_destination")? != f64::from(target)
    {
        return None;
    }
    if status == "failed" {
        return Some(0.);
    }
    if status != "completed"
        || reason != "hunt_available"
        || *metrics.get("progress")? != 1.
        || metrics.get("deaths").copied().unwrap_or(0.) > 0.
    {
        return None;
    }
    let options = *metrics.get("hunt_options")?;
    let elapsed = *metrics.get("elapsed_seconds")?;
    let danger = metrics.get("danger").copied().unwrap_or(0.);
    if options < 1.
        || options.fract() != 0.
        || !elapsed.is_finite()
        || elapsed <= 0.
        || !(0.0..=1.).contains(&danger)
    {
        return None;
    }
    // Half the credit for confirmed access. Prefer choice, speed and safety;
    // extra offers beyond the first alternative give no additional credit.
    Some(0.5 + 0.2 * (options - 1.).min(1.) + 0.2 / (1. + elapsed / 120.) + 0.1 * (1. - danger))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn travel_reward_requires_a_matching_arrival_and_values_real_choice() {
        let score = |reason, m: &HashMap<String, f64>| {
            reward("completed", reason, m, "travel:17", "travel-v1:3:4:22")
        };
        let mut m = HashMap::from([
            ("travel_origin".into(), 22.),
            ("travel_destination".into(), 17.),
            ("progress".into(), 1.),
            ("hunt_options".into(), 1.),
            ("elapsed_seconds".into(), 30.),
        ]);
        let single = score("hunt_available", &m).unwrap();
        assert_eq!(score("temple_reached", &m), None);
        m.insert("hunt_options".into(), 2.);
        assert!(score("hunt_available", &m).unwrap() > single);
        m.insert("elapsed_seconds".into(), 150.);
        assert!(score("hunt_available", &m).unwrap() < single + 0.2);
        for (key, value) in [
            ("travel_origin", 9.),
            ("travel_destination", 12.),
            ("deaths", 1.),
            ("progress", 0.),
            ("elapsed_seconds", 0.),
            ("hunt_options", 0.),
            ("hunt_options", 1.5),
        ] {
            let mut bad = m.clone();
            bad.insert(key.into(), value);
            assert_eq!(score("hunt_available", &bad), None, "{key}");
        }
    }
}
