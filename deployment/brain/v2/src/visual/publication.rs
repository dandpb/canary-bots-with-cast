//! Keep the Python publisher's lock names, journals and recovery protocol.
use super::*;
use crate::recording::canonical;
use std::io::{self, ErrorKind};

fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

fn linked(staged: &Path, target: &Path) -> io::Result<bool> {
    for path in [staged, target] {
        match fs::symlink_metadata(path) {
            Ok(m) if m.is_file() => (),
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        }
    }
    same_file::is_same_file(staged, target)
}

struct Publication {
    parent: PathBuf,
    prefix: String,
    names: [String; 2],
    lock: File,
}

impl Drop for Publication {
    fn drop(&mut self) {
        // A concurrent fork can keep the same open file description alive
        // until exec. End our ownership now, including on recovery errors.
        let _ = self.lock.unlock();
    }
}

impl Publication {
    fn lock(output: &Path) -> Result<Self> {
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .to_owned();
        let video = output
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or("invalid output name")?;
        #[cfg(windows)]
        let key = sha(video.to_lowercase());
        #[cfg(not(windows))]
        let key = sha(video);
        fs::create_dir_all(&parent)?;
        let path = parent.join(format!(".canary-publish-{key}.lock"));
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)?;
        lock.try_lock()
            .map_err(|_| "video destination has an active publisher")?;
        let publisher = Self {
            parent,
            prefix: format!(".canary-video-{key}-"),
            names: [video.to_owned(), format!("{video}.json")],
            lock,
        };
        publisher.recover()?;
        Ok(publisher)
    }

    fn transaction(&self, committed: bool) -> Value {
        let mut value = json!({"version":1,"video":self.names[0],"sidecar":self.names[1]});
        if committed {
            value["committed"] = true.into();
        }
        value
    }
    fn journal(&self, dir: &Path, committed: bool) -> Result<()> {
        let tmp = dir.join("transaction.tmp");
        // A crash may have left an unrenamed temporary journal.
        if tmp.try_exists()? {
            fs::remove_file(&tmp)?;
        }
        let mut file = File::create_new(&tmp)?;
        file.write_all(canonical(&self.transaction(committed)).as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(tmp, dir.join("transaction.json"))?;
        sync_dir(dir)?;
        Ok(())
    }
    fn recover(&self) -> Result<()> {
        for item in fs::read_dir(&self.parent)? {
            let item = item?;
            if !item.file_name().to_string_lossy().starts_with(&self.prefix)
                || !item.file_type()?.is_dir()
            {
                continue;
            }
            let dir = item.path();
            let journal = dir.join("transaction.json");
            match fs::symlink_metadata(&journal) {
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    if fs::read_dir(&dir)?.next().is_none() {
                        fs::remove_dir(dir)?;
                        sync_dir(&self.parent)?;
                    }
                    continue;
                }
                Err(e) => return Err(e.into()),
                Ok(m) if !m.is_file() || m.len() > 4096 => continue,
                _ => (),
            }
            let Ok(decision) = serde_json::from_slice::<Value>(&fs::read(&journal)?) else {
                continue;
            };
            let committed = decision == self.transaction(true);
            if !committed && decision != self.transaction(false) {
                continue;
            }
            // Untrusted journal data never chooses file names to delete.
            let pairs = self
                .names
                .each_ref()
                .map(|name| (dir.join(name), self.parent.join(name)));
            sync_dir(&self.parent)?;
            if committed {
                sync_dir(&dir)?;
            } else if linked(&pairs[0].0, &pairs[0].1)? && linked(&pairs[1].0, &pairs[1].1)? {
                // The completed decision must survive a crash between staging unlinks.
                self.journal(&dir, true)?;
            } else {
                for (staged, target) in &pairs {
                    if linked(staged, target)? {
                        fs::remove_file(target)?;
                    }
                }
            }
            sync_dir(&self.parent)?;
            for path in [
                pairs[0].0.clone(),
                pairs[1].0.clone(),
                dir.join("transaction.tmp"),
            ] {
                if let Err(e) = fs::remove_file(path)
                    && e.kind() != ErrorKind::NotFound
                {
                    return Err(e.into());
                }
            }
            sync_dir(&dir)?;
            fs::remove_file(journal)?;
            sync_dir(&dir)?;
            if fs::read_dir(&dir)?.next().is_none() {
                fs::remove_dir(dir)?;
            }
            sync_dir(&self.parent)?;
        }
        Ok(())
    }
    fn stage(&self, source: &Path, evidence: &Value) -> Result<()> {
        let dir = tempfile::Builder::new()
            .prefix(&self.prefix)
            .tempdir_in(&self.parent)?
            .keep();
        self.journal(&dir, false)?;
        let mut video = File::create_new(dir.join(&self.names[0]))?;
        io::copy(&mut File::open(source)?, &mut video)?;
        video.sync_all()?;
        let mut sidecar = File::create_new(dir.join(&self.names[1]))?;
        sidecar.write_all(canonical(evidence).as_bytes())?;
        sidecar.sync_all()?;
        sync_dir(&dir)?;
        sync_dir(&self.parent)?;
        let mut attempted = Vec::new();
        for name in &self.names {
            let staged = dir.join(name);
            let target = self.parent.join(name);
            attempted.push((staged.clone(), target.clone()));
            if let Err(e) = fs::hard_link(&staged, &target).and_then(|_| sync_dir(&self.parent)) {
                for (src, dst) in attempted.into_iter().rev() {
                    if linked(&src, &dst)? {
                        fs::remove_file(dst)?;
                    }
                }
                sync_dir(&self.parent)?;
                return Err(e.into());
            }
        }
        self.journal(&dir, true)
    }
}

