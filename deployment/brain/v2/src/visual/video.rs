use super::*;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn run(command: &mut Command, work: &Path, timeout: u64) -> Result<()> {
    let err = work.join("codec.err");
    let mut child = command
        .current_dir(work)
        .stdin(Stdio::null())
        .stderr(File::create(&err)?)
        .spawn()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let mut msg = Vec::new();
                File::open(err)?.take(1500).read_to_end(&mut msg)?;
                return Err(format!(
                    "video export failed ({status}): {}",
                    String::from_utf8_lossy(&msg)
                )
                .into());
            }
            Ok(None) if started.elapsed() < Duration::from_secs(timeout) => {
                std::thread::sleep(Duration::from_millis(25))
            }
            other => {
                let _ = child.kill();
                let _ = child.wait();
                other?;
                return Err("video export failed: codec timed out".into());
            }
        }
    }
}

pub(super) fn encode(
    work: &Path,
    playback: Playback,
    count: usize,
    chapters: Option<(usize, bool)>,
) -> Result<Value> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-v",
        "error",
        "-framerate",
        &playback.fps.to_string(),
    ]);
    if let Some((_, subtitles)) = chapters {
        cmd.args(["-f", "image2", "-c:v", "png", "-i", "image-%05d.png"]);
        if subtitles {
            cmd.args(["-f", "srt", "-i", "timeline.srt"]);
        }
        cmd.args([
            "-f",
            "ffmetadata",
            "-i",
            "chapters.txt",
            "-map_chapters",
            if subtitles { "2" } else { "1" },
        ]);
        if subtitles {
            cmd.args(["-c:s", "mov_text", "-disposition:s:0", "default"]);
        }
        cmd.args(["-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2"]);
    } else {
        cmd.args([
            "-threads",
            "1",
            "-filter_threads",
            "1",
            "-i",
            "frame-%06d.svg",
        ]);
    }
    cmd.args(["-frames:v", &count.to_string(), "-c:v", "libx264"]);
    if chapters.is_none() {
        cmd.args(["-threads", "2", "-crf", "22"]);
    }
    cmd.args([
        "-pix_fmt",
        "yuv420p",
        "-movflags",
        "+faststart",
        "rendered.mp4",
    ]);
    run(&mut cmd, work, if chapters.is_some() { 300 } else { 600 })?;

    let mut probe = Command::new("ffprobe");
    probe
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-count_frames",
            "-show_entries",
            if chapters.is_some() {
                "stream=nb_read_frames,width,height,duration:chapter=id"
            } else {
                "stream=nb_read_frames,width,height:format=duration"
            },
            "-of",
            "json",
            "rendered.mp4",
        ])
        .stdout(File::create(work.join("probe.json"))?);
    run(&mut probe, work, 180)?;
    let report: Value =
        serde_json::from_slice(&read_limited(&work.join("probe.json"), 4 * 1024 * 1024)?)?;
    let stream = &report["streams"][0];
    let duration = if chapters.is_some() {
        &stream["duration"]
    } else {
        &report["format"]["duration"]
    };
    let duration = duration
        .as_str()
        .ok_or("ffprobe returned no duration")?
        .parse::<f64>()?;
    if stream["nb_read_frames"].as_str() != Some(&count.to_string())
        || !duration.is_finite()
        || (duration - playback.seconds(count)).abs() > 1. / playback.fps as f64
        || unsigned(&stream["width"])? == 0
        || unsigned(&stream["height"])? == 0
        || match chapters {
            Some((n, _)) => report["chapters"].as_array().map(Vec::len) != Some(n),
            None => stream["width"] != 1280 || stream["height"] != 720,
        }
    {
        return Err("encoded video does not match the requested frames/duration".into());
    }
    let mut hash = Sha256::new();
    std::io::copy(&mut File::open(work.join("rendered.mp4"))?, &mut hash)?;
    Ok(
        json!({"video_sha256":format!("{:x}",hash.finalize()),"width":stream["width"],"height":stream["height"]}),
    )
}

fn screenshots(frames: &Path) -> Result<Vec<(u64, PathBuf)>> {
    let mut selected = Vec::new();
    for item in fs::read_dir(frames)? {
        let item = item?;
        let name = item.file_name();
        if let Some(ms) = name
            .to_str()
            .and_then(|s| s.strip_prefix("frame-"))
            .and_then(|s| s.strip_suffix(".png"))
            && ms.len() == 7
            && ms.bytes().all(|c| c.is_ascii_digit())
            && item.file_type()?.is_file()
        {
            selected.push((ms.parse()?, item.path()));
            if selected.len() > MAX_FRAMES {
                return Err("too many OTClient frame screenshots".into());
            }
        }
    }
    if selected.len() < 2 {
        return Err("provide two to 14,400 OTClient frame screenshots".into());
    }
    selected.sort_unstable();
    Ok(selected)
}

