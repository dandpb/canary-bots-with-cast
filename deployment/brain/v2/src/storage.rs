//! Python Store-compatible worker state and accounting. Keep the replay's
//! private schema and its independent triggers out of the shared ledger.
use crate::session::Result;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use std::{
    ffi::CString,
    fs,
    io::{self, ErrorKind},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, PermissionsExt},
    },
    path::Path,
    time::Duration,
};

/// Closing an ordinary descriptor on an existing SQLite inode can release
/// other connections' POSIX locks. Publish a *closed* private file instead.
pub(crate) fn prepare(path: &Path) -> Result<()> {
    let parent = path.parent().ok_or("invalid store path")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(parent)?;
    if let Err(e) = path.symlink_metadata() {
        if e.kind() != ErrorKind::NotFound {
            return Err(e.into());
        }
        let file = tempfile::NamedTempFile::new_in(parent)?;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
        let closed = file.into_temp_path();
        if let Err(e) = closed.persist_noclobber(path)
            && e.error.kind() != ErrorKind::AlreadyExists
        {
            return Err(e.error.into());
        }
    }
    let metadata = path.symlink_metadata()?;
    if !metadata.is_file() {
        return Err("store must be a regular file".into());
    }
    if metadata.permissions().mode() & 0o7777 != 0o600 {
        let name = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: name is NUL-terminated and lives through the call. Refuse
        // symlink substitutions without opening and closing the database.
        if unsafe {
            libc::fchmodat(
                libc::AT_FDCWD,
                name.as_ptr(),
                0o600,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(io::Error::last_os_error().into());
        }
    }
    Ok(())
}

// Use the Python names and event bodies so either writer can be rolled back
// independently. In particular an UPDATE can also change months or amounts.
fn triggers() -> [String; 3] {
    let add = "INSERT INTO brain_monthly VALUES (
        NEW.month, COALESCE(NEW.spent,0),
        CASE WHEN NEW.spent IS NULL THEN NEW.reserved ELSE 0 END
    ) ON CONFLICT(month) DO UPDATE SET
        spent=spent+excluded.spent, reserved=reserved+excluded.reserved;";
    let remove = "UPDATE brain_monthly SET spent=spent-COALESCE(OLD.spent,0),
        reserved=reserved-CASE WHEN OLD.spent IS NULL THEN OLD.reserved ELSE 0 END
        WHERE month=OLD.month;";
    [
        format!("CREATE TRIGGER brain_charge_insert AFTER INSERT ON requests BEGIN {add} END"),
        format!("CREATE TRIGGER brain_charge_delete AFTER DELETE ON requests BEGIN {remove} END"),
        format!(
            "CREATE TRIGGER brain_charge_update AFTER UPDATE OF month, reserved, spent ON requests BEGIN {remove} {add} END"
        ),
    ]
}

fn installed(db: &Connection) -> Result<usize> {
    // A name alone does not prove that the old trigger still charges the
    // correct amount. Reject additional writers rather than double-counting.
    let expected = triggers();
    let mut query = db.prepare("SELECT sql FROM sqlite_master WHERE type='trigger' AND tbl_name IN ('requests','brain_monthly')")?;
    let mut count = 0;
    for entry in query.query_map([], |r| r.get::<_, String>(0))? {
        let sql = entry?;
        if !expected
            .iter()
            .any(|s| s.split_ascii_whitespace().eq(sql.split_ascii_whitespace()))
        {
            return Err("unexpected ledger trigger".into());
        }
        count += 1;
    }
    Ok(count)
}

const RAW: &str = "SELECT month, COALESCE(SUM(spent),0) AS spent,
    SUM(CASE WHEN spent IS NULL THEN reserved ELSE 0 END) AS reserved
    FROM requests GROUP BY month";

