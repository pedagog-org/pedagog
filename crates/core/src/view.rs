//! What each audience sees of a run's results, given each test's resolved
//! visibility: the cumulative score columns staff see (and which one a
//! student sees now), and the student's own filtered view.

use serde::{Deserialize, Serialize};

use crate::results::{Results, RubricItem, Status, Step, TestResult, TestVisibility, Visibility};

/// The stages results show in, each including the ones before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    /// Tests whose score is visible.
    Visible,
    /// … and those shown after the deadline.
    AfterDeadline,
    /// … and those shown on release (everything but hidden).
    AfterRelease,
    /// Every test.
    Hidden,
}

impl Stage {
    pub const ALL: [Stage; 4] = [
        Stage::Visible,
        Stage::AfterDeadline,
        Stage::AfterRelease,
        Stage::Hidden,
    ];

    /// The first stage a test whose score has this visibility counts in.
    fn of(v: Visibility) -> Stage {
        match v {
            Visibility::Visible => Stage::Visible,
            Visibility::AfterEnd => Stage::AfterDeadline,
            Visibility::AfterPublish => Stage::AfterRelease,
            Visibility::Hidden => Stage::Hidden,
        }
    }

    /// The stage a student sees: release shows everything but hidden.
    pub fn now(ended: bool, released: bool) -> Stage {
        if released {
            Stage::AfterRelease
        } else if ended {
            Stage::AfterDeadline
        } else {
            Stage::Visible
        }
    }
}

/// Score and passed tests over the tests counted at one stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Tally {
    pub score: f64,
    pub total: f64,
    pub passed: usize,
    pub tests: usize,
}

/// One tally per stage, cumulative.
pub fn tallies(results: &Results, visibility: &[TestVisibility]) -> Vec<(Stage, Tally)> {
    Stage::ALL
        .iter()
        .map(|&stage| {
            let mut t = Tally::default();
            for (test, v) in results.tests.iter().zip(visibility) {
                if Stage::of(v.score) <= stage {
                    t.score += test.score;
                    t.total += test.max;
                    t.tests += 1;
                    t.passed += usize::from(test.status == Status::Pass);
                }
            }
            (stage, t)
        })
        .collect()
}

/// A test as a student sees it: parts they may not see yet are left out.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShownTest {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<String>,
    pub status: Status,
    pub score: f64,
    pub max: f64,
    /// A test that's only extra credit: the points it could add.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_credit: Option<f64>,
    /// Each item's steps, when feedback is shown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feedback: Option<Vec<ShownItem>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdout: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `error` is the helper's sanitized report (a summary, a blank line, then
    /// the call chain), not the framework's raw one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub error_sanitized: bool,
    /// What a student can't see of it now beyond its score: its details
    /// (feedback, output and error all), and maybe its name too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withheld: Option<Withheld>,
}

/// A test whose score a student sees but not its details: a score-only test
/// (its name hidden too) or one with its details hidden.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum Withheld {
    ScoreOnly,
    /// `until`: when they all show, if that's one time.
    Details {
        until: Option<Until>,
    },
}

