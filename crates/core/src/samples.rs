//! Judging validation samples (`2027-01-01-validation-samples.md`): each
//! sample and how its run went in, what it did that it shouldn't have out,
//! with warnings for the assignment and which run is its reference. Pure:
//! jobs, hammer and xtask run the samples and share this.

use std::fmt;

use crate::recipe::problem::closest;
use crate::recipe::validation::{Expect, Folder, Outcome, PartPath, Sample, Unlisted, Validation};
use crate::results::{ExtraCredit, Results, RubricItem, Status, TestResult};

// Scores are sums of floats written by another program.
const EPSILON: f64 = 1e-9;

/// The folders pedagog runs without being told, when the upload has them.
#[derive(Debug, Clone, Default)]
pub struct Folders {
    pub solution: Option<Folder>,
    pub starter: Option<Folder>,
}

/// The samples to run: those listed (the solution when none are), then the
/// starter, with no expectation on its results, when it isn't listed.
pub fn samples(listed: Option<&Validation>, folders: &Folders) -> Vec<Sample> {
    let mut samples = match listed {
        Some(v) if !v.0.is_empty() => v.0.clone(),
        _ => folders
            .solution
            .iter()
            .cloned()
            .map(Sample::solution)
            .collect(),
    };
    if let Some(starter) = &folders.starter
        && !samples.iter().any(|s| &s.folder == starter)
    {
        samples.push(Sample::implied_starter(starter.clone()));
    }
    samples
}

/// How a sample's run went.
#[derive(Debug, Clone, Copy)]
pub enum Run<'a> {
    /// The `submission:` rules refused it: which rule, in words.
    Refused(&'a str),
    /// The rules accepted it, and it wasn't run (`expect: cannot_submit`).
    Accepted,
    /// Under cross-check, its isolated and in-process runs disagreed: the report.
    Disagreed(&'a str),
    /// Its results, already checked with [`Results::problems`].
    Ran(&'a Results),
}

/// A problem or warning, with its fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub message: String,
    pub help: Option<String>,
}

impl Note {
    fn new(message: impl Into<String>, help: impl Into<String>) -> Self {
        Note {
            message: message.into(),
            help: Some(help.into()),
        }
    }

    fn bare(message: impl Into<String>) -> Self {
        Note {
            message: message.into(),
            help: None,
        }
    }
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)?;
        match &self.help {
            Some(help) => write!(f, "\nhelp: {help}"),
            None => Ok(()),
        }
    }
}

/// One sample's verdict: empty `problems` means it got what it should.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Judged {
    pub folder: String,
    pub problems: Vec<Note>,
    pub warnings: Vec<Note>,
}

/// What validation found: each sample's verdict, in order, and the assignment's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub samples: Vec<Judged>,
    /// Problems with the tests themselves (ids with `/`).
    pub problems: Vec<Note>,
    pub warnings: Vec<Note>,
    /// The sample whose run the build page, export maxima and visible scores read.
    pub reference: Option<usize>,
}

impl Report {
    /// Whether the build validates.
    pub fn passed(&self) -> bool {
        self.problems.is_empty() && self.samples.iter().all(|s| s.problems.is_empty())
    }
}

/// Judges every sample's run, in order. `solution` is the folder whose run is
/// the reference; without it (or without its sample), the first sample that
/// passes every test.
pub fn judge(runs: &[(&Sample, Run)], solution: Option<&Folder>) -> Report {
    let samples = runs.iter().map(|(s, r)| judge_sample(s, r)).collect();
    let ran: Vec<(&Sample, &Results, Tree)> = runs
        .iter()
        .filter_map(|(s, r)| match r {
            Run::Ran(results) if results.run_error().is_none() => {
                Some((*s, *results, Tree::of(results)))
            }
            _ => None,
        })
        .collect();
    let mut problems = Vec::new();
    for (_, _, tree) in &ran {
        for note in &tree.slashes {
            if !problems.contains(note) {
                problems.push(note.clone());
            }
        }
    }
    let reference = solution
        .and_then(|f| runs.iter().position(|(s, _)| &s.folder == f))
        .or_else(|| {
            runs.iter().position(|(_, r)| match r {
                Run::Ran(results) if results.run_error().is_none() => {
                    Tree::of(results).passes_every_test()
                }
                _ => false,
            })
        });
    Report {
        samples,
        problems,
        warnings: warnings(&ran),
        reference,
    }
}

