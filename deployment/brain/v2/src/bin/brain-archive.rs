//! Local replay operations. No model, credential or gameplay access.
use brain_v2::{
    operator::OperatorServer,
    recording::{ReplayReader, export_archive, export_report, import_archive},
};
use serde_json::{Value, json};
use std::{path::PathBuf, process::ExitCode};

const HELP: &str = "brain-archive [replay] OPERATION --recording DB
  list | demo | serve [--port PORT]
  summary --run ID
  import --archive FILE.zip
  export --run ID --output FILE.zip
  report --run ID [--run ID ...] --output REPORT.html
  video | visual-pack | visual-stage | visual-video (visual replay options)";
fn execute(args: &[String]) -> Result<Value, String> {
    let args = if args.first().is_some_and(|s| s == "replay") {
        &args[1..]
    } else {
        args
    };
    let (op, args) = args.split_first().ok_or(HELP)?;
    let op = op.as_str();
    if matches!(
        op,
        "video" | "visual-pack" | "visual-stage" | "visual-video"
    ) {
        let mut visual = vec![op.to_owned()];
        visual.extend_from_slice(args);
        return brain_v2::visual::execute(&visual);
    }
    let mut recording = None;
    let mut archive = None;
    let mut output = None;
    let mut runs = Vec::new();
    let mut port = None;
    let mut args = args.iter();
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .filter(|s| !s.starts_with("--") && !s.is_empty())
            .ok_or(HELP)?;
        match flag.as_str() {
            "--recording" if recording.is_none() => recording = Some(PathBuf::from(value)),
            "--output" if output.is_none() && matches!(op, "export" | "report") => {
                output = Some(PathBuf::from(value))
            }
            "--archive" if archive.is_none() && op == "import" => {
                archive = Some(PathBuf::from(value))
            }
            "--run"
                if op == "report" || (runs.is_empty() && matches!(op, "export" | "summary")) =>
            {
                runs.push(value.clone())
            }
            "--port" if port.is_none() && op == "serve" => {
                port = Some(
                    value
                        .parse::<u16>()
                        .ok()
                        .filter(|p| *p >= 1024)
                        .ok_or("invalid local port")?,
                )
            }
            _ => return Err(HELP.into()),
        }
    }
    let path = recording.ok_or(HELP)?;
    match op {
        "demo" => {
            return Ok(
                json!({"synthetic_runs":brain_v2::campaign::demo(&path).map_err(|e|e.to_string())?}),
            );
        }
        "import" => return Ok(json!({"run":import_archive(&archive.ok_or(HELP)?,&path)?})),
        "serve" => {
            ReplayReader::open(&path)?;
            let port = port.unwrap_or(8092);
            let handle = OperatorServer::new(port)
                .with_replay(path)
                .start("127.0.0.1")?;
            println!("Read-only replay: http://127.0.0.1:{port}/replay");
            handle.wait()?;
            return Ok(Value::Null);
        }
        _ => (),
    }
    let reader = ReplayReader::open(path)?;
    match op {
        "list" => reader.runs(100, None),
        "summary" => reader.summary(runs.first().ok_or(HELP)?),
        "export" => {
            let file = output.ok_or(HELP)?;
            export_archive(&reader, runs.first().ok_or(HELP)?, &file)?;
            Ok(json!({"archive":file}))
        }
        "report" => {
            let file = output.ok_or(HELP)?;
            export_report(&reader, &runs, &file)?;
            Ok(json!({"report":file}))
        }
        _ => Err(HELP.into()),
    }
}
fn main() -> ExitCode {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.iter().any(|s| matches!(s.as_str(), "-h" | "--help")) {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match execute(&args) {
        Ok(v) => {
            if !v.is_null() {
                println!("{v:#}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