impl Withheld {
    /// "score only", "details after the deadline", "details hidden".
    pub fn said(self) -> &'static str {
        match self {
            Withheld::ScoreOnly => "score only",
            Withheld::Details {
                until: Some(Until::Deadline),
            } => "details after the deadline",
            Withheld::Details {
                until: Some(Until::Release),
            } => "details when results are released",
            Withheld::Details { .. } => "details hidden",
        }
    }

    /// What `v` withholds of a test whose score shows (`shown` decides one
    /// visibility now): nothing unless every detail is hidden.
    fn of(v: &TestVisibility, shown: &dyn Fn(Visibility) -> bool) -> Option<Withheld> {
        let details = [v.feedback, v.stdout, v.error];
        if details.iter().any(|d| shown(*d)) {
            return None;
        }
        if !shown(v.name) {
            return Some(Withheld::ScoreOnly);
        }
        let until =
            Until::of(v.feedback).filter(|u| details.iter().all(|d| Until::of(*d) == Some(*u)));
        Some(Withheld::Details {
            until: until.filter(|u| *u != Until::Never),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ShownItem {
    pub name: String,
    pub score: f64,
    pub max: f64,
    /// Adds to the score without being owed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub extra_credit: bool,
    pub steps: Vec<Step>,
    /// Version 1 helpers' text feedback.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Its parts, as far as the student may see them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<ShownItem>,
}

/// What a student sees of a run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StudentView {
    pub tests: Vec<ShownTest>,
    /// Over the tests shown.
    pub score: f64,
    pub total: f64,
    /// When the tests and parts worth points that aren't shown will be: "the
    /// deadline", "release", or nothing for those never shown.
    pub hidden_until: Vec<String>,
    pub hidden_never: bool,
    /// Those tests and parts, counted, one group per timing (deadline,
    /// release, never). Ones worth nothing aren't mentioned at all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<HiddenGroup>,
    /// While some points are hidden: the total with them (`total` is the
    /// shown tests').
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points_total: Option<f64>,
}

/// Points as said: `2`, `2.5`, `0.67`.
pub fn points(n: f64) -> String {
    let n = (n * 100.0).round() / 100.0;
    if n.fract() == 0.0 {
        format!("{n:.0}")
    } else {
        format!("{n}")
    }
}

/// A student's score: "10 / 10", or while some points are hidden, "8 / 8 now
/// · 10 points total".
pub fn score_said(score: f64, total: f64, points_total: Option<f64>) -> String {
    format!(
        "{}{}",
        score_now(score, total, points_total.is_some()),
        total_said(points_total)
    )
}

/// A score that changed, as [`score_said`] says each side, the real total
/// once at the end: "1 / 2 now -> 2 / 2 now · 10 points total", or
/// "9 / 10 -> 10 / 10".
pub fn score_change_said(was: (f64, f64, Option<f64>), now: (f64, f64, Option<f64>)) -> String {
    format!(
        "{} -> {}{}",
        score_now(was.0, was.1, was.2.is_some()),
        score_now(now.0, now.1, now.2.is_some()),
        total_said(now.2)
    )
}

/// "8 / 8", with " now" while some points are hidden.
fn score_now(score: f64, total: f64, hidden: bool) -> String {
    format!(
        "{} / {}{}",
        points(score),
        points(total),
        if hidden { " now" } else { "" }
    )
}

/// " · 10 points total" while some points are hidden.
fn total_said(points_total: Option<f64>) -> String {
    match points_total {
        Some(all) => {
            let one = (all - 1.0).abs() < f64::EPSILON;
            format!(
                " · {} point{} total",
                points(all),
                if one { "" } else { "s" }
            )
        }
        None => String::new(),
    }
}

/// When hidden tests' results will show.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Until {
    Deadline,
    Release,
    Never,
}

impl Until {
    /// Why a score isn't shown now, as when it will be (`None`: it is).
    fn of(v: Visibility) -> Option<Until> {
        match v {
            Visibility::Visible => None,
            Visibility::AfterEnd => Some(Until::Deadline),
            Visibility::AfterPublish => Some(Until::Release),
            Visibility::Hidden => Some(Until::Never),
        }
    }
}

/// Hidden tests (and hidden parts of tests that show) with one timing: those
/// whose name the student sees, each by name, and the rest counted, with the
/// points they're worth.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HiddenGroup {
    pub until: Until,
    /// Tests counted without their names.
    pub tests: usize,
    #[serde(default)]
    pub parts: usize,
    pub points: f64,
    /// Extra credit they could add, apart from `points`.
    #[serde(default)]
    pub extra_credit: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named: Vec<NamedHidden>,
}

/// A hidden test whose name the student sees.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NamedHidden {
    pub name: String,
    pub points: f64,
    #[serde(default)]
    pub extra_credit: f64,
}

/// " · 6 points, plus up to 2 extra credit".
fn worth_said(pts_worth: f64, extra_credit: f64) -> String {
    let n = points;
    let points = pts_worth;
    let pts = || {
        let one = (points - 1.0).abs() < f64::EPSILON;
        format!("{} point{}", n(points), if one { "" } else { "s" })
    };
    match (points > 0.0, extra_credit > 0.0) {
        (true, false) => format!(" · {}", pts()),
        (true, true) => format!(" · {}, plus up to {} extra credit", pts(), n(extra_credit)),
        (false, true) => format!(" · up to {} extra credit", n(extra_credit)),
        (false, false) => String::new(),
    }
}

impl HiddenGroup {
    /// One line per named test ("handles empty list · 2 points · results when
    /// released"), then the rest counted ("2 hidden tests and 1 hidden part ·
    /// 6 points, plus up to 2 extra credit · results when released").
    pub fn lines(&self) -> Vec<String> {
        let when = match self.until {
            Until::Deadline => " · results after the deadline",
            Until::Release => " · results when released",
            Until::Never => " · results not shown",
        };
        let mut lines: Vec<String> = self
            .named
            .iter()
            .map(|t| format!("{}{}{when}", t.name, worth_said(t.points, t.extra_credit)))
            .collect();
        let count =
            |n: usize, what: &str| format!("{n} hidden {what}{}", if n == 1 { "" } else { "s" });
        let counted = match (self.tests, self.parts) {
            (0, 0) => None,
            (t, 0) => Some(count(t, "test")),
            (0, p) => Some(count(p, "part")),
            (t, p) => Some(format!("{} and {}", count(t, "test"), count(p, "part"))),
        };
        lines.extend(
            counted.map(|c| format!("{c}{}{when}", worth_said(self.points, self.extra_credit))),
        );
        lines
    }
}

/// A test or part whose score a student can't see now: when it will show,
/// what it's worth (counted points, and extra credit apart), and a test's
/// name when the student sees it.
#[derive(Clone)]
struct Held {
    until: Until,
    test: bool,
    name: Option<String>,
    points: f64,
    extra_credit: f64,
}

/// What one level of items comes to for a student: what they may see, and
/// the points of parts whose score they may not (left out of their totals),
/// with when those will show.
#[derive(Default)]
struct Shown {
    items: Vec<ShownItem>,
    hidden_score: f64,
    hidden_max: f64,
    hidden: Vec<Held>,
}

