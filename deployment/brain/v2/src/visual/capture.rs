use super::*;
use crate::recording::{ReplayReader, canonical};
use std::io::{BufRead, BufReader, BufWriter};

const MAX_TAPE: u64 = 128 * 1024 * 1024;
const MAX_LINE: u64 = 2 * 65535 + 32;
const HOLD_MS: u64 = 1000;
const PLAYER: &str = include_str!("../../../src/canary_brain/visual_capture.lua");

fn validate(info: &Value) -> Result<()> {
    if info.as_object().is_none_or(|v| v.len() != 8)
        || info["schema"] != 1
        || info["protocol"] != 1500
        || unsigned(&info["bot_id"])? == 0
        || !(1..1 << 53).contains(&unsigned(&info["wall_start_ms"])?)
        || !(1..=MAX_DURATION).contains(&unsigned(&info["last_packet_ms"])?)
        || !(1..=MAX_TAPE / 6).contains(&unsigned(&info["packets"])?)
        || info["bootstrap_map"] != true
        || !matches!(
            info["reason"].as_str(),
            Some("player_removed" | "time_limit" | "queue_limit" | "storage_limit")
        )
    {
        return Err("capture has no playable, finalized game tape".into());
    }
    Ok(())
}

fn copy_tape(src: &Path, dst: &Path, info: &Value) -> Result<(String, u64)> {
    let mut input = BufReader::new(File::open(src)?);
    let mut output = BufWriter::new(File::create_new(dst)?);
    let mut hash = Sha256::new();
    let mut row = Vec::new();
    let (mut count, mut size, mut last) = (0u64, 0u64, 0u64);
    let mut bootstrap = [b"43", b"17", b"0f", b"64"].into_iter().peekable();
    let mut first_map = None;
    let end = unsigned(&info["last_packet_ms"])?;
    let packets = unsigned(&info["packets"])?;
    loop {
        row.clear();
        let n = input
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut row)? as u64;
        if n == 0 {
            break;
        }
        size += n;
        let invalid = "invalid game packet line or tape exceeds its limit";
        if size > MAX_TAPE || n > MAX_LINE || count >= packets {
            return Err(invalid.into());
        }
        let text = std::str::from_utf8(&row)?
            .strip_prefix("< ")
            .and_then(|s| s.strip_suffix('\n'))
            .ok_or(invalid)?;
        let (clock, payload) = text.split_once(' ').ok_or(invalid)?;
        if clock.len() > 7
            || !clock.bytes().all(|c| c.is_ascii_digit())
            || payload.is_empty()
            || !payload.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f'))
        {
            return Err(invalid.into());
        }
        let elapsed = clock.parse::<u64>()?;
        if elapsed < last || elapsed > end || !payload.len().is_multiple_of(2) {
            return Err("invalid packet clock or hex length".into());
        }
        if count == 0 && !payload.starts_with("0043") {
            return Err("expected OTClient features with the first-packet padding".into());
        }
        let opcode = if count == 0 {
            &payload.as_bytes()[2..4]
        } else {
            &payload.as_bytes()[..2]
        };
        if bootstrap.next_if(|expected| opcode == *expected).is_some() && bootstrap.peek().is_none()
        {
            first_map = Some(elapsed);
        }
        hash.update(&row);
        output.write_all(&row)?;
        count += 1;
        last = elapsed;
    }
    let mismatch = "packet stream does not match the capture receipt";
    if count != packets || last != end {
        return Err(mismatch.into());
    }
    output.flush()?;
    Ok((format!("{:x}", hash.finalize()), first_map.ok_or(mismatch)?))
}