/// What one sample did that it shouldn't have.
pub fn judge_sample(sample: &Sample, run: &Run) -> Judged {
    let mut judged = Judged {
        folder: sample.folder.to_string(),
        problems: Vec::new(),
        warnings: Vec::new(),
    };
    let problems = &mut judged.problems;
    let starter = &sample.folder;
    match (&sample.expect, *run) {
        (Expect::CannotSubmit, Run::Refused(_)) => {}
        (Expect::CannotSubmit, _) => problems.push(Note::new(
            "the submission rules accepted it",
            "check the `submission:` rules, or expect something else of it",
        )),
        (_, Run::Refused(rule)) if sample.implied => problems.push(Note::new(
            format!("the submission rules refused the starter: {rule}"),
            format!(
                "to run it anyway, list it:\n  - path: {starter}\n    submission_rules: ignore"
            ),
        )),
        (_, Run::Refused(rule)) => problems.push(Note::new(
            format!("the submission rules refused it: {rule}"),
            "to run it anyway, add `submission_rules: ignore`; \
             to check that the rules refuse it, write `expect: cannot_submit`",
        )),
        (_, Run::Disagreed(report)) => problems.push(Note::bare(format!(
            "its isolated and in-process runs disagree:\n{report}"
        ))),
        (_, Run::Accepted) => problems.push(Note::bare("it wasn't run")),
        (Expect::CannotRun, Run::Ran(results)) => {
            if results.run_error().is_none() {
                problems.push(Note::new(
                    format!("the tests ran, and it scored {}", scored(results)),
                    "if it should run now, change its `expect:`",
                ));
            }
        }
        (Expect::Runs, Run::Ran(results)) => match results.run_error() {
            Some(output) => judged.warnings.push(Note::new(
                format!("the starter can't run:\n{}", run_output(results, &output)),
                "students would start from code the tests can't run",
            )),
            None if Tree::of(results).passes_every_test() => judged.warnings.push(Note::new(
                "the starter passes every test: students would get full marks without changing anything",
                format!("if that's intended, list it:\n  - path: {starter}\n    expect: pass"),
            )),
            None => {}
        },
        (expect, Run::Ran(results)) => {
            if let Some(output) = results.run_error() {
                problems.push(Note::bare(format!(
                    "the tests couldn't run:\n{}",
                    run_output(results, &output)
                )));
            } else {
                judged.problems = results_problems(sample, expect, results);
            }
        }
    }
    judged
}

fn scored(results: &Results) -> String {
    format!("{}/{}", results.summary.score, results.summary.total)
}

/// The staff report of what stopped the run, or the students' when it's all there is.
fn run_output(results: &Results, output: &str) -> String {
    let output = match results.run.as_ref() {
        Some(run) if output.trim().is_empty() => &run.output_sanitized,
        _ => output,
    };
    output.trim_end().to_owned()
}

/// A sample's results against what it should get.
fn results_problems(sample: &Sample, expect: &Expect, results: &Results) -> Vec<Note> {
    let tree = Tree::of(results);
    let mut problems = Vec::new();
    let want = |problems: &mut Vec<Note>, i: usize, result: Got| {
        let node = &tree.nodes[i];
        if node.got != result {
            problems.push(Note::bare(format!(
                "{}: expected {}, got {}",
                node.name(),
                result.word(),
                node.got.word()
            )));
        }
    };
    match expect {
        Expect::Each(each) => {
            for (pattern, result) in each {
                for i in tree.hits(pattern, &mut problems) {
                    want(&mut problems, i, (*result).into());
                }
            }
            if sample.unlisted == Unlisted::Error {
                problems.extend(tree.unlisted(each));
            }
        }
        Expect::All(all) => {
            let excepted: Vec<usize> = sample
                .except
                .iter()
                .flat_map(|p| tree.hits(p, &mut problems))
                .collect();
            for &i in &excepted {
                want(&mut problems, i, all.opposite().into());
            }
            // Everything has to pass, down to each part; a failure needs only
            // one thing wrong in each test. What an exception is inside of
            // fails with it.
            let rest: Vec<usize> = (0..tree.nodes.len())
                .filter(|&i| *all == Outcome::Pass || tree.nodes[i].path.len() == 1)
                .filter(|&i| !excepted.iter().any(|&e| tree.inside(i, e)))
                .filter(|&i| *all == Outcome::Fail || !excepted.iter().any(|&e| tree.inside(e, i)))
                .collect();
            let odd: Vec<usize> = rest
                .into_iter()
                .filter(|&i| tree.nodes[i].got != (*all).into())
                .collect();
            // Only the deepest: what it's inside of is wrong with it.
            for &i in &odd {
                if !odd.iter().any(|&o| o != i && tree.inside(o, i)) {
                    want(&mut problems, i, (*all).into());
                }
            }
        }
        Expect::CannotRun | Expect::CannotSubmit | Expect::Runs => {}
    }
    if let Some(score) = sample.score {
        let s = &results.summary;
        if (s.score - score.score).abs() > EPSILON || (s.total - score.total).abs() > EPSILON {
            problems.push(Note::new(
                format!("expected {score}, got {}", scored(results)),
                format!(
                    "if the points changed on purpose, write `score: {}`",
                    scored(results)
                ),
            ));
        }
    }
    problems
}

