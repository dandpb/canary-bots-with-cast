//! Keep cumulative bandit state separate from the selected episode window.
use super::*;
use serde::{
    Deserialize, Deserializer,
    de::{MapAccess, Visitor},
};

pub(super) fn hunt_names(path: &Path) -> Fallible<HashMap<String, String>> {
    let bytes = read_limited(File::open(path)?, MAX_BODY)?;
    let mut file = csv::ReaderBuilder::new()
        .flexible(true)
        .from_reader(bytes.as_slice());
    let header = file.headers()?;
    let id = header.iter().position(|s| s == "id").ok_or("no id")?;
    let label = header.iter().position(|s| s == "name").ok_or("no name")?;
    let mut names = HashMap::new();
    for row in file.records() {
        let row = row?;
        if let (Some(id), Some(name)) = (
            row.get(id).filter(|s| digits(s)),
            row.get(label).filter(|s| printable(s)),
        ) {
            names.insert(format!("hunt:{id}"), name.to_owned());
        }
    }
    Ok(names)
}

fn valid_context(s: &str) -> bool {
    if let Some(fields) = s.strip_prefix("travel-v1:") {
        return fields.split(':').count() == 3 && fields.split(':').all(digits);
    }
    let Some(fields) = s.strip_prefix("v1:") else {
        return false;
    };
    fields.split(':').count() == 6 && fields.split(':').all(digits)
}

fn valid_action(s: &str) -> bool {
    s == "resupply"
        || s.strip_prefix("hunt:").is_some_and(digits)
        || crate::travel::destination(s).is_some()
}

fn bounded(v: &Value, max: f64) -> Option<f64> {
    v.as_f64().filter(|x| (0.0..=max).contains(x))
}

#[derive(Deserialize)]
struct Policy {
    version: String,
    #[serde(deserialize_with = "ordered_actions")]
    actions: Vec<(String, Value)>,
}
// The 256-action limit applies in source order, before filtering.
fn ordered_actions<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, Value)>, D::Error> {
    struct Actions;
    impl<'de> Visitor<'de> for Actions {
        type Value = Vec<(String, Value)>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("policy actions")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
            let mut rows = Vec::new();
            while let Some(entry) = map.next_entry()? {
                rows.push(entry)
            }
            Ok(rows)
        }
    }
    d.deserialize_map(Actions)
}

fn policy(raw: &str) -> Option<Policy> {
    serde_json::from_str::<Policy>(raw)
        .ok()
        .filter(|p| p.version == "bandit-v1")
}

fn entry(bot: i64, context: &str, action: &str, stats: &Value) -> Option<Value> {
    if !valid_action(action) {
        return None;
    }
    let count = int(&stats["count"], 1, MAX_NUMBER)?;
    let mean = bounded(&stats["mean"], 1.)?;
    Some(json!({
        "bot": bot,
        "context": context,
        "action": action,
        "count": count,
        "mean": mean,
        "updated": bounded(&stats["updated"], 4102444800.)
    }))
}

fn usable(row: &Value) -> bool {
    row["action"]
        .as_str()
        .unwrap_or_default()
        .starts_with("hunt:")
        && row["count"].as_i64().unwrap_or_default() >= 3
}

#[derive(Default)]
struct Summary {
    contexts: u64,
    actions: u64,
    samples: u64,
    usable: u64,
}

impl Summary {
    fn add(&mut self, other: &Summary) -> Fallible<()> {
        self.contexts += other.contexts;
        self.actions += other.actions;
        self.usable += other.usable;
        self.samples = self
            .samples
            .checked_add(other.samples)
            .ok_or("policy totals overflow")?;
        Ok(())
    }

    fn report(&self) -> Value {
        json!({
            "contexts": self.contexts,
            "actions": self.actions,
            "samples": self.samples,
            "usable": self.usable
        })
    }
}

