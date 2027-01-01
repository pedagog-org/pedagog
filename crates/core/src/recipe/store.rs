use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use crate::recipe::os::OsDef;
use crate::recipe::package::PackageRecipe;
use crate::recipe::platform::{PlatformKind, PlatformRecipe};
use crate::recipe::primitives::{
    ArgHook, Id, Namespace, OsId, PackageName, Step, ToolchainId, Version,
};
use crate::recipe::registry::RegistryRecipe;
use crate::recipe::resolve::params::token_roots;
use crate::recipe::toolchain::ToolchainRecipe;

pub struct RecipeStore {
    os: HashMap<OsId, OsDef>,
    platforms: HashMap<PlatformKind, Vec<PlatformRecipe>>,
    toolchains: HashMap<(ToolchainId, Version), ToolchainRecipe>,
    toolchain_paths: HashMap<(ToolchainId, Version), PathBuf>,
    registries: HashMap<Id, (RegistryRecipe, PathBuf)>,
    packages: HashMap<(Id, PackageName), (PackageRecipe, PathBuf)>,
}

#[derive(Debug)]
pub struct LoadError {
    pub path: PathBuf,
    pub message: String,
}

impl RecipeStore {
    pub fn load(dirs: &[PathBuf]) -> Result<Self, Vec<LoadError>> {
        let mut store = RecipeStore {
            os: HashMap::new(),
            platforms: HashMap::new(),
            toolchains: HashMap::new(),
            toolchain_paths: HashMap::new(),
            registries: HashMap::new(),
            packages: HashMap::new(),
        };
        let mut errors: Vec<LoadError> = Vec::new();

        for dir in dirs {
            Self::collect_dir(dir, &mut store, &mut errors);
        }
        store.check_addon_declarations(&mut errors);
        store.check_requirements(&mut errors);
        store.check_toolchain_reviews(&mut errors);
        store.check_registries(&mut errors);
        store.check_packages(&mut errors);

        if errors.is_empty() {
            Ok(store)
        } else {
            Err(errors)
        }
    }

    fn collect_dir(dir: &Path, store: &mut RecipeStore, errors: &mut Vec<LoadError>) {
        for subdir in ["os", "platforms", "toolchains", "registries", "packages"] {
            let base = dir.join(subdir);
            if !base.exists() {
                continue;
            }
            for entry in WalkDir::new(&base)
                .into_iter()
                .filter_map(|e| e.ok())
                .filter(|e| e.path().extension().is_some_and(|x| x == "yaml"))
            {
                let path = entry.path().to_owned();
                let src = match std::fs::read_to_string(&path) {
                    Ok(s) => s,
                    Err(e) => {
                        errors.push(LoadError {
                            path,
                            message: e.to_string(),
                        });
                        continue;
                    }
                };
                match subdir {
                    "os" => load_yaml::<OsDef>(&src, path, store, errors),
                    "platforms" => load_yaml::<PlatformRecipe>(&src, path, store, errors),
                    "toolchains" => load_yaml::<ToolchainRecipe>(&src, path, store, errors),
                    "registries" => load_yaml::<RegistryRecipe>(&src, path, store, errors),
                    "packages" => load_yaml::<PackageRecipe>(&src, path, store, errors),
                    _ => {}
                }
            }
        }
    }

    /// Every declared addon version must be a real toolchain recipe that shares
    /// at least one OS with the toolchain declaring it.
    fn check_addon_declarations(&self, errors: &mut Vec<LoadError>) {
        for (key, tc) in &self.toolchains {
            let mut problems = Vec::new();
            for (addon_id, versions) in &tc.addons {
                if addon_id == &tc.id {
                    problems.push(format!("{} lists itself as an addon", tc.id));
                    continue;
                }
                for version in versions {
                    match self.toolchains.get(&(addon_id.clone(), version.clone())) {
                        None => problems.push(format!(
                            "declares addon {addon_id}:{version}, but no such toolchain recipe exists"
                        )),
                        Some(addon) if !addon.os.iter().any(|os| tc.os.contains(os)) => {
                            problems.push(format!(
                                "declares addon {addon_id}:{version}, which supports none of this toolchain's os ({})",
                                tc.os.iter().map(|o| o.as_str()).collect::<Vec<_>>().join(", ")
                            ));
                        }
                        Some(_) => {}
                    }
                }
            }
            let path = self.toolchain_paths.get(key).cloned().unwrap_or_default();
            errors.extend(problems.into_iter().map(|message| LoadError {
                path: path.clone(),
                message,
            }));
        }
    }

