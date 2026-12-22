use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use super::network::NetworkSpec;
use super::platform::PlatformSpec;
use super::policy::AssignmentPolicy;
use super::primitives::{
    AssignmentId, Id, OsId, PackageRef, PackageVersion, Step, ToolchainRef, Versioned,
};
use super::session::{SessionSpec, SnapshotRules};
use super::submission::SubmissionRules;

#[derive(Debug, Deserialize)]
pub struct AssignmentYaml {
    pub id: AssignmentId,
    pub name: String,
    pub environment: Environment,
    #[serde(default)]
    pub testing: Option<Testing>,
    #[serde(default)]
    pub files: FileSources,
    /// Which files make up a submission (the platform decides where they come from).
    #[serde(default)]
    pub submission: SubmissionRules,
    /// When submissions are accepted: defaults a course can edit.
    #[serde(default)]
    pub policy: AssignmentPolicy,
    /// The `policy:` block under its old name: read in uploads stored before
    /// the rename (a rebuild), refused in new ones ([`AssignmentYaml::renamed`]).
    #[serde(default, rename = "assignment")]
    pub old_policy: Option<AssignmentPolicy>,
    /// Workspace only: how a session may reach out.
    #[serde(default)]
    pub session: Option<SessionSpec>,
    /// Workspace only: what snapshots leave out.
    #[serde(default)]
    pub snapshot: Option<SnapshotRules>,
}

impl AssignmentYaml {
    /// The policy block, under either name.
    pub fn policy_block(&self) -> &AssignmentPolicy {
        self.old_policy.as_ref().unwrap_or(&self.policy)
    }

    /// Blocks that only mean something with a session, set on a platform
    /// without one.
    pub fn session_problems(&self) -> Vec<String> {
        let kind = &self.environment.platform.kind;
        if kind.has_session() {
            return Vec::new();
        }
        [
            ("session", self.session.is_some()),
            ("snapshot", self.snapshot.is_some()),
        ]
        .into_iter()
        .filter(|(_, set)| *set)
        .map(|(block, _)| {
            format!(
                "`{block}:` applies only to workspace assignments; this one's platform is {kind}"
            )
        })
        .collect()
    }

    /// Why a new upload is refused for a block's old name.
    pub fn renamed(&self) -> Option<String> {
        self.old_policy.is_some().then(|| {
            "assignment: was renamed to `policy:`; rename the block and upload again".to_owned()
        })
    }
}

/// Where the archive keeps the directories baked into the image. Only the
/// sources are configurable; the image paths (`/pedagog/{starter,tests,solution}`)
/// are a fixed platform contract.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileSources {
    #[serde(default = "default_starter")]
    pub starter: ArchivePath,
    #[serde(default = "default_tests")]
    pub tests: ArchivePath,
    #[serde(default = "default_solution")]
    pub solution: ArchivePath,
}

impl Default for FileSources {
    fn default() -> Self {
        Self {
            starter: default_starter(),
            tests: default_tests(),
            solution: default_solution(),
        }
    }
}

fn default_starter() -> ArchivePath {
    ArchivePath("starter".to_owned())
}
fn default_tests() -> ArchivePath {
    ArchivePath("tests".to_owned())
}
fn default_solution() -> ArchivePath {
    ArchivePath("solution".to_owned())
}

#[allow(clippy::expect_used)]
static ARCHIVE_PATH_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)*$").expect("valid archive path pattern")
});

/// A directory inside the assignment archive: relative, without `.`/`..`
/// segments, and limited to plain path characters (it's written into COPY lines).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct ArchivePath(String);

impl ArchivePath {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ArchivePath {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        let trimmed = s.trim_end_matches('/');
        let ok = ARCHIVE_PATH_RE.is_match(trimmed)
            && trimmed.split('/').all(|seg| seg != "." && seg != "..");
        if ok {
            Ok(ArchivePath(trimmed.to_owned()))
        } else {
            Err(format!(
                "invalid archive path {s:?}: must be a relative directory inside the archive (letters, digits, '_', '.', '-', '/'; no '..')"
            ))
        }
    }
}