fn project(event: &Value) -> Option<Value> {
    let data = &event["data"];
    let kind = event["kind"].as_str()?;
    let mut result = json!({});
    let fields: &[&str] = match kind {
        "sample" => {
            let bot = &data["bot"];
            for key in ["position", "xp", "level", "health", "mana", "potions"] {
                if let Some(value) = bot.get(key) {
                    result[key] = value.clone();
                }
            }
            return Some(result);
        }
        "decision" => &[
            "decision_id",
            "phase",
            "candidate",
            "proposed",
            "selected",
            "source",
        ],
        "proposal" => &["decision_id", "candidate", "source"],
        "intent" => &[
            "decision_id",
            "action_id",
            "phase",
            "candidate",
            "action",
            "status",
            "mode",
        ],
        "outcome" => &["action_id", "status", "reason"],
        "reward" => &["action_id", "phase", "status", "reward"],
        "gap" => &["reason", "dropped"],
        "segment" => &["reason"],
        _ => return None,
    };
    let extra: &[&str] = if kind == "decision" && data["phase"] == "admission" {
        &[
            "status",
            "reason",
            "world",
            "observation_sequence",
            "latest_sequence",
            "action_id",
        ]
    } else {
        &[]
    };
    for &field in fields.iter().chain(extra) {
        match &data[field] {
            v @ Value::String(_) => result[field] = clip(v, 120).into(),
            v @ (Value::Bool(_) | Value::Number(_)) => result[field] = v.clone(),
            _ => (),
        }
    }
    if kind == "outcome" && data["metrics"].is_object() {
        result["metrics"] = json!({});
        for key in ["xp_delta", "supply_delta", "deaths", "progress"] {
            if data["metrics"][key].is_number() {
                result["metrics"][key] = data["metrics"][key].clone();
            }
        }
    }
    Some(result)
}

fn collect(recording: &Path, run: &str, info: &Value, offset: i64) -> Result<(Value, Vec<Value>)> {
    if offset.unsigned_abs() > 60_000 {
        return Err("a clock correction must be within one minute".into());
    }
    let reader = ReplayReader::open(recording)?;
    let metadata = reader.run(run)?;
    if metadata["manifest"]["bot_id"] != info["bot_id"] {
        return Err("telemetry and visual capture have different bot IDs".into());
    }
    let start = unsigned(&info["wall_start_ms"])? as i128;
    let end = unsigned(&info["last_packet_ms"])? as i128;
    let mut events = Vec::new();
    reader.for_each_event(run,|event|{
        let wall=event["wall"].as_f64().ok_or("invalid event wall time")?;
        let at=(wall*1000.).round_ties_even() as i64 as i128 - start + offset as i128;
        if (0..=end).contains(&at) && let Some(data)=project(&event) {
            if events.len()==MAX_EVENTS {return Err("visual timeline exceeds 20,000 events".into());}
            events.push(json!({"visual_ms":at as u64,"recording_ms":event["t_ms"],"kind":event["kind"],"data":data}));
        }
        Ok(())
    })?;
    events.sort_by_key(|e| e["visual_ms"].as_u64());
    Ok((metadata, events))
}

fn script(first: u64, last: u64, digest: &str) -> String {
    format!(
        "local firstMapMs, lastPacketMs = {first}, {last}\nlocal tapeSha = \"{digest}\"\n{}",
        PLAYER.replace("\r\n", "\n")
    )
}

pub(super) fn pack(
    capture: &Path,
    recording: &Path,
    run: &str,
    output: &Path,
    offset: i64,
) -> Result<Value> {
    let info: Value = serde_json::from_slice(&read_limited(&capture.join("capture.json"), 4096)?)?;
    validate(&info)?;
    let (metadata, events) = collect(recording, run, &info, offset)?;
    fs::create_dir(output)?;
    let (digest, first) = copy_tape(&capture.join("game.cam"), &output.join("game.cam"), &info)?;
    let script = script(first, unsigned(&info["last_packet_ms"])?, &digest);
    let count = events.len();
    let gaps = events.iter().filter(|e| e["kind"] == "gap").count();
    let segments = events.iter().filter(|e| e["kind"] == "segment").count();
    let timeline = canonical(&Value::Array(events));
    write_new(&output.join("timeline.json"), &timeline)?;
    write_new(&output.join("otclientrc.lua"), &script)?;

    let manifest = json!({
        "schema":1,"kind":"otclient-game-replay","capture":info,"first_map_ms":first,
        "tape_sha256":digest,"timeline_sha256":sha(&timeline),"player_script_sha256":sha(script),
        "run":metadata["id"],"synthetic_telemetry":metadata["manifest"]["synthetic"],
        "telemetry_status":metadata["status"],"telemetry_incomplete":metadata["incomplete"],
        "telemetry_events":count,"telemetry_gap_markers":gaps,
        "telemetry_segment_markers":segments,
        "clock":{"basis":"host wall clock at recorder ingestion","offset_ms":offset}
    });
    // Write last so interrupted packages cannot be mistaken for complete ones.
    write_new(&output.join("manifest.json"), canonical(&manifest))?;
    Ok(manifest)
}

fn copy_tree(src: &Path, dst: &Path, things: &Path) -> Result<()> {
    if !src.symlink_metadata()?.is_dir() {
        return Err("expected a local asset directory".into());
    }
    fs::create_dir(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        if src == things && entry.file_name() != "1500" {
            continue;
        }
        let target = dst.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &target, things)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), target)?;
        } else {
            return Err("runtime contains a link or special file".into());
        }
    }
    Ok(())
}