    /// Every required version is a real toolchain recipe sharing an OS with the
    /// one requiring it, and requirements never lead back to where they started.
    fn check_requirements(&self, errors: &mut Vec<LoadError>) {
        let path_of = |key: &(ToolchainId, Version)| {
            self.toolchain_paths.get(key).cloned().unwrap_or_default()
        };
        for (key, tc) in &self.toolchains {
            let mut problems = Vec::new();
            for (required, versions) in &tc.requires {
                if required == &tc.id {
                    problems.push(format!("{} requires itself", tc.id));
                    continue;
                }
                if versions.is_empty() {
                    problems.push(format!("requires {required} but accepts no version of it"));
                }
                for version in versions {
                    match self.toolchains.get(&(required.clone(), version.clone())) {
                        None => problems.push(format!(
                            "requires {required}:{version}, but no such toolchain recipe exists"
                        )),
                        Some(r) if !r.os.iter().any(|os| tc.os.contains(os)) => {
                            problems.push(format!(
                                "requires {required}:{version}, which supports none of this toolchain's os ({})",
                                tc.os.iter().map(|o| o.as_str()).collect::<Vec<_>>().join(", ")
                            ));
                        }
                        Some(_) => {}
                    }
                }
            }
            errors.extend(problems.into_iter().map(|message| LoadError {
                path: path_of(key),
                message,
            }));
        }
        for cycle in self.requirement_cycles() {
            let path: Vec<String> = cycle
                .iter()
                .chain(cycle.first())
                .map(|(id, v)| format!("{id}:{v}"))
                .collect();
            errors.push(LoadError {
                path: path_of(&cycle[0]),
                message: format!("requirements form a cycle: {}", path.join(" → ")),
            });
        }
    }

    /// Each cycle among the recipes' `requires`, once, starting at its least
    /// toolchain.
    fn requirement_cycles(&self) -> BTreeSet<Vec<(ToolchainId, Version)>> {
        type Key = (ToolchainId, Version);
        fn visit(
            store: &RecipeStore,
            key: &Key,
            stack: &mut Vec<Key>,
            done: &mut BTreeSet<Key>,
            cycles: &mut BTreeSet<Vec<Key>>,
        ) {
            if let Some(pos) = stack.iter().position(|k| k == key) {
                let mut cycle = stack[pos..].to_vec();
                let least = (0..cycle.len()).min_by_key(|&i| &cycle[i]).unwrap_or(0);
                cycle.rotate_left(least);
                cycles.insert(cycle);
                return;
            }
            if done.contains(key) {
                return;
            }
            let Some(tc) = store.toolchains.get(key) else {
                return;
            };
            stack.push(key.clone());
            for (required, versions) in &tc.requires {
                for version in versions.iter().filter(|_| required != &tc.id) {
                    visit(
                        store,
                        &(required.clone(), version.clone()),
                        stack,
                        done,
                        cycles,
                    );
                }
            }
            stack.pop();
            done.insert(key.clone());
        }
        let mut keys: Vec<&Key> = self.toolchains.keys().collect();
        keys.sort();
        let (mut done, mut cycles) = (BTreeSet::new(), BTreeSet::new());
        for key in keys {
            visit(self, key, &mut Vec::new(), &mut done, &mut cycles);
        }
        cycles
    }

    /// A toolchain's yanks cover its own version, and its alternatives exist.
    fn check_toolchain_reviews(&self, errors: &mut Vec<LoadError>) {
        for (key, tc) in &self.toolchains {
            let path = self.toolchain_paths.get(key).cloned().unwrap_or_default();
            let mut problems = Vec::new();
            if tc.yanked.iter().any(|y| y.versions.is_some()) {
                problems.push(format!(
                    "a toolchain's yank covers its own version ({}); leave out `versions`",
                    tc.tc()
                ));
            }
            for alt in &tc.alternatives {
                if !self
                    .toolchains
                    .contains_key(&(alt.id.clone(), alt.version.clone()))
                {
                    problems.push(format!("alternative {alt} has no toolchain recipe"));
                }
            }
            errors.extend(problems.into_iter().map(|message| LoadError {
                path: path.clone(),
                message,
            }));
        }
    }

