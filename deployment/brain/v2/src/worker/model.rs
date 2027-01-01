//! Request workers may write to the spending ledger. Decisions return to the
//! socket thread, which rechecks the live lease, operator revision and offers.
use super::*;
use providers::{Context, Routes, Task};
use std::{sync::Mutex, thread};
pub(super) type ChatReply = (supervision::Chat, OperatorRequest);
// Removing the owner's ticket invalidates queued work and subsequent
// provider calls, even while the previous request is still in flight.
pub(super) struct Ticket {
    token: String,
    cancelled: Arc<AtomicBool>,
}
impl Drop for Ticket {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
    }
}
pub(super) struct Job {
    cancelled: Arc<AtomicBool>,
    deadline: Option<Instant>,
    pub b: u64,
    pub kind: &'static str,
    pub token: String,
    pub snapshot: Value,
    pub data: Value,
    pub revision: u64,
    pub run: String,
    pub chat: Option<ChatReply>,
    pub queued: Instant,
}
pub(super) struct Completed {
    pub trace: tracing::Context,
    pub job: Job,
    pub value: Option<Value>,
    pub budget: bool,
}
pub(super) struct Pool {
    wake: Arc<std::os::fd::OwnedFd>,
    tx: Option<mpsc::SyncSender<Job>>,
    planning: Option<mpsc::SyncSender<Job>>,
    events: mpsc::Receiver<(u64, Value)>,
    rx: mpsc::Receiver<Completed>,
    workers: Vec<thread::JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}