/// Reconcile raw liabilities with the monthly cache. Deleting or moving the
/// last request of a month legitimately leaves an empty zero-valued row.
pub fn audit(db: &Connection) -> Result<()> {
    if installed(db)? != 3 {
        return Err("missing ledger trigger".into());
    }
    let mismatch: bool = db.query_row(
        &format!(
            "WITH raw AS ({RAW})
        SELECT EXISTS(SELECT 1 FROM requests WHERE
            typeof(reserved)!='integer' OR reserved<=0 OR
            (spent IS NOT NULL AND (typeof(spent)!='integer' OR spent<0)))
        OR EXISTS(SELECT * FROM raw EXCEPT SELECT month,spent,reserved FROM brain_monthly)
        OR EXISTS(SELECT month,spent,reserved FROM brain_monthly WHERE spent!=0 OR reserved!=0
                  EXCEPT SELECT * FROM raw)"
        ),
        [],
        |row| row.get(0),
    )?;
    if mismatch {
        return Err("ledger mismatch".into());
    }
    let mut months = db.prepare("SELECT month FROM brain_monthly")?;
    for month in months.query_map([], |row| row.get::<_, String>(0))? {
        crate::ledger::validate_month(&month?)?;
    }
    Ok(())
}

fn validate_tables(db: &Connection) -> Result<()> {
    db.prepare("SELECT id,month,reserved,spent,endpoint,created,run_id FROM requests")?;
    db.prepare("SELECT kind,key,data FROM records")?;
    db.prepare(
        "SELECT id,bot,lease,generation,candidate,packet,at,expires,attempts,proposed FROM pending",
    )?;
    Ok(())
}

fn migrate(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS requests (
            id TEXT PRIMARY KEY, month TEXT NOT NULL, reserved INTEGER NOT NULL,
            spent INTEGER, endpoint TEXT NOT NULL DEFAULT '', created REAL DEFAULT (unixepoch())
        );
        CREATE INDEX IF NOT EXISTS requests_month ON requests(month);
        CREATE TABLE IF NOT EXISTS records (
            kind TEXT NOT NULL, key TEXT NOT NULL, data TEXT NOT NULL, PRIMARY KEY(kind,key)
        );",
    )?;
    if !db.column_exists(None, "requests", "run_id")? {
        db.execute_batch("ALTER TABLE requests ADD COLUMN run_id TEXT NOT NULL DEFAULT ''")?;
    }
    db.execute_batch("CREATE INDEX IF NOT EXISTS requests_run ON requests(run_id)")?;
    if installed(db)? != 3 || !db.table_exists(None, "brain_monthly")? {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS brain_monthly (
                month TEXT PRIMARY KEY,
                spent INTEGER NOT NULL CHECK(typeof(spent)='integer' AND spent>=0),
                reserved INTEGER NOT NULL CHECK(typeof(reserved)='integer' AND reserved>=0)
            );
            DELETE FROM brain_monthly;",
        )?;
        db.execute(&format!("INSERT INTO brain_monthly {RAW}"), [])?;
        for sql in triggers() {
            db.execute_batch(&sql.replacen("CREATE TRIGGER", "CREATE TRIGGER IF NOT EXISTS", 1))?;
        }
    }
    audit(db)?;
    crate::pending::init(db)?;
    validate_tables(db)?;
    db.pragma_update(None, "user_version", 1)?;
    Ok(())
}

/// Open once per worker or ledger. Both roles may share one database.
pub fn open(path: &Path) -> Result<Connection> {
    prepare(path)?;
    connect(path, true)
}

/// An administrative correction must never create or upgrade the target file.
pub(crate) fn open_existing_ledger(path: &Path) -> Result<Connection> {
    let meta = path.symlink_metadata()?;
    if !meta.is_file() || meta.len() == 0 || meta.permissions().mode() & 0o7777 != 0o600 {
        return Err("expected a private ledger".into());
    }
    connect(path, false)
}

