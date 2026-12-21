use super::*;

pub(super) fn serve(cfg: Value, stop: Arc<AtomicBool>) -> Result<()> {
    let endpoint = Endpoint::bind(path(&cfg["socket_directory"])?)?;
    let db = storage::open(path(&cfg["state_file"])?)?;
    let ledger = if let Some(name) = cfg["budget_file"]
        .as_str()
        .filter(|name| *name != text(&cfg["state_file"]))
    {
        Some(storage::open(Path::new(name))?)
    } else {
        None
    };
    let roster: HashSet<u64> = list(&cfg["bots"]).iter().map(number).collect();
    let mut max_bots = roster.len();
    if cfg["awake_autonomy"] == true {
        max_bots += number(&cfg["max_awake_bots"]) as usize;
    }
    if cfg["dynamic_human_party"] == true {
        max_bots += number(&cfg["max_human_party_bots"]) as usize;
    }
    max_bots = max_bots.max(3);
    let traces = tracing::configure();
    let models = model::Pool::new(&cfg, max_bots, traces.clone())?;
    let recorder = recording::from_config(&cfg)?;
    let supervised = cfg["benchmark_supervision"] == true;
    let bridge = !supervised
        && !list(&cfg["recording"]["manifests"])
            .iter()
            .any(|m| !m["experiment"].is_null());
    let horizon = cfg["run_seconds"].as_f64().unwrap_or(1800.);
    let stops = Stops {
        horizon,
        model: cfg["provider"] != "native",
        ..Default::default()
    };
    let mut native = supervised.then(|| {
        SupervisedNative::new(
            text(&cfg["native_source_revision"]),
            number(&cfg["bots"][0]),
            horizon,
        )
    });
    let rng = if cfg["memory_mode"] == "existing" {
        StdRng::from_os_rng()
    } else {
        StdRng::seed_from_u64(cfg["policy_seed"].as_i64().unwrap_or_default() as u64)
    };
    supervision::reset_live(&db)?;
    let mut w = Worker {
        cfg,
        db,
        endpoint,
        roster,
        max_bots,
        live: HashMap::new(),
        world: String::new(),
        messages: VecDeque::new(),
        offset: f64::NEG_INFINITY,
        next_model: 0.,
        rng,
        tasks: HashMap::new(),
        models,
        recorder,
        traces,
        stops,
        closed: supervised,
        bridge,
        operator: None,
    };
    let server = control::start(&mut w)?;
    let mut tail = None;
    let result = drive(&mut w, ledger.as_ref(), &mut native, &mut tail, &stop);
    w.closed = true;
    w.operator.take();
    w.tasks.clear();
    if !w.models.shutdown()
        && let Some(n) = native.as_mut()
    {
        n.abort("model_shutdown_timeout", &mut w);
    }
    w.record_requests();
    while let Some(done) = w.models.take() {
        w.finish(done)?;
    }
    if let Some(server) = server {
        server.close()?;
    }
    w.traces.shutdown_bounded();
    if let Some(mut n) = native {
        if result.is_err() {
            n.abort("worker_failure", &mut w);
        }
        native_run::finalize(&mut w, &mut n, tail, &stop)?;
    } else if let Some(r) = &mut w.recorder
        && !r.close(Duration::from_secs(5))
    {
        return Err("recorder_error".into());
    }
    result
}
fn drive(
    w: &mut Worker,
    ledger: Option<&Connection>,
    native: &mut Option<SupervisedNative>,
    tail: &mut Option<native::TelemetryTail>,
    stop: &AtomicBool,
) -> Result<()> {
    let launched = mono();
    let mut pulse = launched;
    let mut tick = launched;
    let mut maintenance = launched + 60.;
    let mut check = launched;
    let mut buf = [0_u8; MAX_PACKET + 1];
    let peer = w.endpoint.peer.clone();
    while !stop.load(Ordering::Acquire) {
        let mut busy = false;
        for _ in 0..32 {
            let (len, addr) = match w.endpoint.sock.recv_from(&mut buf) {
                Ok(v) => v,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            if addr.as_pathname() != Some(peer.as_path()) {
                continue;
            }
            busy = true;
            if let Some(n) = native.as_mut()
                && !n.check_peer(&peer, w)
            {
                break;
            }
            if len > MAX_PACKET {
                if let Some(n) = native.as_mut() {
                    n.abort("worker_ingress_overflow", w);
                }
                continue;
            }
            match serde_json::from_slice::<Value>(&buf[..len]) {
                Ok(p) if p.is_object() => {
                    if let Some(n) = native.as_mut() {
                        n.handle(p, w);
                    } else if let Err(e) = w.packet(p)
                        && e.is::<rusqlite::Error>()
                    {
                        return Err(e);
                    }
                }
                _ => {
                    if let Some(n) = native.as_mut() {
                        n.abort("native_packet_invalid", w);
                    }
                }
            }
        }
        w.record_requests();
        while let Some(c) = w.models.take() {
            w.finish(c)?;
            busy = true;
        }
        w.control()?;
        let now = mono();
        if now >= pulse {
            println!("Brain worker loop active");
            pulse = now + 30.;
        }
        if now >= check {
            check = now + if tail.is_some() { 0.04 } else { 0.25 };
            if let Some(n) = native.as_mut() {
                if native_run::benchmark_step(w, n, tail, launched)? {
                    break;
                }
            } else if let Some(seconds) = w.cfg["run_seconds"].as_f64()
                && let Some(clock) = get::<Value>(&w.db, "run_clock", "start")?
                && now - clock["monotonic"].as_f64().unwrap_or(now) >= seconds
            {
                break;
            }
        }
        if now >= tick {
            tick = now + 1.;
            if let Some(request) = native.as_ref().and_then(|n| n.request()) {
                w.endpoint.send(&request);
            }
            w.heartbeat();
            if tail.is_none() && !w.world.is_empty() {
                w.reconcile()?;
            }
        }
        if now >= maintenance && tail.is_none() {
            maintenance = now + 60.;
            storage::prune(&w.db)?;
            if let Some(db) = ledger {
                storage::prune(db)?;
            }
        }
        if !busy {
            w.models.wait(&w.endpoint.sock)?;
        }
    }
    Ok(())
}
