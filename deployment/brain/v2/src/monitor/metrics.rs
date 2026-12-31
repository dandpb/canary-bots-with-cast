use super::*;
use rusqlite::{Row, types::ValueRef};

pub(super) fn brain_bots(db: &Connection, at: f64) -> Fallible<(Vec<Value>, usize)> {
    let observed = db.query_row(
        "SELECT count(*) FROM records WHERE kind='status' AND json_valid(data)
            AND json_type(data,'$.last_observation') IN ('integer','real')",
        [],
        |r| r.get(0),
    )?;
    let mut q = db.prepare(
        "SELECT key,data FROM records WHERE kind='status' AND json_valid(data)
            ORDER BY json_extract(data,'$.last_observation') DESC,key LIMIT ?",
    )?;
    let mut rows = q.query([MAX_BOTS])?;
    let mut bots = Vec::new();
    while let Some(row) = rows.next()? {
        let Ok(key) = row.get::<_, String>(0) else {
            continue;
        };
        let Some(id) = key.parse::<u32>().ok().filter(|&v| v > 0 && digits(&key)) else {
            continue;
        };
        let Ok(data) = serde_json::from_str::<Value>(&row.get::<_, String>(1)?) else {
            continue;
        };
        if !data.is_object() {
            continue;
        }
        let last = timestamp(&data["last_observation"]);
        let fresh = last.is_some_and(|t| (0.0..=10.0).contains(&(at - t)));
        let eligible: Vec<_> = data["eligible"]
            .as_array()
            .into_iter()
            .flatten()
            .take(32)
            .filter_map(code)
            .collect();
        bots.push(json!({
            "key": format!("brain:{id}"),
            "id": id,
            "name": name(&data["name"]),
            "level": int(&data["level"], 1, MAX_NUMBER),
            "vocation": number(&data["vocation"]),
            "position": position(&data["position"]),
            "state": code(&data["state"]),
            "objective": code(&data["objective"]),
            "xp": number(&data["xp"]),
            "health": int(&data["health"], 0, 100),
            "potions": number(&data["potions"]),
            "defeats": number(&data["objective_defeats"]),
            "last_observation": last,
            "fresh": fresh,
            "in_world_map": false,
            "source": if fresh { "brain_live" } else { "brain_last" },
            "autonomous": data["autonomous"] == true,
            "learning": data["learning"] == true,
            "eligible": eligible,
            "error": code(&data["fallback"])
        }));
    }
    Ok((bots, observed))
}

fn month(at: f64) -> String {
    chrono::DateTime::from_timestamp(at as i64, 0)
        .unwrap()
        .with_timezone(&chrono_tz::America::Sao_Paulo)
        .format("%Y-%m")
        .to_string()
}

const ENDPOINTS: [&str; 3] = ["decisions", "responses", "other"];
const COLUMNS: [&str; 11] = [
    "attempts",
    "settled",
    "unsettled",
    "recorded_errors",
    "timeouts",
    "spent_nanousd",
    "reserved_nanousd",
    "input_tokens",
    "output_tokens",
    "elapsed_total",
    "elapsed_samples",
];
#[derive(Default, Clone)]
struct Counts([i64; 11]);
impl Counts {
    fn add(&mut self, row: &Row) -> Fallible<()> {
        for (v, key) in self.0.iter_mut().zip(COLUMNS) {
            *v = v.checked_add(row.get(key)?).ok_or("usage overflow")?;
        }
        Ok(())
    }

    fn report(&self) -> Value {
        let mut v = json!({});
        for (key, n) in COLUMNS[..9].iter().zip(self.0) {
            v[*key] = json!(n)
        }
        v["avg_latency_ms"] = json!(
            (self.0[10] > 0)
                .then(|| (self.0[9] as f64 / self.0[10] as f64).round_ties_even() as i64)
        );
        v
    }

    fn labeled(&self, key: &str, name: &str) -> Value {
        let mut report = self.report();
        report[key] = json!(name);
        report
    }
}

pub(super) fn unavailable() -> Value {
    let mut totals = Counts::default().report();
    for value in totals.as_object_mut().unwrap().values_mut() {
        *value = Value::Null
    }
    json!({
        "available": false,
        "totals": totals,
        "models": [],
        "endpoints": [],
        "buckets": [],
        "budget": {"month": null,
            "cap": null,
            "spent": null,
            "reserved": null,
            "reserved_prior_nanousd": null,
            "available": null},
        "errors": {"timeouts": null,
            "other_recorded": null}
    })
}

