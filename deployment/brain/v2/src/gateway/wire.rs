use super::{EFFORTS, GatewayConfiguration, choice_schema, lower_hex, native_projection};
use crate::{
    providers::{Transport, json_text},
    recording::digest,
    session::Result,
};
use reqwest::{
    blocking::{Client, Request},
    header::{AUTHORIZATION, HeaderMap, HeaderValue},
};
use serde_json::{Value, json};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Read,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// Kept private: the only public issuer of grants is Provider, after reserve().
pub(super) struct GatewayTransport {
    mapping: GatewayConfiguration,
    client: Client,
    authorization: HeaderValue,
    directory: PathBuf,
}

struct Grant(PathBuf);

impl Grant {
    fn create(
        directory: &Path,
        ticket: &str,
        endpoint: &str,
        config: &str,
        wire: &Value,
    ) -> Result<Self> {
        match DirBuilder::new().mode(0o700).create(directory) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
        // Compose shares a 0770 tmpfs between the worker and proxy. Never
        // grant on a symlink or a volume writable by other users.
        let meta = fs::symlink_metadata(directory)?;
        if !meta.is_dir() || meta.permissions().mode() & 0o002 != 0 {
            return Err("untrusted gateway grant directory".into());
        }
        let hash = digest(&json!([ticket, endpoint, config, wire]));
        let path = directory.join(format!("{hash}.grant"));
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        Ok(Self(path))
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        // The gateway usually consumed the marker already. Expiry remains
        // authoritative on the proxy even after a worker crash.
        let _ = fs::remove_file(&self.0);
    }
}

impl GatewayTransport {
    pub(super) fn new(mapping: &GatewayConfiguration, key: &str, directory: &Path) -> Result<Self> {
        mapping.validate()?;
        if !directory.is_absolute() || key.is_empty() || key.bytes().any(|b| !b.is_ascii_graphic())
        {
            return Err("invalid gateway grant directory or credential".into());
        }
        let mut authorization = HeaderValue::from_str(&format!("Bearer {key}"))?;
        authorization.set_sensitive(true);
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .build()?;
        Ok(Self {
            mapping: mapping.clone(),
            authorization,
            directory: directory.to_owned(),
            client,
        })
    }

    fn controls(&self, body: &mut Value) {
        let m = &self.mapping;
        let tool = &body["tool_choice"];
        let effort = if *tool == json!({"type":"function","name":"choose_action"}) {
            m.decision_reasoning_effort.as_deref()
        } else if *tool == json!({"type":"function","name":"propose_objective"}) {
            match m.objective_reasoning_effort.as_deref() {
                Some(_) if body["reasoning"] == json!({"effort":"max"}) => Some("max"),
                other => other,
            }
        } else if tool.is_null()
            && body["input"]
                .as_array()
                .is_some_and(|items| items.iter().any(|v| v["type"] == "function_call_output"))
        {
            m.reflection_reasoning_effort.as_deref()
        } else {
            None
        };
        if let Some(value) = effort {
            body["reasoning"] = json!({"effort":value});
        } else if !m.reasoning
            && let Some(fields) = body.as_object_mut()
        {
            fields.remove("reasoning");
        }
    }

    /// Flatten only the SDK's single, exact Gemini projection. In particular
    /// extra_body cannot overwrite a model, budget cap, key or routing field.
    fn wire_body(&self, endpoint: &str, body: &Value) -> Result<Value> {
        if !matches!(endpoint, "responses" | "decisions")
            || (endpoint == "decisions" && self.mapping.decision_api != "decisions")
            || body["model"] != self.mapping.alias
            || (endpoint == "responses"
                && !matches!(body["max_output_tokens"].as_i64(), Some(1..=4096)))
            || body
                .as_object()
                .ok_or("invalid gateway body")?
                .keys()
                .any(|key| {
                    !matches!(
                        key.as_str(),
                        "model"
                            | "input"
                            | "instructions"
                            | "max_output_tokens"
                            | "tools"
                            | "tool_choice"
                            | "parallel_tool_calls"
                            | "store"
                            | "reasoning"
                            | "previous_response_id"
                            | "questions"
                            | "extra_body"
                    )
                })
        {
            return Err("gateway request exceeds mapping".into());
        }
        let mut wire = body.clone();
        if let Some(extra) = body.get("extra_body") {
            let schema = &body["tools"][0]["parameters"];
            let options = &schema["properties"]["candidate_id"]["enum"];
            if endpoint != "responses"
                || !self.mapping.upstream().starts_with("gemini/")
                || !options.as_array().is_some_and(|items| {
                    (1..=32).contains(&items.len()) && items.iter().all(Value::is_string)
                })
                || *schema != choice_schema(options)
                || body["tools"]
                    != json!([{"type":"function","name":"choose_action","strict":true,"parameters":schema}])
                || body["tool_choice"] != json!({"type":"function","name":"choose_action"})
                || *extra != json!({"extra_body":native_projection(schema)})
            {
                return Err("invalid Gemini native projection".into());
            }
            wire["extra_body"] = extra["extra_body"].clone();
        }
        Ok(wire)
    }

