//! Programs run outside a terminal: the daemon samples the pod's process
//! list (the pod shares one process namespace while terminals are recorded)
//! a few times a second. What runs under a recorded terminal's `pedagog
//! shell` is in that terminal's record already, so it's left out; so are
//! code-server's own processes and the daemon's. The rest go in the record
//! by command line and start time, with no output: pytest from the Testing
//! panel, a notebook's kernel, a debugger run in the debug console.
//!
//! A program that starts and ends between two samples is missed.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use crate::Shared;
use crate::mirror::now_ms;
use crate::record::SharedRecorder;

/// How often the process list is read.
pub const EVERY: Duration = Duration::from_millis(250);
/// The kernel's clock ticks per second in `/proc` (`USER_HZ`, 100 on Linux).
const TICKS: i64 = 100;
/// code-server's own files: its node, its extensions' and VS Code's
/// helpers (ripgrep, the pty host, file watchers).
const CODE_SERVER: &str = "/usr/lib/code-server/";

/// One process, from `/proc/<pid>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    /// When it started, in ticks since boot (its identity with the pid).
    pub start: u64,
    pub uid: u32,
    pub args: Vec<String>,
}

/// Whether `args` is `pedagog shell …`: a recorded terminal's wrapper, as it
/// is when it opens its terminal (it renames itself after, for VS Code's
/// tab title).
fn is_wrapper(args: &[String]) -> bool {
    let program = args
        .first()
        .and_then(|a| a.rsplit('/').next())
        .unwrap_or_default();
    program == "pedagog" && args.get(1).map(String::as_str) == Some("shell")
}

