//! `pedagog shell [BASH ARGS]`: every terminal's shell while the session
//! records terminals (the workspace's `pedagog-terminal` runs it). It opens
//! the terminal with the daemon, then runs bash in a pseudo-terminal of its
//! own, passing everything through and sending the daemon the output and
//! each command line (bash's PS0 hook marks them; `-c` names its own). In a
//! recorded terminal already, or when the daemon doesn't record, it's bash.
//! `pedagog shell --hook PID` gives the shells started in a recorded
//! terminal the same marks (`/etc/bash.bashrc` asks for them).

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pedagog_core::api::{TerminalEvent, TerminalOpen, TerminalOpened, local};
use rustix::termios::{self, OptionalActions, Termios, Winsize};

use crate::daemon::{self, Note, Opening};
use crate::marks::{Marks, Utf8};
use crate::title::{Title, foreground};

const BASH: &str = "/bin/bash";
/// How often the tab's title follows the program in front, at most.
const TITLE_EVERY: Duration = Duration::from_millis(100);
/// After bash exits, output still coming this long (from something it
/// left running) is the last kept.
const DRAIN: Duration = Duration::from_millis(100);
const SIZE: Winsize = Winsize {
    ws_row: 24,
    ws_col: 80,
    ws_xpixel: 0,
    ws_ypixel: 0,
};

pub const BANNER: &str = "This terminal is recorded: its commands and output are kept with your \
                          attempt, and you can read them in ~/history.";

