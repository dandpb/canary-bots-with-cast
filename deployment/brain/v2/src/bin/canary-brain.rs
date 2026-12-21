use brain_v2::{runtime_config, worker};
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};
fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    let result = match args.as_slice() {
        [serve, flag, path] if serve == "serve" && flag == "--config" => {
            let stop = Arc::new(AtomicBool::new(false));
            for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
                if signal_hook::flag::register(signal, stop.clone()).is_err() {
                    std::process::exit(1)
                }
            }
            runtime_config::load(Path::new(path))
                .and_then(|config| worker::run(config, stop))
                .map(|_| String::new())
        }
        _ => runtime_config::admin(&args),
    };
    match result {
        Ok(message) if !message.is_empty() => println!("{message}"),
        Ok(_) => {}
        Err(_) => {
            eprintln!(
                "Brain command failed. Check configuration, private paths and runtime state."
            );
            std::process::exit(1)
        }
    }
}
