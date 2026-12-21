//! Import the learning and budget subset of a closed Python fixture into a fresh replay.
//! No open commands, messages or game authority are carried into the replay.
use crate::{
    identifier,
    learning::{Recent, Stat},
    session::Result,
};
use rusqlite::{Connection, OpenFlags, params};
use serde::Deserialize;
use std::{collections::HashMap, os::unix::fs::PermissionsExt, path::Path};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Learned {
    version: String,
    actions: HashMap<String, Stat>,
}

fn translate(kind: &str, key: &str, data: &str) -> Result<String> {
    match kind {
        "policy" => {
            let (bot, context) = key.split_once(':').ok_or("invalid context")?;
            let policy: Learned = serde_json::from_str(data)?;
            if bot.parse::<u64>()? == 0
                || context.is_empty()
                || policy.version != "bandit-v1"
                || policy.actions.iter().any(|(id, s)| {
                    !identifier(id)
                        || s.count == 0
                        || !(0.0..=1.0).contains(&s.mean)
                        || s.updated < 0.
                })
            {
                return Err("incompatible policy".into());
            }
            Ok(serde_json::to_string(&policy.actions)?)
        }
        "recent" => {
            let history: Recent = serde_json::from_str(data)?;
            if key.parse::<u64>()? == 0
                || history.actions.len() > 12
                || history
                    .actions
                    .iter()
                    .chain(history.last.keys())
                    .any(|k| !identifier(k) || !k.starts_with("hunt:"))
                || history.last.values().any(|v| *v < 0.)
            {
                return Err("invalid history".into());
            }
            Ok(serde_json::to_string(&history)?)
        }
        _ => Err("invalid record".into()),
    }
}

pub fn load(path: &Path, target: &Connection) -> Result<()> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 {
        return Err("private regular snapshot required".into());
    }
    let mut source = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    source.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON;")?;
    let src = source.transaction()?;
    let version: u32 = src.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let app: u32 = src.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    if version != 1
        || app != 0
        || src.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0))? != "ok"
    {
        return Err("incompatible source".into());
    }
    let mut rows =
        src.prepare("SELECT kind,key,data FROM records WHERE kind IN ('policy','recent')")?;
    let mut records = rows.query([])?;
    while let Some(row) = records.next()? {
        let kind: String = row.get(0)?;
        let key: String = row.get(1)?;
        let data = translate(&kind, &key, &row.get::<_, String>(2)?)?;
        target.execute(
            "INSERT INTO records VALUES(?,?,?)",
            params![kind, key, data],
        )?;
    }
    let mut raw = src.prepare("SELECT id,month,reserved,spent,endpoint,run_id FROM requests")?;
    let mut charges = raw.query([])?;
    let mut insert = target
        .prepare("INSERT INTO requests(id,month,reserved,endpoint,run_id) VALUES(?,?,?,?,?)")?;
    let mut settle = target.prepare("UPDATE requests SET spent=? WHERE id=?")?;
    while let Some(row) = charges.next()? {
        let id: String = row.get(0)?;
        let month: String = row.get(1)?;
        crate::ledger::validate_month(&month)?;
        insert.execute(params![
            id,
            month,
            row.get::<_, i64>(2)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?
        ])?;
        if let Some(amount) = row.get::<_, Option<i64>>(3)? {
            settle.execute(params![amount, id])?;
        }
    }
    crate::ledger::audit(target)?;
    if src.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='brain_monthly')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        let mut statement = src.prepare("SELECT month,spent,reserved FROM brain_monthly")?;
        let mut rows = statement.query([])?;
        let mut missing = target.query_row("SELECT count(*) FROM brain_monthly", [], |r| {
            r.get::<_, i64>(0)
        })?;
        while let Some(row) = rows.next()? {
            let month: String = row.get(0)?;
            let balance: (i64, i64) = (row.get(1)?, row.get(2)?);
            let rebuilt = target.query_row(
                "SELECT spent,reserved FROM brain_monthly WHERE month=?",
                [month],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )?;
            if balance != rebuilt {
                return Err("source balance mismatch".into());
            }
            missing -= 1;
        }
        if missing != 0 {
            return Err("missing source month".into());
        }
    }
    Ok(())
}
