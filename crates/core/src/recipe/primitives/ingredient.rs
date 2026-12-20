use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer};

use super::Target;

/// A file a recipe's steps install: the same for every target, or one per target.
#[derive(Debug, Deserialize)]
#[serde(try_from = "RawIngredient")]
pub struct Ingredient {
    pub output: String,
    pub files: Files,
}

#[derive(Debug)]
pub enum Files {
    /// The same file for every target (`sha256` and a source beside `output`).
    Any(IngredientFile),
    /// One file per target (`files:`), never empty.
    PerTarget(BTreeMap<Target, IngredientFile>),
}

/// One pinned file and where to download it.
#[derive(Debug, Deserialize)]
pub struct IngredientFile {
    /// The file's SHA-256 (hex), required: builds get exactly this file (stored
    /// by it), and a download that differs is refused.
    #[serde(deserialize_with = "sha256_hex")]
    pub sha256: String,
    #[serde(flatten)]
    pub source: IngredientSource,
}

#[derive(Deserialize)]
struct RawIngredient {
    output: String,
    #[serde(default, deserialize_with = "some_sha256_hex")]
    sha256: Option<String>,
    github: Option<GithubSource>,
    url: Option<url::Url>,
    files: Option<BTreeMap<Target, IngredientFile>>,
}

impl TryFrom<RawIngredient> for Ingredient {
    type Error = String;

    fn try_from(r: RawIngredient) -> Result<Self, String> {
        let output = r.output;
        let files = match (r.files, r.sha256, r.github, r.url) {
            (Some(files), None, None, None) if files.is_empty() => {
                return Err(format!(
                    "{output}: files names no target (linux-arm64, linux-x64)"
                ));
            }
            (Some(files), None, None, None) => Files::PerTarget(files),
            (Some(_), ..) => {
                return Err(format!(
                    "{output}: pin one file (sha256 with github or url) or one per target (files), not both"
                ));
            }
            (None, None, ..) => {
                return Err(format!(
                    "{output}: missing sha256 (or files, for one file per target)"
                ));
            }
            (None, Some(sha256), Some(gh), None) => Files::Any(IngredientFile {
                sha256,
                source: IngredientSource::Github(gh),
            }),
            (None, Some(sha256), None, Some(url)) => Files::Any(IngredientFile {
                sha256,
                source: IngredientSource::Url(url),
            }),
            (None, Some(_), None, None) => return Err(format!("{output}: missing github or url")),
            (None, Some(_), Some(_), Some(_)) => {
                return Err(format!("{output}: github or url, not both"));
            }
        };
        Ok(Ingredient { output, files })
    }
}

impl Ingredient {
    /// The file a build for `target` uses.
    pub fn file_for(&self, target: Target) -> Result<&IngredientFile, MissingTarget> {
        match &self.files {
            Files::Any(f) => Ok(f),
            Files::PerTarget(by) => by.get(&target).ok_or_else(|| MissingTarget {
                output: self.output.clone(),
                target,
                has: by.keys().copied().collect(),
            }),
        }
    }

    /// Every file it pins, with its target (`None`: the same for every target).
    pub fn all_files(&self) -> Vec<(Option<Target>, &IngredientFile)> {
        match &self.files {
            Files::Any(f) => vec![(None, f)],
            Files::PerTarget(by) => by.iter().map(|(t, f)| (Some(*t), f)).collect(),
        }
    }
}

/// An ingredient with no file for the target a build is for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MissingTarget {
    pub output: String,
    pub target: Target,
    pub has: Vec<Target>,
}

impl std::fmt::Display for MissingTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let has: Vec<&str> = self.has.iter().map(|t| t.as_str()).collect();
        write!(
            f,
            "{} has no file for {} (it has {})",
            self.output,
            self.target,
            has.join(", ")
        )
    }
}

/// Where a pinned file sits under a recipe's ingredient folder: `<file>`, or
/// `<target>/<file>` for one of a file per target.
pub fn vend_path(target: Option<Target>, output: &str) -> String {
    match target {
        Some(t) => format!("{t}/{output}"),
        None => output.to_owned(),
    }
}

/// An ingredient as a build needs it: where `vend` finds it, and which file.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pin {
    pub output: String,
    pub sha256: String,
    /// Set when the ingredient pins one file per target: it's in that target's folder.
    pub target: Option<Target>,
}

impl Pin {
    /// Its path under the recipe's ingredient folder.
    pub fn path(&self) -> String {
        vend_path(self.target, &self.output)
    }
}

/// The pins of a recipe's ingredients for a build on `target`.
pub fn pins(ingredients: &[Ingredient], target: Target) -> Result<Vec<Pin>, MissingTarget> {
    ingredients
        .iter()
        .map(|i| {
            let file = i.file_for(target)?;
            Ok(Pin {
                output: i.output.clone(),
                sha256: file.sha256.clone(),
                target: matches!(i.files, Files::PerTarget(_)).then_some(target),
            })
        })
        .collect()
}

fn sha256_hex<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    checked_sha256(String::deserialize(d)?).map_err(serde::de::Error::custom)
}

fn some_sha256_hex<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Option::<String>::deserialize(d)?
        .map(checked_sha256)
        .transpose()
        .map_err(serde::de::Error::custom)
}

fn checked_sha256(hex: String) -> Result<String, String> {
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("sha256 must be 64 hex digits, got {hex:?}"));
    }
    Ok(hex.to_ascii_lowercase())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IngredientSource {
    Github(GithubSource),
    Url(url::Url),
}

#[derive(Debug, Deserialize)]
pub struct GithubSource {
    pub repo: String,
    pub asset: String,
    pub tag: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "sha256: 0000000000000000000000000000000000000000000000000000000000000000\n";