/// Read `/proc` (or a stand-in): every process it can read.
pub fn read(proc_dir: &Path) -> Vec<Proc> {
    let Ok(entries) = std::fs::read_dir(proc_dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .filter_map(|pid| read_one(&proc_dir.join(pid.to_string()), pid))
        .collect()
}

fn read_one(dir: &Path, pid: u32) -> Option<Proc> {
    let stat = std::fs::read_to_string(dir.join("stat")).ok()?;
    // `pid (comm) state ppid … starttime`: comm may hold spaces and ')'.
    let after = &stat[stat.rfind(')')? + 1..];
    let fields: Vec<&str> = after.split_whitespace().collect();
    let ppid = fields.get(1)?.parse().ok()?;
    let start = fields.get(19)?.parse().ok()?;
    let status = std::fs::read_to_string(dir.join("status")).ok()?;
    let uid = status
        .lines()
        .find_map(|l| l.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    let cmdline = std::fs::read(dir.join("cmdline")).ok()?;
    let args = cmdline
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    Some(Proc {
        pid,
        ppid,
        start,
        uid,
        args,
    })
}

/// The start of process `pid` if it's `pedagog shell` now: a terminal
/// opening is checked so, and then known by its pid and start.
pub fn wrapper_start(proc_dir: &Path, pid: u32) -> Option<u64> {
    read_one(&proc_dir.join(pid.to_string()), pid)
        .filter(|p| is_wrapper(&p.args))
        .map(|p| p.start)
}

/// When the machine booted (Unix ms), from `/proc/stat`.
pub fn boot_ms(proc_dir: &Path) -> Option<i64> {
    let stat = std::fs::read_to_string(proc_dir.join("stat")).ok()?;
    let secs: i64 = stat
        .lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    Some(secs * 1000)
}

/// The daemon's own user, which its processes (and none of the student's)
/// run as.
pub fn own_uid(proc_dir: &Path) -> Option<u32> {
    read_one(&proc_dir.join("self"), 0).map(|p| p.uid)
}

/// What's been seen, across samples.
#[derive(Debug, Default)]
pub struct Sampler {
    /// Each process seen, by (pid, start): whether it's in a terminal.
    seen: HashMap<(u32, u64), bool>,
    /// Processes outside a terminal seen once, with their command lines: a
    /// terminal's profile script that's about to become `pedagog shell` looks
    /// like one, so each waits a sample before it's listed.
    pending: HashMap<(u32, u64), String>,
}

impl Sampler {
    /// The processes run outside a terminal, listed from `procs`: each one's
    /// command line and start (ticks since boot), a sample after it's first
    /// seen (or once it's gone). `wrappers` are the open terminals'
    /// wrappers, by pid and start: a pid now another process's is ignored.
    pub fn sample(
        &mut self,
        procs: &[Proc],
        wrappers: &[(u32, u64)],
        own_uid: u32,
    ) -> Vec<(String, u64)> {
        let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
        let roots: HashSet<u32> = wrappers
            .iter()
            .filter(|(pid, start)| by_pid.get(pid).is_some_and(|p| p.start == *start))
            .map(|(pid, _)| *pid)
            .collect();
        let alive: HashSet<(u32, u64)> = procs.iter().map(|p| (p.pid, p.start)).collect();
        let mut found = Vec::new();
        let gone: Vec<(u32, u64)> = self
            .pending
            .keys()
            .filter(|k| !alive.contains(k))
            .copied()
            .collect();
        for k in gone {
            if let Some(command) = self.pending.remove(&k) {
                found.push((command, k.1));
            }
        }
        let mut memo: HashMap<u32, bool> = HashMap::new();
        for p in procs {
            let key = (p.pid, p.start);
            if let Some(command) = self.pending.remove(&key) {
                let inside = self.in_terminal(p.pid, &by_pid, &roots, &mut memo);
                self.seen.insert(key, inside);
                if !inside {
                    let now = p.args.join(" ");
                    found.push((if now.is_empty() { command } else { now }, p.start));
                }
                continue;
            }
            if self.seen.contains_key(&key) {
                continue;
            }
            let inside = self.in_terminal(p.pid, &by_pid, &roots, &mut memo);
            let editor = p.args.first().is_some_and(|a| a.starts_with(CODE_SERVER));
            let skipped = editor || p.pid == 1 || p.uid == own_uid || p.args.is_empty();
            if inside || skipped {
                self.seen.insert(key, inside);
            } else {
                self.pending.insert(key, p.args.join(" "));
            }
        }
        self.seen.retain(|k, _| alive.contains(k));
        found.sort_by_key(|(_, start)| *start);
        found
    }

    /// Whether `pid` runs under a recorded terminal: it's a wrapper, or a
    /// process already seen inside one, or its parent is.
    fn in_terminal(
        &self,
        pid: u32,
        by_pid: &HashMap<u32, &Proc>,
        roots: &HashSet<u32>,
        memo: &mut HashMap<u32, bool>,
    ) -> bool {
        let mut chain = Vec::new();
        let mut at = pid;
        let answer = loop {
            if let Some(&known) = memo.get(&at) {
                break known;
            }
            let Some(p) = by_pid.get(&at) else {
                break false;
            };
            if roots.contains(&at) {
                break true;
            }
            if let Some(&known) = self.seen.get(&(p.pid, p.start)) {
                break known;
            }
            chain.push(at);
            if p.ppid == 0 || p.ppid == at || chain.len() > 4096 {
                break false;
            }
            at = p.ppid;
        };
        for c in chain {
            memo.insert(c, answer);
        }
        answer
    }
}

/// Sample the process list for the life of the daemon, putting what runs
/// outside a terminal in the record.
pub fn watch(proc_dir: &Path, shared: Shared, recorder: SharedRecorder) {
    let (Some(boot), Some(own)) = (boot_ms(proc_dir), own_uid(proc_dir)) else {
        tracing::warn!("no process list here: programs outside a terminal aren't recorded");
        return;
    };
    let mut sampler = Sampler::default();
    loop {
        let wrappers = match recorder.lock() {
            Ok(r) if r.finished() => return,
            Ok(r) => r.terminal_pids(),
            Err(_) => return,
        };
        let found = sampler.sample(&read(proc_dir), &wrappers, own);
        if !found.is_empty() {
            let now = now_ms();
            let at = |ticks: u64| {
                let ms = boot + i64::try_from(ticks).unwrap_or(0) * 1000 / TICKS;
                shared
                    .lock()
                    .map(|m| m.now_text(ms.min(now)))
                    .unwrap_or_default()
            };
            let times: Vec<(String, String)> = found.into_iter().map(|(c, t)| (c, at(t))).collect();
            if let Ok(mut r) = recorder.lock() {
                for (command, when) in times {
                    r.outside(&command, &when);
                }
            }
        }
        std::thread::sleep(EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::walk::tests::Temp;

    const STUDENT: u32 = 1000;
    const DAEMON: u32 = 65532;

    fn proc(pid: u32, ppid: u32, uid: u32, args: &str) -> Proc {
        Proc {
            pid,
            ppid,
            start: u64::from(pid) * 10,
            uid,
            args: args.split(' ').map(Into::into).collect(),
        }
    }

    /// A session pod: pause, code-server and its extension host, the
    /// daemon, and a recorded terminal running pytest.
    fn pod() -> Vec<Proc> {
        vec![
            proc(1, 0, 65535, "/pause"),
            proc(
                7,
                0,
                STUDENT,
                "/usr/lib/code-server/lib/node /usr/lib/code-server --bind-addr",
            ),
            proc(
                9,
                7,
                STUDENT,
                "/usr/lib/code-server/lib/node --type=extensionHost",
            ),
            proc(8, 0, DAEMON, "/pedagog-daemon"),
            proc(20, 7, STUDENT, "/opt/pedagog/bin/pedagog shell"),
            proc(21, 20, STUDENT, "/bin/bash --rcfile /tmp/rc"),
            proc(22, 21, STUDENT, "python3 -m pytest -q"),
        ]
    }

    #[test]
    fn what_runs_in_a_recorded_terminal_is_left_out() {
        let mut s = Sampler::default();
        assert!(
            s.sample(&pod(), &[(20, 200)], DAEMON).is_empty(),
            "editor, daemon, terminal"
        );
    }

    #[test]
    fn pytest_from_the_testing_panel_is_listed_and_only_once() {
        let mut s = Sampler::default();
        let mut procs = pod();
        s.sample(&procs, &[(20, 200)], DAEMON);
        procs.push(proc(
            30,
            9,
            STUDENT,
            "/usr/bin/python3 -m pytest --collect-only",
        ));
        procs.push(proc(31, 22, STUDENT, "python3 helper.py"));
        assert!(
            s.sample(&procs, &[(20, 200)], DAEMON).is_empty(),
            "a sample later"
        );
        let found = s.sample(&procs, &[(20, 200)], DAEMON);
        assert_eq!(
            found,
            [("/usr/bin/python3 -m pytest --collect-only".to_owned(), 300)],
            "only the one outside a terminal"
        );
        assert!(
            s.sample(&procs, &[(20, 200)], DAEMON).is_empty(),
            "seen already"
        );
        // The pid used again by a new process is a new process; one gone
        // before the next sample is still listed.
        procs.retain(|p| p.pid != 30);
        s.sample(&procs, &[(20, 200)], DAEMON);
        let mut again = proc(30, 9, STUDENT, "/usr/bin/python3 -m pytest");
        again.start = 999;
        procs.push(again);
        s.sample(&procs, &[(20, 200)], DAEMON);
        procs.retain(|p| p.pid != 30);
        assert_eq!(
            s.sample(&procs, &[(20, 200)], DAEMON),
            [("/usr/bin/python3 -m pytest".to_owned(), 999)]
        );
    }

    #[test]
    fn a_terminals_profile_script_becoming_pedagog_shell_isnt_listed() {
        let mut s = Sampler::default();
        let mut procs = pod();
        procs.push(proc(
            50,
            7,
            STUDENT,
            "/bin/sh /usr/local/bin/pedagog-terminal -c make",
        ));
        s.sample(&procs, &[(20, 200)], DAEMON);
        // It execs `pedagog shell` (the same process), which says it's a
        // terminal's, then runs bash.
        procs.iter_mut().find(|p| p.pid == 50).unwrap().args = vec![
            "/opt/pedagog/bin/pedagog".into(),
            "shell".into(),
            "-c".into(),
            "make".into(),
        ];
        procs.push(proc(51, 50, STUDENT, "/bin/bash -c make"));
        assert!(s.sample(&procs, &[(20, 200), (50, 500)], DAEMON).is_empty());
        assert!(s.sample(&procs, &[(20, 200), (50, 500)], DAEMON).is_empty());
    }

    #[test]
    fn a_process_seen_in_a_terminal_stays_out_after_its_shell_exits() {
        let mut s = Sampler::default();
        let mut procs = pod();
        s.sample(&procs, &[(20, 200)], DAEMON);
        // `nohup … &`, then the terminal closes: it's reparented to pid 1.
        procs.retain(|p| p.pid != 20 && p.pid != 21);
        procs.iter_mut().find(|p| p.pid == 22).unwrap().ppid = 1;
        assert!(s.sample(&procs, &[], DAEMON).is_empty());
    }

    #[test]
    fn a_wrapper_renamed_for_its_tab_still_hides_its_terminal() {
        let mut s = Sampler::default();
        let mut procs = pod();
        procs.iter_mut().find(|p| p.pid == 20).unwrap().args = vec!["python3".into()];
        assert!(s.sample(&procs, &[(20, 200)], DAEMON).is_empty());
        assert!(s.sample(&procs, &[(20, 200)], DAEMON).is_empty());
    }

    #[test]
    fn a_wrapper_s_pid_taken_by_another_process_hides_nothing() {
        let mut s = Sampler::default();
        let mut procs = pod();
        procs.retain(|p| p.pid != 20 && p.pid != 21 && p.pid != 22);
        let mut reused = proc(20, 9, STUDENT, "python3 sneaky.py");
        reused.start = 777;
        procs.push(reused);
        procs.push(proc(23, 20, STUDENT, "python3 child.py"));
        s.sample(&procs, &[(20, 200)], DAEMON);
        let found = s.sample(&procs, &[(20, 200)], DAEMON);
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn a_terminal_opening_is_checked_to_be_pedagog_shell() {
        let t = Temp::new("wrapper");
        let stat = |pid: u32| {
            format!("{pid} (x) S 7 {pid} {pid} 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 4242 0 0")
        };
        for (pid, cmdline) in [
            (20, &b"/opt/pedagog/bin/pedagog\0shell\0-c\0make\0"[..]),
            (21, b"python3\0sneaky.py\0"),
        ] {
            t.write(&format!("{pid}/stat"), stat(pid).as_bytes());
            t.write(&format!("{pid}/status"), b"Uid:\t1000\t1000\t1000\t1000\n");
            t.write(&format!("{pid}/cmdline"), cmdline);
        }
        assert_eq!(wrapper_start(&t.0, 20), Some(4242));
        assert_eq!(wrapper_start(&t.0, 21), None, "not pedagog shell");
        assert_eq!(wrapper_start(&t.0, 22), None, "no such process");
    }

    #[test]
    fn the_process_list_is_read_from_proc() {
        let t = Temp::new("procs");
        t.write("stat", b"cpu  1 2 3\nbtime 1797760800\n");
        t.write(
            "42/stat",
            b"42 (my (odd) prog) S 7 42 42 0 -1 4194560 1 0 0 0 0 0 0 0 20 0 1 0 12345 0 0",
        );
        t.write("42/status", b"Name:\tx\nUid:\t1000\t1000\t1000\t1000\n");
        t.write("42/cmdline", b"python3\0-m\0pytest\0");
        t.write(
            "self/stat",
            b"5 (d) S 0 5 5 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 1 0 0",
        );
        t.write("self/status", b"Uid:\t65532\t65532\t65532\t65532\n");
        t.write("self/cmdline", b"/pedagog-daemon\0");
        t.write("notapid/stat", b"");
        assert_eq!(
            read(&t.0),
            [Proc {
                pid: 42,
                ppid: 7,
                start: 12345,
                uid: 1000,
                args: vec!["python3".into(), "-m".into(), "pytest".into()],
            }]
        );
        assert_eq!(boot_ms(&t.0), Some(1_797_760_800_000));
        assert_eq!(own_uid(&t.0), Some(65532));
    }
}
