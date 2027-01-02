//! Building an example's image and running its reference solution in it, as
//! jobs does with Kaniko and a locked-down Job: the same Containerfile, the
//! launcher's capabilities only, no network unless the assignment allows it,
//! and the same verdict.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pedagog_core::recipe::network::NetworkSpec;
use pedagog_core::recipe::primitives::Target;
use pedagog_core::recipe::render::containerfile::Containerfile;
use pedagog_core::recipe::render::{FromSource, ImageSpec, Needed, Render, RenderOptions};
use pedagog_core::recipe::resolve::{resolve, resolve_base};
use pedagog_core::recipe::store::RecipeStore;
use pedagog_core::results::{Judgement, judge};

use crate::check::Checked;
use crate::report::{Outcome, Status};

/// Local images' registry prefix, as `cargo xtask build` tags them.
pub const REGISTRY: &str = "localhost";
/// What the launcher needs, as the validation Job adds them: drop to
/// grader/runner, hand the solution to runner, and kill runner's leftovers.
const CAPABILITIES: [&str; 6] = [
    "SETUID",
    "SETGID",
    "CHOWN",
    "FOWNER",
    "DAC_OVERRIDE",
    "KILL",
];
const RUN_TESTS: &str = "/pedagog/bin/run-tests";
const SOLUTION_DIR: &str = "/pedagog/solution";
const RESULTS_DIR: &str = "/pedagog/results";
/// jobs' defaults for a validation run (`PEDAGOG_VALIDATION_*`).
pub const DEADLINE: Duration = Duration::from_secs(600);
const CPUS: &str = "1";
const MEMORY: &str = "1g";

/// The container engine: podman, or `PEDAGOG_ENGINE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Engine(pub String);

impl Engine {
    pub fn from_env() -> Self {
        Engine(std::env::var("PEDAGOG_ENGINE").unwrap_or_else(|_| "podman".into()))
    }

    /// `build` arguments for `tag` from a Containerfile on stdin: the recipes
    /// and their vended ingredients mounted where the recipes' steps read
    /// them, as Kaniko mounts them in jobs.
    pub fn build_args(
        &self,
        tag: &str,
        context: &Path,
        recipes: &Path,
    ) -> Result<Vec<String>, String> {
        if self.0 != "podman" {
            return Err(format!(
                "{} can't build these images\n --> PEDAGOG_ENGINE={}\n\
                 the recipes' steps read /pedagog/recipes and /pedagog/ingredients while they \
                 build, which podman mounts (`build --volume`) and docker can't\n\
                 help: install podman and set PEDAGOG_ENGINE=podman, or leave it unset",
                self.0, self.0
            ));
        }
        let recipes = recipes.display();
        Ok(vec![
            "build".into(),
            "--volume".into(),
            format!("{recipes}:/pedagog/recipes:ro,z"),
            "--volume".into(),
            format!("{recipes}/ingredients:/pedagog/ingredients:ro,z"),
            "-t".into(),
            tag.into(),
            "-f".into(),
            "-".into(),
            context.display().to_string(),
        ])
    }

    /// `run` arguments for a validation: the reference solution against the
    /// tests, the results written to `results` on this machine.
    pub fn run_args(
        &self,
        name: &str,
        image: &str,
        results: &Path,
        isolation: &str,
        network: &NetworkSpec,
    ) -> Vec<String> {
        let mut args: Vec<String> = vec!["run".into(), "--rm".into(), "--name".into(), name.into()];
        // A deny list's allowed CIDRs need the cluster's policies: none here.
        if !matches!(network, NetworkSpec::Allow) {
            args.extend(["--network".into(), "none".into()]);
        }
        args.extend(["--cap-drop".into(), "ALL".into()]);
        for cap in CAPABILITIES {
            args.extend(["--cap-add".into(), cap.into()]);
        }
        args.extend([
            "--security-opt".into(),
            "no-new-privileges".into(),
            "--user".into(),
            "0".into(),
            "--cpus".into(),
            CPUS.into(),
            "--memory".into(),
            MEMORY.into(),
            "--volume".into(),
            format!("{}:{RESULTS_DIR}:z", results.display()),
            "--entrypoint".into(),
            RUN_TESTS.into(),
            image.into(),
            "--code".into(),
            SOLUTION_DIR.into(),
            "--isolation".into(),
            isolation.into(),
        ]);
        args
    }
}

/// A `hammer vend` filter for an ingredient a build needs: `--os ubuntu-22`,
/// `--platform workspace` or `--toolchain gcc:13`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VendFilter {
    pub flag: &'static str,
    pub value: String,
}

/// The filters that vend exactly the recipes `needed` names, without repeats.
pub fn vend_filters(needed: &[Needed]) -> Vec<VendFilter> {
    let mut out: Vec<VendFilter> = Vec::new();
    for n in needed {
        let parts: Vec<&str> = n.path.split('/').collect();
        let filter = match parts.as_slice() {
            ["os", id, ..] => VendFilter {
                flag: "--os",
                value: (*id).to_owned(),
            },
            ["platform", kind, ..] => VendFilter {
                flag: "--platform",
                value: (*kind).to_owned(),
            },
            ["toolchain", id, version, ..] => VendFilter {
                flag: "--toolchain",
                value: format!("{id}:{version}"),
            },
            _ => continue,
        };
        if !out.contains(&filter) {
            out.push(filter);
        }
    }
    out
}

