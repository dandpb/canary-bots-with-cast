use super::*;
use crate::recording::digest;
use std::process::Command;

const TAPE: &str = "< 0 00430000\n< 1 17\n< 2 0f\n< 10 64\n< 1000 83\n";

fn receipt() -> Value {
    json!({"schema":1,"bot_id":7,"protocol":1500,"wall_start_ms":1_000_000,
        "last_packet_ms":1000,"packets":5,"bootstrap_map":true,"reason":"player_removed"})
}

pub(super) fn recording(path: &Path) -> Result<()> {
    let db = rusqlite::Connection::open(path)?;
    db.execute_batch("PRAGMA user_version=1;
        CREATE TABLE replay_runs(id TEXT, manifest TEXT, status TEXT, incomplete INTEGER, started REAL, updated REAL);
        CREATE TABLE replay_events(id INTEGER PRIMARY KEY,run TEXT,event_key TEXT,segment TEXT,t_ms INTEGER,wall REAL,kind TEXT,data TEXT);")?;
    let manifest =
        json!({"participant":"Ação","model":"fake","bot_id":7,"synthetic":true,"sample_ms":1000});
    db.execute(
        "INSERT INTO replay_runs VALUES ('test',?,'completed',0,1000.0,1010.0)",
        [manifest.to_string()],
    )?;
    for (t, kind, data) in [
        (
            0,
            "sample",
            json!({"bot":{"id":7,"name":"<Bot>","vocation":1,"state":"idle","position":[100,100,7],"level":3,"xp":1000,"health":90,"mana":100,"potions":19,"alive":true}}),
        ),
        (
            500,
            "decision",
            json!({"phase":"admission","status":"vetoed","candidate":"retreat","reason":"unavailable","private":"never export"}),
        ),
        (900, "gap", json!({"reason":"missing"})),
        (10000, "operator", json!({"phase":"<image>"})),
    ] {
        db.execute("INSERT INTO replay_events(run,event_key,segment,t_ms,wall,kind,data) VALUES ('test','k','s',?,?,?,?)",rusqlite::params![t,1000.0+t as f64/1000.,kind,data.to_string()])?;
    }
    Ok(())
}

#[test]
fn pack_and_stage_isolated_client_with_trusted_script() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let db = root.join("test.db");
    recording(&db)?;
    let package = root.join("package");
    let source = root.join("original");
    let target = root.join("isolated");
    fs::write(root.join("capture.json"), receipt().to_string())?;
    fs::write(root.join("game.cam"), TAPE)?;
    let manifest = capture::pack(root, &db, "test", &package, 25)?;
    assert_eq!(manifest["first_map_ms"], 10);
    assert_eq!(manifest["telemetry_gap_markers"], 1);
    assert_eq!(manifest["tape_sha256"], sha(TAPE));
    let timeline = fs::read_to_string(package.join("timeline.json"))?;
    let events: Value = serde_json::from_str(&timeline)?;
    assert_eq!(events.as_array().unwrap().len(), 3);
    assert_eq!(events[1]["visual_ms"], 525);
    assert_eq!(events[1]["data"]["status"], "vetoed");
    assert!(!timeline.contains("private") && !timeline.contains("never export"));
    assert!(capture::pack(root, &db, "test", &package, 25).is_err());
    for name in ["data/things/1500", "data/things/1525", "modules", "mods"] {
        fs::create_dir_all(source.join(name))?;
    }
    let init = "local ENABLE_SERVERS = true\nServers_init = {}\ng_configs.loadSettings('/config.otml')\ng_modules.ensureModuleLoaded('client_mods')";
    fs::write(source.join("init.lua"), init)?;
    fs::write(source.join("otclient.exe"), "fixture")?;
    fs::write(source.join("config.otml"), "private")?;
    fs::write(package.join("otclientrc.lua"), "untrusted")?;
    assert!(capture::stage(&package, &source, &source.join("forbidden"), "watch").is_err());
    let launch = capture::stage(&package, &source, &target, "frames")?;
    assert_eq!(launch["argv"][2], "--bot-replay=frames");
    let staged = target.join("runtime");
    assert_eq!(
        fs::read_to_string(staged.join("records/game.cam"))?,
        format!("{TAPE}< 2000 430000\n")
    );
    let rewritten = fs::read_to_string(staged.join("init.lua"))?;
    assert!(rewritten.find("getWriteDir") < rewritten.find("loadSettings"));
    assert!(rewritten.contains("ENABLE_SERVERS = false") && !rewritten.contains("client_mods"));
    assert_eq!(fs::read_to_string(source.join("init.lua"))?, init);
    assert_eq!(
        sha(fs::read(staged.join("otclientrc.lua"))?),
        manifest["player_script_sha256"]
    );
    for name in ["config.otml", "data/things/1525", "mods"] {
        assert!(!staged.join(name).exists());
    }
    Ok(())
}

#[test]
fn invalid_capture_never_finalizes_a_manifest() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let db = root.join("db");
    recording(&db)?;
    let mut invalid = receipt();
    invalid["bot_id"] = 8.into();
    fs::write(root.join("capture.json"), invalid.to_string())?;
    assert!(capture::pack(root, &db, "test", &root.join("bad"), 0).is_err());
    assert!(!root.join("bad").exists());
    fs::write(root.join("capture.json"), receipt().to_string())?;
    assert!(capture::pack(root, &db, "test", &root.join("bad"), i64::MIN).is_err());
    for (i, tape) in [
        TAPE.replace("< 1000", "> 1000"),
        TAPE.replace("0f", "0ff"),
        TAPE.replace("0043", "43"),
        TAPE.replace("< 1000", "< 9"),
        TAPE.trim_end().to_owned(),
        TAPE.replace("< 1 ", "< 3 "),
        TAPE.replace("0f", "1a"),
        "x".repeat(131104),
    ]
    .iter()
    .enumerate()
    {
        let out = root.join(format!("bad-{i}"));
        fs::write(root.join("game.cam"), tape)?;
        assert!(capture::pack(root, &db, "test", &out, 0).is_err());
        assert!(!out.join("manifest.json").exists());
    }
    Ok(())
}