impl fmt::Display for ArchivePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How the assignment's tests run. The framework names a pedagog test helper
/// (`pytest:1` → the `pedagog-pytest:1` toolchain), which resolve adds as an
/// addon of the selected toolchain that declares it compatible. Written
/// `framework: c-cpp:1`, or `framework: { id: c-cpp:1, options: {…} }`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "RawTesting")]
pub struct Testing {
    pub framework: Versioned,
    /// The framework's own settings as YAML, passed to it unread as
    /// `/pedagog/framework.yaml`; `None` when the assignment sets none.
    pub options: Option<String>,
    pub isolation: Isolation,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTesting {
    framework: FrameworkSpec,
    #[serde(default)]
    isolation: Isolation,
}

impl TryFrom<RawTesting> for Testing {
    type Error = String;

    fn try_from(raw: RawTesting) -> Result<Self, Self::Error> {
        let options = raw
            .framework
            .options
            .map(|o| serde_yaml::to_string(&o))
            .transpose()
            .map_err(|e| format!("framework options: {e}"))?;
        Ok(Testing {
            framework: raw.framework.id,
            options,
            isolation: raw.isolation,
        })
    }
}

struct FrameworkSpec {
    id: Versioned,
    options: Option<serde_yaml::Mapping>,
}

// Hand-written rather than `#[serde(untagged)]`, which would replace the
// specific parse errors with "did not match any variant".
impl<'de> Deserialize<'de> for FrameworkSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct FrameworkVisitor;

        impl<'de> Visitor<'de> for FrameworkVisitor {
            type Value = FrameworkSpec;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(r#"a framework like "c-cpp:1", or a map with id and options"#)
            }

            fn visit_str<E: de::Error>(self, s: &str) -> Result<Self::Value, E> {
                Ok(FrameworkSpec {
                    id: Versioned::try_from(s.to_owned()).map_err(E::custom)?,
                    options: None,
                })
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Long {
                    id: Versioned,
                    #[serde(default)]
                    options: Option<serde_yaml::Mapping>,
                }
                let long = Long::deserialize(de::value::MapAccessDeserializer::new(map))?;
                Ok(FrameworkSpec {
                    id: long.id,
                    options: long.options,
                })
            }
        }

        deserializer.deserialize_any(FrameworkVisitor)
    }
}

impl Testing {
    /// The helper toolchain implementing this framework.
    pub fn helper(&self) -> Result<ToolchainRef, String> {
        Ok(ToolchainRef {
            id: Id::try_from(format!("{HELPER_PREFIX}{}", self.framework.id))?,
            version: self.framework.version.clone(),
        })
    }
}

/// Helper toolchain ids are the framework id with this prefix.
pub const HELPER_PREFIX: &str = "pedagog-";

/// Whether student code shares the test harness's process. Written
/// `process` / `in-process` everywhere: YAML, the launcher's flag, the database.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Deserialize,
    serde::Serialize,
    strum_macros::Display,
    strum_macros::EnumString,
)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum Isolation {
    /// Student code runs as `runner` in its own process; tests can't be read from it.
    #[default]
    Process,
    /// Student code runs inside the harness process (faster; can read the tests).
    InProcess,
}

#[derive(Debug, Deserialize)]
pub struct Environment {
    pub os: OsId,
    pub platform: PlatformSpec,
    #[serde(default)]
    pub toolchains: Vec<ToolchainSelection>,
    /// Packages from registries, apart from toolchains.
    #[serde(default)]
    pub packages: Vec<PackageSpec>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub network: NetworkSpec,
}

/// A pinned toolchain reference, optionally marked to install alongside other
/// versions of the same toolchain even if its recipe doesn't declare `coexist`.
/// Written `gdb:15`, or `gdb:15!` when marked.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct ToolchainPick {
    pub tc: ToolchainRef,
    pub allow_coexist: bool,
}

