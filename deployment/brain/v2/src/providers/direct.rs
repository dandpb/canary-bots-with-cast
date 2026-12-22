use super::{GOOGLE_MODEL, MODEL, Prices, Provider, Transport, json_text};
use crate::{session::Result, tracing};
use reqwest::{blocking::Client, header::HeaderValue};
use serde_json::{Value, json};
use std::{io::Read, time::Duration};

const OPENAI: &str = "https://api.openai.com/v1";
const GOOGLE: &str = "https://generativelanguage.googleapis.com/v1beta";
const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

const CLIENT_ID: &str = concat!("canary-brain-rust/", env!("CARGO_PKG_VERSION"));

/// Preserve the status classes used by both pinned SDKs. The provider error
/// body may echo user credentials or prompts, so never retain its contents.
#[derive(Debug)]
pub(super) struct HttpFailure(pub(super) u16);
impl HttpFailure {
    pub(super) fn kind(&self) -> &'static str {
        match self.0 {
            400 => "BadRequestError",
            401 => "AuthenticationError",
            403 => "PermissionDeniedError",
            404 => "NotFoundError",
            409 => "ConflictError",
            422 => "UnprocessableEntityError",
            429 => "RateLimitError",
            500..=599 => "InternalServerError",
            _ => "APIStatusError",
        }
    }
}
impl std::fmt::Display for HttpFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} (HTTP {})", self.kind(), self.0)
    }
}
impl std::error::Error for HttpFailure {}

impl Provider {
    pub fn openai(key: &str) -> Result<Self> {
        Self::openai_with_slots(key, 3, 1)
    }
    pub fn openai_with_slots(key: &str, fast: usize, planning: usize) -> Result<Self> {
        Self::new(
            Direct::new(key, false)?,
            MODEL,
            Prices::luna(),
            fast,
            planning,
        )
    }
    pub fn google(key: &str) -> Result<Self> {
        Self::new(
            Direct::new(key, true)?,
            GOOGLE_MODEL,
            Prices::google(),
            1,
            1,
        )
    }
}

pub(super) struct Direct {
    client: Client,
    key: HeaderValue,
    google: bool,
    #[cfg(test)]
    pub(super) fixture: Option<String>,
}
impl Direct {
    pub(super) fn new(key: &str, google: bool) -> Result<Self> {
        if key.is_empty() || !key.bytes().all(|c| c.is_ascii_graphic()) {
            return Err("invalid provider credential".into());
        }
        let mut key = if google {
            HeaderValue::from_str(key)?
        } else {
            HeaderValue::from_str(&format!("Bearer {key}"))?
        };
        key.set_sensitive(true);
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()?;
        Ok(Self {
            client,
            key,
            google,
            #[cfg(test)]
            fixture: None,
        })
    }
    pub(super) fn build(
        &self,
        endpoint: &str,
        body: &Value,
        timeout: Duration,
    ) -> Result<reqwest::blocking::Request> {
        let (base, auth) = match (self.google, endpoint) {
            (true, "decisions") => (GOOGLE, "x-goog-api-key"),
            (false, "decisions" | "responses") => (OPENAI, "authorization"),
            _ => return Err("invalid direct endpoint".into()),
        };
        #[cfg(test)]
        let base = self.fixture.as_deref().unwrap_or(base);
        let mut request = self
            .client
            .post(format!("{base}/{endpoint}"))
            .timeout(timeout)
            .header(auth, self.key.clone())
            .header("accept", "application/json")
            .header("user-agent", CLIENT_ID);
        if self.google {
            request = request.header("x-goog-api-client", CLIENT_ID);
        }
        Ok(request.json(body).build()?)
    }
    fn post(
        &self,
        endpoint: &str,
        body: &Value,
        reservation_id: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let mut request = self.build(endpoint, body, timeout)?;
        if !self.google {
            request.headers_mut().insert(
                "x-client-request-id",
                HeaderValue::from_str(reservation_id)?,
            );
        }
        let response = self.client.execute(request).map_err(|e| {
            if e.is_timeout() {
                "provider deadline"
            } else {
                "provider unavailable"
            }
        })?;
        if !response.status().is_success() {
            return Err(HttpFailure(response.status().as_u16()).into());
        }
        let mut bytes = vec![];
        response
            .take(MAX_RESPONSE + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| "provider read error")?;
        if bytes.len() as u64 > MAX_RESPONSE {
            return Err("oversized provider response".into());
        }
        let data = serde_json::from_slice(&bytes).map_err(|_| "invalid provider JSON")?;
        if self.google {
            normalize(data)
        } else {
            Ok(data)
        }
    }
}

