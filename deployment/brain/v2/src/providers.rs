//! Worker inference boundary. All routes use the caller's shared accounting DB.
//! No provider call holds a write transaction or retries a billable request.
mod builders;
mod direct;
mod router;
pub use builders::*;
pub use router::Routes;

use crate::{ledger, session::Result};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

pub const MODEL: &str = "gpt-6-luna";
pub const GOOGLE_MODEL: &str = "gemini-decision-2";
const MONTH_MAX: i64 = 50_000_000_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Prices {
    pub version: String,
    pub input_nanousd: i64,
    pub cached_nanousd: i64,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub cache_write_nanousd: Option<i64>,
    pub output_nanousd: i64,
}
impl Prices {
    pub fn luna() -> Self {
        Self {
            version: "existing-luna-rates-v1".into(),
            input_nanousd: 100,
            cached_nanousd: 10,
            cache_write_nanousd: Some(125),
            output_nanousd: 500,
        }
    }
    pub fn google() -> Self {
        Self {
            version: "google-decision-2-2026-12".into(),
            input_nanousd: 100,
            cached_nanousd: 100,
            cache_write_nanousd: Some(100),
            output_nanousd: 0,
        }
    }
    pub fn validate(&self) -> Result<()> {
        if !(1..=80).contains(&self.version.chars().count())
            || [
                self.input_nanousd,
                self.cached_nanousd,
                self.cache_write_nanousd.unwrap_or(0),
                self.output_nanousd,
            ]
            .iter()
            .any(|&n| n < 0)
        {
            return Err("invalid prices".into());
        }
        Ok(())
    }
    fn upper(&self, body: &Value) -> Result<i64> {
        let input = self
            .input_nanousd
            .max(self.cached_nanousd)
            .max(self.cache_write_nanousd.unwrap_or(0));
        let output = body
            .get("max_output_tokens")
            .map_or(Some(0), Value::as_u64)
            .ok_or("invalid token limit")?;
        let bytes = json_text(body).len() as u128 + 4096;
        let bound = bytes * input as u128 + output as u128 * self.output_nanousd as u128;
        Ok(bound.max(1).try_into()?)
    }
    fn charge(&self, endpoint: &str, usage: &Value) -> Result<i64> {
        let inputs = usage["input_tokens"]
            .as_u64()
            .filter(|&n| n > 0)
            .ok_or("missing input usage")?;
        let details = &usage["input_tokens_details"];
        if !details.is_null() && !details.is_object() {
            return Err("invalid usage details".into());
        }
        let get = |key: &str| {
            details
                .get(key)
                .map_or(Some(0), Value::as_u64)
                .ok_or("invalid cache usage")
        };
        let (cached, written) = (get("cached_tokens")?, get("cache_write_tokens")?);
        let ordinary = inputs
            .checked_sub(cached)
            .and_then(|n| n.checked_sub(written))
            .ok_or("invalid cache counts")?;
        if written > 0 && self.cache_write_nanousd.is_none() {
            return Err("unpriced cache write".into());
        }
        let output = if endpoint == "responses" {
            usage["output_tokens"]
                .as_u64()
                .ok_or("invalid output usage")?
        } else {
            0
        };
        let spent = ordinary as u128 * self.input_nanousd as u128
            + cached as u128 * self.cached_nanousd as u128
            + written as u128 * self.cache_write_nanousd.unwrap_or(0) as u128
            + output as u128 * self.output_nanousd as u128;
        Ok(spent.try_into()?)
    }
}

#[derive(Clone, Debug)]
pub struct Request {
    pub endpoint: &'static str,
    pub body: Value,
    pub timeout: Duration,
    pub tactical: bool,
    pub fast: bool,
}

pub trait Transport: Send + Sync {
    /// Apply wire-specific transformations before pricing and grant creation.
    fn prepare(&self, _endpoint: &str, _body: &mut Value) -> Result<()> {
        Ok(())
    }
    fn route_label(&self, model: &str) -> String {
        format!("{model} · SDK")
    }
    fn transmit(
        &self,
        endpoint: &str,
        body: &Value,
        reservation_id: &str,
        timeout: Duration,
    ) -> Result<Value>;
}

pub struct Context<'a> {
    /// Recheck worker ownership at the last cancellable boundary.
    pub cancelled: Option<&'a dyn Fn() -> bool>,
    pub deadline: Option<Instant>,
    pub db: &'a mut Connection,
    pub run_id: &'a str,
    pub decision_id: &'a str,
    pub record: Option<&'a mut dyn FnMut(Value) -> Result<()>>,
}