impl TryFrom<String> for ToolchainPick {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        let (raw, allow_coexist) = match s.strip_suffix('!') {
            Some(raw) => (raw.to_owned(), true),
            None => (s, false),
        };
        Ok(ToolchainPick {
            tc: ToolchainRef::try_from(raw)?,
            allow_coexist,
        })
    }
}

impl fmt::Display for ToolchainPick {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}{}",
            self.tc,
            if self.allow_coexist { "!" } else { "" }
        )
    }
}

/// A pinned toolchain plus the pinned addons chosen from its declared extras.
/// Written as `gcc:13+gdb:14+valgrind:3` or as a map with `id` (`gcc:13`,
/// `gcc:13!`), `allow_coexist` and `addons`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolchainSelection {
    pub parent: ToolchainPick,
    pub addons: Vec<ToolchainPick>,
}

impl TryFrom<&str> for ToolchainSelection {
    type Error = String;

    fn try_from(s: &str) -> Result<Self, Self::Error> {
        let mut picks = s.split('+').map(|part| {
            if part.is_empty() {
                return Err(format!("empty segment in toolchain {s:?}"));
            }
            ToolchainPick::try_from(part.to_owned())
        });
        // `split` always yields at least one item.
        let parent = picks
            .next()
            .unwrap_or_else(|| Err(format!("empty toolchain {s:?}")))?;
        Ok(ToolchainSelection {
            parent,
            addons: picks.collect::<Result<_, _>>()?,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSelection {
    id: String,
    /// The old spelling, refused with the new one.
    #[serde(default)]
    version: Option<serde_yaml::Value>,
    #[serde(default)]
    allow_coexist: bool,
    #[serde(default)]
    addons: Vec<ToolchainPick>,
}

impl TryFrom<RawSelection> for ToolchainSelection {
    type Error = String;

    fn try_from(raw: RawSelection) -> Result<Self, Self::Error> {
        if let Some(version) = raw.version {
            let version = match version {
                serde_yaml::Value::String(s) => s,
                other => serde_yaml::to_string(&other)
                    .unwrap_or_default()
                    .trim_end()
                    .to_owned(),
            };
            return Err(if raw.id.contains(':') {
                format!(
                    "`version:` is no longer a key: the version goes in the id (`id: {}`); remove `version:`",
                    raw.id
                )
            } else {
                format!(
                    "`version:` is no longer a key: write `id: {}:{version}`",
                    raw.id
                )
            });
        }
        let parent = ToolchainPick::try_from(raw.id)?;
        Ok(ToolchainSelection {
            parent: ToolchainPick {
                allow_coexist: parent.allow_coexist || raw.allow_coexist,
                ..parent
            },
            addons: raw.addons,
        })
    }
}

// Hand-written rather than `#[serde(untagged)]`, which would replace the
// specific shorthand parse error with "did not match any variant".
impl<'de> Deserialize<'de> for ToolchainSelection {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct SelectionVisitor;

        impl<'de> Visitor<'de> for SelectionVisitor {
            type Value = ToolchainSelection;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(
                    r#"a toolchain like "gcc:13+gdb:14", or a map with id, allow_coexist, addons"#,
                )
            }

            fn visit_str<E: de::Error>(self, s: &str) -> Result<Self::Value, E> {
                ToolchainSelection::try_from(s).map_err(E::custom)
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                let raw = RawSelection::deserialize(de::value::MapAccessDeserializer::new(map))?;
                ToolchainSelection::try_from(raw).map_err(de::Error::custom)
            }
        }

        deserializer.deserialize_any(SelectionVisitor)
    }
}

impl fmt::Display for ToolchainSelection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.parent)?;
        for addon in &self.addons {
            write!(f, "+{addon}")?;
        }
        Ok(())
    }
}

/// A package the assignment asks for: `vscode:ms-python.python@2025.6.1`,
/// `python:3.12/pypi:numpy@1.26.4`, or a map with `id`, `version` and
/// `toolchain`. A missing version or toolchain is reported when it's checked
/// against the recipes, with the ways to write it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageSpec {
    pub package: PackageRef,
    pub toolchain: Option<ToolchainRef>,
}

