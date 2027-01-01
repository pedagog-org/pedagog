//! The standard `results.yaml` that test helpers write to `/pedagog/results/`,
//! and the checks the platform runs on it (see ARCHITECTURE.md, Results YAML).

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

/// How version 1 helpers marked a test file that failed to load:
/// `<file>::<collection>` (version 2 reports it in `run`).
pub const COLLECTION_SUFFIX: &str = "::<collection>";

/// The newest results format this platform reads (pedagog-pytest 3 writes 3,
/// adding nested parts); older helpers write none.
pub const FORMAT: u32 = 3;

/// How deep parts may nest below a test.
pub const MAX_DEPTH: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Results {
    /// The format's version (absent before 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<u32>,
    #[serde(default)]
    pub submission_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    /// Whether every test could run (absent from version 1 helpers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
    pub summary: Summary,
    pub tests: Vec<TestResult>,
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
    /// The helper fills `error-sanitized` (and `output-sanitized`) for students.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sanitizes_errors: bool,
}

/// Whether the tests could all run, and what stopped them if not (for staff).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub status: RunStatus,
    #[serde(default)]
    pub output: String,
    /// What stopped the run, for students: where and what, without internals.
    #[serde(
        default,
        rename = "output-sanitized",
        skip_serializing_if = "String::is_empty"
    )]
    pub output_sanitized: String,
    /// What students should know about the run that isn't a test's result,
    /// e.g. a module of theirs the tests ignored (pedagog-pytest 3.1.1).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Complete,
    /// Tests couldn't all run (e.g. the student's code doesn't load).
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    pub score: f64,
    pub total: f64,
}

/// Inclusive score bounds; `None` is unbounded on that side.
pub type Clamp = (Option<f64>, Option<f64>);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct TestResult {
    /// Display number, e.g. `1` or `"2.3"`.
    #[serde(default, deserialize_with = "number_or_string")]
    pub number: Option<String>,
    /// Stable id, only when the test declares one.
    #[serde(default)]
    pub id: Option<String>,
    /// The framework's own identifier for the test (e.g. pytest's node id).
    pub node: String,
    pub name: String,
    pub status: Status,
    pub score: f64,
    pub max: f64,
    /// What went wrong: failures, exceptions, and the framework's values
    /// (version 1 helpers called it `output`).
    #[serde(default, alias = "output")]
    pub error: String,
    /// The error for students: where and what, then the call chain, without the
    /// test's source, values' addresses, absolute paths or internals.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error_sanitized: String,
    /// What the test printed.
    #[serde(default)]
    pub stdout: String,
    /// Version 1 helpers' feedback text (version 2 puts it in items' steps).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub feedback: String,
    /// How the score was calculated; for instructors only.
    #[serde(default)]
    pub trace: String,
    pub visibility: TestVisibility,
    /// What the reference solution is expected to do on this test (default: pass).
    #[serde(default)]
    pub solution_expect: Option<Expect>,
    /// Bounds on the score of a test that is a single rubric item (version 1;
    /// version 2 lists the item).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clamp: Option<Clamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_credit: Option<ExtraCredit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempted: Option<bool>,
    /// Rubric items the test was scored by.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<RubricItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct RubricItem {
    pub id: String,
    pub name: String,
    pub score: f64,
    /// The item's declared points.
    pub max: f64,
    pub clamp: Clamp,
    #[serde(default)]
    pub extra_credit: ExtraCredit,
    #[serde(default)]
    pub attempted: bool,
    /// The item's feedback: its checks and awards, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    /// Version 1 helpers' feedback text.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub feedback: String,
    /// A part's own points (for checks on it); its `max` is these plus its
    /// parts' counted max (format 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<f64>,
    /// A part's items and parts, the same shape (format 3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<RubricItem>,
    /// A part's own visibility, tighter than its test's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<PartVisibility>,
    /// The factor a `worth=` applied (points are already scaled).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
}

/// When students see a part's score and feedback, on top of its test's (and
/// its parents'): shown only when every level allows it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartVisibility {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<Visibility>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback: Option<Visibility>,
}

/// One check or award of a rubric item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    /// Stable within its item, when declared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Checks pass or fail; awards have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<StepResult>,
    pub points: f64,
    /// What a check was worth.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worth: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// A failed check's assert message (written by the instructor).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StepResult {
    Pass,
    Fail,
}

/// How a rubric item counts toward its test's max.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtraCredit {
    /// Counts in the score and the max.
    #[default]
    None,
    /// Counts in the score, never in the max.
    Bonus,
    /// Counts in the max only once attempted.
    AttemptedWork,
}

impl RubricItem {
    /// What the item adds to its test's max.
    pub fn counted_max(&self) -> f64 {
        match self.extra_credit {
            ExtraCredit::None => self.max,
            ExtraCredit::AttemptedWork if self.attempted => self.max,
            _ => 0.0,
        }
    }
}