fn stage(
    work: &Path,
    selected: &[(u64, PathBuf)],
    playback: Playback,
    count: usize,
) -> Result<String> {
    let mut images = Sha256::new();
    let mut previous = None;
    let mut total = 0u64;
    for i in 0..count {
        let at = selected[0].0 as f64 + (i * 1000) as f64 * playback.speed / playback.fps as f64;
        let idx = selected.partition_point(|(t, _)| *t as f64 <= at) - 1;
        let src = &selected[idx].1;
        let target = work.join(format!("image-{i:05}.png"));
        if let Some((old, staged)) = &previous
            && idx == *old
        {
            fs::hard_link(staged, target)?;
            continue;
        }
        let bytes = read_limited(src, 16 * 1024 * 1024)?;
        total += bytes.len() as u64;
        if total > 4 * 1024 * 1024 * 1024 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("invalid PNG or frame staging size exceeds its limit".into());
        }
        write_new(&target, &bytes)?;
        images.update(
            src.file_name()
                .ok_or("invalid frame name")?
                .as_encoded_bytes(),
        );
        images.update(Sha256::digest(bytes));
        previous = Some((idx, target));
    }
    Ok(format!("{:x}", images.finalize()))
}

pub(super) fn visual(
    package: &Path,
    frames: &Path,
    output: &Path,
    playback: Playback,
) -> Result<Value> {
    playback.validate(output, 120.)?;
    publication::preflight(output)?;
    let mut manifest: Value =
        serde_json::from_slice(&read_limited(&package.join("manifest.json"), 65536)?)?;
    let timeline = read_limited(&package.join("timeline.json"), 128 * 1024 * 1024)?;
    if manifest["kind"] != "otclient-game-replay" || sha(&timeline) != manifest["timeline_sha256"] {
        return Err("visual timeline does not match the manifest".into());
    }
    let digest = read_limited(&frames.join("tape-sha256.txt"), 64)?;
    if digest.len() != 64 || std::str::from_utf8(&digest)? != manifest["tape_sha256"] {
        return Err("OTClient frames belong to a different tape".into());
    }
    let events: Vec<Value> = serde_json::from_slice(&timeline)?;
    if events.len() > MAX_EVENTS {
        return Err("visual timeline exceeds 20,000 events".into());
    }
    let selected = screenshots(frames)?;
    let start = selected[0].0;
    let end = selected[selected.len() - 1].0;
    let first = unsigned(&manifest["first_map_ms"])?;
    let last = unsigned(&manifest["capture"]["last_packet_ms"])?;
    let max_gap = selected
        .windows(2)
        .map(|pair| pair[1].0 - pair[0].0)
        .max()
        .unwrap();
    if first > start || start >= end || end > last || last > MAX_DURATION || max_gap > 500 {
        return Err("frames are out of capture bounds or have a gap above 500 ms".into());
    }
    if start - first > 1000 || last - end > 500 {
        return Err("frames do not cover the recorded viewport window".into());
    }
    let count =
        (((end - start) * playback.fps as u64) as f64 / (1000. * playback.speed)).ceil() as usize;
    if count > MAX_FRAMES {
        return Err("visual video exceeds 14,400 output frames".into());
    }
    let scratch = tempfile::tempdir()?;
    let work = scratch.path();
    let hash = stage(work, &selected, playback, count)?;
    let (srt, chapters, n) = captions::build(&events, start, end, playback.speed)?;
    write_new(&work.join("chapters.txt"), chapters)?;
    if !srt.is_empty() {
        write_new(&work.join("timeline.srt"), &srt)?;
    }
    let verified = encode(work, playback, count, Some((n, !srt.is_empty())))?;
    let extra = json!({"kind":"otclient-timelapse","start_ms":start,"end_ms":end,"input_frames":selected.len(),"max_frame_gap_ms":max_gap,
        "unrendered_lead_ms":start-first,"unrendered_tail_ms":last-end,"frames":count,"fps":playback.fps,"speed":playback.speed,"video_seconds":playback.seconds(count),
        "width":verified["width"],"height":verified["height"],"subtitles":!srt.is_empty(),"chapters":n,"frame_sha256":hash,"video_sha256":verified["video_sha256"]});
    manifest
        .as_object_mut()
        .ok_or("invalid manifest")?
        .extend(extra.as_object().unwrap().clone());
    publication::publish(&work.join("rendered.mp4"), output, &manifest)?;
    Ok(manifest)
}
