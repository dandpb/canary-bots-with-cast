//! Local operator commands on the worker's Python-compatible store.
//! Parse the complete command before opening or migrating a database.
use crate::{
    ledger,
    recording::public_data,
    session::{self, get, put},
    storage,
};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const VERSION: &str = "bandit-v1";
const MAX_CHECKPOINT_ROWS: usize = 1000;
const UPDATED: &str = "Policy updated; character state and spending history retained.";

enum Command<'a> {
    Status,
    Inspect,
    Checkpoint(&'a str),
    Rollback(&'a str),
    Forget {
        kind: &'a str,
        key: &'a str,
    },
    Cost {
        id: &'a str,
        month: &'a str,
        amount: i64,
    },
    ReconcileTimeout {
        id: &'a str,
        month: &'a str,
        amount: i64,
        receipt: &'a str,
    },
}

type Options<'a> = HashMap<&'a str, &'a str>;

fn flags(args: &[String]) -> Result<(&str, Options<'_>), String> {
    let (op, rest) = args
        .split_first()
        .ok_or("expected administrative subcommand")?;
    let mut options = HashMap::new();
    let mut tokens = rest.iter().map(String::as_str);
    while let Some(token) = tokens.next() {
        let option = token.strip_prefix("--").ok_or("expected named option")?;
        let (key, value) = match option.split_once('=') {
            Some(pair) => pair,
            None => (
                option,
                tokens
                    .next()
                    .filter(|v| !v.starts_with("--"))
                    .ok_or("missing option value")?,
            ),
        };
        if value.is_empty() || options.insert(key, value).is_some() {
            return Err("empty or duplicate option".into());
        }
    }
    Ok((op, options))
}

fn parse<'a>(op: &str, mut options: Options<'a>) -> Result<(&'a Path, Command<'a>), String> {
    let path = Path::new(options.remove("state").ok_or("expected --state")?);
    let action = match op {
        "status" => Command::Status,
        "inspect" => {
            options.remove("name");
            Command::Inspect
        }
        "forget" => {
            let kind = options.remove("kind").ok_or("expected --kind")?;
            if !matches!(kind, "policy" | "memory" | "profile" | "recent") {
                return Err("only learning and conversation records may be forgotten".into());
            }
            Command::Forget {
                kind,
                key: options.remove("key").ok_or("expected --key")?,
            }
        }
        "checkpoint" | "rollback" => {
            let name = options
                .remove("name")
                .filter(|s| s.chars().count() <= 64)
                .ok_or("expected a checkpoint name of 1 to 64 characters")?;
            if op == "checkpoint" {
                Command::Checkpoint(name)
            } else {
                Command::Rollback(name)
            }
        }
        "record-cost" | "reconcile-timeout" => {
            let id = options.remove("id").ok_or("expected --id")?;
            let month = options.remove("month").ok_or("expected --month")?;
            ledger::validate_month(month).map_err(|_| "invalid month")?;
            let amount = options
                .remove("nanousd")
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|n| *n >= 0)
                .ok_or("expected nonnegative integer --nanousd")?;
            if op == "reconcile-timeout" {
                let receipt = options
                    .remove("receipt-sha256")
                    .filter(|s| {
                        s.len() == 64
                            && s.bytes()
                                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
                    })
                    .ok_or("expected lowercase --receipt-sha256")?;
                Command::ReconcileTimeout {
                    id,
                    month,
                    amount,
                    receipt,
                }
            } else if amount > 0 {
                Command::Cost { id, month, amount }
            } else {
                return Err("expected positive integer --nanousd".into());
            }
        }
        _ => return Err("unknown administrative command".into()),
    };
    if !options.is_empty() {
        return Err("unexpected command option".into());
    }
    Ok((path, action))
}

type Records = Vec<(String, Value)>;

fn records(db: &Connection, kind: &str, limit: usize) -> session::Result<Records> {
    let mut query =
        db.prepare("SELECT key,data FROM records WHERE kind=? ORDER BY rowid DESC LIMIT ?")?;
    let mut rows = query.query((kind, limit))?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push((
            row.get(0)?,
            serde_json::from_str(&row.get::<_, String>(1)?)?,
        ));
    }
    Ok(out)
}

// Python stores at most 1,000 rows per kind. Fail on overflow rather than
// presenting a partial checkpoint as a complete rollback point.
fn snapshot(db: &Connection, kind: &str) -> session::Result<Records> {
    let rows = records(db, kind, MAX_CHECKPOINT_ROWS + 1)?;
    if rows.len() > MAX_CHECKPOINT_ROWS {
        return Err("checkpoint row limit exceeded".into());
    }
    Ok(rows)
}

fn checkpoint(db: &Connection, name: &str) -> session::Result<()> {
    let at = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64();
    put(
        db,
        "checkpoint",
        name,
        &json!({"version":VERSION,"at":at,"policy":snapshot(db,"policy")?,"recent":snapshot(db,"recent")?}),
    )
}

fn rollback(db: &Connection, name: &str) -> session::Result<()> {
    let saved: Value = get(db, "checkpoint", name)?.ok_or("checkpoint unavailable")?;
    if saved["version"] != VERSION {
        return Err("incompatible checkpoint".into());
    }
    for kind in ["policy", "recent"] {
        let rows: Records = serde_json::from_value(saved[kind].clone())?;
        let mut keys = HashSet::new();
        if rows.len() > MAX_CHECKPOINT_ROWS
            || rows.iter().any(|(k, v)| !v.is_object() || !keys.insert(k))
        {
            return Err("invalid checkpoint records".into());
        }
        // Refuse an ambiguous rollback after outgrowing the v1 limit.
        if db.query_row("SELECT COUNT(*) FROM records WHERE kind=?", [kind], |r| {
            r.get::<_, usize>(0)
        })? > MAX_CHECKPOINT_ROWS
        {
            return Err("rollback row limit exceeded".into());
        }
        db.execute("DELETE FROM records WHERE kind=?", [kind])?;
        for (key, value) in rows {
            put(db, kind, &key, &value)?;
        }
    }
    Ok(())
}