fn connect(path: &Path, initialize: bool) -> Result<Connection> {
    let mut db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_millis(200))?;
    db.pragma_update(None, "trusted_schema", false)?;
    if db.query_row("PRAGMA application_id", [], |r| r.get::<_, i64>(0))? != 0
        || !matches!(
            db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
            0 | 1
        )
        || db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table')
            AND NOT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='requests')",
            [],
            |r| r.get::<_, bool>(0),
        )?
    {
        return Err("incompatible worker store".into());
    }
    let pragma = if initialize {
        "PRAGMA journal_mode=WAL"
    } else {
        "PRAGMA journal_mode"
    };
    let mode: String = db.query_row(pragma, [], |r| r.get(0))?;
    if mode != "wal" {
        return Err("worker store needs WAL".into());
    }
    // Reopening a current WAL file must not take the writer lock for a
    // full historical audit. A deferred transaction pins one reader snapshot.
    let reader = db.transaction()?;
    let current: bool = reader.query_row(
        "SELECT count(*)=6 FROM sqlite_master WHERE
          (type='table' AND name IN ('records','requests','pending','brain_monthly'))
          OR (type='index' AND name IN ('requests_run','requests_month'))",
        [],
        |r| r.get(0),
    )?;
    if current
        && installed(&reader)? == 3
        && reader.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 1
    {
        validate_tables(&reader)?;
        audit(&reader)?;
        reader.commit()?;
        return Ok(db);
    }
    reader.commit()?;
    if !initialize {
        return Err("expected a current ledger".into());
    }
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    migrate(&tx)?;
    tx.commit()?;
    Ok(db)
}

