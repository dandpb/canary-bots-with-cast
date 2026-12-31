use super::*;
use chrono::{DateTime, NaiveDateTime};
use reqwest::{Url, blocking::Client, redirect::Policy};
use std::{
    io::{Seek, SeekFrom},
    net::{TcpStream, ToSocketAddrs},
};

fn client(ms: u64) -> Fallible<Client> {
    Ok(Client::builder()
        .redirect(Policy::none())
        .no_proxy()
        .timeout(Duration::from_millis(ms))
        .build()?)
}

fn fetch(req: reqwest::blocking::RequestBuilder, max: u64) -> Fallible<Value> {
    let reply = req.header("Accept", "application/json").send()?;
    if reply.status() != 200 {
        return Err("feed unavailable".into());
    }
    Ok(serde_json::from_slice(&read_limited(reply, max)?)?)
}

pub fn validate_cast_endpoint(url: &str) -> Result<(), String> {
    static CAST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?i:https?://(?:127\.0\.0\.1|\[::1\]|localhost|web))(?::[0-9]+)?/login\.php$")
            .unwrap()
    });
    if !CAST.is_match(url) || !Url::parse(url).is_ok_and(|v| v.port() != Some(0)) {
        return Err("invalid local cast endpoint".into());
    }
    Ok(())
}

