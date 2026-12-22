//! What `hammer registries lock` asks for: each package's version (the
//! newest stable one that fits, or the one pinned), in a context read from
//! the recipes (the workspace's VS Code version, say). The contract's lock
//! takes exact versions, so versions are picked here from `versions`, the
//! same way through the instance and locally.

use std::collections::BTreeMap;

use pedagog_core::recipe::primitives::PackageVersion;
use pedagog_core::recipe::store::RecipeStore;
use pedagog_registry::v1::{Context, Missing, Target, Version, Wanted};

/// A package to lock: `ID`, or `ID@VERSION` to pin one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asked {
    pub id: String,
    pub version: Option<String>,
}

pub fn parse_asked(s: &str) -> Result<Asked, String> {
    match s.rsplit_once('@') {
        None if !s.is_empty() => Ok(Asked {
            id: s.to_owned(),
            version: None,
        }),
        Some((id, version)) if !id.is_empty() && !version.is_empty() => Ok(Asked {
            id: id.to_owned(),
            version: Some(version.to_owned()),
        }),
        _ => Err(format!("{s:?} isn't ID or ID@VERSION")),
    }
}

/// A version picked for the lock, and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub wanted: Wanted,
    pub why: String,
}

impl Chosen {
    pub fn line(&self) -> String {
        format!("{}@{} ({})", self.wanted.id, self.wanted.version, self.why)
    }
}

/// What packages run in, from the registry's recipe and the platform it
/// needs (`vscode: "{platform.vscode}"` with the workspace's `provides`),
/// with `overrides` (`--requires`) applied over it.
pub fn context_requires(
    store: Option<&RecipeStore>,
    registry: &str,
    overrides: Vec<(String, String)>,
) -> Result<BTreeMap<String, String>, String> {
    let from_recipes = match store {
        Some(store) => recipe_requires(store, registry),
        None => Err(
            "lock reads what packages run in (the workspace's VS Code version) from the \
             recipes: set HAMMER_RECIPES or pass --recipes"
                .to_owned(),
        ),
    };
    let mut requires = match from_recipes {
        Ok(requires) => requires,
        Err(_) if !overrides.is_empty() => BTreeMap::new(),
        Err(e) => return Err(e),
    };
    requires.extend(overrides);
    Ok(requires)
}

/// What the registry's recipe says it lacks (`context.missing`), for the
/// interface's notes; none without recipes or that recipe.
pub fn context_missing(store: Option<&RecipeStore>, registry: &str) -> BTreeMap<String, Missing> {
    let Some(recipe) = store.and_then(|store| {
        store
            .registries()
            .into_iter()
            .find(|r| r.id.as_str() == registry)
    }) else {
        return BTreeMap::new();
    };
    recipe
        .context
        .missing
        .iter()
        .map(|(id, missing)| {
            let missing = Missing {
                why: missing.why.clone(),
                remedy: missing.remedy.clone(),
            };
            (id.clone(), missing)
        })
        .collect()
}

fn recipe_requires(
    store: &RecipeStore,
    registry: &str,
) -> Result<BTreeMap<String, String>, String> {
    let recipe = store
        .registries()
        .into_iter()
        .find(|r| r.id.as_str() == registry)
        .ok_or_else(|| format!("the recipes define no registry {registry:?}"))?;
    let Some(kind) = &recipe.needs.platform else {
        return recipe.requires(&BTreeMap::new(), None);
    };
    let mut found: Vec<BTreeMap<String, String>> = Vec::new();
    for platform in store.list_platforms() {
        if &platform.platform != kind {
            continue;
        }
        let requires = recipe.requires(&platform.provides, None)?;
        if !found.contains(&requires) {
            found.push(requires);
        }
    }
    match found.len() {
        0 => Err(format!(
            "the recipes have no {kind} platform for {registry}"
        )),
        1 => Ok(found.remove(0)),
        _ => Err(format!(
            "the recipes' {kind} platforms differ in what {registry}'s packages run in: \
             give it with --requires (e.g. {})",
            found[0]
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(" ")
        )),
    }
}