/// Warnings about the assignment, from every sample that ran.
fn warnings(ran: &[(&Sample, &Results, Tree)]) -> Vec<Note> {
    let mut warnings = Vec::new();
    if ran.is_empty() {
        return warnings;
    }
    let mut tests: Vec<String> = Vec::new();
    for (_, _, tree) in ran {
        for i in tree.tests() {
            let name = tree.nodes[i].name();
            if !tests.contains(&name) {
                tests.push(name);
            }
        }
    }
    let got = |tree: &Tree, test: &str| {
        tree.tests()
            .find(|&i| tree.nodes[i].name() == test)
            .map(|i| tree.nodes[i].got)
    };
    let never: Vec<&str> = tests
        .iter()
        .filter(|t| {
            !ran.iter()
                .any(|(_, _, tree)| got(tree, t) == Some(Got::Pass))
        })
        .map(String::as_str)
        .collect();
    if !never.is_empty() {
        warnings.push(Note::new(
            format!("no sample passes {}", never.join(", ")),
            "a test nobody passes may be impossible: check it, or add a sample that passes it",
        ));
    }
    // A sample that passes nothing worth points, like most starters, fails
    // every test without showing what one checks.
    let failing: Vec<&Tree> = ran
        .iter()
        .map(|(_, _, tree)| tree)
        .filter(|tree| tree.passes_some_points())
        .collect();
    let never: Vec<&str> = tests
        .iter()
        .filter(|t| !failing.iter().any(|tree| got(tree, t) == Some(Got::Fail)))
        .map(String::as_str)
        .collect();
    if !never.is_empty() {
        warnings.push(Note::new(
            format!("no sample fails {}", never.join(", ")),
            "a test that never fails may check nothing: add a sample that gets it wrong",
        ));
    }
    let with_score: Vec<&Tree> = ran
        .iter()
        .filter(|(s, _, _)| s.score.is_some())
        .map(|(_, _, tree)| tree)
        .collect();
    if !with_score.is_empty() {
        let mut extra: Vec<String> = Vec::new();
        for (_, _, tree) in ran {
            for node in tree.nodes.iter().filter(|n| n.extra) {
                let name = node.name();
                if !extra.contains(&name) {
                    extra.push(name);
                }
            }
        }
        let unearned: Vec<&str> = extra
            .iter()
            .filter(|name| {
                !with_score.iter().any(|tree| {
                    tree.nodes
                        .iter()
                        .any(|n| &n.name() == *name && n.score > EPSILON)
                })
            })
            .map(String::as_str)
            .collect();
        if !unearned.is_empty() {
            warnings.push(Note::new(
                format!(
                    "no scored sample earns the extra credit in {}",
                    unearned.join(", ")
                ),
                "add a sample that earns it, with its `score:`, so its points are checked",
            ));
        }
    }
    let missed: Vec<(usize, Vec<String>)> = ran
        .iter()
        .enumerate()
        .map(|(i, (_, _, tree))| (i, tree.missed()))
        .collect();
    if missed.iter().all(|(_, m)| !m.is_empty()) {
        let closest = missed.iter().max_by(|(a, ma), (b, mb)| {
            let (sa, sb) = (ran[*a].1.summary.score, ran[*b].1.summary.score);
            sa.total_cmp(&sb)
                .then(mb.len().cmp(&ma.len()))
                .then(b.cmp(a))
        });
        if let Some((i, missed)) = closest {
            let (sample, results, _) = &ran[*i];
            warnings.push(Note::new(
                format!(
                    "no sample passes everything at full marks, extra credit included; \
                     the closest, {} ({}), missed {}",
                    sample.folder,
                    scored(results),
                    some(missed)
                ),
                "add a sample that earns every point, so every point is checked",
            ));
        }
    }
    if !ran.iter().any(|(s, _, _)| s.score.is_some()) {
        let (sample, results, _) = ran.iter().find(|(s, _, _)| !s.implied).unwrap_or(&ran[0]);
        let got = scored(results);
        warnings.push(Note::new(
            format!(
                "no sample checks the points. {} scored {got}",
                sample.folder
            ),
            format!("to keep it that way, add `score: {got}` to its entry"),
        ));
    }
    warnings
}

