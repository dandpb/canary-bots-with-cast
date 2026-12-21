use super::*;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MAX_BYTES: u64 = 512 * 1024 * 1024;
const INTEGRITY: &str = "integrity.json";
const RUN: &str = "run.json";

fn publish(path: &Path, write: impl FnOnce(&mut File) -> Result<()>) -> Result<()> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(err)?;
    write(temp.as_file_mut())?;
    temp.persist_noclobber(path).map_err(err)?;
    Ok(())
}

pub fn export_archive(reader: &ReplayReader, run: &str, output: &Path) -> Result<()> {
    let meta = reader.run(run)?;
    publish(output, |file| {
        let mut archive = ZipWriter::new(file);
        let opts =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        let mut hashes = BTreeMap::new();
        {
            let mut write = |name: String, data: &Value| -> Result<()> {
                let encoded = canonical(&public_data(data));
                archive.start_file(&name, opts).map_err(err)?;
                archive.write_all(encoded.as_bytes()).map_err(err)?;
                hashes.insert(name, format!("{:x}", Sha256::digest(&encoded)));
                Ok(())
            };
            write(RUN.to_owned(), &meta)?;
            let mut batch = Vec::new();
            let mut segment = 0;
            reader.for_each_event(run, |e| {
                batch.push(e);
                if batch.len() == 1000 {
                    write(
                        format!("events-{segment:06}.json"),
                        &Value::Array(std::mem::take(&mut batch)),
                    )?;
                    segment += 1;
                }
                Ok(())
            })?;
            if !batch.is_empty() {
                write(format!("events-{segment:06}.json"), &Value::Array(batch))?;
            }
        }
        archive.start_file(INTEGRITY, opts).map_err(err)?;
        archive
            .write_all(canonical(&json!({"version":1,"sha256":hashes})).as_bytes())
            .map_err(err)?;
        archive.finish().map_err(err)?;
        Ok(())
    })
}

// zip indexes by name, silently coalescing duplicate entries. Compare with
// the actual directory count before trusting the member index. The bounded
// format needs neither ZIP64 directory counts nor multi-disk archives.
fn directory_count(file: &mut File) -> Result<usize> {
    let size = file.metadata().map_err(err)?.len();
    if size > MAX_BYTES + 16 * 1024 * 1024 {
        return Err("archive exceeds bounds".into());
    }
    let mut tail = vec![0u8; size.min(65535 + 22) as usize];
    file.seek(SeekFrom::End(-(tail.len() as i64)))
        .map_err(err)?;
    file.read_exact(&mut tail).map_err(err)?;
    file.rewind().map_err(err)?;
    for i in (0..tail.len().saturating_sub(21)).rev() {
        let bytes = &tail[i..];
        if bytes.starts_with(b"PK\x05\x06")
            && bytes.len() == 22 + u16::from_le_bytes([bytes[20], bytes[21]]) as usize
        {
            let n = u16::from_le_bytes([bytes[10], bytes[11]]) as usize;
            if bytes[4..8] != [0; 4] || bytes[8..10] != bytes[10..12] || !(2..=10002).contains(&n) {
                break;
            }
            return Ok(n);
        }
    }
    Err("invalid or oversized ZIP directory".into())
}
fn member(archive: &mut ZipArchive<File>, name: &str, expected: Option<&Value>) -> Result<Value> {
    let file = archive.by_name(name).map_err(err)?;
    let size = file.size();
    if size > MAX_BYTES {
        return Err("oversized member".into());
    }
    let mut data = Vec::new();
    file.take(size + 1).read_to_end(&mut data).map_err(err)?;
    if data.len() as u64 != size
        || expected
            .is_some_and(|hash| hash.as_str() != Some(&format!("{:x}", Sha256::digest(&data))))
    {
        return Err("archive integrity failure".into());
    }
    serde_json::from_slice(&data).map_err(err)
}
fn bounded_text(v: &Value, max: usize) -> bool {
    v.as_str()
        .is_some_and(|s| !s.is_empty() && s.chars().count() <= max)
}
fn valid_event(event: &Value) -> Result<()> {
    if !event.as_object().is_some_and(|o| o.len() == 7)
        || event["id"].as_u64().unwrap_or(0) == 0
        || !bounded_text(&event["key"], 256)
        || !bounded_text(&event["segment"], 128)
        || event["t_ms"].as_i64().unwrap_or(-1) < 0
        || event["wall"].as_f64().unwrap_or(-1.) < 0.
        || !event["kind"].as_str().is_some_and(kind_valid)
        || !event["data"].is_object()
    {
        return Err("invalid archived event".into());
    }
    let d = &event["data"];
    if event["kind"] == "sample" {
        let b: crate::Bot = serde_json::from_value(d["bot"].clone()).map_err(err)?;
        if b.id == 0
            || b.level == 0
            || b.name.chars().count() > 64
            || b.state.chars().count() > 32
            || b.health > 100
            || b.mana > 100
        {
            return Err("invalid archived sample".into());
        }
    }
    if event["kind"] == "lifecycle"
        && d.get("deaths").is_some()
        && (!d["deaths"].is_u64() || !d["world"].is_string())
    {
        return Err("invalid native lifecycle evidence".into());
    }
    Ok(())
}

