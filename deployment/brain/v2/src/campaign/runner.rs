use super::docker::{Executor, Fixture, Host};
use super::*;
use signal_hook::{
    SigId,
    consts::{SIGINT, SIGTERM},
};
use std::os::unix::fs::FileTypeExt;

type Worker<'a> = dyn Fn(Value, Arc<AtomicBool>) -> std::result::Result<(), String> + Sync + 'a;
const STOP: &str = "campaign stopped by operator";

struct Signals(Vec<SigId>);
impl Drop for Signals {
    fn drop(&mut self) {
        for id in self.0.drain(..) {
            signal_hook::low_level::unregister(id);
        }
    }
}

fn guard(flag: &AtomicBool) -> Result<()> {
    if flag.load(Ordering::SeqCst) {
        Err(STOP.into())
    } else {
        Ok(())
    }
}

pub(super) fn lease(output: &Path) -> Result<File> {
    check_path(output)?;
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(output)?;
    if output.metadata()?.mode() & 0o022 != 0 {
        return Err("unsafe writable campaign output".into());
    }
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .mode(0o600)
        .read(true)
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(output.join("runner.lock"))?;
    if !f.metadata()?.is_file() || f.metadata()?.nlink() != 1 {
        return Err("invalid lock".into());
    }
    f.try_lock()
        .map_err(|_| "another campaign orchestrator is running")?;
    Ok(f)
}

pub fn run_campaign(
    e: &Experiment,
    live: bool,
    worker: impl Fn(Value, Arc<AtomicBool>) -> std::result::Result<(), String> + Sync,
) -> Result<Value> {
    if !live {
        return Err("game/provider execution requires --live".into());
    }
    let flag = Arc::new(AtomicBool::new(false));
    let mut signals = Signals(Vec::new());
    for sig in [SIGINT, SIGTERM] {
        signals
            .0
            .push(signal_hook::flag::register(sig, flag.clone())?)
    }
    run(e, &Host, &worker, &flag)
}

pub(super) fn run(
    e: &Experiment,
    commands: &dyn Executor,
    worker: &Worker<'_>,
    flag: &AtomicBool,
) -> Result<Value> {
    e.validate()?;
    let _lease = lease(&e.output)?;
    let check = preflight(e)?;
    let plan_file = e.output.join("experiment.json");
    let fingerprint = e.fingerprint()?;
    let expected = if plan_file.try_exists()? {
        let prev = read_json(&plan_file)?;
        if prev["configuration_sha256"] != fingerprint {
            return Err("an existing campaign has a different configuration".into());
        }
        prev["compose_ownership_version"] == 1
    } else {
        !e.recording().try_exists()?
    };
    let mut public = serde_json::to_value(e)?;
    for name in ["budget_file", "gateway_credential"] {
        public
            .as_object_mut()
            .ok_or("invalid experiment")?
            .remove(name);
    }
    let mut plan = json!({"configuration_sha256":fingerprint,"plan":public,"preflight":check});
    if expected {
        plan["compose_ownership_version"] = json!(1)
    }
    publish_json(&plan_file, &plan)?;
    let mut ids = Vec::new();
    let store = RecordingStore::open(e.recording())?;
    for (i, p) in e.order() {
        guard(flag)?;
        let mut f = Fixture::new(e, p, i, commands);
        if let Some(status) = prior(&read_db(&e.recording())?, &f.id, &fingerprint)? {
            f.recover(
                expected,
                matches!(status.as_str(), "running" | "interrupted" | "failed"),
            )?;
            if status == "running" {
                store.finish(&f.id, "interrupted")?
            }
        } else {
            let manifest = json!({"run_id":f.id,"bot_id":e.bot_id,"lineage":format!("{}:{i}",e.name),"experiment":e.name,
                "scenario":"autonomous-progression","participant":p.name,"model":p.gateway.as_ref().map_or("none",|g|g.effective_model.as_str()),
                "provider":p.gateway.as_ref().map_or(p.kind.as_str(),|g|g.provider.as_str()),"memory_mode":e.memory_mode,
                "initial_sha256":e.expected_initial_sha256,"configuration_sha256":fingerprint,"source_revision":e.source_revision});
            store.begin(&manifest)?;
            let config = json!({"provider":p.kind,"mode":p.mode(),"socket_directory":f.dir.join("socket"),"state_file":f.dir.join("worker.sqlite3"),
                "budget_file":e.budget_file,"credential_file":e.gateway_credential,"bots":[e.bot_id],"gateway":p.gateway,"memory_mode":e.memory_mode,
                "policy_seed":e.seed+i as i64,"run_cap_nanousd":e.run_cap_nanousd,"run_seconds":e.seconds,"benchmark_supervision":true,
                "native_source_revision":e.source_revision,"decision_timeout":if p.gateway.is_some(){e.decision_timeout}else{1.2},
                "recording":{"path":e.recording(),"namespace":e.name,"manifests":[manifest]}});
            let result = attempt(e, &mut f, config, &check["character"], worker, flag);
            if result.is_err() {
                let _ = note(e, &store, &f.id, false);
            }
            // Always finish teardown before releasing the kernel lease, even on cancellation.
            let cleanup = f.close();
            if cleanup.is_err() {
                let _ = note(e, &store, &f.id, true);
            }
            let interrupted = flag.load(Ordering::SeqCst)
                || result.as_ref().is_err_and(|err| err.to_string() == STOP);
            let status = if interrupted {
                "interrupted"
            } else if cleanup.is_err() {
                "failed"
            } else {
                result.as_ref().copied().unwrap_or("failed")
            };
            let finished = store.finish(&f.id, status);
            if interrupted {
                return Err(STOP.into());
            }
            result?;
            cleanup?;
            finished?;
        }
        ids.push(f.id);
    }
    guard(flag)?;
    let summary = ReplayReader::open(e.recording())?.campaign(&ids)?;
    publish_json(&e.output.join("summary.json"), &summary)?;
    Ok(summary)
}

