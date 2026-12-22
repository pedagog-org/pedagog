use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;

use super::network::HostPattern;
use super::platform::PlatformKind;
use super::primitives::{Id, Namespace, ParamVal, ToolchainId};
use super::resolve::params::{interpolate, token_roots};
use super::submission::RelPath;

/// The registry contracts this Pedagog speaks (`pedagog-registry`'s modules).
pub const CONTRACTS: [u32; 1] = [1];

/// `recipes/registries/<id>.yaml`: a registry, the interface that answers
/// for it, and how its packages install.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryRecipe {
    pub id: Id,
    /// What package references start with (`vscode:`).
    pub namespace: Namespace,
    pub contract: u32,
    pub interface: Interface,
    /// The hosts the interface and fetched installs reach, as host rules
    /// (`*.` one label, `**.` any depth).
    #[serde(default)]
    pub network: Vec<HostPattern>,
    #[serde(default)]
    pub needs: Needs,
    #[serde(default)]
    pub context: RegistryContext,
    pub install: Install,
}

/// Where the interface comes from: at least one of the two.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Interface {
    #[serde(default)]
    pub image: Option<PinnedImage>,
    #[serde(default)]
    pub build: Option<InterfaceBuild>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InterfaceBuild {
    /// Paths inside the recipes.
    pub containerfile: RelPath,
    pub context: RelPath,
}

#[allow(clippy::expect_used)]
static PINNED_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^([^@\s]+?)(?::([A-Za-z0-9_][A-Za-z0-9_.-]{0,127}))?@(sha256:[0-9a-f]{64})$")
        .expect("valid pinned image pattern")
});

/// An image pinned by digest; its tag, when written, is the readable version.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct PinnedImage {
    pub reference: String,
    pub repository: String,
    pub tag: Option<String>,
    pub digest: String,
}

impl TryFrom<String> for PinnedImage {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        let caps = PINNED_RE.captures(&s).ok_or_else(|| {
            format!(
                "image {s:?} must be pinned by digest, like ghcr.io/org/registry-x:1.2.0@sha256:<64 hex digits>"
            )
        })?;
        let part = |i: usize| caps.get(i).map(|m| m.as_str().to_owned());
        Ok(PinnedImage {
            repository: part(1).unwrap_or_default(),
            tag: part(2),
            digest: part(3).unwrap_or_default(),
            reference: s,
        })
    }
}

/// What a registry's packages need from the assignment.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    /// The platform they install into.
    #[serde(default)]
    pub platform: Option<PlatformKind>,
    /// The toolchain they belong to (`python`): a package names one of the
    /// assignment's, or it's inferred when there's only one.
    #[serde(default)]
    pub toolchain: Option<ToolchainId>,
}

/// What a lock is for, in the registry's terms, from the assignment:
/// `vscode: "{platform.vscode}"`, `python: "{toolchain.python}"`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegistryContext {
    #[serde(default)]
    pub requires: BTreeMap<String, String>,
    /// Packages the registry lacks, by id, with why and what to do instead,
    /// for the interface's notes on anything it leaves out.
    #[serde(default)]
    pub missing: BTreeMap<String, MissingPackage>,
}

/// Why a registry lacks a package, and what to do instead: a sentence each.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MissingPackage {
    pub why: String,
    #[serde(default)]
    pub remedy: Option<String>,
}

/// The commands installing a package's files, at build and at session start.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Install {
    pub build: String,
    pub session: String,
}

/// `{file}` and `{files}` name the downloaded files.
const INSTALL_ROOTS: [&str; 2] = ["file", "files"];

