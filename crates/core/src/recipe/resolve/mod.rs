// ResolveError is large, but it's built at most once per invocation on the
// error path; boxing would only add noise.
#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::num::NonZeroU16;

use crate::recipe::assignment::{AssignmentYaml, Testing, ToolchainPick, ToolchainSelection};
use crate::recipe::os::PkgArg;
use crate::recipe::platform::{PlatformKind, PlatformSpec, SUBMISSION_DIR, check_submission_dir};
use crate::recipe::primitives::ingredient::pins;
use crate::recipe::primitives::{
    ArgHook, Command, HookParams, Ingredient, OsId, ParamVal, Pin, PkgName, Step, Target,
    ToolchainId, ToolchainRef, Version,
};
use crate::recipe::render::{
    AssignmentFiles, BuildPlan, ImageSpec, Layer, LayerSource, ResolvedStep, Runtime,
    SessionSettings, ToolchainOrigin,
};
use crate::recipe::runtime::{self, RuntimeParam};
use crate::recipe::store::RecipeStore;
use crate::recipe::toolchain::ToolchainRecipe;

mod error;
mod packages;
pub(crate) mod params;
pub use error::{ConflictEntry, ResolveError};
pub use packages::{
    PackageError, ResolvedPackage, packages_report, packages_warning, resolve_packages,
};
use params::{interpolate, interpolate_args, resolve_one};

const STUDENT_USER: &str = "student";

type Params = HashMap<String, ParamVal>;

/// Resolve a reusable OS base image (no assignment context).
/// For a build on `target` (which file each ingredient pins).
pub fn resolve_base(
    os_id: &OsId,
    store: &RecipeStore,
    target: Target,
) -> Result<ImageSpec, ResolveError> {
    let os = os_artifact(os_id, store, target)?;
    Ok(ImageSpec::Base {
        upstream: os.upstream.to_owned(),
        image: os.image.to_owned(),
        os: os.init,
    })
}

/// Resolve a full assignment image: every build phase plus runtime.
/// For a build on `target` (which file each ingredient pins).
pub fn resolve(
    assignment: &AssignmentYaml,
    store: &RecipeStore,
    target: Target,
) -> Result<ImageSpec, ResolveError> {
    let env = &assignment.environment;
    let os = os_artifact(&env.os, store, target)?;
    let platform = platform_artifact(&env.platform, &os, store, target)?;
    let toolchain = toolchain_layers(
        &env.toolchains,
        assignment.testing.as_ref(),
        &os,
        store,
        target,
    )?;
    let assignment_layer = Layer {
        source: LayerSource::Assignment(assignment.id.clone()),
        steps: resolve_steps(&env.steps, os.pkg_install, &Params::new())?,
        ingredients: Vec::new(),
    };

    Ok(ImageSpec::Full {
        upstream: os.upstream.to_owned(),
        base_image: os.image.to_owned(),
        plan: BuildPlan {
            os: os.init,
            platform: platform.layer,
            toolchain,
            assignment: assignment_layer,
            os_cleanup: os.cleanup,
        },
        runtime: Runtime {
            user: STUDENT_USER.to_owned(),
            entrypoint: platform.entrypoint,
            params: platform.runtime_params,
        },
        ports: platform.ports,
        network: env.network.clone(),
        testing: assignment.testing.clone(),
        files: AssignmentFiles::default(),
        session: env.platform.kind.has_session().then(|| SessionSettings {
            spec: assignment.session.clone().unwrap_or_default(),
            snapshot: assignment.snapshot.clone().unwrap_or_default(),
            submission_dir: platform.submission_dir,
        }),
    })
}

// ---- Per-recipe artifacts ----------------------------------------------------

struct OsArtifact<'a> {
    id: &'a OsId,
    upstream: &'a str,
    image: &'a str,
    pkg_install: &'a ArgHook<PkgArg>,
    init: Layer,
    cleanup: Layer,
}

fn os_artifact<'a>(
    os_id: &OsId,
    store: &'a RecipeStore,
    target: Target,
) -> Result<OsArtifact<'a>, ResolveError> {
    let os = store
        .os(os_id)
        .ok_or_else(|| ResolveError::OsNotFound(os_id.clone()))?;
    let pkg_install = &os.hooks.pkg.install;
    let empty = Params::new();
    let ingredients = || target_pins(&os.ingredients, target, &LayerSource::Os(os.id.clone()));
    Ok(OsArtifact {
        id: &os.id,
        upstream: &os.upstream,
        image: &os.image,
        pkg_install,
        init: Layer {
            source: LayerSource::Os(os.id.clone()),
            steps: resolve_steps(&os.hooks.build.init, pkg_install, &empty)?,
            ingredients: ingredients()?,
        },
        cleanup: Layer {
            source: LayerSource::OsCleanup(os.id.clone()),
            steps: resolve_steps(&os.hooks.build.cleanup, pkg_install, &empty)?,
            ingredients: ingredients()?,
        },
    })
}

struct PlatformArtifact {
    layer: Layer,
    entrypoint: Vec<String>,
    ports: Vec<u16>,
    runtime_params: Vec<RuntimeParam>,
    submission_dir: Option<String>,
}

fn platform_artifact(
    spec: &PlatformSpec,
    os: &OsArtifact,
    store: &RecipeStore,
    target: Target,
) -> Result<PlatformArtifact, ResolveError> {
    let platform =
        store
            .platform(spec.kind.clone(), os.id)
            .ok_or_else(|| ResolveError::PlatformNotFound {
                kind: spec.kind.clone(),
                os: os.id.clone(),
            })?;
    let params = build_params(&platform.hooks.build.params, &spec.params)
        .map_err(ResolveError::InvalidParams)?;
    let runtime_params = runtime::of_platform(&platform.hooks.build.params, &spec.params)
        .map_err(ResolveError::InvalidParams)?;
    if spec.kind == PlatformKind::Workspace {
        check_submission_dir(&params).map_err(ResolveError::InvalidParams)?;
    }
    let submission_dir = match params.get(SUBMISSION_DIR) {
        Some(ParamVal::Str(dir)) => Some(dir.trim_end_matches('/'))
            .filter(|d| !d.is_empty() && *d != ".")
            .map(str::to_owned),
        _ => None,
    };
    let entrypoint = interpolate_args(&platform.hooks.entrypoint, &params)
        .map_err(|message| interp_error("platform entrypoint", message))?;
    let ports = interpolate_args(&platform.hooks.ports, &params)
        .map_err(|message| interp_error("platform ports", message))?
        .iter()
        .map(|p| parse_port(p))
        .collect::<Result<Vec<_>, _>>()?;
    let source = LayerSource::Platform(spec.kind.clone());
    Ok(PlatformArtifact {
        layer: Layer {
            ingredients: target_pins(&platform.ingredients, target, &source)?,
            source,
            steps: resolve_steps(&platform.hooks.build.steps, os.pkg_install, &params)?,
        },
        entrypoint,
        ports,
        runtime_params,
        submission_dir,
    })
}

/// The platform's build params, resolved: the file's over the recipe's
/// defaults. Runtime params are left to the session (the file may set them,
/// as their file layer).
fn build_params(decls: &HookParams, file: &Params) -> Result<Params, String> {
    if let Some(key) = file.keys().find(|k| !decls.contains_key(k)) {
        return Err(format!("unknown param {key:?}"));
    }
    decls
        .iter()
        .filter(|(_, p)| !p.runtime)
        .map(|(key, p)| Ok((key.clone(), resolve_one(key, &p.def, file.get(key))?)))
        .collect()
}

fn toolchain_layers(
    selections: &[ToolchainSelection],
    testing: Option<&Testing>,
    os: &OsArtifact,
    store: &RecipeStore,
    target: Target,
) -> Result<Vec<Layer>, ResolveError> {
    let mut picked = pick_toolchains(selections, testing, os.id, store)?;
    add_requirements(&mut picked, os.id, store)?;
    check_yanks(&picked, os.id, store)?;
    check_versions(&picked)?;
    install_order(picked)?
        .into_iter()
        .map(|p| {
            let source = LayerSource::Toolchain {
                tc: p.tc,
                origins: p.origins,
                newest_accepted: p.newest_accepted,
            };
            Ok(Layer {
                steps: resolve_steps(&p.recipe.steps, os.pkg_install, &p.recipe.params)?,
                ingredients: target_pins(&p.recipe.ingredients, target, &source)?,
                source,
            })
        })
        .collect()
}

/// A layer's pins for `target`; a recipe without its file says which.
fn target_pins(
    ingredients: &[Ingredient],
    target: Target,
    source: &LayerSource,
) -> Result<Vec<Pin>, ResolveError> {
    pins(ingredients, target).map_err(|missing| {
        let (kind, id) = crate::recipe::render::containerfile::layer_env(source);
        ResolveError::MissingTarget {
            recipe: format!("{kind}/{id}"),
            missing,
        }
    })
}

struct Picked<'a> {
    tc: ToolchainRef,
    recipe: &'a ToolchainRecipe,
    origins: Vec<ToolchainOrigin>,
    /// True only if every assignment entry for this toolchain is marked `!`.
    allow_coexist: bool,
    /// The picked toolchains meeting its recipe's `requires`.
    requires: Vec<ToolchainRef>,
    /// Added for its requirers, not picked by the assignment.
    newest_accepted: bool,
}

/// Expands selections into install order (each toolchain followed by its
/// addons), merging exact id+version repeats into the first occurrence.
fn pick_toolchains<'a>(
    selections: &[ToolchainSelection],
    testing: Option<&Testing>,
    os: &OsId,
    store: &'a RecipeStore,
) -> Result<Vec<Picked<'a>>, ResolveError> {
    let helper = testing
        .map(|t| t.helper().map(|tc| (t, tc)))
        .transpose()
        .map_err(|message| interp_error("testing.framework", message))?;
    let mut helper_placed = false;
    let mut picked: Vec<Picked> = Vec::new();
    for sel in selections {
        let parent_ref = sel.parent.tc.clone();
        let parent = find_toolchain(&parent_ref, ToolchainOrigin::TopLevel, os, store)?;
        add_picked(&mut picked, &sel.parent, parent, ToolchainOrigin::TopLevel);
        for pick in &sel.addons {
            let addon = &pick.tc;
            let declared = parent.addons.get(&addon.id).cloned().unwrap_or_default();
            if !declared.contains(&addon.version) {
                return Err(ResolveError::AddonNotDeclared {
                    parent: parent_ref,
                    addon: addon.clone(),
                    declared,
                });
            }
            let origin = ToolchainOrigin::AddonOf(parent_ref.clone());
            let recipe = find_toolchain(addon, origin.clone(), os, store)?;
            add_picked(&mut picked, pick, recipe, origin);
        }
        // The framework's helper rides along with the first toolchain that
        // declares it compatible, right after that toolchain's own addons.
        if let Some((_, helper)) = &helper
            && !helper_placed
            && offers(parent, helper)
        {
            let origin = ToolchainOrigin::AddonOf(parent_ref.clone());
            let recipe = find_toolchain(helper, origin.clone(), os, store)?;
            let pick = ToolchainPick {
                tc: helper.clone(),
                allow_coexist: false,
            };
            add_picked(&mut picked, &pick, recipe, origin);
            helper_placed = true;
        }
    }
    if let Some((testing, helper)) = helper
        && !helper_placed
    {
        let offered_by = picked
            .iter()
            .filter(|p| p.origins.contains(&ToolchainOrigin::TopLevel))
            .filter_map(|p| {
                let versions = p.recipe.addons.get(&helper.id)?;
                Some((p.tc.clone(), versions.clone()))
            })
            .collect();
        return Err(ResolveError::FrameworkUnavailable {
            framework: testing.framework.clone(),
            helper,
            offered_by,
        });
    }
    Ok(picked)
}