#[derive(Clone, Copy)]
struct Gate<'a> {
    deadline: Instant,
    cancelled: Option<&'a dyn Fn() -> bool>,
}
impl Gate<'_> {
    fn check(self) -> Result<Duration> {
        if self.cancelled.is_some_and(|cancelled| cancelled()) {
            return Err("provider cancelled".into());
        }
        remaining(self.deadline)
    }
}

struct Slots {
    free: Mutex<usize>,
    ready: Condvar,
}
struct Permit<'a>(&'a Slots);
impl Slots {
    fn new(count: usize) -> Self {
        Self {
            free: Mutex::new(count.max(1)),
            ready: Condvar::new(),
        }
    }
    fn acquire(&self, gate: Gate<'_>) -> Result<Permit<'_>> {
        let mut n = self.free.lock().unwrap_or_else(|e| e.into_inner());
        while *n == 0 {
            // Waiting for a long planning call must not retain a cancelled job.
            let wait = gate.check()?;
            let wait = if gate.cancelled.is_some() {
                wait.min(Duration::from_millis(25))
            } else {
                wait
            };
            n = self
                .ready
                .wait_timeout(n, wait)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        remaining(gate.deadline)?;
        *n -= 1;
        Ok(Permit(self))
    }
}
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.ready.notify_one();
    }
}
fn remaining(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| "provider deadline".into())
}
fn month_now() -> String {
    chrono::Utc::now()
        .with_timezone(&chrono_tz::America::Sao_Paulo)
        .format("%Y-%m")
        .to_string()
}

pub struct Provider {
    transport: Box<dyn Transport>,
    model: String,
    prices: Prices,
    fast: Slots,
    planning: Slots,
    monthly_cap: i64,
    backoff: Mutex<HashMap<String, (u8, Instant)>>,
}

fn save(db: &Connection, id: &str, meta: &Value) -> Result<()> {
    db.execute(
        "INSERT INTO records(kind,key,data) VALUES ('request',?1,?2)
        ON CONFLICT(kind,key) DO UPDATE SET data=excluded.data",
        rusqlite::params![id, meta.to_string()],
    )?;
    Ok(())
}

