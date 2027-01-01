//! An assignment in words, as the student pages show it: its window as a
//! badge and a "when" line, and the student's own state as a badge. Times
//! come in already formatted ([`Moments`]), so this is plain logic.

use pedagog_core::api::{Mine, RunState, Shown, StudentAssignment, Window};

use crate::time::{Moment, relative};

/// A badge: its class (`b-pass`, …), glyph and words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Badge {
    pub class: &'static str,
    pub glyph: &'static str,
    pub text: String,
}

fn badge(class: &'static str, glyph: &'static str, text: impl Into<String>) -> Badge {
    Badge {
        class,
        glyph,
        text: text.into(),
    }
}

/// The assignment's dates, formatted (`open` is `None` for "always").
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Moments {
    pub open: Option<Moment>,
    pub due: Option<Moment>,
    pub late_due: Option<Moment>,
    /// Late work is accepted forever (`late_due: always`).
    pub late_always: bool,
}

/// "9/10" without trailing zeros: `9.5/10`.
pub fn points(n: f64) -> String {
    let rounded = (n * 100.0).round() / 100.0;
    if rounded.fract() == 0.0 {
        format!("{rounded:.0}")
    } else {
        format!("{rounded}")
    }
}

/// The window, short: `Open`, `Open, late`, `Opens Mon, Oct 26`, `Closed`.
pub fn window_badge(window: Window, m: &Moments) -> Badge {
    match window {
        Window::Open => badge("b-pass", "●", "Open"),
        Window::OpenLate => badge("b-warn", "!", "Open, late"),
        Window::Upcoming => badge(
            "b-info",
            "○",
            m.open
                .as_ref()
                .map_or("Opens later".to_owned(), |o| format!("Opens {}", o.day)),
        ),
        Window::NoDates => badge("", "–", "No dates set"),
        Window::Closed => badge("", "■", "Closed"),
    }
}

/// When it's due, opens or closed, as one line.
pub fn when_line(window: Window, m: &Moments, now: f64) -> String {
    let rel = |x: &Moment| relative(x.ms, now);
    match window {
        Window::Open => match &m.due {
            Some(due) => {
                let mut line = format!("Due {} · {}", due.text, rel(due));
                if let Some(late) = &m.late_due {
                    line.push_str(&format!(" · late until {}", late.day));
                } else if m.late_always {
                    line.push_str(" · late work accepted any time");
                }
                line
            }
            None => "Open, no deadline".to_owned(),
        },
        Window::OpenLate => {
            let due = m.due.as_ref().map(|d| d.day.clone()).unwrap_or_default();
            match &m.late_due {
                Some(late) => format!("Was due {due} · late until {}", late.text),
                None if m.late_always => format!("Was due {due} · late work still accepted"),
                None => format!("Was due {due}"),
            }
        }
        Window::Upcoming => match &m.open {
            Some(o) => format!("Opens {} · {}", o.text, rel(o)),
            None => "Opens later".to_owned(),
        },
        Window::Closed => match m.late_due.as_ref().or(m.due.as_ref()) {
            Some(end) => format!("Closed: the deadline passed {}", end.day),
            None => "Closed".to_owned(),
        },
        Window::NoDates => "Not open yet: no dates set".to_owned(),
    }
}

/// The student's own state on it.
pub fn mine_badge(a: &StudentAssignment) -> Badge {
    match &a.mine {
        None if matches!(a.window, Window::Upcoming | Window::NoDates) => {
            badge("", "–", "Not open yet")
        }
        None => badge("", "–", "Not submitted"),
        Some(m) => run_badge(m),
    }
}

/// A graded score: green with a check only at full marks on what's shown;
/// otherwise neutral (a low score isn't an error; red is for runs that failed).
fn graded(s: Shown, text: String) -> Badge {
    if s.total > 0.0 && s.score >= s.total {
        badge("b-pass", "✓", text)
    } else {
        badge("", "", text)
    }
}

fn run_badge(m: &Mine) -> Badge {
    match (m.status, m.shown) {
        (RunState::Queued | RunState::Grading, _) => badge("b-info", "●", "Grading"),
        (RunState::Error, _) => badge("b-fail", "✕", "Couldn’t be graded"),
        (RunState::Graded, Some(s)) => graded(s, s.said()),
        (RunState::Graded, None) => badge("", "", "Graded"),
    }
}

/// A run's state, for history rows (`9 / 10`, or `8 / 8 now · 10 points total`).
pub fn history_badge(status: Option<RunState>, shown: Option<Shown>) -> Badge {
    match (status, shown) {
        (None | Some(RunState::Queued), _) => badge("b-info", "●", "Queued"),
        (Some(RunState::Grading), _) => badge("b-info", "●", "Grading"),
        (Some(RunState::Error), _) => badge("b-fail", "✕", "Couldn’t be graded"),
        (Some(RunState::Graded), Some(s)) => graded(s, s.said()),
        (Some(RunState::Graded), None) => badge("", "", "Graded"),
    }
}

