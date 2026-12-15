//! The Results tab's logic, apart from its view: which rows show, in which
//! category and order, and what a search matches.

use pedagog_core::api::{ResultRow, RunState};

/// Where a row sits in the grouped view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// Needs a look:
    Failed,
    Outdated,
    Grading,
    /// Then:
    Graded,
    NotSubmitted,
}

impl Category {
    pub fn of(r: &ResultRow) -> Category {
        match (r.submission, r.status) {
            (None, _) => Category::NotSubmitted,
            _ if r.regrading => Category::Grading,
            (_, Some(RunState::Queued | RunState::Grading) | None) => Category::Grading,
            _ if r.outdated => Category::Outdated,
            (_, Some(RunState::Error)) => Category::Failed,
            (_, Some(RunState::Graded)) => Category::Graded,
        }
    }

    pub fn needs_a_look(self) -> bool {
        matches!(
            self,
            Category::Failed | Category::Outdated | Category::Grading
        )
    }
}

/// The name shown and sorted by: the email when the account has no name.
pub fn display_name(r: &ResultRow) -> &str {
    if r.name.trim().is_empty() {
        &r.email
    } else {
        &r.name
    }
}

/// What to sort by; each has a natural direction (`reverse` flips it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Name,
    Email,
    /// The chosen stage's score, highest first.
    Score,
    /// Newest first.
    Counted,
    /// Latest first.
    Lateness,
    /// Needs a look first.
    Status,
}

impl SortBy {
    pub const ALL: [SortBy; 6] = [
        SortBy::Name,
        SortBy::Email,
        SortBy::Score,
        SortBy::Counted,
        SortBy::Lateness,
        SortBy::Status,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortBy::Name => "Name",
            SortBy::Email => "Email",
            SortBy::Score => "Score",
            SortBy::Counted => "Counted time",
            SortBy::Lateness => "Lateness",
            SortBy::Status => "Status",
        }
    }

    /// The order, as words: `(natural, reversed)`.
    pub fn orders(self) -> (&'static str, &'static str) {
        match self {
            SortBy::Name | SortBy::Email => ("A to Z", "Z to A"),
            SortBy::Score => ("highest first", "lowest first"),
            SortBy::Counted => ("newest first", "oldest first"),
            SortBy::Lateness => ("latest first", "least late first"),
            SortBy::Status => ("needs a look first", "graded first"),
        }
    }
}

/// Everything the toolbar sets.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub search: String,
    pub sort: SortBy,
    pub reverse: bool,
    /// Which stage's score the bars, sort and chart use (0..4; 3 is everything).
    pub stage: usize,
    pub only_late: bool,
    pub only_activated: bool,
    pub only_sent: bool,
}

impl Default for View {
    fn default() -> Self {
        View {
            search: String::new(),
            sort: SortBy::Name,
            reverse: false,
            stage: 3,
            only_late: false,
            only_activated: false,
            only_sent: false,
        }
    }
}

/// The chosen stage's score, when the row has one to show.
pub fn score(r: &ResultRow, stage: usize) -> Option<(f64, f64)> {
    if Category::of(r) != Category::Graded && Category::of(r) != Category::Outdated {
        return None;
    }
    r.stages
        .as_ref()
        .and_then(|s| s.get(stage))
        .map(|s| (s.score, s.total))
}

/// Whether two words are one edit apart (a letter added, dropped, changed,
/// or two neighbours swapped).
fn one_off(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len() == b.len() {
        let diff: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
        return match diff.as_slice() {
            [_] => true,
            [i, j] => *j == i + 1 && a[*i] == b[*j] && a[*j] == b[*i],
            _ => false,
        };
    }
    let (short, long) = if a.len() < b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    if long.len() - short.len() != 1 {
        return false;
    }
    let mut skipped = false;
    let (mut i, mut j) = (0, 0);
    while i < short.len() && j < long.len() {
        if short[i] == long[j] {
            i += 1;
            j += 1;
        } else if skipped {
            return false;
        } else {
            skipped = true;
            j += 1;
        }
    }
    true
}