/// The local tag of an example's image.
pub fn image_tag(name: &str) -> String {
    let stem = name.strip_suffix(".yaml").unwrap_or(name);
    format!("{REGISTRY}/pedagog/validate/{stem}")
}

/// Validates checked examples on this machine, building each OS's base image
/// once.
pub struct Validator<'a> {
    pub engine: Engine,
    pub store: &'a RecipeStore,
    /// The recipes, mounted into builds (and their `ingredients/`).
    pub recipes: PathBuf,
    pub target: Target,
    /// Where results directories go; each run gets its own.
    pub scratch: PathBuf,
    bases: Vec<String>,
}

impl<'a> Validator<'a> {
    pub fn new(
        engine: Engine,
        store: &'a RecipeStore,
        recipes: PathBuf,
        scratch: PathBuf,
    ) -> Result<Self, String> {
        Ok(Validator {
            engine,
            store,
            recipes,
            target: Target::host()?,
            scratch,
            bases: Vec::new(),
        })
    }

    /// Builds `checked`, then runs its reference solution when it has one and
    /// judges the results. `vend` fetches the ingredients the build needs.
    pub fn validate(
        &mut self,
        checked: &Checked,
        vend: &mut dyn FnMut(&[VendFilter]) -> Result<(), String>,
    ) -> Outcome {
        let started = Instant::now();
        let name = checked.name();
        let result = self.build_and_run(checked, &name, vend);
        let (status, problems) = match result {
            Ok(Some(verdict)) => (
                match verdict.judgement {
                    Judgement::Passed => Status::Passed,
                    Judgement::Failed => Status::Failed,
                    Judgement::Invalid => Status::Invalid,
                },
                verdict.problems,
            ),
            Ok(None) => (Status::Skipped, Vec::new()),
            Err(problem) => (Status::Failed, vec![problem]),
        };
        Outcome {
            name,
            status,
            problems,
            warnings: checked.warnings.clone(),
            took: started.elapsed(),
        }
    }

