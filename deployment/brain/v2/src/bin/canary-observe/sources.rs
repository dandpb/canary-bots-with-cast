use super::{Result, Window, now};
use serde_json::{Value, json};
use std::{
    io::Read,
    process::Command,
    time::{Duration, Instant},
};

fn docker(args: &[&str]) -> Result<String> {
    let out = Command::new("timeout")
        .args(["-k", "1s", "20s", "docker"])
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(if out.status.code() == Some(124) {
            "timeout"
        } else {
            "docker"
        }
        .into());
    }
    Ok(String::from_utf8(out.stdout)?)
}

const ROLES: [&str; 7] = [
    "brain",
    "monitor-snapshot",
    "monitor",
    "game",
    "database",
    "web",
    "eve",
];
fn services() -> Result<Value> {
    let containers = ROLES.map(|role| format!("canary-bots-wsl-{role}-1"));
    let mut args = vec![
        "inspect",
        "--format",
        r#"{{index .Config.Labels "com.docker.compose.project"}}|{{index .Config.Labels "com.docker.compose.service"}}|{{.Id}}|{{.Image}}|{{.State.StartedAt}}|{{.RestartCount}}|{{if and .State.Running .State.Health}}{{.State.Health.Status}}{{else}}{{.State.Status}}{{end}}|{{index .Config.Labels "org.opencontainers.image.revision"}}"#,
    ];
    args.extend(containers.iter().map(String::as_str));
    let raw = docker(&args)?;
    let mut data = json!({});
    if raw.lines().count() != ROLES.len() {
        return Err("inventory".into());
    }
    for (line, role) in raw.lines().zip(ROLES) {
        let fields: Vec<_> = line.split('|').collect();
        let [
            "canary-bots-wsl",
            service,
            id,
            image,
            boot,
            restarts,
            health,
            rev,
        ] = fields.as_slice()
        else {
            return Err("inventory".into());
        };
        if *service != role {
            return Err("identity".into());
        }
        data[role] = json!({"id":id,"image":image,"boot":boot,"revision":rev,"health":health,"restarts":restarts.parse::<u64>()?});
    }
    Ok(data)
}
fn view(api: &str) -> Result<(Value, u128)> {
    let start = Instant::now();
    let response = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(7))
        .build()?
        .get(format!("http://127.0.0.1:{api}"))
        .send()?
        .error_for_status()?;
    let mut raw = Vec::new();
    response.take(8 * 1024 * 1024 + 1).read_to_end(&mut raw)?;
    if raw.len() > 8 * 1024 * 1024 {
        return Err("size".into());
    }
    let mut v: Value = serde_json::from_slice(&raw)?;
    if let Some(data) = v.get_mut("data") {
        v = data.take();
    }
    Ok((v, start.elapsed().as_millis()))
}
fn live() -> Result<Value> {
    let (v, ms) = view("8091/api/state")?;
    let bot = v["bots"]
        .as_array()
        .and_then(|bots| bots.iter().find(|b| b["id"] == 65001))
        .ok_or("missing bot")?;
    let mut result = json!({"mode":v.get("mode").ok_or("missing mode")?,"ms":ms});
    for key in [
        "xp",
        "level",
        "alive",
        "observation_age",
        "state",
        "learning",
        "objective",
    ] {
        result[key] = bot[key].clone();
    }
    Ok(result)
}
fn monitor() -> Result<Value> {
    let (v, ms) = view("8092/api/monitor?window=3600")?;
    let mut world = json!({});
    if !v["world"].is_object() || !v["usage"]["available"].is_boolean() {
        return Err("monitor schema".into());
    }
    for key in [
        "online",
        "active",
        "humans",
        "awake",
        "hibernated",
        "population_available",
        "map_available",
    ] {
        world[key] = v["world"][key].clone();
    }
    Ok(json!({"ms":ms,"world":world,"usage":v["usage"]["available"],"budget":v["usage"]["budget"]}))
}
fn saved(w: Window) -> Result<Value> {
    let sql = format!(
        "START TRANSACTION READ ONLY; SELECT level,experience,UNIX_TIMESTAMP(),(SELECT count(*) FROM player_deaths WHERE player_id=65001 AND time>={} AND time<{}) FROM players WHERE id=65001; ROLLBACK;",
        w.start, w.stop
    );
    let raw = docker(&[
        "exec",
        "-i",
        "canary-bots-wsl-database-1",
        "sh",
        "-c",
        r#"MYSQL_PWD="$MARIADB_PASSWORD" mariadb -u canary canary -N -B -e "$1""#,
        "sh",
        &sql,
    ])?;
    let fields = raw
        .split_whitespace()
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let [level, xp, at, deaths] = fields.as_slice() else {
        return Err("missing player".into());
    };
    Ok(json!({"level":level,"xp":xp,"at":at,"deaths":deaths}))
}
fn stats() -> Result<Value> {
    let raw = docker(&[
        "stats",
        "--no-stream",
        "--format",
        "{{.CPUPerc}} {{.MemUsage}}",
        "canary-bots-wsl-brain-1",
    ])?;
    let mut fields = raw.split_whitespace();
    Ok(json!([
        fields
            .next()
            .ok_or("cpu")?
            .trim_end_matches('%')
            .parse::<f64>()?,
        fields.next().ok_or("memory")?
    ]))
}
fn failure(row: &mut Value, name: &str, error: &str) {
    row["errors"][name] = json!(match error {
        "timeout" | "docker" | "identity" | "inventory" | "missing bot" | "missing player"
        | "missing mode" | "monitor schema" => error,
        _ => "unavailable or invalid",
    });
}
fn read(row: &mut Value, name: &str, source: impl FnOnce() -> Result<Value>) {
    row["sources"][name] = json!(now());
    match source() {
        Ok(v) => row[name] = v,
        Err(e) => failure(row, name, &e.to_string()),
    }
}