/// `{key} {value}` for each requirement, as people name them.
pub fn requires_words(requires: &BTreeMap<String, String>) -> String {
    requires
        .iter()
        .map(|(key, value)| match key.as_str() {
            "vscode" => format!("VS Code {value}"),
            "python" => format!("Python {value}"),
            other => format!("{other} {value}"),
        })
        .collect::<Vec<_>>()
        .join(" and ")
}

/// A version runs in the context (each range it names for what the context
/// has) and has files for every target in it.
fn fits(version: &Version, context: &Context) -> bool {
    let runs_in = version.requires.iter().all(|(key, range)| {
        context.requires.get(key).is_none_or(|have| {
            PackageVersion::try_from(have.clone()).is_ok_and(|have| have.satisfies(range))
        })
    });
    let has_files = version.targets.is_empty()
        || version.targets.contains(&Target::Any)
        || context.targets.iter().all(|t| version.targets.contains(t));
    runs_in && has_files
}

/// The newest stable version that fits, unless `asked` pins one, which
/// must fit.
pub fn choose(asked: &Asked, versions: &[Version], context: &Context) -> Result<Chosen, String> {
    let mut stable: Vec<&Version> = versions
        .iter()
        .filter(|v| !v.prerelease && fits(v, context))
        .collect();
    stable.sort_by(|a, b| newest_first(&a.version, &b.version));
    let newest = stable.first().map(|v| v.version.as_str());
    let context_words = requires_words(&context.requires);
    let fitting = if context_words.is_empty() {
        String::new()
    } else {
        format!(" {context_words}")
    };
    let wanted = |version: &str| Wanted {
        id: asked.id.clone(),
        version: version.to_owned(),
    };
    match &asked.version {
        None => match newest {
            Some(version) => Ok(Chosen {
                wanted: wanted(version),
                why: if context_words.is_empty() {
                    "newest".to_owned()
                } else {
                    format!("newest that fits{fitting}")
                },
            }),
            None => Err(format!(
                "no stable version of {} fits{fitting} for {}",
                asked.id,
                targets_words(&context.targets)
            )),
        },
        Some(pinned) => {
            let found = versions.iter().find(|v| &v.version == pinned);
            if found.is_some_and(|v| fits(v, context)) {
                return Ok(Chosen {
                    wanted: wanted(pinned),
                    why: "pinned".to_owned(),
                });
            }
            let problem = match found {
                None => format!("{} has no version {pinned}", asked.id),
                Some(v) => format!(
                    "{}@{pinned} doesn't fit{fitting} for {}{}",
                    asked.id,
                    targets_words(&context.targets),
                    needs_words(v)
                ),
            };
            Err(match newest {
                Some(newest) => format!("{problem}: the newest that fits is {newest}"),
                None => format!("{problem}, and no stable version does"),
            })
        }
    }
}

fn targets_words(targets: &[Target]) -> String {
    targets
        .iter()
        .map(|t| t.as_str())
        .collect::<Vec<_>>()
        .join(" and ")
}

/// ` (it needs vscode ^1.130.0)`, when it names what it runs in.
fn needs_words(version: &Version) -> String {
    if version.requires.is_empty() {
        return String::new();
    }
    let needs: Vec<String> = version
        .requires
        .iter()
        .map(|(key, range)| format!("{key} {range}"))
        .collect();
    format!(" (it needs {})", needs.join(", "))
}