pub fn local_supervision_url(url: &str) -> Result<String, String> {
    static LOCAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(?i:http://(localhost|127\.0\.0\.1)):([0-9]+)/?$").unwrap());
    let c = LOCAL.captures(url).ok_or("invalid local supervision URL")?;
    let port = c[2]
        .parse::<u16>()
        .ok()
        .filter(|&p| p > 0)
        .ok_or("invalid supervision port")?;
    Ok(format!("http://{}:{port}/", c[1].to_ascii_lowercase()))
}

pub fn cast_directory(endpoint: &str) -> Result<Value, String> {
    validate_cast_endpoint(endpoint)?;
    directory(endpoint).map_err(|_| "Catálogo de cast indisponível.".into())
}

fn directory(endpoint: &str) -> Fallible<Value> {
    let reply = fetch(
        client(2000)?
            .post(endpoint)
            .json(&json!({"type":"login","accountname":"@cast","password":""})),
        1024 * 1024,
    )?;
    let data = &reply["playdata"];
    let rows = data["characters"]
        .as_array()
        .filter(|v| v.len() <= 2048)
        .ok_or("invalid cast catalog")?;
    let characters: Vec<_> = rows
        .iter()
        .filter_map(|r| {
            let label = name(&r["name"])?;
            Some(json!({
                "name": label,
                "level": r["level"].as_u64().filter(|&v|v > 0),
                "vocation": name(&r["vocation"])
            }))
        })
        .collect();
    Ok(json!({
        "account": "@cast",
        "world": name(&data["worlds"][0]["name"]),
        "characters": characters
    }))
}

#[derive(Clone)]
pub(super) struct Frame {
    pub at: f64,
    pub bots: HashMap<String, Value>,
    pub truncated: bool,
}

fn map(url: &str) -> Fallible<Frame> {
    let address = Url::parse(url)?;
    if !matches!(address.scheme(), "http" | "https")
        || !address.username().is_empty()
        || address.password().is_some()
        || address.fragment().is_some()
    {
        return Err("invalid map address".into());
    }
    let data = fetch(client(1500)?.get(address), MAX_BODY)?;
    let at = timestamp(&data["t"]).ok_or("invalid map timestamp")?;
    let markers = data["markers"].as_array().ok_or("invalid map")?;
    if !matches!(&data["error"], Value::Null | Value::Bool(false))
        && data["error"] != ""
        && data["error"] != 0
    {
        return Err("map unavailable".into());
    }
    let mut bots = HashMap::new();
    for row in markers.iter().take(MAX_BOTS) {
        let Some(fields) = row.as_array().filter(|v| v.len() == 6) else {
            continue;
        };
        let (Some(label), Some(level), Some(voc), Some(pos)) = (
            name(&row[0]),
            int(&row[1], 1, MAX_NUMBER),
            number(&row[2]),
            position(&json!(&fields[3..])),
        ) else {
            continue;
        };
        bots.insert(
            label.to_lowercase(),
            json!({
                "name": label,
                "level": level,
                "vocation": voc,
                "position": pos
            }),
        );
    }
    Ok(Frame {
        at,
        bots,
        truncated: markers.len() > MAX_BOTS,
    })
}

pub(super) fn merge_roster(mut bots: Vec<Value>, frame: Option<Frame>) -> Vec<Value> {
    let mut positions = frame.map(|f| f.bots).unwrap_or_default();
    for bot in &mut bots {
        if let Some(item) = name(&bot["name"]).and_then(|s| positions.remove(&s.to_lowercase())) {
            bot["in_world_map"] = json!(true);
            bot["world_map_position"] = item["position"].clone();
            bot["vocation"] = item["vocation"].clone();
            if bot["fresh"] != true {
                bot["position"] = item["position"].clone();
                bot["source"] = json!("world_map");
            }
        }
    }
    for item in positions.into_values() {
        bots.push(json!({
            "key": format!("world:{}", item["name"].as_str().unwrap()),
            "id": null,
            "name": item["name"],
            "level": item["level"],
            "vocation": item["vocation"],
            "position": item["position"],
            "state": null,
            "objective": null,
            "xp": null,
            "health": null,
            "last_observation": null,
            "fresh": false,
            "in_world_map": true,
            "source": "world_map",
            "autonomous": false,
            "learning": false
        }));
    }
    bots.sort_by_cached_key(|v| {
        (
            v["fresh"] != true,
            v["name"].as_str().unwrap_or_default().to_lowercase(),
            v["key"].as_str().unwrap_or_default().to_owned(),
        )
    });
    bots
}

pub(super) fn native(address: &(String, u16)) -> Fallible<Value> {
    let deadline = Instant::now() + Duration::from_millis(1500);
    let remaining = || {
        deadline
            .checked_duration_since(Instant::now())
            .ok_or("status timed out")
    };
    let mut socket = None;
    for addr in (address.0.as_str(), address.1).to_socket_addrs()? {
        if let Ok(s) = TcpStream::connect_timeout(&addr, remaining()?) {
            socket = Some(s);
            break;
        }
    }
    let mut socket = socket.ok_or("native status unavailable")?;
    socket.set_write_timeout(Some(remaining()?))?;
    socket.write_all(b"\x06\x00\xff\xffinfo")?;
    let mut data = vec![];
    while data.len() <= MAX_BODY as usize && !data.ends_with(b"</tsqp>") {
        socket.set_read_timeout(Some(remaining()?))?;
        let mut chunk = [0; 16384];
        let n = socket.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        data.extend_from_slice(&chunk[..n]);
    }
    parse_native(&data)
}

pub(super) fn parse_native(bytes: &[u8]) -> Fallible<Value> {
    use quick_xml::{Reader, events::Event};
    if bytes.len() > MAX_BODY as usize {
        return Err("oversized native frame".into());
    }
    let mut xml = Reader::from_reader(bytes);
    xml.config_mut().expand_empty_elements = true;
    let (mut depth, mut root) = (0, false);
    let mut players = None;
    let mut server = None;
    let mut monsters = None;
    loop {
        match xml.read_event()? {
            Event::Start(e) => {
                if depth == 0 {
                    if root || e.name().as_ref() != b"tsqp" {
                        return Err("invalid native root".into());
                    }
                    root = true;
                } else if depth == 1 {
                    let section = match e.name().as_ref() {
                        b"players" => Some(&mut players),
                        b"serverinfo" => Some(&mut server),
                        b"monsters" => Some(&mut monsters),
                        _ => None,
                    };
                    if let Some(section) = section
                        && section.is_none()
                    {
                        let mut fields = json!({});
                        for attr in e.attributes() {
                            let attr = attr?;
                            fields[std::str::from_utf8(attr.key.as_ref())?] =
                                json!(attr.decode_and_unescape_value(xml.decoder())?);
                        }
                        *section = Some(fields);
                    }
                }
                depth += 1;
            }
            Event::End(_) => depth -= 1,
            Event::DocType(_) => return Err("native DTD rejected".into()),
            Event::Text(t) if depth == 0 && !t.as_ref().iter().all(u8::is_ascii_whitespace) => {
                return Err("invalid native text".into());
            }
            Event::Eof => break,
            _ => (),
        }
    }
    if depth != 0 {
        return Err("incomplete native frame".into());
    }
    let p = players.ok_or("missing players")?;
    let s = server.ok_or("missing server")?;
    let count = |v: &Value| v.as_str().unwrap_or("0").parse::<u64>();
    Ok(json!({
        "online": p["online"].as_str().ok_or("missing online")?.parse::<u64>()?,
        "peak": count(&p["peak"])?,
        "uptime": count(&s["uptime"])?,
        "version": code(&s["version"]),
        "protocol": code(&s["client"]),
        "monsters": monsters.map(|m|count(&m["total"])).transpose()?
    }))
}

const COUNTERS: [&str; 9] = [
    "registered",
    "active",
    "awake",
    "hibernated",
    "materialized",
    "humans",
    "watched_bots",
    "viewers",
    "anchors",
];
pub fn parse_census(line: &str) -> Option<Value> {
    static LEGACY: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\[BotHibernation\]\s*([0-9]{1,10}) bots:\s*hibernated=([0-9]{1,10})\s+awake=([0-9]{1,10})(?:,\s*([0-9]{1,10}) real players)?$").unwrap()
    });
    let line = line.trim_end();
    let mut data = json!({
        "version": 2,
        "available": true,
        "reason": null,
        "legacy_tracked": null,
        "legacy_awake": null,
        "legacy_hibernated": null
    });
    for key in COUNTERS {
        data[key] = Value::Null;
    }
    if line.ends_with("[BotPopulation] v2 unavailable") {
        data["available"] = json!(false);
        data["reason"] = json!("native_unavailable");
    } else if let Some((_, text)) = line.rsplit_once("[BotPopulation] v2 ") {
        let mut values = [0_i64; 9];
        let mut parts = text.split(' ');
        for (key, out) in COUNTERS.into_iter().zip(&mut values) {
            let s = parts.next()?.strip_prefix(key)?.strip_prefix('=')?;
            if !digits(s) {
                return None;
            }
            *out = s.parse().ok()?;
            data[key] = json!(*out);
        }
        let [
            registered,
            active,
            awake,
            hibernated,
            materialized,
            humans,
            watched,
            viewers,
            anchors,
        ] = values;
        if parts.next().is_some()
            || awake + hibernated != active
            || active > registered
            || watched > materialized.min(viewers)
            || anchors < humans + watched
            || anchors > humans + materialized
        {
            return None;
        }
    } else {
        let c = LEGACY.captures(line)?;
        let n = |i| c.get(i)?.as_str().parse::<i64>().ok();
        if n(1)? != n(2)? + n(3)? {
            return None;
        }
        data["version"] = json!(1);
        data["anchors"] = json!(n(4));
        data["legacy_tracked"] = json!(n(1));
        data["legacy_hibernated"] = json!(n(2));
        data["legacy_awake"] = json!(n(3));
    }
    Some(data)
}