/// `8.1 KB`, `1.2 MB`.
pub fn size(bytes: u64) -> String {
    let b = bytes as f64;
    if b < 1024.0 {
        format!("{bytes} B")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.1} KB", b / 1024.0)
    } else {
        format!("{:.1} MB", b / (1024.0 * 1024.0))
    }
}

/// A piece of a note or warning: plain text, or a `` `code` `` span.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Code(&'a str),
}

/// Splits text at its backtick pairs. A backtick without a partner, and an
/// empty pair, stay literal; nothing else is markup.
pub fn code_spans(text: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let (mut plain, mut from) = (0, 0);
    while let Some(open) = text[from..].find('`').map(|i| from + i) {
        let Some(close) = text[open + 1..].find('`').map(|i| open + 1 + i) else {
            break;
        };
        from = close + 1;
        if close == open + 1 {
            continue;
        }
        if plain < open {
            pieces.push(Piece::Text(&text[plain..open]));
        }
        pieces.push(Piece::Code(&text[open + 1..close]));
        plain = from;
    }
    if plain < text.len() {
        pieces.push(Piece::Text(&text[plain..]));
    }
    pieces
}

/// A warning's parts: its lines, lines starting `- ` gathered into lists,
/// and its `help:` line. Nothing else is markup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WarningParts {
    pub blocks: Vec<Block>,
    pub help: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Text(String),
    List(Vec<String>),
}

pub fn warning_parts(text: &str) -> WarningParts {
    let (body, help) = match text
        .split_once("\n  help: ")
        .or_else(|| text.split_once("\nhelp: "))
    {
        Some((b, h)) => (b, Some(h.to_owned())),
        None => (text, None),
    };
    let mut blocks: Vec<Block> = Vec::new();
    for line in body.lines().filter(|l| !l.trim().is_empty()) {
        match (line.strip_prefix("- "), blocks.last_mut()) {
            (Some(item), Some(Block::List(items))) => items.push(item.to_owned()),
            (Some(item), _) => blocks.push(Block::List(vec![item.to_owned()])),
            (None, _) => blocks.push(Block::Text(line.to_owned())),
        }
    }
    WarningParts { blocks, help }
}

#[cfg(test)]
mod tests {
    use pedagog_core::api::DatesView;

    use super::*;

    const DAY: f64 = 86_400_000.0;

    fn at(ms: f64, day: &str, clock: &str) -> Option<Moment> {
        Some(Moment {
            ms,
            day: day.into(),
            text: format!("{day} · {clock}"),
            zone: String::new(),
        })
    }

    fn assignment(window: Window, mine: Option<Mine>) -> StudentAssignment {
        StudentAssignment {
            slug: "a".into(),
            name: "A".into(),
            dates: DatesView::default(),
            window,
            status: String::new(),
            accepting: true,
            mine,
            attempts: None,
        }
    }

    #[test]
    fn backtick_pairs_are_code_and_the_rest_is_text() {
        use Piece::{Code, Text};
        assert_eq!(
            code_spans("Your module `util` was ignored (`tests/util.py`)."),
            [
                Text("Your module "),
                Code("util"),
                Text(" was ignored ("),
                Code("tests/util.py"),
                Text(")."),
            ]
        );
        assert_eq!(code_spans("`a``b`"), [Code("a"), Code("b")], "adjacent");
        assert_eq!(code_spans("no code"), [Text("no code")]);
        assert_eq!(code_spans(""), [], "empty");
        assert_eq!(
            code_spans("a `b` and `c"),
            [Text("a "), Code("b"), Text(" and `c")],
            "an unmatched backtick stays"
        );
        assert_eq!(
            code_spans("x `` y"),
            [Text("x `` y")],
            "an empty pair stays"
        );
        assert_eq!(
            code_spans("<b>`<i>`</b>"),
            [Text("<b>"), Code("<i>"), Text("</b>")],
            "nothing else is markup"
        );
    }