    fn build_and_run(
        &mut self,
        checked: &Checked,
        name: &str,
        vend: &mut dyn FnMut(&[VendFilter]) -> Result<(), String>,
    ) -> Result<Option<pedagog_core::results::Verdict>, String> {
        let a = &checked.assignment;
        let mut spec = resolve(a, self.store, self.target).map_err(|e| e.to_string())?;
        if let Some(files) = &checked.files {
            spec = spec.with_files(files.clone());
        }
        let opts = RenderOptions {
            registry: Some(REGISTRY.into()),
            from: FromSource::PrebuiltBase,
        };
        let base =
            resolve_base(&a.environment.os, self.store, self.target).map_err(|e| e.to_string())?;
        let mut needed = base.needed_ingredients(FromSource::PrebuiltBase);
        needed.extend(spec.needed_ingredients(FromSource::PrebuiltBase));
        vend(&vend_filters(&needed))?;

        if let ImageSpec::Base { image, .. } = &base
            && !self.bases.contains(image)
        {
            let empty = self.scratch.join("empty");
            std::fs::create_dir_all(&empty).map_err(|e| e.to_string())?;
            let tag = format!("{REGISTRY}/{image}");
            self.build(
                &Containerfile::render(&base, &opts).to_string(),
                &tag,
                &empty,
            )
            .map_err(|e| format!("the {} base image didn't build: {e}", a.environment.os))?;
            self.bases.push(image.clone());
        }

        // An environment-only file has no folders: build it from nothing.
        let context = if checked.files.is_some() {
            checked.path.clone()
        } else {
            let empty = self.scratch.join("empty");
            std::fs::create_dir_all(&empty).map_err(|e| e.to_string())?;
            empty
        };
        let tag = image_tag(name);
        self.build(
            &Containerfile::render(&spec, &opts).to_string(),
            &tag,
            &context,
        )
        .map_err(|e| format!("the image didn't build: {e}"))?;
        if !checked.validates() {
            return Ok(None);
        }

        let results = self.scratch.join(format!("results-{name}"));
        let _ = std::fs::remove_dir_all(&results);
        std::fs::create_dir_all(&results).map_err(|e| e.to_string())?;
        // The launcher writes as grader, which this machine knows by no name.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&results, std::fs::Permissions::from_mode(0o777))
                .map_err(|e| e.to_string())?;
        }
        let testing = a
            .testing
            .as_ref()
            .map(|t| t.isolation.to_string())
            .unwrap_or_default();
        let container = format!("pedagog-validate-{}-{name}", std::process::id()).replace('.', "-");
        let args =
            self.engine
                .run_args(&container, &tag, &results, &testing, &a.environment.network);
        if self.run(&args, &container)? {
            let bytes = std::fs::read(results.join("results.yaml")).ok();
            Ok(Some(judge(bytes.as_deref())))
        } else {
            Ok(Some(pedagog_core::results::Verdict {
                judgement: Judgement::Invalid,
                results: None,
                problems: vec![format!(
                    "the run didn't finish within {} s, as a validation Job wouldn't",
                    DEADLINE.as_secs()
                )],
            }))
        }
    }

    fn build(&self, containerfile: &str, tag: &str, context: &Path) -> Result<(), String> {
        let args = self.engine.build_args(tag, context, &self.recipes)?;
        let mut child = Command::new(&self.engine.0)
            .args(&args)
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("couldn't run {}: {e}", self.engine.0))?;
        child
            .stdin
            .take()
            .ok_or("no stdin")?
            .write_all(containerfile.as_bytes())
            .map_err(|e| e.to_string())?;
        let status = child.wait().map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!(
                "{} build {tag} failed ({status}); its output is above",
                self.engine.0
            ))
        }
    }

    /// Runs the validation container; `false` when it outlived the deadline
    /// (it's removed then).
    fn run(&self, args: &[String], container: &str) -> Result<bool, String> {
        let mut child = Command::new(&self.engine.0)
            .args(args)
            .spawn()
            .map_err(|e| format!("couldn't run {}: {e}", self.engine.0))?;
        let started = Instant::now();
        loop {
            if child.try_wait().map_err(|e| e.to_string())?.is_some() {
                // The launcher's own exit code says nothing: results.yaml does.
                return Ok(true);
            }
            if started.elapsed() > DEADLINE {
                let _ = Command::new(&self.engine.0)
                    .args(["rm", "-f", container])
                    .output();
                let _ = child.kill();
                let _ = child.wait();
                return Ok(false);
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn podman_builds_with_the_recipes_and_ingredients_mounted() {
        let args = Engine("podman".into())
            .build_args(
                "localhost/pedagog/validate/x",
                Path::new("/ex/x"),
                Path::new("/r"),
            )
            .unwrap();
        assert_eq!(
            args.join(" "),
            "build --volume /r:/pedagog/recipes:ro,z --volume /r/ingredients:/pedagog/ingredients:ro,z \
             -t localhost/pedagog/validate/x -f - /ex/x"
        );
    }

    #[test]
    fn docker_is_refused_with_why_and_help() {
        let err = Engine("docker".into())
            .build_args("t", Path::new("/c"), Path::new("/r"))
            .unwrap_err();
        assert!(
            err.starts_with("docker can't build these images\n --> PEDAGOG_ENGINE=docker\n"),
            "{err}"
        );
        assert!(
            err.ends_with(
                "\nhelp: install podman and set PEDAGOG_ENGINE=podman, or leave it unset"
            )
        );
    }

    #[test]
    fn validation_runs_locked_down_like_the_job() {
        let e = Engine("podman".into());
        let deny = NetworkSpec::default();
        let args = e
            .run_args("c", "img", Path::new("/tmp/res"), "isolated", &deny)
            .join(" ");
        assert_eq!(
            args,
            "run --rm --name c --network none --cap-drop ALL \
             --cap-add SETUID --cap-add SETGID --cap-add CHOWN --cap-add FOWNER \
             --cap-add DAC_OVERRIDE --cap-add KILL --security-opt no-new-privileges --user 0 \
             --cpus 1 --memory 1g --volume /tmp/res:/pedagog/results:z \
             --entrypoint /pedagog/bin/run-tests img --code /pedagog/solution --isolation isolated"
        );
        // Only `mode: allow` reaches the network.
        let allow = e.run_args("c", "img", Path::new("/r"), "isolated", &NetworkSpec::Allow);
        assert!(!allow.contains(&"none".to_string()));
    }

    #[test]
    fn needed_ingredients_become_vend_filters_once() {
        let n = |path: &str| Needed {
            path: path.into(),
            sha256: "x".into(),
        };
        assert_eq!(
            vend_filters(&[
                n("platform/workspace/code-server.deb"),
                n("toolchain/pedagog-pytest/3/bundle.tar.gz"),
                n("toolchain/pedagog-pytest/3/linux-x64/other"),
                n("os/ubuntu-22/x"),
                n("assignment/a/x"),
            ]),
            [
                VendFilter {
                    flag: "--platform",
                    value: "workspace".into()
                },
                VendFilter {
                    flag: "--toolchain",
                    value: "pedagog-pytest:3".into()
                },
                VendFilter {
                    flag: "--os",
                    value: "ubuntu-22".into()
                },
            ]
        );
    }

    #[test]
    fn images_are_tagged_by_example() {
        assert_eq!(
            image_tag("hspt22-dog"),
            "localhost/pedagog/validate/hspt22-dog"
        );
        assert_eq!(
            image_tag("pointers.yaml"),
            "localhost/pedagog/validate/pointers"
        );
    }
}
