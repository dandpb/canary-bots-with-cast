use brain_v2::{campaign, recording::ReplayReader, worker};
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs::File, io::Read, path::Path};

fn execute() -> Result<Value, Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let op = args
        .next()
        .ok_or("expected hash, preflight, demo, decisions, summary or run")?;
    let mut options = BTreeMap::new();
    let mut runs = vec![];
    let mut live = false;
    while let Some(k) = args.next() {
        if k == "--live" && !live && matches!(op.as_str(), "run" | "decisions") {
            live = true;
            continue;
        }
        let v = args
            .next()
            .filter(|a| !a.starts_with("--"))
            .ok_or("missing argument")?;
        if k == "--run" && op == "summary" {
            runs.push(v);
            continue;
        }
        let permitted = match op.as_str() {
            "run" | "preflight" => k == "--config",
            "summary" | "demo" => k == "--recording",
            "hash" => matches!(k.as_str(), "--fixture" | "--world-map"),
            "decisions" => matches!(k.as_str(), "--fixtures" | "--worker-config"),
            _ => false,
        };
        if !permitted || options.insert(k, v).is_some() {
            return Err("unexpected argument".into());
        }
    }
    let path = |k: &str| options.get(k).map(Path::new).ok_or("missing path");
    match op.as_str() {
        "hash" => Ok(
            json!({"initial_sha256":campaign::fixture_hash(path("--fixture")?,path("--world-map")?)?}),
        ),
        "run" | "preflight" => {
            let e: campaign::Experiment = serde_json::from_reader(File::open(path("--config")?)?)
                .map_err(|_| "invalid experiment")?;
            if op == "run" {
                campaign::run_campaign(&e, live, worker::run)
            } else {
                campaign::preflight(&e)
            }
        }
        "summary" if !runs.is_empty() => {
            Ok(ReplayReader::open(path("--recording")?)?.campaign(&runs)?)
        }
        "demo" => {
            let p = path("--recording")?;
            if p.try_exists()? || p.is_symlink() {
                return Err("demo requires a fresh recording".into());
            }
            let ids = campaign::demo(p)?;
            let conn = rusqlite::Connection::open_with_flags(
                p,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                    | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            let mode: String = conn.query_row("PRAGMA journal_mode=DELETE", [], |r| r.get(0))?;
            if mode != "delete" {
                return Err("could not finalize demo recording".into());
            }
            Ok(json!({"synthetic_runs":ids}))
        }
        "decisions" => {
            const MAX: u64 = 4 * 1024 * 1024;
            let mut buf = vec![];
            File::open(path("--fixtures")?)?
                .take(MAX + 1)
                .read_to_end(&mut buf)?;
            if buf.len() > MAX as usize {
                return Err("decision fixture exceeds 4 MiB".into());
            }
            let rows: Vec<Value> = serde_json::from_slice(&buf).map_err(|_| "invalid fixtures")?;
            campaign::evaluate_decisions(&rows, live, path("--worker-config").ok())
        }
        _ => Err("expected hash, preflight, demo, decisions, summary --run or run".into()),
    }
}
fn main() {
    match execute() {
        Ok(result) => println!("{result}"),
        Err(error) => {
            match error.to_string().as_str() {
                "compose_ownership_invalid"
                | "legacy_cleanup_required"
                | "game/provider execution requires --live" => eprintln!("{error}"),
                _ => eprintln!(
                    "Benchmark stopped. Check the private configuration and run artifacts."
                ),
            }
            std::process::exit(1);
        }
    }
}