fn note(e: &Experiment, store: &RecordingStore, id: &str, cleanup: bool) -> Result<()> {
    let end = ReplayReader::open(e.recording())?.run(id)?["duration_ms"]
        .as_i64()
        .unwrap_or_default();
    let (key, kind, data) = if cleanup {
        (
            "cleanup-unverified",
            "gap",
            json!({"reason":"cleanup_unverified","category":"CleanupError"}),
        )
    } else {
        (
            "orchestrator-failure",
            "lifecycle",
            json!({"phase":"run_failed","category":"CampaignError","classification":"infrastructure_or_operator_interruption"}),
        )
    };
    store.append(&json!({"run":id,"key":key,"segment":"orchestrator","t_ms":end.saturating_add(1),"wall":SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64(),"kind":kind,"data":data}))?;
    Ok(())
}
fn record(db: &Connection, kind: &str, key: &str) -> Result<Value> {
    let data: Option<String> = db
        .query_row(
            "SELECT data FROM records WHERE kind=? AND key=?",
            [kind, key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match data {
        Some(d) => serde_json::from_str(&d)?,
        None => Value::Null,
    })
}
fn seed_state(e: &Experiment, path: &Path) -> Result<Connection> {
    let mut db = crate::storage::open(path)?;
    let seed = e.fixture.join("worker-state.json");
    if seed.try_exists()? {
        let tx = db.transaction()?;
        for row in read_json(&seed)?.as_array().ok_or("invalid worker seed")? {
            let kind = row["kind"].as_str().ok_or("missing seed kind")?;
            if !matches!(
                kind,
                "policy" | "recent" | "guidance" | "autonomous_strategy"
            ) || !row["data"].is_object()
            {
                return Err("only learning records may seed workers".into());
            }
            tx.execute("INSERT INTO records(kind,key,data) VALUES(?,?,?) ON CONFLICT(kind,key) DO UPDATE SET data=excluded.data",
                rusqlite::params![kind,row["key"].as_str().ok_or("missing seed key")?,canonical(&row["data"])])?;
        }
        tx.commit()?;
    }
    Ok(db)
}

fn attempt(
    e: &Experiment,
    f: &mut Fixture<'_>,
    config: Value,
    initial: &Value,
    worker: &Worker<'_>,
    flag: &AtomicBool,
) -> Result<&'static str> {
    guard(flag)?;
    let config = crate::runtime_config::validate(config)?;
    if fixture_hash(&e.fixture, &e.world_map)? != e.expected_initial_sha256 {
        return Err("initial fixture hash changed".into());
    }
    f.prepare()?;
    guard(flag)?;
    f.database()?;
    guard(flag)?;
    if &f.character()? != initial {
        return Err("restored character differs from the declared fixture".into());
    }
    let db = seed_state(e, &f.dir.join("worker.sqlite3"))?;
    let stop = Arc::new(AtomicBool::new(false));
    let done = AtomicBool::new(false);
    guard(flag)?;
    thread::scope(|scope| -> Result<()> {
        // This relay keeps responding even while Compose is waiting on health.
        let relay = scope.spawn(|| {
            while !done.load(Ordering::SeqCst) {
                if flag.load(Ordering::SeqCst) {
                    stop.store(true, Ordering::SeqCst);
                    break;
                }
                thread::park_timeout(Duration::from_millis(20));
            }
        });
        let thread_stop = stop.clone();
        let task = scope.spawn(move || {
            if flag.load(Ordering::SeqCst) {
                return Err(STOP.to_owned());
            }
            worker(config, thread_stop)
        });
        let result = (|| -> Result<()> {
            let start = Instant::now();
            let socket = f.dir.join("socket/worker.sock");
            loop {
                guard(flag)?;
                if socket
                    .symlink_metadata()
                    .is_ok_and(|m| m.file_type().is_socket())
                {
                    break;
                }
                if task.is_finished() {
                    return Err("worker ended before socket readiness".into());
                }
                if start.elapsed() > Duration::from_secs(10) {
                    return Err("worker socket startup timeout".into());
                }
                thread::sleep(Duration::from_millis(20));
            }
            guard(flag)?;
            f.game()?;
            let start = Instant::now();
            while !task.is_finished() {
                guard(flag)?;
                if !record(&db, "budget_stop", &e.bot_id.to_string())?.is_null() {
                    break;
                }
                let clock = record(&db, "run_clock", "start")?;
                if start.elapsed() > Duration::from_secs(240) && clock.is_null() {
                    return Err("observations missing or stale".into());
                }
                if clock["monotonic"]
                    .as_f64()
                    .is_some_and(|t| crate::mono() - t > e.seconds as f64 + 30.)
                {
                    return Err("observed horizon exceeded".into());
                }
                let bridge = record(&db, "bridge", "benchmark")?;
                if !bridge.is_null() && bridge["ready"] != true {
                    return Err("missing benchmark bridge capabilities".into());
                }
                thread::sleep(Duration::from_millis(100));
            }
            Ok(())
        })();
        stop.store(true, Ordering::SeqCst);
        done.store(true, Ordering::SeqCst);
        relay.thread().unpark();
        let joined = task.join();
        relay.join().map_err(|_| "stop relay failed")?;
        guard(flag)?;
        result?;
        joined
            .map_err(|_| "worker panicked")?
            .map_err(|_| "benchmark worker failed")?;
        Ok(())
    })?;
    let status = classify(e, &db, &f.id)?;
    f.stop()?;
    publish_json(&f.dir.join("saved-character.json"), &f.character()?)?;
    Ok(status)
}
pub(super) fn classify(e: &Experiment, db: &Connection, id: &str) -> Result<&'static str> {
    let reader = ReplayReader::open(e.recording())?;
    if reader.run(id)?["incomplete"] == true {
        return Err("campaign stopped: recording_gap".into());
    }
    let end = record(db, "run_stop", "end")?;
    let reason = end["reason"]
        .as_str()
        .ok_or("worker ended without a supervised stop")?;
    let budget = !record(db, "budget_stop", &e.bot_id.to_string())?.is_null();
    match reason {
        "operator_stop" if !budget => return Err(STOP.into()),
        "completed" | "deaths_limit" | "stalled" | "proposal_timeout" | "budget_stop"
        | "operator_stop" => {}
        _ => return Err("critical campaign stop".into()),
    }
    if budget || reason == "budget_stop" {
        return Ok("budget_stop");
    }
    if reason != "completed" {
        return Ok("failed");
    }
    let clock = record(db, "run_clock", "start")?;
    let elapsed = crate::mono()
        - clock["monotonic"]
            .as_f64()
            .ok_or("missing monotonic clock")?;
    let span: i64 = reader.connection().query_row(
        "SELECT COALESCE(MAX(t_ms)-MIN(t_ms),0) FROM replay_events WHERE run=? AND kind='sample'",
        [id],
        |r| r.get(0),
    )?;
    if !elapsed.is_finite()
        || elapsed < e.seconds as f64
        || ["elapsed_seconds", "observed_seconds"]
            .iter()
            .any(|k| end[k].as_f64().unwrap_or_default() < e.seconds as f64)
        || span < i64::from(e.seconds) * 1000
    {
        return Err("worker completed before the observed horizon".into());
    }
    Ok("completed")
}