    /// Namespaces are unique, and a registry's `{platform.<key>}` is provided
    /// by every platform recipe of the kind it needs.
    fn check_registries(&self, errors: &mut Vec<LoadError>) {
        let mut by_namespace: HashMap<&Namespace, Vec<&Id>> = HashMap::new();
        for (registry, _) in self.registries.values() {
            by_namespace
                .entry(&registry.namespace)
                .or_default()
                .push(&registry.id);
        }
        for (registry, path) in self.registries.values() {
            let mut problems = Vec::new();
            let mut sharing = by_namespace[&registry.namespace].clone();
            if sharing.len() > 1 {
                sharing.sort();
                problems.push(format!(
                    "namespace {:?} is also used by {}",
                    registry.namespace.as_str(),
                    sharing
                        .iter()
                        .filter(|id| **id != &registry.id)
                        .map(|id| id.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            if let Some(kind) = &registry.needs.platform {
                for platform in self.platforms.get(kind).into_iter().flatten() {
                    if let Err(e) = registry.requires(&platform.provides, Some("")) {
                        let os: Vec<&str> = platform.os.iter().map(|o| o.as_str()).collect();
                        problems.push(format!(
                            "context.requires: the {kind} platform for {} doesn't provide it ({e}); add it to the platform's `provides`",
                            os.join(", ")
                        ));
                    }
                }
            }
            errors.extend(problems.into_iter().map(|message| LoadError {
                path: path.clone(),
                message,
            }));
        }
    }

    /// A package recipe's registry exists, and its alternatives name known
    /// namespaces.
    fn check_packages(&self, errors: &mut Vec<LoadError>) {
        for ((registry, _), (package, path)) in &self.packages {
            let mut problems = Vec::new();
            if !self.registries.contains_key(registry) {
                problems.push(format!(
                    "registry {:?} has no recipe in registries/",
                    registry.as_str()
                ));
            }
            for alt in &package.alternatives {
                if self.registry_for(&alt.namespace).is_none() {
                    problems.push(format!(
                        "alternative {alt}: no registry has namespace {:?}",
                        alt.namespace.as_str()
                    ));
                }
            }
            errors.extend(problems.into_iter().map(|message| LoadError {
                path: path.clone(),
                message,
            }));
        }
    }

    // Primary lookups

    pub fn os(&self, id: &OsId) -> Option<&OsDef> {
        self.os.get(id)
    }

    pub fn platform(&self, kind: PlatformKind, os: &OsId) -> Option<&PlatformRecipe> {
        self.platforms
            .get(&kind)?
            .iter()
            .find(|r| r.os.contains(os))
    }

    pub fn toolchain(
        &self,
        id: &ToolchainId,
        version: &Version,
        os: &OsId,
    ) -> Option<&ToolchainRecipe> {
        let tc = self.toolchains.get(&(id.clone(), version.clone()))?;
        tc.os.contains(os).then_some(tc)
    }

    /// The registry whose packages are written `<namespace>:…`.
    pub fn registry_for(&self, namespace: &Namespace) -> Option<&RegistryRecipe> {
        self.registries
            .values()
            .map(|(r, _)| r)
            .find(|r| &r.namespace == namespace)
    }

    /// Every registry recipe, by id.
    pub fn registries(&self) -> Vec<&RegistryRecipe> {
        let mut all: Vec<&RegistryRecipe> = self.registries.values().map(|(r, _)| r).collect();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }

    pub fn package(&self, registry: &Id, name: &PackageName) -> Option<&PackageRecipe> {
        self.packages
            .get(&(registry.clone(), name.clone()))
            .map(|(p, _)| p)
    }

    /// The versions of a toolchain with recipes for `os`, oldest first.
    pub fn toolchain_versions(&self, id: &ToolchainId, os: &OsId) -> Vec<&Version> {
        let mut versions: Vec<&Version> = self
            .toolchains
            .values()
            .filter(|tc| &tc.id == id && tc.os.contains(os))
            .map(|tc| &tc.version)
            .collect();
        versions.sort();
        versions
    }
}

// Introspection methods — unused now, available for future subcommands.
#[allow(dead_code)]
impl RecipeStore {
    pub fn list_oses(&self) -> Vec<&OsId> {
        self.os.keys().collect()
    }

    pub fn list_platforms(&self) -> Vec<&PlatformRecipe> {
        self.platforms.values().flatten().collect()
    }

    pub fn list_toolchains(&self) -> Vec<&ToolchainRecipe> {
        self.toolchains.values().collect()
    }

    pub fn platforms_for_os(&self, os: &OsId) -> Vec<&PlatformRecipe> {
        self.platforms
            .values()
            .flatten()
            .filter(|r| r.os.contains(os))
            .collect()
    }

    pub fn toolchains_for_os(&self, os: &OsId) -> Vec<&ToolchainRecipe> {
        self.toolchains
            .values()
            .filter(|tc| tc.os.contains(os))
            .collect()
    }

    pub fn oses_for_platform(&self, kind: PlatformKind) -> Vec<&OsId> {
        self.platforms
            .get(&kind)
            .map(|recipes| recipes.iter().flat_map(|r| r.os.iter()).collect())
            .unwrap_or_default()
    }

    pub fn oses_for_toolchain(&self, id: &ToolchainId, version: &Version) -> Vec<&OsId> {
        self.toolchains
            .get(&(id.clone(), version.clone()))
            .map(|tc| tc.os.iter().collect())
            .unwrap_or_default()
    }
}

fn yaml_error_message(src: &str, err: &serde_yaml::Error) -> String {
    let parsed = super::problem::ParseError::from_yaml(src, err);
    let help = parsed
        .help
        .map(|h| format!("help: {h}\n"))
        .unwrap_or_default();
    let msg = parsed.message;
    let Some(loc) = err.location() else {
        return format!("{msg}\n{help}").trim_end().to_owned();
    };
    let line = loc.line();
    let col = loc.column();

    let lines: Vec<&str> = src.lines().collect();
    let mut out = msg.clone();
    out.push('\n');

    let start = line.saturating_sub(2);
    let end = (line + 1).min(lines.len());
    for (i, text) in lines.iter().enumerate().take(end).skip(start) {
        let lineno = i + 1;
        out.push_str(&format!("  {:>4} | {}\n", lineno, text));
        if lineno == line {
            out.push_str(&format!(
                "       | {}^\n",
                " ".repeat(col.saturating_sub(1))
            ));
        }
    }
    out.push_str(&help);
    out
}

trait Loadable: serde::de::DeserializeOwned {
    fn register(self, store: &mut RecipeStore, path: &Path, errors: &mut Vec<LoadError>);
}

impl Loadable for OsDef {
    fn register(self, store: &mut RecipeStore, path: &Path, errors: &mut Vec<LoadError>) {
        let pkg = &self.hooks.pkg;
        let mut problems = check_arg_hook("pkg.install", &pkg.install);
        if let Some(remove) = &pkg.remove {
            problems.extend(check_arg_hook("pkg.remove", remove));
        }
        errors.extend(problems.into_iter().map(|message| LoadError {
            path: path.to_owned(),
            message,
        }));
        if store.os.contains_key(&self.id) {
            errors.push(LoadError {
                path: path.to_owned(),
                message: format!("duplicate OS id {:?}: ignoring this file", self.id.as_str()),
            });
            return;
        }
        store.os.insert(self.id.clone(), self);
    }
}

impl Loadable for PlatformRecipe {
    fn register(self, store: &mut RecipeStore, path: &Path, errors: &mut Vec<LoadError>) {
        let has_runtime = !self.hooks.entrypoint.is_empty() || !self.hooks.ports.is_empty();
        let problem = if self.platform.has_session() && self.hooks.entrypoint.is_empty() {
            Some("needs an entrypoint (it runs a session)")
        } else if !self.platform.has_session() && has_runtime {
            Some("can't have an entrypoint or ports (it has no session)")
        } else {
            None
        };
        if let Some(problem) = problem {
            errors.push(LoadError {
                path: path.to_owned(),
                message: format!(
                    "platform {:?} {problem}: ignoring this file",
                    self.platform.as_str()
                ),
            });
            return;
        }
        let runtime = crate::recipe::runtime::problems(
            &self.hooks.build.params,
            self.platform.has_session(),
            &self.hooks.build.steps,
            &self.hooks.entrypoint,
            &self.hooks.ports,
        );
        if !runtime.is_empty() {
            errors.extend(runtime.into_iter().map(|p| LoadError {
                path: path.to_owned(),
                message: format!(
                    "platform {:?}: {p}: ignoring this file",
                    self.platform.as_str()
                ),
            }));
            return;
        }
        store
            .platforms
            .entry(self.platform.clone())
            .or_default()
            .push(self);
    }
}

impl Loadable for ToolchainRecipe {
    fn register(self, store: &mut RecipeStore, path: &Path, errors: &mut Vec<LoadError>) {
        let key = (self.id.clone(), self.version.clone());
        if store.toolchains.contains_key(&key) {
            errors.push(LoadError {
                path: path.to_owned(),
                message: format!(
                    "duplicate toolchain {:?} version {:?}: ignoring this file",
                    self.id.as_str(),
                    self.version.as_str()
                ),
            });
            return;
        }
        store.toolchain_paths.insert(key.clone(), path.to_owned());
        store.toolchains.insert(key, self);
    }
}

impl Loadable for RegistryRecipe {
    fn register(self, store: &mut RecipeStore, path: &Path, errors: &mut Vec<LoadError>) {
        errors.extend(self.problems().into_iter().map(|message| LoadError {
            path: path.to_owned(),
            message,
        }));
        if store.registries.contains_key(&self.id) {
            errors.push(LoadError {
                path: path.to_owned(),
                message: format!(
                    "duplicate registry {:?}: ignoring this file",
                    self.id.as_str()
                ),
            });
            return;
        }
        store
            .registries
            .insert(self.id.clone(), (self, path.to_owned()));
    }
}

impl Loadable for PackageRecipe {
    fn register(self, store: &mut RecipeStore, path: &Path, errors: &mut Vec<LoadError>) {
        errors.extend(self.problems().into_iter().map(|message| LoadError {
            path: path.to_owned(),
            message,
        }));
        let key = (self.registry.clone(), self.id.clone());
        if store.packages.contains_key(&key) {
            errors.push(LoadError {
                path: path.to_owned(),
                message: format!(
                    "duplicate package {} in registry {:?}: ignoring this file",
                    self.id,
                    self.registry.as_str()
                ),
            });
            return;
        }
        store.packages.insert(key, (self, path.to_owned()));
    }
}

/// An arg hook may only run commands, and may only reference its declared args.
fn check_arg_hook<A: Ord>(hook_name: &str, hook: &ArgHook<A>) -> Vec<String>
where
    for<'x> &'x A: Into<&'static str>,
{
    let declared: Vec<&'static str> = hook.args.iter().map(Into::into).collect();
    let mut problems = Vec::new();
    for step in &hook.steps {
        let Step::Run { run, .. } = step else {
            problems.push(format!(
                "{hook_name}: arg hook steps may not install packages"
            ));
            continue;
        };
        for cmd in run {
            match token_roots(cmd) {
                Ok(roots) => {
                    for root in roots.iter().filter(|r| !declared.contains(&r.as_str())) {
                        problems.push(format!(
                            "{hook_name}: {{{root}}} is not a declared arg (declared: {declared:?})"
                        ));
                    }
                }
                Err(e) => problems.push(format!("{hook_name}: {e}")),
            }
        }
    }
    problems
}

fn load_yaml<T: Loadable>(
    src: &str,
    path: PathBuf,
    store: &mut RecipeStore,
    errors: &mut Vec<LoadError>,
) {
    match serde_yaml::from_str::<T>(src) {
        Ok(r) => r.register(store, &path, errors),
        Err(e) => errors.push(LoadError {
            path,
            message: yaml_error_message(src, &e),
        }),
    }
}

/// Writes recipe files into a fresh temp directory and loads them.
#[cfg(test)]
pub(crate) fn fixture_store(files: &[(&str, &str)]) -> Result<RecipeStore, Vec<LoadError>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "pedagog-fixture-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    for (rel, src) in files {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, src).unwrap();
    }
    let store = RecipeStore::load(std::slice::from_ref(&dir));
    let _ = std::fs::remove_dir_all(&dir);
    store
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::os::PkgArg;

    const OS: &str = "id: os-a\nupstream: base:1\nimage: pedagog/a:1\nhooks:\n  build:\n    init: []\n  pkg:\n    install:\n      args: [packages]\n      steps: []\n";

    fn toolchain(id: &str, version: &str, os: &str, addons: &str) -> String {
        format!("id: {id}\nversion: \"{version}\"\nos: {os}\n{addons}")
    }

    fn load_errors(files: &[(&str, &str)]) -> Vec<String> {
        match fixture_store(files) {
            Ok(_) => vec![],
            Err(errs) => errs.into_iter().map(|e| e.message).collect(),
        }
    }

    #[test]
    fn a_recipe_that_doesnt_parse_says_what_where_and_how_to_fix_it() {
        let gcc = toolchain("gcc", "13", "os-a", "addons: 5\n");
        let errs = load_errors(&[("os/a.yaml", OS), ("toolchains/gcc.yaml", &gcc)]);
        assert_eq!(
            errs,
            [
                "addons: expected a map, found the number 5\n     3 | os: os-a\n     4 | addons: 5\n       |         ^\nhelp: write `key: value` lines, indented under this key\n"
            ]
        );
    }

    #[test]
    fn declared_addon_that_exists_on_shared_os_loads() {
        let gcc = toolchain("gcc", "13", "os-a", "addons:\n  gdb: [\"14\"]\n");
        let gdb = toolchain("gdb", "14", "[os-a, os-b]", "");
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("toolchains/gcc.yaml", &gcc),
            ("toolchains/gdb.yaml", &gdb),
        ]);
        assert!(errs.is_empty(), "{errs:?}");
    }

