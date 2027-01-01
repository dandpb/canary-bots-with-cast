//! Constructor for validated runtime configuration. No network probes on startup.
use super::*;
use crate::{
    combined,
    gateway::{self, GatewayConfiguration},
    runtime_config::read_credential,
};
use std::path::Path;

pub struct Routes {
    primary: Option<Provider>,
    split: Option<Provider>,
    gateway: Option<GatewayConfiguration>,
    orders: Option<(String, Provider)>,
    timeout: Duration,
    run_cap: Option<i64>,
    combined: bool,
}

impl Routes {
    pub fn new(
        config: &Value,
        grant_dir: &Path,
        fast_slots: usize,
        planning_slots: usize,
    ) -> Result<Self> {
        let monthly = config
            .get("monthly_usd")
            .map_or(Some(50), Value::as_i64)
            .filter(|n| (1..=50).contains(n))
            .ok_or("invalid monthly budget")?
            * 1_000_000_000;
        let timeout = config
            .get("decision_timeout")
            .map_or(Some(1.2), Value::as_f64)
            .filter(|n| (0.1..=30.0).contains(n))
            .ok_or("invalid decision timeout")?;
        let mode = config["provider"].as_str().unwrap_or("openai");
        let mut routes = Self {
            primary: None,
            split: None,
            gateway: None,
            orders: None,
            timeout: Duration::from_secs_f64(timeout),
            run_cap: config["run_cap_nanousd"].as_i64(),
            combined: config["brain_policy"] == "combined",
        };
        if !config["run_cap_nanousd"].is_null()
            && (routes.run_cap.is_none_or(|n| n <= 0) || config["recording"].is_null())
        {
            return Err("invalid run budget".into());
        }
        let order = &config["decision2"];
        let order_mode = if !order.is_null() {
            if !config["recording"].is_null() || config["benchmark_supervision"] == true {
                return Err("Decision 2 unavailable for benchmarks".into());
            }
            Some(
                order["mode"]
                    .as_str()
                    .filter(|m| matches!(*m, "active" | "shadow"))
                    .ok_or("invalid Decision 2 mode")?,
            )
        } else {
            None
        };
        let read = |name: &str| -> Result<String> {
            let path = config["credential_file"]
                .as_str()
                .ok_or("missing credential file")?;
            Ok(read_credential(Path::new(path), name)?)
        };
        match mode {
            "fake" | "native" => {
                if routes.combined || order_mode.is_some() {
                    return Err("invalid offline policy".into());
                }
            }
            "openai" => {
                if !config["gateway"].is_null()
                    || !config["responses_gateway"].is_null()
                    || !order["configuration_sha256"].is_null()
                {
                    return Err("unexpected gateway mapping".into());
                }
                routes.primary = Some(
                    Provider::openai_with_slots(
                        &read("OPENAI_API_KEY")?,
                        fast_slots,
                        planning_slots,
                    )?
                    .with_monthly_cap(monthly)?,
                );
                if let Some(mode) = order_mode {
                    routes.orders = Some((
                        mode.to_owned(),
                        Provider::google(&read("GEMINI_API_KEY")?)?.with_monthly_cap(monthly)?,
                    ));
                }
            }
            "litellm" => {
                let primary: GatewayConfiguration =
                    serde_json::from_value(config["gateway"].clone())?;
                let key = read("LITELLM_API_KEY")?;
                let build = |c: &GatewayConfiguration| {
                    c.provider_with_slots(&key, grant_dir, fast_slots, planning_slots)?
                        .with_monthly_cap(monthly)
                };
                routes.primary = Some(build(&primary)?);
                if !config["responses_gateway"].is_null() {
                    let split: GatewayConfiguration =
                        serde_json::from_value(config["responses_gateway"].clone())?;
                    if primary.decision_api != "decisions" || split.decision_api != "responses" {
                        return Err("invalid split gateway".into());
                    }
                    routes.split = Some(build(&split)?);
                }
                if let Some(mode) = order_mode {
                    if primary.decision_api != "decisions" {
                        return Err("Decision 2 requires Decisions".into());
                    }
                    let mapping = GatewayConfiguration::decision2(
                        order["configuration_sha256"]
                            .as_str()
                            .ok_or("missing gateway pin")?,
                    )?;
                    routes.orders = Some((
                        mode.to_owned(),
                        mapping
                            .provider_with_slots(&key, grant_dir, 1, 1)?
                            .with_monthly_cap(monthly)?,
                    ));
                }
                routes.gateway = Some(primary);
            }
            _ => return Err("unknown provider".into()),
        }
        Ok(routes)
    }

