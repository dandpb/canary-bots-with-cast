//! Bounded public projections for the Observatório. All source DBs open read-only.
//! World Map names use Unicode lowercase. Unlike Python casefold, this keeps names
//! such as "Straße" and "STRASSE" separate, including for persisted map history.
mod feeds;
mod history;
mod learning;
mod metrics;
mod snapshot;
#[cfg(test)]
mod tests;

use feeds::{Feeds, Frame, merge_roster, progress};
pub use feeds::{cast_directory, local_supervision_url, parse_census, validate_cast_endpoint};
use history::{History, Tracks};
use metrics::{brain_bots, episodes};
use regex::Regex;
use rusqlite::{Connection, OpenFlags, OptionalExtension, named_params, params};
use serde_json::{Value, json};
pub use snapshot::{publish_snapshots, run_snapshot, snapshot};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type Fallible<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
const MAX_BOTS: usize = 1500;
const MAX_NUMBER: i64 = (1 << 53) - 1;
const MAX_BODY: u64 = 512 * 1024;
fn now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn modified(path: &Path) -> Option<f64> {
    let t = path
        .metadata()
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_secs_f64();
    timestamp(&json!(t))
}

fn timestamp(x: &Value) -> Option<f64> {
    x.as_f64().filter(|v| *v > 0.0 && *v < 4102444800.)
}

fn current(at: Option<f64>, now: f64, age: f64) -> bool {
    at.is_some_and(|t| (-10.0..=age).contains(&(now - t)))
}

fn int(x: &Value, min: i64, max: i64) -> Option<i64> {
    x.as_i64().filter(|v| (min..=max).contains(v))
}

fn number(x: &Value) -> Option<i64> {
    int(x, 0, MAX_NUMBER)
}

fn code(x: &Value) -> Option<&str> {
    x.as_str().filter(|s| {
        (1..=64).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
    })
}

fn printable(s: &str) -> bool {
    static INVALID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{C}\p{Z}&&[^ ]]").unwrap());
    !s.is_empty() && s.chars().take(97).count() <= 96 && !INVALID.is_match(s)
}

fn name(x: &Value) -> Option<&str> {
    x.as_str().filter(|s| printable(s))
}

fn position(x: &Value) -> Option<[i64; 3]> {
    (x.as_array()?.len() == 3).then_some(())?;
    Some([
        int(&x[0], 0, 65535)?,
        int(&x[1], 0, 65535)?,
        int(&x[2], 0, 15)?,
    ])
}

fn digits(s: &str) -> bool {
    (1..=10).contains(&s.len()) && s.bytes().all(|x| x.is_ascii_digit())
}

fn guid(s: &str) -> Option<i64> {
    if !digits(s) || s.starts_with('0') {
        return None;
    }
    s.parse::<u32>().ok().map(i64::from)
}

fn window(seconds: i64) -> Result<(), String> {
    if (60..=604800).contains(&seconds) {
        Ok(())
    } else {
        Err("invalid analytics window".into())
    }
}

fn read_limited(reader: impl Read, n: u64) -> Fallible<Vec<u8>> {
    let mut data = Vec::new();
    reader.take(n + 1).read_to_end(&mut data)?;
    if data.len() as u64 > n {
        return Err("payload too large".into());
    }
    Ok(data)
}

pub fn load_configuration(path: &Path) -> Result<Value, String> {
    let data = File::open(path)
        .ok()
        .and_then(|f| read_limited(f, 65536).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    data.filter(Value::is_object)
        .ok_or_else(|| "invalid monitor configuration".into())
}

// Each request pins one read transaction. A slow aggregate must not stall the sampler.
fn read_db(path: &Path) -> Fallible<Connection> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.busy_timeout(Duration::from_millis(200))?;
    let deadline = Instant::now() + Duration::from_millis(800);
    db.progress_handler(1000, Some(move || Instant::now() >= deadline));
    db.execute_batch("PRAGMA query_only=ON; PRAGMA temp_store=MEMORY; BEGIN")?;
    Ok(db)
}

#[derive(Default, Clone)]
pub struct MonitorConfig {
    pub state: PathBuf,
    pub ledger: Option<PathBuf>,
    pub game_logs: Option<PathBuf>,
    pub history: Option<PathBuf>,
    pub hunt_catalog: Option<PathBuf>,
    pub cap_nanousd: Option<i64>,
    pub snapshot_max_age: Option<i64>,
    pub status_address: Option<(String, u16)>,
    pub world_map_url: Option<String>,
}

pub struct Analytics {
    config: MonitorConfig,
    feeds: Mutex<Feeds>,
    tracks: Mutex<Tracks>,
    hunts: HashMap<String, String>,
}

