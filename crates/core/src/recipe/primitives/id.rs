use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

// Ids go into image references and Kubernetes names: a letter first, a letter
// or digit last, at most 40 characters.
const ID_PATTERN: &str = r"^[a-z]([a-z0-9-]{0,38}[a-z0-9])?$";
const PKG_PATTERN: &str = r"^[a-z0-9][a-z0-9+.-]*$";

#[allow(clippy::expect_used)]
static ID_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(ID_PATTERN).expect("valid ID pattern"));
#[allow(clippy::expect_used)]
static PKG_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(PKG_PATTERN).expect("valid pkg pattern"));

// e.g. "ubuntu-22", "gcc", "code-server"
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct Id(String);

impl Id {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Id {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if ID_RE.is_match(&s) {
            Ok(Id(s))
        } else {
            Err(crate::recipe::problem::problem(
                &format!("{s:?} isn't a valid id"),
                "use lowercase letters, digits and `-`, starting with a letter and ending with a letter or digit, at most 40 characters (e.g. `lab-3`)",
            ))
        }
    }
}

impl std::fmt::Display for Id {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

pub type OsId = Id;
pub type PlatformId = Id;
pub type ToolchainId = Id;
pub type AssignmentId = Id;

// e.g. "gcc-13", "g++", "libssl-dev", "python3.12"
#[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct PkgName(String);

impl PkgName {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PkgName {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if PKG_RE.is_match(&s) {
            Ok(PkgName(s))
        } else {
            Err(crate::recipe::problem::problem(
                &format!("{s:?} isn't a valid package name"),
                "use lowercase letters, digits and `+`, `.`, `-`, starting with a letter or digit (e.g. `libssl-dev`)",
            ))
        }
    }
}

impl std::fmt::Display for PkgName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_valid() {
        assert!(Id::try_from("a".to_owned()).is_ok());
        assert!(Id::try_from("ubuntu-22".to_owned()).is_ok());
        assert!(Id::try_from("code-server".to_owned()).is_ok());
    }

    #[test]
    fn id_invalid() {
        assert!(Id::try_from("".to_owned()).is_err());
        assert!(Id::try_from("1gcc".to_owned()).is_err());
        assert!(Id::try_from("GCC".to_owned()).is_err());
        assert!(Id::try_from("gcc_13".to_owned()).is_err());
        assert!(Id::try_from("gcc 13".to_owned()).is_err());
        assert!(Id::try_from("gcc-".to_owned()).is_err());
        assert!(Id::try_from("a".repeat(41)).is_err());
        assert!(Id::try_from("a".repeat(40)).is_ok());
    }

    #[test]
    fn a_bad_id_or_package_says_what_one_looks_like() {
        assert_eq!(
            Id::try_from("Lab 3".to_owned()).unwrap_err(),
            "\"Lab 3\" isn't a valid id\nhelp: use lowercase letters, digits and `-`, starting with a letter and ending with a letter or digit, at most 40 characters (e.g. `lab-3`)"
        );
        assert_eq!(
            PkgName::try_from("LibSSL".to_owned()).unwrap_err(),
            "\"LibSSL\" isn't a valid package name\nhelp: use lowercase letters, digits and `+`, `.`, `-`, starting with a letter or digit (e.g. `libssl-dev`)"
        );
    }

    #[test]
    fn id_display() {
        let id = Id::try_from("ubuntu-22".to_owned()).unwrap();
        assert_eq!(id.to_string(), "ubuntu-22");
        assert_eq!(id.as_str(), "ubuntu-22");
    }

    #[test]
    fn pkgname_valid() {
        assert!(PkgName::try_from("gcc-13".to_owned()).is_ok());
        assert!(PkgName::try_from("g++".to_owned()).is_ok());
        assert!(PkgName::try_from("libssl-dev".to_owned()).is_ok());
        assert!(PkgName::try_from("python3.12".to_owned()).is_ok());
        assert!(PkgName::try_from("2048-game".to_owned()).is_ok());
    }

    #[test]
    fn pkgname_invalid() {
        assert!(PkgName::try_from("".to_owned()).is_err());
        assert!(PkgName::try_from("+gcc".to_owned()).is_err());
        assert!(PkgName::try_from("GCC".to_owned()).is_err());
        assert!(PkgName::try_from("gcc 13".to_owned()).is_err());
    }

    #[test]
    fn pkgname_display() {
        let p = PkgName::try_from("g++".to_owned()).unwrap();
        assert_eq!(p.to_string(), "g++");
        assert_eq!(p.as_str(), "g++");
    }
}
