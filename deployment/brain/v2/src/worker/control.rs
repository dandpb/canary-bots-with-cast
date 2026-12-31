//! The HTTP threads can only enqueue bounded requests. The socket owner
//! resolves commands, validates the latest snapshot and persists any intent.
use super::*;
use monitor::{Analytics, MonitorConfig};
use operator::{OperatorAction, OperatorServer, OperatorServerHandle, monitor_details};
use supervision::Decision;

pub(super) fn start(w: &mut Worker) -> Result<Option<OperatorServerHandle>> {
    let cfg = &w.cfg;
    let Some(port) = cfg["operator_port"].as_u64() else {
        return Ok(None);
    };
    let (control, rx) = OperatorServer::channel();
    let mut server = OperatorServer::new(port.try_into()?).with_control(control);
    if let Some(file) = cfg["operator_replay_file"]
        .as_str()
        .or_else(|| cfg["recording"]["path"].as_str())
    {
        server = server.with_replay(file.into());
    }
    if let Ok(port) = std::env::var("CANARY_OPERATOR_REPLAY_PORT") {
        server = server.with_replay_port(port);
    }
    let sources = &cfg["operator_monitor"];
    if !sources.is_null() {
        let status_port = u16::try_from(number(&sources["game_status_port"]))?;
        let monitor = Analytics::new(MonitorConfig {
            state: path(&cfg["state_file"])?.to_owned(),
            ledger: cfg["budget_file"].as_str().map(PathBuf::from),
            cap_nanousd: cfg["monthly_usd"]
                .as_i64()
                .and_then(|n| n.checked_mul(1_000_000_000)),
            status_address: sources["game_status_host"]
                .as_str()
                .map(|name| (name.to_owned(), status_port)),
            world_map_url: sources["world_map_url"].as_str().map(str::to_owned),
            game_logs: sources["game_logs"].as_str().map(PathBuf::from),
            ..MonitorConfig::default()
        })?;
        server = server.with_monitor(Arc::new(monitor), monitor_details(cfg, &Value::Null));
        if let Some(url) = sources["cast_endpoint"].as_str() {
            server = server.with_cast_endpoint(url.into());
        }
    }
    let handle = server.start(text(&cfg["operator_host"]))?;
    w.operator = Some(rx);
    Ok(Some(handle))
}

// Dropping the reply channel yields a redacted 500. Do not surface arbitrary
// SQLite/provider error strings, or let invalid user input stop the worker.
fn respond(reply: mpsc::Sender<std::result::Result<Value, String>>, result: Result<Value>) {
    let message = match result {
        Ok(data) => Ok(data),
        Err(error) => match supervision::public_conflict(&error.to_string()) {
            Some(message) => Err(message.to_string()),
            None => return,
        },
    };
    let _ = reply.send(message);
}

impl Worker {
    pub(super) fn control(&mut self) -> Result<()> {
        for _ in 0..8 {
            let Some(request) = self.operator.as_ref().and_then(|rx| rx.try_recv().ok()) else {
                break;
            };
            if Instant::now() >= request.deadline {
                continue;
            }
            let reply = request.reply.clone();
            match self.process_control(request) {
                Ok(None) => {} // the model job owns the response
                Ok(Some(value)) => respond(reply, Ok(value)),
                Err(e) => respond(reply, Err(e)),
            }
        }
        Ok(())
    }

