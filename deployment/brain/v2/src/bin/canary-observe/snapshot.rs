use super::{Result, Window};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::path::Path;

fn immutable(file: &Path) -> Result<reqwest::Url> {
    if !file.is_file() {
        return Err("missing snapshot".into());
    }
    let mut url = reqwest::Url::from_file_path(file.canonicalize()?).map_err(|_| "invalid path")?;
    url.set_query(Some("mode=ro&immutable=1"));
    Ok(url)
}

pub fn attach(db: &Connection, state: &Path, ledger: &Path) -> Result<()> {
    let state = immutable(state)?;
    let ledger = immutable(ledger)?;
    db.execute("ATTACH DATABASE ? AS src", [state.as_str()])?;
    if let Err(error) = db.execute("ATTACH DATABASE ? AS ledger", [ledger.as_str()]) {
        db.execute_batch("DETACH DATABASE src")?;
        return Err(error.into());
    }
    Ok(())
}

type Amounts = (String, i64, i64);
fn monthly(db: &Connection, sql: &str) -> rusqlite::Result<Vec<Amounts>> {
    db.prepare(sql)?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect()
}

pub fn analyze(tx: &Connection, w: Window, at: i64) -> Result<Value> {
    let raw: String = tx.query_row(
        "SELECT data FROM src.records WHERE kind='status' AND key='65001'",
        [],
        |r| r.get(0),
    )?;
    let status: Value = serde_json::from_str(&raw)?;
    let age = at as f64
        - status["last_observation"]
            .as_f64()
            .ok_or("missing observation")?;
    let ledger = monthly(
        tx,
        "SELECT month,spent,reserved FROM ledger.brain_monthly ORDER BY month",
    )?;
    let sums = monthly(
        tx,
        "SELECT month,coalesce(sum(spent),0),sum(CASE WHEN spent IS NULL THEN reserved ELSE 0 END)
        FROM ledger.requests GROUP BY month ORDER BY month",
    )?;
    let (count, spent, pending, old): (i64, i64, i64, i64) = tx.query_row(
        "SELECT count(*),coalesce(sum(spent),0),count(*)-count(spent),
         count(*) FILTER (WHERE spent IS NULL AND created<?3-300)
         FROM ledger.requests WHERE created>=?1 AND created<?2",
        params![w.start, w.stop, at],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    tx.execute_batch(include_str!("archive.sql"))?;
    tx.execute(
        "INSERT INTO policies
        SELECT ?,substr(p.key,7),a.key,json_extract(a.value,'$.count'),
          json_extract(a.value,'$.mean'),json_extract(a.value,'$.updated')
        FROM src.records p,json_each(p.data,'$.actions') a
        WHERE p.kind='policy' AND p.key LIKE '65001:%'",
        [at],
    )?;
    let matches: bool = tx.query_row(
        "SELECT count(*)=?1 AND coalesce(sum(spent),0)=?2 AND count(*)-count(spent)=?3 FROM calls",
        params![count, spent, pending],
        |r| r.get(0),
    )?;
    Ok(
        json!({"count":count,"spent":spent,"pending":pending,"old_pending":old,"matches":matches,
      "age":age,"ledger_ok":ledger==sums,"monthly":ledger,"learning":status["learning"],"objective":status["objective"]}),
    )
}
