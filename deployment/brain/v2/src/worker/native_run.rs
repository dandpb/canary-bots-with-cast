//! Worker bindings for the one-bot, one-attempt benchmark. The recording is
//! independently checked after closing the writer and before marking success.
use super::*;
use crate::{
    native::TelemetryTail,
    recording::{RecordingStore, ReplayReader},
};

impl Worker {
    fn benchmark_bot(&self) -> u64 {
        number(&self.cfg["bots"][0])
    }

    fn budget_stopped(&self) -> Result<bool> {
        Ok(get::<Value>(&self.db, "budget_stop", &self.benchmark_bot().to_string())?.is_some())
    }
    pub(super) fn telemetry(&mut self, p: Value) -> Result<()> {
        if p["type"] == "telemetry_status" {
            let Some(r) = &mut self.recorder else {
                return Ok(());
            };
            let bot = p["bot_id"].as_u64();
            if bot.is_some_and(|b| {
                !r.manifests.contains_key(&b)
                    || (!self.roster.is_empty() && !self.roster.contains(&b))
            }) {
                return Ok(());
            }
            match native::telemetry_status(&p) {
                Ok(status) => r.native_delivery(&status),
                Err(_) => {
                    for b in r.manifests.keys().copied().collect::<Vec<_>>() {
                        if bot.is_none_or(|id| id == b) {
                            r.native_delivery_error(b, "schema")
                        }
                    }
                }
            }
            return Ok(());
        }
        let mut event = native::telemetry(&p)?;
        let b = number(&event["bot_id"]);
        if event["phase"] != "alive"
            && event["world"] == self.world
            && self.live.get(&b).is_some_and(|l| l.awake)
        {
            self.forget(b)?
        }
        if !self.roster.is_empty() && !self.roster.contains(&b) {
            return Ok(());
        }
        if self.supervised() {
            self.stops.observe(&event, mono())
        }
        if let Some(r) = &mut self.recorder {
            let seq = number(&event["sequence"]);
            let world = text(&event["world"]).to_owned();
            let fields = event.as_object_mut().ok_or("invalid telemetry")?;
            for k in ["version", "type", "world", "sequence", "bot_id"] {
                fields.remove(k);
            }
            r.native_event(b, &world, seq, event);
        }
        Ok(())
    }
}

impl NativeHost for Worker {
    fn now(&self) -> f64 {
        mono()
    }
    fn stops(&mut self) -> &mut Stops {
        &mut self.stops
    }
    fn send(&mut self, packet: Value) {
        self.endpoint.send(&packet);
    }
    fn dispatch(&mut self, packet: Value) -> std::result::Result<(), String> {
        self.packet(packet).map_err(|e| e.to_string())
    }
    fn admit(&mut self, a: &Value) -> std::result::Result<(), String> {
        let b = self.benchmark_bot();
        let recorder = self.recorder.as_mut().ok_or("missing recorder")?;
        let run = recorder
            .manifests
            .get(&b)
            .and_then(|m| m["run_id"].as_str())
            .ok_or("missing run")?
            .to_owned();
        if get::<Value>(&self.db, "native_admission", &run)
            .map_err(|e| e.to_string())?
            .is_some()
        {
            return Err("worker_restart".into());
        }
        recorder.admit_native(a)?;
        put(&self.db, "native_admission", &run, a).map_err(|e| e.to_string())?;
        self.bridge = true;
        Ok(())
    }
    fn set_ready(&mut self) {
        self.closed = false
    }
    fn close_admission(&mut self) {
        self.tasks.clear();
        self.closed = true
    }
    fn freeze_horizon(&mut self, o: &Value) -> bool {
        self.recorder.as_mut().is_some_and(|r| r.freeze_horizon(o))
    }
    fn delivery_invalid(&self) -> bool {
        self.recorder
            .as_ref()
            .is_none_or(|r| r.delivery_invalid.contains(&self.benchmark_bot()))
    }
    fn record(&mut self, kind: &str, data: Value, key: &str) {
        self.emit(self.benchmark_bot(), kind, data, Some(key))
    }
}

fn confirm(w: &Worker, native: &SupervisedNative, tail: &mut TelemetryTail) -> bool {
    let Some(recorder) = w.recorder.as_ref() else {
        return false;
    };
    let b = w.benchmark_bot();
    native.confirmed
        && tail.confirm(
            native.terminal.as_ref(),
            recorder
                .native
                .get(&b)
                .map(|(world, sequence)| (world.as_str(), *sequence)),
            w.delivery_invalid(),
        )
}