/// Never include exception text, SQL, headers or provider payloads in diagnostics.
fn failure_metadata(
    error: &(dyn std::error::Error + 'static),
    stage: &str,
    expired: bool,
) -> Value {
    let mut result = json!({"stage":stage});
    let kind = if let Some(sql) = error.downcast_ref::<rusqlite::Error>() {
        result["stage"] = json!(match stage {
            "provider.settle" => "store.settle",
            "provider.request_metadata" => "store.put",
            _ => stage,
        });
        if let Some(code) = sql.sqlite_error() {
            result["sqlite_errorcode"] = json!(code.extended_code);
            if let Some(name) = match code.code {
                rusqlite::ErrorCode::DatabaseBusy => Some("SQLITE_BUSY"),
                rusqlite::ErrorCode::DatabaseLocked => Some("SQLITE_LOCKED"),
                rusqlite::ErrorCode::ReadOnly => Some("SQLITE_READONLY"),
                rusqlite::ErrorCode::DiskFull => Some("SQLITE_FULL"),
                rusqlite::ErrorCode::SystemIoFailure => Some("SQLITE_IOERR"),
                rusqlite::ErrorCode::ConstraintViolation => Some("SQLITE_CONSTRAINT"),
                _ => None,
            } {
                result["sqlite_errorname"] = json!(name)
            }
        }
        "OperationalError"
    } else if expired {
        "TimeoutError"
    } else if let Some(http) = error.downcast_ref::<direct::HttpFailure>() {
        result["http_status"] = json!(http.0);
        http.kind()
    } else if stage == "provider.usage" {
        if error.to_string() == "unpriced cache write" {
            "UnpricedCacheWrite"
        } else {
            "TypeError"
        }
    } else if stage == "provider.identity" {
        "ValueError"
    } else {
        "ProviderError"
    };
    result["error_type"] = json!(kind);
    result
}

impl Provider {
    pub fn new(
        transport: impl Transport + 'static,
        model: &str,
        prices: Prices,
        fast_slots: usize,
        planning_slots: usize,
    ) -> Result<Self> {
        prices.validate()?;
        if model.is_empty() {
            return Err("missing model".into());
        }
        Ok(Self {
            transport: Box::new(transport),
            model: model.into(),
            prices,
            fast: Slots::new(fast_slots),
            planning: Slots::new(planning_slots),
            monthly_cap: MONTH_MAX,
            backoff: Mutex::default(),
        })
    }
    pub fn with_monthly_cap(mut self, cap: i64) -> Result<Self> {
        if !(1..=MONTH_MAX).contains(&cap) {
            return Err("invalid monthly cap".into());
        }
        self.monthly_cap = cap;
        Ok(self)
    }
    pub fn request(&self, db: &mut Connection, request: Request) -> Result<Value> {
        self.request_for_run(db, request, "", None)
    }
    pub fn request_for_run(
        &self,
        db: &mut Connection,
        request: Request,
        run_id: &str,
        run_cap: Option<i64>,
    ) -> Result<Value> {
        self.send(
            &mut Context {
                cancelled: None,
                deadline: None,
                db,
                run_id,
                decision_id: "",
                record: None,
            },
            request,
            run_cap,
        )
    }

    pub fn send(
        &self,
        ctx: &mut Context<'_>,
        request: Request,
        run_cap: Option<i64>,
    ) -> Result<Value> {
        let Request {
            endpoint,
            mut body,
            timeout,
            fast,
            tactical,
        } = request;
        if !matches!(endpoint, "responses" | "decisions") || !body.is_object() {
            return Err("invalid provider request".into());
        }
        body["model"] = json!(self.model);
        self.transport.prepare(endpoint, &mut body)?;
        if body["model"] != self.model {
            return Err("model changed before dispatch".into());
        }
        let upper = self.prices.upper(&body)?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let mut record = |mut event: Value| -> Result<()> {
            if let Some(emit) = &mut ctx.record {
                event["request_id"] = json!(id);
                event["decision_id"] = json!(ctx.decision_id);
                event["requested_model"] = json!(self.model);
                event["pricing_version"] = json!(self.prices.version);
                event["endpoint"] = json!(endpoint);
                emit(event)?;
            }
            Ok(())
        };
        let now = Instant::now();
        let deadline = now.checked_add(timeout).ok_or("invalid provider timeout")?;
        let deadline = ctx.deadline.map_or(deadline, |outer| outer.min(deadline));
        let timeout = deadline.saturating_duration_since(now);
        let gate = Gate {
            deadline,
            cancelled: ctx.cancelled,
        };
        gate.check()?;
        let slots = if endpoint == "decisions" || fast {
            &self.fast
        } else {
            &self.planning
        };
        let _permit = slots.acquire(gate)?;
        gate.check()?;
        let key = format!("{endpoint}:tactical");
        let lock = || self.backoff.lock().unwrap_or_else(|e| e.into_inner());
        let blocked = {
            let guard = lock();
            [endpoint, key.as_str()]
                .into_iter()
                .take(if tactical { 2 } else { 1 })
                .find(|scope| {
                    guard
                        .get(*scope)
                        .is_some_and(|(_, until)| Instant::now() < *until)
                })
        };
        if let Some(scope) = blocked {
            record(
                json!({"phase":"skipped","reason":"backoff","backoff_scope":scope,
                "deadline_ms":timeout.as_millis(),"reserved_nanousd":0}),
            )?;
            return Err("provider backoff".into());
        }
        {
            let tx = ctx
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let month = month_now();
            let budget = ledger::budget(&tx, &month)?;
            if upper
                > self
                    .monthly_cap
                    .saturating_sub(budget["spent"].as_i64().ok_or("invalid budget")?)
                    .saturating_sub(budget["reserved"].as_i64().ok_or("invalid budget")?)
            {
                return Err("budget_exceeded".into());
            }
            gate.check()?;
            let result = ledger::reserve(&tx, &id, upper, &month, endpoint, ctx.run_id, run_cap)?;
            if let Some(reason) = result["reason"].as_str() {
                return Err(reason.into());
            }
            gate.check()?;
            tx.commit()?;
        }
        let started = Instant::now();
        let elapsed = || started.elapsed().as_millis();
        let route = self.transport.route_label(&self.model);
        let recorded = record(
            json!({"phase":"reserved","reserved_nanousd":upper,"deadline_ms":timeout.as_millis()}),
        );
        let mut stage = "provider.transmit";
        let mut settled = None;
        // A committed reservation can be released only while this function
        // still owns the request and no transport has seen it. Once transmit
        // starts a late cancellation cannot establish that the charge is zero.
        let recording_failed = recorded.is_err();
        let dispatch_timeout = match recorded.and_then(|()| gate.check()) {
            Ok(wait) => wait,
            Err(error) => {
                let tx = ctx
                    .db
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                ledger::settle(&tx, &id, 0)?;
                tx.commit()?;
                let reason = if recording_failed {
                    "recording"
                } else if error.to_string() == "provider cancelled" {
                    "cancelled"
                } else {
                    "deadline"
                };
                let _ = record(json!({"phase":"skipped","reason":reason,
                    "deadline_ms":timeout.as_millis(),"reserved_nanousd":0,"spent_nanousd":0}));
                return Err(error);
            }
        };
        let result = (|| -> Result<Value> {
            let data = self
                .transport
                .transmit(endpoint, &body, &id, dispatch_timeout)?;
            stage = "provider.usage";
            let usage = &data["usage"];
            let spent = self.prices.charge(endpoint, usage)?;
            stage = "provider.settle";
            let tx = ctx
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            ledger::settle(&tx, &id, spent)?;
            tx.commit()?;
            let finished = settled.insert(
                json!({"usage":usage,"spent_nanousd":spent,"reserved_nanousd":0,
                "effective_model":data.get("effective_model").unwrap_or(&data["model"]),
                "provider_request_id":data["id"],"gateway":data.get("gateway").cloned().unwrap_or_else(||json!({}))}),
            );
            // The deadline governs the decision, not the cost of an answer
            // already received. Never apply late results to gameplay.
            stage = "provider.deadline";
            remaining(deadline)?;
            stage = "provider.request_metadata";
            save(
                ctx.db,
                &id,
                &json!({"endpoint":endpoint,"route":route,"usage":usage,
                "elapsed_ms":elapsed(),"spent":spent}),
            )?;
            finished["phase"] = json!("finished");
            finished["elapsed_ms"] = json!(elapsed());
            record(finished.clone())?;
            stage = "provider.identity";
            if data["model"] != self.model {
                return Err("unexpected provider model".into());
            }
            Ok(data)
        })();
        if let Err(error) = &result {
            let expired = Instant::now() >= deadline;
            let scope = if tactical && expired {
                key.as_str()
            } else {
                endpoint
            };
            {
                let mut guard = lock();
                let failures = guard.get(scope).map_or(0, |v| v.0);
                let seconds = (1u64 << failures.min(6)).min(60);
                guard.insert(
                    scope.to_owned(),
                    (
                        failures.saturating_add(1),
                        Instant::now() + Duration::from_secs(seconds),
                    ),
                );
            }
            let mut diagnostic = json!({"endpoint":endpoint,"stage":stage,
                "deadline_ms":timeout.as_millis(),"deadline_expired_on_error":expired,
                "timeout_origin":if expired{"outer_deadline"}else{"provider_error"},
                "backoff_scope":scope,"elapsed_ms":elapsed(),"route":route,"unsettled":settled.is_none()});
            let failure = failure_metadata(error.as_ref(), stage, expired);
            diagnostic["error"] = failure["error_type"].clone();
            for (key, value) in failure.as_object().into_iter().flatten() {
                diagnostic[key] = value.clone();
            }
            diagnostic["reserved_nanousd"] = json!(if settled.is_some() { 0 } else { upper });
            if let Some(event) = &settled {
                diagnostic["usage"] = event["usage"].clone();
                diagnostic["spent"] = event["spent_nanousd"].clone();
                diagnostic["spent_nanousd"] = event["spent_nanousd"].clone();
            }
            if let Err(secondary) = save(ctx.db, &id, &diagnostic) {
                diagnostic["diagnostic_failure"] =
                    failure_metadata(secondary.as_ref(), "store.put", false);
            }
            if let Some(event) = settled {
                for key in ["effective_model", "provider_request_id", "gateway"] {
                    diagnostic[key] = event[key].clone();
                }
            }
            diagnostic["phase"] = json!("failed");
            diagnostic["failure_elapsed_ms"] = diagnostic["elapsed_ms"].clone();
            let _ = record(diagnostic);
        } else {
            // Suppress a stale reply after settling its verified usage.
            gate.check()?;
            let mut guard = lock();
            guard.remove(endpoint);
            if tactical {
                guard.remove(&key);
            }
        }
        result
    }
}
#[cfg(test)]
mod tests;