    fn any(i: &Ingredient) -> &IngredientFile {
        match &i.files {
            Files::Any(f) => f,
            Files::PerTarget(_) => panic!("expected one file for every target"),
        }
    }

    fn per_target() -> Ingredient {
        let (a, b) = ("aa".repeat(32), "bb".repeat(32));
        let yaml = format!(
            "output: code-server.deb
files:
  linux-arm64:
    sha256: {a}
    github: {{ repo: org/cs, asset: 'cs_*_arm64.deb', tag: v1 }}
  linux-x64:
    sha256: {b}
    url: 'https://example.com/cs_amd64.deb'
"
        );
        serde_yaml::from_str(&yaml).unwrap()
    }

    #[test]
    fn ingredient_github_source() {
        let yaml = format!(
            "output: code-server.deb\ngithub:\n  repo: org/repo\n  asset: '*.deb'\n  tag: v1.0.0\n{SHA}"
        );
        let i: Ingredient = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(i.output, "code-server.deb");
        assert!(matches!(any(&i).source, IngredientSource::Github(ref g) if g.tag == "v1.0.0"));
    }

    #[test]
    fn ingredient_url_source() {
        let yaml = format!("output: tool.tar.xz\nurl: 'https://example.com/tool.tar.xz'\n{SHA}");
        let i: Ingredient = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(i.output, "tool.tar.xz");
        assert!(matches!(any(&i).source, IngredientSource::Url(_)));
    }

    #[test]
    fn sha256_is_required_and_normalized() {
        let yaml = "output: a\nurl: 'https://example.com/a'\n";
        let err = serde_yaml::from_str::<Ingredient>(yaml)
            .unwrap_err()
            .to_string();
        assert!(err.contains("sha256"), "{err}");
        let digest = "AB".repeat(32);
        let yaml = format!("output: a\nurl: 'https://example.com/a'\nsha256: {digest}\n");
        let i: Ingredient = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(any(&i).sha256, "ab".repeat(32));
        assert_eq!(
            pins(&[i], Target::LinuxX64).unwrap(),
            [Pin {
                output: "a".into(),
                sha256: "ab".repeat(32),
                target: None,
            }]
        );
    }

    #[test]
    fn malformed_sha256_is_rejected() {
        for bad in ["abc", &"g".repeat(64), &"a".repeat(65)] {
            let yaml = format!("output: a\nurl: 'https://example.com/a'\nsha256: '{bad}'\n");
            assert!(serde_yaml::from_str::<Ingredient>(&yaml).is_err(), "{bad}");
            let yaml = format!(
                "output: a\nfiles:\n  linux-x64:\n    url: 'https://example.com/a'\n    sha256: '{bad}'\n"
            );
            assert!(serde_yaml::from_str::<Ingredient>(&yaml).is_err(), "{bad}");
        }
    }

    #[test]
    fn ingredient_url_rejects_invalid() {
        let yaml = "output: tool.tar.xz\nurl: 'not a url'\n";
        assert!(serde_yaml::from_str::<Ingredient>(yaml).is_err());
    }

    #[test]
    fn a_file_per_target_pins_each_in_its_folder() {
        let i = per_target();
        let targets: Vec<Option<Target>> = i.all_files().iter().map(|(t, _)| *t).collect();
        assert_eq!(targets, [Some(Target::LinuxArm64), Some(Target::LinuxX64)]);
        let pinned = pins(&[i], Target::LinuxX64).unwrap();
        assert_eq!(pinned[0].sha256, "bb".repeat(32));
        assert_eq!(pinned[0].path(), "linux-x64/code-server.deb");
    }

    #[test]
    fn a_missing_target_names_it_and_what_there_is() {
        let yaml = format!(
            "output: cs.deb\nfiles:\n  linux-arm64:\n    url: 'https://example.com/a'\n    sha256: {}\n",
            "aa".repeat(32)
        );
        let i: Ingredient = serde_yaml::from_str(&yaml).unwrap();
        let err = pins(&[i], Target::LinuxX64).unwrap_err();
        assert_eq!(
            err.to_string(),
            "cs.deb has no file for linux-x64 (it has linux-arm64)"
        );
    }

    #[test]
    fn the_two_forms_dont_mix_and_files_needs_a_target() {
        let sha = "aa".repeat(32);
        for (yaml, says) in [
            (
                format!(
                    "output: a\nsha256: {sha}\nurl: 'https://example.com/a'\nfiles:\n  linux-x64:\n    url: 'https://example.com/a'\n    sha256: {sha}\n"
                ),
                "not both",
            ),
            ("output: a\nfiles: {}\n".to_owned(), "names no target"),
            (
                format!(
                    "output: a\nfiles:\n  any:\n    url: 'https://example.com/a'\n    sha256: {sha}\n"
                ),
                "any",
            ),
            (
                format!("output: a\nsha256: {sha}\n"),
                "missing github or url",
            ),
        ] {
            let err = serde_yaml::from_str::<Ingredient>(&yaml)
                .unwrap_err()
                .to_string();
            assert!(err.contains(says), "{yaml}: {err}");
        }
    }

    #[test]
    fn ingredients_default_empty() {
        use crate::recipe::os::OsDef;
        let yaml = "id: test-os\nupstream: ubuntu:22.04\nimage: test/os:1\nhooks:\n  build:\n    init: []\n  pkg:\n    install:\n      steps: []\n    remove:\n      steps: []\n";
        let def: OsDef = serde_yaml::from_str(yaml).unwrap();
        assert!(def.ingredients.is_empty());
    }
}