impl TestResult {
    /// A warning when some detail can show while the name is hidden: the
    /// details can give the name away.
    fn name_leak(&self) -> Option<String> {
        let v = self.visibility;
        let moments = [(false, false), (true, false), (false, true), (true, true)];
        let shown: Vec<&str> = [
            (v.error, "error"),
            (v.feedback, "feedback"),
            (v.stdout, "output"),
        ]
        .into_iter()
        .filter(|(d, _)| {
            moments
                .iter()
                .any(|&(e, r)| !v.name.shown(e, r) && d.shown(e, r))
        })
        .map(|(_, what)| what)
        .collect();
        if shown.is_empty() {
            return None;
        }
        let test = self.node.rsplit("::").next().unwrap_or(&self.node);
        Some(format!(
            "{test}: its name is hidden but its {} {} shown, which can reveal the name \
             (e.g. the error's call chain names the test function)",
            shown.join("/"),
            if shown.len() == 1 { "is" } else { "are" }
        ))
    }

    /// The error students get: the sanitized one when the helper wrote it.
    pub fn error_for_students(&self) -> &str {
        if self.error_sanitized.is_empty() {
            &self.error
        } else {
            &self.error_sanitized
        }
    }

    /// What the test could add, when it's only extra credit (every item is,
    /// or a version 1 test says so): its declared points.
    pub fn extra_credit_worth(&self) -> Option<f64> {
        if !self.items.is_empty() {
            return self
                .items
                .iter()
                .all(|i| i.extra_credit != ExtraCredit::None)
                .then(|| self.items.iter().map(|i| i.max).sum());
        }
        match self.extra_credit {
            Some(ExtraCredit::Bonus | ExtraCredit::AttemptedWork) => {
                Some(self.clamp.and_then(|(_, hi)| hi).unwrap_or(self.max))
            }
            _ => None,
        }
    }

    /// The declared id, or else the node: what to call the test in messages.
    pub fn key(&self) -> &str {
        self.id.as_deref().unwrap_or(&self.node)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Pass,
    Fail,
    Error,
    Skip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Expect {
    Pass,
    Fail,
}

/// When students see each part of a test's result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "RawVisibility")]
pub struct TestVisibility {
    /// Points, and pass/fail.
    pub score: Visibility,
    /// The checks (items' steps).
    pub feedback: Visibility,
    /// What the test printed.
    pub stdout: Visibility,
    /// What went wrong.
    pub error: Visibility,
    /// The test's name (visible when the results don't say).
    pub name: Visibility,
}

/// The parts of a test's result, each with its own visibility.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    Score,
    Feedback,
    Stdout,
    Error,
}

impl TestVisibility {
    pub fn of(&self, part: Part) -> Visibility {
        match part {
            Part::Score => self.score,
            Part::Feedback => self.feedback,
            Part::Stdout => self.stdout,
            Part::Error => self.error,
        }
    }
}

/// Version 2's four parts, or version 1's `score` and `output` (which then
/// covered feedback, and stands for stdout too).
#[derive(Deserialize)]
struct RawVisibility {
    score: Option<Visibility>,
    feedback: Option<Visibility>,
    stdout: Option<Visibility>,
    error: Option<Visibility>,
    output: Option<Visibility>,
    name: Option<Visibility>,
}

impl From<RawVisibility> for TestVisibility {
    fn from(r: RawVisibility) -> Self {
        let rest = |v: Option<Visibility>| v.or(r.output).unwrap_or(Visibility::Visible);
        TestVisibility {
            score: r.score.unwrap_or(Visibility::Visible),
            feedback: rest(r.feedback),
            stdout: rest(r.stdout),
            error: rest(r.error),
            name: r.name.unwrap_or(Visibility::Visible),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Visible,
    Hidden,
    AfterEnd,
    AfterPublish,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub label: String,
    pub path: String,
}

/// A test whose outcome with the reference solution differs from what was declared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    pub id: String,
    pub expected: Expect,
    pub actual: Status,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let expected = match self.expected {
            Expect::Pass => "pass",
            Expect::Fail => "fail",
        };
        let actual = match self.actual {
            Status::Pass => "passed",
            Status::Fail => "failed",
            Status::Error => "errored",
            Status::Skip => "was skipped",
        };
        write!(
            f,
            "{}: expected the solution to {expected}, but it {actual}",
            self.id
        )
    }
}

// Scores are sums of floats written by another program.
const EPSILON: f64 = 1e-9;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= EPSILON
}

fn within(score: f64, (low, high): Clamp) -> bool {
    low.is_none_or(|l| score >= l - EPSILON) && high.is_none_or(|h| score <= h + EPSILON)
}

fn show(clamp: Clamp) -> String {
    let side = |b: Option<f64>, inf: &str| b.map_or(inf.to_string(), |v| v.to_string());
    format!("[{}, {}]", side(clamp.0, "-inf"), side(clamp.1, "inf"))
}

impl Results {
    /// Reads a run's `results.yaml`; when it doesn't parse, why, laid out
    /// like rustc's (where in the file, and a fix when serde's words have one).
    pub fn parse(bytes: &[u8]) -> Result<Results, String> {
        let src = String::from_utf8_lossy(bytes);
        serde_yaml::from_str(&src).map_err(|e| {
            let why = crate::recipe::problem::ParseError::from_yaml(&src, &e);
            format!("results.yaml didn't parse: {}", why.render("results.yaml"))
        })
    }