/// Marks each command line for the record, in every interactive bash in a
/// recorded terminal, then locks it ([`LOCK_NOW`], [`LOCK_LATER`]) so
/// sourcing `~/.bashrc` again can't turn it off by accident.
const HOOK: &str = r#"if ! declare -F __pedagog_mark >/dev/null; then
__pedagog_mark() {
  local h
  h=$(HISTTIMEFORMAT= builtin history 1) || return
  [[ $h =~ ^[[:space:]]*([0-9]+)\*?[[:space:]]+(.*)$ ]] || return
  h=${BASH_REMATCH[2]}
  h=${h//$'\a'/}
  printf '\e]6973;%s;%s;%s\a' "$$" "${BASH_REMATCH[1]}" "${h//$'\e'/}"
}
__pedagog_lock() {
  [[ -n ${__pedagog_locked-} ]] && return
  { HISTCONTROL= HISTIGNORE= PS0='$(__pedagog_mark)'; } 2>/dev/null
  set -o history
  readonly PS0 HISTCONTROL HISTIGNORE __pedagog_locked=1
  readonly -f __pedagog_mark __pedagog_lock
  [[ ${PROMPT_COMMAND@a} == *a* ]] && unset 'PROMPT_COMMAND[9]'
}
PS0='$(__pedagog_mark)'
"#;

/// The terminal's own shell: its rcfile has read the start-up file.
const LOCK_NOW: &str = "__pedagog_lock\nfi\n";

/// A shell started in the terminal, from `/etc/bash.bashrc`: at the first
/// prompt, after `~/.bashrc` (whose `HISTCONTROL` would otherwise meet a
/// read-only variable). Not the first entry, which a `PROMPT_COMMAND=` in
/// `~/.bashrc` replaces.
const LOCK_LATER: &str = "PROMPT_COMMAND[9]=__pedagog_lock\nfi\n";

pub fn main(args: &[String]) -> i32 {
    if let [flag, shell] = args
        && flag == "--hook"
    {
        if let Some(text) = shell
            .parse()
            .ok()
            .and_then(|pid| hook(Path::new("/proc"), pid))
        {
            print!("{text}");
        }
        return 0;
    }
    match plan(local::ADDR, Path::new("/proc"), std::process::id(), args) {
        Plan::Bash => {
            let e = Command::new(BASH).args(args).exec();
            eprintln!("pedagog shell: running {BASH}: {e}");
            127
        }
        Plan::Record(t, command) => {
            let rc =
                std::env::temp_dir().join(format!("pedagog-shell-{}.bashrc", std::process::id()));
            let bash_args = match &command {
                Some(_) => args.to_vec(),
                None => {
                    let (text, bash_args) = interactive(&rc, args);
                    if let Err(e) = std::fs::write(&rc, text) {
                        eprintln!("pedagog shell: {}: {e}", rc.display());
                    }
                    println!("{BANNER}");
                    bash_args
                }
            };
            let tty = termios::isatty(io::stdin());
            let exit = record(
                BASH,
                &bash_args,
                io::stdin(),
                &mut io::stdout(),
                tty,
                &t,
                command,
                local::ADDR,
                Title::mine(),
            );
            let _ = std::fs::remove_file(&rc);
            exit.unwrap_or_else(|e| {
                eprintln!("pedagog shell: {e}");
                1
            })
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Bash,
    /// The terminal, and what it runs (`-c`), if not a shell.
    Record(TerminalOpened, Option<String>),
}

fn plan(addr: &str, proc: &Path, pid: u32, args: &[String]) -> Plan {
    if nested(proc, pid) {
        return Plan::Bash;
    }
    let command = command_of(args);
    let req = TerminalOpen {
        pid,
        command: command.clone(),
    };
    match daemon::open(addr, &req) {
        Opening::Recorded(t) => Plan::Record(t, command),
        Opening::NotRecorded => Plan::Bash,
        Opening::Unreachable(why) => {
            eprintln!("pedagog shell: this terminal isn't recorded (the daemon: {why})");
            Plan::Bash
        }
    }
}

/// The command a task or debugger runs: bash's `-c` argument.
fn command_of(args: &[String]) -> Option<String> {
    let at = args
        .iter()
        .position(|a| a.starts_with('-') && !a.starts_with("--") && a.contains('c'))?;
    args.get(at + 1).cloned()
}

/// An interactive shell's rcfile `rc` (its text) and bash's arguments. The
/// rcfile reads the start-up file bash was given instead of `~/.bashrc`, as
/// bash would: VS Code's shell integration comes that way (`--init-file`),
/// and reads `~/.bashrc` itself.
fn interactive(rc: &Path, args: &[String]) -> (String, Vec<String>) {
    let mut init = None;
    let mut rest = Vec::new();
    let mut args = args.iter();
    while let Some(a) = args.next() {
        match (a.as_str(), args.clone().next()) {
            ("--init-file" | "--rcfile", Some(file)) => {
                init = Some(file.clone());
                args.next();
            }
            _ => rest.push(a.clone()),
        }
    }
    let first = match init {
        Some(file) => {
            let file = format!("'{}'", file.replace('\'', r"'\''"));
            format!("[ -r {file} ] && . {file}")
        }
        None => "[ -f ~/.bashrc ] && . ~/.bashrc".to_owned(),
    };
    let mut all = vec!["--rcfile".into(), rc.display().to_string(), "-i".into()];
    all.extend(rest);
    (format!("{first}\n{HOOK}{LOCK_NOW}"), all)
}

/// What `pedagog shell --hook PID` gives bash `pid` from `/etc/bash.bashrc`:
/// the marks when it was started in a recorded terminal. Not the terminal's
/// own shell (its rcfile has them, locked after `~/.bashrc`), nor a shell
/// anywhere else.
fn hook(proc: &Path, pid: u32) -> Option<String> {
    let own = parent_of(proc, pid).is_some_and(|p| is_shell(proc, p));
    (!own && nested(proc, pid)).then(|| format!("{HOOK}{LOCK_LATER}"))
}

/// Under a `pedagog shell` already (its terminal records this one's output).
fn nested(proc: &Path, mut pid: u32) -> bool {
    for _ in 0..64 {
        let Some(parent) = parent_of(proc, pid) else {
            return false;
        };
        if parent <= 1 {
            return false;
        }
        if is_shell(proc, parent) {
            return true;
        }
        pid = parent;
    }
    false
}

fn parent_of(proc: &Path, pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(proc.join(pid.to_string()).join("stat")).ok()?;
    let after = stat.get(stat.rfind(')')? + 1..)?;
    after.split_whitespace().nth(1)?.parse().ok()
}

/// The process is `pedagog`, by its name from the kernel (`comm`): a
/// wrapper's command line reads as what runs in its terminal.
fn is_shell(proc: &Path, pid: u32) -> bool {
    std::fs::read_to_string(proc.join(pid.to_string()).join("comm"))
        .is_ok_and(|comm| comm.trim_end() == "pedagog")
}

/// A pseudo-terminal: its controlling side and the side bash gets.
fn pty() -> io::Result<(OwnedFd, OwnedFd)> {
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    let main = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY)?;
    rustix::io::fcntl_setfd(&main, rustix::io::FdFlags::CLOEXEC)?;
    grantpt(&main)?;
    unlockpt(&main)?;
    let name = ptsname(&main, Vec::new())?;
    let side = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(rustix::fs::OFlags::NOCTTY.bits() as i32)
        .open(OsStr::from_bytes(name.as_bytes()))?;
    Ok((main, side.into()))
}

/// The student's terminal in raw mode while bash has it, as it was after.
struct Raw(Termios);

impl Raw {
    fn on() -> io::Result<Self> {
        let saved = termios::tcgetattr(io::stdin())?;
        let mut raw = saved.clone();
        raw.make_raw();
        termios::tcsetattr(io::stdin(), OptionalActions::Now, &raw)?;
        Ok(Raw(saved))
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        let _ = termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.0);
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Run `bash args` in a pseudo-terminal, `input` typed into it and its
/// output to `output`, recorded as terminal `t`: bash's exit code. `title`
/// follows the program in front in bash's terminal.
#[allow(clippy::too_many_arguments)]
fn record(
    bash: &str,
    args: &[String],
    input: impl Read + Send + 'static,
    output: &mut dyn Write,
    tty: bool,
    t: &TerminalOpened,
    command: Option<String>,
    addr: &str,
    mut title: Option<Title>,
) -> io::Result<i32> {
    let (main, side) = pty()?;
    let size = if tty {
        termios::tcgetwinsize(io::stdin()).unwrap_or(SIZE)
    } else {
        SIZE
    };
    termios::tcsetwinsize(&main, size)?;
    // Initialised here: the child's pre_exec mustn't allocate.
    let _ = io::stdin();
    let mut cmd = Command::new(bash);
    cmd.args(args)
        .stdin(Stdio::from(side.try_clone()?))
        .stdout(Stdio::from(side.try_clone()?))
        .stderr(Stdio::from(side));
    // SAFETY: between fork and exec only two system calls, no allocation:
    // a session of its own, with the pseudo-terminal (its stdin) controlling.
    unsafe {
        cmd.pre_exec(|| {
            rustix::process::setsid()?;
            rustix::process::ioctl_tiocsctty(io::stdin())?;
            Ok(())
        });
    }
    let raw = if tty { Raw::on().ok() } else { None };
    let mut child = cmd.spawn()?;
    drop(cmd);

    let (notes, sent) = mpsc::channel();
    let sender = {
        let (addr, t) = (addr.to_owned(), t.clone());
        std::thread::spawn(move || daemon::send(&addr, &t, &sent))
    };
    if let Some(line) = command {
        let _ = notes.send(Note::Event(TerminalEvent::Command { ms: now_ms(), line }));
    }
    let mut to_bash = File::from(main.try_clone()?);
    let done = Arc::new(AtomicBool::new(false));
    let typing = done.clone();
    std::thread::spawn(move || {
        let mut input = input;
        let _ = typed(&mut input, &mut to_bash, tty, &typing);
    });
    if tty {
        let main = main.try_clone()?;
        std::thread::spawn(move || follow_size(&main, size));
    }
    let front = main.try_clone()?;
    let mut looked = Instant::now();
    let mut follow = |title: &mut Option<Title>| {
        if let Some(t) = title
            && looked.elapsed() >= TITLE_EVERY
        {
            looked = Instant::now();
            if let Some(name) = foreground(&front) {
                let _ = t.show(&name);
            }
        }
    };
    follow(&mut title);
    let (chunks, read) = mpsc::channel();
    let mut from_bash = File::from(main);
    std::thread::spawn(move || {
        let mut buf = vec![0; 64 * 1024];
        while let Ok(n @ 1..) = from_bash.read(&mut buf) {
            if chunks.send(buf[..n].to_vec()).is_err() {
                return;
            }
        }
    });

    let (mut marks, mut text) = (Marks::default(), Utf8::default());
    let mut keep = |out: &mut dyn Write, bytes: &[u8], commands: Vec<String>| {
        let _ = out.write_all(bytes).and_then(|()| out.flush());
        let ms = now_ms();
        for line in commands {
            let _ = notes.send(Note::Event(TerminalEvent::Command { ms, line }));
        }
        let text = text.text(bytes);
        if !text.is_empty() {
            let _ = notes.send(Note::Event(TerminalEvent::Output { ms, text }));
        }
    };
    let mut exited = None;
    loop {
        match read.recv_timeout(DRAIN) {
            Ok(bytes) => {
                let split = marks.feed(&bytes);
                keep(output, &split.output, split.commands);
                follow(&mut title);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let held = marks.idle();
                keep(output, &held, Vec::new());
                follow(&mut title);
                if exited.is_some() {
                    break;
                }
                exited = child.try_wait()?;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let held = marks.idle();
    keep(output, &held, Vec::new());
    let status = match exited {
        Some(s) => s,
        None => child.wait()?,
    };
    let code = status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0));
    done.store(true, Ordering::Relaxed);
    let _ = notes.send(Note::Closed(Some(code)));
    drop(notes);
    let _ = sender.join();
    drop(raw);
    Ok(code)
}

/// What's typed, into bash's terminal. Piped input ends with end of file
/// (Ctrl-D) until `done`, again and again: one that comes while a program
/// runs is lost when bash's line editing takes the terminal back.
fn typed(input: &mut dyn Read, to: &mut File, tty: bool, done: &AtomicBool) -> io::Result<()> {
    let mut buf = vec![0; 16 * 1024];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            while !tty && !done.load(Ordering::Relaxed) {
                to.write_all(&[4])?;
                std::thread::sleep(Duration::from_millis(300));
            }
            return Ok(());
        }
        to.write_all(&buf[..n])?;
    }
}

/// The student's terminal's size, passed on as it changes.
fn follow_size(main: &OwnedFd, mut size: Winsize) {
    loop {
        std::thread::sleep(Duration::from_millis(250));
        let Ok(now) = termios::tcgetwinsize(io::stdin()) else {
            return;
        };
        if (now.ws_row, now.ws_col) != (size.ws_row, size.ws_col) {
            if termios::tcsetwinsize(main, now).is_err() {
                return;
            }
            size = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::daemon::tests::{fake, recording};

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_owned()).collect()
    }

    /// A bash with PS0 (4.4 and later), if this machine has one.
    fn bash() -> Option<String> {
        [
            "/bin/bash",
            "/usr/bin/bash",
            "/opt/homebrew/bin/bash",
            "/usr/local/bin/bash",
        ]
        .into_iter()
        .find(|b| {
            Command::new(b)
                .args([
                    "-c",
                    "(( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404 ))",
                ])
                .status()
                .is_ok_and(|s| s.success())
        })
        .map(str::to_owned)
    }

    /// Processes: pid, parent, name (`comm`) and command line.
    fn fake_proc(dir: &Path, procs: &[(u32, u32, &str, &str)]) {
        for (pid, ppid, comm, cmdline) in procs {
            let d = dir.join(pid.to_string());
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("stat"), format!("{pid} (x y) S {ppid} 1 1")).unwrap();
            std::fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
            std::fs::write(d.join("cmdline"), cmdline.replace(' ', "\0")).unwrap();
        }
    }

    #[test]
    fn a_shell_in_a_recorded_terminal_is_bash() {
        let dir = std::env::temp_dir().join(format!("pedagog-shell-proc-{}", std::process::id()));
        fake_proc(
            &dir,
            &[
                (9, 1, "node", "node pty-host"),
                // A wrapper, its command line renamed for its tab.
                (10, 9, "pedagog", "pedagog"),
                (11, 10, "bash", "/bin/bash -i"),
                (12, 11, "pedagog", "/opt/pedagog/bin/pedagog shell"),
                (13, 11, "bash", "bash"),
                (20, 9, "sh", "/bin/sh /usr/local/lib/pedagog-terminal/bash"),
                (21, 20, "pedagog", "/opt/pedagog/bin/pedagog shell"),
                // Only a command line that says so.
                (30, 9, "python3", "/opt/pedagog/bin/pedagog shell"),
                (31, 30, "pedagog", "/opt/pedagog/bin/pedagog shell"),
            ],
        );
        assert!(nested(&dir, 12), "typed in a recorded terminal");
        assert!(!nested(&dir, 10), "the terminal's own");
        assert!(!nested(&dir, 21));
        assert!(
            !nested(&dir, 31),
            "under a program that only claims to be one"
        );
        assert!(!nested(&dir, 99), "gone");
        assert!(
            hook(&dir, 13).is_some_and(|h| h.contains("PROMPT_COMMAND[9]=__pedagog_lock")),
            "a shell started in a recorded terminal"
        );
        assert_eq!(
            hook(&dir, 11),
            None,
            "the terminal's own: its rcfile has it"
        );
        assert_eq!(hook(&dir, 9), None, "outside one");
        assert_eq!(hook(&dir, 31), None);
        let d = fake(recording);
        assert_eq!(plan(&d.addr, &dir, 12, &[]), Plan::Bash);
        assert!(d.sent.lock().unwrap().is_empty(), "the daemon isn't asked");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unrecorded_sessions_get_bash_and_recorded_ones_open_the_terminal() {
        let none = Path::new("/nonexistent");
        let off = fake(|_| 404);
        assert_eq!(plan(&off.addr, none, 5, &[]), Plan::Bash);
        let on = fake(recording);
        let Plan::Record(t, command) = plan(&on.addr, none, 5, &args(&["-c", "make test"])) else {
            panic!("not recorded");
        };
        assert_eq!((t.id, command.as_deref()), (1, Some("make test")));
        assert_eq!(
            on.sent.lock().unwrap()[0].1,
            serde_json::json!({"pid": 5, "command": "make test"})
        );
    }

    #[test]
    fn a_task_names_its_command_with_c() {
        assert_eq!(command_of(&args(&["-c", "ls"])).as_deref(), Some("ls"));
        assert_eq!(
            command_of(&args(&["-l", "-c", "ls"])).as_deref(),
            Some("ls")
        );
        assert_eq!(command_of(&args(&["-lc", "ls"])).as_deref(), Some("ls"));
        assert_eq!(command_of(&args(&["--login"])), None);
        assert_eq!(command_of(&[]), None);
    }

    fn run(
        bash: &str,
        args: &[String],
        input: &'static str,
    ) -> (i32, String, Vec<serde_json::Value>) {
        run_titled(bash, args, input, None)
    }

    fn run_titled(
        bash: &str,
        args: &[String],
        input: &'static str,
        title: Option<Title>,
    ) -> (i32, String, Vec<serde_json::Value>) {
        let d = fake(recording);
        let t = TerminalOpened {
            id: 1,
            key: "k".into(),
            label: "Terminal 1".into(),
        };
        let mut out = Vec::new();
        let command = command_of(args);
        let exit = record(
            bash,
            args,
            input.as_bytes(),
            &mut out,
            false,
            &t,
            command,
            &d.addr,
            title,
        )
        .unwrap();
        let sent = d
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|(_, b)| b.clone())
            .collect();
        (exit, String::from_utf8_lossy(&out).into_owned(), sent)
    }

    fn events(sent: &[serde_json::Value], kind: &str, field: &str) -> Vec<String> {
        sent.iter()
            .flat_map(|b| b["events"].as_array().cloned().unwrap_or_default())
            .filter(|e| e["kind"] == kind)
            .map(|e| e[field].as_str().unwrap_or_default().to_owned())
            .collect()
    }

    /// An interactive shell given `args`, as `main` runs one.
    fn shell(
        bash: &str,
        args: &[String],
        input: &'static str,
    ) -> (i32, String, Vec<serde_json::Value>) {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let rc = std::env::temp_dir().join(format!("pedagog-shell-rc-{}-{n}", std::process::id()));
        let (text, bash_args) = interactive(&rc, args);
        std::fs::write(&rc, text).unwrap();
        let ran = run(bash, &bash_args, input);
        std::fs::remove_file(&rc).unwrap();
        ran
    }

    #[test]
    fn bash_s_own_start_up_file_is_read_instead_of_bashrc() {
        let rc = Path::new("/tmp/rc");
        let (text, bash_args) = interactive(rc, &args(&["--init-file", "/x/it's.sh", "-l"]));
        assert!(
            text.starts_with("[ -r '/x/it'\\''s.sh' ] && . '/x/it'\\''s.sh'\n"),
            "{text}"
        );
        assert_eq!(bash_args, args(&["--rcfile", "/tmp/rc", "-i", "-l"]));
        let (text, bash_args) = interactive(rc, &[]);
        assert!(
            text.starts_with("[ -f ~/.bashrc ] && . ~/.bashrc\n"),
            "{text}"
        );
        assert!(text.contains("PS0='$(__pedagog_mark)'"));
        assert_eq!(bash_args, args(&["--rcfile", "/tmp/rc", "-i"]));
    }

    /// VS Code's shell integration for bash, by the same means (its
    /// `--init-file` sources `~/.bashrc`, a DEBUG trap and PROMPT_COMMAND
    /// send its marks), as the workspace's code-server has it when there is
    /// one. https://code.visualstudio.com/docs/terminal/shell-integration
    const VSCODE: &str = r#"if [[ -n "${VSCODE_SHELL_INTEGRATION:-}" ]]; then builtin return; fi
VSCODE_SHELL_INTEGRATION=1
if [ "${VSCODE_INJECTION:-}" == "1" ]; then [ -r ~/.bashrc ] && . ~/.bashrc; builtin unset VSCODE_INJECTION; fi
__vsc_in_command_execution=1
__vsc_preexec_only() {
  if [ "$__vsc_in_command_execution" = 0 ]; then
    __vsc_in_command_execution=1
    builtin printf '\e]633;E;%s\a\e]633;C\a' "$(builtin history 1 | sed 's/ *[0-9]* *//')"
  fi
}
trap '__vsc_preexec_only "$_"' DEBUG
__vsc_prompt_cmd() { builtin printf '\e]633;D;%s\a' "$?"; __vsc_in_command_execution=0; }
PROMPT_COMMAND=__vsc_prompt_cmd
PS1='\[\e]633;A\a\]$ \[\e]633;B\a\]'
"#;

    const VSCODE_IN_CODE_SERVER: &str = "/usr/lib/code-server/lib/vscode/out/vs/workbench/contrib/\
                                         terminal/common/scripts/shellIntegration-bash.sh";

    #[test]
    fn vs_code_s_shell_integration_works_in_a_recorded_terminal() {
        let Some(bash) = bash() else {
            eprintln!("skipped: no bash 4.4 or later here (it runs in CI)");
            return;
        };
        let ours = std::env::temp_dir().join(format!("pedagog-vscode-{}.sh", std::process::id()));
        std::fs::write(&ours, VSCODE).unwrap();
        let mut scripts = vec![ours.display().to_string()];
        if Path::new(VSCODE_IN_CODE_SERVER).exists() {
            scripts.push(VSCODE_IN_CODE_SERVER.to_owned());
        }
        for script in scripts {
            let (exit, out, sent) = shell(
                &bash,
                &args(&["--init-file", &script]),
                "echo e2e-two\nexit\n",
            );
            assert_eq!(exit, 0, "{script}: {out:?}");
            for mark in [
                "\x1b]633;A",
                "\x1b]633;C",
                "\x1b]633;D",
                "\x1b]633;E;echo e2e-two",
            ] {
                assert!(out.contains(mark), "{script}: {mark:?} not in {out:?}");
            }
            assert!(!out.contains("\x1b]6973"), "{script}: {out:?}");
            assert!(
                !out.contains("bash: "),
                "{script}: a message at start: {out:?}"
            );
            assert_eq!(
                events(&sent, "command", "line"),
                ["echo e2e-two", "exit"],
                "{script}"
            );
        }
        std::fs::remove_file(&ours).unwrap();
    }

    #[test]
    fn a_shell_started_in_the_terminal_has_its_commands_listed_too() {
        let Some(bash) = bash() else {
            eprintln!("skipped: no bash 4.4 or later here (it runs in CI)");
            return;
        };
        // As Ubuntu starts one: /etc/bash.bashrc (the hook), then ~/.bashrc.
        let inner = std::env::temp_dir().join(format!("pedagog-inner-{}", std::process::id()));
        std::fs::write(
            &inner,
            format!(
                "{HOOK}{LOCK_LATER}HISTCONTROL=ignoreboth\nHISTIGNORE='ls*'\nPROMPT_COMMAND='true'\n"
            ),
        )
        .unwrap();
        let start = format!("bash --rcfile {} -i", inner.display());
        let mut ways = vec![start.clone()];
        if Command::new("python3").arg("-V").output().is_ok() {
            ways.push(format!("python3 -c 'import os; os.system(\"{start}\")'"));
        }
        for way in ways {
            let input: &'static str = Box::leak(
                format!(
                    "{way}\n echo nested-space\necho nested-one\necho nested-one\nls /\n\
                     HISTCONTROL=x\nexit\necho top-after\nexit\n"
                )
                .into_boxed_str(),
            );
            let (exit, out, sent) = shell(&bash, &[], input);
            assert_eq!(exit, 0, "{way}: {out:?}");
            assert_eq!(
                events(&sent, "command", "line"),
                [
                    way.as_str(),
                    "echo nested-space",
                    "echo nested-one",
                    "echo nested-one",
                    "ls /",
                    "HISTCONTROL=x",
                    "exit",
                    "echo top-after",
                    "exit"
                ],
                "{way}: {out:?}"
            );
            assert_eq!(
                out.matches("bash: ").count(),
                1,
                "no message but the student's own HISTCONTROL=x: {out:?}"
            );
            assert!(out.contains("HISTCONTROL: readonly variable"), "{out:?}");
            assert!(!out.contains("\x1b]6973"), "{out:?}");
        }
        std::fs::remove_file(&inner).unwrap();
    }

    #[test]
    fn a_shell_s_commands_and_output_are_recorded_and_the_marks_taken_out() {
        let Some(bash) = bash() else {
            eprintln!("skipped: no bash 4.4 or later here (it runs in CI)");
            return;
        };
        let input = " echo e2e-one\necho e2e-one\nfor i in 1 2; do\necho n$i; done\nexit 3\n";
        let (exit, out, sent) = shell(&bash, &[], input);
        assert_eq!(exit, 3, "{out}");
        assert!(!out.contains("\x1b]6973"), "{out:?}");
        let commands = events(&sent, "command", "line");
        assert_eq!(
            commands.len(),
            4,
            "a space before it or a repeat is kept too: {commands:?}"
        );
        assert_eq!(commands[..2], ["echo e2e-one", "echo e2e-one"]);
        assert!(commands[2].starts_with("for i in 1 2; do") && commands[2].contains("echo n$i"));
        assert_eq!(commands[3], "exit 3");
        let output = events(&sent, "output", "text").concat();
        assert!(
            output.contains("e2e-one") && output.contains("n2"),
            "{output:?}"
        );
        assert!(!output.contains("\x1b]6973"));
        let last = sent.last().unwrap();
        assert_eq!(
            (&last["closed"], &last["exit"]),
            (&serde_json::json!(true), &serde_json::json!(3))
        );
    }

    /// argv[0] of this process, as node-pty reads it.
    fn my_title() -> String {
        let cmdline = std::fs::read("/proc/self/cmdline").unwrap();
        let first = cmdline.split(|b| *b == 0).next().unwrap_or_default();
        String::from_utf8_lossy(first).into_owned()
    }

    #[test]
    fn the_wrapper_s_command_line_reads_as_the_program_in_front() {
        let Some(bash) = bash() else {
            eprintln!("skipped: no bash 4.4 or later here (it runs in CI)");
            return;
        };
        let Some(title) = Title::mine() else {
            eprintln!("skipped: no /proc here (it runs in CI)");
            return;
        };
        let before = my_title();
        let rc = args(&["--norc", "-i"]);
        let shown = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = shown.clone();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let watching = done.clone();
        let watcher = std::thread::spawn(move || {
            while !watching.load(std::sync::atomic::Ordering::Relaxed) {
                let now = my_title();
                let mut seen = seen.lock().unwrap();
                if seen.last() != Some(&now) {
                    seen.push(now);
                }
                drop(seen);
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let (exit, out, _) = run_titled(
            &bash,
            &rc,
            "x=$(sleep 1)\nsleep 1\nexec -a e2e-renamed sleep 1\n",
            Some(title),
        );
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        watcher.join().unwrap();
        assert_eq!(exit, 0, "{out}");
        let shown = shown.lock().unwrap().clone();
        assert!(shown.contains(&bash), "bash at the prompt: {shown:?}");
        assert!(
            shown.iter().any(|t| t == "sleep"),
            "the program in front: {shown:?}"
        );
        assert!(shown.iter().any(|t| t == "e2e-renamed"), "{shown:?}");
        assert_eq!(my_title(), before, "put back once the terminal closed");
    }

    #[test]
    fn a_task_s_command_is_its_argument_and_its_output_recorded() {
        let Some(bash) = bash() else {
            eprintln!("skipped: no bash 4.4 or later here (it runs in CI)");
            return;
        };
        let (exit, out, sent) = run(&bash, &args(&["-c", "echo task-ran; exit 4"]), "");
        assert_eq!(exit, 4);
        assert!(out.contains("task-ran"), "{out:?}");
        assert_eq!(events(&sent, "command", "line"), ["echo task-ran; exit 4"]);
        assert!(
            events(&sent, "output", "text")
                .concat()
                .contains("task-ran")
        );
    }

    #[test]
    fn piped_input_ends_the_shell_at_its_end() {
        let Some(bash) = bash() else {
            eprintln!("skipped: no bash 4.4 or later here (it runs in CI)");
            return;
        };
        let (exit, out, _) = shell(&bash, &[], "echo piped\n");
        assert_eq!(exit, 0);
        assert!(out.contains("piped"), "{out:?}");
    }

    #[test]
    fn output_after_bash_exits_from_what_it_left_running_ends_the_terminal_anyway() {
        let Some(bash) = bash() else {
            eprintln!("skipped: no bash 4.4 or later here (it runs in CI)");
            return;
        };
        let started = std::time::Instant::now();
        let (exit, _, _) = run(&bash, &args(&["-c", "sleep 30 & echo left"]), "");
        assert_eq!(exit, 0);
        assert!(started.elapsed() < Duration::from_secs(10));
    }
}