fn newest_first(a: &str, b: &str) -> std::cmp::Ordering {
    match (
        PackageVersion::try_from(a.to_owned()),
        PackageVersion::try_from(b.to_owned()),
    ) {
        (Ok(a), Ok(b)) => PackageVersion::newest_first(&a, &b),
        _ => b.cmp(a),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(v: &str, prerelease: bool, vscode: &str) -> Version {
        Version {
            version: v.into(),
            prerelease,
            licence: None,
            targets: vec![Target::Any],
            requires: [("vscode".to_owned(), vscode.to_owned())].into(),
        }
    }

    fn context(vscode: &str) -> Context {
        Context {
            targets: vec![Target::LinuxX64, Target::LinuxArm64],
            requires: [("vscode".to_owned(), vscode.to_owned())].into(),
            missing: Default::default(),
        }
    }

    fn python() -> Vec<Version> {
        vec![
            version("2026.15.0", true, "^1.127.0"),
            version("2026.20.0", false, "^1.130.0"),
            version("2026.14.0", false, "^1.120.0"),
            version("2026.9.0", false, "^1.100.0"),
        ]
    }

    fn asked(s: &str) -> Asked {
        parse_asked(s).unwrap()
    }

    #[test]
    fn a_package_is_an_id_with_an_optional_version() {
        assert_eq!(
            parse_asked("ms-python.python"),
            Ok(Asked {
                id: "ms-python.python".into(),
                version: None
            })
        );
        assert_eq!(
            asked("ms-python.python@2026.14.0").version.as_deref(),
            Some("2026.14.0")
        );
        for bad in ["", "@1", "a@"] {
            assert!(parse_asked(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_newest_stable_version_that_fits_is_chosen() {
        let chosen = choose(&asked("ms-python.python"), &python(), &context("1.127.0")).unwrap();
        assert_eq!(
            chosen.line(),
            "ms-python.python@2026.14.0 (newest that fits VS Code 1.127.0)",
            "2026.15.0 is a pre-release and 2026.20.0 needs a newer VS Code"
        );
        let newer = choose(&asked("ms-python.python"), &python(), &context("1.130.0")).unwrap();
        assert_eq!(newer.wanted.version, "2026.20.0");
    }

    #[test]
    fn a_version_without_files_for_a_target_doesnt_fit() {
        let mut x64_only = version("2026.16.0", false, "^1.120.0");
        x64_only.targets = vec![Target::LinuxX64];
        let mut versions = python();
        versions.push(x64_only);
        let both = choose(&asked("ms-python.python"), &versions, &context("1.127.0")).unwrap();
        assert_eq!(both.wanted.version, "2026.14.0");
        let mut x64 = context("1.127.0");
        x64.targets = vec![Target::LinuxX64];
        let x64 = choose(&asked("ms-python.python"), &versions, &x64).unwrap();
        assert_eq!(x64.wanted.version, "2026.16.0");
    }

    #[test]
    fn a_pin_that_fits_is_kept() {
        let chosen = choose(
            &asked("ms-python.python@2026.9.0"),
            &python(),
            &context("1.127.0"),
        )
        .unwrap();
        assert_eq!(chosen.line(), "ms-python.python@2026.9.0 (pinned)");
    }

    #[test]
    fn a_pin_that_doesnt_fit_names_the_newest_that_does() {
        let error = choose(
            &asked("ms-python.python@2026.20.0"),
            &python(),
            &context("1.127.0"),
        )
        .unwrap_err();
        assert_eq!(
            error,
            "ms-python.python@2026.20.0 doesn't fit VS Code 1.127.0 for linux-x64 and \
             linux-arm64 (it needs vscode ^1.130.0): the newest that fits is 2026.14.0"
        );
        let error = choose(
            &asked("ms-python.python@1.0.0"),
            &python(),
            &context("1.127.0"),
        )
        .unwrap_err();
        assert_eq!(
            error,
            "ms-python.python has no version 1.0.0: the newest that fits is 2026.14.0"
        );
        let error = choose(&asked("ms-python.python"), &python(), &context("1.0.0")).unwrap_err();
        assert!(error.starts_with("no stable version of ms-python.python fits VS Code 1.0.0"));
    }

    fn store(platforms: &[&str]) -> RecipeStore {
        static STORES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = STORES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("hammer-lock-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let digest = "sha256:".to_owned() + &"ab".repeat(32);
        let mut files = vec![(
            "registries/open-vsx.yaml".to_owned(),
            format!(
                "id: open-vsx\nnamespace: vscode\ncontract: 1\ninterface: {{ image: \"ghcr.io/x/open-vsx:1@{digest}\" }}\nneeds: {{ platform: workspace }}\ncontext: {{ requires: {{ vscode: \"{{platform.vscode}}\" }}, missing: {{ ms-python.vscode-pylance: {{ why: \"Not here.\", remedy: \"Add detachhead.basedpyright.\" }} }} }}\ninstall: {{ build: \"i {{file}}\", session: \"i {{file}}\" }}\n"
            ),
        )];
        for (n, vscode) in platforms.iter().enumerate() {
            files.push((format!("os/{n}.yaml"), format!(
                "id: os-{n}\nupstream: base:1\nimage: pedagog/a:1\nhooks:\n  build:\n    init: []\n  pkg:\n    install:\n      args: [packages]\n      steps: []\n"
            )));
            files.push((format!("platforms/{n}/workspace.yaml"), format!(
                "platform: workspace\nos: [os-{n}]\nprovides: {{ vscode: \"{vscode}\" }}\nhooks:\n  build:\n    steps: []\n  entrypoint: [run]\n"
            )));
        }
        for (rel, src) in files {
            std::fs::create_dir_all(dir.join(&rel).parent().unwrap()).unwrap();
            std::fs::write(dir.join(&rel), src).unwrap();
        }
        let store = RecipeStore::load(std::slice::from_ref(&dir)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        store
    }

    #[test]
    fn vs_codes_version_comes_from_the_workspace_platform() {
        let one = store(&["1.127.0"]);
        assert_eq!(
            context_requires(Some(&one), "open-vsx", Vec::new()),
            Ok([("vscode".to_owned(), "1.127.0".to_owned())].into())
        );
        assert_eq!(
            context_requires(Some(&one), "pypi", Vec::new()),
            Err("the recipes define no registry \"pypi\"".to_owned())
        );
        let two = store(&["1.127.0", "1.130.0"]);
        let error = context_requires(Some(&two), "open-vsx", Vec::new()).unwrap_err();
        assert!(error.contains("give it with --requires"), "{error}");
        let error = context_requires(None, "open-vsx", Vec::new()).unwrap_err();
        assert!(
            error.contains("set HAMMER_RECIPES or pass --recipes"),
            "{error}"
        );
    }

    #[test]
    fn what_the_registry_lacks_comes_from_its_recipe() {
        let one = store(&["1.127.0"]);
        assert_eq!(
            context_missing(Some(&one), "open-vsx"),
            [(
                "ms-python.vscode-pylance".to_owned(),
                Missing {
                    why: "Not here.".into(),
                    remedy: Some("Add detachhead.basedpyright.".into()),
                }
            )]
            .into()
        );
        assert!(context_missing(Some(&one), "pypi").is_empty());
        assert!(context_missing(None, "open-vsx").is_empty());
    }

    #[test]
    fn requires_overrides_the_recipes() {
        let override_ = vec![("vscode".to_owned(), "1.130.0".to_owned())];
        let one = store(&["1.127.0"]);
        assert_eq!(
            context_requires(Some(&one), "open-vsx", override_.clone()),
            Ok([("vscode".to_owned(), "1.130.0".to_owned())].into())
        );
        let two = store(&["1.127.0", "1.130.0"]);
        assert_eq!(
            context_requires(Some(&two), "open-vsx", override_.clone()),
            Ok([("vscode".to_owned(), "1.130.0".to_owned())].into()),
            "it settles platforms that differ"
        );
        assert_eq!(
            context_requires(None, "open-vsx", override_),
            Ok([("vscode".to_owned(), "1.130.0".to_owned())].into()),
            "or stands in for missing recipes"
        );
    }
}