/// The extra credit an item could add beyond what it counts in the max, its
/// parts' included.
fn uncounted(i: &RubricItem) -> f64 {
    if i.extra_credit == crate::results::ExtraCredit::None {
        i.parts.iter().map(uncounted).sum()
    } else {
        i.max - i.counted_max()
    }
}

/// What a test whose score is hidden is worth: counted points, and extra
/// credit apart.
fn worth(t: &TestResult) -> (f64, f64) {
    match t.extra_credit_worth() {
        Some(w) => (0.0, w),
        None => (t.max, t.items.iter().map(uncounted).sum()),
    }
}

/// The groups `held` come to, by timing; what's worth nothing is left out.
fn groups(held: Vec<Held>) -> Vec<HiddenGroup> {
    let mut out: Vec<HiddenGroup> = Vec::new();
    for h in held
        .into_iter()
        .filter(|h| h.points > 0.0 || h.extra_credit > 0.0)
    {
        if !out.iter().any(|g| g.until == h.until) {
            out.push(HiddenGroup {
                until: h.until,
                tests: 0,
                parts: 0,
                points: 0.0,
                extra_credit: 0.0,
                named: Vec::new(),
            });
        }
        let Some(g) = out.iter_mut().find(|g| g.until == h.until) else {
            continue;
        };
        match (h.test, h.name) {
            (true, Some(name)) => g.named.push(NamedHidden {
                name,
                points: h.points,
                extra_credit: h.extra_credit,
            }),
            (test, _) => {
                if test {
                    g.tests += 1;
                } else {
                    g.parts += 1;
                }
                g.points += h.points;
                g.extra_credit += h.extra_credit;
            }
        }
    }
    out.sort_by_key(|g| g.until);
    out
}

/// `items` as a student sees them: a part's score shows only where its own
/// visibility (and every level above) allows; its steps and parts only where
/// its feedback does too. `shown` decides one visibility now.
fn shown_items(items: &[RubricItem], feedback: bool, shown: &dyn Fn(Visibility) -> bool) -> Shown {
    let mut out = Shown::default();
    for i in items {
        if let Some(v) = i.visibility.and_then(|v| v.score)
            && !shown(v)
        {
            out.hidden_score += i.score;
            out.hidden_max += i.counted_max();
            out.hidden.extend(Until::of(v).map(|until| Held {
                until,
                test: false,
                name: None,
                points: i.counted_max(),
                extra_credit: uncounted(i),
            }));
            continue;
        }
        let own_feedback = feedback && i.visibility.and_then(|v| v.feedback).is_none_or(shown);
        let below = shown_items(&i.parts, own_feedback, shown);
        out.hidden.extend(below.hidden);
        out.items.push(ShownItem {
            name: i.name.clone(),
            score: i.score - below.hidden_score,
            max: i.max - below.hidden_max,
            extra_credit: i.extra_credit != crate::results::ExtraCredit::None,
            steps: if own_feedback {
                i.steps.clone()
            } else {
                Vec::new()
            },
            text: if own_feedback {
                i.feedback.clone()
            } else {
                String::new()
            },
            parts: if own_feedback {
                below.items
            } else {
                Vec::new()
            },
        });
        out.hidden_score += below.hidden_score;
        out.hidden_max += below.hidden_max;
    }
    out
}

fn feedback_of(t: &TestResult, shown: &dyn Fn(Visibility) -> bool) -> Shown {
    let mut out = shown_items(&t.items, true, shown);
    if t.items.is_empty() && !t.feedback.is_empty() {
        // A version 1 single-item test: its feedback text at the test level.
        out.items.push(ShownItem {
            name: t.name.clone(),
            score: t.score,
            max: t.max,
            extra_credit: t.extra_credit_worth().is_some(),
            steps: Vec::new(),
            text: t.feedback.clone(),
            parts: Vec::new(),
        });
    }
    out
}

/// What a test whose name is hidden is called: "Test 4", or "Unnamed test".
fn unnamed(t: &TestResult) -> String {
    match &t.number {
        Some(n) => format!("Test {n}"),
        None => "Unnamed test".to_owned(),
    }
}

