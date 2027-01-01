//! What a run found: a line per example, and a table for a CI job's summary.

use std::fmt::Write;
use std::time::Duration;

/// How an example's validation came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Built, and its reference solution agrees with its tests.
    Passed,
    /// A check, the build or the solution failed.
    Failed,
    /// Its results can't be trusted (none, unparseable, inconsistent).
    Invalid,
    /// Built; nothing to run (no tests or reference solution, or an
    /// environment-only file).
    Skipped,
}

impl Status {
    fn word(self) -> &'static str {
        match self {
            Status::Passed => "passed",
            Status::Failed => "failed",
            Status::Invalid => "invalid",
            Status::Skipped => "skipped",
        }
    }

    pub fn is_bad(self) -> bool {
        matches!(self, Status::Failed | Status::Invalid)
    }
}

/// An example's outcome.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub name: String,
    pub status: Status,
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
    pub took: Duration,
}

/// `name: status (12 s)`, then its problems and warnings, indented.
pub fn line(o: &Outcome) -> String {
    let mut out = format!("{}: {} ({} s)", o.name, o.status.word(), o.took.as_secs());
    for p in &o.problems {
        for (i, l) in p.lines().enumerate() {
            let lead = if i == 0 { "  - " } else { "    " };
            let _ = write!(out, "\n{lead}{l}");
        }
    }
    for w in &o.warnings {
        let _ = write!(out, "\n  warning: {w}");
    }
    out
}

/// `2 passed, 1 failed`, then invalid and skipped counts when there are any.
pub fn totals(outcomes: &[Outcome]) -> String {
    let count = |s: Status| outcomes.iter().filter(|o| o.status == s).count();
    let mut out = format!(
        "{} passed, {} failed",
        count(Status::Passed),
        count(Status::Failed)
    );
    for s in [Status::Invalid, Status::Skipped] {
        if count(s) > 0 {
            let _ = write!(out, ", {} {}", count(s), s.word());
        }
    }
    out
}

/// A Markdown table of every outcome, for `$GITHUB_STEP_SUMMARY`.
pub fn summary(outcomes: &[Outcome]) -> String {
    let mut out =
        String::from("| Example | Result | Time | Problems |\n| --- | --- | --- | --- |\n");
    for o in outcomes {
        let problems = o
            .problems
            .iter()
            .map(|p| p.lines().next().unwrap_or_default().replace('|', "\\|"))
            .collect::<Vec<_>>()
            .join("<br>");
        let _ = writeln!(
            out,
            "| `{}` | {} | {} s | {} |",
            o.name,
            o.status.word(),
            o.took.as_secs(),
            problems
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(status: Status, problems: &[&str]) -> Outcome {
        Outcome {
            name: "hspt22-dog".into(),
            status,
            problems: problems.iter().map(|p| (*p).to_owned()).collect(),
            warnings: Vec::new(),
            took: Duration::from_secs(42),
        }
    }

    #[test]
    fn a_line_carries_its_problems_indented() {
        let mut o = outcome(Status::Failed, &["the image didn't build:\nexit 1"]);
        o.warnings.push("it can't build on linux-arm64".into());
        assert_eq!(
            line(&o),
            "hspt22-dog: failed (42 s)\n  - the image didn't build:\n    exit 1\n  warning: it can't build on linux-arm64"
        );
        assert_eq!(
            line(&outcome(Status::Passed, &[])),
            "hspt22-dog: passed (42 s)"
        );
    }

    #[test]
    fn the_summary_is_a_table_row_each() {
        let s = summary(&[
            outcome(Status::Invalid, &["a|b\nmore"]),
            outcome(Status::Skipped, &[]),
        ]);
        assert_eq!(
            s,
            "| Example | Result | Time | Problems |\n| --- | --- | --- | --- |\n\
             | `hspt22-dog` | invalid | 42 s | a\\|b |\n\
             | `hspt22-dog` | skipped | 42 s |  |\n"
        );
        assert!(Status::Invalid.is_bad() && !Status::Skipped.is_bad());
    }

    #[test]
    fn the_totals_count_each_status_not_every_example_as_validated() {
        assert_eq!(
            totals(&[outcome(Status::Failed, &["docker can't build"])]),
            "0 passed, 1 failed"
        );
        assert_eq!(
            totals(&[
                outcome(Status::Passed, &[]),
                outcome(Status::Passed, &[]),
                outcome(Status::Invalid, &[]),
                outcome(Status::Skipped, &[]),
            ]),
            "2 passed, 0 failed, 1 invalid, 1 skipped"
        );
    }
}