/// Every word typed matches some word of the name or email, in any order:
/// as part of it, or from four letters on, with one typo.
pub fn matches(r: &ResultRow, search: &str) -> bool {
    fuzzy(&format!("{} {}", r.name, r.email), search)
}

/// [`matches`] over any text.
pub fn fuzzy(text: &str, search: &str) -> bool {
    let words = |s: &str| -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let typed = words(search);
    let have = words(text);
    typed.iter().all(|t| {
        have.iter().any(|w| {
            w.contains(t.as_str())
                || (t.chars().count() >= 4
                    && (one_off(t, w)
                        || one_off(t, &w.chars().take(t.chars().count()).collect::<String>())))
        })
    })
}

fn passes(r: &ResultRow, v: &View) -> bool {
    (!v.only_late || r.late_minutes.is_some_and(|m| m > 0))
        && (!v.only_activated || r.activated_by.is_some())
        && (!v.only_sent || r.submitted_by.is_some())
        && matches(r, &v.search)
}

/// Rows with no value for a sort stay last, whichever way it goes.
fn key(r: &ResultRow, v: &View) -> Option<(i64, String)> {
    let sign = if v.reverse { -1 } else { 1 };
    match v.sort {
        SortBy::Name | SortBy::Email => None,
        SortBy::Score => {
            score(r, v.stage).map(|(s, _)| (sign * -((s * 1000.0) as i64), String::new()))
        }
        SortBy::Counted => r.counted_at.clone().map(|c| (0, c)),
        SortBy::Lateness => r
            .late_minutes
            .filter(|m| *m > 0)
            .map(|m| (sign * -m, String::new())),
        SortBy::Status => r
            .submission
            .map(|_| (sign * Category::of(r) as i64, String::new())),
    }
}

/// The rows that pass the search and filters, in the chosen order.
pub fn arrange<'a>(rows: &'a [ResultRow], v: &View) -> Vec<&'a ResultRow> {
    let mut out: Vec<&ResultRow> = rows.iter().filter(|r| passes(r, v)).collect();
    // Family, then given name (one rule, from core).
    let name = |r: &ResultRow| {
        pedagog_core::names::sort_key(r.given.as_deref(), r.family.as_deref(), &r.email)
    };
    out.sort_by(|a, b| match v.sort {
        SortBy::Name => {
            let o = name(a).cmp(&name(b));
            if v.reverse { o.reverse() } else { o }
        }
        SortBy::Email => {
            let o = a.email.cmp(&b.email);
            if v.reverse { o.reverse() } else { o }
        }
        SortBy::Counted => match (key(a, v), key(b, v)) {
            (Some(x), Some(y)) => {
                let o = y.1.cmp(&x.1);
                (if v.reverse { o.reverse() } else { o }).then_with(|| name(a).cmp(&name(b)))
            }
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => name(a).cmp(&name(b)),
        },
        _ => match (key(a, v), key(b, v)) {
            (Some(x), Some(y)) => x.0.cmp(&y.0).then_with(|| name(a).cmp(&name(b))),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => name(a).cmp(&name(b)),
        },
    });
    out
}

/// Ten bins of the chosen stage's scores, for the chart (graded rows only).
pub fn spread(rows: &[&ResultRow], stage: usize) -> [usize; 10] {
    let mut bins = [0; 10];
    for (s, t) in rows.iter().filter_map(|r| score(r, stage)) {
        if t > 0.0 {
            let i = ((s / t) * 10.0).floor().clamp(0.0, 9.0) as usize;
            bins[i] += 1;
        }
    }
    bins
}

#[cfg(test)]
pub(crate) mod tests {
    use pedagog_core::api::StageScore;
    use pedagog_core::view::Stage;

    use super::*;

