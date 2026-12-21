//! One-way replay worker. Socket mode receives only; stdout is never a game channel.
use brain_v2::{Brain, Decision, MAX_PACKET};
use rusqlite::Connection;
use std::error::Error;
use std::fs::{DirBuilder, OpenOptions};
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut journal = None;
    let mut socket_dir = None;
    while let Some(key) = args.next() {
        let value = PathBuf::from(args.next().ok_or("expected path")?);
        match key.to_str() {
            Some("--journal") if journal.is_none() => journal = Some(value),
            Some("--socket-dir") if socket_dir.is_none() => socket_dir = Some(value),
            _ => return Err("usage: brain-v2 [--journal NEW_FILE] [--socket-dir NEW_DIR]".into()),
        }
    }
    let db = if let Some(path) = journal {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let db = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.execute("CREATE TABLE decisions (reason TEXT NOT NULL, bot TEXT, sequence TEXT, candidate TEXT, expires TEXT)",[])?;
        Some(db)
    } else {
        None
    };
    let mut brain = Brain::default();
    let mut out = io::stdout().lock();
    let mut process = |frame: &[u8]| -> Result<(), Box<dyn Error>> {
        let result = brain.step(frame).unwrap_or_else(|reason| Decision {
            reason,
            intent: None,
        });
        if let Some(db) = &db {
            let i = result.intent.as_ref();
            db.execute(
                "INSERT INTO decisions VALUES (?,?,?,?,?)",
                rusqlite::params![
                    result.reason,
                    i.map(|v| v.bot_id.to_string()),
                    i.map(|v| v.observation_sequence.to_string()),
                    i.map(|v| &v.candidate_id),
                    i.map(|v| v.expires_ms.to_string())
                ],
            )?;
        }
        serde_json::to_writer(&mut out, &result)?;
        writeln!(out)?;
        Ok(())
    };
    if let Some(dir) = socket_dir {
        DirBuilder::new().mode(0o700).create(&dir)?;
        let socket = UnixDatagram::bind(dir.join("shadow.sock"))?;
        let mut buf = [0; MAX_PACKET + 1];
        loop {
            let n = socket.recv(&mut buf)?;
            process(&buf[..n])?;
        }
    }
    let mut input = io::stdin().lock();
    let mut line = Vec::with_capacity(MAX_PACKET + 1);
    loop {
        line.clear();
        if input
            .by_ref()
            .take((MAX_PACKET + 1) as u64)
            .read_until(b'\n', &mut line)?
            == 0
        {
            break;
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        } else if line.len() > MAX_PACKET {
            input.skip_until(b'\n')?;
        }
        process(&line)?;
    }
    Ok(())
}