    pub fn orders_mode(&self) -> Option<&str> {
        self.orders.as_ref().map(|(mode, _)| mode.as_str())
    }
    pub fn orders(
        &self,
        ctx: &mut Context<'_>,
        snapshot: &Value,
        message: &Value,
        authorized: bool,
    ) -> Result<Option<Value>> {
        self.orders_with_previous(ctx, snapshot, message, authorized, None)
    }

    /// A shadow classification can report agreement but cannot return an action.
    pub fn orders_with_previous(
        &self,
        ctx: &mut Context<'_>,
        snapshot: &Value,
        message: &Value,
        authorized: bool,
        previous: Option<&str>,
    ) -> Result<Option<Value>> {
        let Some((mode, provider)) = &self.orders else {
            return Ok(None);
        };
        if !authorized || message["channel"] != "brain" {
            return Ok(None);
        }
        let Some(text) = message["text"].as_str() else {
            return Ok(None);
        };
        let Ok(request) = orders(snapshot, text) else {
            return Ok(None);
        };
        // Use the existing worker event channel. Diagnostics cannot change routing.
        let trace = |ctx: &mut Context<'_>, status: &str, candidate: Option<&str>| {
            if !ctx.run_id.is_empty()
                && let Some(record) = ctx.record.as_mut()
            {
                let _ = record(json!({"phase":"decision2","mode":mode,"status":status,
                    "decision_id":ctx.decision_id,"candidate":candidate,"world":snapshot["world"],
                    "observation_sequence":snapshot["sequence"]}));
            }
        };
        trace(ctx, "requested", None);
        let data = match provider.send(ctx, request, self.run_cap) {
            Ok(data) => data,
            Err(e) if matches!(e.to_string().as_str(), "budget_exceeded" | "run_exceeded") => {
                trace(ctx, "budget_exceeded", None);
                if mode == "active" {
                    return Err(e);
                }
                eprintln!("Decision 2 shadow budget unavailable");
                return Ok(None);
            }
            Err(_) => {
                trace(ctx, "unavailable", None);
                eprintln!("Decision 2 {mode} unavailable");
                return Ok(None);
            }
        };
        let Some(route) = crate::dialogue::parse(snapshot, text, &data, true) else {
            trace(ctx, "deferred", None);
            eprintln!("Decision 2 {mode} deferred");
            return Ok(None);
        };
        if mode == "shadow" {
            let verdict = if previous == route["candidate_id"].as_str() {
                "agree"
            } else {
                "differ"
            };
            trace(ctx, verdict, route["candidate_id"].as_str());
            eprintln!("Decision 2 shadow {verdict}");
            return Ok(None);
        }
        trace(ctx, "proposed", route["candidate_id"].as_str());
        eprintln!("Decision 2 active proposal");
        Ok(Some(route))
    }

    pub fn decide(
        &self,
        ctx: &mut Context<'_>,
        snapshot: &Value,
        memory: &Value,
    ) -> Result<String> {
        let Some(provider) = &self.primary else {
            return Ok("continue".into());
        };
        let narrowed;
        let snapshot = if self.combined {
            match combined::decision(combined::Policy::Combined, snapshot, memory)? {
                combined::Decision::Local(choice) => return Ok(choice),
                combined::Decision::Standard(state) => {
                    narrowed = state;
                    &narrowed
                }
                combined::Decision::Request(_) => return Err("unexpected combined request".into()),
            }
        } else {
            snapshot
        };
        let items = candidates(snapshot)?;
        if let [only] = items {
            return Ok(only["id"].as_str().ok_or("missing action ID")?.to_owned());
        }
        let request = if let Some(mapping) = &self.gateway {
            mapping.decision(snapshot, memory, self.timeout)?
        } else {
            decision(snapshot, memory, self.timeout)?
        };
        let api = request.endpoint;
        let data = provider.send(ctx, request, self.run_cap)?;
        let offered = |choice: &str| items.iter().any(|a| a["id"] == choice);
        if api == "responses" {
            let choice = gateway::parse_choice(&data)?;
            if offered(&choice) {
                return Ok(choice);
            }
        } else if let Some(choice) = data["answers"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|item| item["type"] == "choice" && item["name"] == "action")
            .filter_map(|item| item["choice"].as_str())
            .find(|choice| offered(choice))
        {
            return Ok(choice.into());
        }
        Err("unavailable action".into())
    }

    pub fn dialogue(
        &self,
        ctx: &mut Context<'_>,
        snapshot: &Value,
        text: &str,
        authorized: bool,
        history: &[Value],
    ) -> Result<Option<Value>> {
        let Some(provider) = &self.primary else {
            return Ok(None);
        };
        if !authorized || crate::dialogue::signals(text) != (false, false) {
            return Ok(None);
        }
        if self.combined
            && let Some(answer) = combined::route_dialogue(snapshot, text, authorized, None)
        {
            return Ok(Some(answer));
        }
        if self
            .gateway
            .as_ref()
            .is_some_and(|g| g.decision_api != "decisions")
        {
            return Ok(None);
        }
        let items = candidates(snapshot)?;
        if items.len() < 2 || items.iter().all(|a| a["action"] == "continue") {
            return Ok(None);
        }
        let data = provider.send(
            ctx,
            dialogue(snapshot, text, history, self.timeout)?,
            self.run_cap,
        )?;
        let standard = crate::dialogue::parse(snapshot, text, &data, false);
        if self.combined {
            return Ok(combined::route_dialogue(
                snapshot,
                text,
                authorized,
                standard.as_ref(),
            ));
        }
        Ok(standard)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn converse(
        &self,
        ctx: &mut Context<'_>,
        snapshot: &Value,
        text: &str,
        authorized: bool,
        memory: &[Value],
        task: Task,
        deep: bool,
    ) -> Result<Value> {
        let Some(provider) = self.split.as_ref().or(self.primary.as_ref()) else {
            return fake(snapshot, text, authorized);
        };
        let mut request = converse(snapshot, text, authorized, memory, task, deep)?;
        let memory = json!(memory);
        let adapter = combined::Dialogue {
            snapshot,
            text,
            memory: &memory,
            authorized,
            deep,
            internal: task != Task::Player,
        };
        let allowed =
            request.body["tools"][0]["parameters"]["properties"]["candidate_id"]["enum"].clone();
        if self.combined {
            adapter.prepare(&mut request.body)?;
        }
        let effort = request.body["reasoning"]["effort"].clone();
        let options = allowed
            .as_array()
            .ok_or("missing options")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        let response = provider.send(ctx, request, self.run_cap)?;
        let mut result = proposal(&response, &options)?;
        result["effort"] = effort;
        if self.combined {
            return Ok(adapter.guard(result)?);
        }
        Ok(result)
    }

    pub fn reflect(
        &self,
        ctx: &mut Context<'_>,
        tool_call: &Value,
        outcome: &Value,
    ) -> Result<String> {
        let provider = self
            .split
            .as_ref()
            .or(self.primary.as_ref())
            .filter(|_| !self.combined)
            .ok_or("reflection disabled")?;
        reflection(&provider.send(ctx, reflect(tool_call, outcome)?, self.run_cap)?)
    }
}

