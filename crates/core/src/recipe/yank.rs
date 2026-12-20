use std::fmt;

use serde::Deserialize;

use super::primitives::{Id, PackageVersion};

/// A rule in the recipes refusing some versions, or all of them.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Yank {
    /// Required in package recipes; left out in toolchain recipes, whose file
    /// is one version.
    #[serde(default)]
    pub versions: Option<Versions>,
    pub reason: YankReason,
    pub note: String,
    pub since: Day,
}

impl Yank {
    /// Whether it refuses `version`; a yank without `versions` refuses all.
    pub fn covers(&self, version: &PackageVersion) -> bool {
        self.versions.as_ref().is_none_or(|v| v.contains(version))
    }
}

impl fmt::Display for Yank {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "yanked ({}) since {}: {}",
            self.reason, self.since, self.note
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, strum_macros::Display)]
#[serde(rename_all = "kebab-case")]
#[strum(serialize_all = "kebab-case")]
pub enum YankReason {
    Licence,
    Security,
    Broken,
    EndOfLife,
}

/// Which versions a yank covers: `*`, one exact version, or a semver range
/// (`>=0.3.3200`, `>=1.2, <1.4`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub enum Versions {
    All,
    Exact(PackageVersion),
    Range {
        raw: String,
        req: semver::VersionReq,
    },
}

impl Versions {
    /// A range never covers a version that doesn't read as semver.
    pub fn contains(&self, version: &PackageVersion) -> bool {
        match self {
            Versions::All => true,
            Versions::Exact(v) => v == version,
            Versions::Range { req, .. } => version.semver().is_some_and(|v| req.matches(&v)),
        }
    }
}

impl TryFrom<String> for Versions {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        let s = s.trim().to_owned();
        if s == "*" {
            return Ok(Versions::All);
        }
        // semver reads a bare `1.2.3` as `^1.2.3`; a yank means exactly that one.
        if !s.contains(['<', '>', '=', '^', '~', ',', '*', ' ']) {
            return PackageVersion::try_from(s).map(Versions::Exact);
        }
        let req = semver::VersionReq::parse(&s).map_err(|e| {
            format!(
                "invalid versions {s:?}: {e}; write \"*\", one version, or a range like \">=1.2\""
            )
        })?;
        Ok(Versions::Range { raw: s, req })
    }
}

impl fmt::Display for Versions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Versions::All => f.write_str("*"),
            Versions::Exact(v) => v.fmt(f),
            Versions::Range { raw, .. } => f.write_str(raw),
        }
    }
}

/// A recorded review saying a flagged value (a new licence, a new key) is
/// acceptable. A different value flags again.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clearance {
    /// What was flagged (`licence-changed`, …).
    pub signal: Id,
    /// The exact value reviewed.
    pub value: String,
    pub since: Day,
    pub by: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// A calendar day, written `2026-12-19`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
pub struct Day(time::Date);

impl Day {
    pub fn date(self) -> time::Date {
        self.0
    }
}

impl TryFrom<String> for Day {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        let bad = || format!("invalid date {s:?}: write it like 2026-12-19");
        let mut parts = s.splitn(3, '-');
        let mut next = || parts.next().ok_or_else(bad);
        let (y, m, d) = (next()?, next()?, next()?);
        if y.len() != 4 || m.len() != 2 || d.len() != 2 {
            return Err(bad());
        }
        let year: i32 = y.parse().map_err(|_| bad())?;
        let month: u8 = m.parse().map_err(|_| bad())?;
        let day: u8 = d.parse().map_err(|_| bad())?;
        let month = time::Month::try_from(month).map_err(|_| bad())?;
        time::Date::from_calendar_date(year, month, day)
            .map(Day)
            .map_err(|_| bad())
    }
}

impl fmt::Display for Day {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = self.0;
        write!(
            f,
            "{:04}-{:02}-{:02}",
            d.year(),
            u8::from(d.month()),
            d.day()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(s: &str) -> PackageVersion {
        PackageVersion::try_from(s.to_owned()).unwrap()
    }

    fn versions(s: &str) -> Versions {
        Versions::try_from(s.to_owned()).unwrap()
    }

    #[test]
    fn versions_cover_all_one_or_a_range() {
        assert!(versions("*").contains(&version("anything")));
        let one = versions("1.2.3");
        assert!(one.contains(&version("1.2.3")));
        assert!(!one.contains(&version("1.2.4")), "exact, not ^1.2.3");
        let range = versions(">=0.3.3200");
        assert!(range.contains(&version("0.3.3200")));
        assert!(range.contains(&version("1.0")));
        assert!(!range.contains(&version("0.3.3113")));
        assert!(!range.contains(&version("2.0.0rc1")), "not semver");
        let bounded = versions(">=1.2, <1.4");
        assert!(bounded.contains(&version("1.3.9")));
        assert!(!bounded.contains(&version("1.4.0")));
        assert_eq!(bounded.to_string(), ">=1.2, <1.4");
    }

    #[test]
    fn bad_versions_say_how_to_write_them() {
        let err = Versions::try_from(">=x".to_owned()).unwrap_err();
        assert!(err.contains("a range like"), "{err}");
        assert!(Versions::try_from("".to_owned()).is_err());
    }

    #[test]
    fn yanks_read_and_cover() {
        let yank: Yank = serde_yaml::from_str(
            "{ versions: \">=0.3.3200\", reason: security, note: CVE-2026-1, since: 2026-12-19 }",
        )
        .unwrap();
        assert_eq!(yank.reason, YankReason::Security);
        assert!(yank.covers(&version("0.4.0")));
        assert!(!yank.covers(&version("0.3.1")));
        assert_eq!(
            yank.to_string(),
            "yanked (security) since 2026-12-19: CVE-2026-1"
        );

        let whole: Yank =
            serde_yaml::from_str("{ reason: end-of-life, note: gone, since: 2026-01-02 }").unwrap();
        assert!(whole.covers(&version("3.8")), "no versions: all of them");
    }

    #[test]
    fn yanks_need_a_known_reason_a_note_and_a_date() {
        for bad in [
            "{ reason: dislike, note: n, since: 2026-12-19 }",
            "{ reason: broken, since: 2026-12-19 }",
            "{ reason: broken, note: n }",
            "{ reason: broken, note: n, since: 2026-13-01 }",
            "{ reason: broken, note: n, since: 2026-12-19, by: me }",
        ] {
            assert!(serde_yaml::from_str::<Yank>(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn clearances_keep_the_value_reviewed() {
        let c: Clearance = serde_yaml::from_str(
            "{ signal: licence-changed, value: \"SEE LICENSE IN EULA.txt\", since: 2026-12-19, by: rconde }",
        )
        .unwrap();
        assert_eq!(c.signal.as_str(), "licence-changed");
        assert_eq!(c.value, "SEE LICENSE IN EULA.txt");
        assert_eq!(c.since.to_string(), "2026-12-19");
        assert_eq!(c.note, None);
        assert!(
            serde_yaml::from_str::<Clearance>("{ signal: x, value: v, since: 2026-12-19 }")
                .is_err(),
            "by"
        );
    }

    #[test]
    fn days_are_calendar_dates() {
        assert!(Day::try_from("2026-02-29".to_owned()).is_err());
        assert!(Day::try_from("2026-2-1".to_owned()).is_err());
        assert!(Day::try_from("2026-12-19T00:00:00Z".to_owned()).is_err());
        assert_eq!(
            Day::try_from("2028-02-29".to_owned()).unwrap().to_string(),
            "2028-02-29"
        );
    }
}