    /// Each test's visibility, in order: the test's own, set in its code.
    pub fn visibilities(&self) -> Vec<TestVisibility> {
        self.tests.iter().map(|t| t.visibility).collect()
    }

    /// Structural problems that make the file untrustworthy, regardless of outcome.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if let Some(format) = self.format
            && format > FORMAT
        {
            problems.push(format!(
                "results format {format} was written by a newer pedagog-pytest than this pedagog \
                 reads (up to {FORMAT}); update pedagog"
            ));
            return problems;
        }
        let mut nodes = HashSet::new();
        let mut ids = HashSet::new();
        for t in &self.tests {
            if !nodes.insert(t.node.as_str()) {
                problems.push(format!("duplicate test node {:?}", t.node));
            }
            if let Some(id) = &t.id
                && !ids.insert(id.as_str())
            {
                problems.push(format!("duplicate test id {id:?}"));
            }
            problems.extend(test_problems(t));
        }
        let score: f64 = self.tests.iter().map(|t| t.score).sum();
        let total: f64 = self.tests.iter().map(|t| t.max).sum();
        if !close(self.summary.score, score) || !close(self.summary.total, total) {
            problems.push(format!(
                "summary {}/{} doesn't match its tests' {score}/{total}",
                self.summary.score, self.summary.total
            ));
        }
        problems
    }

    /// Entries version 1 helpers report for test files that couldn't be
    /// loaded at all (e.g. the submission doesn't import).
    pub fn collection_errors(&self) -> Vec<&TestResult> {
        self.tests
            .iter()
            .filter(|t| t.node.ends_with(COLLECTION_SUFFIX))
            .collect()
    }

    /// What staff should know before students see these results.
    pub fn warnings(&self) -> Vec<String> {
        let mut warnings = Vec::new();
        if !self.sanitizes_errors {
            warnings.push(
                "this test helper doesn't sanitize errors: students who can see a test's \
                 error get the framework's raw report, test source included"
                    .to_owned(),
            );
        }
        warnings.extend(self.tests.iter().filter_map(TestResult::name_leak));
        warnings
    }

    /// The run's notes for students, whether or not it completed.
    pub fn notes(&self) -> &[String] {
        self.run
            .as_ref()
            .map(|r| r.notes.as_slice())
            .unwrap_or_default()
    }

    /// What stopped the run, for students: the sanitized report, if the helper
    /// wrote one.
    pub fn run_error_for_students(&self) -> Option<&str> {
        self.run
            .as_ref()
            .filter(|r| r.status == RunStatus::Error && !r.output_sanitized.is_empty())
            .map(|r| r.output_sanitized.as_str())
    }

    /// What stopped the tests from all running, if anything: the run's own
    /// report (version 2), or version 1's collection entries.
    pub fn run_error(&self) -> Option<String> {
        if let Some(run) = &self.run {
            return (run.status == RunStatus::Error).then(|| run.output.clone());
        }
        let unloaded = self.collection_errors();
        (!unloaded.is_empty()).then(|| {
            unloaded
                .iter()
                .map(|t| {
                    format!(
                        "{}:\n{}",
                        t.node.trim_end_matches(COLLECTION_SUFFIX),
                        t.error
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n")
        })
    }

    /// Tests whose outcome with the reference solution contradicts their
    /// declared expectation. Empty means the assignment validates. A skipped
    /// test never meets an expectation; erroring counts as failing.
    pub fn solution_mismatches(&self) -> Vec<Mismatch> {
        self.tests
            .iter()
            .filter_map(|t| {
                let expected = t.solution_expect.unwrap_or(Expect::Pass);
                let ok = matches!(
                    (expected, t.status),
                    (Expect::Pass, Status::Pass) | (Expect::Fail, Status::Fail | Status::Error)
                );
                (!ok).then(|| Mismatch {
                    id: t.key().to_string(),
                    expected,
                    actual: t.status,
                })
            })
            .collect()
    }
}

/// Problems with `items` (siblings at `depth`, under `path`) and every part below.
fn item_problems(key: &str, items: &[RubricItem], path: &[&str], depth: usize) -> Vec<String> {
    let mut problems = Vec::new();
    if depth > MAX_DEPTH {
        problems.push(format!(
            "test {key:?}: parts nest deeper than {MAX_DEPTH} levels (at {})",
            path.join("/")
        ));
        return problems;
    }
    let mut ids = HashSet::new();
    for i in items {
        let at = [path, &[i.id.as_str()]].concat().join("/");
        if !ids.insert(i.id.as_str()) {
            problems.push(format!("test {key:?}: duplicate item id {at:?}"));
        }
        if i.max < 0.0 || !within(i.score, i.clamp) {
            problems.push(format!(
                "test {key:?}, item {at:?}: score {} outside {} (max {})",
                i.score,
                show(i.clamp),
                i.max
            ));
        }
        let mut steps = HashSet::new();
        for id in i.steps.iter().filter_map(|s| s.id.as_deref()) {
            if !steps.insert(id) {
                problems.push(format!(
                    "test {key:?}, item {at:?}: duplicate step id {id:?}"
                ));
            }
        }
        if !i.parts.is_empty() {
            let own = i.points.unwrap_or(0.0);
            let max = own + i.parts.iter().map(RubricItem::counted_max).sum::<f64>();
            if !close(max, i.max) {
                problems.push(format!(
                    "test {key:?}, item {at:?}: max {} isn't its own {own} and its parts' {max}",
                    i.max
                ));
            }
            let below: Vec<&str> = [path, &[i.id.as_str()]].concat();
            problems.extend(item_problems(key, &i.parts, &below, depth + 1));
        }
    }
    problems
}

fn test_problems(t: &TestResult) -> Vec<String> {
    let mut problems = Vec::new();
    let key = t.key();
    if t.max < 0.0 {
        problems.push(format!("test {key:?}: negative max {}", t.max));
    }
    if !t.items.is_empty() {
        problems.extend(item_problems(key, &t.items, &[], 1));
        let score: f64 = t.items.iter().map(|i| i.score).sum();
        let max: f64 = t.items.iter().map(RubricItem::counted_max).sum();
        if !close(score, t.score) || !close(max, t.max) {
            problems.push(format!(
                "test {key:?}: score {}/{} doesn't match its items' {score}/{max}",
                t.score, t.max
            ));
        }
    } else if let Some(clamp) = t.clamp {
        if !within(t.score, clamp) {
            problems.push(format!(
                "test {key:?}: score {} outside {}",
                t.score,
                show(clamp)
            ));
        }
    } else if t.score < 0.0 || t.score > t.max + EPSILON {
        // No declared bounds: the classic 0..=max.
        problems.push(format!(
            "test {key:?}: score {} outside 0..={}",
            t.score, t.max
        ));
    }
    problems
}

/// What a validation run's results say about the assignment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judgement {
    /// The reference solution agrees with the tests.
    Passed,
    /// The results are consistent, but the solution disagrees with the tests.
    Failed,
    /// No results, or results that fail the format checks (untrusted).
    Invalid,
}

/// A validation run's verdict: the judgement, the results as JSON when they
/// can be trusted, and what's wrong.
#[derive(Debug, PartialEq, Eq)]
pub struct Verdict {
    pub judgement: Judgement,
    pub results: Option<String>,
    pub problems: Vec<String>,
}

/// Judges a validation run's `results.yaml` (`None`: none was written).
/// Missing, unparseable or inconsistent results are invalid (untrusted, not
/// kept); consistent results where the solution disagrees with the tests have
/// failed (kept, with the mismatches); otherwise the assignment passed. jobs
/// and `cargo xtask validate` both judge with this.
pub fn judge(uploaded: Option<&[u8]>) -> Verdict {
    let invalid = |problems: Vec<String>| Verdict {
        judgement: Judgement::Invalid,
        results: None,
        problems,
    };
    let Some(bytes) = uploaded else {
        return invalid(vec![
            "no results.yaml was uploaded (the run crashed or timed out)".into(),
        ]);
    };
    let results = match Results::parse(bytes) {
        Ok(r) => r,
        Err(why) => return invalid(vec![why]),
    };
    let problems = results.problems();
    if !problems.is_empty() {
        return invalid(problems);
    }
    let json = serde_json::to_string(&results).ok();
    // The reference solution must load: a run that couldn't run its tests
    // would otherwise validate with whatever ran.
    if let Some(output) = results.run_error() {
        return Verdict {
            judgement: Judgement::Failed,
            results: json,
            problems: vec![format!(
                "the tests couldn't all run with the reference solution:\n{output}"
            )],
        };
    }
    let mismatches: Vec<String> = results
        .solution_mismatches()
        .iter()
        .map(ToString::to_string)
        .collect();
    Verdict {
        judgement: if mismatches.is_empty() {
            Judgement::Passed
        } else {
            Judgement::Failed
        },
        results: json,
        problems: mismatches,
    }
}

fn number_or_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NumOrStr {
        Int(i64),
        Float(f64),
        Str(String),
    }
    Ok(Option::<NumOrStr>::deserialize(d)?.map(|v| match v {
        NumOrStr::Int(i) => i.to_string(),
        NumOrStr::Float(x) => x.to_string(),
        NumOrStr::Str(s) => s,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const JUDGE_FIXTURE: &[u8] = include_bytes!("../testdata/pedagog-pytest-results.json");

    #[test]
    fn real_results_pass_judgement() {
        let v = judge(Some(JUDGE_FIXTURE));
        assert_eq!(v.judgement, Judgement::Passed, "{:?}", v.problems);
        assert!(v.problems.is_empty());
        assert!(v.results.unwrap().contains("\"pop-front\""));
    }

    #[test]
    fn mismatches_fail_judgement_and_keep_the_results() {
        // The stretch goal is declared to fail; make the solution pass it.
        let text = std::str::from_utf8(JUDGE_FIXTURE).unwrap().replacen(
            "\"status\": \"fail\"",
            "\"status\": \"pass\"",
            1,
        );
        let v = judge(Some(text.as_bytes()));
        assert_eq!(v.judgement, Judgement::Failed);
        assert!(v.results.is_some());
        assert_eq!(
            v.problems,
            ["reverse: expected the solution to fail, but it passed"]
        );
    }

    #[test]
    fn a_solution_whose_tests_cant_run_fails_judgement() {
        let text = std::str::from_utf8(JUDGE_FIXTURE).unwrap().replacen(
            "{",
            r#"{"run": {"status": "error", "output": "solution.py: SyntaxError"},"#,
            1,
        );
        let v = judge(Some(text.as_bytes()));
        assert_eq!(v.judgement, Judgement::Failed);
        assert!(v.problems[0].contains("SyntaxError"), "{:?}", v.problems);
    }

    #[test]
    fn untrustworthy_results_are_judged_invalid_and_not_kept() {
        for (bytes, needle) in [
            (None, "no results.yaml"),
            (Some(&b"{not yaml"[..]), "didn't parse"),
        ] {
            let v = judge(bytes);
            assert_eq!(v.judgement, Judgement::Invalid);
            assert!(v.results.is_none());
            assert!(v.problems[0].contains(needle), "{:?}", v.problems);
        }
        // Consistent shape, inconsistent numbers: the summary doesn't add up.
        let text = std::str::from_utf8(JUDGE_FIXTURE).unwrap().replacen(
            "\"total\": 10.0",
            "\"total\": 99.0",
            1,
        );
        let v = judge(Some(text.as_bytes()));
        assert_eq!(v.judgement, Judgement::Invalid);
        assert!(v.problems[0].contains("summary"), "{:?}", v.problems);
    }

    /// What pedagog-pytest 2 writes.
    const V2: &str = r#"{
        "submission-id": null, "run-id": null,
        "run": {"status": "complete", "output": ""},
        "summary": {"score": 1.0, "total": 4.0},
        "tests": [{
            "id": "sort", "node": "t.py::test_sort", "name": "sort()", "status": "fail",
            "score": 1.0, "max": 4.0,
            "items": [{"id": "correct", "name": "correct", "score": 1.0, "max": 4.0,
                       "clamp": [0.0, 4.0], "extra-credit": "none", "attempted": true,
                       "steps": [
                         {"id": "empty", "result": "pass", "points": 1.0, "worth": 1.0, "reason": "empty list"},
                         {"result": "fail", "points": 0.0, "worth": 3.0, "reason": "1000 values",
                          "message": "sort() lost an element"},
                         {"points": -1.0, "reason": "one global"}]}],
            "stdout": "after sort(): [1, 2]\n",
            "error": "t.py:9: AssertionError: sort() lost an element\nassert 2 == 3",
            "trace": "...",
            "visibility": {"score": "visible", "feedback": "visible", "stdout": "after_end", "error": "hidden"}
        }],
        "artifacts": []
    }"#;

    #[test]
    fn version_2_results_parse_with_steps_and_four_visibilities() {
        let r: Results = serde_json::from_str(V2).unwrap();
        assert!(r.problems().is_empty(), "{:?}", r.problems());
        assert_eq!(r.run_error(), None);
        let t = &r.tests[0];
        assert_eq!(
            t.visibility,
            TestVisibility {
                score: Visibility::Visible,
                feedback: Visibility::Visible,
                stdout: Visibility::AfterEnd,
                error: Visibility::Hidden,
                name: Visibility::Visible,
            },
            "results without a name visibility show the name"
        );
        let named: TestVisibility =
            serde_json::from_value(serde_json::json!({"score": "visible", "name": "hidden"}))
                .unwrap();
        assert_eq!(named.name, Visibility::Hidden);
        let steps = &t.items[0].steps;
        assert_eq!(
            (steps[0].id.as_deref(), steps[0].result),
            (Some("empty"), Some(StepResult::Pass))
        );
        assert_eq!(steps[1].message.as_deref(), Some("sort() lost an element"));
        assert_eq!(steps[2].result, None, "an award");
        assert!(t.stdout.starts_with("after sort()") && t.error.contains("assert 2 == 3"));
        let again: Results = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(again, r, "round trips");
    }

    #[test]
    fn run_errors_come_from_run_or_version_1_collection_entries() {
        let mut r: Results = serde_json::from_str(V2).unwrap();
        r.run = Some(Run {
            status: RunStatus::Error,
            output: "SyntaxError".into(),
            output_sanitized: String::new(),
            notes: vec![],
        });
        assert_eq!(r.run_error().as_deref(), Some("SyntaxError"));
        assert_eq!(r.run_error_for_students(), None, "nothing sanitized");
        r.run.as_mut().unwrap().output_sanitized = "linked_list.py, line 2: SyntaxError".into();
        assert_eq!(
            r.run_error_for_students(),
            Some("linked_list.py, line 2: SyntaxError")
        );

        let v1: Results = serde_json::from_value(serde_json::json!({
            "summary": {"score": 0.0, "total": 0.0},
            "tests": [{"node": "t.py::<collection>", "name": "Collecting t.py", "status": "error",
                       "score": 0.0, "max": 0.0, "output": "ImportError: no linked_list",
                       "visibility": {"score": "visible", "output": "after_end"}}]
        }))
        .unwrap();
        assert_eq!(
            v1.run_error().as_deref(),
            Some("t.py:\nImportError: no linked_list")
        );
        assert_eq!(
            v1.tests[0].error, "ImportError: no linked_list",
            "output reads as error"
        );
    }

    #[test]
    fn run_notes_parse_and_are_kept_with_the_results() {
        let none: Results = serde_json::from_str(V2).unwrap();
        assert!(none.notes().is_empty(), "older helpers write none");
        assert!(
            !serde_json::to_string(&none).unwrap().contains("notes"),
            "none stored"
        );
        let yaml = "\
format: 3
run:
  status: complete
  output: ''
  notes:
    - Your module _golden was ignored because a test helper has that name.
summary: {score: 0, total: 0}
tests: []
";
        let r: Results = serde_yaml::from_str(yaml).unwrap();
        assert!(r.problems().is_empty(), "{:?}", r.problems());
        assert_eq!(
            r.notes(),
            ["Your module _golden was ignored because a test helper has that name."]
        );
        let stored: Results = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
        assert_eq!(stored.notes(), r.notes(), "stored as the results are");
        let v1: Results = serde_yaml::from_str(EXAMPLE).unwrap();
        assert!(v1.notes().is_empty(), "no run at all");
    }

    const EXAMPLE: &str = "\
submission-id: ~
run-id: ~
summary:
  score: 10
  total: 30
tests:
  - number: 1
    id: null-ptr
    node: test_null_ptr
    name: Null pointer check
    status: pass
    score: 10
    max: 10
    output: All assertions passed
    visibility:
      score: visible
      output: after_end
  - number: \"2.1\"
    node: test_leak
    name: Memory leak check
    status: fail
    score: 0
    max: 20
    visibility:
      score: visible
      output: hidden
    solution-expect: fail
artifacts:
  - id: valgrind_log
    label: Valgrind output
    path: valgrind.log
";

    fn example() -> Results {
        serde_yaml::from_str(EXAMPLE).unwrap()
    }

    #[test]
    fn a_results_file_that_doesnt_parse_says_where_and_why() {
        assert_eq!(
            Results::parse(b"tests: 5\n").unwrap_err(),
            "results.yaml didn't parse: tests: expected a list, found the number 5\n --> results.yaml:1:8\n  |\n1 | tests: 5\n  |        ^\nhelp: write a list: `[a, b]`, or one `- item` per line"
        );
        assert_eq!(
            Results::parse(b"{not yaml").unwrap_err(),
            "results.yaml didn't parse: this `[` or `{` isn't closed\n --> results.yaml:2:1\n  |\n2 | \n  | ^\nhelp: close it with `]` or `}`, or quote the value if the bracket is part of it"
        );
    }

    #[test]
    fn parses_the_documented_format() {
        let r = example();
        assert_eq!(r.tests.len(), 2);
        assert_eq!(r.tests[0].number.as_deref(), Some("1"));
        assert_eq!(r.tests[1].number.as_deref(), Some("2.1"));
        assert_eq!(r.tests[0].key(), "null-ptr");
        assert_eq!(r.tests[1].key(), "test_leak", "no id: the node");
        assert_eq!(r.tests[0].visibility.error, Visibility::AfterEnd);
        assert_eq!(r.tests[1].solution_expect, Some(Expect::Fail));
        assert_eq!(r.artifacts[0].path, "valgrind.log");
        assert!(r.problems().is_empty(), "{:?}", r.problems());
    }

    #[test]
    fn declared_failures_validate() {
        assert!(example().solution_mismatches().is_empty());
    }

    #[test]
    fn unexpected_outcomes_are_reported() {
        let mut r = example();
        r.tests[0].status = Status::Error;
        r.tests[1].status = Status::Pass;
        let m = r.solution_mismatches();
        assert_eq!(m.len(), 2);
        assert_eq!(
            m[0].to_string(),
            "null-ptr: expected the solution to pass, but it errored"
        );
        assert_eq!(
            m[1].to_string(),
            "test_leak: expected the solution to fail, but it passed"
        );
    }

    #[test]
    fn skipped_tests_never_validate() {
        let mut r = example();
        r.tests[1].status = Status::Skip;
        assert_eq!(r.solution_mismatches().len(), 1);
    }

    #[test]
    fn structural_problems_are_reported() {
        let mut r = example();
        r.tests[1].node = "test_null_ptr".into();
        r.tests[1].id = Some("null-ptr".into());
        r.tests[0].score = 11.0;
        let p = r.problems();
        // duplicate node, duplicate id, score over max, summary mismatch
        assert_eq!(p.len(), 4, "{p:?}");
    }

    const RUBRIC_TEST: &str = "\
id: design
node: test_design.py::test_design
name: Design
status: fail
score: 2
max: 4
visibility:
  score: visible
  output: after_end
items:
  - id: memory_safe
    name: No leaks
    score: 2
    max: 2
    clamp: [0, 2]
    attempted: true
    feedback: \"✓ +2 no leaks\"
  - id: recursion
    name: Uses recursion
    score: 1
    max: 1
    clamp: [0, 1]
    extra-credit: bonus
    attempted: true
  - id: reverse
    name: reverse()
    score: 0
    max: 2
    clamp: [0, 2]
    extra-credit: attempted-work
    attempted: true
  - id: stretch
    name: stretch
    score: 0
    max: 5
    clamp: [0, 5]
    extra-credit: attempted-work
  - id: late
    name: late penalty
    score: -1
    max: 0
    clamp: [null, 0]
";

    const SINGLE_ITEM_TEST: &str = "\
node: test_len.py::test_len
name: len
status: pass
score: 3.5
max: 2
clamp: [0, null]
extra-credit: none
attempted: true
visibility:
  score: visible
  output: after_end
";

    fn with_rubric_tests() -> Results {
        let mut r = example();
        r.tests.push(serde_yaml::from_str(RUBRIC_TEST).unwrap());
        r.tests
            .push(serde_yaml::from_str(SINGLE_ITEM_TEST).unwrap());
        r.summary.score = 15.5;
        r.summary.total = 36.0;
        r
    }

    #[test]
    fn rubric_scores_follow_their_items_and_bounds() {
        let r = with_rubric_tests();
        assert!(r.problems().is_empty(), "{:?}", r.problems());
        let items = &r.tests[2].items;
        let counted: Vec<f64> = items.iter().map(RubricItem::counted_max).collect();
        assert_eq!(counted, [2.0, 0.0, 2.0, 0.0, 0.0]);
        assert_eq!(r.tests[3].clamp, Some((Some(0.0), None)));
    }

    #[test]
    fn students_get_the_sanitized_error_when_there_is_one() {
        let r: Results = serde_json::from_value(serde_json::json!({
            "summary": {"score": 0.0, "total": 0.0},
            "tests": [{"node": "t.py::test_a", "name": "a", "status": "fail", "score": 0.0,
                       "max": 0.0, "error": "def test_a():\n>  assert 2 == 3",
                       "visibility": {"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible"}}]
        }))
        .unwrap();
        assert_eq!(
            r.tests[0].error_for_students(),
            "def test_a():\n>  assert 2 == 3"
        );
        assert_eq!(r.warnings().len(), 1, "raw reports reach students");

        let sanitized: Results = serde_json::from_value(serde_json::json!({
            "sanitizes-errors": true,
            "summary": {"score": 0.0, "total": 0.0},
            "tests": [{"node": "t.py::test_a", "name": "a", "status": "fail", "score": 0.0,
                       "max": 0.0, "error": "raw", "error-sanitized": "t.py:2: assert 2 == 3",
                       "visibility": {"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible"}}]
        }))
        .unwrap();
        assert_eq!(
            sanitized.tests[0].error_for_students(),
            "t.py:2: assert 2 == 3"
        );
        assert!(sanitized.warnings().is_empty());

        let with = |vis: serde_json::Value| -> Results {
            serde_json::from_value(serde_json::json!({
                "sanitizes-errors": true,
                "summary": {"score": 0.0, "total": 2.0},
                "tests": [{"node": "t.py::test_find", "name": "find", "status": "pass", "score": 2.0,
                           "max": 2.0, "visibility": vis}]
            }))
            .unwrap()
        };
        assert_eq!(
            with(serde_json::json!({"score": "visible", "feedback": "hidden", "stdout": "hidden", "error": "after_end", "name": "hidden"}))
                .warnings(),
            ["test_find: its name is hidden but its error is shown, which can reveal the name \
              (e.g. the error's call chain names the test function)"]
        );
        assert!(
            with(serde_json::json!({"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible", "name": "hidden"}))
                .warnings()[0]
                .contains("its error/feedback/output are shown")
        );
        assert!(
            with(serde_json::json!({"score": "visible", "feedback": "after_end", "stdout": "after_end", "error": "after_end", "name": "after_end"}))
                .warnings()
                .is_empty(),
            "the name shows whenever the details do"
        );
        assert!(
            with(serde_json::json!({"score": "visible", "feedback": "hidden", "stdout": "hidden", "error": "hidden", "name": "hidden"}))
                .warnings()
                .is_empty(),
            "a score-only test gives nothing away"
        );
        let round = serde_json::to_string(&sanitized).unwrap();
        assert!(
            round.contains(r#""error-sanitized":"t.py:2: assert 2 == 3""#),
            "{round}"
        );
        assert!(round.contains(r#""sanitizes-errors":true"#), "{round}");
    }

    #[test]
    fn a_test_of_only_extra_credit_items_says_what_it_could_add() {
        let mut r = with_rubric_tests();
        let t = &mut r.tests[2];
        assert_eq!(t.extra_credit_worth(), None, "it has owed items");
        for i in &mut t.items {
            i.extra_credit = ExtraCredit::Bonus;
        }
        let worth: f64 = t.items.iter().map(|i| i.max).sum();
        assert_eq!(t.extra_credit_worth(), Some(worth));
    }

    #[test]
    fn rubric_items_must_add_up() {
        let mut r = with_rubric_tests();
        r.tests[2].items[0].score = 1.0;
        assert_eq!(r.problems().len(), 1, "score mismatch");
        let mut r = with_rubric_tests();
        r.tests[2].items[3].attempted = true;
        assert_eq!(r.problems().len(), 1, "an attempted item counts in the max");
    }

    #[test]
    fn scores_must_respect_their_clamp() {
        let mut r = with_rubric_tests();
        r.tests[2].items[4].score = 1.0;
        r.tests[2].score = 4.0;
        r.summary.score = 17.5;
        assert_eq!(r.problems().len(), 1, "{:?}", r.problems());
        let mut r = with_rubric_tests();
        r.tests[3].score = -1.0;
        r.summary.score = 11.0;
        assert_eq!(r.problems().len(), 1, "{:?}", r.problems());
    }

    #[test]
    fn duplicate_item_ids_are_reported() {
        let mut r = with_rubric_tests();
        r.tests[2].items[1].id = "memory_safe".into();
        assert_eq!(r.problems().len(), 1, "{:?}", r.problems());
    }

    #[test]
    fn summary_must_match_the_tests() {
        let mut r = with_rubric_tests();
        r.summary.total = 30.0;
        assert_eq!(r.problems().len(), 1, "{:?}", r.problems());
    }

    #[test]
    fn collection_errors_are_found_by_their_node() {
        let mut r = with_rubric_tests();
        assert!(r.collection_errors().is_empty());
        r.tests[0].node = "test_ll.py::<collection>".into();
        assert_eq!(r.collection_errors().len(), 1);
    }

    #[test]
    fn round_trips_through_json() {
        let r = with_rubric_tests();
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Results>(&json).unwrap(), r);
    }

    /// Real output of the pedagog-pytest helper (pedagog-org/examples' linked-list-python
    /// run against its solution), so the Python and Rust sides of the
    /// pedagog-pytest 3's output (nested parts, worth=, per-part visibility).
    fn format_3() -> Results {
        serde_yaml::from_str(include_str!("../testdata/pedagog-pytest-3-results.json")).unwrap()
    }

    #[test]
    fn parses_real_format_3_output() {
        let r = format_3();
        assert_eq!(r.format, Some(3));
        assert!(r.problems().is_empty(), "{:?}", r.problems());
        let a4 = &r.tests[0].items[1];
        assert_eq!((a4.id.as_str(), a4.points, a4.max), ("a4", Some(0.5), 6.5));
        let each = &a4.parts[0].parts[1].parts[1];
        assert_eq!(each.id, "each");
        assert_eq!(each.steps[1].result, Some(StepResult::Fail));
        assert!((r.tests[0].items[0].scale.unwrap() - 1.0 / 3.0).abs() < 1e-9);
    }

    #[test]
    fn nested_parts_are_validated() {
        let mut r = format_3();
        r.tests[0].items[1].parts[0].max += 1.0;
        assert!(
            r.problems()
                .iter()
                .any(|p| p.contains("a4/col") && p.contains("isn't its own")),
            "{:?}",
            r.problems()
        );

        let mut r = format_3();
        let dup = r.tests[0].items[1].parts[0].parts[0].clone();
        r.tests[0].items[1].parts[0].parts.push(dup);
        assert!(
            r.problems()
                .iter()
                .any(|p| p.contains("duplicate item id \"a4/col/pivots\""))
        );

        let mut r = format_3();
        r.format = Some(4);
        assert!(r.problems()[0].contains("newer pedagog-pytest"));
    }

    #[test]
    fn parts_nest_at_most_eight_deep() {
        let leaf = |id: &str, parts: Vec<RubricItem>| RubricItem {
            id: id.into(),
            name: id.into(),
            score: 0.0,
            max: 0.0,
            clamp: (Some(0.0), None),
            extra_credit: ExtraCredit::None,
            attempted: false,
            steps: vec![],
            feedback: String::new(),
            points: Some(0.0),
            parts,
            visibility: None,
            scale: None,
        };
        let deep = |levels: usize| {
            (0..levels).fold(Vec::new(), |below, i| vec![leaf(&format!("p{i}"), below)])
        };
        assert!(item_problems("t", &deep(8), &[], 1).is_empty());
        assert!(item_problems("t", &deep(9), &[], 1)[0].contains("deeper than 8"));
    }

    /// results format can't drift apart unnoticed.
    #[test]
    fn parses_real_pedagog_pytest_output() {
        let r: Results =
            serde_yaml::from_str(include_str!("../testdata/pedagog-pytest-results.json")).unwrap();
        assert!(r.problems().is_empty(), "{:?}", r.problems());
        assert_eq!(
            r.summary,
            Summary {
                score: 10.0,
                total: 10.0
            }
        );
        let keys: Vec<&str> = r.tests.iter().map(TestResult::key).collect();
        assert_eq!(keys, ["append", "len", "pop-front", "reverse", "many"]);
        let pop_front = &r.tests[2];
        assert_eq!(pop_front.visibility.error, Visibility::Hidden);
        assert_eq!((pop_front.score, pop_front.max), (4.0, 4.0));
        assert_eq!(pop_front.items.len(), 3);
        assert!(pop_front.trace.contains("test: 2 + 1 + 1 = 4"));
        let reverse = &r.tests[3];
        assert_eq!(reverse.solution_expect, Some(Expect::Fail));
        assert_eq!(reverse.extra_credit, Some(ExtraCredit::AttemptedWork));
        assert_eq!(reverse.attempted, Some(false));
        assert_eq!(reverse.max, 0.0, "not attempted: not in the total");
        assert!(reverse.extra_credit_worth().is_some(), "only extra credit");
        assert_eq!(pop_front.extra_credit_worth(), None);
        assert!(r.tests[1].feedback.contains("+1 empty list"));
        assert!(r.solution_mismatches().is_empty(), "the example validates");
    }
}