fn fake(snapshot: &Value, text: &str, authorized: bool) -> Result<Value> {
    let items = candidates(snapshot)?;
    let lower = text.to_lowercase();
    let mut requested = "continue";
    if authorized {
        if (lower.contains("hunt") || lower.contains("caçar"))
            && let Some(id) = items
                .iter()
                .find(|a| a["action"] == "hunt")
                .and_then(|a| a["id"].as_str())
        {
            requested = id;
        }
        for (word, id) in [
            ("aguard", "hold"),
            ("fique", "hold"),
            ("siga", "follow"),
            ("reabaste", "resupply"),
            ("poc", "resupply"),
            ("recue", "retreat"),
        ] {
            if lower.contains(word) && items.iter().any(|a| a["id"] == id) {
                requested = id;
                break;
            }
        }
    }
    Ok(
        json!({"candidate_id":requested,"reply":format!("Teste: proposta {requested}; aguardando confirmação do jogo."),"effort":"low","tool_call":{}}),
    )
}

#[cfg(test)]
impl Routes {
    pub(super) fn fixture(
        primary: Provider,
        orders: Option<(String, Provider)>,
        combined: bool,
    ) -> Self {
        Self {
            primary: Some(primary),
            split: None,
            gateway: None,
            orders,
            timeout: Duration::from_secs(2),
            run_cap: None,
            combined,
        }
    }
}
