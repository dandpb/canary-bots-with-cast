use super::*;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use prost::Message;

#[test]
fn selected_agent_model_and_first_matching_receipt_share_trace() {
    let (send, recv) = mpsc::channel();
    let traces = Tracer::start(HashSet::from([7]), move |body| {
        let _ = send.send(body);
    });
    let intent = json!({"world":"a","action_id":"test","bot_id":7,"candidate_id":"hunt:1","lease":"private"});
    let mut result = json!({"world":"a","action_id":"test","bot_id":7,"status":"accepted"});
    {
        let mut root = traces.decision(7, "decision");
        {
            let _other = traces.decision(8, "ignored");
            let _discard = model_call("decisions", &json!({"text":"not selected"}));
        }
        let ctx = root.context();
        thread::spawn(move || {
            let _scope = ctx.enter();
            let body = json!({"model":"example","authorization":"private"});
            let mut model = model_call("decisions", &body);
            model.attribute("litellm.call_id", "request1");
            model.output(&json!({
                "usage":{"input_tokens":5, "output_tokens":1},
                "keys":["sk-private", "lens-trace-private"]
            }));
        })
        .join()
        .unwrap();
        traces.begin_action(&intent);
        traces.begin_action(&intent);
        root.output(&json!({"status":"completed"}));
    }
    traces.action_receipt(&json!({"world":"b","action_id":"test","bot_id":7,"status":"failed"}));
    traces.action_receipt(&json!({"world":"a","action_id":"test","bot_id":8,"status":"failed"}));
    traces.action_receipt(&result);
    result["status"] = json!("completed");
    traces.action_receipt(&result);
    traces.shutdown_bounded();
    let spans = collect(recv);
    assert_eq!(spans.len(), 3);
    let agent = spans.iter().find(|s| s.name == "Canary decision").unwrap();
    for child in spans.iter().filter(|s| s.name != "Canary decision") {
        assert_eq!(child.trace_id, agent.trace_id);
        assert_eq!(child.parent_span_id, agent.span_id);
    }
    let model = spans.iter().find(|s| s.name == "OpenAI decisions").unwrap();
    assert_eq!(
        attr(model, "litellm.call_id"),
        Value::String("request1".into())
    );
    assert_eq!(attr(model, "llm.token_count.prompt"), 5);
    assert_eq!(attr(model, "llm.token_count.completion"), 1);
    let tool = spans.iter().find(|s| s.name == "hunt:1").unwrap();
    assert_eq!(attr(tool, "canary.receipt"), "accepted");
    assert!(!format!("{spans:?}").contains("private"));
}

fn attr(span: &Span, key: &str) -> Value {
    match span
        .attributes
        .iter()
        .find(|kv| kv.key == key)
        .and_then(|a| a.value.as_ref())
        .and_then(|a| a.value.as_ref())
    {
        Some(Field::StringValue(s)) => json!(s),
        Some(Field::IntValue(i)) => json!(i),
        _ => Value::Null,
    }
}

fn recorded() -> (Tracer, mpsc::Receiver<Vec<u8>>) {
    let (tx, rx) = mpsc::channel();
    let traces = Tracer::start(HashSet::from([65045]), move |body| {
        let _ = tx.send(body);
    });
    (traces, rx)
}

fn collect(rx: mpsc::Receiver<Vec<u8>>) -> Vec<Span> {
    rx.try_iter()
        .flat_map(|data| {
            let mut decoded = ExportTraceServiceRequest::decode(data.as_slice()).unwrap();
            let resource = &mut decoded.resource_spans[0];
            let scope = resource.scope_spans.pop().unwrap();
            assert_eq!(scope.scope.unwrap().name, "canary_brain");
            assert!(scope.spans.len() <= 32);
            scope.spans
        })
        .collect()
}

#[test]
fn out_of_order_drop_cannot_restore_a_previous_bot() {
    let (traces, rx) = recorded();
    let selected = traces.decision(65045, "one");
    let other = traces.decision(42, "two");
    drop(selected);
    drop(other);
    drop(model_call("responses", &json!({"text":"unattributed"})));
    traces.shutdown_bounded();
    assert_eq!(collect(rx).len(), 1);
}

#[test]
fn masks_private_values_and_bounds_multibyte_payloads() {
    let text = payload(
        &json!({"nested":[{"API_KEY":"private","lease":"private","extra_headers":{"Authorization":"private"}}],
        "text":"Bearer private sk-private lens-trace-private lzl_private"}),
    );
    assert!(!text.contains("private"));
    assert_eq!(
        payload(&json!("\u{1F343}".repeat(300000))).chars().count(),
        ATTRIBUTE_LIMIT
    );
}

#[test]
fn errors_are_types_without_messages_and_invalid_token_counts_are_ignored() {
    let (traces, rx) = recorded();
    {
        let _agent = traces.decision(65045, "dialogue");
        let mut model = capture("Google decisions", "LLM", &json!({"model":"example"}));
        model.error("ProviderError");
        model.output(&json!({"usage":{"input_tokens":-10,"output_tokens":true}}));
    }
    traces.shutdown_bounded();
    let spans = collect(rx);
    let model = &spans[0];
    assert_eq!(attr(model, "agent.name"), "Tarshaw");
    assert_eq!(attr(model, "llm.model_name"), "example");
    assert_eq!(attr(model, "llm.token_count.prompt"), Value::Null);
    assert_eq!(attr(model, "llm.token_count.completion"), Value::Null);
    assert_eq!(attr(model, "error.type"), "ProviderError");
    assert!(model.events.is_empty());
    assert_eq!(
        model.status.as_ref().unwrap().code,
        StatusCode::Error as i32
    );
}

#[test]
fn expiry_capacity_and_shutdown_each_finish_pending_actions_once() {
    let (traces, rx) = recorded();
    for i in 0..ACTION_LIMIT + 1 {
        traces.begin_action(&json!({"bot_id":65045,"world":"w","action_id":i.to_string()}));
    }
    {
        let mut state = traces.0.as_ref().unwrap().state.lock().unwrap();
        assert_eq!(state.pending.len(), ACTION_LIMIT);
        state.pending[0].started -= ACTION_TIMEOUT + Duration::from_secs(1);
    }
    traces.begin_action(&json!({"bot_id":65045,"world":"w","action_id":"new"}));
    traces.shutdown_bounded();
    traces.shutdown_bounded();
    let spans = collect(rx);
    assert_eq!(spans.len(), ACTION_LIMIT + 2);
    assert!(
        spans[..2]
            .iter()
            .all(|s| attr(s, "canary.receipt") == "not_observed")
    );
    assert!(
        spans[2..]
            .iter()
            .all(|s| attr(s, "canary.receipt") == "worker_stopped")
    );
}

#[test]
fn stopped_collector_does_not_block_shutdown_or_producers() {
    let (ready, entered) = mpsc::channel();
    let (release, gate) = mpsc::channel::<()>();
    let traces = Tracer::start(HashSet::from([1]), move |_| {
        let _ = ready.send(());
        let _ = gate.recv_timeout(Duration::from_secs(5));
    });
    for _ in 0..32 {
        drop(traces.decision(1, "first batch"));
    }
    entered.recv_timeout(Duration::from_secs(2)).unwrap();
    for _ in 0..600 {
        drop(traces.decision(1, "fill"));
    }
    let start = Instant::now();
    traces.finish(Duration::from_millis(10));
    drop(release);
    assert!(start.elapsed() < Duration::from_secs(1));
}