/// A student's view: tests whose score they see now, each with the parts
/// they see; the rest summed up as when they'll show.
pub fn student_view(
    results: &Results,
    visibility: &[TestVisibility],
    ended: bool,
    released: bool,
) -> StudentView {
    let shown = |v: Visibility| v.shown(ended, released);
    let mut view = StudentView {
        tests: Vec::new(),
        score: 0.0,
        total: 0.0,
        hidden_until: Vec::new(),
        hidden_never: false,
        hidden: Vec::new(),
        points_total: None,
    };
    let mut held = Vec::new();
    for (t, v) in results.tests.iter().zip(visibility) {
        let named = shown(v.name);
        if !shown(v.score) {
            let (points, extra_credit) = worth(t);
            held.extend(Until::of(v.score).map(|until| Held {
                until,
                test: true,
                name: named.then(|| t.name.clone()),
                points,
                extra_credit,
            }));
            continue;
        }
        let mut parts = feedback_of(t, &shown);
        held.append(&mut parts.hidden);
        let label = if named { t.name.clone() } else { unnamed(t) };
        if !named {
            // A one-item test's item is usually called what the test is.
            for item in parts.items.iter_mut().filter(|i| i.name == t.name) {
                item.name.clone_from(&label);
            }
        }
        let (score, max) = (t.score - parts.hidden_score, t.max - parts.hidden_max);
        view.score += score;
        view.total += max;
        view.tests.push(ShownTest {
            name: label,
            number: t.number.clone(),
            status: t.status,
            score,
            max,
            extra_credit: t.extra_credit_worth(),
            feedback: shown(v.feedback).then_some(parts.items),
            stdout: (shown(v.stdout) && !t.stdout.is_empty()).then(|| t.stdout.clone()),
            error: (shown(v.error) && !t.error_for_students().is_empty())
                .then(|| t.error_for_students().to_owned()),
            error_sanitized: !t.error_sanitized.is_empty(),
            withheld: Withheld::of(v, &shown),
        });
    }
    view.hidden = groups(held);
    let hidden_points: f64 = view
        .hidden
        .iter()
        .map(|g| g.points + g.named.iter().map(|t| t.points).sum::<f64>())
        .sum();
    view.points_total = (hidden_points > 0.0).then_some(view.total + hidden_points);
    for g in &view.hidden {
        match g.until {
            Until::Deadline => view.hidden_until.push("the deadline".to_owned()),
            Until::Release => view.hidden_until.push("release".to_owned()),
            Until::Never => view.hidden_never = true,
        }
    }
    view
}

/// Whether a student sees every score these results grade them on now: each
/// test's `score` visibility, as tightened by its rubric items and parts
/// (`after_end` once their end has passed or on release, `after_publish` on
/// release, `hidden` never). Tests and parts worth no points don't count.
pub fn every_score_shown(results: &Results, ended: bool, released: bool) -> bool {
    let view = student_view(results, &results.visibilities(), ended, released);
    view.hidden_until.is_empty() && !view.hidden_never
}

/// Whether a student may be told which of their submissions counts under
/// `highest`: once results are released, or before that once every score is
/// shown ([`every_score_shown`] of `results`, the build's; `None`: unknown,
/// so not).
pub fn which_counts_said(results: Option<&Results>, ended: bool, released: bool) -> bool {
    released || results.is_some_and(|r| every_score_shown(r, ended, released))
}

/// What a student's submissions list says about the tests behind its scores
/// (from the current build's results): tests whose details or name and
/// details are hidden, and what's worth points that isn't included yet.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ScoresNote {
    pub details_hidden: usize,
    pub score_only: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden: Vec<HiddenGroup>,
}

fn n(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl ScoresNote {
    pub fn of(results: &Results, ended: bool, released: bool) -> ScoresNote {
        let view = student_view(results, &results.visibilities(), ended, released);
        let kinds = |k: fn(&Withheld) -> bool| {
            view.tests
                .iter()
                .filter(|t| t.withheld.as_ref().is_some_and(k))
                .count()
        };
        ScoresNote {
            details_hidden: kinds(|w| matches!(w, Withheld::Details { .. })),
            score_only: kinds(|w| *w == Withheld::ScoreOnly),
            hidden: view.hidden,
        }
    }

    /// [`ScoresNote::kinds`], then [`ScoresNote::hidden_lines`].
    pub fn lines(&self) -> Vec<String> {
        self.kinds()
            .into_iter()
            .chain(self.hidden_lines())
            .collect()
    }

    /// "Scores include 2 tests with hidden details and 1 score-only test."
    pub fn kinds(&self) -> Option<String> {
        let kinds: Vec<String> = [
            (self.details_hidden > 0).then(|| {
                n(
                    self.details_hidden,
                    "test with hidden details",
                    "tests with hidden details",
                )
            }),
            (self.score_only > 0)
                .then(|| n(self.score_only, "score-only test", "score-only tests")),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!kinds.is_empty()).then(|| format!("Scores include {}.", kinds.join(" and ")))
    }

    /// A line per timing: "2 hidden tests (5 points) aren't included:
    /// results when released."
    pub fn hidden_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        for g in &self.hidden {
            let tests = g.tests + g.named.len();
            let points = g.points + g.named.iter().map(|t| t.points).sum::<f64>();
            let extra = g.extra_credit + g.named.iter().map(|t| t.extra_credit).sum::<f64>();
            let what = match (tests, g.parts) {
                (t, 0) => n(t, "hidden test", "hidden tests"),
                (0, p) => n(p, "hidden part", "hidden parts"),
                (t, p) => format!(
                    "{} and {}",
                    n(t, "hidden test", "hidden tests"),
                    n(p, "hidden part", "hidden parts")
                ),
            };
            let worth = worth_said(points, extra);
            let verb = if tests + g.parts == 1 {
                "isn't"
            } else {
                "aren't"
            };
            let when = match g.until {
                Until::Deadline => "results after the deadline",
                Until::Release => "results when released",
                Until::Never => "results not shown",
            };
            lines.push(format!(
                "{what} ({}) {verb} included: {when}.",
                worth.trim_start_matches(" · ")
            ));
        }
        lines
    }
}

