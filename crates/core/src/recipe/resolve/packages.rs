use std::collections::BTreeMap;
use std::fmt;

use crate::recipe::assignment::{AssignmentYaml, PackageSpec};
use crate::recipe::platform::PlatformKind;
use crate::recipe::primitives::{
    Id, Namespace, PackageRef, PackageVersion, ToolchainId, ToolchainRef, Version,
};
use crate::recipe::store::RecipeStore;
use crate::recipe::yank::Yank;

/// A package checked against the recipes: its registry, exact version and
/// toolchain, and what a lock for it is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedPackage {
    pub registry: Id,
    pub package: PackageRef,
    pub version: PackageVersion,
    pub toolchain: Option<ToolchainRef>,
    /// The recipes keep this version.
    pub cached: bool,
    /// The registry's `context.requires`, expanded.
    pub requires: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageError {
    UnknownNamespace {
        spec: PackageSpec,
        /// Each registry's namespace and id.
        known: Vec<(Namespace, Id)>,
    },
    WrongPlatform {
        spec: PackageSpec,
        registry: Id,
        needs: PlatformKind,
        have: PlatformKind,
    },
    /// The registry's packages don't belong to a toolchain.
    ToolchainNotNeeded { spec: PackageSpec, registry: Id },
    /// Written with a toolchain other than the one the registry needs.
    WrongToolchain {
        spec: PackageSpec,
        needs: ToolchainId,
        selected: Vec<ToolchainRef>,
    },
    /// Written with a toolchain the assignment doesn't select.
    ToolchainNotSelected {
        spec: PackageSpec,
        selected: Vec<ToolchainRef>,
    },
    NeedsToolchain {
        spec: PackageSpec,
        needs: ToolchainId,
        /// Versions with recipes for the assignment's os.
        available: Vec<Version>,
    },
    AmbiguousToolchain {
        spec: PackageSpec,
        candidates: Vec<ToolchainRef>,
    },
    MissingVersion {
        spec: PackageSpec,
        /// Cached versions no yank refuses, newest first.
        cached: Vec<PackageVersion>,
    },
    Yanked {
        spec: PackageSpec,
        yanks: Vec<Yank>,
        alternatives: Vec<PackageRef>,
        cached: Vec<PackageVersion>,
    },
    Duplicate {
        first: PackageSpec,
        again: PackageSpec,
    },
    /// The registry's context can't be filled in from the platform.
    Context {
        spec: PackageSpec,
        registry: Id,
        message: String,
    },
}