pub fn import_archive(path: &Path, destination: &Path) -> Result<String> {
    let mut file = File::open(path).map_err(err)?;
    let count = directory_count(&mut file)?;
    let mut archive = ZipArchive::new(file).map_err(err)?;
    if archive.len() != count
        || !archive
            .decompressed_size()
            .is_some_and(|size| size <= MAX_BYTES as u128)
    {
        return Err("archive exceeds bounds or repeats members".into());
    }
    let integrity = member(&mut archive, INTEGRITY, None)?;
    let hashes = integrity["sha256"]
        .as_object()
        .ok_or("unsupported archive")?;
    if integrity["version"] != 1
        || hashes.len() + 1 != count
        || archive
            .file_names()
            .any(|name| name != INTEGRITY && !hashes.contains_key(name))
    {
        return Err("archive member manifest mismatch".into());
    }
    let mut batches = Vec::new();
    for key in hashes.keys().filter(|k| k.as_str() != RUN) {
        if key.len() != 18
            || !key.starts_with("events-")
            || !key.ends_with(".json")
            || !key.as_bytes()[7..13].iter().all(u8::is_ascii_digit)
        {
            return Err("unexpected archive member".into());
        }
        batches.push(key);
    }
    batches.sort_unstable();
    let meta = member(
        &mut archive,
        RUN,
        Some(hashes.get(RUN).ok_or("missing run")?),
    )?;
    let m = manifest(&meta["manifest"])?;
    let run = m["run_id"].as_str().unwrap();
    let status = meta["status"].as_str().ok_or("invalid archived status")?;
    if !meta.as_object().is_some_and(|o| o.len() == 8)
        || meta["id"] != run
        || !(status == "running" || terminal(status))
        || !meta["incomplete"].is_boolean()
        || meta["started"].as_f64().unwrap_or(-1.) < 0.
        || meta["updated"].as_f64().unwrap_or(-1.) < 0.
    {
        return Err("invalid archived run".into());
    }
    let mut incomplete = meta["incomplete"] == true;
    let mut keys = HashSet::new();
    let mut duration = 0;
    // Two passes bound decoded memory to one batch plus the unique event keys.
    // Recheck each digest during insertion, in case the archive changed.
    for key in &batches {
        let batch = member(&mut archive, key, Some(&hashes[*key]))?;
        for e in batch.as_array().ok_or("invalid event batch")? {
            valid_event(e)?;
            if !keys.insert(e["key"].as_str().unwrap().to_owned()) {
                return Err("archive repeats events".into());
            }
            duration = duration.max(e["t_ms"].as_i64().unwrap());
            incomplete |= e["kind"] == "gap";
        }
    }
    if meta["event_count"] != keys.len() || meta["duration_ms"] != duration {
        return Err("archive event count or duration mismatch".into());
    }
    drop(keys);
    let mut store = RecordingStore::open(destination)?;
    let tx = store
        .db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(err)?;
    if tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM replay_runs WHERE id=?)",
            [run],
            |r| r.get::<_, bool>(0),
        )
        .map_err(err)?
    {
        return Err("run identity already exists".into());
    }
    tx.execute("INSERT INTO replay_runs(id,manifest,status,incomplete,started,updated) VALUES(?,?,?,?,?,?)",params![run,canonical(&m),status,incomplete,meta["started"].as_f64(),meta["updated"].as_f64()]).map_err(err)?;
    for key in batches {
        let batch = member(&mut archive, key, Some(&hashes[key]))?;
        for e in batch.as_array().ok_or("invalid event batch")? {
            insert(&tx, run, e, false)?;
        }
    }
    tx.commit().map_err(err)?;
    Ok(run.to_owned())
}

pub fn export_report(reader: &ReplayReader, runs: &[String], output: &Path) -> Result<()> {
    if !(1..=4).contains(&runs.len()) {
        return Err("a portable report compares one to four runs".into());
    }
    let mut payload = json!({"runs":[],"events":{},"summaries":{}});
    let mut count = 0u64;
    for run in runs {
        let meta = reader.run(run)?;
        count = count.saturating_add(meta["event_count"].as_u64().unwrap_or(u64::MAX));
        if count > 20000 {
            return Err(
                "HTML report exceeds 20,000 events; export the full ZIP archive instead".into(),
            );
        }
        payload["runs"].as_array_mut().unwrap().push(meta);
    }
    for run in runs {
        payload["events"][run] = Value::Array(reader.all_events(run)?);
        payload["summaries"][run] = reader.summary(run)?;
    }
    let css = include_str!("../../../src/canary_brain/dashboard/replay.css");
    let js = include_str!("../../../src/canary_brain/dashboard/replay.js")
        .replace("</script", "<\\/script");
    let encoded = canonical(&public_data(&payload)).replace('<', "\\u003c");
    let html = include_str!("../../../src/canary_brain/dashboard/replay.html")
        .replace(
            r#"<link rel="stylesheet" href="/replay.css" />"#,
            &format!("<style>{css}</style>"),
        )
        .replace(r#"<script src="/replay.js" defer></script>"#, "")
        .replace(
            "</body>",
            &format!(
                "<script>window.REPLAY_ARCHIVE={encoded};</script><script>{js}</script></body>"
            ),
        );
    publish(output, |file| file.write_all(html.as_bytes()).map_err(err))
}