pub fn stable(row: &mut Value, after: &Value) -> bool {
    if !row["services"].is_object()
        || ROLES.iter().any(|r| {
            ["id", "image", "boot", "restarts", "revision"]
                .iter()
                .any(|k| row["services"][r][k] != after[r][k])
        })
    {
        *row = json!({"at":row["at"],"deep":row["deep"],"sources":row["sources"],"errors":{"services":"deployment changed or unavailable"}});
        return false;
    }
    true
}
pub fn capture(row: &mut Value, w: Window) -> Option<tempfile::TempDir> {
    read(row, "services", services);
    if !row["services"].is_object() {
        return None;
    }
    read(row, "live", live);
    read(row, "saved", || saved(w));
    let mut copy = None;
    if row["deep"] == true {
        row["sources"]["snapshot"] = json!(now());
        let snapshot = || -> Result<tempfile::TempDir> {
            let dir = tempfile::tempdir_in("/dev/shm")?;
            // The publisher also supplies ledger.sqlite3 for a shared database.
            // Never interpret a missing or withdrawn ledger as zero spend.
            for name in ["state.sqlite3", "ledger.sqlite3"] {
                docker(&[
                    "cp",
                    &format!(
                        "canary-bots-wsl-monitor-snapshot-1:/var/lib/canary-monitor/snapshot/{name}"
                    ),
                    dir.path().join(name).to_str().ok_or("path")?,
                ])?;
            }
            Ok(dir)
        };
        match snapshot() {
            Ok(dir) => copy = Some(dir),
            Err(e) => failure(row, "snapshot", &e.to_string()),
        }
        read(row, "monitor", monitor);
        read(row, "native", || {
            Ok(json!(brain_v2::monitor::local_online()?))
        });
        read(row, "resources", stats);
    }
    if !stable(row, &services().unwrap_or(Value::Null)) {
        return None;
    }
    copy
}