    pub(super) fn authorize(
        &self,
        endpoint: &str,
        body: &Value,
        reservation_id: &str,
        timeout: Duration,
    ) -> Result<(Request, impl Drop + use<>)> {
        if reservation_id.len() != 32 || !reservation_id.bytes().all(lower_hex) || timeout.is_zero()
        {
            return Err("invalid gateway reservation".into());
        }
        let wire = self.wire_body(endpoint, body)?;
        let expires = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 30;
        let ticket = format!("{reservation_id}:{expires}");
        let mut header = HeaderValue::from_str(&ticket)?;
        header.set_sensitive(true);
        let m = &self.mapping;
        let url = format!("{}/{}", m.base_url.trim_end_matches('/'), endpoint);
        let request = self
            .client
            .post(url)
            .header(AUTHORIZATION, self.authorization.clone())
            .header("X-Canary-Reservation", header)
            .header("X-Canary-Gateway-Config", &m.configuration_sha256)
            .header("X-Canary-Gateway-Version", &m.version)
            .header("X-Canary-Upstream-Model", m.upstream())
            .timeout(timeout)
            .json(&wire)
            .build()?;
        let grant = Grant::create(
            &self.directory,
            &ticket,
            endpoint,
            &m.configuration_sha256,
            &wire,
        )?;
        Ok((request, grant))
    }

    pub(super) fn normalize(
        &self,
        endpoint: &str,
        body: &Value,
        headers: &HeaderMap,
        mut data: Value,
    ) -> Result<Value> {
        if !data.is_object() {
            return Err("invalid gateway response".into());
        }
        let mapping = &self.mapping;
        let header = |name: &str| {
            let mut fields = headers.get_all(name).iter();
            let first = fields.next()?.to_str().ok()?;
            (fields.next().is_none() && first.len() <= 256).then_some(first)
        };
        let deployment = header("x-litellm-model-id");
        let observed = data["model"].as_str();
        let alias = observed == Some(&mapping.alias);
        let matched = alias
            || observed == Some(&mapping.effective_model)
            || (observed.is_some() && observed == mapping.upstream_model.as_deref());
        let valid = matched && deployment == Some(&mapping.deployment_id);
        let mut diag = json!({
            "deployment_id":deployment,"request_id":header("x-litellm-call-id"),
            "version":mapping.version,"observed_model":observed.filter(|v| v.len()<=256),
            "identity_source":if alias {"pinned_gateway_mapping"} else {"provider_response"}
        });
        if endpoint == "responses" {
            diag["sent_reasoning_effort"] = json!(
                body["reasoning"]["effort"]
                    .as_str()
                    .filter(|s| EFFORTS.contains(s))
            );
            diag["sent_max_output_tokens"] = json!(body["max_output_tokens"].as_i64());
            if let Some(
                status @ ("completed" | "failed" | "in_progress" | "cancelled" | "queued"
                | "incomplete"),
            ) = data["status"].as_str()
            {
                diag["response_status"] = json!(status);
            }
            if let Some(
                reason @ ("max_output_tokens" | "max_messages" | "content_filter" | "steered"),
            ) = data["incomplete_details"]["reason"].as_str()
            {
                diag["incomplete_reason"] = json!(reason);
            }
            if let Some(output) = data["output"].as_array() {
                let mut calls = output.iter().filter(|v| v["type"] == "function_call");
                let count = calls.clone().count();
                diag["function_call_count"] = json!(count);
                diag["single_choose_action"] =
                    json!(count == 1 && calls.any(|v| v["name"] == "choose_action"));
            }
        }
        // A 200 is potentially billable even when the deployment was wrong.
        // Keep usage intact. Provider checks identity only after settlement.
        data["effective_model"] = if matched {
            json!(mapping.effective_model)
        } else {
            diag["observed_model"].clone()
        };
        data["model"] = if valid {
            json!(mapping.alias)
        } else {
            Value::Null
        };
        data["gateway"] = diag;
        Ok(data)
    }
}

impl Transport for GatewayTransport {
    fn route_label(&self, _model: &str) -> String {
        format!("{} · LiteLLM", self.mapping.effective_model)
    }

    fn prepare(&self, endpoint: &str, body: &mut Value) -> Result<()> {
        if endpoint == "responses" {
            self.controls(body);
        } else if endpoint == "decisions"
            && let Some(messages) = body.get_mut("input").and_then(Value::as_array_mut)
        {
            for message in messages {
                if let Some(parts) = message.get_mut("content").and_then(Value::as_array_mut) {
                    for part in parts.iter_mut().filter(|v| v["type"] == "input_json") {
                        let data = part
                            .as_object_mut()
                            .and_then(|m| m.remove("data"))
                            .ok_or("invalid Decisions input")?;
                        part["type"] = json!("input_text");
                        part["text"] = json!(json_text(&data));
                    }
                }
            }
        }
        self.wire_body(endpoint, body)?;
        Ok(())
    }

    fn transmit(
        &self,
        endpoint: &str,
        body: &Value,
        reservation_id: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let mut trace = crate::tracing::model_call(endpoint, body);
        let result = (|| -> Result<Value> {
            let (request, grant) = self.authorize(endpoint, body, reservation_id, timeout)?;
            let response = self
                .client
                .execute(request)
                .map_err(|_| "gateway transport failed")?;
            drop(grant);
            if !response.status().is_success() {
                return Err("gateway rejected request".into());
            }
            let headers = response.headers().clone();
            const MAX_REPLY: u64 = 4 * 1024 * 1024;
            let mut bytes = Vec::new();
            response.take(MAX_REPLY + 1).read_to_end(&mut bytes)?;
            if bytes.len() as u64 > MAX_REPLY {
                return Err("gateway response too large".into());
            }
            let data = serde_json::from_slice(&bytes).map_err(|_| "invalid gateway response")?;
            trace.output(&data);
            if let Some(call_id) = headers
                .get("x-litellm-call-id")
                .and_then(|h| h.to_str().ok())
            {
                trace.attribute("litellm.call_id", call_id);
            }
            trace.attribute(
                "canary.gateway.deployment_id",
                headers
                    .get("x-litellm-model-id")
                    .and_then(|h| h.to_str().ok())
                    .unwrap_or_default(),
            );
            self.normalize(endpoint, body, &headers, data)
        })();
        if result.is_err() {
            trace.error("GatewayError");
        }
        result
    }
}