impl RegistryRecipe {
    /// What's wrong with the recipe on its own.
    pub(crate) fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if !CONTRACTS.contains(&self.contract) {
            problems.push(contract_problem(self.contract));
        }
        if self.interface.image.is_none() && self.interface.build.is_none() {
            problems.push("interface needs an `image`, a `build`, or both".to_owned());
        }
        for (key, template) in &self.context.requires {
            problems.extend(self.check_template(&format!("context.requires.{key}"), template, &[]));
        }
        for (id, missing) in &self.context.missing {
            if missing.why.trim().is_empty() {
                problems.push(format!("context.missing.{id}: `why` is empty"));
            }
            if missing.remedy.as_ref().is_some_and(|r| r.trim().is_empty()) {
                problems.push(format!(
                    "context.missing.{id}: `remedy` is empty: leave it out instead"
                ));
            }
        }
        for (name, template) in [
            ("install.build", &self.install.build),
            ("install.session", &self.install.session),
        ] {
            problems.extend(self.check_template(name, template, &INSTALL_ROOTS));
        }
        problems
    }

    /// A template may name the platform's `provides`, the toolchain the
    /// registry needs, and `extra` roots.
    fn check_template(&self, name: &str, template: &str, extra: &[&str]) -> Vec<String> {
        let roots = match token_roots(template) {
            Ok(roots) => roots,
            Err(e) => return vec![format!("{name}: {e}")],
        };
        let mut problems = Vec::new();
        for root in roots {
            let allowed = match root.as_str() {
                "platform" => self.needs.platform.is_some(),
                "toolchain" => self.needs.toolchain.is_some(),
                other => extra.contains(&other),
            };
            if !allowed {
                problems.push(match root.as_str() {
                    "platform" => {
                        format!("{name}: {{platform.…}} needs `needs: {{ platform: … }}`")
                    }
                    "toolchain" => {
                        format!("{name}: {{toolchain.…}} needs `needs: {{ toolchain: … }}`")
                    }
                    other => format!("{name}: {{{other}}} isn't known here"),
                });
            }
        }
        problems
    }

    /// `context.requires` for an assignment, from what its platform provides
    /// and the version of the toolchain the package belongs to.
    pub fn requires(
        &self,
        provides: &BTreeMap<String, String>,
        toolchain_version: Option<&str>,
    ) -> Result<BTreeMap<String, String>, String> {
        let mut params: HashMap<String, ParamVal> = HashMap::new();
        params.insert(
            "platform".to_owned(),
            ParamVal::Map(
                provides
                    .iter()
                    .map(|(k, v)| (k.clone(), ParamVal::Str(v.clone())))
                    .collect(),
            ),
        );
        if let (Some(id), Some(version)) = (&self.needs.toolchain, toolchain_version) {
            let versions = HashMap::from([(id.to_string(), ParamVal::Str(version.to_owned()))]);
            params.insert("toolchain".to_owned(), ParamVal::Map(versions));
        }
        self.context
            .requires
            .iter()
            .map(|(key, template)| Ok((key.clone(), interpolate(template, &params)?)))
            .collect()
    }
}

