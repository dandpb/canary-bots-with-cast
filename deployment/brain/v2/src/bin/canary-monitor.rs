use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match brain_v2::operator::run_monitor(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            eprintln!("Monitor indisponível. Confira a configuração com --help.");
            ExitCode::FAILURE
        }
    }
}
