mod cli;
mod codex;
mod core;
mod daemon;
mod gateway;
mod history;
mod local;
mod status_relay;
mod turn_guard;
mod ui;

use ui::run as run_ui;

fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match cli::run(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("codexer: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
