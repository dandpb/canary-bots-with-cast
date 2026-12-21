use super::{wire::GatewayTransport, *};
use crate::{ledger, providers::Transport};
use reqwest::header::HeaderMap;
use rusqlite::Connection;
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(2);
const ID: &str = "0123456789abcdef0123456789abcdef";
struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("canary-grants-{}", Uuid::new_v4())))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}
fn mapping() -> GatewayConfiguration {
    serde_json::from_value(json!({
        "alias":"fixture","effective_model":"gpt-6-luna","deployment_id":"pinned",
        "provider":"openai","version":"1.108.0","configuration_sha256":"a".repeat(64),
        "prices":Prices::luna()
    }))
    .unwrap()
}
fn snapshot() -> Value {
    json!({"world":"test","bot":{"id":7},"lease":"secret","messages":["private"],
        "actions":[{"id":"continue","action":"continue","description":"Andar","ttl_ms":1500},
            {"id":"resupply","action":"resupply","description":"Poções 雪 🧪","ttl_ms":5000}]})
}
fn transport(config: &GatewayConfiguration, temp: &Temp) -> GatewayTransport {
    GatewayTransport::new(config, "synthetic", &temp.0).unwrap()
}

#[test]
fn legacy_manifest_and_validation() -> Result<()> {
    let config = mapping();
    config.validate()?;
    let manifest = serde_json::to_value(&config)?;
    assert_eq!(manifest["decision_max_output_tokens"], 256);
    assert_eq!(manifest["decision_api"], "responses");
    for key in [
        "upstream_model",
        "decision_reasoning_effort",
        "decisions_output_nanousd",
    ] {
        assert_eq!(manifest.get(key), Some(&Value::Null));
    }
    for key in [
        "decision_prompt",
        "objective_reasoning_effort",
        "reflection_reasoning_effort",
    ] {
        assert!(manifest.get(key).is_none());
    }
    for change in [
        json!({"unexpected":1}),
        json!({"configuration_sha256":"A".repeat(64)}),
        json!({"alias":"*"}),
        json!({"version":"x\nheader"}),
        json!({"provider":""}),
        json!({"base_url":"http://untrusted.invalid/v1"}),
        json!({"base_url":"https://user:pwd@gateway"}),
        json!({"base_url":"https://gateway?q=1"}),
        json!({"base_url":"https://gateway#x"}),
        json!({"base_url":"https://gateway/admin"}),
        json!({"decision_api":"decisions"}),
        json!({"decisions_output_nanousd":-1}),
        json!({"decision_api":"decisions","decisions_output_nanousd":1}),
        json!({"decision_max_output_tokens":255}),
        json!({"decision_max_output_tokens":4097}),
        json!({"decision_max_output_tokens":256.0}),
        json!({"decision_max_output_tokens":"256"}),
        json!({"decision_max_output_tokens":512,"provider":"gemini"}),
        json!({"decision_reasoning_effort":"low","reasoning":true}),
        json!({"decision_reasoning_effort":"unbounded"}),
        json!({"reflection_reasoning_effort":"medium"}),
        json!({"objective_reasoning_effort":"low","effective_model":"other"}),
        json!({"objective_reasoning_effort":"low","upstream_model":"openai/other"}),
    ] {
        let mut candidate = manifest.clone();
        candidate
            .as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        if let Ok(c) = serde_json::from_value::<GatewayConfiguration>(candidate) {
            assert!(c.validate().is_err(), "{change}");
        }
    }
    assert!(config.provider("", Path::new("/unused")).is_err());
    assert!(config.provider("fixture", Path::new("relative")).is_err());
    let d2 = GatewayConfiguration::decision2(&config.configuration_sha256)?;
    assert_eq!(d2.prices, Prices::google());
    assert_eq!(d2.decision_api, "decisions");
    Ok(())
}

#[test]
fn decisions_use_text_before_reservation_and_keep_observation_private() -> Result<()> {
    let mut config = mapping();
    config.decision_api = "decisions".into();
    config.decisions_output_nanousd = Some(0);
    let temp = Temp::new();
    let t = transport(&config, &temp);
    let memory = json!({"name":"ação 雪","score":0.75});
    let mut req = config.decision(&snapshot(), &memory, WAIT)?;
    assert_eq!(req.endpoint, "decisions");
    assert_eq!(req.body["model"], config.alias);
    t.prepare(req.endpoint, &mut req.body)?;
    let part = &req.body["input"][0]["content"][0];
    assert_eq!(part["type"], "input_text");
    assert!(part.get("data").is_none());
    let context: Value = serde_json::from_str(part["text"].as_str().unwrap())?;
    assert_eq!(context["experience"], memory);
    assert!(context.get("actions").is_none());
    assert!(!req.body.to_string().contains("secret"));
    assert!(!req.body.to_string().contains("private"));
    assert!(!temp.0.exists());
    Ok(())
}

