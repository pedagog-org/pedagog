//! `pedagog end [--yes]`: end the session's attempt, as End session does in
//! the app. It asks first: ending is final, and nothing is submitted for
//! the student.

use pedagog_core::api::{LocalState, SessionAttempts, SessionView};

use crate::ask::{Ctx, Io, get, post, read};
use crate::say;

pub fn main(ctx: &Ctx, io: &mut Io, args: &[String]) -> i32 {
    let mut yes = false;
    for a in args {
        match a.as_str() {
            "--yes" | "-y" => yes = true,
            other => {
                io.fail(
                    &format!("pedagog end doesn't take {other:?}"),
                    &[],
                    Some("pedagog end [--yes]"),
                );
                return 64;
            }
        }
    }
    let state = match read!(get(ctx, "/v1/state"), LocalState) {
        Ok(s) => s,
        Err(r) => return r.fail(io, &|_| None),
    };
    if state.session.as_ref().is_some_and(|s| s.state == "ended") {
        return io.fail(
            "this session has already ended",
            &[],
            Some("your files are saved; the assignment's page in Pedagog says what's next"),
        );
    }
    if !yes {
        if !io.interactive {
            return io.fail(
                "pedagog end needs you to confirm",
                &[],
                Some("run it in a terminal to be asked, or add --yes"),
            );
        }
        for line in before(ctx, &state) {
            io.say(line);
        }
        if !io
            .confirm("End your session now? Ending is final: you can't work in this attempt again.")
        {
            io.say("Your session goes on.");
            return 1;
        }
    }
    end_now(ctx, io, b"")
}

/// What the student should know before ending: the time they'd give up,
/// and whether this attempt has a submission.
fn before(ctx: &Ctx, state: &LocalState) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(left) = state.clock.left_ms {
        out.push(format!("You have {} left.", say::length(left)));
    }
    let submitted = read!(get(ctx, "/v1/attempts"), SessionAttempts)
        .ok()
        .and_then(|all| all.attempts.into_iter().find(|a| a.current))
        .map(|a| a.submissions);
    match submitted.as_deref() {
        Some([]) => out.push(
            "You haven't submitted anything in this attempt, and ending doesn't submit: \
             `pedagog submit --end` submits, then ends."
                .to_owned(),
        ),
        Some([latest, ..]) => out.push(format!(
            "Your latest submission in this attempt is {}, at {}. Ending doesn't submit \
             what you've changed since.",
            latest.id,
            say::when(&latest.counted_at)
        )),
        None => out.push("Ending doesn't submit anything for you.".to_owned()),
    }
    out
}

/// `POST /v1/end` with `body`, and say so.
pub fn end_now(ctx: &Ctx, io: &mut Io, body: &[u8]) -> i32 {
    match read!(post(ctx, "/v1/end", body, crate::ask::SLOW), SessionView) {
        Ok(_) => {
            io.say(
                "Your session has ended. This workspace closes in a moment; your files are saved.",
            );
            0
        }
        Err(r) => r.fail(io, &|status| {
            (status == 409).then(|| {
                "your files are saved; the assignment's page in Pedagog says what's next".into()
            })
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::tests::{Term, fake};

    fn state(ended: bool, left: Option<i64>) -> String {
        serde_json::json!({
            "connected": true,
            "session": {"id": 7, "attempt": 2, "state": if ended { "ended" } else { "running" },
                        "session": "ready", "queue_position": null, "ends_at": null,
                        "host": "h", "stop_reason": null, "ended_how": null, "message": null},
            "clock": {"now": null, "ends_at": null, "left_ms": left},
            "workspace_up": true, "notices": [],
        })
        .to_string()
    }

    fn attempts(submissions: serde_json::Value) -> String {
        serde_json::json!({
            "attempts": [{"number": 2, "current": true, "state": "running",
                          "submissions": submissions}],
            "which_attempt_counts": "latest", "which_submission_counts": "latest",
        })
        .to_string()
    }

    fn row() -> serde_json::Value {
        serde_json::json!({"id": 14, "counted_at": "2026-12-20T10:42:00Z", "late": null,
            "submitted_by": null, "staff": false, "status": "graded", "counts": true,
            "activated_by": null, "shown": null, "files": 2, "size_bytes": 10})
    }

    #[test]
    fn end_says_what_ending_gives_up_and_asks() {
        let d = fake(Box::new(|method, path, _| {
            match (method, path) {
            ("GET", "/v1/state") => (200, state(false, Some(48 * 60_000))),
            ("GET", "/v1/attempts") => (200, attempts(serde_json::json!([]))),
            ("POST", "/v1/end") => (200, r#"{"id":7,"attempt":2,"state":"ended","session":"stopped","queue_position":null,"ends_at":null,"host":"h","stop_reason":"ended","ended_how":"student","message":null}"#.into()),
            _ => (404, String::new()),
        }
        }));
        let mut t = Term::new("no\n");
        assert_eq!(main(&d.ctx, &mut t.io(), &[]), 1);
        assert_eq!(
            t.out(),
            "You have 48 minutes left.\n\
             You haven't submitted anything in this attempt, and ending doesn't submit: \
             `pedagog submit --end` submits, then ends.\n\
             End your session now? Ending is final: you can't work in this attempt again. \
             [y/N] Your session goes on.\n"
        );
        assert!(!d.asked.lock().unwrap().iter().any(|a| a.1 == "/v1/end"));

        let mut t = Term::new("y\n");
        assert_eq!(main(&d.ctx, &mut t.io(), &[]), 0);
        assert!(t.out().ends_with(
            "Your session has ended. This workspace closes in a moment; your files are saved.\n"
        ));
        let mut t = Term::new("");
        t.interactive = false;
        assert_eq!(main(&d.ctx, &mut t.io(), &[]), 1, "not without asking");
        assert_eq!(main(&d.ctx, &mut t.io(), &["--yes".into()]), 0);
    }

    #[test]
    fn the_latest_submission_is_named_before_ending() {
        let d = fake(Box::new(|_, path, _| match path {
            "/v1/attempts" => (200, attempts(serde_json::json!([row()]))),
            _ => (404, String::new()),
        }));
        let st: LocalState = serde_json::from_str(&state(false, None)).unwrap();
        assert_eq!(
            before(&d.ctx, &st),
            [
                "Your latest submission in this attempt is 14, at 2026-12-20 10:42 UTC. Ending \
              doesn't submit what you've changed since."
            ]
        );
    }

    #[test]
    fn an_ended_session_cant_end_again() {
        let d = fake(Box::new(|_, path, _| match path {
            "/v1/state" => (200, state(true, None)),
            _ => (409, r#"{"error":"this attempt has already ended"}"#.into()),
        }));
        let mut t = Term::new("y\n");
        assert_eq!(main(&d.ctx, &mut t.io(), &[]), 1);
        assert!(
            t.err()
                .starts_with("error: this session has already ended\nhelp:")
        );
        let mut t = Term::new("");
        assert_eq!(end_now(&d.ctx, &mut t.io(), b""), 1);
        assert!(
            t.err()
                .starts_with("error: this attempt has already ended\nhelp: your files are saved")
        );
    }
}