impl Analytics {
    pub fn new(config: MonitorConfig) -> Result<Self, String> {
        if config.snapshot_max_age.is_some_and(|v| v <= 0) {
            return Err("invalid snapshot max age".into());
        }
        let hunts = config
            .hunt_catalog
            .as_deref()
            .and_then(|path| learning::hunt_names(path).ok())
            .unwrap_or_default();
        let history = config
            .history
            .as_ref()
            .map(|path| History::open(path, &config))
            .transpose()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            config,
            feeds: Mutex::default(),
            tracks: Mutex::new(Tracks::new(history)),
            hunts,
        })
    }

    fn feeds(&self) -> Result<(Value, Option<Frame>), String> {
        Ok(self
            .feeds
            .lock()
            .map_err(|_| "feed lock unavailable")?
            .poll(&self.config))
    }

    fn capture(&self, bots: &[Value], frame: Option<&Frame>, at: f64) -> Result<Value, String> {
        Ok(self
            .tracks
            .lock()
            .map_err(|_| "tracks unavailable")?
            .capture(bots, frame, at))
    }

    pub fn sample(&self) -> Result<(), String> {
        let (_, frame) = self.feeds()?;
        let at = now();
        let db = read_db(&self.config.state).map_err(|e| e.to_string())?;
        let (bots, _) = brain_bots(&db, at).map_err(|e| e.to_string())?;
        drop(db);
        self.capture(&bots, frame.as_ref(), at)?;
        Ok(())
    }

    fn source_at(&self, at: f64) -> Fallible<Option<f64>> {
        let db = read_db(&self.config.state)?;
        if self.config.snapshot_max_age.is_some() {
            db.query_row("SELECT 1 FROM records LIMIT 1", [], |_| Ok(()))
                .optional()?;
            return Ok(modified(&self.config.state));
        }
        let t: Option<f64> = db.query_row(
            "SELECT MAX(observed) FROM (
                SELECT CASE WHEN json_valid(data) THEN
                    CASE WHEN json_type(data,'$.last_observation') IN ('integer','real')
                        THEN json_extract(data,'$.last_observation')
                    END
                END AS observed FROM records WHERE kind='status' LIMIT ?
            ) WHERE observed > 0 AND observed <= ?",
            params![MAX_BOTS, at + 10.],
            |r| r.get(0),
        )?;
        Ok(timestamp(&json!(t)))
    }

    pub fn live_status(&self) -> Result<Value, String> {
        let (world, _) = self.feeds()?;
        let at = now();
        let brain = self.source_at(at).ok().flatten();
        let source = |id: &str, t: Option<f64>, age: f64, available: bool| {
            let state = if t.is_none() {
                "unavailable"
            } else if available && current(t, at, age) {
                "current"
            } else {
                "stale"
            };
            json!({"id":id,"state":state,"last_at":t})
        };
        Ok(json!({
            "at": at,
            "sources": [
                source("brain", brain, self.config.snapshot_max_age.unwrap_or(10) as f64, true),
                source("game", timestamp(&world["status_sample_at"]), 20., world["status_available"] == true),
                source("world_map", timestamp(&world["map_sample_at"]), 120., world["map_available"] == true),
                {
                    "id": "population",
                    "state": world["population_state"],
                    "last_at": world["hibernation_at"]
                }
            ]
        }))
    }

    pub fn overview(&self, seconds: i64) -> Result<Value, String> {
        window(seconds)?;
        let (world, frame) = self.feeds()?;
        let at = now();
        let start = at - seconds as f64;
        let width = [60, 300, 900, 1800, 3600, 7200, 14400, 21600]
            .into_iter()
            .find(|w| seconds <= 48 * w)
            .unwrap();
        let db = read_db(&self.config.state).map_err(|e| e.to_string())?;
        let (mut bots, observed) = brain_bots(&db, at).map_err(|e| e.to_string())?;
        let tasks = episodes(&db, start, at, None).map_err(|e| e.to_string())?;
        let usage = metrics::read_usage(&self.config, &db, start, at, width)
            .unwrap_or_else(|_| metrics::unavailable());
        drop(db);
        for bot in bots.iter_mut().filter(|b| b["id"] == 65001) {
            let (saved, pending) = progress(self.config.game_logs.as_deref(), at, bot).unzip();
            bot["checkpoint_at"] = json!(saved);
            bot["pending_xp"] = json!(pending.flatten());
        }
        let mut coverage = self.capture(&bots, frame.as_ref(), at)?;
        coverage["brain_observed"] = json!(observed);
        coverage["brain_fresh"] = json!(bots.iter().filter(|b| b["fresh"] == true).count());
        coverage["brain_truncated"] = json!(observed > MAX_BOTS);
        coverage["world_map_bots"] = world["selected_count"].clone();
        coverage["world_map_history_frames"] = json!(
            self.feeds
                .lock()
                .map_err(|_| "feed unavailable")?
                .frames
                .len()
        );
        Ok(json!({
            "at": at,
            "window": {"start": start,
                "end": at,
                "seconds": seconds,
                "bucket_seconds": width},
            "world": world,
            "coverage": coverage,
            "bots": merge_roster(bots, frame),
            "usage": usage,
            "episodes": tasks
        }))
    }
}

/// Read the local game server's native TSQP count for host-side observations.
pub fn local_online() -> Fallible<u64> {
    feeds::native(&("127.0.0.1".into(), 7173))?["online"]
        .as_u64()
        .ok_or_else(|| "missing online count".into())
}