pub(super) fn read_usage(
    config: &MonitorConfig,
    state_db: &Connection,
    start: f64,
    at: f64,
    width: i64,
) -> Fallible<Value> {
    // Never fall back to state spending when a separate ledger was configured.
    let path = config.ledger.as_ref().unwrap_or(&config.state);
    let other;
    let db = if path == &config.state {
        state_db
    } else {
        other = read_db(path)?;
        &other
    };
    if config
        .snapshot_max_age
        .is_some_and(|age| !current(modified(path), at, age as f64))
    {
        return Ok(unavailable());
    }
    let cap = config.cap_nanousd.unwrap_or(50_000_000_000);
    let last = month(at);
    let mut q = db.prepare(include_str!("usage.sql"))?;
    let mut rows = q.query(
        named_params! {":start":start,":now":at,":width":width,":first":month(start),":last":last},
    )?;
    let mut models = BTreeMap::<String, Counts>::new();
    let mut endpoints: [Counts; 3] = Default::default();
    let mut total = Counts::default();
    let n = ((at - start) / width as f64).ceil() as usize;
    let mut buckets = vec![
        [
            Counts::default(),
            Counts::default(),
            Counts::default(),
            Counts::default()
        ];
        n
    ];
    while let Some(row) = rows.next()? {
        let index = row.get::<_, usize>("bucket")?.min(n - 1);
        let endpoint = row.get::<_, String>("endpoint")?;
        let e = ENDPOINTS
            .iter()
            .position(|&key| key == endpoint)
            .ok_or("invalid endpoint")?;
        models.entry(row.get("route")?).or_default().add(row)?;
        endpoints[e].add(row)?;
        total.add(row)?;
        buckets[index][e].add(row)?;
        buckets[index][3].add(row)?;
    }
    let (spent, reserved, prior): (i64, i64, i64) = db.query_row(
        "SELECT coalesce(sum(CASE WHEN month=?1 THEN spent ELSE 0 END),0),
            coalesce(sum(CASE WHEN spent IS NULL THEN reserved ELSE 0 END),0),
            coalesce(sum(CASE WHEN spent IS NULL AND month<?1 THEN reserved ELSE 0 END),0) FROM requests",
        [&last],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let available = cap
        .checked_sub(spent)
        .and_then(|v| v.checked_sub(reserved))
        .ok_or("budget overflow")?
        .max(0);
    let buckets: Vec<_> = buckets
        .into_iter()
        .enumerate()
        .map(|(i, counts)| {
            let mut b = counts[3].report();
            b["at"] = json!(start + (i as i64 * width) as f64);
            for (e, name) in ENDPOINTS.into_iter().enumerate() {
                b["endpoints"][name] = counts[e].report();
            }
            b
        })
        .collect();
    let models: Vec<_> = models
        .into_iter()
        .map(|(name, c)| c.labeled("route", &name))
        .collect();
    let endpoints: Vec<_> = ENDPOINTS
        .into_iter()
        .zip(endpoints)
        .map(|(name, c)| c.labeled("endpoint", name))
        .collect();
    Ok(json!({
        "available": true,
        "totals": total.report(),
        "models": models,
        "endpoints": endpoints,
        "buckets": buckets,
        "budget": {"month": last,
            "cap": cap,
            "spent": spent,
            "reserved": reserved,
            "reserved_prior_nanousd": prior,
            "available": available},
        "errors": {"timeouts": total.0[4],
            "other_recorded": total.0[3]-total.0[4]}
    }))
}

#[derive(Default)]
struct Results {
    count: usize,
    outcomes: HashMap<String, usize>,
    scored: usize,
    sum: f64,
}

impl Results {
    fn report(self, key: &str) -> Value {
        let completed = self.outcomes.get("completed").copied().unwrap_or_default();
        let failed = self.outcomes.get("failed").copied().unwrap_or_default();
        let resolved = completed + failed;
        json!({
            "action": key,
            "count": self.count,
            "completed": completed,
            "failed": failed,
            "completion_rate": (resolved > 0).then(||completed as f64/resolved as f64),
            "scored": self.scored,
            "mean_reward": (self.scored > 0).then(||self.sum/self.scored as f64),
            "outcomes": self.outcomes
        })
    }
}

#[derive(Default)]
struct Counter(HashMap<String, (usize, usize)>);
impl Counter {
    fn count(&mut self, key: &str) {
        let index = self.0.len();
        self.0.entry(key.to_owned()).or_insert((0, index)).0 += 1;
    }

    fn top(self, key: &str, n: usize) -> Vec<Value> {
        let mut items: Vec<_> = self.0.into_iter().collect();
        items.sort_by_key(|(_, (count, index))| (std::cmp::Reverse(*count), *index));
        items
            .into_iter()
            .take(n)
            .map(|(v, (count, _))| json!({(key):v,"count":count}))
            .collect()
    }
}

fn numeric(row: &Row, key: &str) -> Value {
    match row.get_ref(key) {
        Ok(ValueRef::Integer(i)) => json!(i),
        Ok(ValueRef::Real(f)) => json!(f),
        _ => Value::Null,
    }
}

pub(super) fn episodes(db: &Connection, start: f64, at: f64, bot: Option<i64>) -> Fallible<Value> {
    let mut q = db.prepare(include_str!("episodes.sql"))?;
    let mut rows = q.query(named_params! {":start":start,":now":at,":bot":bot})?;
    let mut actions = Vec::<(&str, Results)>::new();
    let (mut outcomes, mut reasons) = (Counter::default(), Counter::default());
    let mut recent = vec![];
    let mut oldest = None;
    let (mut total, mut temple, mut protected, mut retreats, mut hunts, mut rewarded) =
        (0, 0, 0, 0, 0, 0);
    while let Some(row) = rows.next()? {
        total += 1;
        oldest = Some(row.get::<_, f64>("started")?);
        let field = |s: &str| {
            row.get::<_, String>(s)
                .map(Value::String)
                .unwrap_or_default()
        };
        let (candidate, status, reason) = (field("candidate"), field("status"), field("reason"));
        let candidate = code(&candidate);
        let action = match candidate.unwrap_or("").split(':').next() {
            Some("hunt") => "hunt",
            Some("travel") => "travel",
            Some("retreat") => "retreat",
            Some("resupply") => "resupply",
            Some("target") => "target",
            Some("hold") => "hold",
            Some("follow") => "follow",
            Some("continue") => "continue",
            _ => "other",
        };
        let status = code(&status).unwrap_or("unknown");
        let reason = code(&reason);
        let reward = row
            .get::<_, f64>("reward")
            .ok()
            .filter(|v| (0.0..=1.0).contains(v));
        if action == "retreat" {
            retreats += 1;
            if status == "completed"
                && reason == Some("temple_reached")
                && numeric(row, "terminal").as_f64() == Some(1.)
                && numeric(row, "arrived").as_f64() == Some(1.)
            {
                temple += 1;
                if numeric(row, "protected").as_f64() == Some(1.) {
                    protected += 1;
                }
            }
        }
        if action == "hunt" && status == "completed" {
            hunts += 1;
        }
        let i = actions
            .iter()
            .position(|(key, _)| *key == action)
            .unwrap_or_else(|| {
                actions.push((action, Results::default()));
                actions.len() - 1
            });
        let result = &mut actions[i].1;
        result.count += 1;
        *result.outcomes.entry(status.into()).or_default() += 1;
        outcomes.count(status);
        if let Some(s) = reason {
            reasons.count(s);
        }
        if let Some(score) = reward {
            result.scored += 1;
            result.sum += score;
            rewarded += 1;
        }
        if recent.len() < 40 {
            recent.push(json!({
                "bot": int(&numeric(row, "bot"), 1, u32::MAX as i64),
                "candidate": candidate,
                "action": action,
                "status": status,
                "reason": reason,
                "started": oldest,
                "reward": reward,
                "xp_delta": numeric(row, "xp_delta"),
                "defeats_delta": numeric(row, "defeats_delta")
            }));
        }
    }
    actions.sort_by_key(|(_, r)| std::cmp::Reverse(r.count));
    let reports: Vec<_> = actions
        .into_iter()
        .map(|(key, result)| result.report(key))
        .collect();
    // Pruning shares a global limit across bots, even for a single-bot report.
    let retained: usize = db.query_row(
        "SELECT count(*) FROM (SELECT 1 FROM records WHERE kind='episode' LIMIT 5000)",
        [],
        |r| r.get(0),
    )?;
    Ok(json!({
        "total": total,
        "temple_arrivals": temple,
        "protected_arrivals": protected,
        "retreats": retreats,
        "completed_hunts": hunts,
        "rewarded": rewarded,
        "oldest_at": oldest,
        "truncated": retained >= 5000,
        "actions": reports,
        "outcomes": outcomes.top("status", usize::MAX),
        "reasons": reasons.top("reason", 8),
        "recent": recent
    }))
}