fn population(line: &str) -> Option<(f64, Value)> {
    if !line.contains("[BotPopulation]") && !line.contains("[BotHibernation]") {
        return None;
    }
    let iso = |s: &str| {
        DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.timestamp_micros() as f64 / 1e6)
    };
    if line.starts_with('{') {
        let v: Value = serde_json::from_str(line).ok()?;
        return Some((iso(v["time"].as_str()?)?, parse_census(v["log"].as_str()?)?));
    }
    let at = if line.starts_with('[') {
        NaiveDateTime::parse_from_str(line.get(1..20)?, "%Y-%d-%m %H:%M:%S")
            .ok()?
            .and_utc()
            .timestamp() as f64
    } else {
        iso(line.split_whitespace().next()?)?
    };
    Some((at, parse_census(line)?))
}

pub(super) fn hibernation(path: &Path, at: f64) -> Option<Value> {
    if path.is_symlink() {
        return None;
    }
    let mut files = if path.is_file() {
        vec![path.to_owned()]
    } else {
        fs::read_dir(path)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|s| s == "log") && !p.is_symlink() && p.is_file())
            .collect::<Vec<_>>()
    };
    files.sort_by_cached_key(|f| std::cmp::Reverse(f.metadata().and_then(|m| m.modified()).ok()));
    let mut best = None;
    for path in files.into_iter().take(4) {
        let mut log = File::open(path).ok()?;
        log.seek(SeekFrom::Start(
            log.metadata().ok()?.len().saturating_sub(131072),
        ))
        .ok()?;
        let mut bytes = vec![];
        log.take(131072).read_to_end(&mut bytes).ok()?;
        for (t, mut data) in String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(population)
        {
            if t <= 0. || t > at + 10. {
                continue;
            }
            let rank = (
                if at - t <= 120. {
                    data["version"].as_u64()?
                } else {
                    0
                },
                t,
            );
            if best.as_ref().is_none_or(|(k, _)| rank > *k) {
                data["hibernation_at"] = json!(t);
                best = Some((rank, data));
            }
        }
    }
    best.map(|(_, v)| v)
}

