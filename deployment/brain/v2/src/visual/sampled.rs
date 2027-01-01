use super::*;
use crate::recording::{RecordedBot, focus_id, sample};
use crate::recording::{ReplayReader, canonical, digest};
use rusqlite::backup::{Backup, StepResult};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

const RENDERER_VERSION: u32 = 2;
const FONT: &str = "DejaVu Sans,sans-serif";
const NORMAL: &str = "#dbe7f4";
const MUTED: &str = "#91a8bf";
const GOLD: &str = "#f2bd56";
const GREEN: &str = "#39c9ae";

/// A long render must not hold the source WAL open.
fn snapshot(source: &Path, path: &Path) -> Result<ReplayReader> {
    let deadline = Instant::now() + Duration::from_secs(10);
    {
        let reader = ReplayReader::open(source)?;
        let mut db = rusqlite::Connection::open(path)?;
        let backup = Backup::new(reader.connection(), &mut db)?;
        loop {
            let step = backup.step(256)?;
            if Instant::now() > deadline {
                return Err("video source snapshot exceeded ten seconds".into());
            }
            match step {
                StepResult::Done => break,
                StepResult::More => continue,
                _ => std::thread::sleep(Duration::from_millis(25)),
            }
        }
    }
    Ok(ReplayReader::open(path)?)
}

fn rendered(event: &Value) -> Value {
    let kind = &event["kind"];
    let data = &event["data"];
    let mut fields = json!({});
    if kind == "sample" {
        let bot = &data["bot"];
        fields["bot"] = json!({"name":clip(&bot["name"],25)});
        for key in ["position", "level", "xp", "health", "mana", "potions"] {
            fields["bot"][key] = bot[key].clone();
        }
    } else {
        fields["phase"] = clip(data.get("phase").unwrap_or(kind), 90).into();
        if kind == "request" {
            for key in ["request_id", "spent_nanousd", "reserved_nanousd"] {
                if let Some(value) = data.get(key) {
                    fields[key] = value.clone();
                }
            }
        }
    }
    json!({"kind":kind,"t_ms":event["t_ms"],"data":fields})
}

fn clock(ms: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        ms / 3600000,
        ms / 60000 % 60,
        ms / 1000 % 60
    )
}

#[derive(Default)]
struct Bounds {
    floors: HashMap<i32, [i32; 4]>,
    first: Option<i32>,
}

impl Bounds {
    fn add(&mut self, [x, y, z]: [i32; 3]) {
        self.first.get_or_insert(z);
        let b = self.floors.entry(z).or_insert([x, y, x, y]);
        *b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
}

#[derive(Default)]
struct Projection {
    bot: Option<RecordedBot>,
    focus: Option<u64>,
    sample_ms: u64,
    at: u64,
    uncertain: bool,
    trail: VecDeque<Option<[i32; 3]>>,
    requests: HashMap<String, (u64, u64)>,
    spent: u128,
    reserved: u128,
    operators: u64,
    last: String,
}

impl Projection {
    fn new(sample_ms: u64) -> Self {
        Self {
            sample_ms,
            last: "recording begins".to_owned(),
            ..Default::default()
        }
    }

    fn stale(&self, at: u64) -> bool {
        self.uncertain
            || self.bot.is_none()
            || at.saturating_sub(self.at) > self.sample_ms.saturating_mul(3)
    }

    fn apply(&mut self, event: &Value) -> std::result::Result<(), String> {
        let data = &event["data"];
        let kind = &event["kind"];
        if kind == "sample" {
            let bot = sample(event, self.focus)?;
            let at = event["t_ms"].as_u64().ok_or("invalid sample time")?;
            if self.stale(at)
                || self
                    .bot
                    .as_ref()
                    .is_some_and(|old| old.position[2] != bot.position[2])
            {
                self.trail.push_back(None);
            }
            self.trail.push_back(Some(bot.position));
            while self.trail.len() > 300 {
                self.trail.pop_front();
            }
            self.bot = Some(bot);
            self.at = at;
            self.uncertain = false;
        } else {
            self.last = clip(data.get("phase").unwrap_or(kind), 90);
        }
        match kind.as_str() {
            Some("gap" | "segment") => self.uncertain = true,
            Some("operator") => self.operators += 1,
            Some("request") => {
                if let Some(id) = data["request_id"].as_str() {
                    let (old_spent, old_reserved) =
                        self.requests.get(id).copied().unwrap_or_default();
                    let amount = |key: &str, old| data.get(key).map_or(Some(old), Value::as_u64);
                    if let (Some(s), Some(r)) = (
                        amount("spent_nanousd", old_spent),
                        amount("reserved_nanousd", old_reserved),
                    ) {
                        self.requests.insert(id.to_owned(), (s, r));
                        self.spent = self.spent - old_spent as u128 + s as u128;
                        self.reserved = self.reserved - old_reserved as u128 + r as u128;
                    }
                }
            }
            _ => (),
        }
        Ok(())
    }

