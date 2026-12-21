use std::cmp::Ordering;
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use super::id::Id;

const NAME_PATTERN: &str = r"^[A-Za-z0-9][A-Za-z0-9._-]*$";
const VERSION_PATTERN: &str = r"^[A-Za-z0-9][A-Za-z0-9.+!_-]*$";

#[allow(clippy::expect_used)]
static NAME_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(NAME_PATTERN).expect("valid package name pattern"));
#[allow(clippy::expect_used)]
static VERSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(VERSION_PATTERN).expect("valid package version pattern"));

/// A registry's namespace in package references (`vscode`, `pypi`).
pub type Namespace = Id;

/// A package's id inside its registry, as the registry writes it
/// (`ms-python.python`, `numpy`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct PackageName(String);

impl PackageName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PackageName {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if NAME_RE.is_match(&s) {
            Ok(PackageName(s))
        } else {
            Err(format!(
                "invalid package id {s:?}: letters, digits, '.', '_' and '-', starting with a letter or digit"
            ))
        }
    }
}

impl fmt::Display for PackageName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// One exact version of a package, in its registry's own terms
/// (`2025.6.1`, `0.3.3113`, `2.0.0rc1`). Compared as semver where it reads as
/// one ([`PackageVersion::semver`]).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct PackageVersion(String);

impl PackageVersion {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// As semver, with one or two numeric segments padded (`1.2` → `1.2.0`);
    /// `None` when it doesn't read as one.
    pub fn semver(&self) -> Option<semver::Version> {
        let s = self.0.as_str();
        let numeric = |part: &str| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit());
        let parts: Vec<&str> = s.split('.').collect();
        let padded = match parts.as_slice() {
            [a] if numeric(a) => format!("{a}.0.0"),
            [a, b] if numeric(a) && numeric(b) => format!("{a}.{b}.0"),
            _ => s.to_owned(),
        };
        semver::Version::parse(&padded).ok()
    }

    /// Whether it's in a registry's semver range (`^1.90.0`); `*` takes any
    /// version, and a range or version that doesn't read as semver takes none.
    pub fn satisfies(&self, range: &str) -> bool {
        match range.trim() {
            "*" => true,
            range => semver::VersionReq::parse(range)
                .is_ok_and(|req| self.semver().is_some_and(|v| req.matches(&v))),
        }
    }

    /// Newest first: semver versions by semver, then the rest by text.
    pub fn newest_first(a: &PackageVersion, b: &PackageVersion) -> Ordering {
        match (a.semver(), b.semver()) {
            (Some(x), Some(y)) => y.cmp(&x),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => b.0.cmp(&a.0),
        }
    }
}

// By text, so maps keyed by version list deterministically; for which is
// newer, see [`PackageVersion::newest_first`].
impl PartialOrd for PackageVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for PackageVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl TryFrom<String> for PackageVersion {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if VERSION_RE.is_match(&s) {
            Ok(PackageVersion(s))
        } else {
            Err(format!(
                "invalid package version {s:?}: one exact version, like \"1.26.4\""
            ))
        }
    }
}

impl fmt::Display for PackageVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// `<namespace>:<id>`, and `@<version>` when written: `vscode:ms-python.python@2025.6.1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PackageRef {
    pub namespace: Namespace,
    pub name: PackageName,
    pub version: Option<PackageVersion>,
}

impl PackageRef {
    /// `<namespace>:<id>`, without the version.
    pub fn key(&self) -> String {
        format!("{}:{}", self.namespace, self.name)
    }

    /// This package at `version`.
    pub fn at(&self, version: &PackageVersion) -> PackageRef {
        PackageRef {
            version: Some(version.clone()),
            ..self.clone()
        }
    }
}

impl TryFrom<String> for PackageRef {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        let (namespace, rest) = s
            .split_once(':')
            .ok_or_else(|| format!("{s:?} needs its registry's namespace, like \"vscode:{s}\""))?;
        let (name, version) = match rest.rsplit_once('@') {
            Some((name, version)) => (name, Some(PackageVersion::try_from(version.to_owned())?)),
            None => (rest, None),
        };
        Ok(PackageRef {
            namespace: Id::try_from(namespace.to_owned())
                .map_err(|e| format!("in {s:?}, the namespace: {e}"))?,
            name: PackageName::try_from(name.to_owned())?,
            version,
        })
    }
}

impl<'de> Deserialize<'de> for PackageRef {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        PackageRef::try_from(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl fmt::Display for PackageRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.namespace, self.name)?;
        match &self.version {
            Some(v) => write!(f, "@{v}"),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(s: &str) -> PackageVersion {
        PackageVersion::try_from(s.to_owned()).unwrap()
    }

    #[test]
    fn a_version_satisfies_a_semver_range() {
        let vscode = version("1.127.0");
        assert!(vscode.satisfies("^1.90.0"));
        assert!(vscode.satisfies(">=1.100.0, <1.200.0"));
        assert!(vscode.satisfies("*"));
        assert!(!vscode.satisfies("^1.130.0"));
        assert!(!vscode.satisfies("not a range"));
        assert!(version("1.127").satisfies("^1.127.0"), "padded");
    }

    #[test]
    fn refs_read_namespace_id_and_version() {
        let r = PackageRef::try_from("vscode:ms-python.python@2025.6.1".to_owned()).unwrap();
        assert_eq!(r.namespace.as_str(), "vscode");
        assert_eq!(r.name.as_str(), "ms-python.python");
        assert_eq!(r.version.as_ref().unwrap().as_str(), "2025.6.1");
        assert_eq!(r.key(), "vscode:ms-python.python");
        assert_eq!(r.to_string(), "vscode:ms-python.python@2025.6.1");

        let bare =
            PackageRef::try_from("vscode:GitHub.vscode-pull-request-github".to_owned()).unwrap();
        assert_eq!(bare.version, None, "the version is checked later");
        assert_eq!(
            bare.at(&version("1.0.0")).to_string(),
            "vscode:GitHub.vscode-pull-request-github@1.0.0"
        );
    }

    #[test]
    fn refs_without_a_namespace_say_how_to_write_one() {
        let err = PackageRef::try_from("numpy@1.26.4".to_owned()).unwrap_err();
        assert!(err.contains("namespace"), "{err}");
        for bad in [
            "vscode:",
            "vscode:a@",
            "VS:a@1",
            "vscode:a b@1",
            "vscode:.a@1",
            "vscode:a@1 2",
        ] {
            assert!(PackageRef::try_from(bad.to_owned()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn versions_read_as_semver_where_they_can() {
        assert_eq!(
            version("1.26").semver(),
            Some(semver::Version::new(1, 26, 0))
        );
        assert_eq!(version("7").semver(), Some(semver::Version::new(7, 0, 0)));
        assert!(version("1.0.0-beta.1").semver().is_some());
        assert_eq!(version("2.0.0rc1").semver(), None);
        assert_eq!(version("1.2.3.4").semver(), None);
    }

    #[test]
    fn newest_first_orders_semver_then_text() {
        let mut vs = [
            version("0.3.99"),
            version("weird"),
            version("0.3.3113"),
            version("1.0"),
        ];
        vs.sort_by(PackageVersion::newest_first);
        let order: Vec<&str> = vs.iter().map(PackageVersion::as_str).collect();
        assert_eq!(order, ["1.0", "0.3.3113", "0.3.99", "weird"]);
    }
}
