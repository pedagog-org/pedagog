//! How the command says things: times, lengths, sizes, counts and the
//! counting rules, in plain words.

use pedagog_core::api::{RunState, SubmissionRow};
use pedagog_core::recipe::limits::Counting;

/// "2026-12-20 10:42 UTC" from RFC 3339; another offset is kept as given
/// ("2026-12-20 10:42 -05:00").
pub fn when(at: &str) -> String {
    let (Some(day), Some(time)) = (at.get(..10), at.get(11..16)) else {
        return at.to_owned();
    };
    let zone = if at.ends_with('Z') || at.ends_with("+00:00") {
        "UTC".to_owned()
    } else {
        at.get(at.len().saturating_sub(6)..)
            .filter(|z| z.starts_with(['+', '-']))
            .unwrap_or("")
            .to_owned()
    };
    format!("{day} {time} {zone}").trim_end().to_owned()
}

/// "1 file", "3 files".
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// "48 minutes", "1 hour 5 minutes", "less than a minute".
pub fn length(ms: i64) -> String {
    let minutes = ms / 60_000;
    let (h, m) = (minutes / 60, minutes % 60);
    let hours = usize::try_from(h).unwrap_or(0);
    let mins = usize::try_from(m).unwrap_or(0);
    match (hours, mins) {
        (0, 0) => "less than a minute".to_owned(),
        (0, m) => count(m, "minute", "minutes"),
        (h, 0) => count(h, "hour", "hours"),
        (h, m) => format!(
            "{} {}",
            count(h, "hour", "hours"),
            count(m, "minute", "minutes")
        ),
    }
}

/// "180 MB", "2.5 KB", "12 bytes".
pub fn size(bytes: u64) -> String {
    let units = [(1e9, "GB"), (1e6, "MB"), (1e3, "KB")];
    #[allow(clippy::cast_precision_loss)]
    let b = bytes as f64;
    for (unit, name) in units {
        if b >= unit {
            let n = b / unit;
            return if n >= 10.0 || n.fract() < 0.05 {
                format!("{n:.0} {name}")
            } else {
                format!("{n:.1} {name}")
            };
        }
    }
    count(
        usize::try_from(bytes).unwrap_or(usize::MAX),
        "byte",
        "bytes",
    )
}

/// Which submission the grade comes from.
pub fn counting(attempt: Counting, submission: Counting) -> String {
    let attempt = match attempt {
        Counting::Latest => "your latest attempt",
        Counting::Highest => "your highest-scoring attempt",
    };
    let submission = match submission {
        Counting::Latest => "your latest submission",
        Counting::Highest => "your highest-scoring submission",
    };
    format!("Your grade comes from {attempt}, and in it from {submission}.")
}

/// Where a submission's grading is: "queued (position 2)", "grading",
/// "graded 8 / 10", "couldn't be graded".
pub fn status(state: Option<RunState>, queue: Option<i64>, row: Option<&SubmissionRow>) -> String {
    match state {
        None | Some(RunState::Queued) => match queue {
            Some(n) => format!("queued (position {n})"),
            None => "queued".to_owned(),
        },
        Some(RunState::Grading) => "grading".to_owned(),
        Some(RunState::Graded) => match row.and_then(|r| r.shown) {
            Some(s) => format!("graded {}", s.said()),
            None => "graded".to_owned(),
        },
        Some(RunState::Error) => "couldn't be graded".to_owned(),
    }
}

/// How an attempt ended, from `ended_how`.
pub fn ended_how(how: &str) -> &'static str {
    match how {
        "time" => "its time ran out",
        "close" => "the assignment closed",
        "student" => "you ended it",
        "staff" => "staff ended it",
        "submit_end" => "you submitted and ended it",
        _ => "it ended",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_said_to_the_minute_with_their_zone() {
        assert_eq!(when("2026-12-20T15:04:05.120Z"), "2026-12-20 15:04 UTC");
        assert_eq!(when("2026-12-20T15:04:05+00:00"), "2026-12-20 15:04 UTC");
        assert_eq!(when("2026-10-20T15:05:00-04:00"), "2026-10-20 15:05 -04:00");
        assert_eq!(when("soon"), "soon");
    }

    #[test]
    fn lengths_sizes_and_counts() {
        assert_eq!(length(30_000), "less than a minute");
        assert_eq!(length(48 * 60_000 + 5_000), "48 minutes");
        assert_eq!(length(65 * 60_000), "1 hour 5 minutes");
        assert_eq!(length(120 * 60_000), "2 hours");
        assert_eq!(size(12), "12 bytes");
        assert_eq!(size(2_500), "2.5 KB");
        assert_eq!(size(180_000_000), "180 MB");
        assert_eq!(count(1, "file", "files"), "1 file");
        assert_eq!(count(0, "file", "files"), "0 files");
    }

    #[test]
    fn the_counting_rules_in_words() {
        assert_eq!(
            counting(Counting::Latest, Counting::Highest),
            "Your grade comes from your latest attempt, and in it from your \
             highest-scoring submission."
        );
    }
}