    pub(crate) fn row(name: &str, email: &str) -> ResultRow {
        let (given, family) = pedagog_core::names::split(name);
        ResultRow {
            user: 1,
            email: email.into(),
            name: name.into(),
            given,
            family,
            own_policy: false,
            role: Some("student".into()),
            dropped: false,
            submission: Some(1),
            counted_at: Some("2026-10-20T10:00:00Z".into()),
            arrived_at: None,
            submitted_by: None,
            activated_by: None,
            late: None,
            late_minutes: Some(0),
            status: Some(RunState::Graded),
            regrading: false,
            error_kind: None,
            build: Some(14),
            outdated: false,
            stages: Some(
                [10.0, 20.0, 30.0, 40.0]
                    .iter()
                    .zip(Stage::ALL)
                    .map(|(s, stage)| StageScore {
                        stage,
                        score: *s,
                        total: 60.0,
                        passed: 1,
                        tests: 2,
                        student_sees: false,
                    })
                    .collect(),
            ),
        }
    }

    #[test]
    fn search_is_forgiving() {
        let r = row("Acosta, Farah", "f.acosta@ufl.edu");
        for typed in [
            "acosta farah",
            "farah acosta",
            "acsota",
            "acosat",
            "FARAH",
            "f.acosta",
            "",
        ] {
            assert!(matches(&r, typed), "{typed}");
        }
        for typed in ["bob", "aco zed", "xyz"] {
            assert!(!matches(&r, typed), "{typed}");
        }
        assert!(matches(
            &row("Kowalski, Linh", "l.kowalski@ufl.edu"),
            "kowalsky linh"
        ));
    }

    #[test]
    fn a_nameless_account_goes_by_its_email() {
        assert_eq!(display_name(&row("Acosta, Farah", "f@x")), "Acosta, Farah");
        assert_eq!(display_name(&row(" ", "f@x")), "f@x");
    }

    #[test]
    fn rows_fall_into_categories() {
        let graded = row("A", "a@x");
        assert_eq!(Category::of(&graded), Category::Graded);
        let mut r = row("B", "b@x");
        r.outdated = true;
        assert_eq!(Category::of(&r), Category::Outdated);
        r.regrading = true;
        r.status = Some(RunState::Queued);
        assert_eq!(Category::of(&r), Category::Grading);
        let mut f = row("C", "c@x");
        f.status = Some(RunState::Error);
        assert_eq!(Category::of(&f), Category::Failed);
        assert!(Category::of(&f).needs_a_look());
        f.submission = None;
        assert_eq!(Category::of(&f), Category::NotSubmitted);
        assert_eq!(score(&r, 3), None, "no score while regrading");
    }

    #[test]
    fn sorting_filters_and_the_spread() {
        let mut a = row("Ann", "ann@x");
        a.stages.as_mut().unwrap()[3].score = 50.0;
        a.late_minutes = Some(90);
        let mut b = row("Ben", "ben@x");
        b.stages.as_mut().unwrap()[3].score = 20.0;
        b.activated_by = Some("ta@x".into());
        let mut c = row("Cy", "cy@x");
        c.submission = None;
        c.stages = None;
        let rows = [c.clone(), b.clone(), a.clone()];
        let names = |v: &View| {
            arrange(&rows, v)
                .iter()
                .map(|r| r.name.clone())
                .collect::<Vec<_>>()
        };
        let mut v = View::default();
        assert_eq!(names(&v), ["Ann", "Ben", "Cy"]);
        v.sort = SortBy::Score;
        assert_eq!(
            names(&v),
            ["Ann", "Ben", "Cy"],
            "highest first, no score last"
        );
        v.reverse = true;
        assert_eq!(names(&v), ["Ben", "Ann", "Cy"], "still last when reversed");
        v.sort = SortBy::Lateness;
        assert_eq!(names(&v)[0], "Ann");
        v = View {
            only_late: true,
            ..View::default()
        };
        assert_eq!(names(&v), ["Ann"]);
        v = View {
            only_activated: true,
            ..View::default()
        };
        assert_eq!(names(&v), ["Ben"]);
        let all: Vec<&ResultRow> = rows.iter().collect();
        let bins = spread(&all, 3);
        assert_eq!(bins.iter().sum::<usize>(), 2);
        assert_eq!(bins[8], 1, "50/60 is in the ninth bin");
    }
}