#[test]
fn response_controls_are_task_specific() -> Result<()> {
    let mut config = mapping();
    config.decision_max_output_tokens = 4096;
    config.decision_prompt = "priorities".into();
    config.decision_reasoning_effort = Some("xhigh".into());
    config.objective_reasoning_effort = Some("none".into());
    config.reflection_reasoning_effort = Some("low".into());
    let temp = Temp::new();
    let t = transport(&config, &temp);
    let mut req = config.decision(&snapshot(), &json!({}), WAIT)?;
    assert_eq!(req.endpoint, "responses");
    assert!(req.fast);
    assert_eq!(req.timeout, Duration::from_millis(1500));
    assert_eq!(req.body["max_output_tokens"], 4096);
    let context: Value = serde_json::from_str(req.body["input"].as_str().unwrap())?;
    assert_eq!(context["state"]["mode"], "shadow");
    assert_eq!(context["state"]["bot"]["objective_running"], false);
    assert_eq!(context["state"]["actions"], snapshot()["actions"]);
    assert!(context["state"].get("lease").is_none());
    assert!(context["state"].get("messages").is_none());
    assert_eq!(req.body["instructions"], providers::action_prompt(false));
    t.prepare(req.endpoint, &mut req.body)?;
    assert_eq!(req.body["reasoning"]["effort"], "xhigh");
    let mut body = json!({"model":"fixture","tool_choice":{"type":"function","name":"propose_objective"},
        "max_output_tokens":768,"reasoning":{"effort":"low"}});
    t.prepare("responses", &mut body)?;
    assert_eq!(body["reasoning"]["effort"], "none");
    body["reasoning"] = json!({"effort":"max"});
    t.prepare("responses", &mut body)?;
    assert_eq!(body["reasoning"]["effort"], "max");
    body.as_object_mut().unwrap().remove("tool_choice");
    body["input"] = json!([{"type":"function_call_output"}]);
    t.prepare("responses", &mut body)?;
    assert_eq!(body["reasoning"]["effort"], "low");
    body["input"] = json!("other task");
    t.prepare("responses", &mut body)?;
    assert!(body.get("reasoning").is_none());
    Ok(())
}

