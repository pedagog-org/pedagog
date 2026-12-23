//! `pedagog results [SUBMISSION]`: the submission that counts, or one named,
//! and its results as the student may see them now.

use pedagog_core::api::{MyResults, RunState};
use pedagog_core::results::{Status, StepResult};
use pedagog_core::view::{ScoresNote, ShownItem, ShownTest, StudentView, Withheld, score_said};

use crate::ask::{Ctx, Io, Refusal, get, read};
use crate::say;

/// Lines of a test's error shown before the rest is cut.
const ERROR_LINES: usize = 8;

pub fn main(ctx: &Ctx, io: &mut Io, args: &[String]) -> i32 {
    let submission = match args {
        [] => None,
        [n] => match n.trim_start_matches('#').parse::<i64>() {
            Ok(n) => Some(n),
            Err(_) => return usage(io, &format!("{n:?} isn't a submission's number")),
        },
        _ => return usage(io, "give at most one submission"),
    };
    match fetch(ctx, submission) {
        Ok(r) => {
            for line in lines(&r) {
                io.say(line);
            }
            0
        }
        Err(r) => r.fail(io, &helps),
    }
}

fn usage(io: &mut Io, what: &str) -> i32 {
    io.fail(
        what,
        &[],
        Some("pedagog results shows the submission that counts; pedagog results 14 shows submission 14"),
    );
    64
}

pub fn helps(status: u16) -> Option<String> {
    (status == 404).then(|| {
        "`pedagog attempts` lists your submissions; `pedagog submit` submits your files".into()
    })
}

pub fn fetch(ctx: &Ctx, submission: Option<i64>) -> Result<MyResults, Refusal> {
    let path = match submission {
        Some(n) => format!("/v1/results?submission={n}"),
        None => "/v1/results".to_owned(),
    };
    read!(get(ctx, &path), MyResults)
}

/// Whether grading is done, one way or the other.
pub fn settled(r: &MyResults) -> bool {
    matches!(r.status, RunState::Graded | RunState::Error)
}

/// "Submission 14 · 2026-12-20 10:42 UTC · late by 5 minutes · counts".
pub fn heading(r: &MyResults) -> String {
    let mut parts = vec![
        format!("Submission {}", r.submission),
        say::when(&r.counted_at),
    ];
    if let Some(late) = &r.late {
        parts.push(late.clone());
    }
    if let Some(by) = &r.submitted_by {
        parts.push(format!("sent by {by}"));
    }
    if r.counts {
        parts.push(match &r.activated_by {
            Some(by) => format!("counts (chosen by {by})"),
            None => "counts".to_owned(),
        });
    }
    parts.join(" · ")
}

/// Everything about `r`, as lines.
pub fn lines(r: &MyResults) -> Vec<String> {
    let mut out = vec![heading(r)];
    match r.status {
        RunState::Queued => out.push(match r.queue_position {
            Some(n) => format!("Waiting to be graded (position {n} in the queue)."),
            None => "Waiting to be graded.".to_owned(),
        }),
        RunState::Grading => out.push("Being graded now.".to_owned()),
        RunState::Error => {
            out.push(format!(
                "It couldn't be graded: {}",
                r.why.as_deref().unwrap_or("something went wrong")
            ));
            if let Some(detail) = &r.detail {
                out.extend(detail.lines().map(|l| format!("  {l}")));
            }
            if let Some(next) = &r.next {
                out.push(format!("help: {next}"));
            }
        }
        RunState::Graded => match &r.results {
            Some(view) => out.extend(graded(view)),
            None => out.push("Graded; its results aren't shown yet.".to_owned()),
        },
    }
    for note in &r.notes {
        out.push(format!("note: {note}"));
    }
    if r.counts_hidden {
        out.push(
            "Your highest-scoring submission counts; which one isn't shown, since hidden \
             tests decide it."
                .to_owned(),
        );
    }
    out
}

fn graded(view: &StudentView) -> Vec<String> {
    let mut out = vec![format!(
        "Score: {}",
        score_said(view.score, view.total, view.points_total)
    )];
    if !view.tests.is_empty() {
        out.push(String::new());
    }
    let width = view
        .tests
        .iter()
        .map(|t| t.name.chars().count())
        .max()
        .unwrap_or(0);
    for t in &view.tests {
        out.extend(test(t, width));
    }
    let count = |k: fn(&Withheld) -> bool| {
        view.tests
            .iter()
            .filter(|t| t.withheld.as_ref().is_some_and(k))
            .count()
    };
    let note = ScoresNote {
        details_hidden: count(|w| matches!(w, Withheld::Details { .. })),
        score_only: count(|w| *w == Withheld::ScoreOnly),
        hidden: view.hidden.clone(),
    };
    let more = note.lines();
    if !more.is_empty() {
        out.push(String::new());
        out.extend(more);
    }
    out
}

fn status_word(s: Status) -> &'static str {
    match s {
        Status::Pass => "pass",
        Status::Fail => "FAIL",
        Status::Error => "ERROR",
        Status::Skip => "skip",
    }
}

