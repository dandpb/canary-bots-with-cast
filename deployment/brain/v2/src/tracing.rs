//! Optional, worker-owned Lens tracing. No inference, socket or ledger access.
//! Enter the captured context on a different thread before dispatching its work.
mod export;
#[cfg(test)]
mod tests;

use crate::recording::public_data;
use opentelemetry_proto::tonic::{
    common::v1::{AnyValue, KeyValue, any_value::Value as Field},
    trace::v1::{Span, Status, span::SpanKind, status::StatusCode},
};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{HashSet, VecDeque},
    rc::Rc,
    sync::{Arc, LazyLock, Mutex, Weak, mpsc},
    thread,
    time::{Duration, Instant, SystemTime},
};
use uuid::Uuid;

const ATTRIBUTE_LIMIT: usize = 262_144;
const ACTION_LIMIT: usize = 256;
const ACTION_TIMEOUT: Duration = Duration::from_secs(300);

pub fn payload(value: &Value) -> String {
    static TRACE_KEY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"lens-trace-[A-Za-z0-9_-]+").unwrap());
    let text = public_data(value).to_string();
    TRACE_KEY
        .replace_all(&text, "[redacted]")
        .chars()
        .take(ATTRIBUTE_LIMIT)
        .collect()
}

fn clean(text: &str) -> String {
    static SECRET: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)(?:sk-|lzl_|lens-trace-)[A-Za-z0-9_.-]+|Bearer\s+\S+").unwrap()
    });
    SECRET
        .replace_all(text, "[redacted]")
        .chars()
        .take(ATTRIBUTE_LIMIT)
        .collect()
}

fn attribute(key: &str, value: Field) -> KeyValue {
    KeyValue {
        key: key.into(),
        value: Some(AnyValue { value: Some(value) }),
    }
}
fn string(key: &str, value: &str) -> KeyValue {
    attribute(key, Field::StringValue(clean(value)))
}
fn integer(key: &str, value: i64) -> KeyValue {
    attribute(key, Field::IntValue(value))
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
        .min(u64::MAX as u128) as u64
}

struct Pending {
    id: String,
    bot: u64,
    world: String,
    started: Instant,
    span: Span,
}

struct State {
    sender: Option<mpsc::SyncSender<Span>>,
    pending: VecDeque<Pending>,
    finished: Option<mpsc::Receiver<()>>,
}

impl State {
    fn emit(&self, mut span: Span) {
        if let Some(sender) = &self.sender {
            span.end_time_unix_nano = now().max(span.start_time_unix_nano);
            // A stopped, congested or unavailable collector must never block a decision.
            let _ = sender.try_send(span);
        }
    }
    fn receipt(&self, mut action: Pending, status: &str, result: Option<&Value>) {
        action
            .span
            .attributes
            .push(string("canary.receipt", status));
        if let Some(result) = result {
            action.span.attributes.push(attribute(
                "output.value",
                Field::StringValue(payload(result)),
            ));
        }
        self.emit(action.span);
    }
}
struct Inner {
    bots: HashSet<u64>,
    state: Mutex<State>,
}

#[derive(Clone, Default)]
pub struct Tracer(Option<Arc<Inner>>);

/// Disabled unless the worker was explicitly configured with a valid bot selection.
pub fn configure() -> Tracer {
    export::configure(|name| std::env::var(name).ok()).unwrap_or_default()
}

impl Tracer {
    fn start(bots: HashSet<u64>, export: impl Fn(Vec<u8>) + Send + 'static) -> Self {
        let (sender, input) = mpsc::sync_channel(512);
        let (finished, done) = mpsc::channel();
        if thread::Builder::new()
            .name("brain-otlp".into())
            .spawn(move || {
                export::run(input, export);
                let _ = finished.send(());
            })
            .is_err()
        {
            return Self::default();
        }
        Self(Some(Arc::new(Inner {
            bots,
            state: Mutex::new(State {
                sender: Some(sender),
                pending: VecDeque::new(),
                finished: Some(done),
            }),
        })))
    }
    fn selected(&self, bot: u64) -> Option<&Arc<Inner>> {
        self.0.as_ref().filter(|inner| inner.bots.contains(&bot))
    }

