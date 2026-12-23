//! `pedagog submit [--watch] [--end [--yes]]`: submit the workspace's
//! files through the daemon, say what was submitted and whether it counts;
//! then follow grading, or end the session.

use pedagog_core::api::{EndSession, MyResults, RunState, WorkspaceSubmitted};

use crate::ask::{Ctx, Io, Refusal, SLOW, post, read};
use crate::{end, results, say};

#[derive(Debug, Default, PartialEq, Eq)]
struct Flags {
    watch: bool,
    end: bool,
    yes: bool,
}

fn flags(args: &[String]) -> Result<Flags, String> {
    let mut f = Flags::default();
    for a in args {
        match a.as_str() {
            "--watch" | "-w" => f.watch = true,
            "--end" => f.end = true,
            "--yes" | "-y" => f.yes = true,
            other => return Err(format!("pedagog submit doesn't take {other:?}")),
        }
    }
    Ok(f)
}

pub fn main(ctx: &Ctx, io: &mut Io, args: &[String]) -> i32 {
    let f = match flags(args) {
        Ok(f) => f,
        Err(what) => {
            io.fail(&what, &[], Some("pedagog submit [--watch] [--end [--yes]]"));
            return 64;
        }
    };
    if f.watch && f.end {
        io.fail(
            "--watch and --end don't go together: ending the session closes this \
             workspace, and the command with it",
            &[],
            Some(
                "run `pedagog submit --end`, then see the results on the assignment's page \
                 in Pedagog; or `pedagog submit --watch`, then `pedagog end`",
            ),
        );
        return 64;
    }
    if f.end && !f.yes {
        if !io.interactive {
            io.fail(
                "pedagog submit --end needs you to confirm ending your session",
                &[],
                Some("run it in a terminal to be asked, or add --yes"),
            );
            return 1;
        }
        let asked = io.confirm(
            "Submit, then end your session? Ending is final: you can't work in this \
             attempt again.",
        );
        if !asked {
            io.say("Nothing was submitted, and your session goes on.");
            return 1;
        }
    }
    io.say("Submitting…");
    let done = match read!(post(ctx, "/v1/submit", b"", SLOW), WorkspaceSubmitted) {
        Ok(done) => done,
        Err(r) => return r.fail(io, &helps),
    };
    for line in receipt(&done) {
        io.say(line);
    }
    let id = done.submitted.submission_id;
    if let Some(line) = counting(ctx, id) {
        io.say(line);
    }
    if f.end {
        let body = serde_json::to_vec(&EndSession {
            submitted: Some(id),
        })
        .unwrap_or_default();
        return end::end_now(ctx, io, &body);
    }
    if f.watch {
        return watch(ctx, io, id);
    }
    io.say(format!(
        "`pedagog results {id}` shows its results once it's graded."
    ));
    0
}

fn helps(status: u16) -> Option<String> {
    match status {
        409 => Some("`pedagog attempts` shows your attempts and their submissions".into()),
        422 => Some(
            "save your work in the workspace, fix anything named above, then run \
             `pedagog submit` again"
                .into(),
        ),
        _ => None,
    }
}

/// What was submitted, and what wasn't.
fn receipt(done: &WorkspaceSubmitted) -> Vec<String> {
    let s = &done.submitted;
    let r = &s.receipt;
    let when = match &done.late {
        Some(late) => late.clone(),
        None => "on time".to_owned(),
    };
    let mut out = vec![format!(
        "Submitted {} as submission {}, in attempt {} ({when}):",
        say::count(r.files.len(), "file", "files"),
        s.submission_id,
        done.snapshot.attempt,
    )];
    out.extend(r.files.iter().map(|f| format!("  {f}")));
    if !r.ignored.is_empty() {
        out.push(format!(
            "Not submitted: {} the assignment's rules don't take:",
            say::count(r.ignored.len(), "file", "files")
        ));
        out.extend(r.ignored.iter().map(|f| format!("  {f}")));
    }
    if r.rebuildable > 0 {
        out.push(format!(
            "Not submitted: {} in folders that are rebuilt (.git, node_modules, .venv, \
             __pycache__, target).",
            say::count(r.rebuildable, "file", "files")
        ));
    }
    if r.junk > 0 {
        out.push(format!(
            "Not submitted: {} of system clutter (like .DS_Store).",
            say::count(r.junk, "file", "files")
        ));
    }
    if let Some(left) = done.submissions_left {
        out.push(match left {
            0 => "That was this attempt's last submission.".to_owned(),
            1 => "This attempt takes 1 more submission.".to_owned(),
            n => format!("This attempt takes {n} more submissions."),
        });
    }
    out.push(format!(
        "Your whole workspace was saved with it: `pedagog restore --submission {}` brings it back.",
        s.submission_id
    ));
    out
}

