//! Isolated, predeclared benchmarks. No game process or network request is
//! started by hashing, preflight, synthetic replay, or the default decision check.
use crate::recording::{RecordingStore, ReplayReader, canonical, digest, public_data};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, DirBuilder, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

mod docker;
mod fixtures;
mod runner;
pub use fixtures::{demo, evaluate_decisions};
pub use runner::run_campaign;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CAP: i64 = 50_000_000_000;
const CHARACTER: [&str; 6] = ["id", "level", "experience", "posx", "posy", "posz"];

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Participant {
    name: String,
    kind: String,
    gateway: Option<crate::gateway::GatewayConfiguration>,
}
impl Participant {
    fn mode(&self) -> &'static str {
        if self.kind == "native" {
            "shadow"
        } else {
            "active"
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Experiment {
    name: String,
    output: PathBuf,
    fixture: PathBuf,
    world_map: PathBuf,
    budget_file: PathBuf,
    gateway_credential: Option<PathBuf>,
    #[serde(default = "game")]
    game_image: String,
    #[serde(default = "db_image")]
    database_image: String,
    bot_id: u64,
    participants: Vec<Participant>,
    #[serde(default = "duration")]
    seconds: u32,
    #[serde(default = "repetitions")]
    repetitions: usize,
    #[serde(default = "frozen")]
    memory_mode: String,
    #[serde(default = "per_run")]
    run_cap_nanousd: i64,
    #[serde(default = "per_campaign")]
    campaign_cap_nanousd: i64,
    #[serde(default = "seed")]
    seed: i64,
    source_revision: String,
    #[serde(default = "timeout")]
    decision_timeout: f64,
    expected_initial_sha256: String,
}
fn game() -> String {
    "canary-bots-wsl-game:local".into()
}
fn db_image() -> String {
    "mariadb:11.4".into()
}
fn duration() -> u32 {
    1800
}
fn repetitions() -> usize {
    3
}
fn frozen() -> String {
    "frozen".into()
}
fn per_run() -> i64 {
    100_000_000
}
fn per_campaign() -> i64 {
    1_000_000_000
}
fn seed() -> i64 {
    42
}
fn timeout() -> f64 {
    10.0
}

fn valid_name(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}
fn pinned(image: &str) -> bool {
    let id = match image.split_once('@') {
        Some((name, id)) if !name.is_empty() && !name.contains(char::is_whitespace) => id,
        None => image,
        _ => return false,
    };
    id.strip_prefix("sha256:").is_some_and(|v| hex(v, 64))
}
fn check_path(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        || path.ancestors().any(Path::is_symlink)
    {
        return Err("experiment paths must be absolute and nonsymlink".into());
    }
    Ok(())
}
fn checked_file(p: &Path, private: bool) -> Result<File> {
    let f = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(p)?;
    let m = f.metadata()?;
    if !m.is_file() || (private && (m.mode() & 0o077 != 0 || m.nlink() != 1)) {
        return Err("invalid file type or permissions".into());
    }
    Ok(f)
}
fn read_json(p: &Path) -> Result<Value> {
    Ok(serde_json::from_reader(checked_file(p, false)?)?)
}
fn mkdir(p: &Path) -> Result<()> {
    DirBuilder::new().mode(0o700).create(p)?;
    Ok(())
}
fn publish(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or("missing parent")?;
    let tmp = dir.join(format!(
        ".{}.{}",
        path.file_name().unwrap_or_default().to_string_lossy(),
        Uuid::new_v4()
    ));
    let mut f = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        File::open(dir)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
fn publish_json(path: &Path, v: &Value) -> Result<()> {
    publish(path, canonical(v).as_bytes())
}

pub fn file_hash(p: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut checked_file(p, false)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}
fn enumerate(root: &Path, dir: &Path, files: &mut BTreeMap<String, String>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let p = entry?.path();
        let ty = p.symlink_metadata()?.file_type();
        if ty.is_dir() {
            enumerate(root, &p, files)?;
            continue;
        }
        if !ty.is_file() {
            return Err("fixture symlinks and special files are not supported".into());
        }
        let name = p
            .strip_prefix(root)?
            .to_str()
            .ok_or("invalid fixture filename")?;
        if ["secret", "credential", ".env"]
            .iter()
            .any(|x| name.to_ascii_lowercase().contains(x))
        {
            return Err("fixture must not contain credential files".into());
        }
        files.insert(name.to_string(), file_hash(&p)?);
    }
    Ok(())
}
pub fn fixture_hash(fixture: &Path, world_map: &Path) -> Result<String> {
    if fixture.is_symlink() || !fixture.is_dir() || world_map.is_symlink() || !world_map.is_file() {
        return Err("a local isolated fixture and world map are required".into());
    }
    let mut entries = BTreeMap::new();
    enumerate(fixture, fixture, &mut entries)?;
    if !entries.contains_key("database.sql") || !entries.contains_key("character.json") {
        return Err("fixture requires database.sql and character.json".into());
    }
    Ok(digest(
        &json!({"fixture":entries,"world_map":file_hash(world_map)?}),
    ))
}

impl Experiment {
    fn validate(&self) -> Result<()> {
        if !valid_name(&self.name, 40)
            || self.bot_id == 0
            || !(1..=8).contains(&self.participants.len())
            || !(10..=86400).contains(&self.seconds)
            || !(1..=50).contains(&self.repetitions)
            || !matches!(self.memory_mode.as_str(), "frozen" | "independent")
            || !(1..=CAP).contains(&self.run_cap_nanousd)
            || !(1..=CAP).contains(&self.campaign_cap_nanousd)
            || !(1..=128).contains(&self.source_revision.chars().count())
            || !(0.1..=30.).contains(&self.decision_timeout)
            || !hex(&self.expected_initial_sha256, 64)
            || self
                .seed
                .checked_add((self.repetitions - 1) as i64)
                .is_none()
        {
            return Err("invalid campaign configuration".into());
        }
        let mut names = BTreeSet::new();
        for p in &self.participants {
            if !valid_name(&p.name, 48)
                || !names.insert(&p.name)
                || !matches!(p.kind.as_str(), "native" | "fake" | "litellm")
                || (p.kind == "litellm") != p.gateway.is_some()
            {
                return Err("invalid or duplicate participant".into());
            }
            if let Some(g) = &p.gateway {
                g.validate()?;
            }
            if self
                .output
                .join(format!(
                    "{}-{}/socket/worker.sock",
                    p.name,
                    self.repetitions - 1
                ))
                .as_os_str()
                .len()
                >= 108
            {
                return Err("output too long for private Unix socket".into());
            }
        }
        for p in [
            &self.output,
            &self.fixture,
            &self.world_map,
            &self.budget_file,
        ] {
            check_path(p)?;
        }
        for p in [&self.output, &self.world_map] {
            if p.to_string_lossy().contains([':', '$', '\n', '\r']) {
                return Err("unsafe Compose bind path".into());
            }
        }
        if self.output.starts_with(&self.fixture)
            || self.fixture.starts_with(&self.output)
            || self.budget_file.starts_with(&self.output)
            || self.budget_file.starts_with(&self.fixture)
            || self.world_map.starts_with(&self.output)
        {
            return Err("output, fixtures and shared ledger must be separate".into());
        }
        for image in [&self.game_image, &self.database_image] {
            if image.is_empty() || image.contains(['$', '\n', '\r']) {
                return Err("invalid image".into());
            }
            if self.paid() > 0 && !pinned(image) {
                return Err("provider campaigns require immutable image IDs".into());
            }
        }
        Ok(())
    }
    fn paid(&self) -> i64 {
        self.participants
            .iter()
            .filter(|p| p.gateway.is_some())
            .count() as i64
    }
    fn recording(&self) -> PathBuf {
        self.output.join("recording.sqlite3")
    }
    fn identity(&self, p: &Participant, i: usize) -> String {
        format!("{}:{}:{}", self.name, p.name, i)
    }
    fn order(&self) -> impl Iterator<Item = (usize, &Participant)> {
        let n = self.participants.len();
        (0..self.repetitions)
            .flat_map(move |i| (0..n).map(move |j| (i, &self.participants[(i + j) % n])))
    }
    fn fingerprint(&self) -> Result<String> {
        Ok(digest(&serde_json::to_value(self)?))
    }
    fn check_key(&self) -> Result<()> {
        let p = self
            .gateway_credential
            .as_deref()
            .ok_or("missing private gateway credential")?;
        check_path(p)?;
        if p.starts_with(&self.output) || p.starts_with(&self.fixture) {
            return Err("private credential must be outside experiments".into());
        }
        let mut data = String::new();
        checked_file(p, true)?
            .take(65537)
            .read_to_string(&mut data)?;
        if data.len() > 65536
            || !data.lines().any(|line| {
                line.strip_prefix("LITELLM_API_KEY=")
                    .is_some_and(|v| !v.trim().is_empty())
            })
        {
            return Err("missing gateway key".into());
        }
        Ok(())
    }
}

// Never initialize or migrate the accounting authority as a preflight side effect.
// Read raw rows in one snapshot, including unsettled liabilities from older months.
fn budget(path: &Path, paid: bool) -> Result<Value> {
    let (spent, reserved): (i64, i64) = if !path.try_exists()? && !paid {
        (0, 0)
    } else {
        let db = read_db(path)?;
        let month = chrono::Utc::now()
            .with_timezone(&chrono_tz::America::Sao_Paulo)
            .format("%Y-%m")
            .to_string();
        let (s, r, bad): (i64, i64, bool) = db.query_row(
            "SELECT COALESCE(SUM(CASE WHEN month=? THEN spent ELSE 0 END),0),
             COALESCE(SUM(CASE WHEN spent IS NULL THEN reserved ELSE 0 END),0),
             COALESCE(MAX(typeof(reserved)!='integer' OR reserved<=0 OR
             (spent IS NOT NULL AND (typeof(spent)!='integer' OR spent<0))),0) FROM requests",
            [month],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        if bad {
            return Err("invalid legacy ledger".into());
        }
        (s, r)
    };
    Ok(
        json!({"cap":CAP,"spent":spent,"reserved":reserved,"available":CAP.saturating_sub(spent).saturating_sub(reserved).max(0)}),
    )
}
fn read_db(path: &Path) -> Result<Connection> {
    check_path(path)?;
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?)
}
fn prior(db: &Connection, id: &str, fingerprint: &str) -> Result<Option<String>> {
    let row: Option<(String, String)> = db
        .query_row(
            "SELECT status,manifest FROM replay_runs WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((status, manifest)) = row {
        if serde_json::from_str::<Value>(&manifest)?["configuration_sha256"] != fingerprint {
            return Err("recorded attempt has a different configuration".into());
        }
        Ok(Some(status))
    } else {
        Ok(None)
    }
}
pub fn preflight(e: &Experiment) -> Result<Value> {
    e.validate()?;
    let initial = fixture_hash(&e.fixture, &e.world_map)?;
    if initial != e.expected_initial_sha256 {
        return Err("initial fixture hash changed".into());
    }
    let character = read_json(&e.fixture.join("character.json"))?;
    if character.as_object().map(|o| o.len()) != Some(CHARACTER.len())
        || character["id"] != e.bot_id
        || !CHARACTER.iter().all(|k| character[k].is_u64())
    {
        return Err("invalid character progression or position".into());
    }
    let paid = e.paid() > 0;
    if paid {
        e.check_key()?
    }
    let liability = e.paid() * e.repetitions as i64 * e.run_cap_nanousd;
    if liability > e.campaign_cap_nanousd {
        return Err("campaign budget exceeded".into());
    }
    let budget = budget(&e.budget_file, paid)?;
    let mut remaining = liability;
    if e.recording().try_exists()? {
        let db = read_db(&e.recording())?;
        db.execute_batch("BEGIN")?;
        let hash = e.fingerprint()?;
        for (i, p) in e.order() {
            if prior(&db, &e.identity(p, i), &hash)?.is_some() && p.gateway.is_some() {
                remaining -= e.run_cap_nanousd;
            }
        }
    }
    if remaining
        > budget["available"]
            .as_i64()
            .ok_or("missing monthly balance")?
    {
        return Err("campaign exceeds shared monthly budget".into());
    }
    Ok(
        json!({"initial_sha256":initial,"runs":e.repetitions*e.participants.len(),"worst_case_nanousd":liability,"remaining_nanousd":remaining,"budget":budget,"character":character,"limitations":["Live world RNG and scheduling are not deterministic.","Initial world and character identity do not make later encounters identical."]}),
    )
}