    pub fn decision(&self, bot: u64, kind: &str) -> Capture {
        let Some(inner) = self.selected(bot) else {
            // An unselected nested task cannot inherit a selected outer bot.
            return Capture::inactive();
        };
        Capture::start(
            inner,
            bot,
            &format!("Canary {kind}"),
            "AGENT",
            &json!({"bot":bot,"task":kind}),
            None,
        )
    }

    /// Call after the first approved native send. Retries retain the first submission.
    pub fn begin_action(&self, packet: &Value) {
        let (Some(bot), Some(action), Some(world)) = (
            packet["bot_id"].as_u64(),
            packet["action_id"].as_str(),
            packet["world"].as_str(),
        ) else {
            return;
        };
        let Some(inner) = self.selected(bot) else {
            return;
        };
        let mut span = make_span(
            inner,
            bot,
            packet["candidate_id"].as_str().unwrap_or("native action"),
            "TOOL",
            packet,
            Some(&current()),
        );
        span.attributes.push(string("tool.id", action));
        let Ok(mut state) = inner.state.lock() else {
            return;
        };
        if state.sender.is_none() {
            return;
        }
        let started = Instant::now();
        while state
            .pending
            .front()
            .is_some_and(|old| started.duration_since(old.started) > ACTION_TIMEOUT)
        {
            if let Some(old) = state.pending.pop_front() {
                state.receipt(old, "not_observed", None)
            }
        }
        if state
            .pending
            .iter()
            .any(|old| old.id == action && old.bot == bot && old.world == world)
        {
            return;
        }
        if state.pending.len() >= ACTION_LIMIT
            && let Some(old) = state.pending.pop_front()
        {
            state.receipt(old, "not_observed", None)
        }
        state.pending.push_back(Pending {
            id: action.into(),
            bot,
            world: world.into(),
            started,
            span,
        });
    }

    /// The caller validates the episode. Check identity again before consuming it.
    pub fn action_receipt(&self, packet: &Value) {
        let (Some(bot), Some(action), Some(world), Some(status)) = (
            packet["bot_id"].as_u64(),
            packet["action_id"].as_str(),
            packet["world"].as_str(),
            packet["status"].as_str(),
        ) else {
            return;
        };
        if !matches!(
            status,
            "accepted" | "running" | "completed" | "failed" | "rejected" | "expired" | "cancelled"
        ) {
            return;
        }
        let Some(inner) = self.selected(bot) else {
            return;
        };
        let Ok(mut state) = inner.state.lock() else {
            return;
        };
        if let Some(index) = state
            .pending
            .iter()
            .position(|a| a.id == action && a.bot == bot && a.world == world)
            && let Some(pending) = state.pending.remove(index)
        {
            state.receipt(pending, status, Some(packet));
        }
    }

    pub fn shutdown_bounded(&self) {
        self.finish(Duration::from_secs(2));
    }

    fn finish(&self, timeout: Duration) {
        let Some(inner) = &self.0 else { return };
        let Ok(mut state) = inner.state.lock() else {
            return;
        };
        while let Some(action) = state.pending.pop_front() {
            state.receipt(action, "worker_stopped", None);
        }
        state.sender.take();
        let done = state.finished.take();
        drop(state);
        if let Some(done) = done {
            let _ = done.recv_timeout(timeout);
        }
    }
}

/// A branch of the active trace, transferable without extending the worker lifetime.
#[derive(Clone, Default)]
pub struct Context {
    inner: Weak<Inner>,
    bot: u64,
    trace_id: Vec<u8>,
    span_id: Vec<u8>,
}

// Scopes may finish out of order. Delete exactly the scope that ended, so an
// earlier bot cannot be restored after its task has already returned.
thread_local! {
    static ACTIVE: RefCell<Vec<(Rc<()>, Context)>> = const { RefCell::new(Vec::new()) };
}

pub fn current() -> Context {
    ACTIVE.with(|stack| {
        stack
            .borrow()
            .last()
            .map(|(_, ctx)| ctx.clone())
            .unwrap_or_default()
    })
}

#[must_use]
pub struct Scope(Rc<()>);