pub(super) fn progress(logs: Option<&Path>, at: f64, bot: &Value) -> Option<(f64, Option<i64>)> {
    let path = logs.filter(|p| !p.is_symlink())?;
    let path = (if path.is_dir() { path } else { path.parent()? }).join("progress-65001.json");
    if path.is_symlink() || !path.is_file() {
        return None;
    }
    let record: Value =
        serde_json::from_slice(&read_limited(File::open(path).ok()?, 512).ok()?).ok()?;
    let started = timestamp(&record["started_at"])?;
    let through = timestamp(&record["through"])?;
    let saved = timestamp(&record["saved_at"])?;
    let xp = number(&record["xp"])?;
    if !(started <= saved && saved <= through && through <= at && at - through <= 45.) {
        return None;
    }
    let pending = number(&bot["xp"])
        .filter(|&v| {
            bot["fresh"] == true
                && timestamp(&bot["last_observation"]).is_some_and(|t| t >= saved)
                && v >= xp
        })
        .map(|v| v - xp);
    Some((saved, pending))
}

#[derive(Default)]
pub(super) struct Feeds {
    pub frames: VecDeque<Frame>,
    status: Value,
    native_at: Option<f64>,
    census: Value,
    status_ok: bool,
    map_ok: bool,
    census_ok: bool,
    status_next: Option<Instant>,
    map_next: Option<Instant>,
    census_next: Option<Instant>,
}

fn due(next: &mut Option<Instant>, at: Instant, seconds: u64) -> bool {
    if next.is_some_and(|t| t > at) {
        return false;
    }
    *next = Some(at + Duration::from_secs(seconds));
    true
}

impl Feeds {
    pub fn poll(&mut self, cfg: &MonitorConfig) -> (Value, Option<Frame>) {
        let tick = Instant::now();
        if let Some(address) = &cfg.status_address
            && due(&mut self.status_next, tick, 10)
        {
            let result = native(address);
            self.status_ok = result.is_ok();
            if let Ok(v) = result {
                self.status = v;
                self.native_at = Some(now());
            }
        }
        if let Some(url) = &cfg.world_map_url
            && due(&mut self.map_next, tick, 30)
        {
            let result = map(url);
            self.map_ok = result.is_ok();
            if let Ok(f) = result
                && self.frames.back().is_none_or(|old| f.at > old.at)
            {
                if self.frames.len() >= 96 {
                    self.frames.pop_front();
                }
                self.frames.push_back(f);
            }
        }
        let at = now();
        if let Some(path) = &cfg.game_logs
            && due(&mut self.census_next, tick, 10)
        {
            let result = hibernation(path, at);
            self.census_ok = result.is_some();
            if let Some(v) = result {
                self.census = v;
            }
        }
        let t = timestamp(&self.census["hibernation_at"]);
        let fresh = self.census_ok && current(t, at, 120.);
        let data = if fresh { &self.census } else { &Value::Null };
        let state = if fresh && data["available"] == true {
            "current"
        } else if !fresh && t.is_some() {
            "stale"
        } else {
            "unavailable"
        };
        let f = self.frames.back();
        let mut world = json!({
            "online": null,
            "peak": null,
            "uptime": null,
            "version": null,
            "hibernating": data["hibernated"],
            "tracked_bots": data["active"],
            "real_players": data["humans"],
            "legacy_tracked": data["legacy_tracked"],
            "legacy_awake": data["legacy_awake"],
            "legacy_hibernated": data["legacy_hibernated"],
            "population_version": self.census["version"],
            "population_state": state,
            "population_reason": data["reason"],
            "hibernation_at": t,
            "status_configured": cfg.status_address.is_some(),
            "map_configured": cfg.world_map_url.is_some(),
            "status_available": self.status_ok,
            "status_sample_at": self.native_at,
            "map_available": self.map_ok,
            "population_available": state == "current",
            "map_sample_at": f.map(|v|v.at),
            "selected_count": f.map(|v|v.bots.len()),
            "map_truncated": f.is_some_and(|v|v.truncated)
        });
        for key in COUNTERS {
            world[key] = data[key].clone();
        }
        if self.status_ok
            && let Some(fields) = self.status.as_object()
        {
            world.as_object_mut().unwrap().extend(fields.clone());
        }
        (world, f.cloned())
    }
}
