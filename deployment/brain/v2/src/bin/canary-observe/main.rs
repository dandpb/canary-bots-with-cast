//! Opt-in Linux host collector. The only writable database belongs to this run.
mod snapshot;
mod sources;
#[cfg(test)]
mod tests;

use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File},
    path::{Path, PathBuf},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}
#[derive(Clone, Copy, Debug, PartialEq)]
struct Window {
    start: i64,
    stop: i64,
}
impl Window {
    fn new(start: i64, seconds: i64) -> Result<Self> {
        if !(1..=253402214399).contains(&start) || !(1..=86400).contains(&seconds) {
            return Err("invalid window".into());
        }
        Ok(Self {
            start,
            stop: start + seconds,
        })
    }
    fn slot(self, time: i64) -> Option<i64> {
        if time < self.start || time >= self.stop + 100 {
            return None;
        }
        if time >= self.stop {
            return (time >= self.stop + 12).then_some(self.stop);
        }
        Some(self.start + (time - self.start) / 60 * 60)
    }
}

const SCHEMA:&str="
CREATE TABLE IF NOT EXISTS window(version INTEGER,start INTEGER,stop INTEGER,replay INTEGER);
CREATE TABLE IF NOT EXISTS samples(slot INTEGER PRIMARY KEY,at INTEGER,data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS calls(id TEXT PRIMARY KEY,at REAL,endpoint TEXT,reserved INTEGER,spent INTEGER,ms REAL,model TEXT,err INTEGER,timed INTEGER,tin INTEGER,tout INTEGER);
CREATE TABLE IF NOT EXISTS episodes(id TEXT PRIMARY KEY,at REAL,action TEXT,ctx TEXT,done INTEGER,status TEXT,reason TEXT,reward REAL,metrics TEXT,options INTEGER,explore INTEGER,seen REAL);
CREATE TABLE IF NOT EXISTS policies(t INTEGER,ctx TEXT,action TEXT,n INTEGER,mean REAL,updated REAL,PRIMARY KEY(t,ctx,action));
CREATE TABLE IF NOT EXISTS handover(id TEXT PRIMARY KEY);";

struct Run {
    db: Connection,
    _guard: File,
    w: Window,
}
impl Run {
    fn open(dir: &Path, w: Window, replay: bool) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let marker = dir.join(".canary-observe-v1");
        if !marker.try_exists()? && fs::read_dir(dir)?.next().is_some() {
            return Err("choose an empty directory".into());
        }
        for path in [&marker, &dir.join("metrics.db")] {
            if path.is_symlink() {
                return Err("refusing linked output".into());
            }
        }
        let guard = File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(marker)?;
        guard.try_lock()?;
        let mut db = Connection::open(dir.join("metrics.db"))?;
        db.pragma_update(None, "trusted_schema", false)?;
        let tx = db.transaction()?;
        tx.execute_batch(SCHEMA)?;
        tx.execute(
            "INSERT INTO window SELECT 1,?,?,? WHERE NOT EXISTS(SELECT 1 FROM window)",
            params![w.start, w.stop, replay],
        )?;
        if !tx.query_row(
            "SELECT version=1 AND start=? AND stop=? AND replay=? FROM window",
            params![w.start, w.stop, replay],
            |r| r.get::<_, bool>(0),
        )? {
            return Err("different observation window or mode".into());
        }
        tx.commit()?;
        Ok(Self {
            db,
            _guard: guard,
            w,
        })
    }

    fn due(&self, slot: i64) -> Result<Option<bool>> {
        let last: Option<i64> = self
            .db
            .query_row("SELECT max(slot) FROM samples", [], |r| r.get(0))?;
        if last.is_some_and(|prev| prev >= slot) {
            return Ok(None);
        }
        let deep: Option<i64> = self
            .db
            .query_row(
                "SELECT slot FROM samples WHERE json_type(data,'$.snapshot')='object'
             ORDER BY slot DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?;
        Ok(Some(
            slot == self.w.stop
                || last.is_some_and(|prev| slot - prev > 60)
                || deep.is_none_or(|prev| slot - prev >= 180),
        ))
    }

    fn save(&mut self, slot: i64, row: Value, copies: Option<(&Path, &Path)>) -> Result<bool> {
        let attached =
            copies.map(|(state, ledger)| snapshot::attach(&self.db, state, ledger).is_ok());
        let result = self.store(slot, row, attached);
        if attached == Some(true) {
            self.db
                .execute_batch("DETACH DATABASE ledger; DETACH DATABASE src")?;
        }
        result
    }

    fn store(
        &mut self,
        slot: i64,
        mut row: Value,
        snapshot_attached: Option<bool>,
    ) -> Result<bool> {
        let mut tx = self.db.transaction()?;
        if let Some(attached) = snapshot_attached {
            let mut sp = tx.savepoint()?;
            let result = if attached {
                snapshot::analyze(&sp, self.w, row["at"].as_i64().ok_or("missing time")?)
            } else {
                Err("copy".into())
            };
            match result {
                Ok(data) => {
                    row["snapshot"] = data;
                    sp.commit()?;
                }
                Err(_) => {
                    sp.rollback()?;
                    row["errors"]["snapshot"] = json!(if attached {
                        "invalid snapshot"
                    } else {
                        "cannot open copy"
                    });
                }
            }
        }
        tx.execute(
            "INSERT INTO samples VALUES(?,?,?)",
            params![slot, row["at"].as_i64(), row.to_string()],
        )?;
        tx.commit()?;
        let valid = row["errors"] == json!({});
        println!("{}", json!({"slot":slot,"errors":row["errors"]}));
        Ok(valid)
    }
}

fn sample(at: i64, deep: bool) -> Value {
    json!({"at":at,"deep":deep,"sources":{},"errors":{}})
}
fn main() -> Result<()> {
    #[cfg(unix)]
    unsafe {
        libc::umask(0o077);
    }
    let mut args = env::args().skip(1);
    let (mut dir, mut replay, mut start, mut seconds, mut once) = (None, None, None, 86400, false);
    let mut replay_ledger = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--directory" => dir = Some(PathBuf::from(args.next().ok_or("missing directory")?)),
            "--start" => start = Some(args.next().ok_or("missing epoch")?.parse()?),
            "--seconds" => seconds = args.next().ok_or("missing duration")?.parse()?,
            "--replay-snapshot" => {
                replay = Some(PathBuf::from(args.next().ok_or("missing snapshot")?))
            }
            "--replay-ledger" => {
                replay_ledger = Some(PathBuf::from(args.next().ok_or("missing ledger")?))
            }
            "--once" => once = true,
            _ => return Err("invalid canary-observe option".into()),
        }
    }
    if replay_ledger.is_some() && replay.is_none() {
        return Err("--replay-ledger requires --replay-snapshot".into());
    }
    let w = Window::new(start.ok_or("missing --start")?, seconds)?;
    let mut run = Run::open(&dir.ok_or("missing --directory")?, w, replay.is_some())?;
    if let Some(path) = replay {
        if run.due(w.start)?.is_none() {
            return Err("use a fresh replay directory".into());
        }
        let mut row = sample(now(), true);
        row["sources"]["snapshot"] = row["at"].clone();
        let ledger = replay_ledger.as_deref().unwrap_or(&path);
        if !run.save(w.start, row, Some((&path, ledger)))? {
            return Err("snapshot failed".into());
        }
        return Ok(());
    }
    loop {
        let time = now();
        if time >= w.stop + 100 && run.due(w.stop)?.is_some() {
            return Err("closing sample missed".into());
        }
        if let Some(slot) = w.slot(time)
            && let Some(deep) = run.due(slot)?
        {
            let mut row = sample(time, deep);
            let copy = sources::capture(&mut row, w);
            let paths = copy.as_ref().map(|d| {
                (
                    d.path().join("state.sqlite3"),
                    d.path().join("ledger.sqlite3"),
                )
            });
            let valid = run.save(
                slot,
                row,
                paths.as_ref().map(|(s, l)| (s.as_path(), l.as_path())),
            )?;
            if once && !valid {
                return Err("incomplete observation".into());
            }
        } else if once && w.slot(time).is_none() {
            return Err("outside observation window".into());
        }
        if once || time >= w.stop + 12 {
            break;
        }
        let next = if time < w.start {
            w.start
        } else {
            (w.start + ((time - w.start) / 60 + 1) * 60).min(w.stop)
        };
        let wake = if next == w.stop { w.stop + 12 } else { next };
        thread::sleep(Duration::from_secs((wake - now()).clamp(0, 60) as u64));
    }
    Ok(())
}