/// The first few names, and how many more.
fn some(names: &[String]) -> String {
    const SHOWN: usize = 5;
    match names.len().checked_sub(SHOWN) {
        Some(more) if more > 0 => format!("{} and {more} more", names[..SHOWN].join(", ")),
        _ => names.join(", "),
    }
}

/// What a test or part did; a skipped test is neither pass nor fail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Got {
    Pass,
    Fail,
    Skip,
}

impl Got {
    fn word(self) -> &'static str {
        match self {
            Got::Pass => "pass",
            Got::Fail => "fail",
            Got::Skip => "skip",
        }
    }
}

impl From<Outcome> for Got {
    fn from(o: Outcome) -> Self {
        match o {
            Outcome::Pass => Got::Pass,
            Outcome::Fail => Got::Fail,
        }
    }
}

/// A test, or a rubric part inside one.
#[derive(Debug)]
struct Node {
    /// The test's id (its node, when it has none), then each part's.
    path: Vec<String>,
    got: Got,
    /// Whether it can be named in `validation:`: its test has an id.
    named: bool,
    score: f64,
    /// What it's worth at full marks, extra credit included.
    max: f64,
    extra: bool,
    /// The test is only extra credit.
    only_extra: bool,
}

impl Node {
    fn name(&self) -> String {
        self.path.join("/")
    }
}

/// Every test and part of one run, in order, each before what's inside it.
#[derive(Debug)]
struct Tree {
    nodes: Vec<Node>,
    slashes: Vec<Note>,
}

impl Tree {
    /// Something passes when its own checks and everything inside it pass.
    /// Extra credit nobody tried isn't a failure, which is how pedagog-pytest
    /// already sets a test's status.
    fn of(results: &Results) -> Tree {
        let mut tree = Tree {
            nodes: Vec::new(),
            slashes: Vec::new(),
        };
        for t in &results.tests {
            tree.test(t);
        }
        tree
    }

    fn test(&mut self, t: &TestResult) {
        let name = t.key().to_owned();
        if t.id.is_some() && name.contains('/') {
            self.slashes.push(slash(&name, &name));
        }
        let only_extra = t.extra_credit_worth().is_some();
        let node = |got, score, max, extra| Node {
            path: vec![name.clone()],
            got,
            named: t.id.is_some(),
            score,
            max,
            extra,
            only_extra,
        };
        if t.status == Status::Skip {
            self.nodes.push(node(Got::Skip, t.score, t.max, false));
            return;
        }
        let ok = t.status == Status::Pass;
        // One item named after its test is the test.
        if let [item] = t.items.as_slice()
            && item.id == name
        {
            let at = self.nodes.len();
            let passes = self.part(&[], item, t);
            self.nodes[at].got = if passes && ok { Got::Pass } else { Got::Fail };
            return;
        }
        let worth = t.extra_credit_worth().filter(|_| t.items.is_empty());
        let extra = t.items.is_empty() && only_extra;
        let at = self.nodes.len();
        self.nodes
            .push(node(Got::Fail, t.score, worth.unwrap_or(t.max), extra));
        let mut all = true;
        for item in &t.items {
            all &= self.part(std::slice::from_ref(&name), item, t);
        }
        if all && ok {
            self.nodes[at].got = Got::Pass;
        }
    }