fn rank_details(rows: &mut Vec<Value>) {
    rows.sort_by(|a, b| {
        b["count"]
            .as_i64()
            .cmp(&a["count"].as_i64())
            .then_with(|| {
                b["updated"]
                    .as_f64()
                    .unwrap_or_default()
                    .total_cmp(&a["updated"].as_f64().unwrap_or_default())
            })
            .then_with(|| a["bot"].as_i64().cmp(&b["bot"].as_i64()))
            .then_with(|| b["context"].as_str().cmp(&a["context"].as_str()))
            .then_with(|| b["action"].as_str().cmp(&a["action"].as_str()))
    });
    rows.truncate(120);
}

fn policy_report(db: &Connection, bot: Option<i64>) -> Fallible<Value> {
    let mut q = db.prepare(
        "SELECT key,CASE WHEN length(data)<=65536 THEN data END
         FROM records WHERE kind='policy' ORDER BY key LIMIT 2001",
    )?;
    let mut rows = q.query([])?;
    let mut totals = BTreeMap::<i64, Summary>::new();
    let mut details = Vec::new();
    let mut truncated = false;
    let mut index = 0;
    while let Some(row) = rows.next()? {
        index += 1;
        if index > 2000 {
            truncated = true;
            break;
        }
        let key = row.get::<_, String>(0)?;
        let Some((prefix, context)) = key.split_once(':') else {
            continue;
        };
        let Some(id) = guid(prefix).filter(|_| valid_context(context)) else {
            continue;
        };
        let Some(data) = row.get::<_, Option<String>>(1)? else {
            truncated = true;
            continue;
        };
        let Some(policy) = policy(&data) else {
            continue;
        };
        truncated |= policy.actions.len() > 256;
        let mut summary = Summary {
            contexts: 1,
            ..Default::default()
        };
        for (action, stats) in policy.actions.into_iter().take(256) {
            let Some(entry) = entry(id, context, &action, &stats) else {
                continue;
            };
            summary.actions += 1;
            summary.samples += entry["count"].as_u64().unwrap();
            summary.usable += u64::from(usable(&entry));
            if bot.is_none_or(|v| v == id) {
                details.push(entry)
            }
        }
        if summary.actions > 0 {
            totals.entry(id).or_default().add(&summary)?;
        }
        if details.len() > 1000 {
            rank_details(&mut details);
        }
    }
    rank_details(&mut details);
    let mut selected = 0;
    let mut summary = Summary::default();
    let mut bots = vec![];
    for (id, s) in totals {
        if bot.is_none_or(|v| v == id) {
            selected += 1;
            summary.add(&s)?;
        }
        let mut item = s.report();
        item["bot"] = json!(id);
        bots.push(item);
    }
    bots.sort_by_key(|item| std::cmp::Reverse(item["samples"].as_u64()));
    let mut counts = summary.report();
    counts["bots"] = json!(selected);
    Ok(json!({
        "summary": counts,
        "bots": bots,
        "policy": details,
        "truncation": {"policy_source": truncated,
            "policy_details": summary.actions > 120}
    }))
}

fn evidence(
    db: &Connection,
    start: f64,
    at: f64,
    bot: Option<i64>,
    exact: Option<(&str, &str)>,
    mut add: impl FnMut(Value),
) -> Fallible<usize> {
    let (context, action) = exact.unzip();
    let limit = if exact.is_some() { 8 } else { 5001 };
    let mut q = db.prepare(include_str!("evidence.sql"))?;
    let mut rows = q.query(named_params! {
        ":start": start, ":now": at, ":bot": bot,
        ":context": context, ":action": action, ":limit": limit
    })?;
    let (mut seen, mut count) = (0, 0);
    while let Some(row) = rows.next()? {
        count = row.get("recorded_evidence")?;
        seen += 1;
        if seen > 5000 {
            break;
        }
        let (Ok(bot), Ok(context), Ok(action)) = (
            row.get::<_, u32>("bot"),
            row.get::<_, String>("context"),
            row.get::<_, String>("action"),
        ) else {
            continue;
        };
        if bot == 0 || !valid_context(&context) || !valid_action(&action) {
            continue;
        }
        let delta = |key: &str| {
            row.get::<_, f64>(key)
                .ok()
                .filter(|x| (0.0..=MAX_NUMBER as f64).contains(x))
        };
        add(json!({
            "bot": bot,
            "context": context,
            "action": action,
            "status": row.get::<_, String>("status")?,
            "reward": row.get::<_, f64>("reward")?,
            "started": row.get::<_, f64>("started")?,
            "xp_delta": delta("xp_delta"),
            "defeats_delta": delta("defeats_delta")
        }));
    }
    Ok(count)
}

