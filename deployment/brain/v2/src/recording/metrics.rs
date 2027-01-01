use super::*;
const STATUSES: [&str; 4] = ["persisted_for_send", "shadow", "continue", "vetoed"];
fn number(v: &Value) -> i64 {
    v.as_i64()
        .or_else(|| v.as_f64().map(|x| x as i64))
        .unwrap_or_default()
}
fn time(e: &Value) -> i64 {
    number(&e["t_ms"])
}
fn xp(e: &Value) -> i64 {
    number(&e["data"]["bot"]["xp"])
}
fn wall(e: &Value) -> f64 {
    e["wall"].as_f64().unwrap_or_default()
}

#[derive(Default)]
struct Metrics {
    first: Option<Value>,
    last: Option<Value>,
    previous: Option<Value>,
    native: Option<Value>,
    end: i64,
    active: i64,
    native_active: i64,
    native_control: i64,
    progress_since: i64,
    stalled: Option<i64>,
    deaths: HashMap<String, i64>,
    excluded: i64,
    requests: HashMap<String, serde_json::Map<String, Value>>,
    proposals: HashSet<String>,
    decisions: HashSet<String>,
    accepted: HashSet<String>,
    terminal: HashMap<String, String>,
    admissions: HashMap<String, String>,
    defeats: i64,
    interventions: u64,
    overrides: u64,
    recovery: u64,
    help: Option<i64>,
    gaps: Vec<i64>,
    latency: Vec<i64>,
    levels: Vec<Value>,
    milestones: Vec<Value>,
}
impl Metrics {
    fn sample(&mut self, e: &Value) {
        let d = &e["data"];
        let b = &d["bot"];
        let t = time(e);
        self.first.get_or_insert_with(|| e.clone());
        self.last = Some(e.clone());
        if let Some(prev) = self.previous.replace(e.clone()) {
            let old = &prev["data"]["bot"];
            let dt = t - time(&prev);
            if (0..=5000).contains(&dt)
                && e["segment"] == prev["segment"]
                && d["world"] == prev["data"]["world"]
            {
                self.active = self.active.saturating_add(dt);
            }
            let same_goal = d["objective_generation"] == prev["data"]["objective_generation"];
            let progress = b["position"] != old["position"]
                || b["xp"] != old["xp"]
                || number(&b["objective_defeats"]) > number(&old["objective_defeats"]);
            let working = b["objective_running"] == true
                && matches!(
                    b["objective"].as_str(),
                    Some("hunt" | "resupply" | "retreat")
                )
                && d["occupied"] != true
                && d["nearby"].as_array().is_none_or(Vec::is_empty)
                && number(&b["health"]) >= 80;
            if dt > 5000 || !same_goal || progress || !working {
                self.progress_since = t;
            } else if dt >= 0 {
                self.stalled = Some(self.stalled.unwrap_or_default().saturating_add(
                    dt.min((t - self.progress_since).saturating_sub(300000).max(0)),
                ));
            }
        } else {
            self.progress_since = t;
        }
    }
    fn lifecycle(&mut self, e: &Value, experiment: bool) -> Result<()> {
        let d = &e["data"];
        let world = d["world"].as_str().ok_or("invalid native world")?;
        let count = d["deaths"]
            .as_i64()
            .filter(|x| *x >= 0)
            .ok_or("invalid death count")?;
        let t = time(e);
        if let Some(prev) = self.native.replace(e.clone()) {
            let dt = t - time(&prev);
            if prev["segment"] == e["segment"]
                && prev["data"]["world"] == world
                && prev["data"]["phase"] == "alive"
                && (0..=2000).contains(&dt)
            {
                self.native_active = self.native_active.saturating_add(dt);
                if prev["data"]["model_owned"] == false {
                    self.native_control = self.native_control.saturating_add(dt);
                }
            }
        }
        let baseline = if self.deaths.is_empty() && !experiment {
            self.excluded = count;
            count
        } else {
            0
        };
        let old = self.deaths.entry(world.to_string()).or_insert(baseline);
        if count > *old {
            *old = count;
            self.milestones
                .push(json!({"t_ms":t,"kind":"death","text":"Morte confirmada pelo servidor"}));
        }
        Ok(())
    }
    fn add(&mut self, e: &Value, m: &Value) -> Result<()> {
        let kind = e["kind"].as_str().ok_or("invalid event kind")?;
        let data = &e["data"];
        let phase = data["phase"].as_str().unwrap_or_default();
        let decision = data["decision_id"].as_str().unwrap_or_default();
        let t = e["t_ms"]
            .as_i64()
            .filter(|n| *n >= 0)
            .ok_or("invalid event time")?;
        self.end = self.end.max(t);
        if !decision.is_empty() && matches!(kind, "decision" | "proposal" | "intent") {
            let old = self.admissions.entry(decision.to_owned()).or_default();
            if kind == "decision" && phase == "admission" {
                let next = data["status"].as_str().unwrap_or_default();
                *old = if STATUSES.contains(&next) && (old.is_empty() || old == next) {
                    next
                } else {
                    "unknown"
                }
                .to_owned();
            }
        }
        match kind {
            "sample" => self.sample(e),
            "gap" => {
                self.gaps.push(t);
                self.previous = None;
                self.native = None;
            }
            "lifecycle" if data.get("deaths").is_some() => {
                self.lifecycle(e, m["experiment"].as_str().is_some_and(|s| !s.is_empty()))?
            }
            "level" => {
                let mut level = data.clone();
                if !level.is_object() {
                    return Err("invalid level".into());
                }
                level["t_ms"] = json!(t);
                self.levels.push(level);
                self.milestones
                    .push(json!({"t_ms":t,"kind":"level","text":format!("Nível {}",data["to"])}));
            }
            "decision" => match phase {
                "requested" => {
                    self.decisions.insert(decision.to_owned());
                }
                "model_proposed" if data["source"] != "single_candidate_rule" => {
                    self.proposals.insert(decision.to_owned());
                }
                "selected" if data["source"] == "policy" => self.overrides += 1,
                _ => (),
            },
            "request" => {
                let id = data["request_id"].as_str().ok_or("invalid request")?;
                self.requests
                    .entry(id.to_owned())
                    .or_default()
                    .extend(data.as_object().unwrap().clone());
                if phase == "finished" {
                    self.latency.push(number(&data["elapsed_ms"]));
                }
            }
            "outcome" => {
                let id = data["action_id"].as_str().ok_or("invalid action")?;
                let status = data["status"].as_str().ok_or("invalid outcome")?;
                if matches!(status, "accepted" | "running") {
                    self.accepted.insert(id.to_owned());
                } else if !self.terminal.contains_key(id) {
                    self.terminal.insert(id.to_owned(), status.to_owned());
                    self.defeats = self
                        .defeats
                        .saturating_add(number(&data["metrics"]["defeats_delta"]).max(0));
                    if status == "completed" {
                        self.milestones.push(json!({"t_ms":t,"kind":"completed","text":data["reason"].as_str().unwrap_or("Ação concluída")}));
                    }
                }
            }
            "operator" => {
                let op = data["operation"].as_str().unwrap_or_default();
                if data["automatic"] == true {
                    if op == "recover" {
                        self.recovery += 1;
                    }
                } else if matches!(
                    op,
                    "pause"
                        | "resume"
                        | "recover"
                        | "retreat"
                        | "avoid"
                        | "note"
                        | "allow_route"
                        | "chat_act"
                ) {
                    self.interventions += 1;
                    self.help.get_or_insert(t);
                    self.milestones.push(json!({"t_ms":t,"kind":"operator","text":format!("Intervenção humana: {op}")}));
                }
            }
            _ => (),
        }
        Ok(())
    }
    fn finish(mut self, m: &Value) -> Result<Value> {
        let (delta, elapsed, calendar) = match (self.first, self.last) {
            (Some(a), Some(b)) => (
                Some(xp(&b).saturating_sub(xp(&a))),
                (time(&b) - time(&a)).max(0),
                Some(((wall(&b) - wall(&a)) * 1000.) as i64),
            ),
            _ => (None, 0, None),
        };
        let sum = |field: &str| {
            self.requests
                .values()
                .try_fold(0i64, |total, r| {
                    total.checked_add(r.get(field).map(number).unwrap_or(0))
                })
                .ok_or("cost overflow")
        };
        let spent = sum("spent_nanousd")?;
        let reserved = sum("reserved_nanousd")?;
        let failures = self
            .requests
            .values()
            .filter(|r| r.get("phase").is_some_and(|x| x == "failed"))
            .count();
        let no_inference = matches!(m["provider"].as_str(), Some("fake" | "native"));
        let known = no_inference || !self.requests.is_empty();
        let native = !self.deaths.is_empty();
        let deaths = self
            .deaths
            .values()
            .try_fold(0i64, |a, n| a.checked_add(*n))
            .ok_or("death count overflow")?
            - self.excluded;
        let active = if native {
            self.native_active
        } else {
            self.active
        };
        let rate = |ms: i64| {
            delta
                .filter(|_| ms != 0)
                .map(|x| x as f64 * 3600000. / ms as f64)
        };
        let observed = self
            .admissions
            .values()
            .any(|s| STATUSES.contains(&s.as_str()));
        let mut admissions = json!({"unknown":self.admissions.values().filter(|s|!STATUSES.contains(&s.as_str())).count()});
        for status in STATUSES {
            admissions[status] =
                json!(observed.then(|| self.admissions.values().filter(|s| *s == status).count()));
        }
        self.latency.sort_unstable();
        let n = self.latency.len();
        let median = match n {
            0 => Value::Null,
            n if n % 2 == 1 => json!(self.latency[n / 2]),
            n => json!((self.latency[n / 2 - 1] as f64 + self.latency[n / 2] as f64) / 2.),
        };
        let mut out = json!({
            "version":2,"xp_delta":delta,"xp_per_wall_hour":rate(elapsed),"xp_per_active_hour":rate(active),
            "active_ms":active,"wall_ms":elapsed,"calendar_elapsed_ms":calendar,"duration_ms":self.end,
            "deaths":native.then_some(deaths),"initial_native_deaths_excluded":self.excluded,"deaths_observed":native,
            "interventions":self.interventions,"intervention_free_ms":self.help.unwrap_or(self.end),"intervention_free_censored":self.help.is_none(),
            "automatic_recoveries_requested":self.recovery,"model_decisions":self.decisions.len(),"valid_proposals":self.proposals.len(),
            "policy_overrides":self.overrides,"admission_outcomes":admissions,"accepted_actions":self.accepted.len(),
            "completed_actions":self.terminal.values().filter(|s|*s=="completed").count(),"failed_actions":self.terminal.values().filter(|s|*s=="failed").count()
        });
        let extra = json!({
            "provider_failures":failures,"spent_nanousd":known.then_some(spent),"reserved_nanousd":known.then_some(reserved),
            "xp_per_dollar":delta.filter(|_|spent!=0&&reserved==0).map(|x|x as f64*1e9/spent as f64),
            "latency_p50_ms":median,"latency_p95_ms":(n>0).then(||self.latency[(n*95).div_ceil(100)-1]),
            "gaps":self.gaps.len(),"gap_times":self.gaps,"levels":self.levels,"milestones":self.milestones,
            "native_control_ms":native.then_some(self.native_control),"native_fallback_ms":native.then_some(if no_inference{0}else{self.native_control}),
            "stalled_ms":self.stalled,"confirmed_objective_defeats":self.defeats,
            "limitations":["Sampled observations; hidden events are not reconstructed.","Elapsed rates use the recorded monotonic timeline; restart gaps retain their recorded estimates.","Fallback coverage and stalled duration require explicit timed evidence; unavailable is not zero."]
        });
        out.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        Ok(out)
    }
}
pub fn summarize(events: &[Value], manifest: &Value) -> Result<Value> {
    let mut metrics = Metrics::default();
    for e in events {
        metrics.add(e, manifest)?;
    }
    metrics.finish(manifest)
}
impl ReplayReader {
    pub fn summary(&self, run: &str) -> Result<Value> {
        let mut row = self.run(run)?;
        let mut metrics = Metrics::default();
        self.for_each_event(run, |e| metrics.add(&e, &row["manifest"]))?;
        row["metrics"] = metrics.finish(&row["manifest"])?;
        Ok(row)
    }
    pub fn campaign(&self, runs: &[String]) -> Result<Value> {
        if !(1..=100).contains(&runs.len()) {
            return Err("select one to 100 independent runs".into());
        }
        let mut seen = HashSet::new();
        let rows = runs
            .iter()
            .filter(|id| seen.insert(*id))
            .map(|id| self.summary(id))
            .collect::<Result<Vec<_>>>()?;
        let first = &rows[0]["manifest"];
        let comparable = rows.iter().all(|r| {
            r["manifest"]["initial_sha256"].is_string()
                && ["scenario", "initial_sha256", "memory_mode"]
                    .iter()
                    .all(|k| r["manifest"][k] == first[k])
        });
        let mut participants = Vec::new();
        let mut grouped = HashSet::new();
        for r in &rows {
            let p = &r["manifest"]["participant"];
            if !grouped.insert(p) {
                continue;
            }
            let group = rows
                .iter()
                .filter(|s| s["manifest"]["participant"] == *p)
                .collect::<Vec<_>>();
            let rates = group
                .iter()
                .filter_map(|s| s["metrics"]["xp_per_wall_hour"].as_f64())
                .collect::<Vec<_>>();
            let n = rates.len();
            let mean = (n > 0).then(|| rates.iter().sum::<f64>() / n as f64);
            let std = (n > 1).then(|| {
                (rates
                    .iter()
                    .map(|v| (v - mean.unwrap()).powi(2))
                    .sum::<f64>()
                    / (n - 1) as f64)
                    .sqrt()
            });
            participants.push(json!({"participant":p,"attempts":group.len(),"usable_progress_runs":n,"xp_per_wall_hour_mean":mean,"xp_per_wall_hour_std":std,"statuses":group.iter().map(|s|&s["status"]).collect::<Vec<_>>(),"incomplete":group.iter().filter(|s|s["incomplete"]==true).count()}));
        }
        Ok(
            json!({"runs":rows,"participants":participants,"comparable":comparable,"verdict":"descriptive_only","warning":"Independent runs are the experimental units. No winner is inferred from this summary."}),
        )
    }
}
