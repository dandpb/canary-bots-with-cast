use super::*;

/// Build the two explicitly synthetic viewer histories without game actions.
pub fn demo(path: &Path) -> std::result::Result<Vec<String>, String> {
    let store = RecordingStore::open(path)?;
    let mut ids = Vec::new();
    for (k, name) in ["native-fixture", "model-fixture"].into_iter().enumerate() {
        let id = format!("demo:{name}");
        store.begin(&json!({"run_id":id,"bot_id":7,"lineage":"demo:7","provider":"fake","model":name,
            "participant":name,"scenario":"synthetic-viewer-fixture","memory_mode":"frozen","initial_sha256":"0".repeat(64),"synthetic":true,"sample_ms":10000}))?;
        let append = |i: usize, key: String, kind: &str, data: Value| {
            store.append(&json!({"run":id,"key":key,"kind":kind,"segment":"demo","t_ms":i*10000,"wall":1800000000.0+(i*10) as f64,"data":data}))
        };
        for i in 0..=60 {
            let xp = 4200 + i * (70 + k * 20);
            append(
                i,
                format!("sample:{i}"),
                "sample",
                json!({"world":"synthetic","bot":{"id":7,"name":"Bot de demonstração","level":8+usize::from(i>=35-k*5),
                "vocation":4,"state":"HUNTING","position":[32340+i/2,32220+i%20,7+usize::from(i>15&&i<40)],"health":100-i%15,
                "mana":80,"potions":40-i/8,"xp":xp,"objective":if i<45{"hunt"}else{"resupply"},"alive":true}}),
            )?;
            if i == 35 - k * 5 {
                append(i, "level".into(), "level", json!({"from":8,"to":9,"xp":xp}))?
            }
            if i == 10 || i == 45 {
                append(
                    i,
                    format!("decision:{i}"),
                    "decision",
                    json!({"decision_id":format!("d{i}"),"phase":"selected","proposed":"hunt:a","selected":"hunt:a","source":"synthetic-fixture"}),
                )?
            }
        }
        append(
            60,
            "native".into(),
            "lifecycle",
            json!({"world":"synthetic","deaths":0,"phase":"alive"}),
        )?;
        store.finish(&id, "completed")?;
        ids.push(id);
    }
    Ok(ids)
}
pub fn evaluate_decisions(rows: &[Value], live: bool, config: Option<&Path>) -> Result<Value> {
    if !(1..=100).contains(&rows.len()) {
        return Err("provide one to 100 decision fixtures".into());
    }
    let mut bots = BTreeSet::new();
    let hash = digest(&json!(rows));
    let mut normalized = rows.to_vec();
    for row in &mut normalized {
        let o: crate::Observation = serde_json::from_value(row["observation"].clone())?;
        if !o.valid() {
            return Err("invalid decision observation".into());
        }
        bots.insert(o.bot.id);
        row["observation"] = serde_json::to_value(o)?;
    }
    if !live {
        return Ok(
            json!({"mode":"offline-fake","decisions":decisions(&normalized,|_,_,_|Ok("continue".into()))}),
        );
    }
    if bots.len() > 3 {
        return Err("at most three recorded bots".into());
    }
    let cfg = crate::runtime_config::load(config.ok_or("live decisions require --worker-config")?)?;
    if cfg["provider"] != "litellm"
        || [
            "gateway",
            "budget_file",
            "recording",
            "credential_file",
            "run_cap_nanousd",
        ]
        .iter()
        .any(|k| cfg[k].is_null())
    {
        return Err(
            "live decisions require LiteLLM, recording, shared ledger and explicit run cap".into(),
        );
    }
    live_decisions(&normalized, bots, cfg, hash)
}
fn decisions(
    rows: &[Value],
    mut decide: impl FnMut(u64, &Value, &Value) -> Result<String>,
) -> Vec<Value> {
    let mut result = Vec::new();
    for row in rows {
        let o = &row["observation"];
        let bot = o["bot"]["id"].as_u64().unwrap_or_default();
        let start = Instant::now();
        let mut data = match decide(bot, o, row.get("memory").unwrap_or(&json!({}))) {
            Ok(choice) => {
                let valid = o["actions"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v["id"] == choice));
                json!({"choice":choice,"valid":valid,"expected":row["expected"],"matches_expected":row.get("expected").map(|v|v==&choice)})
            }
            Err(err) => {
                if let Some(sql) = err.downcast_ref::<rusqlite::Error>() {
                    let mut failure =
                        json!({"error_type":"DatabaseError","stage":"decision_fixture"});
                    if let Some(code) = sql.sqlite_error() {
                        failure["sqlite_errorcode"] = json!(code.extended_code);
                    }
                    json!({"valid":false,"error":"DatabaseError","sqlite_failure":failure})
                } else {
                    json!({"valid":false,"error":"ProviderError"})
                }
            }
        };
        data["bot_id"] = json!(bot);
        data["elapsed_ms"] =
            json!((start.elapsed().as_secs_f64() * 1000.).round_ties_even() as u64);
        data["scope"] = json!("decision_only_no_counterfactual_xp_or_survival");
        result.push(data);
    }
    result
}
fn live_decisions(rows: &[Value], bots: BTreeSet<u64>, cfg: Value, hash: String) -> Result<Value> {
    let gw = &cfg["gateway"];
    let uid = Uuid::new_v4().simple().to_string();
    let mut manifests = Vec::new();
    let mut ids = BTreeMap::new();
    for bot in bots {
        let id = format!("decisions:{uid}:{bot}");
        manifests.push(json!({"run_id":id,"bot_id":bot,"lineage":format!("decision-fixture:{bot}"),
            "experiment":format!("decision-fixtures:{uid}"),"scenario":"recorded-decisions-real-inference",
            "participant":gw["alias"],"model":gw["effective_model"],"provider":gw["provider"],"memory_mode":"frozen","synthetic":true,"initial_sha256":hash}));
        ids.insert(bot, id);
    }
    let path = Path::new(
        cfg["recording"]["path"]
            .as_str()
            .ok_or("missing recording path")?,
    );
    let budget = Path::new(cfg["budget_file"].as_str().ok_or("missing ledger")?);
    if !budget.is_file() {
        return Err("shared ledger required".into());
    }
    let mut db = crate::storage::open(budget)?;
    let grants = std::env::var_os("CANARY_GRANT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            budget
                .parent()
                .unwrap_or(Path::new("."))
                .join("gateway-grants")
        });
    let routes = crate::providers::Routes::new(&cfg, &grants, 1, 1)?;
    let mut recorder = crate::recording::Recorder::new(&cfg["recording"], &manifests)?;
    let rows = decisions(rows, |bot, o, memory| {
        let decision = Uuid::new_v4().simple().to_string();
        let mut snapshot = o.clone();
        if let Some(obj) = snapshot.as_object_mut() {
            obj.remove("lease");
            obj.remove("messages");
        }
        let requested = json!({"decision_id":decision,"phase":"requested","observation":snapshot,"memory":memory});
        if !recorder.emit(bot, "decision", requested, None) {
            return Err("recorder failed".into());
        }
        let mut emit = |data: Value| {
            let key = format!(
                "request:{}:{}",
                data["request_id"].as_str().unwrap_or_default(),
                data["phase"].as_str().unwrap_or_default()
            );
            if recorder.emit(bot, "request", data, Some(&key)) {
                Ok(())
            } else {
                Err("request recording failed".into())
            }
        };
        let mut ctx = crate::providers::Context {
            cancelled: None,
            deadline: None,
            db: &mut db,
            run_id: &ids[&bot],
            decision_id: &decision,
            record: Some(&mut emit),
        };
        let choice = routes.decide(&mut ctx, o, memory)?;
        if !recorder.emit(
            bot,
            "decision",
            json!({"decision_id":decision,"phase":"model_proposed","candidate":choice}),
            None,
        ) {
            return Err("recorder failed".into());
        }
        Ok(choice)
    });
    let ok = recorder.close(Duration::from_secs(10)) && recorder.failure().is_none();
    let store = RecordingStore::open(path)?;
    for (bot, id) in &ids {
        let valid = ok
            && rows
                .iter()
                .filter(|r| r["bot_id"] == *bot)
                .all(|r| r["valid"] == true);
        store.finish(id, if valid { "completed" } else { "failed" })?;
    }
    if !ok {
        return Err("recording did not close cleanly".into());
    }
    Ok(
        json!({"mode":"real-inference-on-recorded-inputs-no-game-actions","runs":ids.into_values().collect::<Vec<_>>(),"decisions":rows}),
    )
}
