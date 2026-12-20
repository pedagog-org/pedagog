use std::collections::BTreeMap;
use std::fmt;
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use super::primitives::{Id, PackageName, PackageRef, PackageVersion, Target};
use super::yank::{Clearance, Yank};

/// `recipes/packages/<registry>/<id>.yaml`: the versions the recipes keep, and
/// the yanks and clearances for the package. It may only yank or clear.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PackageRecipe {
    pub id: PackageName,
    /// The registry's id (`open-vsx`).
    pub registry: Id,
    #[serde(default)]
    pub licence: Option<String>,
    #[serde(default)]
    pub cached: BTreeMap<PackageVersion, CachedVersion>,
    #[serde(default)]
    pub yanked: Vec<Yank>,
    #[serde(default)]
    pub cleared: Vec<Clearance>,
    /// What to use instead when a version is yanked.
    #[serde(default)]
    pub alternatives: Vec<PackageRef>,
}

impl PackageRecipe {
    /// The yanks refusing `version`.
    pub fn yanks(&self, version: &PackageVersion) -> Vec<&Yank> {
        self.yanked.iter().filter(|y| y.covers(version)).collect()
    }

    /// Cached versions no yank refuses, newest first.
    pub fn usable_cached(&self) -> Vec<&PackageVersion> {
        let mut versions: Vec<&PackageVersion> = self
            .cached
            .keys()
            .filter(|v| self.yanks(v).is_empty())
            .collect();
        versions.sort_by(|a, b| PackageVersion::newest_first(a, b));
        versions
    }

    /// What's wrong with the recipe on its own.
    pub(crate) fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (version, cached) in &self.cached {
            let targets: Vec<&FileTarget> = cached.files.keys().collect();
            if targets.is_empty() {
                problems.push(format!("cached {version} has no files"));
            } else if targets.contains(&&FileTarget::Any) && targets.len() > 1 {
                problems.push(format!(
                    "cached {version} has a file for `any` and others; `any` is the one file for every target"
                ));
            }
        }
        for yank in &self.yanked {
            if yank.versions.is_none() {
                problems.push(format!(
                    "a yank ({}) needs `versions`: \"*\", one version, or a range",
                    yank.reason
                ));
            }
        }
        problems
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CachedVersion {
    /// The ids of the packages it needs, from the same registry.
    #[serde(default)]
    pub depends: Vec<PackageName>,
    pub files: BTreeMap<FileTarget, CachedFile>,
}

/// What a package file is for: one build target, or every one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub enum FileTarget {
    Build(Target),
    Any,
}

impl TryFrom<String> for FileTarget {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if s == "any" {
            return Ok(FileTarget::Any);
        }
        Target::ALL
            .into_iter()
            .find(|t| t.as_str() == s)
            .map(FileTarget::Build)
            .ok_or_else(|| format!("unknown target {s:?}: linux-arm64, linux-x64 or any"))
    }
}

impl fmt::Display for FileTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileTarget::Build(t) => t.fmt(f),
            FileTarget::Any => f.write_str("any"),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CachedFile {
    pub url: url::Url,
    pub sha256: Sha256,
    pub size: u64,
    /// The registry's provenance, kept as written and passed back to it.
    #[serde(default)]
    pub provenance: Option<serde_json::Value>,
}

#[allow(clippy::expect_used)]
static SHA256_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^[0-9a-f]{64}$").expect("valid sha256 pattern"));

/// A lowercase hex SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Sha256(String);