/// Checks the assignment's packages against the recipes, reporting every
/// package's problem rather than only the first.
pub fn resolve_packages(
    assignment: &AssignmentYaml,
    store: &RecipeStore,
) -> Result<Vec<ResolvedPackage>, Vec<PackageError>> {
    let env = &assignment.environment;
    let mut selected: Vec<ToolchainRef> = Vec::new();
    for sel in &env.toolchains {
        for pick in std::iter::once(&sel.parent).chain(&sel.addons) {
            if !selected.contains(&pick.tc) {
                selected.push(pick.tc.clone());
            }
        }
    }
    let provides = store
        .platform(env.platform.kind.clone(), &env.os)
        .map(|p| p.provides.clone())
        .unwrap_or_default();
    let context = Context {
        store,
        selected: &selected,
        provides: &provides,
        platform: &env.platform.kind,
        os: &env.os,
    };

    let mut resolved: Vec<ResolvedPackage> = Vec::new();
    let mut errors = Vec::new();
    let mut seen: Vec<(PackageSpec, String, Option<ToolchainRef>)> = Vec::new();
    for spec in &env.packages {
        match context.resolve(spec) {
            Ok(package) => {
                let key = package.package.key();
                match seen
                    .iter()
                    .find(|(_, k, tc)| k == &key && tc == &package.toolchain)
                {
                    Some((first, ..)) => errors.push(PackageError::Duplicate {
                        first: first.clone(),
                        again: spec.clone(),
                    }),
                    None => {
                        seen.push((spec.clone(), key, package.toolchain.clone()));
                        resolved.push(package);
                    }
                }
            }
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        Ok(resolved)
    } else {
        Err(errors)
    }
}

/// Until builds install packages, a valid list is accepted with this warning.
pub fn packages_warning(packages: &[ResolvedPackage]) -> Option<String> {
    let mut names: Vec<&str> = Vec::new();
    for name in packages.iter().map(|p| p.package.name.as_str()) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    (!names.is_empty()).then(|| format!("packages aren't installed yet: {}", names.join(", ")))
}

/// Each problem on its line, with its help indented below it.
pub fn packages_report(errors: &[PackageError]) -> String {
    errors
        .iter()
        .map(|e| match e.help() {
            Some(help) => format!("{e}\n  help: {help}"),
            None => e.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct Context<'a> {
    store: &'a RecipeStore,
    selected: &'a [ToolchainRef],
    provides: &'a BTreeMap<String, String>,
    platform: &'a PlatformKind,
    os: &'a Id,
}

impl Context<'_> {
    fn resolve(&self, spec: &PackageSpec) -> Result<ResolvedPackage, PackageError> {
        let registry = self
            .store
            .registry_for(&spec.package.namespace)
            .ok_or_else(|| PackageError::UnknownNamespace {
                spec: spec.clone(),
                known: self
                    .store
                    .registries()
                    .iter()
                    .map(|r| (r.namespace.clone(), r.id.clone()))
                    .collect(),
            })?;
        if let Some(needs) = &registry.needs.platform
            && needs != self.platform
        {
            return Err(PackageError::WrongPlatform {
                spec: spec.clone(),
                registry: registry.id.clone(),
                needs: needs.clone(),
                have: self.platform.clone(),
            });
        }
        let toolchain = self.toolchain(spec, registry.needs.toolchain.as_ref(), &registry.id)?;
        let recipe = self.store.package(&registry.id, &spec.package.name);
        let usable: Vec<PackageVersion> = recipe
            .map(|r| r.usable_cached().into_iter().cloned().collect())
            .unwrap_or_default();
        let Some(version) = spec.package.version.clone() else {
            return Err(PackageError::MissingVersion {
                spec: PackageSpec {
                    toolchain: toolchain.clone(),
                    ..spec.clone()
                },
                cached: usable,
            });
        };
        if let Some(recipe) = recipe {
            let yanks: Vec<Yank> = recipe.yanks(&version).into_iter().cloned().collect();
            if !yanks.is_empty() {
                return Err(PackageError::Yanked {
                    spec: spec.clone(),
                    yanks,
                    alternatives: recipe.alternatives.clone(),
                    cached: usable,
                });
            }
        }
        let requires = registry
            .requires(
                self.provides,
                toolchain.as_ref().map(|tc| tc.version.as_str()),
            )
            .map_err(|message| PackageError::Context {
                spec: spec.clone(),
                registry: registry.id.clone(),
                message,
            })?;
        Ok(ResolvedPackage {
            registry: registry.id.clone(),
            package: spec.package.at(&version),
            cached: recipe.is_some_and(|r| r.cached.contains_key(&version)),
            version,
            toolchain,
            requires,
        })
    }

    fn toolchain(
        &self,
        spec: &PackageSpec,
        needs: Option<&ToolchainId>,
        registry: &Id,
    ) -> Result<Option<ToolchainRef>, PackageError> {
        let Some(needs) = needs else {
            return match &spec.toolchain {
                None => Ok(None),
                Some(_) => Err(PackageError::ToolchainNotNeeded {
                    spec: spec.clone(),
                    registry: registry.clone(),
                }),
            };
        };
        let candidates: Vec<ToolchainRef> = self
            .selected
            .iter()
            .filter(|tc| &tc.id == needs)
            .cloned()
            .collect();
        match &spec.toolchain {
            Some(tc) if &tc.id != needs => Err(PackageError::WrongToolchain {
                spec: spec.clone(),
                needs: needs.clone(),
                selected: candidates,
            }),
            Some(tc) if !candidates.contains(tc) => Err(PackageError::ToolchainNotSelected {
                spec: spec.clone(),
                selected: candidates,
            }),
            Some(tc) => Ok(Some(tc.clone())),
            None => match candidates.as_slice() {
                [] => Err(PackageError::NeedsToolchain {
                    spec: spec.clone(),
                    needs: needs.clone(),
                    available: self
                        .store
                        .toolchain_versions(needs, self.os)
                        .into_iter()
                        .cloned()
                        .collect(),
                }),
                [only] => Ok(Some(only.clone())),
                _ => Err(PackageError::AmbiguousToolchain {
                    spec: spec.clone(),
                    candidates,
                }),
            },
        }
    }
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PackageError::UnknownNamespace { spec, .. } => write!(
                f,
                "package {spec}: no registry has namespace {:?}",
                spec.package.namespace.as_str()
            ),
            PackageError::WrongPlatform {
                spec,
                registry,
                needs,
                have,
            } => write!(
                f,
                "package {spec}: packages from {registry} install into a {needs} platform, and this assignment's is {have}"
            ),
            PackageError::ToolchainNotNeeded { spec, registry } => write!(
                f,
                "package {spec}: packages from {registry} don't belong to a toolchain"
            ),
            PackageError::WrongToolchain { spec, needs, .. } => write!(
                f,
                "package {spec}: packages from {} belong to a {needs} toolchain",
                spec.package.namespace
            ),
            PackageError::ToolchainNotSelected { spec, .. } => {
                let tc = spec
                    .toolchain
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                write!(f, "package {spec}: the assignment doesn't select {tc}")
            }
            PackageError::NeedsToolchain { spec, needs, .. } => write!(
                f,
                "package {spec} belongs to a {needs} toolchain, and the assignment selects none"
            ),
            PackageError::AmbiguousToolchain { spec, candidates } => write!(
                f,
                "package {spec} could belong to {}; say which",
                join(candidates)
            ),
            PackageError::MissingVersion { spec, .. } => {
                write!(f, "package {spec} needs an exact version")
            }
            PackageError::Yanked { spec, yanks, .. } => {
                write!(f, "package {spec} is ")?;
                for (i, yank) in yanks.iter().enumerate() {
                    if i > 0 {
                        f.write_str("; and ")?;
                    }
                    yank.fmt(f)?;
                }
                Ok(())
            }
            PackageError::Duplicate { first, again } => {
                write!(
                    f,
                    "package {} is listed twice: {first} and {again}",
                    again.package.key()
                )
            }
            PackageError::Context {
                spec,
                registry,
                message,
            } => write!(
                f,
                "package {spec}: the recipes' {registry} context can't be filled in: {message}"
            ),
        }
    }
}

