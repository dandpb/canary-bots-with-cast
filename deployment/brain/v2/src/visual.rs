//! Offline replay exports. No OTClient launch, game connection or provider calls.
mod captions;
mod capture;
mod publication;
mod sampled;
#[cfg(test)]
mod tests;
mod video;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const MAX_FRAMES: usize = 14_400;
const MAX_EVENTS: usize = 20_000;
const MAX_DURATION: u64 = 1_800_000;

fn read_limited(path: &Path, max: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(format!("{} exceeds size limit", path.display()).into());
    }
    Ok(bytes)
}

fn write_new(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    File::create_new(path)?.write_all(data.as_ref())?;
    Ok(())
}

fn sha(data: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(data))
}

fn unsigned(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .ok_or_else(|| "expected a nonnegative integer".into())
}

fn clip(value: &Value, max: usize) -> String {
    value
        .as_str()
        .unwrap_or_default()
        .chars()
        .take(max)
        .collect()
}

#[derive(Clone, Copy)]
struct Playback {
    speed: f64,
    fps: u32,
}

impl Playback {
    fn validate(self, output: &Path, max_speed: f64) -> Result<()> {
        if !(1.0..=max_speed).contains(&self.speed) || !(1..=60).contains(&self.fps) {
            return Err(format!("speed must be 1–{max_speed}x and FPS must be 1–60").into());
        }
        if !output
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("mp4"))
        {
            return Err("choose a new .mp4 output and sidecar path".into());
        }
        Ok(())
    }
    fn seconds(self, count: usize) -> f64 {
        count as f64 / self.fps as f64
    }
}

/// Operands start with the replay operation, e.g. `visual-stage --package …`.
pub fn execute(args: &[String]) -> std::result::Result<Value, String> {
    dispatch(args).map_err(|error| error.to_string())
}

fn dispatch(args: &[String]) -> Result<Value> {
    let (op, args) = args.split_first().ok_or("missing replay operation")?;
    let accepted: &[&str] = match op.as_str() {
        "visual-pack" => &["--capture", "--recording", "--run", "--offset-ms"],
        "visual-stage" => &["--package", "--runtime", "--mode"],
        "visual-video" => &["--package", "--frames", "--speed", "--fps"],
        "video" => &[
            "--recording",
            "--run",
            "--speed",
            "--fps",
            "--start-ms",
            "--end-ms",
        ],
        _ => return Err("unknown visual replay operation".into()),
    };
    let mut options = HashMap::new();
    let mut iter = args.iter().map(String::as_str);
    while let Some(arg) = iter.next() {
        let (key, value) = match arg.split_once('=') {
            Some(pair) => pair,
            None => (arg, iter.next().ok_or("missing replay argument")?),
        };
        if (key != "--output" && !accepted.contains(&key))
            || value.is_empty()
            || value.starts_with("--")
            || options.insert(key, value).is_some()
        {
            return Err(format!("invalid replay argument {key}").into());
        }
    }
    let get = |key: &str| {
        options
            .get(key)
            .copied()
            .ok_or_else(|| format!("missing {key}"))
    };
    let path = |key: &str| get(key).map(Path::new);
    let output = path("--output")?;
    let playback = Playback {
        speed: get("--speed")
            .unwrap_or(if op == "video" { "60" } else { "8" })
            .parse()?,
        fps: get("--fps").unwrap_or("24").parse()?,
    };
    match op.as_str() {
        "visual-pack" => capture::pack(
            path("--capture")?,
            path("--recording")?,
            get("--run")?,
            output,
            get("--offset-ms").unwrap_or("0").parse()?,
        ),
        "visual-stage" => capture::stage(
            path("--package")?,
            path("--runtime")?,
            output,
            get("--mode").unwrap_or("watch"),
        ),
        "visual-video" => video::visual(path("--package")?, path("--frames")?, output, playback),
        _ => sampled::export(
            path("--recording")?,
            get("--run")?,
            output,
            playback,
            get("--start-ms").unwrap_or("0").parse()?,
            options.get("--end-ms").map(|v| v.parse()).transpose()?,
        ),
    }
}