impl TryFrom<&str> for PackageSpec {
    type Error = String;

    fn try_from(s: &str) -> Result<Self, Self::Error> {
        let (toolchain, package) = match s.split_once('/') {
            Some((tc, package)) => {
                let tc = ToolchainRef::try_from(tc.to_owned())
                    .map_err(|e| format!("in {s:?}, the toolchain before '/': {e}"))?;
                (Some(tc), package)
            }
            None => (None, s),
        };
        Ok(PackageSpec {
            package: PackageRef::try_from(package.to_owned())?,
            toolchain,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPackage {
    id: String,
    #[serde(default)]
    version: Option<PackageVersion>,
    #[serde(default)]
    toolchain: Option<ToolchainRef>,
}

impl<'de> Deserialize<'de> for PackageSpec {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PackageVisitor;

        impl<'de> Visitor<'de> for PackageVisitor {
            type Value = PackageSpec;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(
                    r#"a package like "vscode:ms-python.python@2025.6.1", or a map with id, version, toolchain"#,
                )
            }

            fn visit_str<E: de::Error>(self, s: &str) -> Result<Self::Value, E> {
                PackageSpec::try_from(s).map_err(E::custom)
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                let raw = RawPackage::deserialize(de::value::MapAccessDeserializer::new(map))?;
                let mut package =
                    PackageRef::try_from(raw.id.clone()).map_err(de::Error::custom)?;
                if package.version.is_some() {
                    return Err(de::Error::custom(format!(
                        "id {:?}: give the version as `version:`, not after '@'",
                        raw.id
                    )));
                }
                package.version = raw.version;
                Ok(PackageSpec {
                    package,
                    toolchain: raw.toolchain,
                })
            }
        }

        deserializer.deserialize_any(PackageVisitor)
    }
}

impl fmt::Display for PackageSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(tc) = &self.toolchain {
            write!(f, "{tc}/")?;
        }
        self.package.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assignment(extra: &str) -> Result<AssignmentYaml, String> {
        let yaml = format!(
            "id: t\nname: T\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n{extra}"
        );
        serde_yaml::from_str(&yaml).map_err(|e| e.to_string())
    }

    #[test]
    fn session_and_snapshot_default_to_unset() {
        let a = assignment("").unwrap();
        assert!(a.session.is_none() && a.snapshot.is_none());
        assert!(a.session_problems().is_empty());
    }

    #[test]
    fn session_and_snapshot_parse_on_a_workspace() {
        let a = assignment(
            "session:\n  network:\n    mode: deny\n    allow:\n      - host: pypi.org\nsnapshot:\n  exclude: ['*.bin']\n",
        )
        .unwrap();
        assert_eq!(
            a.session.unwrap().network.to_string(),
            "deny by default; allow pypi.org (all ports)"
        );
        assert_eq!(a.snapshot.unwrap().exclude.sources(), ["*.bin"]);
    }

    #[test]
    fn session_and_snapshot_are_refused_without_a_session() {
        let yaml = "id: t\nname: T\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: upload\nsession: {}\nsnapshot:\n  exclude: [a]\n";
        let a: AssignmentYaml = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(
            a.session_problems(),
            [
                "`session:` applies only to workspace assignments; this one's platform is upload",
                "`snapshot:` applies only to workspace assignments; this one's platform is upload",
            ]
        );
    }

    #[test]
    fn a_bad_session_block_fails_the_file() {
        let err = assignment("session:\n  network:\n    mode: open\n").unwrap_err();
        assert!(err.contains("session.network"), "{err}");
    }

    #[test]
    fn file_sources_default_to_conventional_names() {
        let files = assignment("").unwrap().files;
        assert_eq!(
            [
                files.starter.as_str(),
                files.tests.as_str(),
                files.solution.as_str()
            ],
            ["starter", "tests", "solution"]
        );
    }

    #[test]
    fn file_sources_are_configurable_per_directory() {
        let files = assignment("files:\n  starter: src/\n  tests: grading/hidden\n")
            .unwrap()
            .files;
        assert_eq!(files.starter.as_str(), "src", "trailing slash trimmed");
        assert_eq!(files.tests.as_str(), "grading/hidden");
        assert_eq!(
            files.solution.as_str(),
            "solution",
            "unset keeps the default"
        );
    }

    #[test]
    fn file_sources_reject_escapes_and_odd_characters() {
        for bad in [
            "../secrets",
            "/abs",
            "a/../b",
            ".",
            "with space",
            "a\nRUN x",
            "",
        ] {
            assert!(
                ArchivePath::try_from(bad.to_owned()).is_err(),
                "{bad:?} should be rejected"
            );
        }
        assert!(assignment("files:\n  sources: x\n").is_err(), "unknown key");
    }

    #[test]
    fn the_policy_block_is_read_under_its_old_name_and_flagged() {
        let due = |a: &AssignmentYaml| a.policy_block().dates.due.map(String::from);
        let new = assignment("policy:\n  dates:\n    due: 2026-10-20T23:59:00Z\n").unwrap();
        assert_eq!(due(&new).as_deref(), Some("2026-10-20T23:59:00Z"));
        assert_eq!(new.renamed(), None);
        let old = assignment("assignment:\n  dates:\n    due: 2026-10-20T23:59:00Z\n").unwrap();
        assert_eq!(due(&old), due(&new), "a stored upload reads as it did");
        assert!(
            old.renamed().unwrap().contains("renamed to `policy:`"),
            "a new upload is told the new name"
        );
        assert_eq!(
            assignment("").unwrap().policy_block(),
            &AssignmentPolicy::default()
        );
    }

    #[test]
    fn testing_is_optional() {
        assert!(assignment("").unwrap().testing.is_none());
    }

    #[test]
    fn testing_defaults_to_process_isolation_and_maps_to_helper() {
        let t = assignment("testing:\n  framework: pytest:1\n")
            .unwrap()
            .testing
            .unwrap();
        assert_eq!(t.isolation, Isolation::Process);
        assert_eq!(t.helper().unwrap().to_string(), "pedagog-pytest:1");
    }

    fn framework(yaml: &str) -> Result<Testing, String> {
        assignment(&format!("testing:\n  framework: {yaml}\n"))
            .map(|a| a.testing.unwrap())
            .map_err(|e| e.to_string())
    }

    #[test]
    fn the_framework_takes_a_short_and_a_long_form() {
        let short = framework("c-cpp:1").unwrap();
        assert_eq!(short.framework.to_string(), "c-cpp:1");
        assert_eq!(short.options, None);
        let long = framework("{ id: c-cpp:1 }").unwrap();
        assert_eq!(long, short);
        let with = framework(
            "\n    id: c-cpp:1\n    options:\n      language: c++20\n      defaults: { stack_mb: 64 }\n",
        )
        .unwrap();
        assert_eq!(with.helper().unwrap().to_string(), "pedagog-c-cpp:1");
        assert_eq!(
            with.options.as_deref(),
            Some("language: c++20\ndefaults:\n  stack_mb: 64\n"),
            "kept as written, in order"
        );
        assert_eq!(
            framework("{ id: c-cpp:1, options: {} }")
                .unwrap()
                .options
                .as_deref(),
            Some("{}\n")
        );
    }

    #[test]
    fn the_long_form_refuses_what_it_doesnt_know() {
        let err = framework("{ id: c-cpp:1, option: {} }").unwrap_err();
        assert!(err.contains("unknown field `option`"), "{err}");
        let err = framework("{ id: c-cpp:1, version: \"1\" }").unwrap_err();
        assert!(err.contains("unknown field `version`"), "{err}");
        let err = framework("{ id: c-cpp }").unwrap_err();
        assert!(err.contains("must include a version"), "{err}");
        let err = framework("{ id: c-cpp:1, options: [a] }").unwrap_err();
        assert!(err.contains("expected a YAML mapping"), "{err}");
        assert!(framework("{ options: {} }").is_err(), "id required");
    }

    #[test]
    fn testing_accepts_in_process_and_rejects_unknown_keys() {
        let t = assignment("testing:\n  framework: pytest:1\n  isolation: in-process\n")
            .unwrap()
            .testing
            .unwrap();
        assert_eq!(t.isolation, Isolation::InProcess);
        assert!(assignment("testing:\n  framework: pytest:1\n  isolate: process\n").is_err());
        assert!(
            assignment("testing:\n  framework: pytest\n").is_err(),
            "version required"
        );
    }

    fn selections(yaml: &str) -> Result<Vec<ToolchainSelection>, String> {
        serde_yaml::from_str(yaml).map_err(|e| e.to_string())
    }

    #[test]
    fn shorthand_parent_only() {
        let s = selections("[gcc:12]").unwrap();
        assert_eq!(s[0].to_string(), "gcc:12");
        assert!(s[0].addons.is_empty());
    }

    #[test]
    fn shorthand_with_addons_including_same_addon_twice() {
        let s = selections("- gcc:13+gdb:14+valgrind:3.22+gdb:15\n").unwrap();
        assert_eq!(s[0].parent.to_string(), "gcc:13");
        let addons: Vec<String> = s[0].addons.iter().map(ToString::to_string).collect();
        assert_eq!(addons, ["gdb:14", "valgrind:3.22", "gdb:15"]);
    }

    #[test]
    fn bang_marks_allow_coexist_in_shorthand() {
        let s = selections("[gcc:13!+gdb:15!+valgrind:3]").unwrap();
        assert!(s[0].parent.allow_coexist);
        assert!(s[0].addons[0].allow_coexist);
        assert!(!s[0].addons[1].allow_coexist);
        assert_eq!(s[0].to_string(), "gcc:13!+gdb:15!+valgrind:3");
    }

    #[test]
    fn object_form_allow_coexist_and_marked_addons() {
        let marked = selections("[gcc:13!+gdb:15!]").unwrap();
        let object =
            selections("- id: gcc:13\n  allow_coexist: true\n  addons: [gdb:15!]\n").unwrap();
        assert_eq!(object, marked);
        let bang = selections("- { id: gcc:13!, addons: [gdb:15!] }\n").unwrap();
        assert_eq!(bang, marked, "a trailing ! is allow_coexist");
        let both = selections("- { id: gcc:13!, allow_coexist: true, addons: [gdb:15!] }\n");
        assert_eq!(both.unwrap(), marked);
    }

    #[test]
    fn misplaced_bang_is_rejected() {
        assert!(selections("[gcc:13!!]").is_err());
        assert!(selections("[gcc!:13]").is_err());
        assert!(selections("- id: gcc:13!!\n").is_err());
    }

    #[test]
    fn shorthand_equals_object_form() {
        let short = selections("[gcc:13+gdb:14]").unwrap();
        let object = selections("- id: gcc:13\n  addons: [gdb:14]\n").unwrap();
        assert_eq!(short, object);
    }

    #[test]
    fn the_old_version_key_says_how_to_write_it() {
        let err = selections("- id: python\n  version: \"3.12\"\n").unwrap_err();
        assert!(
            err.contains("`version:` is no longer a key: write `id: python:3.12`"),
            "{err}"
        );
        let err = selections("- { id: gcc, version: 13, addons: [gdb:14] }\n").unwrap_err();
        assert!(err.contains("write `id: gcc:13`"), "{err}");
        let err = selections("- { id: gcc:13, version: 13 }\n").unwrap_err();
        assert!(err.contains("remove `version:`"), "{err}");
    }

    #[test]
    fn shorthand_requires_versions() {
        let err = selections("[gcc:13+gdb]").unwrap_err();
        assert!(err.contains("must include a version"), "{err}");
        assert!(selections("[gcc+gdb:14]").is_err());
    }

    #[test]
    fn shorthand_rejects_empty_segments_and_bad_ids() {
        let err = selections("[gcc:13++gdb:14]").unwrap_err();
        assert!(err.contains("empty segment"), "{err}");
        assert!(selections("[gcc:13+]").is_err());
        assert!(selections("[GCC:13]").is_err());
    }

    #[test]
    fn object_form_rejects_unknown_keys_and_missing_version() {
        assert!(selections("- id: gcc:13\n  adons: [gdb:14]\n").is_err());
        let err = selections("- id: gcc\n").unwrap_err();
        assert!(err.contains("must include a version"), "{err}");
    }

    fn packages(yaml: &str) -> Result<Vec<PackageSpec>, String> {
        serde_yaml::from_str(yaml).map_err(|e| e.to_string())
    }

    #[test]
    fn packages_read_in_the_plans_three_forms() {
        let p = packages(
            "- vscode:ms-python.python@2025.6.1\n- python:3.12/pypi:numpy@1.26.4\n- { id: pypi:sympy, version: 1.13.3, toolchain: python:3.12 }\n",
        )
        .unwrap();
        assert_eq!(p[0].toolchain, None);
        assert_eq!(p[0].package.namespace.as_str(), "vscode");
        assert_eq!(p[1].toolchain.as_ref().unwrap().to_string(), "python:3.12");
        assert_eq!(p[1].package.to_string(), "pypi:numpy@1.26.4");
        assert_eq!(p[2].to_string(), "python:3.12/pypi:sympy@1.13.3");
        assert_eq!(
            p[2],
            PackageSpec::try_from("python:3.12/pypi:sympy@1.13.3").unwrap()
        );
    }

    #[test]
    fn packages_may_leave_out_the_version_and_toolchain_until_checked() {
        let p = packages("[vscode:ms-python.python, { id: pypi:numpy }]").unwrap();
        assert_eq!(p[0].package.version, None);
        assert_eq!(p[1].package.version, None);
        assert_eq!(p[1].toolchain, None);
    }

    #[test]
    fn bad_packages_say_what_is_wrong() {
        let err = packages("[python/pypi:numpy@1]").unwrap_err();
        assert!(err.contains("the toolchain before '/'"), "{err}");
        let err = packages("[numpy@1.26.4]").unwrap_err();
        assert!(err.contains("namespace"), "{err}");
        let err = packages("[{ id: \"pypi:numpy@1\" }]").unwrap_err();
        assert!(err.contains("give the version as `version:`"), "{err}");
        assert!(
            packages("[{ id: pypi:numpy, versoin: \"1\" }]").is_err(),
            "unknown key"
        );
        assert!(
            packages("[{ id: pypi:numpy, toolchain: python }]").is_err(),
            "toolchain version"
        );
    }

    #[test]
    fn packages_default_to_none() {
        let env: Environment =
            serde_yaml::from_str("os: ubuntu-22\nplatform:\n  kind: workspace\n").unwrap();
        assert!(env.packages.is_empty());
    }

    #[test]
    fn network_defaults_to_deny() {
        let yaml = "os: ubuntu-22\nplatform:\n  kind: workspace\n";
        let env: Environment = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(env.network, NetworkSpec::Deny { allow } if allow.is_empty()));
        assert!(env.toolchains.is_empty());
        assert!(env.steps.is_empty());
    }

    #[test]
    fn network_deny_with_allowlist() {
        let yaml = "\
os: ubuntu-22
platform:
  kind: workspace
network:
  mode: deny
  allow:
    - cidr: 10.0.0.0/8
    - host: mirror.internal
      ports: [80]
";
        let env: Environment = serde_yaml::from_str(yaml).unwrap();
        match env.network {
            NetworkSpec::Deny { allow } => assert_eq!(allow.len(), 2),
            NetworkSpec::Allow => panic!("expected deny"),
        }
    }

    #[test]
    fn network_deny_defaults_empty_allowlist() {
        let yaml = "os: ubuntu-22\nplatform:\n  kind: workspace\nnetwork:\n  mode: deny\n";
        let env: Environment = serde_yaml::from_str(yaml).unwrap();
        assert!(matches!(env.network, NetworkSpec::Deny { allow } if allow.is_empty()));
    }
}