fn contract_problem(contract: u32) -> String {
    let supported = CONTRACTS.map(|c| c.to_string()).join(", ");
    let newest = CONTRACTS.iter().max().copied().unwrap_or_default();
    let update = if contract > newest {
        "update Pedagog, or use a registry interface built for a contract it supports"
    } else {
        "update the registry interface to a newer contract"
    };
    format!("contract {contract} isn't supported (this Pedagog speaks {supported}): {update}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIGEST: &str = "sha256:2f6a1c4e0d8b9a7c6e5f4d3c2b1a09f8e7d6c5b4a39281706f5e4d3c2b1a0f9e";

    fn recipe(yaml: &str) -> RegistryRecipe {
        serde_yaml::from_str(yaml).unwrap()
    }

    fn open_vsx() -> String {
        format!(
            "\
id: open-vsx
namespace: vscode
contract: 1
interface:
  image: ghcr.io/pedagog-org/registry-open-vsx:1.2.0@{DIGEST}
  build:
    containerfile: registries/open-vsx/Containerfile
    context: registries/open-vsx
network: [open-vsx.org]
needs: {{ platform: workspace }}
context: {{ requires: {{ vscode: \"{{platform.vscode}}\" }} }}
install:
  build: code-server --install-extension {{file}}
  session: code-server --install-extension {{file}}
"
        )
    }

    const PYPI: &str = "\
id: pypi
namespace: pypi
contract: 1
interface:
  build: { containerfile: registries/pypi/Containerfile, context: registries/pypi }
needs: { toolchain: python }
context: { requires: { python: \"{toolchain.python}\" } }
install:
  build: uv pip install --python {toolchain.python} --no-deps {files}
  session: uv pip install --python {toolchain.python} --no-deps {files}
";

    #[test]
    fn the_plans_example_reads() {
        let r = recipe(&open_vsx());
        assert!(r.problems().is_empty(), "{:?}", r.problems());
        let image = r.interface.image.as_ref().unwrap();
        assert_eq!(image.repository, "ghcr.io/pedagog-org/registry-open-vsx");
        assert_eq!(image.tag.as_deref(), Some("1.2.0"));
        assert_eq!(image.digest, DIGEST);
        assert_eq!(r.network[0].as_str(), "open-vsx.org");
        assert_eq!(r.needs.platform, Some(PlatformKind::Workspace));
        assert_eq!(
            r.interface.build.as_ref().unwrap().context.as_str(),
            "registries/open-vsx"
        );
    }

    #[test]
    fn requires_expand_from_the_platform_and_the_toolchain() {
        let provides = BTreeMap::from([("vscode".to_owned(), "1.127.0".to_owned())]);
        let vsx = recipe(&open_vsx()).requires(&provides, None).unwrap();
        assert_eq!(vsx["vscode"], "1.127.0");
        let pypi = recipe(PYPI);
        assert!(pypi.problems().is_empty(), "{:?}", pypi.problems());
        assert_eq!(
            pypi.requires(&BTreeMap::new(), Some("3.12")).unwrap()["python"],
            "3.12"
        );
        let err = recipe(&open_vsx())
            .requires(&BTreeMap::new(), None)
            .unwrap_err();
        assert!(err.contains("vscode"), "{err}");
    }

    #[test]
    fn what_the_registry_lacks_reads_and_needs_a_reason() {
        let yaml = open_vsx().replace(
            "context: { requires: { vscode: \"{platform.vscode}\" } }\n",
            "context:\n  requires: { vscode: \"{platform.vscode}\" }\n  missing:\n    ms-python.vscode-pylance:\n      why: Microsoft licenses Pylance only for its own VS Code.\n      remedy: For the same features, add detachhead.basedpyright.\n    ms-vsliveshare.vsliveshare: { why: \"\", remedy: \" \" }\n",
        );
        let r = recipe(&yaml);
        let pylance = &r.context.missing["ms-python.vscode-pylance"];
        assert_eq!(
            pylance.why,
            "Microsoft licenses Pylance only for its own VS Code."
        );
        assert_eq!(
            pylance.remedy.as_deref(),
            Some("For the same features, add detachhead.basedpyright.")
        );
        assert_eq!(
            r.problems(),
            [
                "context.missing.ms-vsliveshare.vsliveshare: `why` is empty",
                "context.missing.ms-vsliveshare.vsliveshare: `remedy` is empty: leave it out instead",
            ]
        );
        assert!(recipe(&open_vsx()).context.missing.is_empty());
        let unknown = yaml.replace("remedy: For", "instead: For");
        assert!(serde_yaml::from_str::<RegistryRecipe>(&unknown).is_err());
    }

    #[test]
    fn images_must_be_pinned_by_digest() {
        let err = PinnedImage::try_from("ghcr.io/x/y:1.2.0".to_owned()).unwrap_err();
        assert!(err.contains("pinned by digest"), "{err}");
        let untagged = PinnedImage::try_from(format!("localhost:5000/y@{DIGEST}")).unwrap();
        assert_eq!(untagged.repository, "localhost:5000/y");
        assert_eq!(untagged.tag, None);
        assert!(PinnedImage::try_from("x@sha256:abc".to_owned()).is_err());
    }

    #[test]
    fn problems_name_the_contract_the_interface_and_unknown_template_roots() {
        let yaml = open_vsx()
            .replace("contract: 1", "contract: 2")
            .replace("needs: { platform: workspace }", "")
            .replace(
                "--install-extension {file}\n",
                "--install-extension {path}\n",
            );
        let mut r = recipe(&yaml);
        r.interface.image = None;
        r.interface.build = None;
        let problems = r.problems();
        assert!(
            problems[0]
                .contains("contract 2 isn't supported (this Pedagog speaks 1): update Pedagog"),
            "{problems:?}"
        );
        assert!(
            problems[1].contains("needs an `image`, a `build`"),
            "{problems:?}"
        );
        assert!(
            problems[2]
                .contains("context.requires.vscode: {platform.…} needs `needs: { platform: … }`"),
            "{problems:?}"
        );
        assert!(
            problems[3].contains("install.build: {path} isn't known"),
            "{problems:?}"
        );
        assert!(
            problems[4].contains("install.session: {path} isn't known"),
            "{problems:?}"
        );
        assert_eq!(problems.len(), 5, "{problems:?}");
        assert!(contract_problem(0).contains("update the registry interface"));
    }

    #[test]
    fn unknown_keys_and_bad_hosts_are_refused() {
        assert!(
            serde_yaml::from_str::<RegistryRecipe>(&format!("{}versions: 1\n", open_vsx()))
                .is_err()
        );
        let bad_host = open_vsx().replace("[open-vsx.org]", "[\"open vsx\"]");
        assert!(serde_yaml::from_str::<RegistryRecipe>(&bad_host).is_err());
        let bad_needs = open_vsx().replace("platform: workspace", "platform: desktop");
        assert!(serde_yaml::from_str::<RegistryRecipe>(&bad_needs).is_err());
    }
}