fn offers(recipe: &ToolchainRecipe, addon: &ToolchainRef) -> bool {
    recipe
        .addons
        .get(&addon.id)
        .is_some_and(|versions| versions.contains(&addon.version))
}

fn find_toolchain<'a>(
    tc: &ToolchainRef,
    origin: ToolchainOrigin,
    os: &OsId,
    store: &'a RecipeStore,
) -> Result<&'a ToolchainRecipe, ResolveError> {
    store
        .toolchain(&tc.id, &tc.version, os)
        .ok_or_else(|| ResolveError::ToolchainNotFound {
            tc: tc.clone(),
            os: os.clone(),
            origin,
        })
}

fn add_picked<'a>(
    picked: &mut Vec<Picked<'a>>,
    pick: &ToolchainPick,
    recipe: &'a ToolchainRecipe,
    origin: ToolchainOrigin,
) {
    match picked.iter_mut().find(|p| p.tc == pick.tc) {
        Some(p) => {
            p.allow_coexist &= pick.allow_coexist;
            if !p.origins.contains(&origin) {
                p.origins.push(origin);
            }
        }
        None => picked.push(Picked {
            tc: pick.tc.clone(),
            recipe,
            origins: vec![origin],
            allow_coexist: pick.allow_coexist,
            requires: Vec::new(),
            newest_accepted: false,
        }),
    }
}

/// Meets every picked recipe's `requires`, chains included: a requirement the
/// assignment picks at an accepted version uses it; one it doesn't pick at all
/// is added at the newest version every requirer accepts.
fn add_requirements<'a>(
    picked: &mut Vec<Picked<'a>>,
    os: &OsId,
    store: &'a RecipeStore,
) -> Result<(), ResolveError> {
    loop {
        let mut missing: Vec<&ToolchainId> = Vec::new();
        for p in picked.iter() {
            for id in p.recipe.requires.keys() {
                if !missing.contains(&id) && !picked.iter().any(|q| &q.tc.id == id) {
                    missing.push(id);
                }
            }
        }
        if missing.is_empty() {
            break;
        }
        for id in missing {
            let requirers: Vec<(ToolchainRef, Vec<Version>)> = picked
                .iter()
                .filter_map(|p| Some((p.tc.clone(), p.recipe.requires.get(id)?.clone())))
                .collect();
            let accepted: Vec<&Version> = requirers[0]
                .1
                .iter()
                .filter(|v| requirers.iter().all(|(_, vs)| vs.contains(v)))
                .collect();
            let usable = |v: &&&Version| {
                store
                    .toolchain(id, v, os)
                    .is_some_and(|r| r.yanked.is_empty())
            };
            let Some(version) = accepted
                .iter()
                .filter(usable)
                .max()
                .or_else(|| accepted.iter().max())
            else {
                return Err(ResolveError::RequirementsDisagree {
                    id: id.clone(),
                    requirers,
                });
            };
            let tc = ToolchainRef {
                id: id.clone(),
                version: (*version).clone(),
            };
            let origins: Vec<ToolchainOrigin> = requirers
                .into_iter()
                .map(|(r, _)| ToolchainOrigin::RequiredBy(r))
                .collect();
            let recipe = find_toolchain(&tc, origins[0].clone(), os, store)?;
            picked.push(Picked {
                tc,
                recipe,
                origins,
                allow_coexist: false,
                requires: Vec::new(),
                newest_accepted: true,
            });
        }
    }
    for i in 0..picked.len() {
        let (requirer, recipe) = (picked[i].tc.clone(), picked[i].recipe);
        for (id, accepted) in &recipe.requires {
            let Some(j) = (0..picked.len())
                .filter(|&j| &picked[j].tc.id == id && accepted.contains(&picked[j].tc.version))
                .max_by(|&a, &b| picked[a].tc.version.cmp(&picked[b].tc.version))
            else {
                return Err(ResolveError::RequiredVersionRefused {
                    requirer,
                    id: id.clone(),
                    accepted: accepted.clone(),
                    picked: picked
                        .iter()
                        .filter(|p| &p.tc.id == id)
                        .map(|p| (p.tc.version.clone(), p.origins.clone()))
                        .collect(),
                });
            };
            let origin = ToolchainOrigin::RequiredBy(requirer.clone());
            if !picked[j].origins.contains(&origin) {
                picked[j].origins.push(origin);
            }
            let required = picked[j].tc.clone();
            picked[i].requires.push(required);
        }
    }
    Ok(())
}

/// The picked order, except that what a toolchain requires installs before it
/// (with the parent of an addon pulled up that way).
fn install_order(picked: Vec<Picked>) -> Result<Vec<Picked>, ResolveError> {
    let index = |tc: &ToolchainRef| picked.iter().position(|p| &p.tc == tc);
    let deps: Vec<Vec<usize>> = picked
        .iter()
        .map(|p| {
            let parent = match p.origins.first() {
                Some(ToolchainOrigin::AddonOf(parent)) => index(parent),
                _ => None,
            };
            parent
                .into_iter()
                .chain(p.requires.iter().filter_map(index))
                .collect()
        })
        .collect();
    fn visit(
        i: usize,
        deps: &[Vec<usize>],
        path: &mut Vec<usize>,
        order: &mut Vec<usize>,
    ) -> Result<(), Vec<usize>> {
        if order.contains(&i) {
            return Ok(());
        }
        if let Some(pos) = path.iter().position(|&p| p == i) {
            let mut cycle = path[pos..].to_vec();
            cycle.push(i);
            return Err(cycle);
        }
        path.push(i);
        for &d in &deps[i] {
            visit(d, deps, path, order)?;
        }
        path.pop();
        order.push(i);
        Ok(())
    }
    let mut order = Vec::new();
    for i in 0..picked.len() {
        visit(i, &deps, &mut Vec::new(), &mut order).map_err(|cycle| {
            ResolveError::RequiresCycle(cycle.iter().map(|&c| picked[c].tc.clone()).collect())
        })?;
    }
    let mut slots: Vec<Option<Picked>> = picked.into_iter().map(Some).collect();
    Ok(order.into_iter().filter_map(|i| slots[i].take()).collect())
}

/// Checks and builds refuse a yanked toolchain, and say what to use instead.
fn check_yanks(picked: &[Picked], os: &OsId, store: &RecipeStore) -> Result<(), ResolveError> {
    let Some(p) = picked.iter().find(|p| !p.recipe.yanked.is_empty()) else {
        return Ok(());
    };
    let others = store
        .toolchain_versions(&p.tc.id, os)
        .into_iter()
        .filter(|v| {
            store
                .toolchain(&p.tc.id, v, os)
                .is_some_and(|r| r.yanked.is_empty())
        })
        .cloned()
        .collect();
    Err(ResolveError::Yanked {
        tc: p.tc.clone(),
        yanks: p.recipe.yanked.clone(),
        alternatives: p.recipe.alternatives.clone(),
        others,
    })
}

/// One toolchain id at several versions is allowed only when each of those
/// versions either sets `coexist` in its recipe or is marked `!` on every
/// assignment entry for it.
fn check_versions(picked: &[Picked]) -> Result<(), ResolveError> {
    let mut checked: Vec<&ToolchainId> = Vec::new();
    for p in picked {
        if checked.contains(&&p.tc.id) {
            continue;
        }
        checked.push(&p.tc.id);
        let group: Vec<&Picked> = picked.iter().filter(|q| q.tc.id == p.tc.id).collect();
        if group.len() < 2 || group.iter().all(|q| q.recipe.coexist || q.allow_coexist) {
            continue;
        }
        let entries = group
            .iter()
            .map(|q| ConflictEntry {
                version: q.tc.version.clone(),
                origins: q.origins.clone(),
                allowed_by_parent: q
                    .origins
                    .iter()
                    .filter_map(|origin| match origin {
                        ToolchainOrigin::AddonOf(parent) => {
                            let recipe = picked.iter().find(|r| &r.tc == parent)?.recipe;
                            let allowed = recipe.addons.get(&p.tc.id).cloned().unwrap_or_default();
                            Some((parent.clone(), allowed))
                        }
                        ToolchainOrigin::TopLevel | ToolchainOrigin::RequiredBy(_) => None,
                    })
                    .collect(),
                coexist: q.recipe.coexist,
                allow_coexist: q.allow_coexist,
            })
            .collect();
        return Err(ResolveError::VersionConflict {
            id: p.tc.id.clone(),
            entries,
        });
    }
    Ok(())
}

// ---- Steps -------------------------------------------------------------------

fn resolve_steps(
    steps: &[Step],
    pkg_install: &ArgHook<PkgArg>,
    params: &Params,
) -> Result<Vec<ResolvedStep>, ResolveError> {
    steps
        .iter()
        .map(|s| resolve_step(s, pkg_install, params))
        .collect()
}