fn status(db: &Connection) -> session::Result<Value> {
    let month = chrono::Utc::now()
        .with_timezone(&chrono_tz::America::Sao_Paulo)
        .format("%Y-%m")
        .to_string();
    Ok(json!({
        "budget_nanousd":ledger::budget(db,&month)?,
        "bots":records(db,"status",100)?,
        "episodes":records(db,"episode",20)?,
        "requests":records(db,"request",20)?,
        "policy_version":VERSION,
        "policy":records(db,"policy",30)?,
        "recent":records(db,"recent",3)?,
        "pending":records(db,"pending",12)?,
    }))
}

// The operator verifies provider evidence offline. Keep a unique fingerprint
// for the individual receipt, without storing its potentially private contents.
fn reconcile_timeout(
    db: &Connection,
    id: &str,
    month: &str,
    amount: i64,
    receipt: &str,
) -> session::Result<()> {
    let (reserved, endpoint): (i64, String) = db.query_row(
        "SELECT reserved, endpoint FROM requests
         WHERE id=?1 AND month=?2 AND spent IS NULL AND endpoint IN ('decisions','responses')",
        (id, month),
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let mut diagnostic: Value = get(db, "request", id)?.ok_or("missing timeout diagnostic")?;
    if amount > reserved
        || diagnostic["error"] != "TimeoutError"
        || diagnostic["unsettled"] != true
        || diagnostic["endpoint"] != endpoint
        || diagnostic["reserved_nanousd"] != reserved
    {
        return Err("unconfirmed timeout".into());
    }
    ledger::settle(db, id, amount)?;
    diagnostic["spent"] = json!(amount);
    diagnostic["unsettled"] = json!(false);
    diagnostic["reserved_nanousd"] = json!(0);
    put(db, "request", id, &diagnostic)?;
    let audit = json!({"id":id,"month":month,"endpoint":endpoint,"reserved_nanousd":reserved,
        "spent_nanousd":amount, "at":chrono::Utc::now().timestamp()});
    db.execute(
        "INSERT INTO records(kind,key,data) VALUES('timeout_receipt',?1,?2)",
        (receipt, audit.to_string()),
    )?;
    Ok(())
}

fn execute(db: &Connection, command: Command<'_>) -> session::Result<String> {
    match command {
        Command::Status => Ok(serde_json::to_string_pretty(&public_data(&status(db)?))?),
        Command::Inspect => {
            let mut data = json!({});
            for kind in ["policy", "recent", "memory", "checkpoint"] {
                data[kind] = serde_json::to_value(records(db, kind, 100)?)?;
            }
            Ok(serde_json::to_string_pretty(&public_data(&data))?)
        }
        Command::Checkpoint(name) => {
            checkpoint(db, name)?;
            Ok(UPDATED.into())
        }
        Command::Rollback(name) => {
            rollback(db, name)?;
            Ok(UPDATED.into())
        }
        Command::Forget { kind, key } => {
            db.execute("DELETE FROM records WHERE kind=? AND key=?", [kind, key])?;
            Ok("Requested learning record removed; spending history retained.".into())
        }
        Command::Cost { id, month, amount } => {
            let result = ledger::reserve(db, id, amount, month, "historical-evaluation", "", None)?;
            if result.get("reason").is_some() {
                return Err("historical evaluation exceeds budget".into());
            }
            ledger::settle(db, id, amount)?;
            Ok("Historical evaluation cost recorded.".into())
        }
        Command::ReconcileTimeout {
            id,
            month,
            amount,
            receipt,
        } => {
            reconcile_timeout(db, id, month, amount, receipt)?;
            Ok("Timeout reconciled against the existing reservation.".into())
        }
    }
}

/// Arguments begin at the subcommand, without the executable name. All writes
/// (including reserve + settle) commit together or roll back on any failure.
pub fn admin(args: &[String]) -> Result<String, String> {
    let (op, mut options) = flags(args)?;
    if matches!(op, "route" | "bot-status") {
        let path = Path::new(options.remove("config").ok_or("expected --config")?);
        let bot = if op == "bot-status" {
            Some(
                options
                    .remove("bot")
                    .and_then(|s| s.parse::<u64>().ok())
                    .filter(|id| *id > 0)
                    .ok_or("expected positive integer --bot")?,
            )
        } else {
            None
        };
        if !options.is_empty() {
            return Err("unexpected command option".into());
        }
        return super::probes::read(path, bot).map_err(|_| "worker probe unavailable".into());
    }
    let (path, cmd) = parse(op, options)?;
    let mut db = if matches!(cmd, Command::ReconcileTimeout { .. }) {
        storage::open_existing_ledger(path)
            .map_err(|_| "expected an existing accounting database")?
    } else {
        storage::open(path).map_err(|_| "cannot initialize worker database")?
    };
    let behavior = match &cmd {
        Command::Inspect | Command::Status => TransactionBehavior::Deferred,
        _ => TransactionBehavior::Immediate,
    };
    let tx = db
        .transaction_with_behavior(behavior)
        .map_err(|_| "worker database unavailable")?;
    let text = execute(&tx, cmd).map_err(|_| "administrative operation rejected")?;
    tx.commit().map_err(|_| "administrative commit failed")?;
    Ok(text)
}