    fn part(&mut self, above: &[String], item: &RubricItem, t: &TestResult) -> bool {
        if item.id.contains('/') {
            self.slashes.push(slash(t.key(), &item.id));
        }
        let path: Vec<String> = above.iter().cloned().chain([item.id.clone()]).collect();
        let at = self.nodes.len();
        self.nodes.push(Node {
            path: path.clone(),
            got: Got::Fail,
            named: t.id.is_some(),
            score: item.score,
            max: item.max,
            extra: item.extra_credit != ExtraCredit::None,
            only_extra: t.extra_credit_worth().is_some(),
        });
        let own = item.steps.iter().all(|s| {
            s.result
                .is_none_or(|r| r == crate::results::StepResult::Pass)
        });
        let mut below = true;
        for part in &item.parts {
            below &= self.part(&path, part, t);
        }
        let full = item.extra_credit != ExtraCredit::None
            || (!(item.steps.is_empty() && item.parts.is_empty())
                && item.score >= item.max - EPSILON);
        let passes = own && full && below;
        if passes {
            self.nodes[at].got = Got::Pass;
        }
        passes
    }

    fn tests(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.nodes.len()).filter(|&i| self.nodes[i].path.len() == 1)
    }

    /// Whether node `i` is node `parent` or inside it.
    fn inside(&self, i: usize, parent: usize) -> bool {
        self.nodes[i].path.starts_with(&self.nodes[parent].path)
    }

    fn passes_every_test(&self) -> bool {
        self.tests().all(|i| self.nodes[i].got == Got::Pass)
    }

    /// Whether it passes a test that's worth points, not only extra credit.
    fn passes_some_points(&self) -> bool {
        self.tests()
            .any(|i| self.nodes[i].got == Got::Pass && !self.nodes[i].only_extra)
    }

    /// What kept it from full marks, extra credit included: the deepest tests
    /// and parts that didn't pass with every point.
    fn missed(&self) -> Vec<String> {
        let short = |n: &Node| n.got != Got::Pass || n.score < n.max - EPSILON;
        (0..self.nodes.len())
            .filter(|&i| short(&self.nodes[i]))
            .filter(|&i| {
                !(0..self.nodes.len()).any(|o| o != i && self.inside(o, i) && short(&self.nodes[o]))
            })
            .map(|i| self.nodes[i].name())
            .collect()
    }

    /// The tests and parts a path names; none is a problem.
    fn hits(&self, pattern: &PartPath, problems: &mut Vec<Note>) -> Vec<usize> {
        let hits: Vec<usize> = (0..self.nodes.len())
            .filter(|&i| self.nodes[i].named && pattern.matches(&self.nodes[i].path))
            .collect();
        if hits.is_empty() {
            problems.push(self.nothing_called(pattern));
        }
        hits
    }

    fn nothing_called(&self, pattern: &PartPath) -> Note {
        let message = format!("no test or part is called {pattern}");
        let written = pattern.to_string();
        if written.contains('.')
            && let Ok(slashed) = PartPath::parse(&written.replace('.', "/"))
            && self
                .nodes
                .iter()
                .any(|n| n.named && slashed.matches(&n.path))
        {
            return Note::new(
                message,
                format!("part paths put `/` between ids: did you mean `{slashed}`?"),
            );
        }
        let names: Vec<String> = self
            .nodes
            .iter()
            .filter(|n| n.named)
            .map(Node::name)
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        match closest(&written, &names) {
            Some(near) => Note::new(message, format!("did you mean `{near}`?")),
            None => Note::new(
                message,
                "check it against the tests' ids: it may be a typo, or a test that was renamed",
            ),
        }
    }

    /// Under a result for each test, the tests and parts nothing listed.
    fn unlisted(&self, each: &[(PartPath, Outcome)]) -> Vec<Note> {
        let leaf = |i: usize| i + 1 >= self.nodes.len() || !self.inside(i + 1, i);
        let listed = |i: usize| {
            let node = &self.nodes[i];
            node.named
                && each.iter().any(|(p, _)| {
                    let n = p.segments().len();
                    n <= node.path.len() && p.matches(&node.path[..n])
                })
        };
        let mut notes = Vec::new();
        for test in self.tests() {
            let mine: Vec<usize> = (test..self.nodes.len())
                .take_while(|&i| self.inside(i, test))
                .filter(|&i| leaf(i))
                .collect();
            let left: Vec<usize> = mine.iter().copied().filter(|&i| !listed(i)).collect();
            let name = self.nodes[test].name();
            if left.is_empty() {
                continue;
            }
            notes.push(if !self.nodes[test].named {
                Note::new(
                    format!("{name} isn't listed"),
                    "it has no id, so it can't be listed: give it one, or add `unlisted: ignore`",
                )
            } else if left == mine {
                Note::new(
                    format!("{name} isn't listed"),
                    format!(
                        "add `{name}: pass` or `{name}: fail` under `expect:`, \
                         or `unlisted: ignore` to leave it out"
                    ),
                )
            } else {
                let left: Vec<String> = left.iter().map(|&i| self.nodes[i].name()).collect();
                Note::new(
                    format!("not listed: {}", left.join(", ")),
                    "listing a part doesn't cover the parts beside it: list these too, \
                     or add `unlisted: ignore`",
                )
            });
        }
        notes
    }
}

