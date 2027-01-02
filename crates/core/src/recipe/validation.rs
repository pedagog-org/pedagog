//! `validation:` in `assignment.yml`: the sample submissions an upload runs
//! the tests on, and what each should get (`2027-01-01-validation-samples.md`).
//! [`crate::samples`] judges them.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Deserializer};
use serde_yaml::Value;

use super::assignment::ArchivePath;
use super::problem::{checked, closest, problem, scalar};

/// The samples, in the order written. An empty list is the same as none.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "Vec<Sample>")]
pub struct Validation(pub Vec<Sample>);

impl TryFrom<Vec<Sample>> for Validation {
    type Error = String;

    fn try_from(samples: Vec<Sample>) -> Result<Self, Self::Error> {
        let mut seen = HashSet::new();
        for s in &samples {
            if !seen.insert(s.folder.as_str()) {
                return Err(problem(
                    &format!("{} is listed twice", s.folder),
                    "keep one entry for each folder, with everything it should get",
                ));
            }
        }
        Ok(Validation(samples))
    }
}

/// A folder of the assignment that is a sample, shown as `./samples/x/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder(ArchivePath);

impl Folder {
    pub fn new(path: ArchivePath) -> Self {
        Folder(path)
    }

    /// The folder inside the archive, without `./` or a trailing `/`.
    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    fn parse(written: &str) -> Result<Self, String> {
        let bare = written.strip_prefix("./").unwrap_or(written);
        ArchivePath::try_from(bare.to_owned())
            .map(Folder)
            .map_err(|_| {
                problem(
                    &format!("`{written}` isn't a folder of the assignment"),
                    "write a folder inside the upload, like `./samples/broken-extra/`",
                )
            })
    }
}

impl fmt::Display for Folder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "./{}/", self.0)
    }
}

/// A test or part, named by ids joined with `/`; `*` is any one id.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PartPath(Vec<String>);

impl PartPath {
    pub fn segments(&self) -> &[String] {
        &self.0
    }

    pub fn parse(written: &str) -> Result<Self, String> {
        let segments: Vec<String> = written.split('/').map(str::to_owned).collect();
        if segments.iter().any(String::is_empty) {
            return Err(problem(
                &format!("`{written}` isn't a test or part"),
                "write a test's id, then its parts' ids, joined by `/`, like `cramer/two/shape`",
            ));
        }
        if let Some(s) = segments.iter().find(|s| s.contains('*') && *s != "*") {
            return Err(problem(
                &format!("`{written}` has `*` inside the id `{s}`"),
                "`*` stands for a whole id, like `subspaces/bases/*/null`",
            ));
        }
        Ok(PartPath(segments))
    }

    /// Whether this names `path` (each id, or `*`, in its place).
    pub fn matches(&self, path: &[String]) -> bool {
        self.0.len() == path.len() && self.0.iter().zip(path).all(|(a, b)| a == "*" || a == b)
    }
}

impl fmt::Display for PartPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.join("/"))
    }
}

/// What a test or part does: passes or fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail,
}

impl Outcome {
    pub fn opposite(self) -> Self {
        match self {
            Outcome::Pass => Outcome::Fail,
            Outcome::Fail => Outcome::Pass,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Outcome::Pass => "pass",
            Outcome::Fail => "fail",
        }
    }
}

/// What a sample should get.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expect {
    /// Everything passes, or everything fails (with `except`, the opposite).
    All(Outcome),
    /// The tests can't run, such as with a syntax error.
    CannotRun,
    /// The `submission:` rules refuse it; no tests run.
    CannotSubmit,
    /// A result for each test or part, in the order written.
    Each(Vec<(PartPath, Outcome)>),
    /// The implied starter: it only has to run (never written).
    Runs,
}

/// `<score>/<total>`, as the results' summary has them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Score {
    pub score: f64,
    pub total: f64,
}

impl fmt::Display for Score {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.score, self.total)
    }
}

impl<'de> Deserialize<'de> for Score {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        checked(deserializer, |value| {
            let written = scalar(&value);
            let number = |s: &str| s.trim().parse::<f64>().ok().filter(|n| *n >= 0.0);
            match written.split_once('/') {
                Some((s, t)) if number(s).is_some() && number(t).is_some() => Ok(Score {
                    score: number(s).unwrap_or_default(),
                    total: number(t).unwrap_or_default(),
                }),
                None if number(&written).is_some() => Err(problem(
                    &format!("`score: {written}` has no total"),
                    &format!("write the score and the total, like `score: {written}/100`"),
                )),
                _ => Err(problem(
                    &format!("`score: {written}` isn't a score and a total"),
                    "write it like `score: 100/100` (or `score: 105/100` with a bonus)",
                )),
            }
        })
    }
}

