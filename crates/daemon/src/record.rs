//! The attempt's terminal record, as `pedagog shell` streams each terminal
//! to the daemon and the daemon samples the programs run outside one
//! ([`crate::procs`]). The daemon holds it, so the student can't change what
//! was recorded; it goes to the api with each checkpoint (replacing the
//! last) and once as the attempt ends, and its text into `~/history`.
//!
//! A pod that's replaced (lost, restarted, continued) carries on from the
//! record the last one saved: nothing's saved until that's read back, and
//! terminals opened before then follow it.

use std::collections::HashMap;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use pedagog_core::api::{
    LocalRecord, RecordState, TerminalEvent, TerminalEvents, TerminalOpen, TerminalOpened,
};
use pedagog_core::recipe::policy::TERMINAL_OUTPUT_LIMIT;
use pedagog_core::terminals::{Terminal, TerminalRecord, TypedCommand};

use crate::keeper::Refusal;

/// How far a terminal's own times may stray from the daemon's (ms); past
/// it, the daemon's time is used.
const STRAY_MS: i64 = 60_000;

#[derive(Debug)]
struct Open {
    key: String,
    terminal: u32,
    /// Its wrapper (pid, start), if it was `pedagog shell` when it opened.
    wrapper: Option<(u32, u64)>,
}

#[derive(Debug)]
pub struct Recorder {
    record: TerminalRecord,
    limit: u64,
    /// The api's record has been read back (or there was none).
    loaded: bool,
    /// The final record is saved: nothing more is recorded.
    finished: bool,
    open: HashMap<u64, Open>,
    next: u64,
    /// Changes so far, and as of the last save.
    changes: u64,
    saved_changes: u64,
    saved_at: Option<String>,
    /// Its text in `~/history`, once written.
    path: Option<PathBuf>,
}

pub type SharedRecorder = Arc<Mutex<Recorder>>;

/// A random key, from the kernel.
fn key() -> Result<String, Refusal> {
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(|e| (500, format!("making a key: {e}")))?;
    Ok(crate::walk::hex(&bytes))
}

impl Default for Recorder {
    fn default() -> Self {
        Recorder {
            record: TerminalRecord::default(),
            limit: TERMINAL_OUTPUT_LIMIT.get(),
            loaded: false,
            finished: false,
            open: HashMap::new(),
            next: 1,
            changes: 0,
            saved_changes: 0,
            saved_at: None,
            path: None,
        }
    }
}

impl Recorder {
    /// `POST /v1/terminals`, at `at` (the server's time); `start` is the
    /// wrapper's, if its pid is `pedagog shell` (else nothing is left out of
    /// the programs outside a terminal for it).
    pub fn open(
        &mut self,
        req: &TerminalOpen,
        at: &str,
        start: Option<u64>,
    ) -> Result<TerminalOpened, Refusal> {
        if self.finished {
            return Err((409, "the attempt has ended".into()));
        }
        let id = self.record.next_id();
        let label = format!("Terminal {id}");
        self.record.terminals.push(Terminal {
            id,
            label: label.clone(),
            command: req.command.clone(),
            opened_at: at.to_owned(),
            closed_at: None,
            exit: None,
        });
        let handle = self.next;
        self.next += 1;
        let key = key()?;
        self.open.insert(
            handle,
            Open {
                key: key.clone(),
                terminal: id,
                wrapper: start.map(|s| (req.pid, s)),
            },
        );
        self.changes += 1;
        Ok(TerminalOpened {
            id: handle,
            key,
            label,
        })
    }

    /// `POST /v1/terminals/{handle}`: `at` gives the server's time for one of
    /// the daemon's (ms); `now_ms` is the daemon's now.
    pub fn events(
        &mut self,
        handle: u64,
        body: TerminalEvents,
        now_ms: i64,
        at: impl Fn(i64) -> String,
    ) -> Result<(), Refusal> {
        let terminal = match self.open.get(&handle) {
            Some(o) if o.key == body.key => o.terminal,
            _ => return Err((404, "no such terminal".into())),
        };
        let when = |ms: i64| {
            let ms = if (ms - now_ms).abs() > STRAY_MS {
                now_ms
            } else {
                ms
            };
            at(ms)
        };
        for e in body.events {
            match e {
                TerminalEvent::Output { ms, text } => {
                    self.record
                        .add_output(terminal, &when(ms), &text, self.limit)
                }
                TerminalEvent::Command { ms, line } => self.record.commands.push(TypedCommand {
                    terminal,
                    at: when(ms),
                    line,
                }),
            }
        }
        if body.closed {
            self.open.remove(&handle);
            if let Some(t) = self.record.terminals.iter_mut().find(|t| t.id == terminal) {
                t.closed_at = Some(when(now_ms));
                t.exit = body.exit;
            }
        }
        self.changes += 1;
        Ok(())
    }