fn slash(test: &str, id: &str) -> Note {
    Note::new(
        format!("test {test}: the id `{id}` has a `/`, which `validation:` puts between ids"),
        "rename it without `/` (dots are fine, like `q2.1`)",
    )
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use serde::Deserialize;
    use serde_yaml::Value;

    use super::*;
    use crate::recipe::assignment::ArchivePath;
    use crate::recipe::problem::ParseError;

    fn testdata(file: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("testdata/samples")
            .join(file)
    }

    fn folder(written: &str) -> Folder {
        let bare = written.trim_start_matches("./");
        Folder::new(ArchivePath::try_from(bare.to_owned()).unwrap())
    }

    /// A run's results in results/<suite>/, by file stem (`samples-with-bonus`).
    fn results(suite: &str, stem: &str) -> Results {
        let path = testdata(&format!("results/{suite}/{stem}.yaml"));
        let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
        let mut value: Value = serde_yaml::from_str(&text).unwrap();
        // The handoff's copies leave out each test's visibility, which judging never reads.
        for test in value["tests"].as_sequence_mut().unwrap() {
            test.as_mapping_mut()
                .unwrap()
                .entry("visibility".into())
                .or_insert(Value::Mapping(Default::default()));
        }
        serde_yaml::from_value(value).unwrap_or_else(|e| panic!("{path:?}: {e}"))
    }

    fn stem(f: &Folder) -> String {
        f.as_str().replace('/', "-")
    }

    #[derive(Debug, Deserialize)]
    struct Doc {
        validation: Option<Validation>,
    }

    /// `validation:` with `entries`, or the rendered message when it doesn't parse.
    fn parse(entries: &Value) -> Result<Vec<Sample>, String> {
        let src = serde_yaml::to_string(&serde_yaml::Mapping::from_iter([(
            "validation".into(),
            entries.clone(),
        )]))
        .unwrap();
        serde_yaml::from_str::<Doc>(&src)
            .map(|d| d.validation.map(|v| v.0).unwrap_or_default())
            .map_err(|e| ParseError::from_yaml(&src, &e).render("assignment.yml"))
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Case {
        suite: String,
        #[serde(default)]
        sample: Option<Value>,
        #[serde(default)]
        implied: Option<String>,
        #[serde(default)]
        results: Option<String>,
        #[serde(default)]
        run: Option<Value>,
        says: Vec<String>,
        #[serde(default)]
        warns: Vec<String>,
    }

    fn said(found: &[String], want: &[String], what: &str, case: &str) {
        assert_eq!(found.len(), want.len(), "{case}: {what}: {found:#?}");
        for (found, want) in found.iter().zip(want) {
            assert!(
                found.contains(want.as_str()),
                "{case}: {what}: {want:?} not in {found:?}"
            );
        }
    }

    #[test]
    fn each_sample_is_judged_as_the_cases_say() {
        let text = std::fs::read_to_string(testdata("samples-cases.yaml")).unwrap();
        let cases: Vec<Case> = serde_yaml::from_str(&text).unwrap();
        assert!(cases.len() >= 35, "{}", cases.len());
        for case in cases {
            let name = format!(
                "{} {:?}",
                case.suite,
                case.sample
                    .as_ref()
                    .map(serde_yaml::to_string)
                    .or(case.implied.clone().map(Ok))
            );
            let sample = match (&case.sample, &case.implied) {
                (Some(entry), None) => match parse(&Value::Sequence(vec![entry.clone()])) {
                    Ok(mut s) => s.remove(0),
                    Err(message) => {
                        said(&[message], &case.says, "says", &name);
                        continue;
                    }
                },
                (None, Some(f)) => Sample::implied_starter(folder(f)),
                _ => panic!("{name}: a case has `sample` or `implied`"),
            };
            let got = results(
                &case.suite,
                case.results.as_deref().unwrap_or(&stem(&sample.folder)),
            );
            let run = match &case.run {
                None => Run::Ran(&got),
                Some(Value::String(s)) if s == "accepted" => Run::Accepted,
                Some(Value::Mapping(m)) => match m.iter().next() {
                    Some((k, Value::String(v))) if k == "refused" => Run::Refused(v),
                    Some((k, Value::String(v))) if k == "disagreed" => Run::Disagreed(v),
                    _ => panic!("{name}: run {m:?}"),
                },
                Some(other) => panic!("{name}: run {other:?}"),
            };
            let judged = judge_sample(&sample, &run);
            let text = |notes: &[Note]| notes.iter().map(ToString::to_string).collect::<Vec<_>>();
            said(&text(&judged.problems), &case.says, "says", &name);
            said(&text(&judged.warnings), &case.warns, "warns", &name);
        }
    }

    #[derive(Debug, Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Check {
        name: String,
        suite: String,
        #[serde(default)]
        validation: Option<Value>,
        #[serde(default)]
        from: Option<String>,
        starter: bool,
        #[serde(default)]
        starter_results: Option<String>,
        errors: Vec<String>,
        warnings: Vec<String>,
        reference: Option<String>,
        #[serde(default)]
        samples: Option<Vec<String>>,
    }

    #[test]
    fn whole_validations_are_judged_as_the_checks_say() {
        let text = std::fs::read_to_string(testdata("checks.yaml")).unwrap();
        let checks: Vec<Check> = serde_yaml::from_str(&text).unwrap();
        assert!(checks.len() >= 8, "{}", checks.len());
        for check in checks {
            let name = check.name.as_str();
            let listed = match (&check.validation, &check.from) {
                (Some(v), None) => Some(Validation(
                    parse(v).unwrap_or_else(|e| panic!("{name}: {e}")),
                )),
                (None, Some(file)) => {
                    let text = std::fs::read_to_string(testdata(file)).unwrap();
                    serde_yaml::from_str::<Doc>(&text).unwrap().validation
                }
                (None, None) => None,
                _ => panic!("{name}: `validation` or `from`, not both"),
            };
            let folders = Folders {
                solution: Some(folder("solution")),
                starter: check.starter.then(|| folder("starter")),
            };
            let samples = samples(listed.as_ref(), &folders);
            if let Some(want) = &check.samples {
                let got: Vec<String> = samples.iter().map(|s| s.folder.to_string()).collect();
                assert_eq!(&got, want, "{name}");
            }
            let all: Vec<Results> = samples
                .iter()
                .map(|s| match (&check.starter_results, s.implied) {
                    (Some(stem), true) => results(&check.suite, stem),
                    _ => results(&check.suite, &stem(&s.folder)),
                })
                .collect();
            let runs: Vec<(&Sample, Run)> = samples
                .iter()
                .zip(&all)
                .map(|(s, r)| (s, Run::Ran(r)))
                .collect();
            let report = judge(&runs, folders.solution.as_ref());
            let mut errors: Vec<String> = report.problems.iter().map(ToString::to_string).collect();
            let mut warnings = Vec::new();
            for judged in &report.samples {
                errors.extend(
                    judged
                        .problems
                        .iter()
                        .map(|n| format!("{}: {n}", judged.folder)),
                );
                warnings.extend(
                    judged
                        .warnings
                        .iter()
                        .map(|n| format!("{}: {n}", judged.folder)),
                );
            }
            warnings.extend(report.warnings.iter().map(ToString::to_string));
            said(&errors, &check.errors, "errors", name);
            said(&warnings, &check.warnings, "warnings", name);
            assert_eq!(report.passed(), check.errors.is_empty(), "{name}");
            let reference = report.reference.map(|i| samples[i].folder.to_string());
            assert_eq!(reference, check.reference, "{name}");
        }
    }

    fn sample(entry: &str) -> Sample {
        parse(&serde_yaml::from_str(&format!("[{entry}]")).unwrap())
            .unwrap()
            .remove(0)
    }

    fn problems(sample: &Sample, results: &Results) -> Vec<String> {
        judge_sample(sample, &Run::Ran(results))
            .problems
            .iter()
            .map(|n| n.message.clone())
            .collect()
    }

    #[test]
    fn a_new_test_has_to_be_listed() {
        let mut found = results("subspaces", "samples-rref-changes-input");
        let mut det = found.tests[0].clone();
        det.id = Some("det-fractions".into());
        det.node = "tests/test_linalg.py::test_det_fractions".into();
        det.items[0].id = "det-fractions".into();
        found.tests.push(det);
        let s = sample("{path: x, expect: {det: pass, cramer: pass, subspaces: fail}}");
        assert_eq!(problems(&s, &found), ["det-fractions isn't listed"]);
    }

    #[test]
    fn a_test_without_an_id_can_be_checked_but_not_named() {
        let mut found = results("sorting", "solution");
        found.tests[0].id = None;
        found.tests[0].items[0].id = "sorts".into();
        let node = found.tests[0].node.clone();
        assert_eq!(problems(&sample("{path: x}"), &found), Vec::<String>::new());
        let s = sample("{path: x, expect: {empty: pass, key: pass, pure: pass}}");
        assert_eq!(problems(&s, &found), [format!("{node} isn't listed")]);
        let s = sample("{path: x, expect: {'*': pass}, unlisted: ignore}");
        assert_eq!(problems(&s, &found), Vec::<String>::new());
        found.tests[0].status = Status::Fail;
        assert_eq!(
            problems(&sample("{path: x}"), &found),
            [format!("{node}: expected pass, got fail")]
        );
    }

    #[test]
    fn a_skipped_test_is_neither() {
        let mut found = results("sorting", "solution");
        found.tests[0].status = Status::Skip;
        for expect in ["pass", "fail"] {
            let s = sample(&format!("{{path: x, expect: {expect}}}"));
            assert!(problems(&s, &found).contains(&format!("sort: expected {expect}, got skip")));
        }
    }

    #[test]
    fn a_test_that_failed_fails_though_its_one_item_passed() {
        let mut found = results("sorting", "solution");
        found.tests[1].status = Status::Error;
        assert_eq!(
            problems(&sample("{path: x}"), &found),
            ["empty: expected pass, got fail"]
        );
    }

    #[test]
    fn ids_with_slashes_are_the_tests_problem() {
        let mut found = results("sorting", "solution");
        found.tests[2].id = Some("key/by".into());
        found.tests[2].items[0].id = "key/by".into();
        let s = Sample::solution(folder("solution"));
        let report = judge(&[(&s, Run::Ran(&found))], None);
        assert!(!report.passed());
        assert_eq!(report.problems.len(), 1, "{:?}", report.problems);
        let said = report.problems[0].to_string();
        assert!(
            said.contains("the id `key/by` has a `/`") && said.contains("help: rename it"),
            "{said}"
        );
    }

    #[test]
    fn samples_that_dont_run_are_left_out_of_the_warnings() {
        let s = Sample::solution(folder("solution"));
        let refused = judge(
            &[(&s, Run::Refused("sorts.py is required"))],
            Some(&s.folder),
        );
        assert!(!refused.passed());
        assert!(refused.warnings.is_empty(), "{:?}", refused.warnings);
        assert_eq!(refused.reference, Some(0));
        let cant = results("sorting", "samples-syntax-error");
        let report = judge(&[(&s, Run::Ran(&cant))], None);
        assert!(
            report.warnings.is_empty() && report.reference.is_none(),
            "{report:?}"
        );
    }

    #[test]
    fn long_lists_are_cut_short() {
        let names: Vec<String> = (1..=7).map(|i| format!("t{i}")).collect();
        assert_eq!(some(&names[..5]), "t1, t2, t3, t4, t5");
        assert_eq!(some(&names), "t1, t2, t3, t4, t5 and 2 more");
    }

    #[test]
    fn a_listed_starter_isnt_implied_again() {
        let listed = Validation(vec![sample("{path: starter, expect: fail}")]);
        let folders = Folders {
            solution: Some(folder("solution")),
            starter: Some(folder("starter")),
        };
        let got = samples(Some(&listed), &folders);
        assert_eq!(got.len(), 1);
        assert!(!got[0].implied);
        assert!(samples(None, &Folders::default()).is_empty());
        let empty = Validation(Vec::new());
        assert_eq!(samples(Some(&empty), &folders).len(), 2);
    }
}