impl Sha256 {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Sha256 {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        if SHA256_RE.is_match(&s) {
            Ok(Sha256(s))
        } else {
            Err(format!("invalid sha256 {s:?}: 64 lowercase hex digits"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "19831ffcbbb1a8b9be4ee442b79c690f03eb7c9ce6d51827b4e3fd811defdced";

    fn recipe(extra: &str) -> Result<PackageRecipe, String> {
        let yaml = format!("id: rust-lang.rust-analyzer\nregistry: open-vsx\n{extra}");
        serde_yaml::from_str(&yaml).map_err(|e| e.to_string())
    }

    fn version(s: &str) -> PackageVersion {
        PackageVersion::try_from(s.to_owned()).unwrap()
    }

    #[test]
    fn the_plans_example_reads() {
        let r = recipe(&format!(
            "\
licence: MIT OR Apache-2.0
cached:
  \"0.3.3113\":
    depends: []
    files:
      linux-arm64: {{ url: https://open-vsx.org/a.vsix, sha256: {SHA}, size: 10, provenance: {{ kind: open-vsx-signature, data: {{ sigzip: a }} }} }}
      linux-x64:   {{ url: https://open-vsx.org/b.vsix, sha256: {SHA}, size: 11 }}
yanked:
  - {{ versions: \">=0.3.3200\", reason: security, note: CVE, since: 2026-12-19 }}
cleared:
  - {{ signal: licence-changed, value: \"SEE LICENSE IN EULA.txt\", since: 2026-12-19, by: rconde, note: ok }}
alternatives: [vscode:detachhead.basedpyright]
"
        ))
        .unwrap();
        assert!(r.problems().is_empty(), "{:?}", r.problems());
        let cached = &r.cached[&version("0.3.3113")];
        let arm = &cached.files[&FileTarget::Build(Target::LinuxArm64)];
        assert_eq!(arm.size, 10);
        assert_eq!(
            arm.provenance.as_ref().unwrap()["kind"],
            "open-vsx-signature"
        );
        assert!(
            cached.files[&FileTarget::Build(Target::LinuxX64)]
                .provenance
                .is_none()
        );
        assert_eq!(
            r.alternatives[0].to_string(),
            "vscode:detachhead.basedpyright"
        );
        assert_eq!(r.yanks(&version("0.3.3200")).len(), 1);
        assert!(r.yanks(&version("0.3.3113")).is_empty());
    }

    #[test]
    fn a_recipe_may_only_yank() {
        let r = recipe("yanked:\n  - { versions: \"*\", reason: licence, note: Microsoft-only, since: 2026-12-19 }\n")
            .unwrap();
        assert!(r.cached.is_empty());
        assert!(r.problems().is_empty());
        assert_eq!(r.yanks(&version("1.0.0")).len(), 1);
    }

    #[test]
    fn usable_cached_skips_yanked_and_puts_newest_first() {
        let file =
            format!("{{ files: {{ any: {{ url: https://x.org/a, sha256: {SHA}, size: 1 }} }} }}");
        let r = recipe(&format!(
            "cached:\n  \"0.9.0\": {file}\n  \"0.10.0\": {file}\n  \"1.0.0\": {file}\nyanked:\n  - {{ versions: 1.0.0, reason: broken, note: crashes, since: 2026-12-19 }}\n"
        ))
        .unwrap();
        let usable: Vec<&str> = r.usable_cached().iter().map(|v| v.as_str()).collect();
        assert_eq!(usable, ["0.10.0", "0.9.0"]);
    }

    #[test]
    fn problems_name_missing_files_mixed_any_and_yanks_without_versions() {
        let file = format!("{{ url: https://x.org/a, sha256: {SHA}, size: 1 }}");
        let r = recipe(&format!(
            "cached:\n  \"1\": {{ files: {{}} }}\n  \"2\": {{ files: {{ any: {file}, linux-x64: {file} }} }}\nyanked:\n  - {{ reason: broken, note: n, since: 2026-12-19 }}\n"
        ))
        .unwrap();
        let problems = r.problems();
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(
            problems[0].contains("cached 1 has no files"),
            "{problems:?}"
        );
        assert!(problems[1].contains("`any`"), "{problems:?}");
        assert!(problems[2].contains("needs `versions`"), "{problems:?}");
    }

    #[test]
    fn files_need_a_known_target_a_url_and_a_sha256() {
        let base = |file: &str| recipe(&format!("cached:\n  \"1\": {{ files: {{ {file} }} }}\n"));
        assert!(
            base(&format!(
                "universal: {{ url: https://x.org/a, sha256: {SHA}, size: 1 }}"
            ))
            .is_err()
        );
        assert!(
            base(&format!(
                "any: {{ url: not a url, sha256: {SHA}, size: 1 }}"
            ))
            .is_err()
        );
        assert!(base("any: { url: https://x.org/a, sha256: ABC, size: 1 }").is_err());
        assert!(
            base(&format!("any: {{ url: https://x.org/a, sha256: {SHA} }}")).is_err(),
            "size"
        );
        assert!(recipe("cache: {}\n").is_err(), "unknown key");
    }
}