/// A test with every part shown, its error as the framework reported it
/// (staff, and the reference solution's results).
pub fn full_test(t: &TestResult) -> ShownTest {
    ShownTest {
        name: t.name.clone(),
        number: t.number.clone(),
        status: t.status,
        score: t.score,
        max: t.max,
        extra_credit: t.extra_credit_worth(),
        feedback: Some(feedback_of(t, &|_| true).items),
        stdout: (!t.stdout.is_empty()).then(|| t.stdout.clone()),
        error: (!t.error.is_empty()).then(|| t.error.clone()),
        error_sanitized: false,
        withheld: None,
    }
}

/// A validation's tests: each with what the reference solution was declared
/// to do and whether it did.
pub fn reference_tests(results: &Results) -> Vec<crate::api::ReferenceTest> {
    let mismatched: std::collections::HashSet<String> = results
        .solution_mismatches()
        .into_iter()
        .map(|m| m.id)
        .collect();
    results
        .tests
        .iter()
        .map(|t| crate::api::ReferenceTest {
            test: full_test(t),
            expected: t.solution_expect.unwrap_or(crate::results::Expect::Pass),
            as_expected: !mismatched.contains(t.key()),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format_3() -> Results {
        serde_yaml::from_str(include_str!("../testdata/pedagog-pytest-3-results.json")).unwrap()
    }

    #[test]
    fn hidden_parts_leave_the_totals_and_hidden_feedback_its_details() {
        let r = format_3();
        // Before the deadline, before release: each Bases' row space (score
        // after_publish) is hidden; column space shows its score, not its details.
        let early = student_view(&r, &r.visibilities(), false, false);
        let a2 = &early.tests[0].feedback.as_ref().unwrap()[0];
        assert_eq!(
            a2.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
            ["Column space", "Bonus: rank theorem"],
            "row space hidden until release"
        );
        let col = &a2.parts[0];
        assert!(
            col.steps.is_empty() && col.parts.is_empty(),
            "details after the deadline"
        );
        assert!(
            (col.score - 4.0 / 3.0).abs() < 1e-9,
            "its score still shows"
        );
        // Totals cover only what's shown: 8.5 minus both row spaces (2/3 and 2).
        assert!(
            (early.total - (8.5 - 2.0 / 3.0 - 2.0)).abs() < 1e-9,
            "{}",
            early.total
        );
        assert_eq!(early.hidden_until, ["release"]);

        let after = student_view(&r, &r.visibilities(), true, true);
        assert!((after.total - 8.5).abs() < 1e-9);
        let a4 = &after.tests[0].feedback.as_ref().unwrap()[1];
        let each = &a4.parts[0].parts[1].parts[1];
        assert_eq!(each.steps.len(), 3, "the details once the deadline passed");
        assert!(after.hidden_until.is_empty());
    }

    #[test]
    fn reference_tests_say_which_went_as_declared() {
        let r: Results = serde_json::from_value(serde_json::json!({
            "summary": {"score": 2.0, "total": 4.0},
            "tests": [
                {"node": "a", "name": "append", "status": "pass", "score": 2.0, "max": 2.0, "visibility": {"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible"}},
                {"node": "b", "name": "pop", "status": "fail", "score": 0.0, "max": 2.0,
                 "error": "Traceback ...\nValueError: empty", "visibility": {"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible"}},
                {"node": "c", "name": "reverse", "status": "fail", "score": 0.0, "max": 0.0,
                 "solution-expect": "fail", "visibility": {"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible"}}
            ]
        }))
        .unwrap();
        let tests = reference_tests(&r);
        let got: Vec<(&str, bool)> = tests
            .iter()
            .map(|t| (t.test.name.as_str(), t.as_expected))
            .collect();
        assert_eq!(got, [("append", true), ("pop", false), ("reverse", true)]);
        assert_eq!(tests[2].expected, crate::results::Expect::Fail);
        assert_eq!(
            tests[1].test.error.as_deref(),
            Some("Traceback ...\nValueError: empty"),
            "the raw error, for staff"
        );
    }

    fn results() -> Results {
        serde_json::from_value(serde_json::json!({
            "summary": {"score": 8.0, "total": 11.0},
            "tests": [
                {"node": "a", "name": "push_pop", "status": "pass", "score": 2.0, "max": 2.0,
                 "stdout": "pushed 3\n", "error": "",
                 "items": [{"id": "p", "name": "push", "score": 2.0, "max": 2.0, "clamp": [0.0, 2.0],
                            "steps": [{"result": "pass", "points": 2.0, "worth": 2.0, "reason": "pushes"}]}],
                 "visibility": {"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible"}},
                {"node": "b", "name": "resize", "status": "pass", "score": 3.0, "max": 3.0,
                 "visibility": {"score": "visible", "feedback": "after_publish", "stdout": "visible", "error": "visible"}},
                {"node": "c", "name": "stress", "status": "fail", "score": 2.0, "max": 3.0,
                 "error": "assert 2 == 3",
                 "visibility": {"score": "after_publish", "feedback": "visible", "stdout": "visible", "error": "visible"}},
                {"node": "d", "name": "edge", "status": "fail", "score": 1.0, "max": 3.0,
                 "visibility": {"score": "hidden", "feedback": "hidden", "stdout": "hidden", "error": "hidden"}},
                {"node": "e", "name": "late", "status": "pass", "score": 0.0, "max": 0.0,
                 "visibility": {"score": "after_end", "feedback": "visible", "stdout": "visible", "error": "visible"}}
            ]
        }))
        .unwrap()
    }

    fn vis(r: &Results) -> Vec<TestVisibility> {
        r.tests.iter().map(|t| t.visibility).collect()
    }

    #[test]
    fn every_score_is_shown_once_its_visibility_allows() {
        let with = |score: &str| {
            let mut r = results();
            r.tests.truncate(2);
            r.tests[1].visibility.score = serde_json::from_value(score.into()).unwrap();
            r
        };
        let visible = with("visible");
        assert!(every_score_shown(&visible, false, false));
        let after_end = with("after_end");
        assert!(
            !every_score_shown(&after_end, false, false),
            "before the end"
        );
        assert!(every_score_shown(&after_end, true, false), "after the end");
        assert!(every_score_shown(&after_end, false, true), "or on release");
        let after_publish = with("after_publish");
        assert!(
            !every_score_shown(&after_publish, true, false),
            "ended, not released"
        );
        assert!(every_score_shown(&after_publish, false, true), "released");
        assert!(!every_score_shown(&with("hidden"), true, true), "never");

        // Which counts is said once every score shows, or on release.
        let hidden = with("hidden");
        assert!(!which_counts_said(Some(&hidden), true, false));
        assert!(which_counts_said(Some(&hidden), false, true), "released");
        assert!(which_counts_said(Some(&after_end), true, false));
        assert!(!which_counts_said(None, true, false), "unknown");
        assert!(
            which_counts_said(None, false, true),
            "unknown, but released"
        );
        // A part's own score visibility tightens its test's (row space waits for release).
        let parts = format_3();
        assert!(parts.tests[0].visibility.score == Visibility::Visible);
        assert!(!every_score_shown(&parts, true, false));
    }

    #[test]
    fn tallies_add_up_stage_by_stage() {
        let r = results();
        let t = tallies(&r, &vis(&r));
        let at = |s: Stage| t.iter().find(|(stage, _)| *stage == s).unwrap().1;
        assert_eq!(
            (at(Stage::Visible).score, at(Stage::Visible).total),
            (5.0, 5.0)
        );
        assert_eq!(at(Stage::AfterDeadline).tests, 3);
        assert_eq!(
            (at(Stage::AfterRelease).score, at(Stage::AfterRelease).total),
            (7.0, 8.0)
        );
        let all = at(Stage::Hidden);
        assert_eq!(
            (all.score, all.total, all.passed, all.tests),
            (8.0, 11.0, 3, 5)
        );
        assert_eq!(Stage::now(true, false), Stage::AfterDeadline);
        assert_eq!(Stage::now(true, true), Stage::AfterRelease);
    }

    #[test]
    fn students_see_only_what_each_part_allows() {
        let r = results();
        let v = student_view(&r, &vis(&r), false, false);
        assert_eq!(
            v.tests.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["push_pop", "resize"]
        );
        assert_eq!((v.score, v.total), (5.0, 5.0), "only what's shown counts");
        assert_eq!(
            v.tests[0].feedback.as_ref().unwrap()[0].steps[0]
                .reason
                .as_deref(),
            Some("pushes")
        );
        assert_eq!(v.tests[0].stdout.as_deref(), Some("pushed 3\n"));
        assert_eq!(v.tests[1].feedback, None, "its feedback waits for release");
        assert_eq!(
            v.hidden_until,
            ["release"],
            "late (after the deadline) is worth nothing, so it isn't mentioned"
        );
        assert!(v.hidden_never);
        assert_eq!(
            lines(&v),
            [
                "stress · 3 points · results when released",
                "edge · 3 points · results not shown"
            ],
            "names show unless hidden"
        );

        let released = student_view(&r, &vis(&r), true, true);
        assert_eq!(released.tests.len(), 4, "everything but the hidden test");
        assert_eq!(released.tests[2].error.as_deref(), Some("assert 2 == 3"));
        assert!(released.hidden_until.is_empty());
        assert_eq!(lines(&released), ["edge · 3 points · results not shown"]);
    }

    fn lines(v: &StudentView) -> Vec<String> {
        v.hidden.iter().flat_map(HiddenGroup::lines).collect()
    }

    /// Tests with every kind of hidden score: by timing, worth points or
    /// not, named or not, whole tests, parts and extra credit.
    fn held_back() -> Results {
        let vis = |score: &str, name: &str| serde_json::json!({"score": score, "feedback": "visible", "stdout": "visible", "error": "visible", "name": name});
        let item = |id: &str, max: f64, extra: &str, score: Option<&str>| {
            let mut i = serde_json::json!({"id": id, "name": id, "score": max, "max": max,
                "clamp": [0.0, max], "extra-credit": extra, "attempted": true});
            if let Some(s) = score {
                i["visibility"] = serde_json::json!({"score": s});
            }
            i
        };
        serde_json::from_value(serde_json::json!({
            "summary": {"score": 0.0, "total": 0.0},
            "tests": [
                {"node": "a", "name": "shown, a part on release", "status": "pass", "score": 3.0, "max": 3.0,
                 "items": [item("p1", 2.0, "none", None), item("p2", 1.0, "none", Some("after_publish")),
                           item("p3", 0.0, "none", Some("after_publish"))],
                 "visibility": vis("visible", "visible")},
                {"node": "b", "name": "on release", "status": "pass", "score": 4.0, "max": 4.0,
                 "visibility": vis("after_publish", "hidden")},
                {"node": "c", "name": "extra credit on release", "status": "pass", "score": 2.0, "max": 0.0,
                 "items": [item("bonus", 2.0, "bonus", None)], "visibility": vis("after_publish", "hidden")},
                {"node": "d", "name": "never", "status": "fail", "score": 1.0, "max": 3.0,
                 "visibility": vis("hidden", "hidden")},
                {"node": "e", "name": "after the deadline", "status": "pass", "score": 2.0, "max": 2.0,
                 "visibility": vis("after_end", "hidden")},
                {"node": "f", "name": "cheating check", "status": "pass", "score": 0.0, "max": 0.0,
                 "visibility": vis("hidden", "visible")},
                {"node": "g", "name": "handles empty list", "status": "pass", "score": 2.0, "max": 2.0,
                 "visibility": vis("after_publish", "visible")}
            ]
        }))
        .unwrap()
    }

    #[test]
    fn hidden_tests_worth_points_are_named_or_counted_by_timing() {
        let r = held_back();
        let v = student_view(&r, &r.visibilities(), false, false);
        assert_eq!(
            lines(&v),
            [
                "1 hidden test · 2 points · results after the deadline",
                "handles empty list · 2 points · results when released",
                "2 hidden tests and 1 hidden part · 5 points, plus up to 2 extra credit · results when released",
                "1 hidden test · 3 points · results not shown",
            ]
        );
        assert_eq!((v.score, v.total), (2.0, 2.0), "hidden points left out");
        assert!(
            !serde_json::to_string(&v).unwrap().contains("cheating"),
            "worth nothing: not even its visible name"
        );

        // After the deadline, release and never are left.
        let ended = student_view(&r, &r.visibilities(), true, false);
        assert_eq!(
            ended.hidden.iter().map(|g| g.until).collect::<Vec<_>>(),
            [Until::Release, Until::Never]
        );
    }

    #[test]
    fn hidden_tests_worth_nothing_are_never_mentioned() {
        let mut r = held_back();
        r.tests.retain(|t| t.node == "f");
        let v = student_view(&r, &r.visibilities(), false, false);
        assert!(v.tests.is_empty() && v.hidden.is_empty());
        assert!(
            v.hidden_until.is_empty() && !v.hidden_never,
            "not even \"some tests aren't shown\""
        );
        assert!(
            every_score_shown(&r, false, false),
            "nothing worth points is hidden, so which counts can be said"
        );
    }

    #[test]
    fn a_shown_test_with_a_hidden_name_goes_by_its_number() {
        let r: Results = serde_json::from_value(serde_json::json!({
            "summary": {"score": 0.0, "total": 4.0},
            "tests": [
                {"node": "a", "name": "secret: reverses in place", "number": "4", "status": "fail",
                 "score": 0.0, "max": 2.0,
                 "visibility": {"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible", "name": "hidden"}},
                {"node": "b", "name": "secret: sorts", "status": "pass", "score": 2.0, "max": 2.0,
                 "items": [{"id": "s", "name": "secret: sorts", "score": 2.0, "max": 2.0, "clamp": [0.0, 2.0]}],
                 "visibility": {"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible", "name": "after_publish"}}
            ]
        }))
        .unwrap();
        let v = student_view(&r, &r.visibilities(), false, false);
        assert_eq!(
            v.tests.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["Test 4", "Unnamed test"]
        );
        assert_eq!(
            v.tests[1].feedback.as_ref().unwrap()[0].name,
            "Unnamed test",
            "its one item, named after it, isn't a way round"
        );
        assert!(!serde_json::to_string(&v).unwrap().contains("secret"));

        let released = student_view(&r, &r.visibilities(), false, true);
        assert_eq!(released.tests[1].name, "secret: sorts", "on release");
    }

    #[test]
    fn hidden_groups_say_one_point_parts_and_extra_credit_alone() {
        let g = |tests, parts, points, extra_credit| HiddenGroup {
            until: Until::Release,
            tests,
            parts,
            points,
            extra_credit,
            named: Vec::new(),
        };
        assert_eq!(
            g(1, 0, 1.0, 0.0).lines(),
            ["1 hidden test · 1 point · results when released"]
        );
        assert_eq!(
            g(0, 2, 2.5, 0.0).lines(),
            ["2 hidden parts · 2.5 points · results when released"]
        );
        assert_eq!(
            g(1, 0, 0.0, 2.0).lines(),
            ["1 hidden test · up to 2 extra credit · results when released"]
        );
        let named = HiddenGroup {
            named: vec![NamedHidden {
                name: "bonus round".into(),
                points: 1.0,
                extra_credit: 2.0,
            }],
            ..g(0, 0, 0.0, 0.0)
        };
        assert_eq!(
            named.lines(),
            ["bonus round · 1 point, plus up to 2 extra credit · results when released"],
            "no count line when every one is named"
        );
    }

    /// One test of each kind a student can tell apart.
    fn kinds() -> Results {
        let t = |node: &str, number: &str, vis: serde_json::Value| {
            serde_json::json!({"node": node, "name": format!("test {node}"), "number": number,
                "status": "fail", "score": 0.0, "max": 2.0, "visibility": vis})
        };
        let v = |score: &str, feedback: &str, stdout: &str, error: &str, name: &str| serde_json::json!({"score": score, "feedback": feedback, "stdout": stdout, "error": error, "name": name});
        serde_json::from_value(serde_json::json!({
            "summary": {"score": 0.0, "total": 14.0},
            "tests": [
                t("a", "1", v("visible", "visible", "visible", "after_end", "visible")),
                t("b", "2", v("visible", "after_end", "after_end", "after_end", "visible")),
                t("c", "3", v("visible", "after_publish", "after_publish", "after_publish", "visible")),
                t("d", "4", v("visible", "after_end", "hidden", "after_publish", "visible")),
                t("e", "5", v("visible", "after_end", "after_end", "after_end", "hidden")),
                t("f", "6", v("visible", "visible", "visible", "visible", "hidden")),
                t("g", "7", v("after_publish", "visible", "visible", "visible", "visible"))
            ]
        }))
        .unwrap()
    }

    #[test]
    fn students_tell_visible_details_hidden_score_only_and_hidden_tests_apart() {
        let r = kinds();
        let v = student_view(&r, &r.visibilities(), false, false);
        let seen: Vec<(&str, Option<&str>)> = v
            .tests
            .iter()
            .map(|t| (t.name.as_str(), t.withheld.map(Withheld::said)))
            .collect();
        assert_eq!(
            seen,
            [
                ("test a", None),
                ("test b", Some("details after the deadline")),
                ("test c", Some("details when results are released")),
                ("test d", Some("details hidden")),
                ("Test 5", Some("score only")),
                ("Test 6", None),
            ],
            "the default (only the error waits) is a visible test; a hidden name \
             with details shown is a visible test by number"
        );
        assert_eq!(lines(&v), ["test g · 2 points · results when released"]);

        let note = ScoresNote::of(&r, false, false);
        assert_eq!(
            note.lines(),
            [
                "Scores include 3 tests with hidden details and 1 score-only test.",
                "1 hidden test (2 points) isn't included: results when released."
            ]
        );

        // After the deadline: b's details show, d's error and stdout still don't.
        let ended = student_view(&r, &r.visibilities(), true, false);
        assert_eq!(ended.tests[1].withheld, None);
        assert_eq!(
            ended.tests[2].withheld.map(Withheld::said),
            Some("details when results are released")
        );
        // Released: some of every test's details show (d's stdout stays
        // hidden, but its feedback shows), so there's nothing to say.
        let released = ScoresNote::of(&r, true, true);
        assert!(released.lines().is_empty(), "{:?}", released.lines());
    }

    #[test]
    fn the_score_says_the_real_total_while_points_are_hidden() {
        let r = kinds();
        let said = |ended, released| {
            let v = student_view(&r, &r.visibilities(), ended, released);
            score_said(v.score, v.total, v.points_total)
        };
        assert_eq!(
            said(false, false),
            "0 / 12 now · 14 points total",
            "g's 2 points wait for release"
        );
        assert_eq!(said(true, true), "0 / 14", "released: nothing hidden");
        assert_eq!(score_said(1.0, 1.0, Some(1.0)), "1 / 1 now · 1 point total");
        assert_eq!(score_said(8.5, 10.0, None), "8.5 / 10");
        assert_eq!(
            score_change_said((1.0, 2.0, Some(10.0)), (2.0, 2.0, Some(10.0))),
            "1 / 2 now -> 2 / 2 now · 10 points total",
            "before release"
        );
        assert_eq!(
            score_change_said((9.0, 10.0, None), (10.0, 10.0, None)),
            "9 / 10 -> 10 / 10",
            "nothing hidden"
        );
        assert_eq!(
            score_change_said((1.0, 2.0, Some(10.0)), (9.0, 10.0, None)),
            "1 / 2 now -> 9 / 10",
            "shown since"
        );

        // Hidden extra credit isn't part of the total.
        let mut extra = held_back();
        extra.tests.retain(|t| t.node == "a" || t.node == "c");
        let v = student_view(&extra, &extra.visibilities(), false, false);
        assert_eq!(v.points_total, Some(3.0), "a's hidden part only");
    }

    #[test]
    fn the_list_note_says_only_what_there_is() {
        assert!(ScoresNote::default().lines().is_empty());
        let note = ScoresNote {
            details_hidden: 0,
            score_only: 2,
            hidden: vec![HiddenGroup {
                until: Until::Deadline,
                tests: 1,
                parts: 1,
                points: 3.0,
                extra_credit: 1.0,
                named: vec![NamedHidden {
                    name: "edge".into(),
                    points: 2.0,
                    extra_credit: 0.0,
                }],
            }],
        };
        assert_eq!(
            note.lines(),
            [
                "Scores include 2 score-only tests.",
                "2 hidden tests and 1 hidden part (5 points, plus up to 1 extra credit) aren't included: results after the deadline."
            ]
        );
    }
}