impl Drop for Pool {
    fn drop(&mut self) {
        self.shutdown();
    }
}
impl Pool {
    pub fn shutdown(&mut self) -> bool {
        self.stop.store(true, Ordering::Release);
        self.tx.take();
        self.planning.take();
        let until = Instant::now() + Duration::from_millis(500);
        while self.workers.iter().any(|w| !w.is_finished()) && Instant::now() < until {
            thread::sleep(Duration::from_millis(2));
        }
        // An already transmitted request may still settle. Never release an
        // unknown charge and never block the socket owner on remote I/O.
        let mut complete = true;
        for worker in self.workers.drain(..) {
            complete &= worker.is_finished() && worker.join().is_ok();
        }
        complete
    }
}
impl Pool {
    pub fn new(cfg: &Value, max: usize, traces: tracing::Tracer) -> Result<Self> {
        let db_path = path(if cfg["budget_file"].is_string() {
            &cfg["budget_file"]
        } else {
            &cfg["state_file"]
        })?;
        let grants = std::env::var_os("CANARY_GRANT_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                db_path
                    .parent()
                    .unwrap_or(Path::new("."))
                    .join("gateway-grants")
            });
        let fast = max.clamp(3, 10);
        let plans = if cfg["dynamic_human_party"] == true {
            3
        } else {
            1
        };
        let routes = Arc::new(Routes::new(cfg, &grants, fast, plans)?);
        let (sender, receiver) = mpsc::sync_channel::<Job>(max * 4);
        let receiver = Arc::new(Mutex::new(receiver));
        let (planning, waiting) = mpsc::sync_channel::<Job>(max * 4);
        let waiting = Arc::new(Mutex::new(waiting));
        let (report, events) = mpsc::channel();
        let (tx, rx) = mpsc::channel();
        use rustix::event::{EventfdFlags, eventfd};
        let wake = Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?);
        let mut pool = Self {
            wake: wake.clone(),
            tx: Some(sender),
            planning: Some(planning),
            events,
            rx,
            workers: vec![],
            stop: Arc::new(AtomicBool::new(false)),
        };
        for i in 0..fast + plans {
            let report = report.clone();
            let receiver = if i < fast { &receiver } else { &waiting };
            let mut db = Connection::open_with_flags(
                db_path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                    | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            db.busy_timeout(Duration::from_millis(200))?;
            let (routes, rx, tx, traces, stop) = (
                routes.clone(),
                receiver.clone(),
                tx.clone(),
                traces.clone(),
                pool.stop.clone(),
            );
            let wake = wake.clone();
            pool.workers
                .push(
                    thread::Builder::new()
                        .name("brain-model".into())
                        .spawn(move || {
                            loop {
                                let Ok(job) = rx.lock().expect("receiver lock").recv() else {
                                    break;
                                };
                                if stop.load(Ordering::Acquire) {
                                    break;
                                }
                                let cancelled = || {
                                    stop.load(Ordering::Acquire)
                                        || job.cancelled.load(Ordering::Acquire)
                                };
                                if cancelled() {
                                    continue;
                                }
                                let mut trace = traces.decision(job.b, job.kind);

                                let mut record = |event: Value| {
                                    report.send((job.b, event)).map_err(|_| "worker stopped")?;
                                    let _ = rustix::io::write(&wake, &1_u64.to_ne_bytes());
                                    Ok(())
                                };
                                let mut ctx = Context {
                                    db: &mut db,
                                    run_id: &job.run,
                                    decision_id: &job.token,
                                    record: Some(&mut record),
                                    deadline: job.deadline,
                                    cancelled: Some(&cancelled),
                                };
                                let result = invoke(&routes, &mut ctx, &job);
                                let budget = result.as_ref().is_err_and(|err| {
                                    err.to_string().contains("budget_exceeded")
                                        || err.to_string().contains("run_exceeded")
                                });
                                if result.is_ok() {
                                    trace.output(&json!({"task":job.kind,"status":"completed"}));
                                } else {
                                    trace.error("ProviderError");
                                }
                                if tx
                                    .send(Completed {
                                        trace: trace.context(),
                                        job,
                                        value: result.ok(),
                                        budget,
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                                // Coalesce completions. A full counter already wakes the poller.
                                let _ = rustix::io::write(&wake, &1_u64.to_ne_bytes());
                            }
                        })?,
                );
        }
        Ok(pool)
    }
    pub fn send(&self, job: Job) -> bool {
        let queue = if job.kind == "decision" {
            &self.tx
        } else {
            &self.planning
        };
        queue.as_ref().is_some_and(|tx| tx.try_send(job).is_ok())
    }
    // The socket and the completion queue both wake the owner. Bound the
    // wait to keep control messages, SIGTERM and periodic work responsive.
    pub fn wait(&self, socket: &UnixDatagram) -> Result<()> {
        use rustix::event::{PollFd, PollFlags, Timespec, poll};
        let mut fds = [
            PollFd::new(socket, PollFlags::IN),
            PollFd::new(&self.wake, PollFlags::IN),
        ];
        let timeout = Timespec {
            tv_sec: 0,
            tv_nsec: 10_000_000,
        };
        match poll(&mut fds, Some(&timeout)) {
            Err(rustix::io::Errno::INTR) => return Ok(()),
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
        if fds[1].revents().contains(PollFlags::IN) {
            let _ = rustix::io::read(&self.wake, &mut [0_u8; 8]);
        }
        Ok(())
    }
    pub fn take(&self) -> Option<Completed> {
        self.rx.try_recv().ok()
    }
}
fn invoke(routes: &Routes, ctx: &mut Context<'_>, job: &Job) -> Result<Value> {
    let o = &job.snapshot;
    if job
        .chat
        .as_ref()
        .is_some_and(|(_, r)| Instant::now() >= r.deadline)
    {
        return Err("request expired".into());
    }
    let data = &job.data;
    let memory = list(&data["memory"]);
    let msg = &data["message"];
    let request = text(&msg["text"]);
    match job.kind {
        "decision" => {
            let remain = list(&o["actions"])
                .iter()
                .map(|v| number(&v["ttl_ms"]))
                .min()
                .unwrap_or_default();
            if job.queued.elapsed().as_millis() >= u128::from(remain) {
                return Err("queue deadline".into());
            }
            Ok(json!({"candidate_id":routes.decide(ctx,o,&data["memory"])?}))
        }
        "dialogue" => {
            let auth = authorized(o, msg);
            if auth && data["immediate"] == true {
                if routes.orders_mode() == Some("active")
                    && let Some(mut r) = routes.orders(ctx, o, msg, auth)?
                {
                    r["source"] = json!("gemini_decision_2");
                    return Ok(r);
                }
                let route = routes.dialogue(ctx, o, request, auth, list(&data["history"]));
                match route {
                    Ok(Some(mut r))
                        if r["decision"] == "act"
                            || r["decision"] == "clarify"
                            || data["combined"] == true && !text(&r["reply"]).is_empty() =>
                    {
                        if r["decision"] != "act" {
                            r["candidate_id"] = Value::Null;
                        }
                        r["source"] = json!("dialogue_decisions");
                        return Ok(r);
                    }
                    Err(e) if e.to_string().contains("exceeded") => return Err(e),
                    _ => {}
                }
            }
            routes.converse(
                ctx,
                o,
                request,
                auth,
                memory,
                Task::Player,
                data["deep"] == true,
            )
        }
        "decision2_shadow" => {
            routes.orders_with_previous(ctx, o, msg, true, data["candidate_id"].as_str())?;
            Ok(Value::Null)
        }
        "replan" => routes.converse(
            ctx,
            o,
            text(&data["plan"]["text"]),
            true,
            memory,
            Task::PlanStep,
            false,
        ),
        "strategy" => routes.converse(
            ctx,
            o,
            "Recommend a safe solo hunt or restock.",
            true,
            memory,
            Task::SoloStrategy,
            false,
        ),
        "operator" => routes.converse(
            ctx,
            o,
            text(&data["text"]),
            data["act"] == true,
            memory,
            Task::Operator,
            false,
        ),
        "reflection" => Ok(json!({"text":routes.reflect(ctx,&data["tool"],&data["outcome"])?})),
        _ => Err("invalid task".into()),
    }
}
impl Worker {
    pub(super) fn record_requests(&mut self) {
        while let Ok((b, event)) = self.models.events.try_recv() {
            if event["phase"] == "decision2" {
                self.emit(b, "decision", event, None);
                continue;
            }
            let key = format!(
                "request:{}:{}",
                text(&event["request_id"]),
                text(&event["phase"])
            );
            self.emit(b, "request", event, Some(&key));
        }
    }
    pub(super) fn submit(
        &mut self,
        b: u64,
        kind: &'static str,
        snapshot: Value,
        data: Value,
        chat: Option<ChatReply>,
    ) -> Result<bool> {
        if self.closed || self.tasks.contains_key(&(b, kind)) {
            return Ok(false);
        }
        let token = data["decision_id"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(id);
        let run = self
            .recorder
            .as_ref()
            .and_then(|r| r.manifests.get(&b))
            .map(|m| text(&m["run_id"]).to_owned())
            .unwrap_or_default();
        let revision = self.supervisor().revision(b)?;
        let ticket = Ticket {
            token: token.clone(),
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let queued = Instant::now();
        let deadline = if kind == "decision" {
            let timeout = self.cfg["decision_timeout"].as_f64().unwrap_or(1.2);
            let ttl = list(&snapshot["actions"])
                .iter()
                .map(|a| number(&a["ttl_ms"]))
                .min()
                .unwrap_or_default();
            let remaining =
                (number(&snapshot["captured_ms"]) as f64 + ttl as f64 - self.game_now()) / 1000.;
            Some(queued + Duration::from_secs_f64(remaining.clamp(0., timeout)))
        } else {
            chat.as_ref().map(|(_, r)| r.deadline)
        };
        if !self.models.send(Job {
            cancelled: ticket.cancelled.clone(),
            deadline,
            b,
            kind,
            token: token.clone(),
            snapshot,
            data,
            run,
            revision,
            chat,
            queued,
        }) {
            return Ok(false);
        }
        self.tasks.insert((b, kind), ticket);
        Ok(true)
    }
    pub(super) fn finish(&mut self, c: Completed) -> Result<()> {
        let _scope = c.trace.enter();
        let Completed {
            job, value, budget, ..
        } = c;
        let b = job.b;
        let kind = job.kind;
        let key = b.to_string();
        self.record_requests();
        if budget {
            put(&self.db, "budget_stop", &key, &json!({"at":wall()}))?;
        }
        if self.tasks.get(&(b, kind)).map(|t| &t.token) != Some(&job.token) {
            return Ok(());
        }
        self.tasks.remove(&(b, kind));
        if self.closed {
            return Ok(());
        }
        if kind == "operator" {
            return self.complete_chat(job, value);
        }
        if job.revision != self.supervisor().revision(b)? {
            return Ok(());
        }
        if value.is_none() {
            self.emit(b,"lifecycle",json!({"phase":"native_fallback","reason":if budget{"BudgetExceeded"}else{"ProviderError"}}),None);
            if kind == "dialogue" {
                self.reply(
                    &job.snapshot,
                    &job.data["message"],
                    "Não consegui consultar o modelo agora.",
                );
            }
            if kind == "replan" {
                self.stop_plan(&job, "provider_unavailable")?;
            }
            if kind != "decision" || job.data["awake"] != true {
                return Ok(());
            }
        }
        let answer = value.unwrap_or_default();
        match kind {
            "decision" => self.select(&job.snapshot, &job.data, &answer),
            "dialogue" => self.finish_dialogue(job, answer),
            "replan" => self.finish_plan(job, answer),
            "strategy" => {
                if self.live.get(&b).is_some_and(|l| {
                    l.snapshot["world"] == job.snapshot["world"]
                        && l.snapshot["autonomous"] == true
                        && leader(&l.snapshot) == 0
                }) {
                    put(
                        &self.db,
                        "autonomous_strategy",
                        &key,
                        &json!({"kind":"model_hypothesis","world":job.snapshot["world"],"candidate":answer["candidate_id"],"text":answer["reply"],"at":wall()}),
                    )?;
                }
                Ok(())
            }
            "reflection" => put(
                &self.db,
                "reflection",
                text(&job.data["outcome"]["action_id"]),
                &json!({"bot":b,"text":answer["text"],"at":wall()}),
            ),
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dropping_prior_ticket_invalidates_only_its_own_job() {
        let make = || Ticket {
            token: id(),
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        let mut tasks = HashMap::new();
        let old = make();
        let flag = old.cancelled.clone();
        tasks.insert(7, old);
        assert!(!flag.load(Ordering::Acquire));
        tasks.insert(7, make());
        assert!(flag.load(Ordering::Acquire));
        assert!(!tasks[&7].cancelled.load(Ordering::Acquire));
    }
}