    /// The open terminals' wrappers, by pid and start.
    pub fn terminal_pids(&self) -> Vec<(u32, u64)> {
        self.open.values().filter_map(|o| o.wrapper).collect()
    }

    /// A program run outside a terminal, started at `at`.
    pub fn outside(&mut self, command: &str, at: &str) {
        if !self.finished {
            self.record.add_outside(command, at);
            self.changes += 1;
        }
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Carry on from what the api has (an earlier pod's record): what this
    /// pod recorded so far follows it.
    pub fn load(&mut self, state: RecordState) {
        self.limit = state.limit;
        self.loaded = true;
        self.finished = state.finished;
        let Some(earlier) = state.record else {
            return;
        };
        let mine = std::mem::replace(&mut self.record, earlier);
        let moved = self.record.append(mine, self.limit);
        for o in self.open.values_mut() {
            if let Some((_, new)) = moved.iter().find(|(old, _)| *old == o.terminal) {
                o.terminal = *new;
            }
        }
    }

    /// The record to save, as JSON, with its changes so far, if it changed
    /// (or `always`), and only once it's carried on from the api's.
    pub fn to_save(&self, always: bool) -> Option<(Result<Vec<u8>, String>, u64)> {
        if !self.loaded || self.finished || !(self.changes != self.saved_changes || always) {
            return None;
        }
        let json = serde_json::to_vec(&self.record).map_err(|e| e.to_string());
        Some((json, self.changes))
    }

    /// It was saved, as of `changes`, at `saved_at` (as final, once the
    /// attempt has ended); the api's limit is `limit` now.
    pub fn saved(&mut self, changes: u64, saved_at: String, limit: u64, finished: bool) {
        self.saved_changes = changes;
        self.saved_at = Some(saved_at);
        self.limit = limit;
        self.finished = finished;
    }

    /// Stop trying to save it: the api won't take more.
    pub fn give_up(&mut self) {
        self.finished = true;
    }

    /// Write its text in `~/history/attempt-<n>/terminals.txt`, read-only.
    pub fn write_text(&mut self, history: &Path, attempt: i32) -> Result<(), String> {
        let dir = history.join(format!("attempt-{attempt}"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let to = dir.join("terminals.txt");
        let part = dir.join(".terminals.txt.part");
        let _ = std::fs::remove_file(&part);
        std::fs::write(&part, self.record.text())
            .map_err(|e| format!("{}: {e}", part.display()))?;
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o444))
            .map_err(|e| format!("{}: {e}", part.display()))?;
        std::fs::rename(&part, &to).map_err(|e| format!("{}: {e}", to.display()))?;
        self.path = Some(to);
        Ok(())
    }

    /// For `GET /v1/state`.
    pub fn summary(&self) -> LocalRecord {
        LocalRecord {
            terminals: u32::try_from(self.record.terminals.len()).unwrap_or(u32::MAX),
            outside: u32::try_from(self.record.outside.len()).unwrap_or(u32::MAX),
            saved_at: self.saved_at.clone(),
            path: self.path.as_ref().map(|p| p.display().to_string()),
        }
    }

    #[cfg(test)]
    pub fn record(&self) -> &TerminalRecord {
        &self.record
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(ms: i64) -> String {
        format!("t{ms}")
    }

    fn out(ms: i64, text: &str) -> TerminalEvent {
        TerminalEvent::Output {
            ms,
            text: text.into(),
        }
    }

    fn typed(ms: i64, line: &str) -> TerminalEvent {
        TerminalEvent::Command {
            ms,
            line: line.into(),
        }
    }

    fn send(r: &mut Recorder, t: &TerminalOpened, events: Vec<TerminalEvent>) {
        let body = TerminalEvents {
            key: t.key.clone(),
            events,
            ..Default::default()
        };
        r.events(t.id, body, 1000, at).unwrap();
    }

    #[test]
    fn several_terminals_at_once_are_labelled_and_timed() {
        let mut r = Recorder::default();
        let one = r
            .open(
                &TerminalOpen {
                    pid: 10,
                    command: None,
                },
                "t0",
                Some(100),
            )
            .unwrap();
        let task = r
            .open(
                &TerminalOpen {
                    pid: 11,
                    command: Some("pytest -q".into()),
                },
                "t1",
                None,
            )
            .unwrap();
        assert_eq!(
            (one.label.as_str(), task.label.as_str()),
            ("Terminal 1", "Terminal 2")
        );
        send(&mut r, &one, vec![typed(1000, "ls"), out(1001, "a.py\n")]);
        send(&mut r, &task, vec![out(1002, "1 passed\n")]);
        send(&mut r, &one, vec![out(990_000, "far off\n")]);
        let rec = r.record();
        assert_eq!(rec.commands[0].line, "ls");
        assert_eq!(rec.commands[0].terminal, 1);
        let chunks: Vec<_> = rec
            .output
            .iter()
            .map(|c| (c.terminal, c.at.as_str(), c.text.as_str()))
            .collect();
        assert_eq!(
            chunks,
            [
                (1, "t1001", "a.py\n"),
                (2, "t1002", "1 passed\n"),
                (1, "t1000", "far off\n"),
            ],
            "a time far from the daemon's is the daemon's"
        );
        assert_eq!(rec.terminals[1].command.as_deref(), Some("pytest -q"));
        assert_eq!(
            r.terminal_pids(),
            [(10, 100)],
            "only a wrapper that was pedagog shell as it opened"
        );
    }

    #[test]
    fn only_the_wrapper_with_the_key_adds_to_its_terminal() {
        let mut r = Recorder::default();
        let t = r
            .open(
                &TerminalOpen {
                    pid: 10,
                    command: None,
                },
                "t0",
                None,
            )
            .unwrap();
        let forged = TerminalEvents {
            key: "guess".into(),
            events: vec![out(1000, "fake")],
            ..Default::default()
        };
        assert_eq!(r.events(t.id, forged, 1000, at).unwrap_err().0, 404);
        let closing = TerminalEvents {
            key: t.key.clone(),
            closed: true,
            exit: Some(130),
            ..Default::default()
        };
        r.events(t.id, closing, 1000, at).unwrap();
        assert_eq!(r.record().terminals[0].exit, Some(130));
        assert!(r.terminal_pids().is_empty(), "closed");
        let after = TerminalEvents {
            key: t.key.clone(),
            ..Default::default()
        };
        assert_eq!(r.events(t.id, after, 1000, at).unwrap_err().0, 404);
        assert!(r.record().output.is_empty());
    }

    #[test]
    fn nothing_is_saved_until_the_earlier_record_is_read_back_and_it_follows_that() {
        let mut r = Recorder::default();
        let t = r
            .open(
                &TerminalOpen {
                    pid: 10,
                    command: None,
                },
                "t5",
                None,
            )
            .unwrap();
        send(&mut r, &t, vec![out(1000, "new pod\n")]);
        assert!(r.to_save(true).is_none(), "not before it's carried on");
        let mut earlier = TerminalRecord::default();
        earlier.terminals.push(Terminal {
            id: 1,
            label: "Terminal 1".into(),
            command: None,
            opened_at: "t0".into(),
            closed_at: None,
            exit: None,
        });
        earlier.add_output(1, "t1", "checkpointed\n", 100);
        r.load(RecordState {
            limit: 100,
            record: Some(earlier),
            finished: false,
        });
        send(&mut r, &t, vec![out(1001, "still open\n")]);
        let rec = r.record();
        let texts: Vec<_> = rec
            .output
            .iter()
            .map(|c| (c.terminal, c.text.as_str()))
            .collect();
        assert_eq!(
            texts,
            [(1, "checkpointed\n"), (2, "new pod\n"), (2, "still open\n")]
        );
        assert_eq!(rec.terminals[1].label, "Terminal 1", "labels as they were");
        assert!(r.to_save(false).is_some());
        let (_, changes) = r.to_save(false).unwrap();
        send(&mut r, &t, vec![out(1002, "as it saved\n")]);
        r.saved(changes, "t9".into(), 100, false);
        assert!(r.to_save(false).is_some(), "what came while it saved");
        let (_, changes) = r.to_save(false).unwrap();
        r.saved(changes, "t9".into(), 100, false);
        assert!(r.to_save(false).is_none(), "nothing new");
        assert!(r.to_save(true).is_some(), "unless asked");
        r.saved(changes, "t10".into(), 100, true);
        assert!(r.to_save(true).is_none(), "final");
        assert_eq!(
            r.open(
                &TerminalOpen {
                    pid: 12,
                    command: None
                },
                "t11",
                None,
            )
            .unwrap_err()
            .0,
            409
        );
    }

    #[test]
    fn its_text_goes_in_history_read_only() {
        let t = crate::walk::tests::Temp::new("record-text");
        let mut r = Recorder::default();
        r.outside("python -m pytest", "2026-12-21T10:00:00Z");
        r.write_text(&t.0, 2).unwrap();
        let file = t.0.join("attempt-2/terminals.txt");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("python -m pytest"), "{text}");
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o444);
        r.write_text(&t.0, 2).unwrap();
        assert_eq!(r.summary().outside, 1);
        assert!(
            r.summary()
                .path
                .unwrap()
                .ends_with("attempt-2/terminals.txt")
        );
    }
}
