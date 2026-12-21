//! Nanodollar accounting for the isolated replay. Caller owns BEGIN IMMEDIATE.
use crate::session::Result;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

const CAP: i64 = 50_000_000_000;

pub(crate) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "
        CREATE TABLE requests(
            id TEXT PRIMARY KEY, month TEXT NOT NULL, reserved INTEGER NOT NULL CHECK(reserved>0),
            spent INTEGER CHECK(spent>=0), endpoint TEXT NOT NULL, run_id TEXT NOT NULL
        ) STRICT;
        CREATE INDEX requests_run ON requests(run_id);
        CREATE TABLE brain_monthly(
            month TEXT PRIMARY KEY, spent INTEGER NOT NULL CHECK(spent>=0),
            reserved INTEGER NOT NULL CHECK(reserved>=0)
        ) STRICT;
        CREATE TRIGGER register_charge AFTER INSERT ON requests BEGIN
            INSERT INTO brain_monthly VALUES(NEW.month,0,NEW.reserved)
            ON CONFLICT(month) DO UPDATE SET reserved=reserved+NEW.reserved;
        END;
        CREATE TRIGGER settle_charge AFTER UPDATE OF spent ON requests BEGIN
            UPDATE brain_monthly SET spent=spent+NEW.spent,reserved=reserved-OLD.reserved
            WHERE month=NEW.month;
            SELECT CASE WHEN changes()!=1 THEN RAISE(ABORT,'missing balance') END;
        END;",
    )?;
    Ok(())
}

/// Verify raw rows and aggregation before resuming, including missing months.
pub(crate) fn audit(db: &Connection) -> Result<()> {
    let mismatch: bool = db.query_row(
        "
        WITH raw AS (
          SELECT month,COALESCE(SUM(spent),0) AS spent,
                 SUM(CASE WHEN spent IS NULL THEN reserved ELSE 0 END) AS reserved
          FROM requests GROUP BY month)
        SELECT EXISTS(SELECT * FROM raw EXCEPT SELECT * FROM brain_monthly)
            OR EXISTS(SELECT * FROM brain_monthly EXCEPT SELECT * FROM raw)
            OR (SELECT count(*) FROM sqlite_master WHERE type='trigger' AND tbl_name='requests'
                AND name IN ('register_charge','settle_charge')) != 2",
        [],
        |r| r.get(0),
    )?;
    if mismatch {
        return Err("ledger mismatch".into());
    }
    Ok(())
}

pub fn validate_month(month: &str) -> Result<()> {
    let Some((year, m)) = month.split_once('-') else {
        return Err("invalid month".into());
    };
    if year.len() != 4
        || m.len() != 2
        || !year.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit())
        || !(1..=12).contains(&m.parse::<u8>()?)
    {
        return Err("invalid month".into());
    }
    Ok(())
}
fn totals(db: &Connection, month: &str) -> Result<(i64, i64)> {
    validate_month(month)?;
    Ok(db.query_row(
        "SELECT COALESCE(SUM(CASE WHEN month=? THEN spent ELSE 0 END),0),
        COALESCE(SUM(reserved),0) FROM brain_monthly",
        [month],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?)
}

pub(crate) fn budget(db: &Connection, month: &str) -> Result<Value> {
    let (spent, reserved) = totals(db, month)?;
    let available = CAP.saturating_sub(spent).saturating_sub(reserved).max(0);
    Ok(json!({"spent":spent,"reserved":reserved,"cap":CAP,"available":available}))
}

pub(crate) fn reserve(
    db: &Connection,
    id: &str,
    amount: i64,
    month: &str,
    endpoint: &str,
    run_id: &str,
    run_cap: Option<i64>,
) -> Result<Value> {
    if amount <= 0
        || id.is_empty()
        || !matches!(
            endpoint,
            "decisions" | "responses" | "historical-evaluation"
        )
    {
        return Err("invalid reservation".into());
    }
    let (spent, reserved) = totals(db, month)?;
    if amount > CAP.saturating_sub(spent).saturating_sub(reserved) {
        return Ok(json!({"reason":"budget_exceeded"}));
    }
    if let Some(cap) = run_cap {
        if run_id.is_empty() || cap <= 0 {
            return Err("invalid run".into());
        }
        let used: i64 = db.query_row(
            "SELECT COALESCE(SUM(COALESCE(spent,reserved)),0) FROM requests WHERE run_id=?",
            [run_id],
            |r| r.get(0),
        )?;
        if amount > cap.saturating_sub(used) {
            return Ok(json!({"reason":"run_exceeded"}));
        }
    }
    let n = db.execute(
        "INSERT INTO requests(id,month,reserved,spent,endpoint,run_id) VALUES(?,?,?,NULL,?,?) ON CONFLICT(id) DO NOTHING",
        params![id, month, amount, endpoint, run_id],
    )?;
    if n != 1 {
        return Err("duplicate reservation".into());
    }
    budget(db, month)
}

pub(crate) fn settle(db: &Connection, id: &str, spent: i64) -> Result<Value> {
    if spent < 0 {
        return Err("invalid settlement".into());
    }
    let (month, old): (String, Option<i64>) = db
        .query_row("SELECT month,spent FROM requests WHERE id=?", [id], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?
        .ok_or("missing reservation")?;
    match old {
        Some(n) if n != spent => return Err("inconsistent settlement".into()),
        Some(_) => {}
        None => {
            db.execute(
                "UPDATE requests SET spent=? WHERE id=? AND spent IS NULL",
                params![spent, id],
            )?;
        }
    }
    budget(db, &month)
}

/// Use the same existing-luna-rates-v1 fixture as provider.LUNA_PRICES.
pub(crate) fn usage(
    db: &Connection,
    id: &str,
    input: u64,
    cached: u64,
    written: u64,
    output: Option<u64>,
) -> Result<Value> {
    let endpoint: String = db
        .query_row("SELECT endpoint FROM requests WHERE id=?", [id], |r| {
            r.get(0)
        })
        .optional()?
        .ok_or("unknown request")?;
    if input == 0 || !matches!(endpoint.as_str(), "decisions" | "responses") {
        return Err("missing input".into());
    }
    let ordinary = input
        .checked_sub(cached)
        .and_then(|n| n.checked_sub(written))
        .ok_or("invalid token counts")?;
    let generated = if endpoint == "responses" {
        output.ok_or("missing output")?
    } else {
        0
    };
    let amount = u128::from(ordinary) * 100
        + u128::from(cached) * 10
        + u128::from(written) * 125
        + u128::from(generated) * 500;
    settle(db, id, amount.try_into()?)
}