impl Context {
    pub fn enter(&self) -> Scope {
        let token = Rc::new(());
        ACTIVE.with(|stack| stack.borrow_mut().push((token.clone(), self.clone())));
        Scope(token)
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        let _ = ACTIVE.try_with(|stack| {
            stack
                .borrow_mut()
                .retain(|(token, _)| !Rc::ptr_eq(token, &self.0))
        });
    }
}

fn make_span(
    inner: &Arc<Inner>,
    bot: u64,
    name: &str,
    kind: &str,
    input: &Value,
    parent: Option<&Context>,
) -> Span {
    let parent = parent.filter(|p| p.bot == bot && p.inner.ptr_eq(&Arc::downgrade(inner)));
    let mut span = Span {
        trace_id: parent
            .map(|p| p.trace_id.clone())
            .unwrap_or_else(|| Uuid::new_v4().as_bytes().to_vec()),
        span_id: Uuid::new_v4().as_bytes()[..8].to_vec(),
        parent_span_id: parent.map(|p| p.span_id.clone()).unwrap_or_default(),
        name: clean(name),
        kind: SpanKind::Internal as i32,
        flags: 1,
        start_time_unix_nano: now(),
        attributes: vec![
            string("openinference.span.kind", kind),
            integer("canary.bot.id", bot as i64),
            attribute("input.value", Field::StringValue(payload(input))),
        ],
        ..Default::default()
    };
    if kind != "TOOL" {
        let agent = if bot == 65045 {
            "Tarshaw".to_owned()
        } else {
            format!("Canary {bot}")
        };
        span.attributes.push(string("agent.name", &agent));
    }
    if kind == "LLM" {
        span.attributes.push(string(
            "llm.model_name",
            input["model"].as_str().unwrap_or_default(),
        ));
    }
    span
}

#[must_use]
pub struct Capture {
    span: Option<Span>,
    context: Context,
    _scope: Scope,
}

impl Capture {
    fn inactive() -> Self {
        let context = Context::default();
        Self {
            span: None,
            _scope: context.enter(),
            context,
        }
    }
    fn start(
        inner: &Arc<Inner>,
        bot: u64,
        name: &str,
        kind: &str,
        value: &Value,
        parent: Option<&Context>,
    ) -> Self {
        let span = make_span(inner, bot, name, kind, value, parent);
        let context = Context {
            inner: Arc::downgrade(inner),
            bot,
            trace_id: span.trace_id.clone(),
            span_id: span.span_id.clone(),
        };
        Self {
            span: Some(span),
            _scope: context.enter(),
            context,
        }
    }
    pub fn context(&self) -> Context {
        self.context.clone()
    }
    pub fn attribute(&mut self, key: &str, value: &str) {
        if let Some(span) = &mut self.span {
            span.attributes.push(string(key, value));
        }
    }
    pub fn output(&mut self, value: &Value) {
        let Some(span) = &mut self.span else { return };
        span.attributes.push(attribute(
            "output.value",
            Field::StringValue(payload(value)),
        ));
        for (field, key) in [
            ("input_tokens", "llm.token_count.prompt"),
            ("output_tokens", "llm.token_count.completion"),
        ] {
            if let Some(count) = value["usage"][field].as_i64().filter(|&n| n >= 0) {
                span.attributes.push(integer(key, count));
            }
        }
    }
    /// Pass the error type, never the message or provider response body.
    pub fn error(&mut self, error_type: &'static str) {
        if let Some(span) = &mut self.span {
            span.status = Some(Status {
                code: StatusCode::Error as i32,
                ..Default::default()
            });
            span.attributes.push(string("error.type", error_type));
        }
    }
}
impl Drop for Capture {
    fn drop(&mut self) {
        if thread::panicking() {
            self.error("Panic");
        }
        if let Some(span) = self.span.take()
            && let Some(inner) = self.context.inner.upgrade()
            && let Ok(state) = inner.state.lock()
        {
            state.emit(span);
        }
    }
}

pub fn capture(name: &str, kind: &str, value: &Value) -> Capture {
    let ctx = current();
    let Some(inner) = ctx.inner.upgrade() else {
        return Capture::inactive();
    };
    Capture::start(&inner, ctx.bot, name, kind, value, Some(&ctx))
}
pub fn model_call(endpoint: &str, body: &Value) -> Capture {
    capture(&format!("OpenAI {endpoint}"), "LLM", body)
}