/// Return true when the loop should drain. A completed window still requires
/// a matching fence, closed writer and a second check of the committed replay.
pub(super) fn benchmark_step(
    w: &mut Worker,
    native: &mut SupervisedNative,
    tail: &mut Option<TelemetryTail>,
    launched: f64,
) -> Result<bool> {
    let now = mono();
    let b = w.benchmark_bot();
    let mut reason = w.stops.check(now).map(str::to_owned);
    if tail
        .as_ref()
        .is_some_and(|t| t.observation["world"] != w.world)
    {
        reason = Some("world_changed".into())
    }
    if w.stops.start.is_none() && now - launched > 240. {
        reason = Some("startup_timeout".into())
    }
    if matches!(
        reason.as_deref(),
        None | Some("completed" | "deaths_limit" | "stalled" | "proposal_timeout")
    ) && w.budget_stopped()?
    {
        reason = Some("budget_stop".into())
    }
    let r = w.recorder.as_ref().ok_or("missing supervised recorder")?;
    if let Some(failure) = r.failure_with_native(|e| native.only_transport_gap(e))
        && !(failure == "recording_gap" && reason.as_deref() == Some("world_changed"))
    {
        reason = Some(failure.into())
    }
    let Some(mut reason) = reason else {
        return Ok(false);
    };
    let observed = native
        .horizon
        .as_ref()
        .zip(native.admission.as_ref())
        .map(|(h, a)| {
            number(&h["captured_ms"]).saturating_sub(number(&a["captured_ms"])) as f64 / 1000.
        });
    if reason == "completed" {
        if let Some(t) = tail {
            if now >= t.deadline {
                reason = "native_transport_unconfirmed".into()
            } else if confirm(w, native, t) {
                w.emit(b,"lifecycle",json!({"phase":"native_telemetry_tail_confirmed","world":t.observation["world"],"target_captured_ms":t.observation["captured_ms"],"required_sequence":t.required_sequence,"status":t.cutoff}),None);
                reason = "native_finalizing".into()
            } else {
                return Ok(false);
            }
        } else if let (Some(snapshot), Some(deadline), Some(seconds)) =
            (&native.horizon, native.deadline, observed)
        {
            *tail = Some(TelemetryTail::new(snapshot.clone(), deadline));
            w.close_admission();
            if w.freeze_horizon(snapshot) {
                w.emit(b,"lifecycle",json!({"phase":"native_telemetry_tail_wait","world":snapshot["world"],"target_captured_ms":snapshot["captured_ms"],"observed_seconds":seconds}),None);
                return Ok(false);
            }
            reason = "recorder_error".into()
        } else {
            reason = "native_transport_unconfirmed".into()
        }
    }
    let seconds = if tail.is_some() {
        observed
    } else {
        w.stops
            .last
            .zip(w.stops.start)
            .map(|(end, start)| end - start)
    };
    let mut details = json!({"reason":reason,"elapsed_seconds":w.stops.start.map(|s|now-s),"observed_seconds":seconds});
    put(&w.db, "run_stop", "end", &details)?;
    details["phase"] = json!("run_supervisor_stop");
    w.emit(b, "lifecycle", details, None);
    w.close_admission();
    Ok(true)
}

fn append_validation(path: &Path, run: &str, key: &str, kind: &str, mut data: Value) -> Result<()> {
    let end = ReplayReader::open(path)?.run(run)?["duration_ms"]
        .as_i64()
        .and_then(|t| t.checked_add(1))
        .ok_or("invalid duration")?;
    data["phase"] = json!("run_supervisor_stop");
    data["after_flush"] = json!(true);
    RecordingStore::open(path)?.append(&json!({"run":run,"key":key,"segment":"supervisor","t_ms":end,"wall":wall(),"kind":kind,"data":data}))?;
    Ok(())
}