fn test(t: &ShownTest, width: usize) -> Vec<String> {
    let points = match t.extra_credit {
        Some(extra) => format!(
            "+{} extra credit",
            pedagog_core::view::points(t.score.min(extra))
        ),
        None => format!(
            "{} / {}",
            pedagog_core::view::points(t.score),
            pedagog_core::view::points(t.max)
        ),
    };
    let mut out = vec![format!(
        "  {:<5} {:<width$}  {points}",
        status_word(t.status),
        t.name
    )];
    if let Some(w) = t.withheld {
        out.push(format!("        ({})", w.said()));
    }
    if t.status == Status::Pass {
        return out;
    }
    for item in t.feedback.iter().flatten() {
        failed_steps(item, &mut out);
    }
    if let Some(error) = &t.error {
        let lines: Vec<&str> = error.lines().collect();
        out.extend(
            lines
                .iter()
                .take(ERROR_LINES)
                .map(|l| format!("        {l}")),
        );
        if lines.len() > ERROR_LINES {
            out.push(format!(
                "        … {} more lines on the assignment's page in Pedagog",
                lines.len() - ERROR_LINES
            ));
        }
    }
    out
}

/// What failed in `item` (and its parts): each failed check's message.
fn failed_steps(item: &ShownItem, out: &mut Vec<String>) {
    for step in &item.steps {
        if step.result == Some(StepResult::Fail) {
            let said = step
                .message
                .as_deref()
                .or(step.reason.as_deref())
                .unwrap_or("a check failed");
            out.push(format!("        {}: {said}", item.name));
        }
    }
    for part in &item.parts {
        failed_steps(part, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ask::tests::{Term, fake};

    fn mine(status: &str) -> serde_json::Value {
        serde_json::json!({
            "submission": 14, "counts": true, "activated": false,
            "counted_at": "2026-12-20T10:42:00Z", "submitted_by": null, "late": null,
            "status": status, "queue_position": null, "why": null, "next": null,
            "results": null,
        })
    }

    fn graded() -> serde_json::Value {
        let mut r = mine("graded");
        r["results"] = serde_json::json!({
            "tests": [
                {"name": "adds", "status": "pass", "score": 2.0, "max": 2.0},
                {"name": "removes", "status": "fail", "score": 0.0, "max": 2.0,
                 "error": "AssertionError: expected 3, got 4",
                 "feedback": [{"name": "removes", "score": 0.0, "max": 2.0, "steps": [
                     {"result": "fail", "points": 0.0, "message": "the list still has 4"}
                 ]}]},
                {"name": "speed", "status": "pass", "score": 1.0, "max": 1.0,
                 "withheld": {"kind": "score_only"}},
            ],
            "score": 3.0, "total": 5.0, "hidden_until": [], "hidden_never": false,
            "hidden": [{"until": "deadline", "tests": 2, "parts": 0, "points": 5.0, "extra_credit": 0.0}],
            "points_total": 10.0,
        });
        r
    }

    #[test]
    fn graded_results_show_each_test_and_what_failed() {
        let r: MyResults = serde_json::from_value(graded()).unwrap();
        assert_eq!(
            lines(&r),
            [
                "Submission 14 · 2026-12-20 10:42 UTC · counts",
                "Score: 3 / 5 now · 10 points total",
                "",
                "  pass  adds     2 / 2",
                "  FAIL  removes  0 / 2",
                "        removes: the list still has 4",
                "        AssertionError: expected 3, got 4",
                "  pass  speed    1 / 1",
                "        (score only)",
                "",
                "Scores include 1 score-only test.",
                "2 hidden tests (5 points) aren't included: results after the deadline.",
            ]
        );
    }

    #[test]
    fn not_graded_yet_or_not_gradable() {
        let mut queued = mine("queued");
        queued["queue_position"] = 2.into();
        let r: MyResults = serde_json::from_value(queued).unwrap();
        assert_eq!(
            lines(&r)[1],
            "Waiting to be graded (position 2 in the queue)."
        );
        let mut broken = mine("error");
        broken["why"] = "Your code has a syntax error.".into();
        broken["detail"] = "main.py, line 3".into();
        broken["next"] = "Fix it and submit again.".into();
        broken["counts"] = false.into();
        let r: MyResults = serde_json::from_value(broken).unwrap();
        assert_eq!(
            lines(&r),
            [
                "Submission 14 · 2026-12-20 10:42 UTC",
                "It couldn't be graded: Your code has a syntax error.",
                "  main.py, line 3",
                "help: Fix it and submit again.",
            ]
        );
    }

    #[test]
    fn results_asks_for_the_one_named_or_the_one_that_counts() {
        let d = fake(Box::new(|_, path, _| match path {
            "/v1/results" | "/v1/results?submission=14" => (200, mine("grading").to_string()),
            _ => (404, r#"{"error":"no submission 9 here"}"#.into()),
        }));
        let mut t = Term::new("");
        assert_eq!(main(&d.ctx, &mut t.io(), &[]), 0);
        assert_eq!(main(&d.ctx, &mut t.io(), &["#14".into()]), 0);
        assert!(t.out().contains("Being graded now."), "{}", t.out());
        assert_eq!(main(&d.ctx, &mut t.io(), &["9".into()]), 1);
        assert_eq!(
            t.err(),
            "error: no submission 9 here\nhelp: `pedagog attempts` lists your submissions; \
             `pedagog submit` submits your files\n"
        );
        let mut t = Term::new("");
        assert_eq!(main(&d.ctx, &mut t.io(), &["latest".into()]), 64);
        assert!(
            t.err()
                .starts_with("error: \"latest\" isn't a submission's number\n")
        );
        let asked: Vec<String> = d
            .asked
            .lock()
            .unwrap()
            .iter()
            .map(|a| a.1.clone())
            .collect();
        assert_eq!(
            asked,
            [
                "/v1/results",
                "/v1/results?submission=14",
                "/v1/results?submission=9"
            ]
        );
    }
}