    fn frame(
        &self,
        manifest: &Value,
        at: u64,
        start: u64,
        end: u64,
        bounds: &Bounds,
    ) -> Result<String> {
        let stale = self.stale(at);
        let bot = self.bot.as_ref();
        let floor = bot
            .map(|b| b.position[2])
            .or(bounds.first)
            .ok_or("no sampled floor")?;
        let [x0, y0, x1, y1] = bounds
            .floors
            .get(&floor)
            .ok_or("unknown sampled floor")?
            .map(f64::from);
        let scale = (810. / (x1 - x0 + 6.).max(8.)).min(450. / (y1 - y0 + 6.).max(8.));
        let (cx, cy) = ((x0 + x1) / 2., (y0 + y1) / 2.);
        let px = |x: f64| 455. + (x - cx) * scale;
        let py = |y: f64| 370. + (y - cy) * scale;
        let text = |x: usize, y: usize, content: &str, size: u32, color: &str| {
            let safe = content
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            format!(r#"<text x="{x}" y="{y}" fill="{color}" font-size="{size}">{safe}</text>"#)
        };
        let mut svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="1280" height="720" viewBox="0 0 1280 720"><rect width="1280" height="720" fill="#0b1220"/><g font-family="{FONT}"><rect x="24" y="110" width="862" height="510" rx="16" fill="#132236"/><rect x="906" y="110" width="350" height="510" rx="16" fill="#132236"/>"##
        );
        svg += &text(28, 42, "BOT BIOGRAPHY / TIMELAPSE", 24, NORMAL);
        let label = if manifest["synthetic"] == true {
            "SIMULATED FIXTURE"
        } else {
            "SAMPLED POSITION REPLAY"
        };
        svg += &text(
            28,
            76,
            &format!(
                "{label}  |  {} / {}",
                clip(&manifest["participant"], 36),
                clip(&manifest["model"], 36)
            ),
            16,
            MUTED,
        );
        let step = (35. / scale).ceil().max(1.);
        let mut x = ((cx - 405. / scale) / step).floor() * step;
        while x < (cx + 405. / scale).ceil() {
            write!(
                svg,
                r##"<path d="M {:.1},145 V 595" stroke="#20334a"/>"##,
                px(x)
            )?;
            x += step;
        }
        let mut y = ((cy - 225. / scale) / step).floor() * step;
        while y < (cy + 225. / scale).ceil() {
            write!(
                svg,
                r##"<path d="M 50,{:.1} H 860" stroke="#20334a"/>"##,
                py(y)
            )?;
            y += step;
        }
        let mut points = Vec::new();
        for position in self.trail.iter().chain([&None]) {
            if let Some([x, y, z]) = position
                && *z == floor
            {
                points.push(format!("{:.1},{:.1}", px(*x as f64), py(*y as f64)));
            } else {
                if points.len() > 1 {
                    write!(
                        svg,
                        r##"<polyline points="{}" fill="none" stroke="#39c9ae" stroke-width="3"/>"##,
                        points.join(" ")
                    )?;
                }
                points.clear();
            }
        }
        if let Some(bot) = bot {
            let [x, y, _] = bot.position;
            let color = if stale { "#738497" } else { GOLD };
            write!(
                svg,
                r##"<circle cx="{:.1}" cy="{:.1}" r="9" fill="{color}" stroke="#fff" stroke-width="2"/>"##,
                px(x as f64),
                py(y as f64)
            )?;
            svg += &text(
                48,
                138,
                &format!("Floor {floor}  |  x={x}  y={y}"),
                16,
                NORMAL,
            );
        }
        let name = bot.map_or_else(
            || "No observed position".to_owned(),
            |b| {
                b.details.as_ref().map_or_else(
                    || "Name withheld".to_owned(),
                    |d| d.name.chars().take(25).collect(),
                )
            },
        );
        svg += &text(930, 152, &name, 21, NORMAL);
        svg += &text(
            930,
            190,
            &format!("Recorded clock  {}", clock(at)),
            17,
            GOLD,
        );
        let stat =
            |f: fn(&RecordedBot) -> u64| bot.map_or_else(|| "?".to_owned(), |b| f(b).to_string());
        let detail = |f: fn(&crate::Bot) -> u64| {
            bot.and_then(|b| b.details.as_ref())
                .map_or_else(|| "?".to_owned(), |b| f(b).to_string())
        };
        let rows = [
            format!("Level  {}", stat(|b| b.level as u64)),
            format!("XP  {}", stat(|b| b.xp)),
            format!("Health  {}%", stat(|b| b.health as u64)),
            format!("Mana  {}%", detail(|b| b.mana as u64)),
            format!("Potions  {}", detail(|b| b.potions as u64)),
            format!("Settled  {}{:.6}", "$", self.spent as f64 / 1e9),
            format!("Reserved  {}{:.6}", "$", self.reserved as f64 / 1e9),
            format!("Operator events  {}", self.operators),
        ];
        for (i, line) in rows.iter().enumerate() {
            svg += &text(930, 238 + i * 34, line, 18, NORMAL);
        }
        svg += &text(
            930,
            544,
            if stale {
                "GAP / last known state"
            } else {
                "Observed sample"
            },
            17,
            if stale { GOLD } else { GREEN },
        );
        svg += &text(
            930,
            577,
            &format!("Sample at {}", clock(self.at)),
            16,
            MUTED,
        );
        let progress = (at - start) as f64 / (end - start).max(1) as f64;
        write!(
            svg,
            r##"<rect x="28" y="644" width="1224" height="5" fill="#20334a"/><rect x="28" y="644" width="{:.1}" height="5" fill="#39c9ae"/>"##,
            1224. * progress
        )?;
        svg += &text(
            28,
            678,
            &format!("Last recorded event: {}", self.last),
            16,
            NORMAL,
        );
        svg += &text(
            28,
            706,
            "Sampled coordinates, no client footage. Missing observations are not reconstructed.",
            14,
            MUTED,
        );
        svg += "</g></svg>";
        Ok(svg)
    }
}

pub(super) fn export(
    recording: &Path,
    run: &str,
    output: &Path,
    playback: Playback,
    start: u64,
    end: Option<u64>,
) -> Result<Value> {
    playback.validate(output, 10_000.)?;
    publication::preflight(output)?;
    let scratch = tempfile::tempdir()?;
    let work = scratch.path();
    let copy = snapshot(recording, &work.join("recording.sqlite3"))?;
    let metadata = copy.run(run)?;
    let manifest = &metadata["manifest"];
    let duration = unsigned(&metadata["duration_ms"])?;
    let end = end.unwrap_or(duration);
    if start > end || end > duration {
        return Err("video window is outside the recorded timeline".into());
    }
    let count = (((end - start) as f64 / (1000. * playback.speed) * playback.fps as f64).ceil()
        as usize)
        .max(1);
    let seconds = playback.seconds(count);
    if count > MAX_FRAMES || seconds > 600. {
        return Err(
            "video exceeds 14400 frames or 600 seconds; shorten the window or increase speed"
                .into(),
        );
    }

    let mut raw = Sha256::new();
    let mut visible = Sha256::new();
    let mut n = 0u64;
    let mut prior = None;
    let mut bounds = Bounds::default();
    copy.ordered_events(run, end as i64, |mut event| {
        event.as_object_mut().ok_or("invalid event")?.remove("id");
        raw.update(canonical(&event));
        raw.update(b"\n");
        visible.update(canonical(&rendered(&event)));
        visible.update(b"\n");
        n += 1;
        if event["kind"] == "sample" {
            let bot = sample(&event, focus_id(manifest))?;
            if event["t_ms"].as_u64().ok_or("invalid sample time")? < start {
                prior = Some(bot.position);
            } else {
                bounds.add(bot.position);
            }
        }
        Ok(())
    })?;
    if let Some(p) = prior {
        bounds.add(p);
    }
    if bounds.first.is_none() {
        return Err("video requires at least one actual recorded position".into());
    }

    let mut projection = Projection {
        focus: focus_id(manifest),
        ..Projection::new(unsigned(&manifest["sample_ms"])?)
    };
    let mut next = 0;
    // Flush frames strictly before this event. Equal timestamps include all
    // events in id order, including the final event at the right boundary.
    let mut flush = |state: &Projection, before: Option<u64>| -> Result<()> {
        while next < count {
            let at = if count == 1 {
                end
            } else {
                start
                    + (((end - start) as u128 * next as u128) as f64 / (count - 1) as f64)
                        .round_ties_even() as u64
            };
            if before.is_some_and(|t| at >= t) {
                break;
            }
            write_new(
                &work.join(format!("frame-{next:06}.svg")),
                state.frame(manifest, at, start, end, &bounds)?,
            )?;
            next += 1;
        }
        Ok(())
    };
    copy.ordered_events(run, end as i64, |event| {
        flush(
            &projection,
            Some(event["t_ms"].as_u64().ok_or("invalid event time")?),
        )
        .map_err(|e| e.to_string())?;
        projection.apply(&event)
    })?;
    flush(&projection, None)?;
    drop(copy);
    let verified = video::encode(work, playback, count, None)?;
    let raw = format!("{:x}", raw.finalize());
    let source = json!({"manifest":{"participant":clip(&manifest["participant"],36),"model":clip(&manifest["model"],36),"synthetic":manifest["synthetic"],"sample_ms":manifest["sample_ms"]},
        "status":metadata["status"],"events_until_ms":end,"rendered_events_sha256":format!("{:x}",visible.finalize())});
    let source_digest = digest(&source);
    let render = json!({"renderer_version":RENDERER_VERSION,"source_evidence_sha256":source_digest,
        "start_ms":start,"end_ms":end,"fps":playback.fps,"speed":playback.speed,"frames":count,"width":1280,"height":720,
        "font":FONT,"codec":{"name":"libx264","pixel_format":"yuv420p","crf":22}});
    let evidence = json!({
        "version":2,"kind":"sampled-map-timelapse","source_evidence":source,"source_evidence_sha256":source_digest,
        "render_input":render,"render_input_sha256":digest(&render),"run":run,"manifest":manifest,
        "source_status":metadata["status"],"source_metadata":metadata,"source_events_sha256":raw,
        "source_snapshot_sha256":digest(&json!({"metadata":metadata,"events_sha256":raw,"events_until_ms":end})),
        "source_events":n,"start_ms":start,"end_ms":end,"frames":count,"fps":playback.fps,"requested_speed":playback.speed,
        "video_seconds":seconds,"effective_speed":(end-start) as f64/1000./seconds,"width":1280,"height":720,
        "limitations":["sampled coordinates, not client capture","no interpolation across observation gaps"],"video_sha256":verified["video_sha256"]
    });
    publication::publish(&work.join("rendered.mp4"), output, &evidence)?;
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn projection_breaks_path_and_deduplicates_requests() -> Result<()> {
        let sample = |t: u64, z: u8| {
            json!({"t_ms":t,"kind":"sample","data":{"bot":{
                "id":7,"name":"<Bot>","vocation":1,"state":"idle","position":[100,100,z],"level":3,"xp":1000,"health":90,"mana":100,"potions":19,"alive":true
            }}})
        };
        let mut bounds = Bounds::default();
        bounds.add([100, 100, 7]);
        bounds.add([100, 100, 8]);
        let manifest = json!({"synthetic":true,"model":"test","participant":"a"});
        let mut p = Projection::new(1000);
        p.apply(&sample(0, 7))?;
        assert!(p.stale(3001));
        p.apply(&json!({"kind":"gap","t_ms":1000,"data":{}}))?;
        let old = p.frame(&manifest, 1500, 0, 5000, &bounds)?;
        assert!(
            old.contains("GAP / last known state")
                && old.contains("SIMULATED FIXTURE")
                && old.contains("XP  1000")
        );
        p.apply(&sample(1500, 7))?;
        assert!(
            !p.frame(&manifest, 1500, 0, 5000, &bounds)?
                .contains("polyline")
        );
        p.apply(&sample(1600, 8))?;
        p.apply(&sample(1700, 7))?;
        for (s, r) in [(0, 100), (30, 0), (30, 0), (-1, 50)] {
            p.apply(&json!({"kind":"request","data":{"request_id":"same","spent_nanousd":s,"reserved_nanousd":r}}))?;
        }
        assert_eq!((p.spent, p.reserved), (30, 0));
        p.apply(&json!({"kind":"operator","data":{"phase":"<image>"}}))?;
        let frame = p.frame(&manifest, 2000, 0, 5000, &bounds)?;
        assert!(
            !frame.contains("polyline")
                && frame.contains("Observed sample")
                && frame.contains("&lt;image&gt;")
        );
        Ok(())
    }

    #[test]
    fn private_snapshot_releases_wal_and_preserves_metadata() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let source = tmp.path().join("source.db");
        super::super::tests::recording(&source)?;
        let writer = rusqlite::Connection::open(&source)?;
        writer.execute_batch("PRAGMA journal_mode=WAL; UPDATE replay_runs SET status='active';")?;
        let copy = snapshot(&source, &tmp.path().join("copy.db"))?;
        writer.execute_batch("UPDATE replay_runs SET status='completed';")?;
        let busy: i64 = writer.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0))?;
        assert_eq!(busy, 0);
        assert_eq!(copy.run("test")?["status"], "active");
        Ok(())
    }
}