fn durable(path: &Path, run: &str, native: &SupervisedNative) -> Result<bool> {
    let start = Instant::now();
    let reader = ReplayReader::open(path)?;
    if reader.run(run)?["incomplete"] != false {
        return Ok(false);
    }
    let mut evidence = vec![];
    reader.for_each_event(run, |event| {
        if start.elapsed() >= Duration::from_secs(1) {
            return Err("native proof timed out".into());
        }
        let key = text(&event["key"]);
        if matches!(
            key,
            "native-admission" | "horizon-final-sample" | "native-terminal-fence"
        ) || key.starts_with("native:")
            || (event["kind"] == "sample"
                && native
                    .admission
                    .as_ref()
                    .is_some_and(|a| a["observation"]["sequence"] == event["data"]["sequence"]))
        {
            evidence.push(event)
        }
        Ok(())
    })?;
    Ok(native.durable_complete(false, &evidence) && start.elapsed() < Duration::from_secs(1))
}

fn final_check(
    w: &mut Worker,
    native: &mut SupervisedNative,
    tail: Option<&mut TelemetryTail>,
    stop: &AtomicBool,
    path: &Path,
    run: &str,
) -> Result<Option<String>> {
    if w.budget_stopped()? {
        return Ok(Some("budget_stop".into()));
    }
    if stop.load(Ordering::Acquire) {
        return Ok(Some("operator_stop".into()));
    }
    if !tail.is_some_and(|t| confirm(w, native, t)) {
        return Ok(Some("native_transport_unconfirmed".into()));
    }
    let peer = w.endpoint.peer.clone();
    if native.failure.is_some()
        || !native.check_peer(&peer, w)
        || !durable(path, run, native).unwrap_or(false)
        || !native.check_peer(&peer, w)
    {
        return Ok(Some(
            native
                .failure
                .clone()
                .unwrap_or_else(|| "native_transport_unconfirmed".into()),
        ));
    }
    if w.budget_stopped()? {
        return Ok(Some("budget_stop".into()));
    }
    if stop.load(Ordering::Acquire) {
        return Ok(Some("operator_stop".into()));
    }
    Ok(None)
}

pub(super) fn finalize(
    w: &mut Worker,
    native: &mut SupervisedNative,
    mut tail: Option<TelemetryTail>,
    stop: &AtomicBool,
) -> Result<()> {
    w.close_admission();
    let b = w.benchmark_bot();
    let mut ending = if let Some(previous) = get::<Value>(&w.db, "run_stop", "end")? {
        previous
    } else {
        let reason = if w.budget_stopped()? {
            "budget_stop"
        } else {
            "operator_stop"
        };
        let ending = json!({"reason":reason});
        put(&w.db, "run_stop", "end", &ending)?;
        ending
    };
    let recorder = w.recorder.as_mut().ok_or("missing supervised recorder")?;
    let closed = recorder.close(Duration::from_secs(5));
    let path = path(&recorder.config["path"])?.to_owned();
    let run = recorder
        .manifests
        .get(&b)
        .and_then(|m| m["run_id"].as_str())
        .ok_or("missing run")?
        .to_owned();
    let gap = !closed || recorder.health()["shutdown_timed_out"] == true;
    let mut failure = recorder
        .failure_with_native(|e| native.only_transport_gap(e))
        .map(str::to_owned);
    if !closed
        && matches!(
            failure.as_deref(),
            None | Some("native_transport_unconfirmed")
        )
    {
        failure = Some("recorder_error".into())
    }
    if matches!(text(&ending["reason"]), "completed" | "native_finalizing") {
        let changed = w.stops.reason.as_deref() == Some("world_changed")
            || tail
                .as_ref()
                .is_some_and(|t| t.observation["world"] != w.world);
        if changed && matches!(failure.as_deref(), None | Some("recording_gap")) {
            failure = Some("world_changed".into())
        }
        if failure.is_none() {
            failure = final_check(w, native, tail.as_mut(), stop, &path, &run)?
        }
        if failure.is_none() {
            ending["reason"] = json!("completed");
            append_validation(
                &path,
                &run,
                "supervisor-native-qualified",
                "lifecycle",
                ending.clone(),
            )?;
            put(&w.db, "run_stop", "end", &ending)?;
        }
    }
    if let Some(mut failure) = failure {
        if failure == "recording_gap" && ending["reason"] == "world_changed" {
            failure = "world_changed".into()
        }
        ending["reason"] = json!(failure);
        put(&w.db, "run_stop", "end", &ending)?;
        append_validation(
            &path,
            &run,
            "supervisor-final-validation",
            if gap { "gap" } else { "lifecycle" },
            json!({"reason":failure}),
        )?;
    }
    Ok(())
}

