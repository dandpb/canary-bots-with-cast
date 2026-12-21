//! Replay a synthetic NDJSON event stream. Errors carry no packet or credential data.
use brain_v2::{MAX_PACKET, session::Session};
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut session = match args.as_slice() {
        [] => Session::memory()?,
        [mode, file] if mode == "--new" => Session::create(Path::new(file))?,
        [mode, source, file] if mode == "--from-v1" => {
            Session::from_v1(Path::new(source), Path::new(file))
                .map_err(|_| "snapshot import failed")?
        }
        [mode, file] if mode == "--resume" => Session::resume(Path::new(file))?,
        _ => {
            return Err(
                "usage: brain-replay [--new PATH | --resume PATH | --from-v1 SOURCE NEW_PATH]"
                    .into(),
            );
        }
    };
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    let mut frame = Vec::with_capacity(MAX_PACKET + 1);
    loop {
        frame.clear();
        if stdin
            .by_ref()
            .take(MAX_PACKET as u64 + 1)
            .read_until(b'\n', &mut frame)?
            == 0
        {
            break;
        }
        if frame.last() == Some(&b'\n') {
            frame.pop();
        } else if frame.len() > MAX_PACKET {
            stdin.skip_until(b'\n')?;
        }
        match session.process(&frame) {
            Ok(result) => serde_json::to_writer(&mut stdout, &result)?,
            Err(err) if err.is::<rusqlite::Error>() => return Err("replay storage failure".into()),
            Err(_) => write!(stdout, "{{\"reason\":\"invalid\"}}")?,
        }
        writeln!(stdout)?;
    }
    Ok(())
}