/// Keep the original diagnostic for unresolved charges beyond the request history limit.
pub fn prune(db: &Connection) -> Result<()> {
    let tx = db
        .is_autocommit()
        .then(|| db.unchecked_transaction())
        .transpose()?;
    let mut prune = db.prepare(
        "DELETE FROM records WHERE kind=?1 AND rowid NOT IN
           (SELECT rowid FROM records WHERE kind=?1 ORDER BY rowid DESC LIMIT ?2)
         AND (?1 != 'episode' OR json_extract(data,'$.terminal')=1)
         AND (?1 != 'request' OR NOT EXISTS (
             SELECT 1 FROM requests WHERE id=records.key AND spent IS NULL
         ))",
    )?;
    for (kind, limit) in [
        ("episode", 5000),
        ("request", 5000),
        ("reflection", 500),
        ("plan_history", 500),
        ("memory", 500),
        ("operator_event", 1000),
        ("guidance", 300),
    ] {
        prune.execute(params![kind, limit])?;
    }
    if let Some(tx) = tx {
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ledger::{budget, reserve, settle};
    use std::{os::unix::fs::symlink, process::Command};
    use tempfile::tempdir;

    // Exercise the actual Python writer from this checkout in a separate
    // process. Importing Store requires only the standard library.
    fn python(path: &Path, code: &str) -> Result<()> {
        let status = Command::new("python3")
            .args(["-I", "-B", "-c"])
            .arg(format!(
                "import sys\nfrom pathlib import Path\nsys.path.insert(0, '../src')\n\
                 from canary_brain.store import Store\ns=Store(Path(sys.argv[1]))\n{code}"
            ))
            .arg(path)
            .status()?;
        assert!(status.success());
        Ok(())
    }

    #[test]
    fn python_and_rust_can_take_over_each_others_ledger() -> Result<()> {
        let dir = tempdir()?;
        for first in ["python", "rust"] {
            let path = dir.path().join(first);
            if first == "rust" {
                drop(open(&path)?);
            }
            python(
                &path,
                r#"
s.put('memory','1:2',{'note':'hello'})
s.reserve('oct',150,'2026-10')
s.reserve('nov',205,'2026-11',run_id='run')
s.settle('nov',112)
"#,
            )?;
            let mut db = open(&path)?;
            let record: serde_json::Value = crate::session::get(&db, "memory", "1:2")?.unwrap();
            assert_eq!(record["note"], "hello");
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            assert_eq!(budget(&tx, "2026-11")?["reserved"], 150);
            assert_eq!(
                reserve(&tx, "denied", 89, "2026-11", "responses", "run", Some(200))?["reason"],
                "run_exceeded"
            );
            reserve(&tx, "rust", 88, "2026-11", "responses", "run", Some(200))?;
            settle(&tx, "oct", 122)?;
            crate::session::put(&tx, "memory", "1:2", &serde_json::json!({"note":"world"}))?;
            tx.commit()?;
            python(
                &path,
                r#"
assert s.get('memory','1:2') == {'note':'world'}
assert s.budget('2026-10')['spent'] == 122
assert s.budget('2026-11')['spent'] == 112
assert s.budget('2026-11')['reserved'] == 88
s.settle('rust',23)
s.settle('rust',23)
s.reserve('pending',99,'2026-09')
"#,
            )?;
            audit(&db)?;
            let other = open(&path)?;
            let balance = budget(&other, "2026-11")?;
            assert_eq!(balance["spent"], 135);
            assert_eq!(balance["reserved"], 99);
        }
        Ok(())
    }

    const LEGACY: &str = "CREATE TABLE requests(
        id TEXT PRIMARY KEY, month TEXT NOT NULL, reserved INTEGER NOT NULL,
        spent INTEGER, endpoint TEXT DEFAULT '', created REAL
    );
    INSERT INTO requests VALUES ('hold','2026-08',70,NULL,'',0),
                                ('paid','2026-09',21,17,'',0);";

    #[test]
    fn migration_backfills_and_repairs_incomplete_trigger_installation() -> Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("old");
        Connection::open(&path)?.execute_batch(LEGACY)?;
        let db = open(&path)?;
        assert_eq!(budget(&db, "2026-09")?["spent"], 17);
        assert_eq!(budget(&db, "2026-09")?["reserved"], 70);
        db.execute_batch(
            "DROP TRIGGER brain_charge_update;
            UPDATE requests SET spent=55 WHERE id='hold'",
        )?;
        assert!(audit(&db).is_err());
        drop(db);
        let db = open(&path)?;
        assert_eq!(budget(&db, "2026-08")?["spent"], 55);
        assert_eq!(budget(&db, "2026-09")?["reserved"], 0);
        db.execute_batch(
            "UPDATE requests SET month='2026-09' WHERE id='hold';
            DELETE FROM requests WHERE id='paid';",
        )?;
        assert_eq!(budget(&db, "2026-09")?["spent"], 55);
        audit(&db)?;
        python(&path, "assert s.budget('2026-09')['spent'] == 55")?;
        Ok(())
    }

    #[test]
    fn failed_migration_rolls_back_schema_and_balances() -> Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("invalid");
        let db = Connection::open(&path)?;
        db.execute_batch(LEGACY)?;
        // Still a positive monthly total despite the invalid row.
        db.execute_batch("INSERT INTO requests VALUES ('bad','2026-09',1,-1,'',0)")?;
        drop(db);
        assert!(open(&path).is_err());
        let db = Connection::open(&path)?;
        assert!(!db.column_exists(None, "requests", "run_id")?);
        assert!(!db.table_exists(None, "brain_monthly")?);
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM requests", [], |r| r.get::<_, u32>(0))?,
            3
        );
        Ok(())
    }

    #[test]
    fn complete_but_inconsistent_ledger_is_not_silently_repaired() -> Result<()> {
        let dir = tempdir()?;
        for (name, change) in [
            ("empty", "DELETE FROM brain_monthly"),
            ("wrong", "UPDATE brain_monthly SET reserved=2"),
            (
                "trigger",
                "DROP TRIGGER brain_charge_insert;
                CREATE TRIGGER brain_charge_insert AFTER INSERT ON requests BEGIN SELECT 1; END",
            ),
            (
                "double",
                "CREATE TRIGGER extra AFTER INSERT ON requests BEGIN
                UPDATE brain_monthly SET reserved=reserved+NEW.reserved WHERE month=NEW.month; END",
            ),
        ] {
            let path = dir.path().join(name);
            let db = open(&path)?;
            db.execute_batch("INSERT INTO requests(id,month,reserved) VALUES ('a','2026-10',10)")?;
            db.execute_batch(change)?;
            assert!(audit(&db).is_err());
            drop(db);
            assert!(open(&path).is_err(), "{name}");
        }
        Ok(())
    }

    #[test]
    fn concurrent_creators_publish_one_inode_without_losing_reader_locks() -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        use std::sync::Barrier;
        let dir = tempdir()?;
        let path = dir.path().join("shared");
        let start = Barrier::new(8);
        std::thread::scope(|scope| {
            let tasks = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        start.wait();
                        prepare(&path).unwrap();
                        path.metadata().unwrap().ino()
                    })
                })
                .collect::<Vec<_>>();
            for task in tasks {
                assert_eq!(task.join().unwrap(), path.metadata().unwrap().ino());
            }
        });
        assert_eq!(dir.path().read_dir()?.count(), 1);
        let mut db = open(&path)?;
        let reader = db.transaction()?;
        assert_eq!(budget(&reader, "2026-11")?["reserved"], 0);
        drop(open(&path)?);
        python(
            &path,
            r#"
import fcntl,os
fd=os.open(sys.argv[1],os.O_RDWR)
try:
    fcntl.lockf(fd,fcntl.LOCK_EX|fcntl.LOCK_NB,510,1073741826)
except BlockingIOError:
    pass
else:
    raise AssertionError("lost SQLite reader lock")
finally:
    os.close(fd)
s.reserve('python',10,'2026-11')
"#,
        )?;
        assert_eq!(budget(&reader, "2026-11")?["reserved"], 0);
        reader.commit()?;
        assert_eq!(budget(&db, "2026-11")?["reserved"], 10);
        Ok(())
    }

    #[test]
    fn existing_store_audit_uses_a_reader_during_concurrent_reservation() -> Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("shared");
        let mut db = open(&path)?;
        let writer = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        reserve(&writer, "request", 50, "2026-11", "responses", "", None)?;
        let reader = open(&path)?;
        assert_eq!(budget(&reader, "2026-11")?["reserved"], 0);
        writer.commit()?;
        assert_eq!(budget(&reader, "2026-11")?["reserved"], 50);
        Ok(())
    }
    #[test]
    fn private_store_rejects_links_and_unrelated_databases() -> Result<()> {
        let dir = tempdir()?;
        let path = dir.path().join("state/db");
        drop(open(&path)?);
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
        assert_eq!(
            path.parent().unwrap().metadata()?.permissions().mode() & 0o777,
            0o700
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        let link = dir.path().join("link");
        symlink(&path, &link)?;
        assert!(open(&link).is_err());
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o644);
        drop(open(&path)?);
        assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
        let replay = dir.path().join("replay");
        drop(crate::session::Session::create(&replay)?);
        assert!(open(&replay).is_err());
        let foreign = dir.path().join("foreign");
        Connection::open(&foreign)?.execute_batch("CREATE TABLE unrelated(x)")?;
        assert!(open(&foreign).is_err());
        Ok(())
    }

    #[test]
    fn prune_preserves_unsettled_request_evidence_until_settlement() -> Result<()> {
        let dir = tempdir()?;
        let db = open(&dir.path().join("ledger"))?;
        reserve(&db, "timeout", 50, "2026-11", "responses", "", None)?;
        db.execute_batch(
            r#"INSERT INTO records VALUES ('request','timeout','{"error":"TimeoutError"}');
               WITH RECURSIVE seq(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM seq WHERE x<5001)
               INSERT INTO records SELECT 'request',x,'{}' FROM seq;"#,
        )?;
        let count = || {
            db.query_row(
                "SELECT count(*) FROM records WHERE kind='request'",
                [],
                |r| r.get::<_, u32>(0),
            )
        };
        prune(&db)?;
        assert_eq!(count()?, 5001);
        settle(&db, "timeout", 32)?;
        prune(&db)?;
        assert_eq!(count()?, 5000);
        Ok(())
    }

    #[test]
    fn prune_keeps_open_work_and_policy_and_honors_outer_transaction() -> Result<()> {
        let dir = tempdir()?;
        let mut db = open(&dir.path().join("history"))?;
        db.execute_batch(
            r#"
            INSERT INTO records VALUES ('episode','pending','{"terminal":false}'),
                                       ('policy','1','{}');
            WITH RECURSIVE seq(x) AS (SELECT 1 UNION ALL SELECT x+1 FROM seq WHERE x<5001)
            INSERT INTO records SELECT 'episode',x,'{"terminal":true}' FROM seq;
        "#,
        )?;
        let tx = db.transaction()?;
        prune(&tx)?;
        tx.rollback()?;
        let count = || db.query_row("SELECT count(*) FROM records", [], |r| r.get::<_, u32>(0));
        assert_eq!(count()?, 5003);
        prune(&db)?;
        assert_eq!(count()?, 5002);
        assert_eq!(
            db.query_row(
                "SELECT count(*) FROM records WHERE kind='policy' OR key='pending'",
                [],
                |r| r.get::<_, u32>(0)
            )?,
            2
        );
        Ok(())
    }
}
