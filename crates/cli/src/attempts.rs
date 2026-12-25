//! `pedagog attempts`: every attempt at the assignment, its submissions,
//! what's left, and which counts.

use pedagog_core::api::{AttemptSummary, SessionAttempts, SubmissionRow};

use crate::ask::{Ctx, Io, get, read};
use crate::say;

pub fn main(ctx: &Ctx, io: &mut Io, args: &[String]) -> i32 {
    if let Some(other) = args.first() {
        io.fail(
            &format!("pedagog attempts doesn't take {other:?}"),
            &[],
            Some("pedagog attempts lists them all; pedagog results N shows one submission"),
        );
        return 64;
    }
    match read!(get(ctx, "/v1/attempts"), SessionAttempts) {
        Ok(all) => {
            for line in lines(&all) {
                io.say(line);
            }
            0
        }
        Err(r) => r.fail(io, &|_| None),
    }
}

fn state(a: &AttemptSummary) -> String {
    let since = |what: &str| match &a.started_at {
        Some(at) => format!("{what} since {}", say::when(at)),
        None => what.to_owned(),
    };
    match a.state.as_str() {
        "ended" => match (&a.ended_at, &a.ended_how) {
            (Some(at), Some(how)) => format!("ended {} ({})", say::when(at), say::ended_how(how)),
            (Some(at), None) => format!("ended {}", say::when(at)),
            _ => "ended".to_owned(),
        },
        "running" => since("running"),
        "starting" => "starting".to_owned(),
        "stopped" => "stopped; you can start it again".to_owned(),
        "paused" => "stopped by staff for later".to_owned(),
        "resumable" => "staff let you continue it".to_owned(),
        other => other.to_owned(),
    }
}

fn row(r: &SubmissionRow) -> String {
    let mut parts = vec![
        format!("  #{:<5}", r.id),
        say::when(&r.counted_at),
        say::status(r.status, None, Some(r)),
    ];
    if let Some(late) = &r.late {
        parts.push(late.clone());
    }
    if r.counts {
        parts.push(match &r.activated_by {
            Some(by) => format!("counts (chosen by {by})"),
            None => "counts".to_owned(),
        });
    } else if r.best_you_can_see {
        parts.push("highest of the scores you can see".to_owned());
    }
    parts.join("  ")
}

pub fn lines(all: &SessionAttempts) -> Vec<String> {
    let mut out = Vec::new();
    for a in &all.attempts {
        let this = if a.current { " (this one)" } else { "" };
        out.push(format!("Attempt {}{this} · {}", a.number, state(a)));
        if a.submissions.is_empty() {
            out.push("  no submissions".to_owned());
        }
        // Oldest first, as the attempts are: the api lists them newest first.
        let mut subs: Vec<_> = a.submissions.iter().collect();
        subs.sort_by_key(|s| s.id);
        out.extend(subs.into_iter().map(row));
    }
    if all.attempts.is_empty() {
        out.push("No attempts yet.".to_owned());
    }
    out.push(String::new());
    let mut left = Vec::new();
    if let Some(limit) = all.attempts_limit {
        let used = u32::try_from(all.attempts.len()).unwrap_or(u32::MAX);
        left.push(remaining(limit, used, "attempt", "attempts"));
    }
    if let (Some(limit), Some(current)) = (
        all.submissions_per_attempt,
        all.attempts.iter().find(|a| a.current),
    ) {
        let used = u32::try_from(current.submissions.len()).unwrap_or(u32::MAX);
        left.push(format!(
            "{} in this attempt",
            remaining(limit, used, "submission", "submissions")
        ));
    }
    if !left.is_empty() {
        out.push(format!("{}.", capitalized(&left.join("; "))));
    }
    out.push(say::counting(
        all.which_attempt_counts,
        all.which_submission_counts,
    ));
    out
}

/// "2 of 3 attempts left", "no submissions left".
fn remaining(limit: u32, used: u32, one: &str, many: &str) -> String {
    match limit.saturating_sub(used) {
        0 => format!("no {many} left"),
        n => format!(
            "{n} of {limit} {} left",
            if limit == 1 { one } else { many }
        ),
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::tests::{Term, fake};

    fn sample() -> serde_json::Value {
        let sub = |id: i64, status: &str, counts: bool, shown: Option<(f64, f64)>| {
            serde_json::json!({"id": id, "counted_at": "2026-12-20T10:42:00Z", "late": null,
                "submitted_by": null, "staff": false, "status": status, "counts": counts,
                "activated_by": null,
                "shown": shown.map(|(score, total)| serde_json::json!({"score": score, "total": total})),
                "files": 2, "size_bytes": 10})
        };
        serde_json::json!({
            "attempts": [
                {"number": 1, "current": false, "state": "ended",
                 "started_at": "2026-12-19T14:00:00Z", "ended_at": "2026-12-19T15:00:00Z",
                 "ended_how": "time", "submissions": [sub(9, "graded", false, Some((6.0, 10.0)))]},
                {"number": 2, "current": true, "state": "running",
                 "started_at": "2026-12-20T10:00:00Z",
                 "submissions": [sub(14, "queued", true, None), sub(13, "graded", false, Some((8.0, 10.0)))]},
            ],
            "attempts_limit": 3, "submissions_per_attempt": 3,
            "which_attempt_counts": "latest", "which_submission_counts": "latest",
        })
    }

    #[test]
    fn attempts_list_each_with_its_submissions_and_whats_left() {
        let d = fake(Box::new(|_, _, _| (200, sample().to_string())));
        let mut t = Term::new("");
        assert_eq!(main(&d.ctx, &mut t.io(), &[]), 0);
        assert_eq!(
            t.out(),
            "Attempt 1 · ended 2026-12-19 15:00 UTC (its time ran out)\n\
             \x20 #9      2026-12-20 10:42 UTC  graded 6 / 10\n\
             Attempt 2 (this one) · running since 2026-12-20 10:00 UTC\n\
             \x20 #13     2026-12-20 10:42 UTC  graded 8 / 10\n\
             \x20 #14     2026-12-20 10:42 UTC  queued  counts\n\
             \n\
             1 of 3 attempts left; 1 of 3 submissions left in this attempt.\n\
             Your grade comes from your latest attempt, and in it from your latest submission.\n"
        );
    }

    #[test]
    fn unlimited_says_only_which_counts() {
        let mut all: SessionAttempts = serde_json::from_value(sample()).unwrap();
        all.attempts_limit = None;
        all.submissions_per_attempt = None;
        let lines = lines(&all);
        assert_eq!(lines[lines.len() - 2], "");
        assert!(lines.last().unwrap().starts_with("Your grade comes from"));
    }
}