    #[test]
    fn the_window_reads_as_the_design_writes_it() {
        let m = Moments {
            open: at(-DAY, "Mon, Oct 12", "9:00 AM"),
            due: at(3.0 * DAY, "Fri, Oct 23", "11:59 PM"),
            late_due: at(5.0 * DAY, "Sun, Oct 25", "11:59 PM"),
            late_always: false,
        };
        assert_eq!(
            when_line(Window::Open, &m, 0.0),
            "Due Fri, Oct 23 · 11:59 PM · in 3 days · late until Sun, Oct 25"
        );
        assert_eq!(
            when_line(Window::OpenLate, &m, 4.0 * DAY),
            "Was due Fri, Oct 23 · late until Sun, Oct 25 · 11:59 PM"
        );
        assert_eq!(
            when_line(Window::Closed, &m, 9.0 * DAY),
            "Closed: the deadline passed Sun, Oct 25"
        );
        let forever = Moments {
            late_due: None,
            late_always: true,
            ..m.clone()
        };
        assert_eq!(
            when_line(Window::Open, &forever, 0.0),
            "Due Fri, Oct 23 · 11:59 PM · in 3 days · late work accepted any time"
        );
        assert_eq!(
            when_line(Window::OpenLate, &forever, 400.0 * DAY),
            "Was due Fri, Oct 23 · late work still accepted"
        );
        let upcoming = Moments {
            open: at(6.0 * DAY, "Mon, Oct 26", "9:00 AM"),
            ..Default::default()
        };
        assert_eq!(
            when_line(Window::Upcoming, &upcoming, 0.0),
            "Opens Mon, Oct 26 · 9:00 AM · in 6 days"
        );
        assert_eq!(
            window_badge(Window::Upcoming, &upcoming).text,
            "Opens Mon, Oct 26"
        );
        assert_eq!(
            when_line(Window::Open, &Moments::default(), 0.0),
            "Open, no deadline"
        );
        assert_eq!(window_badge(Window::OpenLate, &m).class, "b-warn");
    }

    #[test]
    fn your_state_says_what_happened_to_the_one_that_counts() {
        let mine = |status, shown| {
            Some(Mine {
                submission: 1,
                status,
                shown,
                late: None,
                submissions: 1,
            })
        };
        assert_eq!(
            mine_badge(&assignment(Window::Open, None)).text,
            "Not submitted"
        );
        assert_eq!(
            mine_badge(&assignment(Window::Upcoming, None)).text,
            "Not open yet"
        );
        let graded = assignment(
            Window::Open,
            mine(
                RunState::Graded,
                Some(Shown {
                    score: 9.0,
                    total: 10.0,
                    points_total: None,
                }),
            ),
        );
        assert_eq!(mine_badge(&graded).text, "9 / 10", "nothing hidden");
        let some_hidden = assignment(
            Window::Open,
            mine(
                RunState::Graded,
                Some(Shown {
                    score: 8.0,
                    total: 8.0,
                    points_total: Some(10.0),
                }),
            ),
        );
        assert_eq!(
            mine_badge(&some_hidden).text,
            "8 / 8 now · 10 points total",
            "while some points are hidden"
        );
        assert_eq!(
            mine_badge(&assignment(Window::Open, mine(RunState::Queued, None))).text,
            "Grading"
        );
        assert_eq!(
            mine_badge(&assignment(Window::Open, mine(RunState::Error, None))).class,
            "b-fail"
        );
        let partial = history_badge(
            Some(RunState::Graded),
            Some(Shown {
                score: 7.5,
                total: 10.0,
                points_total: Some(12.0),
            }),
        );
        assert_eq!(
            (partial.text.as_str(), partial.class),
            ("7.5 / 10 now · 12 points total", ""),
            "neutral below full marks"
        );
        let full = history_badge(
            Some(RunState::Graded),
            Some(Shown {
                score: 3.0,
                total: 3.0,
                points_total: None,
            }),
        );
        assert_eq!((full.class, full.glyph), ("b-pass", "✓"));
        let none = history_badge(
            Some(RunState::Graded),
            Some(Shown {
                score: 0.0,
                total: 0.0,
                points_total: None,
            }),
        );
        assert_eq!(none.class, "", "nothing shown yet isn't full marks");
    }

    #[test]
    fn sizes_and_points_read_plainly() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(8_300), "8.1 KB");
        assert_eq!(size(10 << 20), "10.0 MB");
        assert_eq!(points(9.0), "9");
        assert_eq!(points(2.333), "2.33");
    }

    #[test]
    fn a_warnings_bullets_become_a_list_and_its_help_stays_apart() {
        let parts = warning_parts(
            "`web_preview` is on, so:\n- Downloads off (`file_downloads`): a file server\n- Uploads off: a form\n  help: leave it off",
        );
        assert_eq!(
            parts.blocks,
            [
                Block::Text("`web_preview` is on, so:".into()),
                Block::List(vec![
                    "Downloads off (`file_downloads`): a file server".into(),
                    "Uploads off: a form".into(),
                ]),
            ]
        );
        assert_eq!(parts.help.as_deref(), Some("leave it off"));
    }

    #[test]
    fn a_warning_without_bullets_or_help_is_its_text() {
        let one = "packages aren't installed yet: a - b";
        assert_eq!(
            warning_parts(one),
            WarningParts {
                blocks: vec![Block::Text(one.into())],
                help: None
            }
        );
        let flush = warning_parts("x\nhelp: y");
        assert_eq!(
            flush.help.as_deref(),
            Some("y"),
            "rustc's help at the margin"
        );
        assert_eq!(
            warning_parts("- a\nthen\n- b").blocks,
            [
                Block::List(vec!["a".into()]),
                Block::Text("then".into()),
                Block::List(vec!["b".into()]),
            ],
            "a list ends at a line that isn't one of it"
        );
    }
}