/// Whether submission `id` counts now, if the daemon can say.
fn counting(ctx: &Ctx, id: i64) -> Option<String> {
    let this = results::fetch(ctx, Some(id)).ok()?;
    if this.counts {
        return Some("It counts: your grade comes from it now.".to_owned());
    }
    if this.counts_hidden {
        return Some(
            "Your highest-scoring submission counts; which one isn't shown, since hidden \
             tests decide it."
                .to_owned(),
        );
    }
    let counting = results::fetch(ctx, None).ok().filter(|c| c.counts)?;
    Some(if results::settled(&this) {
        format!("It doesn't count: submission {} does.", counting.submission)
    } else {
        format!(
            "Submission {} counts for now; this one may once it's graded.",
            counting.submission
        )
    })
}

/// Follow submission `id`'s grading until it's done, saying each change.
fn watch(ctx: &Ctx, io: &mut Io, id: i64) -> i32 {
    io.say("Following its grading (Ctrl-C stops following; grading carries on).");
    let mut last: Option<String> = None;
    let mut misses = 0;
    loop {
        match results::fetch(ctx, Some(id)) {
            Ok(r) => {
                misses = 0;
                if results::settled(&r) {
                    io.say("");
                    for line in results::lines(&r) {
                        io.say(line);
                    }
                    return i32::from(r.status == RunState::Error);
                }
                let now = progress(&r);
                if last.as_deref() != Some(now.as_str()) {
                    io.say(&now);
                    last = Some(now);
                }
            }
            Err(Refusal::Said(status, what)) if status < 500 => {
                return Refusal::Said(status, what).fail(io, &|_| {
                    Some(format!(
                        "its results will be on the assignment's page in Pedagog, as \
                         submission {id}"
                    ))
                });
            }
            Err(r) => {
                misses += 1;
                if misses >= 5 {
                    return r.fail(io, &|_| None);
                }
            }
        }
        std::thread::sleep(ctx.poll);
    }
}

