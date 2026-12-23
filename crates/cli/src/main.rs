//! `pedagog`, the command in each workspace session (`/opt/pedagog/bin`).

mod daemon;
mod marks;
mod shell;
mod title;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("shell") => shell::main(&args[1..]),
        _ => {
            eprintln!("usage: pedagog shell [BASH ARGS]");
            64
        }
    };
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}