/// `unlisted:`: what a test left out of a result for each test does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Unlisted {
    #[default]
    Error,
    Ignore,
}

/// `submission_rules:`: whether the sample goes through the `submission:` rules.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RulesCheck {
    #[default]
    Check,
    Ignore,
}

/// One entry of `validation:`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "RawSample")]
pub struct Sample {
    pub folder: Folder,
    pub expect: Expect,
    /// Tests or parts that do the opposite of `expect` (`pass` or `fail` only).
    pub except: Vec<PartPath>,
    pub score: Option<Score>,
    pub unlisted: Unlisted,
    pub submission_rules: RulesCheck,
    /// Added by pedagog (the starter, when it isn't listed), not written.
    pub implied: bool,
}

impl Sample {
    /// What pedagog runs when `validation:` is left out: the solution, expected to pass.
    pub fn solution(folder: Folder) -> Self {
        Sample {
            folder,
            expect: Expect::All(Outcome::Pass),
            except: Vec::new(),
            score: None,
            unlisted: Unlisted::Error,
            submission_rules: RulesCheck::Check,
            implied: false,
        }
    }

    /// The starter when `validation:` doesn't list it: it only has to run.
    pub fn implied_starter(folder: Folder) -> Self {
        Sample {
            expect: Expect::Runs,
            implied: true,
            ..Sample::solution(folder)
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSample {
    path: RawFolder,
    #[serde(default)]
    expect: Option<RawExpect>,
    #[serde(default)]
    except: Option<Vec<RawPartPath>>,
    #[serde(default)]
    score: Option<Score>,
    #[serde(default)]
    unlisted: Option<Unlisted>,
    #[serde(default)]
    submission_rules: RulesCheck,
}

struct RawFolder(Folder);

impl<'de> Deserialize<'de> for RawFolder {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        checked(deserializer, |value| match value {
            Value::String(s) => Folder::parse(&s).map(RawFolder),
            other => Err(problem(
                &format!("`path: {}` isn't a folder", scalar(&other)),
                "write a folder inside the upload, like `path: ./samples/broken-extra/`",
            )),
        })
    }
}

struct RawPartPath(PartPath);

impl<'de> Deserialize<'de> for RawPartPath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        checked(deserializer, |value| part_path(&value).map(RawPartPath))
    }
}

fn part_path(value: &Value) -> Result<PartPath, String> {
    match value {
        Value::String(_) | Value::Number(_) | Value::Bool(_) => PartPath::parse(&scalar(value)),
        other => Err(problem(
            &format!("`{}` isn't a test or part", scalar(other)),
            "write a test's id, then its parts' ids, joined by `/`, like `cramer/two/shape`",
        )),
    }
}

struct RawExpect(Expect);

const EXPECT_WORDS: [&str; 4] = ["pass", "fail", "cannot_run", "cannot_submit"];
const EXPECT_HELP: &str = "write `pass`, `fail`, `cannot_run`, `cannot_submit`, \
                           or a result for each test, like `expect: { sort: fail }`";

impl<'de> Deserialize<'de> for RawExpect {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        checked(deserializer, |value| expect(&value).map(RawExpect))
    }
}

fn expect(value: &Value) -> Result<Expect, String> {
    let map = match value {
        Value::String(word) => {
            return match word.as_str() {
                "pass" => Ok(Expect::All(Outcome::Pass)),
                "fail" => Ok(Expect::All(Outcome::Fail)),
                "cannot_run" => Ok(Expect::CannotRun),
                "cannot_submit" => Ok(Expect::CannotSubmit),
                _ => Err(problem(
                    &format!("`expect: {word}` isn't something a sample can get"),
                    &match closest(word, &EXPECT_WORDS) {
                        Some(near) => format!("did you mean `{near}`? ({EXPECT_HELP})"),
                        None => EXPECT_HELP.to_owned(),
                    },
                )),
            };
        }
        Value::Mapping(map) => map,
        other => {
            return Err(problem(
                &format!(
                    "`expect: {}` isn't something a sample can get",
                    scalar(other)
                ),
                EXPECT_HELP,
            ));
        }
    };
    if map.is_empty() {
        return Err(problem(
            "`expect:` lists no tests",
            "give a result for each test, like `expect: { sort: fail }`, or write `expect: pass`",
        ));
    }
    let mut each = Vec::new();
    for (name, result) in map {
        let path = part_path(name)?;
        let outcome = match result.as_str() {
            Some("pass") => Outcome::Pass,
            Some("fail") => Outcome::Fail,
            _ => {
                return Err(problem(
                    &format!("`{path}: {}` isn't a result", scalar(result)),
                    &format!("write `{path}: pass` or `{path}: fail`"),
                ));
            }
        };
        each.push((path, outcome));
    }
    Ok(Expect::Each(each))
}