    fn process_control(&mut self, request: OperatorRequest) -> Result<Option<Value>> {
        match &request.action {
            OperatorAction::View => self.supervisor().view().map(Some),
            OperatorAction::Samples(bot) => {
                Ok(Some(Value::Array(self.supervisor().samples(*bot)?)))
            }
            _ if self.closed || !self.bridge => Err("Conversa encerrada.".into()),
            OperatorAction::Command(bot, op, data) => {
                let tx = rusqlite::Transaction::new_unchecked(
                    &self.db,
                    rusqlite::TransactionBehavior::Immediate,
                )?;
                let decision = self.supervisor().command(*bot, op, data)?;
                tx.commit()?;
                let result = self.operator_decision(decision)?;
                self.emit(
                    *bot,
                    "operator",
                    json!({"operation":op,"automatic":false}),
                    None,
                );
                Ok(Some(result))
            }
            OperatorAction::Chat(bot, message, act) => {
                let bot = *bot;
                let tx = rusqlite::Transaction::new_unchecked(
                    &self.db,
                    rusqlite::TransactionBehavior::Immediate,
                )?;
                let chat = self.supervisor().begin_chat(bot, message, *act)?;
                tx.commit()?;
                let data = json!({"text":chat.text,"memory":chat.memory,"act":chat.act});
                if Instant::now() >= request.deadline {
                    self.supervisor().fail_chat(&chat)?;
                    return Ok(None);
                }
                let queued = self.submit(
                    bot,
                    "operator",
                    chat.snapshot.clone(),
                    data,
                    Some((chat.clone(), request)),
                );
                if !matches!(queued, Ok(true)) {
                    self.supervisor().fail_chat(&chat)?;
                    queued?;
                    return Err("O bot já está respondendo; aguarde.".into());
                }
                Ok(None)
            }
        }
    }

    pub(super) fn complete_chat(&mut self, job: Job, value: Option<Value>) -> Result<()> {
        let Some((chat, request)) = job.chat else {
            return Err("missing operator request".into());
        };
        let result = (|| -> Result<Value> {
            if self.closed || !self.bridge || Instant::now() >= request.deadline {
                self.supervisor().fail_chat(&chat)?;
                return Err("Conversa encerrada.".into());
            }
            let Some(proposal) = value else {
                self.supervisor().fail_chat(&chat)?;
                return Err(
                    "A IA não respondeu agora; tente novamente. Nenhuma ordem foi aplicada.".into(),
                );
            };
            // end_chat consumes the reservation even when a stale snapshot is
            // rejected. Never roll this back on an admission or provider error.
            let decision = self.supervisor().end_chat(
                &chat,
                text(&proposal["candidate_id"]),
                text(&proposal["reply"]),
            )?;
            let result = self.operator_decision(decision)?;
            self.emit(
                job.b,
                "operator",
                json!({"operation":if chat.act{"chat_act"}else{"chat"}}),
                None,
            );
            Ok(result)
        })();
        respond(request.reply, result);
        Ok(())
    }

    fn operator_decision(&mut self, decision: Decision) -> Result<Value> {
        match decision {
            Decision::Reply(value) => Ok(value),
            Decision::Send(request) => self.intervene(request),
        }
    }