impl std::error::Error for PackageError {}

impl PackageError {
    /// How to fix it, kept out of `Display` so callers can show it apart.
    pub fn help(&self) -> Option<String> {
        match self {
            PackageError::UnknownNamespace { known, .. } if known.is_empty() => {
                Some("the recipes have no registries".to_owned())
            }
            PackageError::UnknownNamespace { known, .. } => Some(format!(
                "namespaces: {}",
                known
                    .iter()
                    .map(|(ns, id)| format!("{ns} ({id})"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            PackageError::WrongPlatform { needs, .. } => Some(format!(
                "remove it, or use the {needs} platform (`platform: {{ kind: {needs} }}`)"
            )),
            PackageError::ToolchainNotNeeded { spec, .. } => {
                Some(format!("write it as {}", spec.package))
            }
            PackageError::WrongToolchain {
                spec,
                selected,
                needs,
            } => Some(if selected.is_empty() {
                format!(
                    "add a {needs} toolchain to `toolchains:`, then write it as {needs}:<version>/{}",
                    spec.package
                )
            } else {
                ways(selected, spec)
            }),
            PackageError::ToolchainNotSelected { spec, selected } => {
                let tc = spec
                    .toolchain
                    .as_ref()
                    .map(ToString::to_string)
                    .unwrap_or_default();
                Some(if selected.is_empty() {
                    format!("add {tc} to `toolchains:`")
                } else {
                    format!("add {tc} to `toolchains:`, or {}", ways(selected, spec))
                })
            }
            PackageError::NeedsToolchain {
                needs, available, ..
            } => Some(if available.is_empty() {
                format!("the recipes have no {needs} toolchain for this os")
            } else {
                format!(
                    "add one to `toolchains:`: {}",
                    available
                        .iter()
                        .map(|v| format!("{needs}:{v}"))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }),
            PackageError::AmbiguousToolchain { spec, candidates } => Some(ways(candidates, spec)),
            PackageError::MissingVersion { spec, cached } => Some(if cached.is_empty() {
                format!("write it as {spec}@<version>")
            } else {
                let written: Vec<String> = cached
                    .iter()
                    .map(|v| with_version(spec, v).to_string())
                    .collect();
                format!("cached versions, newest first: {}", written.join(", "))
            }),
            PackageError::Yanked {
                spec,
                alternatives,
                cached,
                ..
            } => {
                let mut options = Vec::new();
                if let Some(newest) = cached.first() {
                    options.push(with_version(spec, newest).to_string());
                }
                options.extend(alternatives.iter().map(ToString::to_string));
                (!options.is_empty()).then(|| format!("use {} instead", options.join(" or ")))
            }
            PackageError::Duplicate { .. } => Some("keep one".to_owned()),
            PackageError::Context { .. } => None,
        }
    }
}

fn with_version(spec: &PackageSpec, version: &PackageVersion) -> PackageSpec {
    PackageSpec {
        package: spec.package.at(version),
        toolchain: spec.toolchain.clone(),
    }
}

/// `write it as python:3.11/pypi:numpy@1 or python:3.12/pypi:numpy@1`
fn ways(toolchains: &[ToolchainRef], spec: &PackageSpec) -> String {
    let written: Vec<String> = toolchains
        .iter()
        .map(|tc| {
            PackageSpec {
                package: spec.package.clone(),
                toolchain: Some(tc.clone()),
            }
            .to_string()
        })
        .collect();
    format!("write it as {}", written.join(" or "))
}

fn join(tcs: &[ToolchainRef]) -> String {
    tcs.iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(" or ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::store::fixture_store;

    const SHA: &str = "19831ffcbbb1a8b9be4ee442b79c690f03eb7c9ce6d51827b4e3fd811defdced";
    const DIGEST: &str = "sha256:2f6a1c4e0d8b9a7c6e5f4d3c2b1a09f8e7d6c5b4a39281706f5e4d3c2b1a0f9e";
    const OS: &str = "id: os-a\nupstream: base:1\nimage: pedagog/a:1\nhooks:\n  build:\n    init: []\n  pkg:\n    install:\n      args: [packages]\n      steps: []\n";
    const WORKSPACE: &str = "platform: workspace\nos: os-a\nprovides: { vscode: \"1.127.0\" }\nhooks:\n  build:\n    steps: []\n  entrypoint: [code-server]\n";
    const UPLOAD: &str = "platform: upload\nos: os-a\nhooks:\n  build:\n    steps: []\n";

    fn registry(id: &str, namespace: &str, needs: &str, requires: &str) -> String {
        format!(
            "id: {id}\nnamespace: {namespace}\ncontract: 1\ninterface: {{ image: \"ghcr.io/x/{id}:1@{DIGEST}\" }}\nneeds: {needs}\ncontext: {{ requires: {requires} }}\ninstall: {{ build: \"i {{file}}\", session: \"i {{file}}\" }}\n"
        )
    }

    fn store() -> RecipeStore {
        let file =
            format!("{{ files: {{ any: {{ url: https://x.org/a, sha256: {SHA}, size: 1 }} }} }}");
        let open_vsx = registry(
            "open-vsx",
            "vscode",
            "{ platform: workspace }",
            "{ vscode: \"{platform.vscode}\" }",
        );
        let pypi = registry(
            "pypi",
            "pypi",
            "{ toolchain: python }",
            "{ python: \"{toolchain.python}\" }",
        );
        let analyzer = format!(
            "id: rust-lang.rust-analyzer\nregistry: open-vsx\nlicence: MIT OR Apache-2.0\ncached:\n  \"0.3.3113\": {file}\n  \"0.3.3200\": {file}\n  \"0.3.2900\": {file}\nyanked:\n  - {{ versions: \">=0.3.3200\", reason: security, note: CVE-2026-1, since: 2026-12-19 }}\n"
        );
        let pylance = "id: ms-python.vscode-pylance\nregistry: open-vsx\nyanked:\n  - { versions: \"*\", reason: licence, note: Microsoft-only, since: 2026-12-19 }\nalternatives: [vscode:detachhead.basedpyright]\n";
        let tc =
            |id: &str, v: &str| format!("id: {id}\nversion: \"{v}\"\nos: os-a\ncoexist: true\n");
        fixture_store(&[
            ("os/a.yaml", OS),
            ("platforms/workspace.yaml", WORKSPACE),
            ("platforms/upload.yaml", UPLOAD),
            ("registries/open-vsx.yaml", &open_vsx),
            ("registries/pypi.yaml", &pypi),
            ("packages/open-vsx/analyzer.yaml", &analyzer),
            ("packages/open-vsx/pylance.yaml", pylance),
            ("toolchains/py311.yaml", &tc("python", "3.11")),
            ("toolchains/py312.yaml", &tc("python", "3.12")),
            ("toolchains/gcc.yaml", &tc("gcc", "13")),
        ])
        .unwrap()
    }

    fn assignment(kind: &str, toolchains: &str, packages: &str) -> AssignmentYaml {
        let yaml = format!(
            "id: t\nname: T\nenvironment:\n  os: os-a\n  platform: {{ kind: {kind} }}\n  toolchains: {toolchains}\n  packages: {packages}\n"
        );
        serde_yaml::from_str(&yaml).unwrap()
    }

    fn check(
        kind: &str,
        toolchains: &str,
        packages: &str,
    ) -> Result<Vec<ResolvedPackage>, Vec<PackageError>> {
        resolve_packages(&assignment(kind, toolchains, packages), &store())
    }

    /// The one error, its message and its help.
    fn error(kind: &str, toolchains: &str, packages: &str) -> (PackageError, String, String) {
        let mut errs = check(kind, toolchains, packages).unwrap_err();
        assert_eq!(errs.len(), 1, "{errs:?}");
        let e = errs.remove(0);
        let (message, help) = (e.to_string(), e.help().unwrap_or_default());
        (e, message, help)
    }

    #[test]
    fn packages_resolve_with_their_registry_toolchain_and_context() {
        let ok = check(
            "workspace",
            "[python:3.12, gcc:13]",
            "[vscode:rust-lang.rust-analyzer@0.3.3113, pypi:numpy@1.26.4, \"python:3.12/pypi:sympy@1.13.3\"]",
        )
        .unwrap();
        assert_eq!(ok[0].registry.as_str(), "open-vsx");
        assert!(ok[0].cached);
        assert_eq!(ok[0].toolchain, None);
        assert_eq!(ok[0].requires["vscode"], "1.127.0");
        assert_eq!(
            ok[1].toolchain.as_ref().unwrap().to_string(),
            "python:3.12",
            "inferred: the only python"
        );
        assert!(!ok[1].cached, "fetched");
        assert_eq!(ok[1].requires["python"], "3.12");
        assert_eq!(ok[2].package.to_string(), "pypi:sympy@1.13.3");
    }

    #[test]
    fn an_unknown_namespace_lists_the_known_ones() {
        let (e, message, help) = error("workspace", "[]", "[npm:left-pad@1.3.0]");
        assert!(matches!(e, PackageError::UnknownNamespace { .. }));
        assert_eq!(
            message,
            "package npm:left-pad@1.3.0: no registry has namespace \"npm\""
        );
        assert_eq!(help, "namespaces: vscode (open-vsx), pypi (pypi)");
    }

    #[test]
    fn a_package_for_another_platform_says_which() {
        let (_, message, help) = error("upload", "[]", "[vscode:rust-lang.rust-analyzer@0.3.3113]");
        assert_eq!(
            message,
            "package vscode:rust-lang.rust-analyzer@0.3.3113: packages from open-vsx install into a workspace platform, and this assignment's is upload"
        );
        assert_eq!(
            help,
            "remove it, or use the workspace platform (`platform: { kind: workspace }`)"
        );
    }

    #[test]
    fn a_toolchain_where_none_is_needed_is_refused() {
        let (_, message, help) = error(
            "workspace",
            "[python:3.12]",
            "[\"python:3.12/vscode:a.b@1\"]",
        );
        assert_eq!(
            message,
            "package python:3.12/vscode:a.b@1: packages from open-vsx don't belong to a toolchain"
        );
        assert_eq!(help, "write it as vscode:a.b@1");
    }

    #[test]
    fn the_wrong_toolchain_shows_the_right_ones() {
        let (_, message, help) = error(
            "workspace",
            "[python:3.12, gcc:13]",
            "[\"gcc:13/pypi:numpy@1.26.4\"]",
        );
        assert_eq!(
            message,
            "package gcc:13/pypi:numpy@1.26.4: packages from pypi belong to a python toolchain"
        );
        assert_eq!(help, "write it as python:3.12/pypi:numpy@1.26.4");
        let (_, _, help) = error("workspace", "[gcc:13]", "[\"gcc:13/pypi:numpy@1.26.4\"]");
        assert_eq!(
            help,
            "add a python toolchain to `toolchains:`, then write it as python:<version>/pypi:numpy@1.26.4"
        );
    }

    #[test]
    fn a_toolchain_the_assignment_doesnt_select_is_refused() {
        let (_, message, help) = error(
            "workspace",
            "[python:3.12]",
            "[\"python:3.11/pypi:numpy@1.26.4\"]",
        );
        assert_eq!(
            message,
            "package python:3.11/pypi:numpy@1.26.4: the assignment doesn't select python:3.11"
        );
        assert_eq!(
            help,
            "add python:3.11 to `toolchains:`, or write it as python:3.12/pypi:numpy@1.26.4"
        );
        let (_, _, help) = error("workspace", "[]", "[\"python:3.11/pypi:numpy@1.26.4\"]");
        assert_eq!(help, "add python:3.11 to `toolchains:`");
    }

    #[test]
    fn a_package_without_its_toolchain_lists_the_recipes_versions() {
        let (_, message, help) = error("workspace", "[gcc:13]", "[pypi:numpy@1.26.4]");
        assert_eq!(
            message,
            "package pypi:numpy@1.26.4 belongs to a python toolchain, and the assignment selects none"
        );
        assert_eq!(help, "add one to `toolchains:`: python:3.11, python:3.12");
    }

    #[test]
    fn two_matching_toolchains_list_each_way_to_write_it() {
        let (e, message, help) = error(
            "workspace",
            "[python:3.11, python:3.12]",
            "[pypi:numpy@1.26.4]",
        );
        assert!(matches!(e, PackageError::AmbiguousToolchain { .. }));
        assert_eq!(
            message,
            "package pypi:numpy@1.26.4 could belong to python:3.11 or python:3.12; say which"
        );
        assert_eq!(
            help,
            "write it as python:3.11/pypi:numpy@1.26.4 or python:3.12/pypi:numpy@1.26.4"
        );
    }

    #[test]
    fn addons_count_as_selected_toolchains() {
        let store = store();
        let mut a = assignment("workspace", "[gcc:13]", "[pypi:numpy@1.26.4]");
        a.environment.toolchains[0].addons.push(
            crate::recipe::assignment::ToolchainPick::try_from("python:3.12".to_owned()).unwrap(),
        );
        let ok = resolve_packages(&a, &store).unwrap();
        assert_eq!(ok[0].toolchain.as_ref().unwrap().to_string(), "python:3.12");
    }

    #[test]
    fn a_missing_version_lists_the_cached_ones() {
        let (_, message, help) = error("workspace", "[]", "[vscode:rust-lang.rust-analyzer]");
        assert_eq!(
            message,
            "package vscode:rust-lang.rust-analyzer needs an exact version"
        );
        assert_eq!(
            help,
            "cached versions, newest first: vscode:rust-lang.rust-analyzer@0.3.3113, vscode:rust-lang.rust-analyzer@0.3.2900",
            "0.3.3200 is yanked"
        );
        let (_, message, help) = error("workspace", "[python:3.12]", "[pypi:numpy]");
        assert_eq!(
            message, "package python:3.12/pypi:numpy needs an exact version",
            "with its toolchain"
        );
        assert_eq!(help, "write it as python:3.12/pypi:numpy@<version>");
    }

    #[test]
    fn a_yanked_version_says_why_and_what_instead() {
        let (_, message, help) = error(
            "workspace",
            "[]",
            "[vscode:rust-lang.rust-analyzer@0.3.3200]",
        );
        assert_eq!(
            message,
            "package vscode:rust-lang.rust-analyzer@0.3.3200 is yanked (security) since 2026-12-19: CVE-2026-1"
        );
        assert_eq!(help, "use vscode:rust-lang.rust-analyzer@0.3.3113 instead");
        let (_, message, help) = error(
            "workspace",
            "[]",
            "[vscode:ms-python.vscode-pylance@2025.1.1]",
        );
        assert_eq!(
            message,
            "package vscode:ms-python.vscode-pylance@2025.1.1 is yanked (licence) since 2026-12-19: Microsoft-only"
        );
        assert_eq!(help, "use vscode:detachhead.basedpyright instead");
    }

    #[test]
    fn a_package_listed_twice_is_refused_unless_for_two_toolchains() {
        let (_, message, help) = error(
            "workspace",
            "[python:3.12]",
            "[pypi:numpy@1.26.4, { id: pypi:numpy, version: 2.2.1, toolchain: python:3.12 }]",
        );
        assert_eq!(
            message,
            "package pypi:numpy is listed twice: pypi:numpy@1.26.4 and python:3.12/pypi:numpy@2.2.1"
        );
        assert_eq!(help, "keep one");
        let ok = check(
            "workspace",
            "[python:3.11, python:3.12]",
            "[\"python:3.11/pypi:numpy@1.26.4\", \"python:3.12/pypi:numpy@1.26.4\"]",
        )
        .unwrap();
        assert_eq!(ok.len(), 2);
    }

    #[test]
    fn every_packages_problem_is_reported() {
        let errs = check("upload", "[]", "[npm:x@1, vscode:a.b@1, pypi:numpy]").unwrap_err();
        assert_eq!(errs.len(), 3, "{errs:?}");
        let report = packages_report(&errs);
        assert!(
            report.starts_with("package npm:x@1: no registry has namespace \"npm\"\n  help: namespaces: vscode (open-vsx), pypi (pypi)\npackage vscode:a.b@1: "),
            "{report}"
        );
        assert_eq!(report.lines().count(), 6, "{report}");
    }

    #[test]
    fn valid_packages_warn_that_they_arent_installed_yet() {
        let ok = check(
            "workspace",
            "[python:3.12]",
            "[pypi:numpy@1.26.4, vscode:ms-python.python@2025.6.1]",
        )
        .unwrap();
        assert_eq!(
            packages_warning(&ok).unwrap(),
            "packages aren't installed yet: numpy, ms-python.python"
        );
        assert_eq!(packages_warning(&[]), None);
    }

    #[test]
    fn a_platform_without_what_the_registry_needs_is_a_recipes_problem() {
        let e = PackageError::Context {
            spec: PackageSpec::try_from("vscode:a.b@1").unwrap(),
            registry: Id::try_from("open-vsx".to_owned()).unwrap(),
            message: "unknown key \"vscode\"".to_owned(),
        };
        assert_eq!(
            e.to_string(),
            "package vscode:a.b@1: the recipes' open-vsx context can't be filled in: unknown key \"vscode\""
        );
        assert_eq!(e.help(), None);
    }
}