impl TryFrom<RawSample> for Sample {
    type Error = String;

    fn try_from(raw: RawSample) -> Result<Self, Self::Error> {
        let folder = raw.path.0;
        let expect = raw.expect.map_or(Expect::All(Outcome::Pass), |e| e.0);
        let except: Vec<PartPath> = raw
            .except
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.0)
            .collect();
        let written = match &expect {
            Expect::All(o) => o.word(),
            Expect::CannotRun => "cannot_run",
            Expect::CannotSubmit => "cannot_submit",
            Expect::Each(_) | Expect::Runs => "a result for each test",
        };
        let all = matches!(expect, Expect::All(_));
        if !all && !except.is_empty() {
            return Err(problem(
                &format!(
                    "{folder}: `except` goes with `expect: pass` or `expect: fail`, not {written}"
                ),
                &match expect {
                    Expect::Each(_) => {
                        "give the excepted tests their own results under `expect:`".to_owned()
                    }
                    _ => "remove `except:`".to_owned(),
                },
            ));
        }
        if raw.unlisted.is_some() && !matches!(expect, Expect::Each(_)) {
            return Err(problem(
                &format!(
                    "{folder}: `unlisted` goes with a result for each test, not `expect: {written}`"
                ),
                "remove `unlisted:`, or give a result for each test, like `expect: { sort: fail }`",
            ));
        }
        let runs = !matches!(expect, Expect::CannotRun | Expect::CannotSubmit);
        if raw.score.is_some() && !runs {
            return Err(problem(
                &format!("{folder}: a sample that can't run has no score (`expect: {written}`)"),
                "remove `score:`",
            ));
        }
        if expect == Expect::CannotSubmit && raw.submission_rules == RulesCheck::Ignore {
            return Err(problem(
                &format!(
                    "{folder}: `expect: cannot_submit` checks the submission rules, \
                     but `submission_rules: ignore` skips them"
                ),
                "remove `submission_rules: ignore`, or expect something else of it",
            ));
        }
        Ok(Sample {
            folder,
            expect,
            except,
            score: raw.score,
            unlisted: raw.unlisted.unwrap_or_default(),
            submission_rules: raw.submission_rules,
            implied: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::problem::ParseError;

    #[derive(Debug, Deserialize)]
    struct Doc {
        validation: Validation,
    }

    fn parse(src: &str) -> Result<Validation, String> {
        serde_yaml::from_str::<Doc>(src)
            .map(|d| d.validation)
            .map_err(|e| ParseError::from_yaml(src, &e).render("assignment.yml"))
    }

    #[test]
    fn the_plans_example_parses() {
        let v = parse(
            "validation:
  - path: ./solution/
    expect: pass
    score: 100/100
  - path: ./samples/broken-extra/
    except: [key, subspaces/bases/*/null, q2.1]
    score: 100/110
  - path: ./starter/
    expect: { sort: fail, cramer/two: pass, 3: fail }
    unlisted: ignore
  - path: samples/syntax-error
    expect: cannot_run
  - path: ./samples/missing-file/
    expect: cannot_submit
  - path: ./samples/partial/
    submission_rules: ignore
",
        )
        .unwrap();
        let s = &v.0;
        assert_eq!(s.len(), 6);
        assert_eq!(s[0].folder.to_string(), "./solution/");
        assert_eq!(
            s[0].score,
            Some(Score {
                score: 100.0,
                total: 100.0
            })
        );
        assert_eq!(s[1].expect, Expect::All(Outcome::Pass));
        let except: Vec<String> = s[1].except.iter().map(ToString::to_string).collect();
        assert_eq!(except, ["key", "subspaces/bases/*/null", "q2.1"]);
        let Expect::Each(each) = &s[2].expect else {
            panic!("{:?}", s[2].expect)
        };
        let each: Vec<String> = each
            .iter()
            .map(|(p, o)| format!("{p}: {}", o.word()))
            .collect();
        assert_eq!(each, ["sort: fail", "cramer/two: pass", "3: fail"]);
        assert_eq!(s[2].unlisted, Unlisted::Ignore);
        assert_eq!(s[3].folder.as_str(), "samples/syntax-error");
        assert_eq!(s[3].expect, Expect::CannotRun);
        assert_eq!(s[4].expect, Expect::CannotSubmit);
        assert_eq!(s[5].submission_rules, RulesCheck::Ignore);
    }

    #[test]
    fn mistakes_say_what_where_and_how_to_fix_them() {
        let cases = [
            ("- expect: pass", "`path` is missing", "add `path:`"),
            (
                "- { path: ./s/, exept: [key] }",
                "unknown key `exept`",
                "did you mean `except`?",
            ),
            (
                "- { path: ./s/, expect: passes }",
                "`expect: passes` isn't something",
                "write `pass`, `fail`",
            ),
            (
                "- { path: ./s/, expect: cannot-run }",
                "`expect: cannot-run`",
                "did you mean `cannot_run`?",
            ),
            (
                "- { path: ./s/, expect: { sort: ok } }",
                "`sort: ok` isn't a result",
                "write `sort: pass` or `sort: fail`",
            ),
            (
                "- { path: ./s/, expect: {} }",
                "`expect:` lists no tests",
                "a result for each test",
            ),
            (
                "- { path: ./s/, unlisted: ignore }",
                "./s/: `unlisted` goes with a result for each test",
                "remove `unlisted:`",
            ),
            (
                "- { path: ./s/, expect: { a: pass }, unlisted: maybe }",
                "`maybe` isn't one of the values",
                "write `error` or `ignore`",
            ),
            (
                "- { path: ./s/, expect: cannot_run, score: 0/100 }",
                "a sample that can't run has no score",
                "remove `score:`",
            ),
            (
                "- { path: ./s/, expect: cannot_submit, score: 0/100 }",
                "a sample that can't run has no score",
                "remove `score:`",
            ),
            (
                "- { path: ./s/, expect: cannot_run, except: [a] }",
                "`except` goes with `expect: pass` or `expect: fail`",
                "remove `except:`",
            ),
            (
                "- { path: ./s/, expect: { a: pass }, except: [b] }",
                "`except` goes with",
                "their own results under `expect:`",
            ),
            (
                "- { path: ./s/, expect: cannot_submit, submission_rules: ignore }",
                "skips them",
                "remove `submission_rules: ignore`",
            ),
            (
                "- { path: ./s/, submission_rules: skip }",
                "`skip` isn't one of the values",
                "`check` or `ignore`",
            ),
            (
                "- { path: ./s/, score: 100 }",
                "`score: 100` has no total",
                "`score: 100/100`",
            ),
            (
                "- { path: ./s/, score: all }",
                "`score: all` isn't a score and a total",
                "`score: 100/100`",
            ),
            (
                "- { path: ../elsewhere/ }",
                "`../elsewhere/` isn't a folder of the assignment",
                "a folder inside the upload",
            ),
            (
                "- { path: [a] }",
                "isn't a folder",
                "a folder inside the upload",
            ),
            (
                "- { path: ./s/, except: [cramer//two] }",
                "`cramer//two` isn't a test or part",
                "joined by `/`",
            ),
            (
                "- { path: ./s/, except: [bases/a*] }",
                "`*` inside the id `a*`",
                "a whole id",
            ),
            (
                "- { path: ./s/ }\n- { path: s }",
                "./s/ is listed twice",
                "one entry for each folder",
            ),
        ];
        for (entries, said, help) in cases {
            let err = parse(&format!("validation:\n{entries}\n")).unwrap_err();
            assert!(err.contains(said), "{entries}: {err}");
            assert!(
                err.contains(&format!("help: {}", help)) || err.contains(help),
                "{entries}: {err}"
            );
            assert!(
                err.contains("--> assignment.yml:"),
                "{entries}: no location in {err}"
            );
            assert!(
                !err.contains("invalid type") && !err.contains("unknown variant"),
                "{err}"
            );
        }
    }

    #[test]
    fn stars_match_one_id_each() {
        let p = PartPath::parse("subspaces/bases/*/null").unwrap();
        let path = |s: &str| s.split('/').map(str::to_owned).collect::<Vec<_>>();
        assert!(p.matches(&path("subspaces/bases/c/null")));
        assert!(!p.matches(&path("subspaces/bases/c/null/count")));
        assert!(!p.matches(&path("subspaces/bases/null")));
        assert!(PartPath::parse("q2.1").unwrap().matches(&path("q2.1")));
    }
}