pub(super) fn preflight(output: &Path) -> Result<()> {
    let publisher = Publication::lock(output)?;
    for name in &publisher.names {
        if publisher.parent.join(name).try_exists()? {
            return Err("choose a new .mp4 output and sidecar path".into());
        }
    }
    Ok(())
}

pub(super) fn publish(encoded: &Path, output: &Path, evidence: &Value) -> Result<()> {
    let publisher = Publication::lock(output)?;
    let result = publisher.stage(encoded, evidence);
    publisher.recover()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn publication_releases_lock_even_with_an_inherited_descriptor() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("video.mp4");
        let publisher = Publication::lock(&path)?;
        // Same open file description as a child holds between fork and exec.
        let inherited = publisher.lock.try_clone()?;
        assert!(Publication::lock(&path).is_err());
        drop(publisher);
        let next = Publication::lock(&path)?;
        drop(inherited);
        assert!(Publication::lock(&path).is_err());
        drop(next);
        preflight(&path)
    }

    #[test]
    fn active_lock_and_orphan_recovery_keep_foreign_names() -> Result<()> {
        for (count, replace, committed) in [
            (1, false, false),
            (1, true, false),
            (2, false, false),
            (2, false, true),
        ] {
            let root = tempfile::tempdir()?;
            let path = root.path().join("video.mp4");
            let p = Publication::lock(&path)?;
            assert!(preflight(&path).is_err());
            let dir = root.path().join(format!("{}crashed", p.prefix));
            fs::create_dir(&dir)?;
            p.journal(&dir, committed)?;
            for name in &p.names[..count] {
                fs::write(dir.join(name), "original")?;
                fs::hard_link(dir.join(name), root.path().join(name))?;
            }
            if committed {
                fs::remove_file(dir.join(&p.names[0]))?;
            }
            if replace {
                fs::remove_file(&path)?;
                fs::write(&path, "foreign")?;
            }
            drop(p);
            assert_eq!(preflight(&path).is_ok(), count == 1 && !replace);
            assert!(!dir.exists());
            assert_eq!(path.with_extension("mp4.json").exists(), count == 2);
            if replace || count == 2 {
                assert_eq!(
                    fs::read_to_string(path)?,
                    if replace { "foreign" } else { "original" }
                );
            }
        }
        Ok(())
    }

    #[test]
    fn collisions_roll_back_only_our_link() -> Result<()> {
        let root = tempfile::tempdir()?;
        let src = root.path().join("src");
        let video = root.path().join("out.mp4");
        let sidecar = video.with_extension("mp4.json");
        fs::write(&src, "video")?;
        fs::write(&sidecar, "other")?;
        assert!(publish(&src, &video, &json!({})).is_err());
        assert!(!video.exists());
        assert_eq!(fs::read_to_string(&sidecar)?, "other");
        fs::remove_file(&sidecar)?;
        publish(&src, &video, &json!({"ok":true}))?;
        assert_eq!(fs::read_to_string(video)?, "video");
        assert_eq!(fs::read_to_string(sidecar)?, r#"{"ok":true}"#);
        Ok(())
    }
}