fn resolve_step(
    step: &Step,
    pkg_install: &ArgHook<PkgArg>,
    params: &Params,
) -> Result<ResolvedStep, ResolveError> {
    match step {
        Step::Run { name, run } => {
            let commands = run
                .iter()
                .map(|s| {
                    interpolate(s, params)
                        .map(Command)
                        .map_err(|message| interp_error(&format!("step {name:?}"), message))
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(ResolvedStep {
                name: name.clone(),
                commands,
            })
        }
        Step::Install { name, packages } => {
            let mut args = Params::new();
            args.insert("packages".to_owned(), pkg_names(packages));
            let commands = expand_arg_hook(pkg_install, &args)
                .map_err(|message| interp_error("pkg.install hook", message))?;
            Ok(ResolvedStep {
                name: name.clone(),
                commands,
            })
        }
    }
}

/// Expand an OS arg-hook's steps by interpolating each command with `args`
/// (keyed by the hook's declared arg names, e.g. `packages`).
fn expand_arg_hook<A: Ord>(hook: &ArgHook<A>, args: &Params) -> Result<Vec<Command>, String> {
    let mut out = Vec::new();
    for step in &hook.steps {
        match step {
            Step::Run { run, .. } => {
                for cmd in run {
                    out.push(Command(interpolate(cmd, args)?));
                }
            }
            Step::Install { .. } => {
                return Err("arg hook steps may not contain 'install' entries".to_owned());
            }
        }
    }
    Ok(out)
}

fn interp_error(context: &str, message: String) -> ResolveError {
    ResolveError::Interpolation {
        context: context.to_owned(),
        message,
    }
}

fn parse_port(raw: &str) -> Result<u16, ResolveError> {
    raw.parse::<NonZeroU16>()
        .map(NonZeroU16::get)
        .map_err(|_| ResolveError::InvalidPort {
            raw: raw.to_owned(),
        })
}

fn pkg_names(packages: &[PkgName]) -> ParamVal {
    ParamVal::List(
        packages
            .iter()
            .map(|p| ParamVal::Str(p.as_str().to_owned()))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::recipe::network::NetworkSpec;

    fn arg_hook(yaml: &str) -> ArgHook<PkgArg> {
        serde_yaml::from_str(yaml).unwrap()
    }

    #[test]
    fn expand_arg_hook_substitutes_packages() {
        let hook =
            arg_hook("args: [packages]\nsteps:\n  - run: ['apt-get install -y {packages}']\n");
        let mut args = HashMap::new();
        args.insert(
            "packages".to_owned(),
            ParamVal::List(vec![
                ParamVal::Str("gcc".to_owned()),
                ParamVal::Str("make".to_owned()),
            ]),
        );
        let cmds = expand_arg_hook(&hook, &args).unwrap();
        assert_eq!(cmds.len(), 1);
        assert_eq!(cmds[0].0, "apt-get install -y gcc make");
    }

    #[test]
    fn expand_arg_hook_rejects_install_steps() {
        let hook = arg_hook("args: [packages]\nsteps:\n  - packages: [gcc]\n");
        let args = HashMap::new();
        assert!(expand_arg_hook(&hook, &args).is_err());
    }

    #[test]
    fn resolve_step_install_expands_via_pkg_hook() {
        let pkg = arg_hook("args: [packages]\nsteps:\n  - run: ['install {packages}']\n");
        let step: Step = serde_yaml::from_str("packages: [gcc-13, g++]\n").unwrap();
        let resolved = resolve_step(&step, &pkg, &HashMap::new()).unwrap();
        assert_eq!(resolved.commands[0].0, "install gcc-13 g++");
    }

    #[test]
    fn parse_port_accepts_valid_range() {
        assert_eq!(parse_port("8080").unwrap(), 8080);
        assert_eq!(parse_port("65535").unwrap(), 65535);
    }

    #[test]
    fn parse_port_rejects_zero_out_of_range_and_text() {
        for bad in ["0", "65536", "-1", "http", ""] {
            assert!(parse_port(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    // ---- Toolchain/addon resolution (fixture stores) ------------------------

    #[test]
    fn submission_dir_must_stay_inside_the_workspace() {
        let platform = "platform: workspace\nos: os-a\nhooks:\n  build:\n    params:\n      submission_dir:\n        type: str\n        default: \".\"\n    steps: []\n  entrypoint: [run]\n";
        let store = crate::recipe::store::fixture_store(&[
            ("os/a.yaml", FIX_OS),
            ("platforms/workspace.yaml", platform),
        ])
        .unwrap();
        let resolve_with = |dir: &str| {
            let params = if dir.is_empty() {
                String::new()
            } else {
                format!("\n    params: {{ submission_dir: '{dir}' }}")
            };
            let yaml = format!(
                "id: t\nname: T\nenvironment:\n  os: os-a\n  platform:\n    kind: workspace{params}\n"
            );
            let a: AssignmentYaml = serde_yaml::from_str(&yaml).unwrap();
            resolve(&a, &store, Target::LinuxArm64)
                .map(|spec| spec.submission_dir().map(str::to_owned))
        };
        assert_eq!(resolve_with("").unwrap(), None, "default `.`");
        assert_eq!(resolve_with(".").unwrap(), None);
        assert_eq!(resolve_with("src").unwrap().as_deref(), Some("src"));
        assert_eq!(resolve_with("src/").unwrap().as_deref(), Some("src"));
        for bad in ["../etc", "/home/student", "a/../../b"] {
            let err = resolve_with(bad).unwrap_err().to_string();
            assert!(err.contains("submission_dir"), "{bad}: {err}");
        }
    }

    #[test]
    fn runtime_params_take_the_files_values_and_stay_out_of_the_build() {
        let platform = "platform: workspace\nos: os-a\nhooks:\n  build:\n    params:\n      port: {type: int, default: 8080}\n      terminal: {type: bool, default: true, runtime: true, label: Terminal}\n    steps:\n      - run: ['echo {port}']\n  entrypoint: [run, '{port}']\n";
        let store = crate::recipe::store::fixture_store(&[
            ("os/a.yaml", FIX_OS),
            ("platforms/workspace.yaml", platform),
        ])
        .unwrap();
        let resolve_with = |params: &str| {
            let yaml = format!(
                "id: t\nname: T\nenvironment:\n  os: os-a\n  platform:\n    kind: workspace\n    params: {{{params}}}\n"
            );
            let a: AssignmentYaml = serde_yaml::from_str(&yaml).unwrap();
            resolve(&a, &store, Target::LinuxArm64)
        };
        let ImageSpec::Full { runtime, .. } = resolve_with("terminal: false, port: 9000").unwrap()
        else {
            panic!("expected Full")
        };
        assert_eq!(runtime.entrypoint, ["run", "9000"]);
        assert_eq!(runtime.params.len(), 1);
        assert_eq!(
            runtime.params[0].file,
            Some(crate::recipe::runtime::RuntimeValue::Bool(false))
        );
        let err = resolve_with("terminal: 'no'").err().unwrap().to_string();
        assert!(
            err.contains("terminal") && err.contains("true or false"),
            "{err}"
        );
        let err = resolve_with("shell: zsh").err().unwrap().to_string();
        assert!(err.contains("unknown param \"shell\""), "{err}");
    }

    const FIX_OS: &str = "id: os-a\nupstream: base:1\nimage: pedagog/a:1\nhooks:\n  build:\n    init: []\n  pkg:\n    install:\n      args: [packages]\n      steps: []\n";
    const FIX_OS_B: &str = "id: os-b\nupstream: base:2\nimage: pedagog/b:1\nhooks:\n  build:\n    init: []\n  pkg:\n    install:\n      args: [packages]\n      steps: []\n";
    const FIX_PLATFORM: &str = "platform: workspace\nos: [os-a, os-b]\nhooks:\n  build:\n    steps: []\n  entrypoint: [run]\n";

    fn fix_tc(id: &str, version: &str, os: &str, extra: &str) -> (String, String) {
        (
            format!("toolchains/{id}-{version}.yaml"),
            format!(
                "id: {id}\nversion: \"{version}\"\nos: {os}\nsteps:\n  - run: ['install {id} {version}']\n{extra}"
            ),
        )
    }

    /// gcc:13 offers gdb 14/15 + valgrind 3; clang:17 offers gdb 13/14; tcc:1
    /// offers gdb 13. gdb:14 exists only on os-b-capable recipes as noted.
    fn fix_store(gdb_coexist: bool) -> RecipeStore {
        let coexist = if gdb_coexist { "coexist: true\n" } else { "" };
        let tcs = [
            fix_tc(
                "gcc",
                "13",
                "[os-a, os-b]",
                "addons:\n  gdb: [\"14\", \"15\"]\n  valgrind: [\"3\"]\n",
            ),
            fix_tc("clang", "17", "os-a", "addons:\n  gdb: [\"13\", \"14\"]\n"),
            fix_tc("tcc", "1", "os-a", "addons:\n  gdb: [\"13\"]\n"),
            fix_tc("gdb", "13", "os-a", coexist),
            fix_tc("gdb", "14", "[os-a, os-b]", coexist),
            fix_tc("gdb", "15", "os-a", coexist),
            fix_tc("valgrind", "3", "os-a", ""),
        ];
        let mut files: Vec<(&str, &str)> = vec![
            ("os/a.yaml", FIX_OS),
            ("os/b.yaml", FIX_OS_B),
            ("platforms/workspace.yaml", FIX_PLATFORM),
        ];
        files.extend(tcs.iter().map(|(p, s)| (p.as_str(), s.as_str())));
        crate::recipe::store::fixture_store(&files).unwrap()
    }

    fn resolve_toolchains(
        store: &RecipeStore,
        os: &str,
        toolchains: &str,
    ) -> Result<Vec<Layer>, ResolveError> {
        let yaml = format!(
            "id: t\nname: T\nenvironment:\n  os: {os}\n  platform:\n    kind: workspace\n  toolchains: {toolchains}\n"
        );
        let a: AssignmentYaml = serde_yaml::from_str(&yaml).unwrap();
        match resolve(&a, store, Target::LinuxArm64)? {
            ImageSpec::Full { plan, .. } => Ok(plan.toolchain),
            ImageSpec::Base { .. } => panic!("expected Full"),
        }
    }

    fn layer_refs(layers: &[Layer]) -> Vec<String> {
        layers
            .iter()
            .map(|l| match &l.source {
                LayerSource::Toolchain { tc, .. } => tc.to_string(),
                _ => panic!("expected toolchain layer"),
            })
            .collect()
    }

    fn origins(layer: &Layer) -> Vec<String> {
        match &layer.source {
            LayerSource::Toolchain { origins, .. } => {
                origins.iter().map(ToString::to_string).collect()
            }
            _ => panic!("expected toolchain layer"),
        }
    }

    #[test]
    fn addons_are_layered_right_after_their_parent() {
        let store = fix_store(false);
        let layers =
            resolve_toolchains(&store, "os-a", "[gcc:13+valgrind:3+gdb:14, clang:17]").unwrap();
        assert_eq!(
            layer_refs(&layers),
            ["gcc:13", "valgrind:3", "gdb:14", "clang:17"]
        );
        assert_eq!(origins(&layers[2]), ["addon of gcc:13"]);
        assert_eq!(layers[2].steps[0].commands[0].0, "install gdb 14");
    }

    fn yank_store(alternatives: &str) -> RecipeStore {
        let yank = format!(
            "yanked:\n  - {{ reason: end-of-life, note: no more fixes, since: 2026-12-19 }}\nalternatives: {alternatives}\n"
        );
        let tcs = [
            fix_tc(
                "python",
                "3.8",
                "os-a",
                &format!("{yank}addons:\n  gdb: [\"14\"]\n"),
            ),
            fix_tc(
                "python",
                "3.7",
                "os-a",
                &yank.replace("alternatives: [python:3.12]", ""),
            ),
            fix_tc("python", "3.12", "os-a", ""),
            fix_tc("python", "3.11", "os-a", ""),
            fix_tc("gdb", "14", "os-a", ""),
        ];
        let mut files: Vec<(&str, &str)> = vec![
            ("os/a.yaml", FIX_OS),
            ("platforms/workspace.yaml", FIX_PLATFORM),
        ];
        files.extend(tcs.iter().map(|(p, s)| (p.as_str(), s.as_str())));
        crate::recipe::store::fixture_store(&files).unwrap()
    }

    #[test]
    fn a_yanked_toolchain_is_refused_with_its_alternatives() {
        let store = yank_store("[python:3.12]");
        let err = resolve_toolchains(&store, "os-a", "[python:3.8+gdb:14]").unwrap_err();
        assert_eq!(
            err.to_string(),
            "toolchain python:3.8 is yanked (end-of-life) since 2026-12-19: no more fixes"
        );
        assert_eq!(err.help().unwrap(), "use python:3.12 instead");
        assert!(resolve_toolchains(&store, "os-a", "[python:3.12]").is_ok());
    }

    #[test]
    fn a_yanked_toolchain_without_alternatives_lists_the_other_versions() {
        let store = yank_store("[]");
        let err = resolve_toolchains(&store, "os-a", "[python:3.8]").unwrap_err();
        assert!(matches!(err, ResolveError::Yanked { .. }), "{err}");
        assert_eq!(err.help().unwrap(), "other python versions: 3.11, 3.12");
    }

    #[test]
    fn undeclared_addon_version_is_rejected() {
        let store = fix_store(false);
        let err = resolve_toolchains(&store, "os-a", "[gcc:13+gdb:13]").unwrap_err();
        assert!(
            matches!(err, ResolveError::AddonNotDeclared { .. }),
            "{err}"
        );
        assert!(err.to_string().contains("14, 15"), "{err}");
    }

    #[test]
    fn addon_not_offered_by_parent_is_rejected() {
        let store = fix_store(false);
        let err = resolve_toolchains(&store, "os-a", "[clang:17+valgrind:3]").unwrap_err();
        assert!(
            err.to_string().contains("offers no valgrind addon"),
            "{err}"
        );
    }

    #[test]
    fn addon_missing_for_assignment_os_names_its_parent() {
        let store = fix_store(false);
        let err = resolve_toolchains(&store, "os-b", "[gcc:13+gdb:15]").unwrap_err();
        assert_eq!(
            err.to_string(),
            r#"toolchain gdb:15 (addon of gcc:13) not found for os "os-b""#
        );
    }

    #[test]
    fn exact_duplicates_collapse_into_first_occurrence() {
        let store = fix_store(false);
        let layers =
            resolve_toolchains(&store, "os-a", "[gcc:13+gdb:14, clang:17+gdb:14, gdb:14]").unwrap();
        assert_eq!(layer_refs(&layers), ["gcc:13", "gdb:14", "clang:17"]);
        assert_eq!(
            origins(&layers[1]),
            ["addon of gcc:13", "addon of clang:17", "listed directly"]
        );
    }

    #[test]
    fn differing_versions_without_coexist_conflict() {
        let store = fix_store(false);
        let err =
            resolve_toolchains(&store, "os-a", "[gcc:13+gdb:15, clang:17+gdb:13]").unwrap_err();
        let text = err.to_string();
        assert!(
            matches!(err, ResolveError::VersionConflict { .. }),
            "{text}"
        );
        assert!(
            text.contains(
                "gdb:15  addon of gcc:13 (allows 14, 15)  coexist: recipe=no assignment=no"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "gdb:13  addon of clang:17 (allows 13, 14)  coexist: recipe=no assignment=no"
            ),
            "{text}"
        );
        assert!(
            err.help().unwrap().starts_with("use gdb:14 everywhere"),
            "{err:?}"
        );
    }

    #[test]
    fn conflict_with_no_common_version_says_so() {
        let store = fix_store(false);
        let err = resolve_toolchains(&store, "os-a", "[gcc:13+gdb:15, tcc:1+gdb:13]").unwrap_err();
        assert!(
            err.to_string()
                .contains("versions allowed by every parent: none"),
            "{err}"
        );
    }

    #[test]
    fn marking_every_conflicting_entry_allows_both() {
        let store = fix_store(false);
        let layers =
            resolve_toolchains(&store, "os-a", "[gcc:13+gdb:15!, clang:17+gdb:13!]").unwrap();
        assert_eq!(
            layer_refs(&layers),
            ["gcc:13", "gdb:15", "clang:17", "gdb:13"]
        );
    }

    #[test]
    fn marking_only_some_entries_still_conflicts() {
        let store = fix_store(false);
        let err =
            resolve_toolchains(&store, "os-a", "[gcc:13+gdb:15!, clang:17+gdb:13]").unwrap_err();
        let text = err.to_string();
        assert!(
            text.contains(
                "gdb:15  addon of gcc:13 (allows 14, 15)  coexist: recipe=no assignment=yes"
            ),
            "{text}"
        );
        assert!(
            err.help()
                .unwrap()
                .ends_with("marking every such entry: gdb:13!"),
            "{err:?}"
        );
    }

    #[test]
    fn deduped_entry_needs_mark_on_every_occurrence() {
        let store = fix_store(false);
        let err = resolve_toolchains(
            &store,
            "os-a",
            "[gcc:13+gdb:14!, clang:17+gdb:14, tcc:1+gdb:13!]",
        )
        .unwrap_err();
        assert!(err.to_string().contains("gdb:14  addon of gcc:13 (allows 14, 15); addon of clang:17 (allows 13, 14)  coexist: recipe=no assignment=no"), "{err}");
    }

    #[test]
    fn differing_versions_all_coexisting_install_both() {
        let store = fix_store(true);
        let layers =
            resolve_toolchains(&store, "os-a", "[gcc:13+gdb:15, clang:17+gdb:13]").unwrap();
        assert_eq!(
            layer_refs(&layers),
            ["gcc:13", "gdb:15", "clang:17", "gdb:13"]
        );
    }

    // ---- Testing framework helper placement --------------------------------

    /// python:3.12 offers pedagog-pytest 1 and numpy 1; python:3.11 offers
    /// pedagog-pytest 2. Both pythons coexist.
    fn framework_store() -> RecipeStore {
        let tcs = [
            fix_tc(
                "python",
                "3.12",
                "os-a",
                "coexist: true\naddons:\n  pedagog-pytest: [\"1\"]\n  numpy: [\"1\"]\n",
            ),
            fix_tc(
                "python",
                "3.11",
                "os-a",
                "coexist: true\naddons:\n  pedagog-pytest: [\"2\"]\n",
            ),
            fix_tc("numpy", "1", "os-a", ""),
            fix_tc("pedagog-pytest", "1", "os-a", ""),
            fix_tc("pedagog-pytest", "2", "os-a", ""),
        ];
        let mut files: Vec<(&str, &str)> = vec![
            ("os/a.yaml", FIX_OS),
            ("platforms/workspace.yaml", FIX_PLATFORM),
        ];
        files.extend(tcs.iter().map(|(p, s)| (p.as_str(), s.as_str())));
        crate::recipe::store::fixture_store(&files).unwrap()
    }

    #[test]
    fn a_platform_without_the_builds_target_says_which() {
        let platform = format!(
            "{FIX_PLATFORM}ingredients:\n  - output: cs.deb\n    files:\n      linux-arm64:\n        sha256: {}\n        url: https://example.com/cs.deb\n",
            "ab".repeat(32)
        );
        let store = crate::recipe::store::fixture_store(&[
            ("os/a.yaml", FIX_OS),
            ("platforms/workspace.yaml", platform.as_str()),
        ])
        .unwrap();
        let a: AssignmentYaml = serde_yaml::from_str(
            "id: t\nname: T\nenvironment:\n  os: os-a\n  platform:\n    kind: workspace\n",
        )
        .unwrap();
        assert!(resolve(&a, &store, Target::LinuxArm64).is_ok());
        let Err(err) = resolve(&a, &store, Target::LinuxX64) else {
            panic!("resolved without a file for linux-x64")
        };
        assert_eq!(
            err.to_string(),
            "platform/workspace: cs.deb has no file for linux-x64 (it has linux-arm64)"
        );
    }

    fn resolve_with_testing(toolchains: &str, framework: &str) -> Result<Vec<Layer>, ResolveError> {
        let yaml = format!(
            "id: t\nname: T\nenvironment:\n  os: os-a\n  platform:\n    kind: workspace\n  toolchains: {toolchains}\ntesting:\n  framework: {framework}\n"
        );
        let a: AssignmentYaml = serde_yaml::from_str(&yaml).unwrap();
        match resolve(&a, &framework_store(), Target::LinuxArm64)? {
            ImageSpec::Full { plan, .. } => Ok(plan.toolchain),
            ImageSpec::Base { .. } => panic!("expected Full"),
        }
    }

    #[test]
    fn framework_helper_follows_its_toolchain_and_explicit_addons() {
        let layers = resolve_with_testing("[python:3.12+numpy:1]", "pytest:1").unwrap();
        assert_eq!(
            layer_refs(&layers),
            ["python:3.12", "numpy:1", "pedagog-pytest:1"]
        );
        assert_eq!(origins(&layers[2]), ["addon of python:3.12"]);
    }

    #[test]
    fn framework_helper_goes_with_the_first_toolchain_offering_its_version() {
        let layers = resolve_with_testing("[python:3.11, python:3.12]", "pytest:1").unwrap();
        assert_eq!(
            layer_refs(&layers),
            ["python:3.11", "python:3.12", "pedagog-pytest:1"]
        );
    }

    #[test]
    fn explicitly_listed_helper_is_not_duplicated() {
        let layers = resolve_with_testing("[python:3.12+pedagog-pytest:1]", "pytest:1").unwrap();
        assert_eq!(layer_refs(&layers), ["python:3.12", "pedagog-pytest:1"]);
    }

    #[test]
    fn unavailable_framework_names_what_is_offered() {
        let err = resolve_with_testing("[python:3.12]", "pytest:2").unwrap_err();
        assert!(
            matches!(err, ResolveError::FrameworkUnavailable { .. }),
            "{err}"
        );
        assert_eq!(
            err.to_string(),
            "testing framework pytest:2 needs pedagog-pytest:2, which none of the selected toolchains declares compatible\n  python:3.12 offers pedagog-pytest 1"
        );
    }

    #[test]
    fn framework_without_any_matching_toolchain_errors() {
        let err = resolve_with_testing("[numpy:1]", "pytest:1").unwrap_err();
        assert!(
            matches!(err, ResolveError::FrameworkUnavailable { ref offered_by, .. } if offered_by.is_empty()),
            "{err}"
        );
    }

    // ---- Required toolchains -------------------------------------------------

    /// gcc:13 offers pedagog-c-cpp:1, which requires python and pedagog-pytest;
    /// pedagog-pytest requires python too, at an overlapping list. The rest are
    /// small graphs for one rule each; x:3 is yanked.
    fn requires_store() -> RecipeStore {
        let yanked = "yanked:\n  - { reason: end-of-life, note: gone, since: 2026-12-19 }\n";
        let tcs = [
            fix_tc("gcc", "13", "os-a", "addons:\n  pedagog-c-cpp: [\"1\"]\n"),
            fix_tc(
                "pedagog-c-cpp",
                "1",
                "os-a",
                "requires:\n  python: [\"3.11\", \"3.12\", \"3.13\"]\n  pedagog-pytest: [\"3\"]\n",
            ),
            fix_tc(
                "pedagog-pytest",
                "3",
                "os-a",
                "requires:\n  python: [\"3.10\", \"3.11\", \"3.12\"]\n",
            ),
            fix_tc("python", "3.10", "os-a", "coexist: true\n"),
            fix_tc("python", "3.11", "os-a", "coexist: true\n"),
            fix_tc("python", "3.12", "os-a", "coexist: true\n"),
            fix_tc("python", "3.13", "os-a", "coexist: true\n"),
            fix_tc(
                "a",
                "1",
                "os-a",
                "requires:\n  b: [\"1\"]\n  x: [\"1\", \"2\"]\n",
            ),
            fix_tc("b", "1", "os-a", "requires:\n  c: [\"1\"]\n"),
            fix_tc("c", "1", "os-a", "requires:\n  x: [\"1\"]\n"),
            fix_tc("d", "1", "os-a", "requires:\n  x: [\"1\"]\n"),
            fix_tc("e", "1", "os-a", "requires:\n  x: [\"2\"]\n"),
            fix_tc("y", "1", "os-a", "requires:\n  x: [\"1\", \"2\", \"3\"]\n"),
            fix_tc("x", "1", "os-a", ""),
            fix_tc("x", "2", "os-a", ""),
            fix_tc("x", "3", "os-a", yanked),
            fix_tc("tool", "1", "os-a", "requires:\n  lib: [\"1\"]\n"),
            fix_tc("host", "1", "os-a", "addons:\n  lib: [\"1\"]\n"),
            fix_tc("lib", "1", "os-a", ""),
            fix_tc(
                "loop",
                "1",
                "os-a",
                "addons:\n  lib: [\"1\"]\nrequires:\n  lib: [\"1\"]\n",
            ),
        ];
        let mut files: Vec<(&str, &str)> = vec![
            ("os/a.yaml", FIX_OS),
            ("platforms/workspace.yaml", FIX_PLATFORM),
        ];
        files.extend(tcs.iter().map(|(p, s)| (p.as_str(), s.as_str())));
        crate::recipe::store::fixture_store(&files).unwrap()
    }

    fn resolve_required(
        toolchains: &str,
        framework: Option<&str>,
    ) -> Result<ImageSpec, ResolveError> {
        let testing = framework
            .map(|f| format!("testing:\n  framework: {f}\n"))
            .unwrap_or_default();
        let yaml = format!(
            "id: t\nname: T\nenvironment:\n  os: os-a\n  platform:\n    kind: workspace\n  toolchains: {toolchains}\n{testing}"
        );
        let a: AssignmentYaml = serde_yaml::from_str(&yaml).unwrap();
        resolve(&a, &requires_store(), Target::LinuxArm64)
    }

    fn required_layers(
        toolchains: &str,
        framework: Option<&str>,
    ) -> Result<Vec<Layer>, ResolveError> {
        match resolve_required(toolchains, framework)? {
            ImageSpec::Full { plan, .. } => Ok(plan.toolchain),
            ImageSpec::Base { .. } => panic!("expected Full"),
        }
    }

    fn newest_accepted(layer: &Layer) -> bool {
        matches!(
            layer.source,
            LayerSource::Toolchain {
                newest_accepted: true,
                ..
            }
        )
    }

    #[test]
    fn a_requirement_the_assignment_picks_is_used_and_installs_first() {
        let layers = required_layers("[gcc:13, python:3.12]", Some("c-cpp:1")).unwrap();
        assert_eq!(
            layer_refs(&layers),
            [
                "gcc:13",
                "python:3.12",
                "pedagog-pytest:3",
                "pedagog-c-cpp:1"
            ]
        );
        assert_eq!(
            origins(&layers[1]),
            [
                "listed directly",
                "required by pedagog-c-cpp:1",
                "required by pedagog-pytest:3"
            ]
        );
        assert!(!newest_accepted(&layers[1]));
        assert_eq!(origins(&layers[2]), ["required by pedagog-c-cpp:1"]);
        assert!(newest_accepted(&layers[2]));
        assert_eq!(origins(&layers[3]), ["addon of gcc:13"]);
    }

    #[test]
    fn a_requirement_not_picked_is_added_at_the_newest_version_every_requirer_accepts() {
        let layers = required_layers("[gcc:13]", Some("c-cpp:1")).unwrap();
        assert_eq!(
            layer_refs(&layers),
            [
                "gcc:13",
                "python:3.12",
                "pedagog-pytest:3",
                "pedagog-c-cpp:1"
            ],
            "3.13 is pedagog-c-cpp's newest, but pedagog-pytest doesn't accept it"
        );
        assert_eq!(
            origins(&layers[1]),
            [
                "required by pedagog-c-cpp:1",
                "required by pedagog-pytest:3"
            ]
        );
        assert!(newest_accepted(&layers[1]));
    }

    #[test]
    fn plan_and_describe_say_what_required_a_toolchain() {
        use crate::recipe::render::containerfile::Containerfile;
        use crate::recipe::render::{Render, RenderOptions, describe::Describe};
        let spec = resolve_required("[gcc:13]", Some("c-cpp:1")).unwrap();
        let opts = RenderOptions {
            registry: None,
            from: crate::recipe::render::FromSource::PrebuiltBase,
        };
        let containerfile = Containerfile::render(&spec, &opts).to_string();
        let describe = regex::Regex::new("\x1b\\[[0-9;]*m")
            .unwrap()
            .replace_all(&Describe::render(&spec, &opts).to_string(), "")
            .into_owned();
        for line in [
            "Toolchain: python:3.12 (required by pedagog-c-cpp:1, required by pedagog-pytest:3) (newest they accept)",
            "Toolchain: pedagog-pytest:3 (required by pedagog-c-cpp:1) (newest it accepts)",
            "Toolchain: pedagog-c-cpp:1 (addon of gcc:13)",
        ] {
            assert!(
                containerfile.contains(&format!("# ----- {line} -----")),
                "{containerfile}"
            );
            assert!(describe.contains(line), "{describe}");
        }
    }

    #[test]
    fn an_off_list_pick_is_refused_naming_what_is_accepted() {
        let err = required_layers("[gcc:13, python:3.10]", Some("c-cpp:1")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "pedagog-c-cpp 1 works with python 3.11, 3.12 or 3.13, but the assignment picks python 3.10"
        );
        assert_eq!(
            err.help().unwrap(),
            "pick python:3.11, python:3.12 or python:3.13 in `toolchains:`"
        );
    }

    #[test]
    fn with_coexisting_picks_an_accepted_one_is_used() {
        let layers = required_layers(
            "[gcc:13, python:3.10, python:3.11, python:3.12]",
            Some("c-cpp:1"),
        )
        .unwrap();
        assert_eq!(
            layer_refs(&layers),
            [
                "gcc:13",
                "python:3.12",
                "pedagog-pytest:3",
                "pedagog-c-cpp:1",
                "python:3.10",
                "python:3.11"
            ],
            "the newest accepted pick, pulled up"
        );
        assert_eq!(origins(&layers[4]), ["listed directly"]);
        assert_eq!(origins(&layers[5]), ["listed directly"]);
        let layers =
            required_layers("[gcc:13, python:3.10, python:3.13]", Some("c-cpp:1")).unwrap();
        assert_eq!(
            layer_refs(&layers),
            [
                "gcc:13",
                "python:3.10",
                "pedagog-pytest:3",
                "python:3.13",
                "pedagog-c-cpp:1"
            ],
            "each requirer takes the pick it accepts"
        );
        let err = required_layers("[gcc:13, python:3.13]", Some("c-cpp:1")).unwrap_err();
        assert_eq!(
            err.to_string(),
            "pedagog-pytest 3 works with python 3.10, 3.11 or 3.12, but the assignment picks python 3.13"
        );
    }

    #[test]
    fn requirements_with_no_common_version_are_refused() {
        let err = required_layers("[d:1, e:1]", None).unwrap_err();
        assert_eq!(
            err.to_string(),
            "no version of x suits every toolchain requiring it:\n  d 1 works with x 1\n  e 1 works with x 2"
        );
    }

    #[test]
    fn chains_are_followed_and_a_later_link_can_refuse_an_added_version() {
        let err = required_layers("[a:1]", None).unwrap_err();
        assert_eq!(
            err.to_string(),
            "c 1 works with x 1, but x 2 is installed, required by a:1"
        );
        assert_eq!(err.help().unwrap(), "pick x:1 in `toolchains:`");
        let layers = required_layers("[a:1, x:1]", None).unwrap();
        assert_eq!(layer_refs(&layers), ["x:1", "c:1", "b:1", "a:1"]);
        assert_eq!(origins(&layers[1]), ["required by b:1"]);
    }

    #[test]
    fn a_yanked_version_is_passed_over_when_adding_one() {
        let layers = required_layers("[y:1]", None).unwrap();
        assert_eq!(layer_refs(&layers), ["x:2", "y:1"]);
        let err = required_layers("[y:1, x:3]", None).unwrap_err();
        assert!(matches!(err, ResolveError::Yanked { .. }), "{err}");
    }

    #[test]
    fn a_required_addon_brings_its_parent_up_with_it() {
        let layers = required_layers("[tool:1, host:1+lib:1]", None).unwrap();
        assert_eq!(layer_refs(&layers), ["host:1", "lib:1", "tool:1"]);
        assert_eq!(
            origins(&layers[1]),
            ["addon of host:1", "required by tool:1"]
        );
    }

    #[test]
    fn requiring_an_own_addon_is_a_cycle() {
        let err = required_layers("[loop:1+lib:1]", None).unwrap_err();
        assert_eq!(
            err.to_string(),
            "toolchains each need another installed first: loop:1 → lib:1 → loop:1"
        );
        let layers = required_layers("[loop:1]", None).unwrap();
        assert_eq!(
            layer_refs(&layers),
            ["lib:1", "loop:1"],
            "not its addon here"
        );
    }

    // ---- Store-backed tests (real recipes submodule) ------------------------

    const SKIP_CORPUS_ENV: &str = "PEDAGOG_SKIP_RECIPE_CORPUS";

    /// The real recipes corpus. Missing submodule fails the test unless
    /// `PEDAGOG_SKIP_RECIPE_CORPUS` is set, so corpus coverage can't silently vanish.
    fn recipes_dir() -> Option<PathBuf> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../recipes");
        if dir.join("os").exists() {
            return Some(dir);
        }
        if std::env::var_os(SKIP_CORPUS_ENV).is_some() {
            return None;
        }
        panic!(
            "recipes/ submodule is not checked out: run `git submodule update --init recipes`, \
             or set {SKIP_CORPUS_ENV}=1 to skip corpus tests"
        );
    }

    const REQUIRE_EXAMPLES_ENV: &str = "PEDAGOG_REQUIRE_EXAMPLES";

    /// The examples submodule, an opt-in checkout (`update = none`): absent, its
    /// tests skip with a note, or fail when `PEDAGOG_REQUIRE_EXAMPLES` is set (CI
    /// sets it). Present but behind pedagog's pin, they warn once.
    fn examples_dir() -> Option<PathBuf> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap();
        let dir = root.join("examples");
        let require = std::env::var_os(REQUIRE_EXAMPLES_ENV).is_some();
        let present = examples_presence(&dir, require).unwrap_or_else(|why| panic!("{why}"));
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let said = if present {
                behind_the_pin(root)
            } else {
                Some(
                    "note: examples/ isn't checked out, so the examples' tests are skipped\n\
                     help: run `cargo xtask examples` to fetch them"
                        .to_owned(),
                )
            };
            if let Some(said) = said {
                // Straight to stderr, past libtest's capture, so a passing run shows it.
                use std::io::Write;
                let _ = writeln!(std::io::stderr(), "{said}");
            }
        });
        present.then_some(dir)
    }

    /// Whether the examples are checked out at `dir` (a submodule holds `.git`),
    /// or the error when they must be and aren't.
    fn examples_presence(dir: &Path, require: bool) -> Result<bool, String> {
        if dir.join(".git").exists() {
            return Ok(true);
        }
        if !require {
            return Ok(false);
        }
        Err(format!(
            "examples/ isn't checked out\n --> {}\n\
             {REQUIRE_EXAMPLES_ENV} is set, so the examples' tests can't be skipped; \
             the examples are an opt-in submodule, which clones and \
             `git submodule update` leave out\n\
             help: run `cargo xtask examples`",
            dir.display()
        ))
    }

    /// A warning when the examples checkout isn't the commit pedagog pins, as
    /// after a plain `git submodule update`, which never moves an opt-in one.
    fn behind_the_pin(root: &Path) -> Option<String> {
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(args)
                .current_dir(root)
                .output()
                .ok()?;
            out.status
                .success()
                .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
        };
        let status = git(&["submodule", "status", "examples"])?;
        let pinned = git(&["ls-files", "--stage", "examples"])?;
        pin_warning(&status, &pinned)
    }

    /// The warning for `git submodule status examples` and
    /// `git ls-files --stage examples` output, if the checkout differs from the pin.
    fn pin_warning(status: &str, pinned: &str) -> Option<String> {
        let checked_out = status.strip_prefix('+')?.split_whitespace().next()?;
        let pinned = pinned.split_whitespace().nth(1)?;
        Some(format!(
            "warning: examples/ is at {checked_out}, but pedagog pins {pinned}\n\
             help: run `cargo xtask examples` to check out the pinned commit, \
             unless you're testing an examples branch on purpose"
        ))
    }

    fn load_store() -> Option<RecipeStore> {
        let dir = recipes_dir()?;
        Some(
            RecipeStore::load(&[dir])
                .unwrap_or_else(|errs| panic!("recipes failed to load: {errs:#?}")),
        )
    }

    fn assignment(network_block: &str) -> AssignmentYaml {
        let yaml = format!(
            "id: test-assignment\nname: Test\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n{network_block}"
        );
        serde_yaml::from_str(&yaml).unwrap()
    }

    #[test]
    fn resolve_carries_network_policy_through() {
        let Some(store) = load_store() else { return };
        let spec = resolve(
            &assignment("  network:\n    mode: deny\n    allow:\n      - cidr: 10.0.0.0/8\n"),
            &store,
            Target::LinuxArm64,
        )
        .unwrap();
        match spec {
            ImageSpec::Full { network, .. } => {
                assert!(matches!(network, NetworkSpec::Deny { allow } if allow.len() == 1));
            }
            ImageSpec::Base { .. } => panic!("expected Full"),
        }
    }

    /// An archive-style example rendered as jobs renders it, with its files.
    fn example_containerfile(name: &str) -> Option<String> {
        use crate::recipe::render::{Render, RenderOptions, containerfile::Containerfile};
        let store = load_store()?;
        let dir = examples_dir()?.join(name);
        let a: AssignmentYaml =
            serde_yaml::from_str(&std::fs::read_to_string(dir.join("assignment.yml")).unwrap())
                .unwrap();
        let files = AssignmentFiles::detect(&a.files, |d| dir.join(d).is_dir()).unwrap();
        let spec = resolve(&a, &store, Target::LinuxArm64)
            .unwrap()
            .with_files(files);
        let opts = RenderOptions {
            registry: Some("reg".into()),
            from: crate::recipe::render::FromSource::PrebuiltBase,
        };
        Some(Containerfile::render(&spec, &opts).to_string())
    }

    #[test]
    fn a_workspace_examples_session_stage_has_its_environment_but_no_grading_files() {
        let Some(out) = example_containerfile("linked-list-python") else {
            return;
        };
        let (session, grading) = out
            .split_once("\nFROM ${SESSION} AS grading\n")
            .expect(&out);
        for absent in ["/pedagog/tests", "/pedagog/solution", "tests/", "solution/"] {
            assert!(
                !session.contains(absent),
                "{absent} in the session stage: {session}"
            );
        }
        for present in [
            "# ----- Platform: workspace -----",
            "# Install code-server",
            "# ----- Toolchain: python:3.12 (required by pedagog-pytest:2) -----",
            "# Install pedagog-pytest 2",
            "COPY starter/ /pedagog/starter/",
            "ENTRYPOINT [\"/usr/local/bin/pedagog-start\"",
        ] {
            assert!(session.contains(present), "{present} missing: {session}");
        }
        assert!(
            grading.contains("COPY --chown=grader:grader tests/ /pedagog/tests/"),
            "{grading}"
        );
        assert!(
            grading.contains("COPY --chown=grader:grader solution/ /pedagog/solution/"),
            "{grading}"
        );
    }

    #[test]
    fn an_upload_example_has_no_session_stage() {
        let Some(out) = example_containerfile("linked-list-python-upload") else {
            return;
        };
        assert!(
            !out.contains("AS session") && !out.contains("${SESSION}"),
            "{out}"
        );
        assert!(
            out.contains("COPY --chown=grader:grader tests/ /pedagog/tests/"),
            "{out}"
        );
    }

    #[test]
    fn every_os_resolves_to_base() {
        let Some(dir) = recipes_dir() else { return };
        let Some(store) = load_store() else { return };

        for entry in std::fs::read_dir(dir.join("os")).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "yaml") {
                let os: crate::recipe::os::OsDef =
                    serde_yaml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                for target in Target::ALL {
                    resolve_base(&os.id, &store, target).unwrap_or_else(|e| {
                        panic!(
                            "os {:?} failed to resolve for {target}: {e}",
                            os.id.as_str()
                        )
                    });
                }
            }
        }
    }

    #[test]
    fn every_example_resolves_to_full() {
        let Some(store) = load_store() else { return };
        let Some(examples) = examples_dir() else {
            return;
        };

        // Flat examples (*.yaml) and archive-style ones
        // (<name>/assignment.yml with starter/tests/solution beside it).
        let mut seen = 0;
        for entry in std::fs::read_dir(&examples).unwrap() {
            let path = entry.unwrap().path();
            let file = if path.is_dir() {
                path.join("assignment.yml")
            } else {
                path.clone()
            };
            if !(path.is_dir() || path.extension().is_some_and(|e| e == "yaml")) || !file.exists() {
                continue;
            }
            let a: AssignmentYaml =
                serde_yaml::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
            let base = file.parent().unwrap();
            let present = |src: &str| base.join(src).is_dir().then(|| src.to_owned());
            let files = AssignmentFiles {
                starter: present(a.files.starter.as_str()),
                tests: present(a.files.tests.as_str()),
                solution: present(a.files.solution.as_str()),
            };
            let problems = files.problems(&a);
            assert!(problems.is_empty(), "{}: {problems:?}", file.display());
            for target in Target::ALL {
                resolve(&a, &store, target).unwrap_or_else(|e| {
                    panic!("{} failed to resolve for {target}: {e}", file.display())
                });
            }
            seen += 1;
        }
        // A fetch that failed part-way leaves only `.git` behind.
        assert!(
            seen > 0,
            "examples/ holds no examples\n --> {}\n\
             it has a .git but no commit checked out, as a failed fetch leaves it\n\
             help: run `cargo xtask examples`",
            examples.display()
        );
    }

    #[test]
    fn examples_are_present_when_they_hold_git() {
        let dir = std::env::temp_dir().join(format!("pedagog-examples-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(examples_presence(&dir, false), Ok(false));
        let missing = examples_presence(&dir, true).unwrap_err();
        assert!(
            missing.starts_with("examples/ isn't checked out\n --> "),
            "{missing}"
        );
        assert!(
            missing.ends_with("\nhelp: run `cargo xtask examples`"),
            "{missing}"
        );
        // A submodule's .git is a file pointing into the superproject's modules.
        std::fs::write(dir.join(".git"), "gitdir: ../.git/modules/examples\n").unwrap();
        assert_eq!(examples_presence(&dir, true), Ok(true));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_checkout_off_the_pin_warns_with_both_commits() {
        let pinned = "160000 1111111111111111111111111111111111111111 0\texamples\n";
        assert_eq!(
            pin_warning(
                " 1111111111111111111111111111111111111111 examples (heads/main)\n",
                pinned
            ),
            None
        );
        // Not checked out (`-`) is examples_presence's business, not a warning.
        assert_eq!(
            pin_warning(
                "-1111111111111111111111111111111111111111 examples\n",
                pinned
            ),
            None
        );
        let warning = pin_warning(
            "+2222222222222222222222222222222222222222 examples (heads/main)\n",
            pinned,
        )
        .unwrap();
        assert!(
            warning.starts_with(
                "warning: examples/ is at 2222222222222222222222222222222222222222, \
                 but pedagog pins 1111111111111111111111111111111111111111\nhelp: "
            ),
            "{warning}"
        );
    }

    // ---- The workspace platform's start-up script (real recipe) -------------

    /// The text of the workspace platform's step with this name.
    fn platform_step(plan: &BuildPlan, name: &str) -> String {
        let step = plan
            .platform
            .steps
            .iter()
            .find(|s| s.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("the workspace platform has a step {name:?}"));
        step.commands[0].0.clone()
    }

    /// The body of the heredoc that `tag` ends in a step's text.
    fn heredoc(text: &str, tag: &str) -> String {
        let open = format!("<< '{tag}'\n");
        let from = text.find(&open).unwrap() + open.len();
        let to = from + text[from..].find(&format!("\n{tag}\n")).unwrap();
        format!("{}\n", &text[from..to])
    }

    /// A fresh scratch folder for one test's scripts.
    fn scratch(prefix: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "{prefix}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The scripts the workspace platform writes (`pedagog-start`, then
    /// `pedagog-shell`), saved to a fresh scratch folder with a stub
    /// `code-server` that prints its arguments, one per line. The workspace
    /// is the folder's `workspace`, and the machine settings the image writes
    /// are its `settings.json`.
    fn start_up_scripts() -> Option<PathBuf> {
        use std::os::unix::fs::PermissionsExt;
        let store = load_store()?;
        let ImageSpec::Full { plan, runtime, .. } =
            resolve(&assignment(""), &store, Target::LinuxArm64).unwrap()
        else {
            panic!("expected Full")
        };
        assert_eq!(runtime.entrypoint[0], "/usr/local/bin/pedagog-start");
        let names: Vec<&str> = runtime.params.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "file_uploads",
                "file_downloads",
                "web_preview",
                "terminal",
                "record_terminals"
            ]
        );
        let text = platform_step(&plan, "Write the start-up script");
        let between = |tag: &str| heredoc(&text, tag);
        let dir = scratch("pedagog-start");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::create_dir_all(dir.join("workspace")).unwrap();
        std::fs::write(
            dir.join("settings.json"),
            heredoc(&platform_step(&plan, "Write machine settings"), "SETTINGS"),
        )
        .unwrap();
        std::fs::write(
            dir.join("pedagog-start"),
            between("START")
                .replace(
                    "/home/student/workspace",
                    &dir.join("workspace").display().to_string(),
                )
                .replace(
                    "/home/student/.local/share/code-server/Machine/settings.json",
                    &dir.join("settings.json").display().to_string(),
                ),
        )
        .unwrap();
        std::fs::write(dir.join("pedagog-shell"), between("SHELL")).unwrap();
        std::fs::write(
            dir.join("pedagog-terminal"),
            between("TERMINAL").replace(
                "/opt/pedagog/bin/pedagog",
                &dir.join("bin/pedagog").display().to_string(),
            ),
        )
        .unwrap();
        let stub = dir.join("bin/code-server");
        std::fs::write(&stub, "#!/bin/sh\nfor a in \"$@\"; do echo \"$a\"; done\n").unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let wrapper = dir.join("bin/pedagog");
        std::fs::write(&wrapper, "#!/bin/sh\necho \"recorded: $*\"\n").unwrap();
        std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();
        Some(dir)
    }

    /// Runs one of the scripts with `sh`, given only these runtime params.
    fn run_script(
        dir: &std::path::Path,
        script: &str,
        params: &[(&str, &str)],
        args: &[&str],
    ) -> std::process::Output {
        let path = format!(
            "{}:{}",
            dir.join("bin").display(),
            std::env::var("PATH").unwrap_or_default()
        );
        std::process::Command::new("sh")
            .arg(dir.join(script))
            .args(args)
            .env_clear()
            .env("PATH", path)
            .envs(params.iter().copied())
            .output()
            .unwrap()
    }

    #[test]
    fn the_start_up_script_passes_code_server_the_flags_for_each_combination() {
        let Some(dir) = start_up_scripts() else {
            return;
        };
        let args = ["--bind-addr", "0.0.0.0:8080", "/home/student/workspace"];
        for uploads in ["true", "false"] {
            for downloads in ["true", "false"] {
                for (terminal, preview) in [("true", "false"), ("false", "true")] {
                    let params = [
                        ("PEDAGOG_PARAM_FILE_UPLOADS", uploads),
                        ("PEDAGOG_PARAM_FILE_DOWNLOADS", downloads),
                        ("PEDAGOG_PARAM_TERMINAL", terminal),
                        ("PEDAGOG_PARAM_RECORD_TERMINALS", terminal),
                        ("PEDAGOG_PARAM_WEB_PREVIEW", preview),
                    ];
                    let out = run_script(&dir, "pedagog-start", &params, &args);
                    let mut want = Vec::new();
                    if preview == "false" {
                        want.push("--disable-proxy");
                    }
                    if downloads == "false" {
                        want.push("--disable-file-downloads");
                    }
                    if uploads == "false" {
                        want.push("--disable-file-uploads");
                    }
                    want.extend(args);
                    let got = String::from_utf8_lossy(&out.stdout);
                    assert!(out.status.success(), "{params:?}: {out:?}");
                    assert_eq!(got.lines().collect::<Vec<_>>(), want, "{params:?}");
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_start_up_script_refuses_a_missing_or_unreadable_param() {
        let Some(dir) = start_up_scripts() else {
            return;
        };
        let all = [
            ("PEDAGOG_PARAM_FILE_UPLOADS", "true"),
            ("PEDAGOG_PARAM_FILE_DOWNLOADS", "true"),
            ("PEDAGOG_PARAM_TERMINAL", "true"),
            ("PEDAGOG_PARAM_RECORD_TERMINALS", "true"),
            ("PEDAGOG_PARAM_WEB_PREVIEW", "false"),
        ];
        let missing = run_script(&dir, "pedagog-start", &all[..2], &["x"]);
        assert_eq!(missing.status.code(), Some(64));
        assert!(missing.stdout.is_empty(), "code-server never starts");
        assert_eq!(
            String::from_utf8_lossy(&missing.stderr),
            "pedagog-start: PEDAGOG_PARAM_TERMINAL is ''; expected true or false\n"
        );
        let no_records = run_script(&dir, "pedagog-start", &all[..3], &["x"]);
        assert_eq!(no_records.status.code(), Some(64));
        assert_eq!(
            String::from_utf8_lossy(&no_records.stderr),
            "pedagog-start: PEDAGOG_PARAM_RECORD_TERMINALS is ''; expected true or false\n"
        );
        let no_preview = run_script(&dir, "pedagog-start", &all[..4], &["x"]);
        assert_eq!(no_preview.status.code(), Some(64));
        assert_eq!(
            String::from_utf8_lossy(&no_preview.stderr),
            "pedagog-start: PEDAGOG_PARAM_WEB_PREVIEW is ''; expected true or false\n"
        );
        let mut yes = all;
        yes[0].1 = "yes";
        let unreadable = run_script(&dir, "pedagog-start", &yes, &["x"]);
        assert_eq!(unreadable.status.code(), Some(64));
        assert!(unreadable.stdout.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_start_up_editor_is_the_readme_when_there_is_one_and_else_nothing() {
        let Some(dir) = start_up_scripts() else {
            return;
        };
        let params = [
            ("PEDAGOG_PARAM_FILE_UPLOADS", "true"),
            ("PEDAGOG_PARAM_FILE_DOWNLOADS", "true"),
            ("PEDAGOG_PARAM_TERMINAL", "true"),
            ("PEDAGOG_PARAM_RECORD_TERMINALS", "true"),
            ("PEDAGOG_PARAM_WEB_PREVIEW", "false"),
        ];
        let settings = dir.join("settings.json");
        let read = || -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(&settings).unwrap()).unwrap()
        };
        let built = read();
        assert_eq!(built["workbench.startupEditor"], "none", "until a start");
        // Each start looks again, as VS Code does: a file whose name starts
        // with readme, in any case.
        let workspace = dir.join("workspace");
        let cases: [(&str, &dyn Fn(), &str); 6] = [
            ("no README", &|| (), "none"),
            (
                "README.md",
                &|| std::fs::write(workspace.join("README.md"), "# Lab 1\n").unwrap(),
                "readme",
            ),
            (
                "the README removed",
                &|| std::fs::remove_file(workspace.join("README.md")).unwrap(),
                "none",
            ),
            (
                "ReadMe.txt",
                &|| std::fs::write(workspace.join("ReadMe.txt"), "Lab 1\n").unwrap(),
                "readme",
            ),
            (
                "a folder named readme",
                &|| {
                    std::fs::remove_file(workspace.join("ReadMe.txt")).unwrap();
                    std::fs::create_dir(workspace.join("readme")).unwrap();
                },
                "none",
            ),
            (
                "a README in a subfolder",
                &|| std::fs::write(workspace.join("readme/README.md"), "# Notes\n").unwrap(),
                "none",
            ),
        ];
        for (case, arrange, want) in cases {
            arrange();
            let out = run_script(&dir, "pedagog-start", &params, &["x"]);
            assert!(out.status.success(), "{case}: {out:?}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), "--disable-proxy\nx\n");
            assert!(out.stderr.is_empty(), "{case}: {out:?}");
            let mut got = read();
            assert_eq!(got["workbench.startupEditor"], want, "{case}");
            got["workbench.startupEditor"] = "none".into();
            assert_eq!(got, built, "{case}: only the start-up editor changes");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn code_server_starts_even_when_the_start_up_editor_cant_be_set() {
        let Some(dir) = start_up_scripts() else {
            return;
        };
        std::fs::remove_file(dir.join("settings.json")).unwrap();
        let params = [
            ("PEDAGOG_PARAM_FILE_UPLOADS", "true"),
            ("PEDAGOG_PARAM_FILE_DOWNLOADS", "true"),
            ("PEDAGOG_PARAM_TERMINAL", "true"),
            ("PEDAGOG_PARAM_RECORD_TERMINALS", "true"),
            ("PEDAGOG_PARAM_WEB_PREVIEW", "true"),
        ];
        let out = run_script(&dir, "pedagog-start", &params, &["x"]);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "x\n");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.ends_with(&format!(
                "pedagog-start: couldn't set workbench.startupEditor in {}\n",
                dir.join("settings.json").display()
            )),
            "{stderr}"
        );
        assert!(!dir.join("settings.json.new").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn code_server_is_told_to_leave_out_coders_getting_started_card() {
        let Some(store) = load_store() else {
            return;
        };
        let ImageSpec::Full { runtime, .. } =
            resolve(&assignment(""), &store, Target::LinuxArm64).unwrap()
        else {
            panic!("expected Full")
        };
        assert!(
            runtime
                .entrypoint
                .iter()
                .any(|a| a == "--disable-getting-started-override"),
            "{:?}",
            runtime.entrypoint
        );
    }

    /// The rules in VS Code 1.151's built workbench.css that link its icon.
    const CODE_ICON_RULES: [&str; 6] = [
        ".monaco-workbench .part.banner .icon-container.custom-icon",
        ".file-icons-enabled .show-file-icons .vscode_getting_started_page-name-file-icon.file-icon:before",
        ".update-tooltip .product-logo",
        r".file-icons-enabled .show-file-icons .vs_code_editor_walkthrough\.md-name-file-icon.md-ext-file-icon.ext-file-icon.markdown-lang-file-icon.file-icon:before",
        ".onboarding-a-signin-brand-icon",
        ".monaco-workbench .part.titlebar>.titlebar-container>.titlebar-left>.window-appicon:not(.codicon)",
    ];

    /// A workbench.css with these rules linking the icon, among others.
    fn workbench_css(rules: &[&str]) -> String {
        let mut css = String::from(".monaco-workbench .part.editor{color:red}");
        for rule in rules {
            css.push_str(rule);
            css.push_str(r#"{width:16px;background-image:url("../../../../media/code-icon.svg")}"#);
        }
        css
    }

    #[test]
    fn the_workbench_shows_the_pedagog_logo_in_place_of_vs_codes() {
        let Some(store) = load_store() else {
            return;
        };
        let ImageSpec::Full { plan, .. } =
            resolve(&assignment(""), &store, Target::LinuxArm64).unwrap()
        else {
            panic!("expected Full")
        };
        let logo = heredoc(&platform_step(&plan, "Write the Pedagog logo"), "SVG");
        let dir = scratch("pedagog-logo");
        let media = dir.join("media");
        let css = dir.join("vs/code/browser/workbench/workbench.css");
        let script = platform_step(&plan, "Put the Pedagog logo in the workbench").replace(
            "/usr/lib/code-server/lib/vscode/out",
            &dir.display().to_string(),
        );
        std::fs::write(dir.join("step"), script).unwrap();
        std::fs::create_dir_all(css.parent().unwrap()).unwrap();
        let run = |rules: &[&str]| {
            std::fs::write(&css, workbench_css(rules)).unwrap();
            std::process::Command::new("sh")
                .arg(dir.join("step"))
                .output()
                .unwrap()
        };
        let fails_saying = |out: std::process::Output, why: &str| {
            assert!(!out.status.success(), "{out:?}");
            let stderr = String::from_utf8_lossy(&out.stderr);
            assert!(
                stderr.starts_with("code-server's workbench has changed: ") && stderr.contains(why),
                "{why}: {stderr}"
            );
        };
        let variants = ["dark", "light", "hcDark", "hcLight"];

        // A code-server whose workbench no longer matches fails the build.
        std::fs::create_dir_all(&media).unwrap();
        std::fs::write(media.join("code-icon.svg"), "vs code").unwrap();
        fails_saying(run(&CODE_ICON_RULES), "letterpress-dark.svg");
        for v in variants {
            std::fs::write(media.join(format!("letterpress-{v}.svg")), "vs code").unwrap();
        }
        let seven = [&CODE_ICON_RULES[..], &[".a-new-rule"]].concat();
        fails_saying(run(&seven), "7 rules link code-icon.svg");
        let mut renamed = CODE_ICON_RULES;
        renamed[5] = ".monaco-workbench .part.titlebar .window-appicon";
        fails_saying(run(&renamed), &format!("no rule {}", CODE_ICON_RULES[5]));

        let out = run(&CODE_ICON_RULES);
        assert!(out.status.success(), "{out:?}");

        // The logo's shapes, each with its colours fixed: the light theme's
        // ink and bars, or the dark's. None follows the OS's scheme.
        let shape: Vec<&str> = logo
            .lines()
            .filter_map(|l| l.trim().strip_prefix("<rect "))
            .map(|r| r.split_once(r#"" "#).unwrap().1)
            .collect();
        assert_eq!(shape.len(), 4, "{logo}");
        for (file, ink, bar) in [
            ("code-icon.svg", "#e9ebef", "#a3b1ff"),
            ("code-icon-light.svg", "#151920", "#2a3fb3"),
        ] {
            assert!(logo.contains(ink) && logo.contains(bar), "{file}: {logo}");
            let rects: String = shape
                .iter()
                .zip([ink, bar, bar, ink])
                .map(|(rect, fill)| format!(r#"<rect fill="{fill}" {rect}"#))
                .collect();
            assert_eq!(
                std::fs::read_to_string(media.join(file)).unwrap(),
                format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">{rects}</svg>"#
                ) + "\n",
                "{file}"
            );
        }

        // Light themes get the light icon, on each rule that links the icon.
        let light: Vec<String> = [
            ".monaco-workbench.vs .part.titlebar>.titlebar-container>.titlebar-left>.window-appicon:not(.codicon)",
            ".monaco-workbench.vs.file-icons-enabled .show-file-icons .vscode_getting_started_page-name-file-icon.file-icon:before",
            r".monaco-workbench.vs.file-icons-enabled .show-file-icons .vs_code_editor_walkthrough\.md-name-file-icon.md-ext-file-icon.ext-file-icon.markdown-lang-file-icon.file-icon:before",
            ".monaco-workbench.vs .part.banner .icon-container.custom-icon",
            ".monaco-workbench.vs .update-tooltip .product-logo",
            ".monaco-workbench.vs .onboarding-a-signin-brand-icon",
        ]
        .iter()
        .flat_map(|s| [s.to_string(), s.replacen(".vs", ".hc-light", 1)])
        .collect();
        assert_eq!(
            std::fs::read_to_string(&css).unwrap(),
            format!(
                "{}\n{}{{background-image:url(\"../../../../media/code-icon-light.svg\")}}\n",
                workbench_css(&CODE_ICON_RULES),
                light.join(",")
            )
        );

        // The watermark is the logo's shape, each theme's in its colour.
        for (v, colour) in variants.iter().zip([
            r#"opacity=".3""#,
            r#"opacity=".1""#,
            r##"fill="#3C3C3C""##,
            r##"fill="#D9D9D9""##,
        ]) {
            let svg = std::fs::read_to_string(media.join(format!("letterpress-{v}.svg"))).unwrap();
            assert!(
                svg.starts_with("<svg ") && svg.ends_with("</svg>\n"),
                "{v}: {svg}"
            );
            assert!(svg.contains(colour), "{v}: {svg}");
            for rect in &shape {
                assert!(svg.contains(rect), "{v} lacks {rect}: {svg}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_terminal_is_recorded_while_record_terminals_is_on() {
        let Some(dir) = start_up_scripts() else {
            return;
        };
        let run = |terminal: &str, records: &str| {
            run_script(
                &dir,
                "pedagog-terminal",
                &[
                    ("PEDAGOG_PARAM_TERMINAL", terminal),
                    ("PEDAGOG_PARAM_RECORD_TERMINALS", records),
                ],
                &["-c", "echo a task"],
            )
        };
        let recorded = run("true", "true");
        assert_eq!(
            String::from_utf8_lossy(&recorded.stdout),
            "recorded: shell -c echo a task\n",
            "through pedagog shell, with the task's arguments"
        );
        let plain = run("true", "false");
        assert_eq!(String::from_utf8_lossy(&plain.stdout), "a task\n");
        for records in ["true", "false"] {
            let off = run("false", records);
            assert_eq!(off.status.code(), Some(1));
            assert!(off.stdout.is_empty(), "the terminal is off either way");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_policy_locks_every_terminal_to_pedagog_terminal() {
        let Some(store) = load_store() else {
            return;
        };
        let ImageSpec::Full { plan, .. } =
            resolve(&assignment(""), &store, Target::LinuxArm64).unwrap()
        else {
            panic!("expected Full")
        };
        let step = plan
            .platform
            .steps
            .iter()
            .find(|s| s.name.as_deref() == Some("Write policy"))
            .expect("the workspace platform writes policy.json");
        let text = &step.commands[0].0;
        for want in [
            r#""TerminalProfilesLinux": { "pedagog": { "path": "/usr/local/lib/pedagog-terminal/bash" } }"#,
            r#""TerminalDefaultProfileLinux": "pedagog""#,
            r#""TerminalAutomationProfileLinux": { "path": "/usr/local/lib/pedagog-terminal/bash" }"#,
        ] {
            assert!(text.contains(want), "{want} in\n{text}");
        }
        // VS Code adds its shell integration only to a shell whose file is
        // named bash.
        let written = plan
            .platform
            .steps
            .iter()
            .flat_map(|s| &s.commands)
            .any(|c| {
                c.0.contains("cat > /usr/local/lib/pedagog-terminal/bash << 'TERMINAL'")
            });
        assert!(written, "pedagog-terminal is written as a file named bash");
    }

    #[test]
    fn the_students_shell_runs_only_while_the_terminal_is_on() {
        let Some(dir) = start_up_scripts() else {
            return;
        };
        let on = run_script(
            &dir,
            "pedagog-shell",
            &[("PEDAGOG_PARAM_TERMINAL", "true")],
            &["-c", "echo a shell"],
        );
        assert_eq!(String::from_utf8_lossy(&on.stdout), "a shell\n");
        for off in [&[("PEDAGOG_PARAM_TERMINAL", "false")][..], &[]] {
            let out = run_script(&dir, "pedagog-shell", off, &["-c", "echo a shell"]);
            assert_eq!(out.status.code(), Some(1), "{off:?}");
            assert!(out.stdout.is_empty(), "{off:?}");
            assert_eq!(
                String::from_utf8_lossy(&out.stderr),
                "The terminal is turned off for this assignment.\n"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