fn progress(r: &MyResults) -> String {
    match (r.status, r.queue_position) {
        (RunState::Queued, Some(n)) => format!("Queued: position {n}."),
        (RunState::Queued, None) => "Queued.".to_owned(),
        _ => "Grading…".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::tests::{Fake, Term, fake};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn submitted(late: Option<&str>, left: Option<u32>) -> String {
        serde_json::json!({
            "submission_id": 14, "run_id": 20, "build_id": 3, "tree_hash": "t",
            "queue_position": 2,
            "files": ["main.py", "util.py"], "ignored": ["scratch.py"], "junk": 0,
            "rebuildable": 12, "unpacked": null, "stripped": null, "size_bytes": 300,
            "counted_at": "2026-12-20T10:42:00Z", "late": late,
            "snapshot": {"id": 101, "kind": "submit", "attempt": 2, "current": true,
                         "submission": 14, "created_at": "2026-12-20T10:42:00Z",
                         "files": 30, "bytes": 9000},
            "submissions_left": left,
        })
        .to_string()
    }

    fn results(status: &str, counts: bool) -> String {
        serde_json::json!({
            "submission": 14, "counts": counts, "activated": false,
            "counted_at": "2026-12-20T10:42:00Z", "submitted_by": null, "late": null,
            "status": status, "queue_position": if status == "queued" { Some(1) } else { None },
            "why": null, "next": null,
            "results": if status == "graded" { Some(serde_json::json!({
                "tests": [{"name": "adds", "status": "pass", "score": 2.0, "max": 2.0}],
                "score": 2.0, "total": 2.0, "hidden_until": [], "hidden_never": false,
            })) } else { None },
        })
        .to_string()
    }

    fn daemon() -> Fake {
        let polls = Arc::new(AtomicUsize::new(0));
        fake(Box::new(move |method, path, _| {
            match (method, path) {
            ("POST", "/v1/submit") => (201, submitted(None, Some(2))),
            ("POST", "/v1/end") => (200, r#"{"id":7,"attempt":2,"state":"ended","session":"stopped","queue_position":null,"ends_at":null,"host":"h","stop_reason":"ended","ended_how":"submit_end","message":null}"#.into()),
            ("GET", "/v1/results?submission=14") => {
                let n = polls.fetch_add(1, Ordering::SeqCst);
                let status = ["queued", "queued", "queued", "grading", "graded"][n.min(4)];
                (200, results(status, true))
            }
            _ => (404, r#"{"error":"no"}"#.into()),
        }
        }))
    }

    #[test]
    fn a_submit_says_what_went_in_what_didnt_and_that_it_counts() {
        let d = daemon();
        let mut t = Term::new("");
        assert_eq!(main(&d.ctx, &mut t.io(), &[]), 0, "{}", t.err());
        assert_eq!(
            t.out(),
            "Submitting…\n\
             Submitted 2 files as submission 14, in attempt 2 (on time):\n  \
             main.py\n  util.py\n\
             Not submitted: 1 file the assignment's rules don't take:\n  scratch.py\n\
             Not submitted: 12 files in folders that are rebuilt (.git, node_modules, .venv, \
             __pycache__, target).\n\
             This attempt takes 2 more submissions.\n\
             Your whole workspace was saved with it: `pedagog restore --submission 14` brings \
             it back.\n\
             It counts: your grade comes from it now.\n\
             `pedagog results 14` shows its results once it's graded.\n"
        );
    }

    #[test]
    fn watch_follows_grading_until_the_results() {
        let d = daemon();
        let mut t = Term::new("");
        assert_eq!(
            main(&d.ctx, &mut t.io(), &["--watch".into()]),
            0,
            "{}",
            t.err()
        );
        let out = t.out();
        let after = out.split("Following its grading").nth(1).unwrap();
        assert_eq!(
            after,
            " (Ctrl-C stops following; grading carries on).\n\
             Queued: position 1.\n\
             Grading…\n\
             \n\
             Submission 14 · 2026-12-20 10:42 UTC · counts\n\
             Score: 2 / 2\n\
             \n  pass  adds  2 / 2\n"
        );
    }

    #[test]
    fn end_asks_first_and_records_submit_and_end() {
        let d = daemon();
        let mut t = Term::new("n\n");
        assert_eq!(main(&d.ctx, &mut t.io(), &["--end".into()]), 1);
        assert!(
            t.out()
                .ends_with("Nothing was submitted, and your session goes on.\n")
        );
        assert!(
            d.asked.lock().unwrap().is_empty(),
            "nothing asked of the daemon"
        );

        let mut t = Term::new("y\n");
        assert_eq!(
            main(&d.ctx, &mut t.io(), &["--end".into()]),
            0,
            "{}",
            t.err()
        );
        assert!(t.out().ends_with(
            "Your session has ended. This workspace closes in a moment; your files are saved.\n"
        ));
        let asked = d.asked.lock().unwrap();
        let end = asked.iter().find(|a| a.1 == "/v1/end").unwrap();
        assert_eq!(end.2, r#"{"submitted":14}"#);
        drop(asked);

        let mut t = Term::new("");
        t.interactive = false;
        assert_eq!(main(&d.ctx, &mut t.io(), &["--end".into()]), 1);
        assert!(
            t.err()
                .contains("help: run it in a terminal to be asked, or add --yes")
        );
        let mut t = Term::new("");
        t.interactive = false;
        assert_eq!(
            main(&d.ctx, &mut t.io(), &["--end".into(), "--yes".into()]),
            0
        );
    }

    #[test]
    fn refusals_say_why_with_help() {
        let d = fake(Box::new(|_, _, _| {
            (
                409,
                r#"{"error":"you've submitted 3 times this attempt, which is all it takes"}"#
                    .into(),
            )
        }));
        let mut t = Term::new("");
        assert_eq!(main(&d.ctx, &mut t.io(), &[]), 1);
        assert_eq!(
            t.err(),
            "error: you've submitted 3 times this attempt, which is all it takes\n\
             help: `pedagog attempts` shows your attempts and their submissions\n"
        );
        let d = fake(Box::new(|_, _, _| {
            (422, r#"{"error":"nothing to submit"}"#.into())
        }));
        let mut t = Term::new("");
        main(&d.ctx, &mut t.io(), &[]);
        assert!(
            t.err()
                .starts_with("error: nothing to submit\nhelp: save your work")
        );
        let d = fake(Box::new(|_, _, _| {
            (
                401,
                r#"{"error":"this session has stopped, or the token isn't one"}"#.into(),
            )
        }));
        let mut t = Term::new("");
        main(&d.ctx, &mut t.io(), &[]);
        assert!(t.err().contains("help: this session has ended or stopped"));
        let mut t = Term::new("");
        assert_eq!(
            main(&d.ctx, &mut t.io(), &["--watch".into(), "--end".into()]),
            64
        );
        assert!(t.err().contains(
            "help: run `pedagog submit --end`, then see the results on the assignment's page"
        ));
        assert_eq!(main(&d.ctx, &mut t.io(), &["--now".into()]), 64);
    }

    #[test]
    fn a_late_last_submission_says_so() {
        let done: WorkspaceSubmitted =
            serde_json::from_str(&submitted(Some("late by 5 minutes"), Some(0))).unwrap();
        let lines = receipt(&done);
        assert!(lines[0].ends_with("(late by 5 minutes):"), "{}", lines[0]);
        assert!(lines.contains(&"That was this attempt's last submission.".to_owned()));
    }
}
