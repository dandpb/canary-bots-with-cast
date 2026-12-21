//! Atomically publish SQLite backups. A missing ledger must withdraw the previous copy.
use super::*;
use rusqlite::backup::{Backup, StepResult};
use std::{
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Component,
    thread,
};
use uuid::Uuid;

fn parent(path: &Path) -> Fallible<PathBuf> {
    let dir = path.parent().ok_or("invalid file path")?;
    Ok(if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    }
    .canonicalize()?)
}

pub(super) fn destination(path: &Path) -> Fallible<PathBuf> {
    if path.is_symlink() {
        return Err("symlink not allowed".into());
    }
    Ok(parent(path)?.join(path.file_name().ok_or("invalid path")?))
}

pub(super) fn same(a: &Path, b: &Path) -> bool {
    if let (Ok(a), Ok(b)) = (a.metadata(), b.metadata()) {
        return a.dev() == b.dev() && a.ino() == b.ino();
    }
    a == b
}

fn atomic(target: &Path, write: impl FnOnce(&Path) -> Fallible<()>) -> Fallible<()> {
    let temp = parent(target)?.join(format!(".snapshot-{}", Uuid::new_v4()));
    let result = write(&temp).and_then(|_| Ok(fs::rename(&temp, target)?));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

fn copy(source: &Path, target: &Path) -> Fallible<()> {
    let target = destination(target)?;
    if same(source, &target) {
        return Err("snapshot source must differ from target".into());
    }
    let reader = Connection::open_with_flags(
        source,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    reader.busy_timeout(Duration::from_millis(500))?;
    reader.execute_batch("PRAGMA query_only=ON")?;
    atomic(&target, |temp| {
        File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(temp)?;
        let mut db = Connection::open_with_flags(
            temp,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        let deadline = Instant::now() + Duration::from_secs(3);
        {
            let backup = Backup::new(&reader, &mut db)?;
            loop {
                let result = backup.step(256)?;
                if matches!(result, StepResult::Done) {
                    break;
                }
                if Instant::now() > deadline {
                    return Err("snapshot timed out".into());
                }
                if matches!(result, StepResult::Busy | StepResult::Locked) {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
        let mode: String = db.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
        if mode != "delete" {
            return Err("snapshot requires sidecar files".into());
        }
        db.close().map_err(|(_, e)| e)?;
        Ok(())
    })
}

pub fn snapshot(source: &Path, target: &Path) -> Result<(), String> {
    copy(source, target).map_err(|e| e.to_string())
}

fn mapped(root: &Path, value: &Value) -> Option<PathBuf> {
    let raw = value.as_str()?;
    if raw.is_empty() || raw.contains('\0') {
        return None;
    }
    let relative = Path::new(raw);
    if relative
        .components()
        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let path = destination(&root.join(relative)).ok()?;
    (path.starts_with(root) && path != root).then_some(path)
}

fn publish(source: &Path, target: &Path, manifest: &Path, ledger: &Path) -> Fallible<()> {
    let root = parent(source)?;
    let target = destination(target)?;
    let ledger = destination(ledger)?;
    if target.parent() != ledger.parent() || target == ledger || target.starts_with(&root) {
        return Err("use distinct files on a separate snapshot volume".into());
    }
    let config = load_configuration(manifest)
        .ok()
        .filter(|v| v["version"] == 1)
        .unwrap_or_default();
    let state = mapped(&root, &config["state_file"]);
    let budget = mapped(&root, &config["budget_file"]);
    let result = (|| -> Fallible<()> {
        copy(state.as_deref().unwrap_or(source), &target)?;
        match (state, budget) {
            (Some(a), Some(b)) if a == b => {
                atomic(&ledger, |temp| Ok(fs::hard_link(&target, temp)?))
            }
            (Some(_), Some(b)) => copy(&b, &ledger),
            _ => Err("missing monitor database mapping".into()),
        }
    })();
    if result.is_err()
        && let Err(e) = fs::remove_file(ledger)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e.into());
    }
    result
}

pub fn publish_snapshots(
    source: &Path,
    target: &Path,
    manifest: &Path,
    ledger: &Path,
) -> Result<(), String> {
    publish(source, target, manifest, ledger).map_err(|e| e.to_string())
}

pub fn run_snapshot(args: &[String]) -> Result<(), String> {
    let mut paths = vec![];
    let mut manifest = None;
    let mut ledger = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "--sources" => manifest = Some(Path::new(iter.next().ok_or("missing sources path")?)),
            "--ledger" => ledger = Some(Path::new(iter.next().ok_or("missing ledger path")?)),
            s if s.starts_with('-') => return Err("invalid snapshot option".into()),
            s => paths.push(Path::new(s)),
        }
    }
    if paths.len() != 2 || manifest.is_some() != ledger.is_some() {
        return Err("snapshot SOURCE TARGET [--sources FILE --ledger FILE]".into());
    }
    let mut healthy = None;
    loop {
        let ok = match manifest.zip(ledger) {
            Some((m, l)) => publish_snapshots(paths[0], paths[1], m, l),
            None => snapshot(paths[0], paths[1]),
        }
        .is_ok();
        if healthy != Some(ok) {
            if ok {
                println!("Cópia do Brain disponível.")
            } else {
                eprintln!("Cópia do Brain incompleta.")
            }
            healthy = Some(ok);
        }
        thread::sleep(Duration::from_secs(8));
    }
}