    pub(super) fn intervene(&mut self, r: supervision::Request) -> Result<Value> {
        self.apply(state::Proposal {
            decision_id: None,
            snapshot: &r.snapshot,
            candidate: &r.candidate,
            source: r.source,
            selection: r.selection.clone().unwrap_or_default(),
            tool: Value::Null,
            operator: Some(&r),
            awake: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn operator_errors_only_expose_public_conflicts() {
        let (tx, rx) = mpsc::channel();
        respond(tx, Err("sensitive provider diagnostics".into()));
        assert!(rx.recv().is_err());
        let (tx, rx) = mpsc::channel();
        respond(tx, Err("Operação desconhecida.".into()));
        assert_eq!(rx.recv().unwrap(), Err("Operação desconhecida.".into()));
    }
    #[test]
    fn operator_fake_chat_rechecks_deadline_and_generation_before_persistent_send() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let state = dir.path().join("state.db");
        let cfg = runtime_config::validate(json!({
            "state_file":state,"socket_directory":dir.path(),"bots":[7],"provider":"fake","mode":"active"
        }))?;
        let db = storage::open(&state)?;
        let endpoint = Endpoint::bind(dir.path())?;
        let peer = UnixDatagram::bind(dir.path().join("server.sock"))?;
        peer.set_nonblocking(true)?;
        let models = model::Pool::new(&cfg, 1, tracing::Tracer::default())?;
        let (tx, rx) = mpsc::channel();
        let mut worker = Worker {
            cfg,
            db,
            endpoint,
            roster: HashSet::from([7]),
            max_bots: 1,
            models,
            live: HashMap::new(),
            world: "test".into(),
            messages: Default::default(),
            offset: 1000. - mono() * 1000.,
            next_model: 0.,
            rng: StdRng::seed_from_u64(7),
            tasks: HashMap::new(),
            recorder: None,
            traces: Default::default(),
            stops: Default::default(),
            bridge: true,
            closed: false,
            operator: Some(rx),
        };
        let mut snapshot = json!({
            "world":"test","lease":"fixture","sequence":1,"captured_ms":1000,"mode":"active",
            "autonomous":true,"objective_generation":1,"party":null,
            "bot":{"id":7,"name":"Teste","alive":true,"position":[100,100,7],"level":12,
                "vocation":2,"state":"idle","health":90,"mana":95,"potions":30,"xp":100,
                "objective":"hunt","objective_running":true},
            "actions":[{"id":"hold","action":"hold","description":"aguarde","ttl_ms":30000},
                {"id":"continue","action":"continue","description":"continue","ttl_ms":30000}]
        });
        worker.live.insert(
            7,
            Live {
                snapshot: snapshot.clone(),
                seen: mono(),
                awake: false,
                order: Value::Null,
                decision: None,
                arrival: None,
                pressure: survival::Pressure::default(),
            },
        );
        let mut packet = [0; MAX_PACKET];
        for scenario in [
            "closed",
            "late",
            "changed",
            "provider_failure",
            "conversation",
            "fresh",
        ] {
            worker.supervisor().observe(&snapshot)?;
            worker.closed = scenario == "closed";
            let (reply, wait) = mpsc::channel();
            tx.send(OperatorRequest {
                action: OperatorAction::Chat(7, "Aguarde".into(), scenario != "conversation"),
                deadline: Instant::now() + Duration::from_secs(5),
                reply,
            })?;
            worker.control()?;
            if worker.closed {
                assert!(worker.tasks.is_empty());
                assert!(wait.try_recv()?.is_err());
                continue;
            }
            let limit = Instant::now() + Duration::from_secs(3);
            let mut answer = loop {
                if let Some(done) = worker.models.take() {
                    break done;
                }
                assert!(Instant::now() < limit);
                std::thread::sleep(Duration::from_millis(2));
            };
            match scenario {
                "late" => answer.job.chat.as_mut().unwrap().1.deadline = Instant::now(),
                "changed" => {
                    snapshot["objective_generation"] = json!(2);
                    worker.live.get_mut(&7).unwrap().snapshot = snapshot.clone();
                    worker.supervisor().observe(&snapshot)?;
                }
                "provider_failure" => answer.value = None,
                _ => {}
            }
            worker.finish(answer)?;
            let result = wait.try_recv()?;
            if scenario == "fresh" {
                let reply = result?;
                assert_eq!(reply["status"], "requested");
                let len = peer.recv(&mut packet)?;
                let intent: Value = serde_json::from_slice(&packet[..len])?;
                assert_eq!(intent["candidate_id"], "hold");
                assert_eq!(intent["action_id"], reply["action_id"]);
                assert_eq!(records(&worker.db, "pending", 2)?.len(), 1);
            } else {
                match scenario {
                    "changed" => assert_eq!(result?["status"], "not_applied"),
                    "conversation" => assert_eq!(result?["status"], "conversation_only"),
                    _ => assert!(result.is_err()),
                }
                assert!(records(&worker.db, "pending", 2)?.is_empty());
                assert_eq!(
                    peer.recv(&mut packet).unwrap_err().kind(),
                    std::io::ErrorKind::WouldBlock
                );
            }
        }
        Ok(())
    }
}