#[test]
fn worker_native_datagrams_require_boundary_and_a_durable_seal() {
    use crate::native::tests::{Scratch, admitted, frame, hello, observation, source, watermark};
    use std::thread;
    // No provider, game process or live socket. Native capture time advances
    // thirty minutes in the fixture while the host watchdog runs normally.
    for mode in ["complete", "lost-boundary", "wrong-fence", "world-changed"] {
        let dir = Scratch::new();
        let state = dir.0.join("state.sqlite");
        let replay = dir.0.join("replay.sqlite");
        let peer = UnixDatagram::bind(dir.0.join("server.sock")).unwrap();
        let local = dir.0.join("worker.sock");
        let cfg = json!({"provider":"native","bots":[7],"socket_directory":dir.0,"state_file":state,"run_seconds":10,"benchmark_supervision":true,
            "native_source_revision":source(),"recording":{"namespace":"qa","path":replay,"manifests":[{"bot_id":7,"run_id":"qa:7","lineage":"qa:7","source_revision":source(),"synthetic":true}]}});
        let signal = Arc::new(AtomicBool::new(false));
        let stop = signal.clone();
        let handle = thread::spawn(move || super::run(cfg, stop));
        let deadline = Instant::now() + Duration::from_secs(8);
        let drive = || -> Result<()> {
            while !local.exists() {
                if handle.is_finished() || Instant::now() >= deadline {
                    return Err("worker startup failed".into());
                }
                thread::sleep(Duration::from_millis(5));
            }
            let send = |p: Value| -> Result<()> {
                peer.set_write_timeout(Some(Duration::from_secs(1)))?;
                peer.send_to(&serde_json::to_vec(&p)?, &local)?;
                Ok(())
            };
            let receive = |kind: &str| -> Result<Value> {
                let mut bytes = [0; MAX_PACKET];
                loop {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err("native handshake timeout".into());
                    }
                    peer.set_read_timeout(Some(remaining))?;
                    let len = peer.recv(&mut bytes)?;
                    let p: Value = serde_json::from_slice(&bytes[..len])?;
                    if p["type"] == kind {
                        return Ok(p);
                    }
                }
            };
            send(hello())?;
            let a = receive("telemetry_admit")?;
            let nonce = text(&a["nonce"]);
            if mode != "lost-boundary" {
                send(frame(220, nonce))?
            }
            send(admitted(nonce))?;
            send(frame(221, ""))?;
            if mode != "lost-boundary" {
                send(observation(11, 1801000))?;
                let fence = receive("telemetry_fence")?;
                assert_eq!(fence["admission_nonce"], nonce);
                if mode == "world-changed" {
                    let mut p = hello();
                    p["world"] = json!("other");
                    send(p)?;
                } else {
                    let mut p = watermark(221);
                    p["fence_nonce"] = if mode == "wrong-fence" {
                        json!("wrong")
                    } else {
                        fence["nonce"].clone()
                    };
                    send(p)?;
                }
            }
            while !handle.is_finished() {
                if Instant::now() >= deadline {
                    return Err("supervised worker did not exit".into());
                }
                thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        };
        let result = drive();
        if result.is_err() {
            signal.store(true, Ordering::Release)
        }
        let worker = handle.join().unwrap();
        assert!(
            result.is_ok() && worker.is_ok(),
            "{mode}: {result:?} {worker:?}"
        );
        let db =
            Connection::open_with_flags(state, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let ending = get::<Value>(&db, "run_stop", "end").unwrap().unwrap();
        let reader = ReplayReader::open(&replay).unwrap();
        let events = reader.all_events("qa:7").unwrap();
        let sealed = events
            .iter()
            .any(|e| e["key"] == "supervisor-native-qualified" && e["data"]["after_flush"] == true);
        if mode == "complete" {
            assert_eq!(ending["reason"], "completed", "{ending:?}");
            assert_eq!(ending["observed_seconds"], 1800.);
            assert!(sealed);
        } else {
            assert_ne!(ending["reason"], "completed", "{mode}");
            assert!(!sealed);
            if mode == "world-changed" {
                assert_eq!(ending["reason"], "world_changed")
            }
        }
    }
}