    #[test]
    fn declared_addon_without_recipe_is_a_load_error() {
        let gcc = toolchain("gcc", "13", "os-a", "addons:\n  gdb: [\"14\", \"15\"]\n");
        let gdb = toolchain("gdb", "14", "os-a", "");
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("toolchains/gcc.yaml", &gcc),
            ("toolchains/gdb.yaml", &gdb),
        ]);
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(errs[0].contains("gdb:15"), "{errs:?}");
    }

    #[test]
    fn declared_addon_on_other_os_only_is_a_load_error() {
        let gcc = toolchain("gcc", "13", "os-a", "addons:\n  gdb: [\"14\"]\n");
        let gdb = toolchain("gdb", "14", "os-b", "");
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("toolchains/gcc.yaml", &gcc),
            ("toolchains/gdb.yaml", &gdb),
        ]);
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(errs[0].contains("supports none"), "{errs:?}");
    }

    #[test]
    fn platform_runtime_must_match_its_kind() {
        let workspace = "platform: workspace\nos: os-a\nhooks:\n  build:\n    steps: []\n";
        let upload =
            "platform: upload\nos: os-a\nhooks:\n  build:\n    steps: []\n  ports: [\"8080\"]\n";
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("platforms/workspace.yaml", workspace),
            ("platforms/upload.yaml", upload),
        ]);
        assert_eq!(errs.len(), 2, "{errs:?}");
        assert!(
            errs.iter()
                .any(|e| e.contains("\"workspace\" needs an entrypoint")),
            "{errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.contains("\"upload\" can't have")),
            "{errs:?}"
        );
    }

    #[test]
    fn upload_platform_without_runtime_loads() {
        let upload = "platform: upload\nos: os-a\nhooks:\n  build:\n    steps: []\n";
        let store = fixture_store(&[("os/a.yaml", OS), ("platforms/upload.yaml", upload)]).unwrap();
        let os = OsId::try_from("os-a".to_owned()).unwrap();
        assert!(store.platform(PlatformKind::Upload, &os).is_some());
    }

    #[test]
    fn a_platform_with_bad_runtime_params_is_ignored() {
        let workspace = "platform: workspace\nos: os-a\nhooks:\n  build:\n    params:\n      terminal: {type: bool, default: true, runtime: true, label: Terminal}\n    steps:\n      - run: ['test {terminal} = true']\n  entrypoint: [run]\n";
        let upload = "platform: upload\nos: os-a\nhooks:\n  build:\n    params:\n      x: {type: bool, default: true, runtime: true, label: X}\n    steps: []\n";
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("platforms/workspace.yaml", workspace),
            ("platforms/upload.yaml", upload),
        ]);
        assert_eq!(errs.len(), 2, "{errs:?}");
        assert!(
            errs.iter()
                .any(|e| e.contains("\"workspace\": {terminal} is a runtime param")),
            "{errs:?}"
        );
        assert!(
            errs.iter()
                .any(|e| e.contains("\"upload\": runtime params need a session")),
            "{errs:?}"
        );
        let fine = workspace.replace("test {terminal} = true", "true");
        let store =
            fixture_store(&[("os/a.yaml", OS), ("platforms/workspace.yaml", &fine)]).unwrap();
        let os = OsId::try_from("os-a".to_owned()).unwrap();
        assert!(store.platform(PlatformKind::Workspace, &os).is_some());
    }

    #[test]
    fn required_toolchains_must_exist_on_a_shared_os() {
        let cpp = toolchain(
            "pedagog-c-cpp",
            "1",
            "os-a",
            "requires:\n  python: [\"3.11\", \"3.12\", \"3.13\"]\n  pedagog-pytest: []\n",
        );
        let py11 = toolchain("python", "3.11", "os-a", "");
        let py12 = toolchain("python", "3.12", "os-b", "");
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("toolchains/cpp.yaml", &cpp),
            ("toolchains/py11.yaml", &py11),
            ("toolchains/py12.yaml", &py12),
        ]);
        let mut errs = errs;
        errs.sort();
        assert_eq!(
            errs,
            [
                "requires pedagog-pytest but accepts no version of it",
                "requires python:3.12, which supports none of this toolchain's os (os-a)",
                "requires python:3.13, but no such toolchain recipe exists",
            ]
        );
    }

    #[test]
    fn a_requirement_cycle_is_a_load_error_reported_once() {
        let a = toolchain("a", "1", "os-a", "requires:\n  b: [\"1\"]\n");
        let b = toolchain("b", "1", "os-a", "requires:\n  c: [\"1\"]\n");
        let c = toolchain("c", "1", "os-a", "requires:\n  a: [\"1\"]\n");
        let d = toolchain("d", "1", "os-a", "requires:\n  a: [\"1\"]\n");
        let selfish = toolchain("e", "1", "os-a", "requires:\n  e: [\"2\"]\n");
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("toolchains/a.yaml", &a),
            ("toolchains/b.yaml", &b),
            ("toolchains/c.yaml", &c),
            ("toolchains/d.yaml", &d),
            ("toolchains/e.yaml", &selfish),
        ]);
        let mut errs = errs;
        errs.sort();
        assert_eq!(
            errs,
            [
                "e requires itself",
                "requirements form a cycle: a:1 → b:1 → c:1 → a:1",
            ]
        );
    }

    #[test]
    fn a_requirement_chain_without_a_cycle_loads() {
        let a = toolchain("a", "1", "os-a", "requires:\n  b: [\"1\"]\n  c: [\"1\"]\n");
        let b = toolchain("b", "1", "os-a", "requires:\n  c: [\"1\"]\n");
        let c = toolchain("c", "1", "os-a", "");
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("toolchains/a.yaml", &a),
            ("toolchains/b.yaml", &b),
            ("toolchains/c.yaml", &c),
        ]);
        assert!(errs.is_empty(), "{errs:?}");
    }

    #[test]
    fn self_addon_is_a_load_error() {
        let gcc = toolchain("gcc", "13", "os-a", "addons:\n  gcc: [\"13\"]\n");
        let errs = load_errors(&[("os/a.yaml", OS), ("toolchains/gcc.yaml", &gcc)]);
        assert!(errs.iter().any(|e| e.contains("itself")), "{errs:?}");
    }

    const DIGEST: &str = "sha256:2f6a1c4e0d8b9a7c6e5f4d3c2b1a09f8e7d6c5b4a39281706f5e4d3c2b1a0f9e";

    fn registry(id: &str, namespace: &str) -> String {
        format!(
            "id: {id}\nnamespace: {namespace}\ncontract: 1\ninterface: {{ image: \"ghcr.io/x/{id}:1@{DIGEST}\" }}\nneeds: {{ platform: workspace }}\ncontext: {{ requires: {{ vscode: \"{{platform.vscode}}\" }} }}\ninstall: {{ build: \"i {{file}}\", session: \"i {{file}}\" }}\n"
        )
    }

    const WORKSPACE: &str = "platform: workspace\nos: os-a\nprovides: { vscode: \"1.127.0\" }\nhooks:\n  build:\n    steps: []\n  entrypoint: [code-server]\n";

    #[test]
    fn registries_and_packages_load_and_are_found() {
        let open_vsx = registry("open-vsx", "vscode");
        let store = fixture_store(&[
            ("os/a.yaml", OS),
            ("platforms/workspace.yaml", WORKSPACE),
            ("registries/open-vsx.yaml", &open_vsx),
            (
                "packages/open-vsx/pylance.yaml",
                "id: ms-python.vscode-pylance\nregistry: open-vsx\nyanked:\n  - { versions: \"*\", reason: licence, note: Microsoft-only, since: 2026-12-19 }\nalternatives: [vscode:detachhead.basedpyright]\n",
            ),
        ])
        .unwrap();
        let namespace = Id::try_from("vscode".to_owned()).unwrap();
        let registry = store.registry_for(&namespace).unwrap();
        assert_eq!(registry.id.as_str(), "open-vsx");
        assert_eq!(store.registries().len(), 1);
        let name = PackageName::try_from("ms-python.vscode-pylance".to_owned()).unwrap();
        assert_eq!(store.package(&registry.id, &name).unwrap().yanked.len(), 1);
    }

    #[test]
    fn registry_and_package_problems_are_load_errors() {
        let mut bad_contract = registry("open-vsx", "vscode").replace("contract: 1", "contract: 9");
        bad_contract.push_str("network: [\"*.open-vsx.org\"]\n");
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("platforms/workspace.yaml", WORKSPACE),
            ("registries/open-vsx.yaml", &bad_contract),
            ("registries/other.yaml", &registry("other", "vscode")),
            (
                "packages/pypi/numpy.yaml",
                "id: numpy\nregistry: pypi\nalternatives: [conda:numpy]\n",
            ),
        ]);
        assert!(
            errs.iter()
                .any(|e| e.contains("contract 9 isn't supported")),
            "{errs:?}"
        );
        assert!(
            errs.iter()
                .any(|e| e.contains("namespace \"vscode\" is also used by other")),
            "{errs:?}"
        );
        assert!(
            errs.iter()
                .any(|e| e.contains("registry \"pypi\" has no recipe")),
            "{errs:?}"
        );
        assert!(errs.iter().any(|e| e.contains("alternative conda:numpy: no registry has namespace \"conda\"")), "{errs:?}");
        assert_eq!(errs.len(), 5, "{errs:?}");
    }

    #[test]
    fn a_registry_needs_what_its_platform_provides() {
        let bare = WORKSPACE.replace("provides: { vscode: \"1.127.0\" }\n", "");
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("platforms/workspace.yaml", &bare),
            ("registries/open-vsx.yaml", &registry("open-vsx", "vscode")),
        ]);
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(
            errs[0].contains("the workspace platform for os-a doesn't provide it"),
            "{errs:?}"
        );
        assert!(
            errs[0].contains("add it to the platform's `provides`"),
            "{errs:?}"
        );
    }

    #[test]
    fn toolchain_yanks_leave_out_versions_and_alternatives_exist() {
        let py38 = toolchain(
            "python",
            "3.8",
            "os-a",
            "yanked:\n  - { versions: \"*\", reason: end-of-life, note: n, since: 2026-12-19 }\nalternatives: [python:3.12, python:3.13]\n",
        );
        let py312 = toolchain("python", "3.12", "os-a", "");
        let errs = load_errors(&[
            ("os/a.yaml", OS),
            ("toolchains/py38.yaml", &py38),
            ("toolchains/py312.yaml", &py312),
        ]);
        assert_eq!(errs.len(), 2, "{errs:?}");
        assert!(
            errs.iter().any(|e| e.contains("leave out `versions`")),
            "{errs:?}"
        );
        assert!(
            errs.iter()
                .any(|e| e.contains("alternative python:3.13 has no toolchain recipe")),
            "{errs:?}"
        );
    }

    fn hook(yaml: &str) -> ArgHook<PkgArg> {
        serde_yaml::from_str(yaml).unwrap()
    }

    #[test]
    fn arg_hook_with_declared_tokens_passes() {
        let h = hook(
            "args: [packages]\nsteps:\n  - run: ['apt-get install -y {packages} ${HOME} {{x}}']\n",
        );
        assert!(check_arg_hook("pkg.install", &h).is_empty());
    }

    #[test]
    fn arg_hook_undeclared_token_is_reported() {
        let h = hook("args: [packages]\nsteps:\n  - run: ['apt-get install -y {pacakges}']\n");
        let problems = check_arg_hook("pkg.install", &h);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("{pacakges}"), "{problems:?}");
    }

    #[test]
    fn arg_hook_token_without_any_declared_args_is_reported() {
        let h = hook("steps:\n  - run: ['apt-get install -y {packages}']\n");
        assert_eq!(check_arg_hook("pkg.install", &h).len(), 1);
    }

    #[test]
    fn arg_hook_install_step_is_reported() {
        let h = hook("args: [packages]\nsteps:\n  - packages: [gcc]\n");
        let problems = check_arg_hook("pkg.install", &h);
        assert!(problems[0].contains("may not install"), "{problems:?}");
    }
}
