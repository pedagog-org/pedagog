//! `pedagog`, the command in each workspace session (`/opt/pedagog/bin`).

mod ask;
mod attempts;
mod daemon;
mod end;
mod marks;
mod restore;
mod results;
mod say;
mod shell;
mod submit;
mod title;

use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

use pedagog_core::api::local;

const USAGE: &str = "\
pedagog: your workspace session's command

  pedagog submit [--watch] [--end [--yes]]   submit your files to be graded
  pedagog results [SUBMISSION]               results: the submission that counts, or one you name
  pedagog attempts                           your attempts and their submissions
  pedagog end [--yes]                        end your session (it doesn't submit)
  pedagog restore                            what you can restore
  pedagog restore --attempt N | --submission N | --undo [--yes]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        Some("shell") => shell::main(&args[1..]),
        Some(command) => run(command, &args[1..]),
        None => {
            eprintln!("{USAGE}");
            64
        }
    };
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

fn run(command: &str, args: &[String]) -> i32 {
    let ctx = ask::Ctx {
        addr: local::ADDR.to_owned(),
        poll: Duration::from_secs(2),
    };
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    let stdin = std::io::stdin();
    let interactive = stdin.is_terminal();
    let mut input = stdin.lock();
    let mut io = ask::Io {
        out: &mut out,
        err: &mut err,
        input: &mut input,
        interactive,
    };
    if args.iter().any(|a| a == "--help" || a == "-h") {
        io.say(USAGE);
        return 0;
    }
    match command {
        "submit" => submit::main(&ctx, &mut io, args),
        "results" => results::main(&ctx, &mut io, args),
        "attempts" => attempts::main(&ctx, &mut io, args),
        "end" => end::main(&ctx, &mut io, args),
        "restore" => restore::main(&ctx, &mut io, args),
        "help" | "--help" | "-h" => {
            io.say(USAGE);
            0
        }
        other => {
            io.fail(
                &format!("pedagog has no command {other:?}"),
                &[],
                Some("`pedagog help` lists them"),
            );
            64
        }
    }
}