#[test]
fn constrained_choices_and_routing_controls() -> Result<()> {
    for provider in ["openai", "anthropic", "gemini"] {
        let mut config = mapping();
        config.provider = provider.into();
        let temp = Temp::new();
        let t = transport(&config, &temp);
        let mut req = config.decision(&snapshot(), &Value::Null, WAIT)?;
        t.prepare(req.endpoint, &mut req.body)?;
        let tool = &req.body["tools"][0];
        let key = if provider == "anthropic" {
            "input_schema"
        } else {
            "parameters"
        };
        assert_eq!(
            tool[key]["properties"]["candidate_id"]["enum"],
            json!(["continue", "resupply"])
        );
        assert_eq!(tool["strict"], true);
        assert_eq!(req.body["parallel_tool_calls"], false);
        for key in [
            "api_key",
            "api_base",
            "model",
            "metadata",
            "fallbacks",
            "num_retries",
            "extra_body",
        ] {
            let mut altered = req.body.clone();
            altered[key] = json!("override");
            assert!(t.prepare(req.endpoint, &mut altered).is_err());
        }
        if provider == "gemini" {
            let mut altered = req.body.clone();
            altered["extra_body"]["extra_body"]["tools"][0]["functionDeclarations"][0]["parametersJsonSchema"]
                ["required"] = json!([]);
            assert!(t.prepare(req.endpoint, &mut altered).is_err());
            req.body["extra_body"]["model"] = json!("other");
            assert!(t.prepare(req.endpoint, &mut req.body).is_err());
        }
        assert!(!temp.0.exists());
    }
    let call = json!({"type":"function_call","name":"choose_action","arguments":r#"{"candidate_id":"resupply"}"#});
    assert_eq!(
        parse_choice(&json!({"output":[{"type":"reasoning"},call]}))?,
        "resupply"
    );
    assert!(parse_choice(&json!({"output":[call,call]})).is_err());
    let mut malformed = call;
    for text in [
        "[]",
        r#"{"candidate_id":1}"#,
        r#"{"candidate_id":"a","other":"b"}"#,
        r#"{"candidate_id":"a","candidate_id":"b"}"#,
    ] {
        malformed["arguments"] = json!(text);
        assert!(parse_choice(&json!({"output":[malformed]})).is_err());
    }
    Ok(())
}

#[test]
fn unspent_grants_are_private_and_removed_on_drop() -> Result<()> {
    let config = mapping();
    let temp = Temp::new();
    let t = transport(&config, &temp);
    let body = json!({"model":"fixture","input":"ação","max_output_tokens":256});
    assert!(t.authorize("responses", &body, "bad", WAIT).is_err());
    assert!(t.authorize("decisions", &body, ID, WAIT).is_err());
    assert!(!temp.0.exists());
    let (request, guard) = t.authorize("responses", &body, ID, WAIT)?;
    let headers = request.headers();
    assert!(headers["authorization"].is_sensitive());
    assert!(headers["x-canary-reservation"].is_sensitive());
    assert_eq!(headers["x-canary-upstream-model"], "openai/gpt-6-luna");
    assert_eq!(headers["x-canary-gateway-version"], "1.108.0");
    let path = fs::read_dir(&temp.0)?.next().unwrap()?.path();
    use std::os::unix::fs::PermissionsExt;
    assert_eq!(fs::metadata(&path)?.len(), 0);
    assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(&temp.0)?.permissions().mode() & 0o777, 0o700);
    assert_eq!(path.extension().unwrap(), "grant");
    drop(guard);
    assert!(!path.exists());
    Ok(())
}

#[test]
fn grant_directory_rejects_links_and_accepts_shared_mount_permissions() -> Result<()> {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let config = mapping();
    let temp = Temp::new();
    fs::create_dir(&temp.0)?;
    fs::set_permissions(&temp.0, fs::Permissions::from_mode(0o770))?;
    let link = temp.0.join("redirect");
    symlink(&temp.0, &link)?;
    let body = json!({"model":"fixture","max_output_tokens":256});
    let redirected = GatewayTransport::new(&config, "synthetic", &link)?;
    let rejected = redirected.authorize("responses", &body, ID, WAIT).is_err();
    fs::remove_file(&link)?;
    assert!(rejected);
    let t = transport(&config, &temp);
    let (_, guard) = t.authorize("responses", &body, ID, WAIT)?;
    assert_eq!(fs::read_dir(&temp.0)?.count(), 1);
    drop(guard);
    assert_eq!(fs::read_dir(&temp.0)?.count(), 0);
    Ok(())
}

/// Exercise the installed proxy contract directly without importing LiteLLM,
/// reading any operator configuration, or opening a socket.
#[test]
fn python_policy_accepts_exact_rust_wire_once_under_concurrency() -> Result<()> {
    let mut config = mapping();
    config.provider = "gemini".into();
    let temp = Temp::new();
    let t = transport(&config, &temp);
    let mut req = config.decision(&snapshot(), &json!({"trace":"á雪🧪"}), WAIT)?;
    t.prepare(req.endpoint, &mut req.body)?;
    let (request, _guard) = t.authorize(req.endpoint, &req.body, ID, WAIT)?;
    let script = r#"
import json, os, sys
from concurrent.futures import ThreadPoolExecutor
from types import SimpleNamespace
sys.path.insert(0, os.path.abspath('../src/canary_brain'))
from gateway_policy import consume_grant, validate_native_tools
body=json.load(sys.stdin)
validate_native_tools(body, sys.argv[3])
ticket, config=sys.argv[1:3]
def consume(payload=body, endpoint='responses', policy=config, reservation=ticket):
    request=SimpleNamespace(headers={'x-canary-reservation':reservation},
                            url=SimpleNamespace(path='/v1/'+endpoint,query=''))
    try:
        consume_grant(request, policy, payload)
    except ValueError:
        return False
    return True
assert not consume(body | {'max_output_tokens':257})
assert not consume(endpoint='decisions')
assert not consume(policy='b'*64)
assert not consume(reservation='a'*32+':1234567890')
with ThreadPoolExecutor(max_workers=8) as pool:
    assert sum(pool.map(lambda _: consume(),range(24))) == 1
assert not consume()
"#;
    let headers = request.headers();
    let mut python = Command::new("python3")
        .args(["-I", "-B", "-c", script])
        .arg(headers["x-canary-reservation"].to_str()?)
        .arg(headers["x-canary-gateway-config"].to_str()?)
        .arg(headers["x-canary-upstream-model"].to_str()?)
        .env_remove("CANARY_GATEWAY_CONFIG")
        .env("CANARY_GRANT_DIR", &temp.0)
        .stdin(Stdio::piped())
        .spawn()?;
    python
        .stdin
        .take()
        .unwrap()
        .write_all(request.body().unwrap().as_bytes().unwrap())?;
    assert!(python.wait()?.success());
    assert_eq!(fs::read_dir(&temp.0)?.count(), 0);
    Ok(())
}

#[test]
fn deployment_pin_and_safe_response_diagnostics() -> Result<()> {
    let mut config = mapping();
    config.upstream_model = Some(config.upstream());
    let temp = Temp::new();
    let t = transport(&config, &temp);
    let body = json!({"max_output_tokens":256,"reasoning":{"effort":"none"}});
    let mut headers = HeaderMap::new();
    headers.insert("x-litellm-model-id", "pinned".parse()?);
    headers.insert("x-litellm-call-id", "call-id".parse()?);
    for name in ["fixture", "gpt-6-luna", "openai/gpt-6-luna", "foreign"] {
        let raw = json!({"model":name,"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[]});
        let reply = t.normalize("responses", &body, &headers, raw)?;
        assert_eq!(reply["model"] == "fixture", name != "foreign");
        let diag = &reply["gateway"];
        assert_eq!(diag["response_status"], "incomplete");
        assert_eq!(diag["incomplete_reason"], "max_output_tokens");
        assert_eq!(diag["function_call_count"], 0);
        assert_eq!(diag["sent_max_output_tokens"], 256);
        assert_eq!(diag["sent_reasoning_effort"], "none");
        assert_eq!(diag["request_id"], "call-id");
    }
    headers.append("x-litellm-model-id", "other".parse()?);
    let raw = json!({"model":"fixture","gateway":{"deployment_id":"pinned"},"status":"private",
        "incomplete_details":{"reason":"private"},"output":[{"type":"function_call","name":"choose_action","arguments":"private"}]});
    let reply = t.normalize("responses", &body, &headers, raw)?;
    assert_eq!(reply["model"], Value::Null);
    assert_eq!(reply["gateway"]["single_choose_action"], true);
    assert!(!reply["gateway"].to_string().contains("private"));
    Ok(())
}

struct Offline(GatewayTransport);
impl Transport for Offline {
    fn prepare(&self, endpoint: &str, body: &mut Value) -> Result<()> {
        self.0.prepare(endpoint, body)
    }
    fn transmit(&self, endpoint: &str, body: &Value, id: &str, timeout: Duration) -> Result<Value> {
        let (_, _guard) = self.0.authorize(endpoint, body, id, timeout)?;
        let mut headers = HeaderMap::new();
        headers.insert("x-litellm-model-id", "other".parse()?);
        self.0.normalize(
            endpoint,
            body,
            &headers,
            json!({
                "model":"fixture","usage":{"input_tokens":10,"output_tokens":1}
            }),
        )
    }
}

#[test]
fn cap_denial_never_issues_grant_and_wrong_deployment_settles_before_rejection() -> Result<()> {
    let mut db = Connection::open_in_memory()?;
    ledger::init(&db)?;
    db.execute_batch("CREATE TABLE records(kind TEXT,key TEXT,data TEXT,PRIMARY KEY(kind,key))")?;
    let config = mapping();
    let temp = Temp::new();
    let provider = Provider::new(
        Offline(transport(&config, &temp)),
        &config.alias,
        config.prices.clone(),
        3,
        1,
    )?;
    let req = config.decision(&snapshot(), &Value::Null, WAIT)?;
    let denied = provider
        .request_for_run(&mut db, req.clone(), "test", Some(1))
        .unwrap_err();
    assert_eq!(denied.to_string(), "run_exceeded");
    assert!(!temp.0.exists());
    let rejected = provider.request(&mut db, req).unwrap_err();
    assert!(rejected.to_string().contains("model"));
    assert_eq!(fs::read_dir(&temp.0)?.count(), 0);
    let billed: (i64, i64) = db.query_row("SELECT COUNT(*),SUM(spent) FROM requests", [], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    assert_eq!(billed, (1, 1500));
    ledger::audit(&db)?;
    Ok(())
}