pub(super) fn stage(package: &Path, source: &Path, output: &Path, mode: &str) -> Result<Value> {
    let source = source.canonicalize()?;
    let output = std::path::absolute(output)?;
    let output = output
        .parent()
        .ok_or("invalid output")?
        .canonicalize()?
        .join(output.file_name().ok_or("invalid output")?);
    if output.starts_with(&source) {
        return Err("the isolated playback directory must be outside the source runtime".into());
    }
    let manifest: Value =
        serde_json::from_slice(&read_limited(&package.join("manifest.json"), 65536)?)?;
    if manifest["kind"] != "otclient-game-replay" || !matches!(mode, "watch" | "frames") {
        return Err("provide a finalized visual package and valid playback mode".into());
    }
    validate(&manifest["capture"])?;
    let first = unsigned(&manifest["first_map_ms"])?;
    let last = unsigned(&manifest["capture"]["last_packet_ms"])?;
    if first >= last {
        return Err("invalid visual window".into());
    }
    let digest = manifest["tape_sha256"]
        .as_str()
        .filter(|v| v.len() == 64 && v.bytes().all(|c| matches!(c,b'0'..=b'9'|b'a'..=b'f')))
        .ok_or("invalid tape digest")?;
    let script = script(first, last, digest);
    if sha(&script) != manifest["player_script_sha256"] {
        return Err("player script does not match the locally installed version".into());
    }
    let init = fs::read_to_string(source.join("init.lua"))?;
    let gate = "g_configs.loadSettings('/config.otml')";
    let things = source.join("data/things");
    let exe = source.join("otclient.exe");
    if init.matches(gate).count() != 1
        || init.matches("local ENABLE_SERVERS = true").count() != 1
        || !things.join("1500").is_dir()
        || !exe.symlink_metadata()?.is_file()
    {
        return Err(
            "choose the OTClient runtime with local protocol 1500 assets and otclient.exe".into(),
        );
    }
    fs::create_dir(&output)?;
    let runtime = output.join("runtime");
    let profile = output.join("profile");
    fs::create_dir(&runtime)?;
    fs::create_dir(&profile)?;
    fs::create_dir(runtime.join("records"))?;
    let tape = runtime.join("records/game.cam");
    let (actual, first_map) = copy_tape(&package.join("game.cam"), &tape, &manifest["capture"])?;
    if actual != digest || first_map != first {
        return Err("game tape does not match the manifest".into());
    }
    // Keep the viewport alive while the last screenshot is dispatched.
    writeln!(
        File::options().append(true).open(tape)?,
        "< {} 430000",
        last + HOLD_MS
    )?;
    for folder in ["modules", "data"] {
        copy_tree(&source.join(folder), &runtime.join(folder), &things)?;
    }
    fs::copy(exe, runtime.join("otclient.exe"))?;
    for entry in fs::read_dir(&source)? {
        let entry = entry?;
        if entry.file_type()?.is_file()
            && entry
                .path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
        {
            fs::copy(entry.path(), runtime.join(entry.file_name()))?;
        }
    }
    let profile_lua = serde_json::to_string(&profile.to_string_lossy().replace('\\', "/"))?;
    let guard = format!(
        r#"
local replayWriteDir = g_resources.getWriteDir():gsub('\\', '/'):gsub('/+$', '')
if replayWriteDir:lower() ~= ({profile_lua}):lower() then
    error("Expected the private replay profile before reading settings")
end
{gate}
g_configs.getSettings():setValue('locale', 'pt')"#
    );
    let init = init
        .replace(
            "local ENABLE_SERVERS = true",
            "local ENABLE_SERVERS = false",
        )
        .replace("g_modules.ensureModuleLoaded('client_mods')", "")
        .replace(gate, &guard)
        .replacen("Servers_init = {}", "Services = {}\nServers_init = {}", 1);
    write_new(&runtime.join("init.lua"), init)?;
    write_new(&runtime.join("otclientrc.lua"), script)?;
    let launch = json!({"argv":[runtime.join("otclient.exe"),format!("--user-dir={}",profile.display()),format!("--bot-replay={mode}")],
        "working_directory":runtime,"frames":profile.join("frames"),"playback_hold_ms":HOLD_MS});
    write_new(&output.join("launch.json"), canonical(&launch))?;
    Ok(launch)
}