impl Analytics {
    fn add_name(&self, row: &mut Value) {
        row["hunt_name"] = json!(row["action"].as_str().and_then(|a| self.hunts.get(a)))
    }

    pub fn learning(&self, seconds: i64, bot: Option<i64>) -> Result<Value, String> {
        window(seconds)?;
        if bot.is_some_and(|v| !(1..=u32::MAX as i64).contains(&v)) {
            return Err("invalid learning bot".into());
        }
        self.learning_at(seconds, bot, now())
            .map_err(|e| e.to_string())
    }

    fn learning_at(&self, seconds: i64, bot: Option<i64>, at: f64) -> Fallible<Value> {
        let db = read_db(&self.config.state)?;
        let mut report = policy_report(&db, bot)?;
        for row in report["policy"].as_array_mut().unwrap() {
            self.add_name(row)
        }
        let start = at - seconds as f64;
        let width = (seconds + 1439) / 1440 * 60;
        let count = ((seconds + width - 1) / width) as usize;
        let mut trend = vec![(0, 0.0); count];
        let mut total = 0;
        let mut recent = vec![];
        let recorded = evidence(&db, start, at, bot, None, |mut row| {
            let i = (((row["started"].as_f64().unwrap() - start) / width as f64) as usize)
                .min(count - 1);
            trend[i].0 += 1;
            trend[i].1 += row["reward"].as_f64().unwrap();
            total += 1;
            if recent.len() < 50 {
                self.add_name(&mut row);
                recent.push(row)
            }
        })?;
        report["trend"] = Value::Array(
            trend
                .into_iter()
                .enumerate()
                .map(|(i, (n, sum))| {
                    json!({
                        "at": start + (i as i64 * width) as f64,
                        "count": n,
                        "mean": (n > 0).then(|| sum / n as f64)
                    })
                })
                .collect(),
        );
        report["episodes"] = Value::Array(recent);
        report["window_seconds"] = json!(seconds);
        report["bucket_seconds"] = json!(width);
        report["summary"]["rewarded_episodes"] = json!(total);
        report["truncation"]["episode_source"] = json!(recorded > 5000);
        report["truncation"]["episode_details"] = json!(total > 50);
        report["truncated"] = json!(
            report["truncation"]
                .as_object()
                .unwrap()
                .values()
                .any(|v| v == true)
        );
        Ok(report)
    }

    pub fn lesson(&self, bot: i64, context: &str, action: &str) -> Result<Value, String> {
        if !(1..=u32::MAX as i64).contains(&bot) || !valid_context(context) || !valid_action(action)
        {
            return Err("invalid learning lesson selector".into());
        }
        self.lesson_at(bot, context, action, now())
            .map_err(|e| e.to_string())
    }

    fn lesson_at(&self, bot: i64, context: &str, action: &str, at: f64) -> Fallible<Value> {
        let db = read_db(&self.config.state)?;
        let raw: Option<String> = db
            .query_row(
                "SELECT data FROM records WHERE kind='policy' AND key=? AND length(data)<=65536",
                [format!("{bot}:{context}")],
                |r| r.get(0),
            )
            .optional()?;
        let Some(mut item) = raw
            .as_deref()
            .and_then(policy)
            .and_then(|p| p.actions.into_iter().find(|(k, _)| k == action))
            .and_then(|(_, stats)| entry(bot, context, action, &stats))
        else {
            return Ok(Value::Null);
        };
        self.add_name(&mut item);
        let mut rows = vec![];
        let count = evidence(&db, 0., at, Some(bot), Some((context, action)), |v| {
            rows.push(v)
        })?;
        Ok(json!({
            "policy": item,
            "usable": usable(&item),
            "evidence": rows,
            "recorded_evidence": count
        }))
    }
}