fn available(svg: bool) -> bool {
    Command::new("ffprobe")
        .arg("-version")
        .output()
        .is_ok_and(|v| v.status.success())
        && Command::new("ffmpeg")
            .args(["-hide_banner", "-decoders"])
            .output()
            .is_ok_and(|v| {
                v.status.success()
                    && (!svg || String::from_utf8_lossy(&v.stdout).contains("librsvg"))
            })
}

#[test]
fn focused_video_preserves_reduced_samples() -> Result<()> {
    if !available(true) {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("source.db");
    let output = tmp.path().join("focused.mp4");
    recording(&db)?;
    let reduced =
        json!({"bot":{"id":7,"position":[100,100,7],"level":3,"xp":1000,"health":90,"alive":true}});
    let conn = rusqlite::Connection::open(&db)?;
    conn.execute(
        "UPDATE replay_events SET data=? WHERE kind='sample'",
        [reduced.to_string()],
    )?;
    let export = || {
        execute(&[
            "video".into(),
            "--recording".into(),
            db.display().to_string(),
            "--output".into(),
            output.display().to_string(),
            "--run=test".into(),
            "--speed=5".into(),
            "--fps=2".into(),
        ])
    };
    assert!(export().is_err());
    conn.execute("UPDATE replay_runs SET manifest=json_set(manifest,'$.participant','decision2-focus','$.bot_id',8)",[])?;
    assert!(export().is_err());
    conn.execute(
        "UPDATE replay_runs SET manifest=json_set(manifest,'$.bot_id',7)",
        [],
    )?;
    let result = export()?;
    assert_eq!(result["frames"], 4);
    assert_eq!(sha(fs::read(&output)?), result["video_sha256"]);
    Ok(())
}

#[test]
fn sampled_real_codec_and_recomputable_provenance() -> Result<()> {
    if !available(true) {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let db = tmp.path().join("source.db");
    let output = tmp.path().join("sample.mp4");
    recording(&db)?;
    let before = fs::read(&db)?;
    let result = execute(&[
        "video".into(),
        "--recording".into(),
        db.display().to_string(),
        "--output".into(),
        output.display().to_string(),
        "--run=test".into(),
        "--speed=5".into(),
        "--fps=2".into(),
    ])?;
    assert_eq!(result["frames"], 4);
    assert_eq!(result["source_events"], 4);
    assert_eq!(result["video_seconds"], 2.0);
    assert_eq!(sha(fs::read(&output)?), result["video_sha256"]);
    assert_eq!(
        result["source_evidence_sha256"],
        digest(&result["source_evidence"])
    );
    assert_eq!(
        result["render_input_sha256"],
        digest(&result["render_input"])
    );
    assert_eq!(
        result["source_snapshot_sha256"],
        digest(
            &json!({"metadata":result["source_metadata"],"events_sha256":result["source_events_sha256"],"events_until_ms":10000})
        )
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(output.with_extension("mp4.json"))?)?,
        result
    );
    assert_eq!(fs::read(&db)?, before);
    Ok(())
}

#[test]
fn visual_real_codec_and_bounded_frame_gaps() -> Result<()> {
    if !available(false) {
        return Ok(());
    }
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    let output = root.join("game.mp4");
    let timeline = r#"[{"visual_ms":500,"kind":"outcome","data":{"status":"accepted"}}]"#;
    let manifest = json!({"kind":"otclient-game-replay","timeline_sha256":sha(timeline),"tape_sha256":"ab".repeat(32),"first_map_ms":0,"capture":{"last_packet_ms":1000}});
    fs::write(root.join("manifest.json"), manifest.to_string())?;
    fs::write(root.join("timeline.json"), timeline)?;
    fs::write(root.join("tape-sha256.txt"), "ab".repeat(32))?;
    let png = root.join("test.png");
    assert!(
        Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=purple:size=32x16",
                "-frames:v",
                "1",
                "-threads",
                "1"
            ])
            .arg(&png)
            .status()?
            .success()
    );
    for t in (0..=1000).step_by(125) {
        fs::copy(&png, root.join(format!("frame-{t:07}.png")))?;
    }
    let playback = Playback { speed: 2., fps: 24 };
    let result = video::visual(root, root, &output, playback)?;
    assert_eq!(result["subtitles"], true);
    assert_eq!(result["chapters"], 1);
    assert_eq!(result["frames"], 12);
    assert_eq!(result["width"], 32);
    assert_eq!(result["height"], 16);
    assert_eq!(result["video_sha256"], sha(fs::read(output)?));
    for t in (125..=500).step_by(125) {
        fs::remove_file(root.join(format!("frame-{t:07}.png")))?;
    }
    assert!(
        video::visual(root, root, &root.join("gap.mp4"), playback)
            .unwrap_err()
            .to_string()
            .contains("gap")
    );
    Ok(())
}

#[test]
fn rejects_invalid_cli_and_window_options() {
    for args in [
        "visual-stage --mode",
        "video --speed 1 --speed 2",
        "visual-video --output out.mp4 --bogus x",
        "video --output x --run r --recording y --start-ms -1",
    ] {
        assert!(
            execute(
                &args
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            )
            .is_err()
        );
    }
    for speed in [f64::NAN, f64::INFINITY, 0., 121.] {
        assert!(
            Playback { speed, fps: 24 }
                .validate(Path::new("x.mp4"), 120.)
                .is_err()
        );
    }
}