impl Transport for Direct {
    fn prepare(&self, endpoint: &str, body: &mut Value) -> Result<()> {
        if self.google {
            if endpoint != "decisions" {
                return Err("Google orders only accept Decisions".into());
            }
            // Only the fixed four-question order classifier can leave this route.
            // Rebuild from the bounded message and allowed IDs; never forward state.
            let state = &body["input"][0]["content"][0]["data"];
            let offered = state["offered"]
                .as_object()
                .ok_or("invalid order context")?;
            let options = body["questions"][3]["choices"]
                .as_array()
                .ok_or("invalid order choices")?;
            let items = options
                .iter()
                .map(|a| json!({"id":a["value"],"action":a["value"],"description":""}))
                .collect::<Vec<_>>();
            let expected = super::orders(
                &json!({"actions":items}),
                state["message"].as_str().ok_or("invalid order")?,
            )?;
            if *body != expected.body || offered.len() != options.len() {
                return Err("unexpected Google order payload".into());
            }
            let mut questions = json!({});
            for question in body["questions"].as_array().ok_or("invalid questions")? {
                let name = question["name"].as_str().ok_or("invalid question")?;
                let mut item = json!({"instructions":question["instructions"],"type":"noul"});
                if question["type"] == "choice" {
                    item["type"] = json!("choice");
                    item["criteria"] = json!(offered);
                }
                questions[name] = item;
            }
            *body = json!({"model":GOOGLE_MODEL,"input":json_text(state),"questions":questions});
        } else if endpoint == "responses"
            && body["max_output_tokens"]
                .as_u64()
                .is_none_or(|n| !(1..=4096).contains(&n))
        {
            return Err("unbounded Responses request".into());
        }
        Ok(())
    }
    fn transmit(
        &self,
        endpoint: &str,
        body: &Value,
        reservation_id: &str,
        timeout: Duration,
    ) -> Result<Value> {
        let mut trace = if self.google {
            tracing::capture("Google decisions", "LLM", &json!({"model":GOOGLE_MODEL}))
        } else {
            tracing::model_call(endpoint, body)
        };
        let result = self.post(endpoint, body, reservation_id, timeout);
        match &result {
            Ok(data) if self.google => trace.output(&json!({"usage":data["usage"]})),
            Ok(data) => trace.output(data),
            Err(_) => trace.error("ProviderError"),
        }
        result
    }
}

pub(super) fn normalize(raw: Value) -> Result<Value> {
    let usage = &raw["usage"];
    let output = usage
        .get("total_output_tokens")
        .map_or(Some(0), Value::as_u64)
        .ok_or("invalid Google output usage")?;
    let mut answers = vec![];
    if let Some(map) = raw["answers"].as_object()
        && map.len() == 4
        && ["plan", "sequence", "actionable", "action"]
            .iter()
            .all(|&name| map.contains_key(name))
    {
        for (name, answer) in map {
            match answer["type"].as_str() {
                Some("noul") => answers
                    .push(json!({"type":"predicate","name":name,"probability":answer["noul"]})),
                Some("choice") => {
                    let probabilities = answer["probabilities"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(k, v)| json!({"value":k,"probability":v}))
                        .collect::<Vec<_>>();
                    answers.push(json!({"type":"choice","name":name,"choice":answer["choice"],"confidence":answer["confidence"],"probabilities":probabilities}));
                }
                _ => {}
            }
        }
    }
    Ok(
        json!({"model":raw.get("model").cloned().unwrap_or_else(||json!(GOOGLE_MODEL)),"answers":answers,
        "usage":{"input_tokens":usage["total_input_tokens"],"output_tokens":output,
        "input_tokens_details":{"cached_tokens":usage.get("total_cached_tokens").cloned().unwrap_or_else(||json!(0))}}}),
    )
}
