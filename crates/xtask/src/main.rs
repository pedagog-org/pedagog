//! `cargo xtask`: development tasks (the dev database, the kind cluster,
//! personas, end-to-end tests, pre-commit checks), so none of them is a shell
//! script. `just` recipes call these.

mod backup;
mod examples;
mod flakes;
mod registry_dev;
mod restore_check;
mod review;
mod seed;
mod upgrade;

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use clap::{Parser, Subcommand};
use pedagog_e2e::{
    API_PORT, CONTEXT, Forward, GLITCHTIP_PORT, MAILPIT_PORT, Persona, Result, kubectl, ok, root,
};

const DEV_DB: &str = "postgres://pedagog:pedagog@localhost:5432/pedagog";
const PREPARE_DB: &str = "postgres://pedagog:pedagog@localhost:5432/pedagog_prepare";
const MIGRATIONS: &str = "crates/store/migrations";

#[derive(Parser)]
#[command(about = "Pedagog's development tasks")]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Start the dev Postgres in podman (postgres:16-alpine, db/user `pedagog`).
    DbUp,
    /// Stop and remove it (the `pedagog-pgdata` volume stays).
    DbDown,
    /// Migrate the dev database and refresh `.sqlx/` against an empty one, as CI does.
    DbPrepare,
    /// Check `.sqlx/` against an empty, migrated database.
    DbPrepareCheck,
    /// What the pre-commit hook runs: fmt (seconds).
    Precommit,
    /// What the pre-push hook runs: clippy (native and wasm) and, when a
    /// query or migration changed since main, the sqlx cache.
    Prepush,
    /// (Re)create the kind cluster with this checkout's recipes mounted and
    /// session hosts on localhost:18443.
    KindUp,
    /// Delete the kind cluster.
    KindDown,
    /// Build an image with podman, load it into the kind node, and restart its
    /// deployment onto it (once deployed).
    KindLoad {
        #[arg(value_parser = ["jobs", "api", "all"])]
        image: String,
    },
    /// Apply the kind overlay, let the node pull from the in-cluster registry,
    /// and wait until jobs has stored the ingredients the recipes pin.
    KindDeploy,
    /// Upgrade kind to this checkout as production upgrades: build the images,
    /// stop api and jobs, load the images, apply the overlay, start both (the
    /// first to start migrates).
    KindUpgrade,
    /// Take a manual backup on another cluster, such as production
    /// (docs/SETUP.md, Backups): the database, then Garage's objects.
    Backup {
        /// The kubeconfig context (never kind's: use `kind-backup`).
        #[arg(long)]
        context: String,
    },
    /// Restore a backup on another cluster (docs/SETUP.md, Restoring): check
    /// it, then stop api and jobs, back up how things are, restore, start both.
    Restore {
        #[command(flatten)]
        restore: RestoreArgs,
        /// The kubeconfig context (never kind's: use `kind-restore`).
        #[arg(long)]
        context: String,
        /// Don't ask: the context's name, as the confirmation.
        #[arg(long)]
        yes: Option<String>,
    },
    /// Take a manual backup on kind.
    KindBackup,
    /// Restore a backup on kind.
    KindRestore {
        #[command(flatten)]
        restore: RestoreArgs,
    },
    /// Back up, change, restore and check on kind: the database and objects,
    /// newer objects kept and deleted, a check while serving, and retention.
    KindRestoreCheck,
    /// Make someone an admin on kind.
    KindAddAdmin { email: String },
    /// Port-forward the api, Mailpit and GlitchTip until interrupted.
    KindApi,
    /// Log a persona in with the code from Mailpit (session in target/kind/NAME).
    KindLogin { email: String, name: Option<String> },
    /// Run hammer on kind as a persona, e.g. `kind-as prof upload examples/linked-list-python --wait`.
    KindAs {
        name: String,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Rebuild every OS image through jobs' endpoint (`kind-rebuild os=ubuntu-22` for one).
    KindRebuild {
        query: Option<String>,
        /// Wait until no OS build is running, and fail if the latest failed.
        #[arg(long)]
        wait: bool,
    },
    /// Fetch the examples (an opt-in submodule) at the commit pedagog pins.
    Examples,
    /// Build examples with podman and run their reference solutions, as jobs
    /// validates an upload: those named, those changed since REF (a ref of the
    /// examples repo), or all. Uses examples/ as it is checked out.
    Validate {
        /// The examples changed on this side since REF (`REF...HEAD`).
        #[arg(long, value_name = "REF", conflicts_with_all = ["all", "paths"])]
        since: Option<String>,
        /// Every example.
        #[arg(long, conflicts_with = "paths")]
        all: bool,
        paths: Vec<PathBuf>,
    },
    /// The end-to-end tests on kind (all, or those whose names contain FILTER);
    /// fetches the examples first.
    E2e {
        /// Keep the last run's course: the checks it passed count as done
        /// (unless a filter names them), so only what changed runs again.
        #[arg(long)]
        reuse: bool,
        /// Browser checks open `cargo xtask web-dev` (http://localhost:3000)
        /// instead of the deployed bundle: a web change needs no `kind-load`.
        #[arg(long)]
        web_dev: bool,
        filters: Vec<String>,
    },
    /// Each e2e check's failures over the last RUNS runs of the e2e workflow,
    /// worst first, with its latest failure (logs through `gh`, cached in target/flakes).
    Flakes {
        #[arg(long, default_value_t = 50)]
        runs: u32,
    },
    /// Point git at the tracked hooks in .githooks/ (once per clone).
    InstallHooks,
    /// A psql shell on the dev database.
    DbShell,
    /// Serve the web UI on http://localhost:3000, rebuilding on change (/api/ goes to `kind-api`).
    WebDev,
    /// Build the web UI's static files into target/web.
    WebBuild,
    /// The web UI's component tests in headless Chrome (fetches a matching chromedriver if needed).
    WebTest,
    /// Build the web UI and report its first load against the budget (1 MB gzipped; over it warns).
    WebBudget,
    /// Download and cache recipe ingredients (hammer vend; filters: --os/--platform/--toolchain).
    Vend {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Print an assignment's Containerfile (FROM the pre-built base image).
    Plan { assignment: String },
    /// Print an assignment's build as a tree: phases, layers, steps, runtime.
    Describe { assignment: String },
    /// Build a base OS image locally, e.g. `build-base ubuntu-22 pedagog/ubuntu:22`.
    BuildBase { os: String, tag: String },
    /// Build an assignment's image locally with podman (vendored ingredients if present).
    Build { assignment: String },
    /// Squash an assignment image's layers in place.
    Squash { assignment: String },
    /// Build an assignment's image, then run it.
    Dev {
        assignment: String,
        #[arg(long, default_value = ".")]
        workdir: String,
        #[arg(long, default_value_t = 8080)]
        port: u16,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Put kind on a pull request's build, with review accounts and a course,
    /// and print where to find them.
    Review {
        pr: u32,
        /// Recreate the cluster first (kind-up, then kind-deploy).
        #[arg(long)]
        fresh: bool,
        /// Upload this assignment into the review course.
        #[arg(long)]
        assignment: Option<String>,
    },
    /// Start this worktree's target/ as a clone of the warm build of
    /// origin/main (target/seed in the main checkout): only our crates rebuild.
    SeedTarget {
        /// The worktree to seed (default: the one you're in).
        #[arg(long)]
        into: Option<PathBuf>,
        /// Replace an existing target/.
        #[arg(long)]
        force: bool,
        /// Instead, bring the seed to origin/main now (minutes when cold).
        #[arg(long)]
        refresh: bool,
        /// Instead, print checkouts per seed commit (target/seed/uses.log)
        /// and what each seeded worktree has written since its clone.
        #[arg(long, conflicts_with_all = ["force", "refresh"])]
        stats: bool,
    },
    /// Build and test `registries/<ID>` against this checkout's contract crate
    /// (crates/registry) instead of its git pin, then restore its Cargo.lock.
    RegistryDev { id: String },
    /// Run an assignment image: WORKDIR (default .) at /workspace, PORT (default 8080) exposed.
    Run {
        assignment: String,
        #[arg(long, default_value = ".")]
        workdir: String,
        #[arg(long, default_value_t = 8080)]
        port: u16,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

/// Which backup a restore brings back, and how.
#[derive(clap::Args)]
struct RestoreArgs {
    /// A backup's name (e.g. `nightly/2026-12-22T090000Z`), or latest-nightly,
    /// latest-upgrade or latest-manual.
    #[arg(default_value = "latest-nightly")]
    backup: String,
    /// all, database, objects, or objects:<bucket>/<prefix>.
    #[arg(long, default_value = "all")]
    what: String,
    /// Only check that it restores, and count what's newer: nothing stops or changes.
    #[arg(long)]
    check: bool,
    /// keep or delete the objects newer than the backup (asked if not given).
    #[arg(long)]
    newer: Option<String>,
}

impl RestoreArgs {
    fn parse(self) -> Result<backup::Restore> {
        Ok(backup::Restore {
            backup: self.backup,
            what: backup::What::parse(&self.what)?,
            check: self.check,
            newer: self
                .newer
                .as_deref()
                .map(backup::Newer::parse)
                .transpose()?,
        })
    }
}

/// Local images: the registry prefix and the per-container limits (sized for
/// small student projects on an RK1 node).
const REGISTRY: &str = "localhost";
const MEMORY: &str = "512m";

fn main() -> ExitCode {
    match run(Cli::parse().task) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("error: {why}");
            ExitCode::FAILURE
        }
    }
}

/// The container engine: podman, or `PEDAGOG_ENGINE` (docker on CI runners).
fn engine() -> String {
    std::env::var("PEDAGOG_ENGINE").unwrap_or_else(|_| "podman".into())
}

/// A command run in the repository's root, its output shown as it goes.
fn here(program: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(program);
    without_cargo_run_env(&mut cmd)
        .args(args)
        .current_dir(root());
    cmd
}

/// `cmd` without what `cargo run` (so `cargo xtask`) adds to xtask's
/// environment. Build scripts watch some of it (ring: CARGO_MANIFEST_DIR), so
/// a build run through xtask would otherwise rebuild ring and the crates above
/// it, and the same build run directly would rebuild them back.
fn without_cargo_run_env(cmd: &mut Command) -> &mut Command {
    for (name, _) in std::env::vars_os() {
        if name.to_str().is_some_and(set_by_cargo_run) {
            cmd.env_remove(name);
        }
    }
    cmd
}

fn set_by_cargo_run(name: &str) -> bool {
    name.starts_with("CARGO_PKG_")
        || matches!(
            name,
            "CARGO"
                | "CARGO_MANIFEST_DIR"
                | "CARGO_MANIFEST_PATH"
                | "CARGO_CRATE_NAME"
                | "CARGO_BIN_NAME"
                | "CARGO_PRIMARY_PACKAGE"
                | "DYLD_FALLBACK_LIBRARY_PATH"
                | "RUSTUP_TOOLCHAIN"
        )
}

fn shown(cmd: &mut Command) -> Result<()> {
    let status = cmd
        .status()
        .map_err(|e| format!("couldn't run {:?}: {e}", cmd.get_program()))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{:?} failed ({status})", cmd.get_program()))
    }
}

fn kind(args: &[&str]) -> Command {
    let mut cmd = here("kind", args);
    cmd.env("KIND_EXPERIMENTAL_PROVIDER", engine());
    cmd
}

fn run(task: Task) -> Result<()> {
    match task {
        Task::DbUp => {
            shown(&mut here(
                &engine(),
                &[
                    "run",
                    "-d",
                    "--replace",
                    "--name",
                    "pedagog-db",
                    "-e",
                    "POSTGRES_DB=pedagog",
                    "-e",
                    "POSTGRES_USER=pedagog",
                    "-e",
                    "POSTGRES_PASSWORD=pedagog",
                    "-p",
                    "5432:5432",
                    "-v",
                    "pedagog-pgdata:/var/lib/postgresql/data",
                    "docker.io/library/postgres:16-alpine",
                ],
            ))?;
            println!("dev Postgres up: {DEV_DB}");
            Ok(())
        }
        Task::DbDown => shown(&mut here(&engine(), &["rm", "-f", "pedagog-db"])),
        Task::DbPrepare => {
            empty_db()?;
            shown(
                here("cargo", &["sqlx", "migrate", "run", "--source", MIGRATIONS])
                    .env("DATABASE_URL", DEV_DB),
            )?;
            shown(
                here(
                    "cargo",
                    &[
                        "sqlx",
                        "prepare",
                        "--workspace",
                        "--",
                        "--all-targets",
                        "--all-features",
                    ],
                )
                .env("DATABASE_URL", PREPARE_DB),
            )
        }
        Task::DbPrepareCheck => prepare_check(),
        Task::Precommit => precommit(),
        Task::Prepush => prepush(),
        Task::KindUp => {
            let clusters = ok(&mut kind(&["get", "clusters"])).unwrap_or_default();
            if clusters.lines().any(|c| c == "pedagog") {
                shown(&mut kind(&["delete", "cluster", "--name", "pedagog"]))?;
            }
            let config = std::fs::read_to_string(root().join("deploy/kind/cluster.yaml"))
                .map_err(|e| e.to_string())?
                .replace("@RECIPES@", &root().join("recipes").display().to_string());
            let mut child = kind(&["create", "cluster", "--config", "-"])
                .stdin(Stdio::piped())
                .spawn()
                .map_err(|e| e.to_string())?;
            std::io::Write::write_all(child.stdin.as_mut().ok_or("no stdin")?, config.as_bytes())
                .map_err(|e| e.to_string())?;
            drop(child.stdin.take());
            let status = child.wait().map_err(|e| e.to_string())?;
            if status.success() {
                Ok(())
            } else {
                Err("kind create cluster failed".into())
            }
        }
        Task::KindDown => shown(&mut kind(&["delete", "cluster", "--name", "pedagog"])),
        Task::KindLoad { image } => {
            if image == "jobs" || image == "all" {
                load(
                    &root(),
                    "crates/jobs/Containerfile",
                    None,
                    "localhost/pedagog/jobs:dev",
                    "jobs-image.tar",
                )?;
                load(
                    &root(),
                    "crates/jobs/Containerfile",
                    Some("init"),
                    "localhost/pedagog/jobs-init:dev",
                    "jobs-init-image.tar",
                )?;
                // The session daemon comes from the same build; new session
                // pods take it up (nothing to restart).
                load(
                    &root(),
                    "crates/jobs/Containerfile",
                    Some("daemon"),
                    "localhost/pedagog/daemon:dev",
                    "daemon-image.tar",
                )?;
            }
            if image == "api" || image == "all" {
                load(
                    &root(),
                    "crates/api/Containerfile",
                    None,
                    "localhost/pedagog/api:dev",
                    "api-image.tar",
                )?;
            }
            // The tags don't change, so running pods keep the old image until restarted.
            if image == "jobs" || image == "all" {
                restart("pedagog-builds", "pedagog-jobs")?;
            }
            if image == "api" || image == "all" {
                restart("pedagog-system", "pedagog-api")?;
            }
            Ok(())
        }
        Task::KindDeploy => {
            kind_deploy(&root())?;
            wait_ingredients()
        }
        Task::KindUpgrade => upgrade::kind_upgrade(),
        Task::Backup { context } => {
            backup::production(&context)?;
            backup::backup(&context, backup::Kind::Manual).map(|n| println!("backup {n}"))
        }
        Task::Restore {
            restore,
            context,
            yes,
        } => {
            backup::production(&context)?;
            let r = restore.parse()?;
            if !r.check {
                backup::confirm(&context, yes.as_deref(), &format!("restoring {}", r.backup))?;
            }
            backup::restore(&context, &r).map(drop)
        }
        Task::KindBackup => {
            backup::backup(backup::kind(), backup::Kind::Manual).map(|n| println!("backup {n}"))
        }
        Task::KindRestore { restore } => {
            backup::restore(backup::kind(), &restore.parse()?).map(drop)
        }
        Task::KindRestoreCheck => restore_check::run(),
        Task::KindAddAdmin { email } => shown(&mut kubectl(&[
            "-n",
            "pedagog-system",
            "exec",
            "deploy/pedagog-api",
            "--",
            "/usr/local/bin/pedagog-api",
            "add-admin",
            &email,
        ])),
        Task::KindApi => {
            Forward::follow("pedagog-system", "pedagog-api", API_PORT, 8080)?;
            Forward::follow("pedagog-data", "mailpit", MAILPIT_PORT, 8025)?;
            Forward::follow("pedagog-data", "glitchtip", GLITCHTIP_PORT, 8000)?;
            println!(
                "api: http://localhost:{API_PORT}   mail: http://localhost:{MAILPIT_PORT}   errors: http://localhost:{GLITCHTIP_PORT}   (Ctrl-C to stop)"
            );
            loop {
                std::thread::park();
            }
        }
        Task::KindLogin { email, name } => {
            build_hammer()?;
            let _forwards = Forward::api_and_mail()?;
            let name = name.unwrap_or_else(|| email.split('@').next().unwrap_or(&email).to_owned());
            let persona = Persona::new(&name, &email);
            persona.login()?;
            shown(&mut persona.hammer(&["whoami"]))
        }
        Task::KindAs { name, args } => {
            build_hammer()?;
            let _forwards = Forward::api_and_mail()?;
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            // The email only matters for logging in.
            shown(&mut Persona::new(&name, "").hammer(&args))
        }
        Task::KindRebuild { query, wait } => {
            let _jobs = Forward::open("pedagog-builds", "pedagog-jobs", 18081, 8080)?;
            let url = format!(
                "http://localhost:18081/internal/recipes/rebuild?{}",
                query.unwrap_or_default()
            );
            let reply = reqwest::blocking::Client::new()
                .post(url)
                .send()
                .and_then(|r| r.text())
                .map_err(|e| e.to_string())?;
            println!("{reply}");
            if wait {
                wait_os_builds()?;
            }
            Ok(())
        }
        Task::InstallHooks => {
            shown(&mut here("git", &["config", "core.hooksPath", ".githooks"]))?;
            println!("git hooks installed (core.hooksPath = .githooks)");
            Ok(())
        }
        Task::DbShell => shown(&mut here(
            &engine(),
            &[
                "exec",
                "-it",
                "pedagog-db",
                "psql",
                "-U",
                "pedagog",
                "-d",
                "pedagog",
            ],
        )),
        Task::WebDev => shown(here("trunk", &["serve"]).current_dir(root().join("crates/web"))),
        Task::WebBuild => {
            shown(here("trunk", &["build", "--release"]).current_dir(root().join("crates/web")))
        }
        Task::WebTest => web_test(),
        Task::WebBudget => web_budget(),
        Task::Vend { args } => {
            let args: Vec<&str> = std::iter::once("vend")
                .chain(args.iter().map(String::as_str))
                .collect();
            shown(&mut hammer(&args))
        }
        Task::Plan { assignment } => shown(&mut hammer(&[
            "plan",
            "-a",
            &assignment,
            "--registry",
            REGISTRY,
        ])),
        Task::Describe { assignment } => shown(&mut hammer(&[
            "plan",
            "-a",
            &assignment,
            "--registry",
            REGISTRY,
            "-f",
            "describe",
        ])),
        Task::BuildBase { os, tag } => {
            let plan = ok(&mut hammer(&["plan", "--os", &os]))?;
            let recipes = std::env::var("HAMMER_RECIPES").unwrap_or_default();
            podman_build_stdin(
                &plan,
                &[
                    "--volume",
                    &format!("{recipes}:/pedagog/recipes:ro,z"),
                    "-t",
                    &format!("{REGISTRY}/{tag}"),
                    "-",
                ],
            )
        }
        Task::Build { assignment } => {
            let plan = ok(&mut hammer(&[
                "plan",
                "-a",
                &assignment,
                "--registry",
                REGISTRY,
            ]))?;
            let recipes = std::env::var("HAMMER_RECIPES").unwrap_or_default();
            let dir = Path::new(&assignment)
                .parent()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| ".".into());
            podman_build_stdin(
                &plan,
                &[
                    "--volume",
                    &format!("{recipes}/ingredients:/pedagog/ingredients:ro,z"),
                    "-t",
                    &image_tag(&assignment),
                    "-f",
                    "-",
                    &dir,
                ],
            )
        }
        Task::Squash { assignment } => {
            let tag = image_tag(&assignment);
            podman_build_stdin(&format!("FROM {tag}\n"), &["--squash-all", "-t", &tag, "-"])
        }
        Task::Dev {
            assignment,
            workdir,
            port,
            args,
        } => {
            run(Task::Build {
                assignment: assignment.clone(),
            })?;
            run(Task::Run {
                assignment,
                workdir,
                port,
                args,
            })
        }
        Task::Run {
            assignment,
            workdir,
            port,
            args,
        } => {
            let workdir = std::fs::canonicalize(&workdir).map_err(|e| format!("{workdir}: {e}"))?;
            let mut cmd = here(
                &engine(),
                &[
                    "run",
                    "--rm",
                    "-it",
                    "--memory",
                    MEMORY,
                    "--memory-swap",
                    MEMORY,
                    "--cpus",
                    "1",
                    "--pids-limit",
                    "256",
                ],
            );
            cmd.arg("-v")
                .arg(format!("{}:/workspace", workdir.display()));
            cmd.args(["-p", &format!("{port}:{port}"), &image_tag(&assignment)])
                .args(&args);
            shown(&mut cmd)
        }
        Task::Review {
            pr,
            fresh,
            assignment,
        } => review::review(pr, fresh, assignment.as_deref()),
        Task::RegistryDev { id } => registry_dev::registry_dev(&id),
        Task::Flakes { runs } => flakes::flakes(runs),
        Task::SeedTarget {
            into,
            force,
            refresh,
            stats,
        } => seed::seed_target(into.as_deref(), force, refresh, stats),
        Task::Examples => examples::fetch(&root()),
        Task::Validate { since, all, paths } => {
            let selection = match (since, all) {
                (Some(r), _) => pedagog_validate::select::Selection::Since(r),
                (None, true) => pedagog_validate::select::Selection::All,
                (None, false) if !paths.is_empty() => {
                    pedagog_validate::select::Selection::Paths(paths)
                }
                (None, false) => {
                    return Err("nothing to validate\n\
                         help: name examples (e.g. examples/linked-list-python), or pass \
                         --since <ref> or --all"
                        .into());
                }
            };
            examples::validate(&selection)
        }
        Task::E2e {
            reuse,
            web_dev,
            filters,
        } => {
            examples::fetch(&root())?;
            let mut cmd = here(
                "cargo",
                &["test", "-q", "-p", "pedagog-e2e", "--test", "kind", "--"],
            );
            cmd.args(&filters).env("PEDAGOG_E2E", "1");
            if reuse {
                cmd.env("PEDAGOG_E2E_REUSE", "1");
            }
            if web_dev {
                cmd.env("PEDAGOG_E2E_WEB", "http://localhost:3000");
            }
            // For the browser checks.
            cmd.env("CHROMEDRIVER", find_chromedriver()?);
            shown(&mut cmd)
        }
    }
}

/// Wait until no OS build is running, and fail if the latest of any failed.
fn wait_os_builds() -> Result<()> {
    let running = || {
        pedagog_e2e::sql("SELECT count(*) FROM build_runs WHERE status = 'running'")
            .unwrap_or_default()
    };
    if !pedagog_e2e::wait_for(std::time::Duration::from_secs(45 * 60), || running() == "0") {
        return Err("OS builds still running after 45 minutes".into());
    }
    let failed = pedagog_e2e::sql(
        "SELECT count(*) FROM (SELECT DISTINCT ON (os_id) status FROM build_runs
          ORDER BY os_id, id DESC) latest WHERE status = 'failed'",
    )?;
    if failed != "0" {
        return Err(format!("{failed} OS build(s) failed"));
    }
    println!("OS images built");
    Ok(())
}

fn hammer(args: &[&str]) -> Command {
    let mut cmd = here("cargo", &["run", "-q", "-p", "hammer", "--"]);
    cmd.args(args);
    cmd
}

/// `localhost/pedagog/<the assignment file's stem>`.
fn image_tag(assignment: &str) -> String {
    let stem = Path::new(assignment)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    format!("{REGISTRY}/pedagog/{stem}")
}

/// `podman build ARGS` with `containerfile` on stdin.
fn podman_build_stdin(containerfile: &str, args: &[&str]) -> Result<()> {
    let mut child = here(&engine(), &["build"])
        .args(args)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    std::io::Write::write_all(
        child.stdin.as_mut().ok_or("no stdin")?,
        containerfile.as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    drop(child.stdin.take());
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err("podman build failed".into())
    }
}

fn build_hammer() -> Result<()> {
    shown(&mut here("cargo", &["build", "-q", "-p", "hammer"]))
}

fn empty_db() -> Result<()> {
    ok(&mut here(
        &engine(),
        &[
            "exec",
            "pedagog-db",
            "psql",
            "-U",
            "pedagog",
            "-q",
            "-c",
            "DROP DATABASE IF EXISTS pedagog_prepare",
            "-c",
            "CREATE DATABASE pedagog_prepare",
        ],
    ))?;
    ok(
        here("cargo", &["sqlx", "migrate", "run", "--source", MIGRATIONS])
            .env("DATABASE_URL", PREPARE_DB),
    )
    .map(drop)
}

fn prepare_check() -> Result<()> {
    empty_db()?;
    shown(
        here(
            "cargo",
            &[
                "sqlx",
                "prepare",
                "--workspace",
                "--check",
                "--",
                "--all-targets",
                "--all-features",
            ],
        )
        .env("DATABASE_URL", PREPARE_DB),
    )
}

/// Whether a staged change can affect the sqlx cache: a migration or cache
/// file, or a Rust file with query macros.
fn touches_queries(staged: &[String], read: impl Fn(&str) -> Option<String>) -> bool {
    staged.iter().any(|f| {
        f.starts_with(MIGRATIONS) || f.starts_with(".sqlx/") || {
            f.ends_with(".rs")
                && read(f).is_some_and(|t| {
                    ["query!(", "query_as!(", "query_scalar!("]
                        .iter()
                        .any(|m| t.contains(m))
                })
        }
    })
}

fn precommit() -> Result<()> {
    println!("pre-commit: cargo fmt --check");
    shown(&mut here("cargo", &["fmt", "--check"]))
}

fn prepush() -> Result<()> {
    println!("pre-push: cargo clippy --workspace --all-targets --all-features -D warnings");
    shown(&mut here(
        "cargo",
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--all-features",
            "--",
            "-D",
            "warnings",
        ],
    ))?;
    println!(
        "pre-push: cargo clippy -p pedagog-web --target wasm32-unknown-unknown --all-targets -D warnings"
    );
    shown(&mut here(
        "cargo",
        &[
            "clippy",
            "-p",
            "pedagog-web",
            "--target",
            "wasm32-unknown-unknown",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    ))?;
    // What this branch changed since main (committed and not).
    let changed = ok(&mut here(
        "git",
        &["diff", "--name-only", "--diff-filter=d", "origin/main"],
    ))?;
    let changed: Vec<String> = changed.lines().map(str::to_owned).collect();
    if touches_queries(&changed, |f| std::fs::read_to_string(root().join(f)).ok()) {
        println!("pre-push: sqlx offline cache");
        prepare_check().map_err(|_| {
            "the .sqlx/ cache is stale, or the dev DB is down: `cargo xtask db-up`, then `cargo xtask db-prepare` and stage .sqlx/".to_owned()
        })?;
    }
    Ok(())
}

/// Where podman keeps `RUN --mount=type=cache` contents (cargo's downloads and
/// compiled dependencies), and the tmpfiles rule that spares them: systemd
/// deletes what's sat unused in /var/tmp for 30 days, which after a quiet month
/// leaves half a cargo registry and builds that fail on a crate with no source.
const CACHE_RULE: &str = "x /var/tmp/buildah-cache-*";
const CACHE_RULE_FILE: &str = "/etc/tmpfiles.d/pedagog-buildah-cache.conf";

#[derive(Debug, PartialEq, Eq)]
enum CacheCare {
    /// Not podman (docker keeps its build cache elsewhere), or the rule is there.
    Nothing,
    /// podman runs in its machine: write the rule there.
    InMachine,
    /// podman runs on this host: writing the rule takes sudo, so say how.
    Hint,
}

fn cache_care(engine: &str, in_machine: bool, rule_on_host: bool) -> CacheCare {
    match (engine == "podman", in_machine, rule_on_host) {
        (false, ..) | (true, false, true) => CacheCare::Nothing,
        (true, true, _) => CacheCare::InMachine,
        (true, false, false) => CacheCare::Hint,
    }
}

/// The script that writes the rule (once) as root.
fn cache_rule_script() -> String {
    format!(
        "grep -qxF '{CACHE_RULE}' {CACHE_RULE_FILE} 2>/dev/null || echo '{CACHE_RULE}' > {CACHE_RULE_FILE}"
    )
}

/// Keep the build cache out of the 30-day cleanup. Never fails a build: at
/// worst the cache is lost again and the next build after a month is slow.
fn keep_build_cache() {
    let engine = engine();
    let in_machine = engine == "podman"
        && ok(&mut here(
            &engine,
            &["info", "--format", "{{.Host.ServiceIsRemote}}"],
        ))
        .is_ok_and(|remote| remote.trim() == "true");
    match cache_care(&engine, in_machine, Path::new(CACHE_RULE_FILE).exists()) {
        CacheCare::Nothing => {}
        CacheCare::InMachine => {
            let script = format!("sudo sh -c \"{}\"", cache_rule_script());
            if ok(&mut here(&engine, &["machine", "ssh", "--", &script])).is_err() {
                eprintln!(
                    "warning: couldn't write {CACHE_RULE_FILE} in the podman machine; its build cache is cleaned after 30 unused days"
                );
            }
        }
        CacheCare::Hint => eprintln!(
            "note: podman's build cache is in /var/tmp, cleaned after 30 unused days. To keep it:\n  echo '{CACHE_RULE}' | sudo tee {CACHE_RULE_FILE}"
        ),
    }
}

/// Restart a deployment onto the image just loaded and wait for it, if it's
/// deployed yet (before `kind-deploy` there's nothing to restart).
fn restart(namespace: &str, deployment: &str) -> Result<()> {
    if !deployed(namespace, deployment) {
        return Ok(());
    }
    let target = format!("deploy/{deployment}");
    shown(&mut kubectl(&[
        "-n", namespace, "rollout", "restart", &target,
    ]))?;
    shown(&mut kubectl(&[
        "-n",
        namespace,
        "rollout",
        "status",
        &target,
        "--timeout=300s",
    ]))
}

/// Whether the deployment exists on kind.
fn deployed(namespace: &str, deployment: &str) -> bool {
    kubectl(&["-n", namespace, "get", "deploy", deployment])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// The image save that `kind load image-archive` reads. podman needs
/// `--format docker-archive`; docker writes that format already and has no
/// `--format`.
fn save_args<'a>(engine: &str, archive: &'a str, tag: &'a str) -> Vec<&'a str> {
    let mut args = vec!["save"];
    if engine == "podman" {
        args.extend_from_slice(&["--format", "docker-archive"]);
    }
    args.extend_from_slice(&["-o", archive, tag]);
    args
}

/// Build an image from the checkout at `dir` and load it into the kind node.
fn load(
    dir: &Path,
    containerfile: &str,
    target: Option<&str>,
    tag: &str,
    archive: &str,
) -> Result<()> {
    keep_build_cache();
    shown(&mut build_image(dir, containerfile, target, tag))?;
    load_image(tag, archive)
}

/// `podman build` of `containerfile` with `dir` as the context.
fn build_image(dir: &Path, containerfile: &str, target: Option<&str>, tag: &str) -> Command {
    let mut cmd = Command::new(engine());
    cmd.args(["build", "-f", containerfile, "-t", tag])
        .current_dir(dir);
    if let Some(t) = target {
        cmd.args(["--target", t]);
    }
    cmd.arg(".");
    cmd
}

/// Save a built image and load it into the kind node.
fn load_image(tag: &str, archive: &str) -> Result<()> {
    let archive = root().join("target").join(archive).display().to_string();
    let engine = engine();
    shown(&mut here(&engine, &save_args(&engine, &archive, tag)))?;
    shown(&mut kind(&[
        "load",
        "image-archive",
        &archive,
        "--name",
        "pedagog",
    ]))
}

/// Kustomizations holding CRDs that the kind overlay's resources use.
const CRDS: [&str; 2] = ["deploy/base/cert-manager", "deploy/base/traefik/crds"];

/// What `kind-deploy` applies; the remote manifests these name are pinned by version.
const DEPLOY_INPUTS: [&str; 2] = ["deploy/base", "deploy/overlays/kind"];

/// Where the cluster records the [`deploy_key`] of the manifests last applied
/// to it in full.
const DEPLOY_STAMP: &str = "pedagog.io/kind-deploy";

/// The files under [`DEPLOY_INPUTS`] in the checkout at `dir`, sorted.
fn deploy_files(dir: &Path) -> Result<Vec<PathBuf>> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
        for e in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let path = e.map_err(|e| e.to_string())?.path();
            if path.is_dir() {
                walk(&path, out)?;
            } else {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    for i in DEPLOY_INPUTS {
        walk(&dir.join(i), &mut files)?;
    }
    files.sort();
    Ok(files)
}

/// A short key for the manifests `kind-deploy` would apply from `dir`: their
/// paths and contents as they are on disk, committed or not.
fn deploy_key(dir: &Path) -> Result<String> {
    let mut text = String::new();
    for f in deploy_files(dir)? {
        let bytes = std::fs::read(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        let path = f.strip_prefix(dir).unwrap_or(&f).display().to_string();
        text.push_str(&format!("{path}\0{}\0", String::from_utf8_lossy(&bytes)));
    }
    review::key(dir, &text)
}

/// The [`deploy_key`] the cluster was last deployed from in full, if it says.
fn deploy_stamp() -> Option<String> {
    let path = format!(
        "jsonpath={{.metadata.annotations.{}}}",
        DEPLOY_STAMP.replace('.', "\\.")
    );
    ok(&mut kubectl(&[
        "get",
        "namespace",
        "pedagog-system",
        "-o",
        &path,
    ]))
    .ok()
    .map(|s| s.trim().to_owned())
    .filter(|s| !s.is_empty())
}

/// Apply the kind overlay from the checkout at `dir`. Its Certificates and
/// Issuers need cert-manager's CRDs and webhook, so those go first. Stamps the
/// cluster with the manifests' [`deploy_key`] once all of them applied.
fn kind_deploy(dir: &Path) -> Result<()> {
    let key = deploy_key(dir)?;
    // A deploy that stops partway leaves no stamp, so the next review redeploys.
    let unstamp = format!("{DEPLOY_STAMP}-");
    let _ = ok(&mut kubectl(&[
        "annotate",
        "namespace",
        "pedagog-system",
        &unstamp,
    ]));
    for crds in CRDS {
        shown(kubectl(&["apply", "-k", crds]).current_dir(dir))?;
    }
    shown(&mut kubectl(&[
        "wait",
        "--for=condition=Established",
        "crd",
        "--all",
        "--timeout=120s",
    ]))?;
    shown(&mut kubectl(&[
        "-n",
        "cert-manager",
        "rollout",
        "status",
        "deploy/cert-manager-webhook",
        "--timeout=300s",
    ]))?;
    let manifests = ok(kubectl(&["kustomize", "deploy/overlays/kind"]).current_dir(dir))?;
    recreate_setup_jobs(&manifests)?;
    // A webhook that just turned ready can refuse for a few seconds while its CA is injected.
    let mut tries = 0;
    while let Err(why) = apply(&manifests) {
        tries += 1;
        if tries == 6 {
            return Err(why);
        }
        eprintln!("retrying in 10s");
        std::thread::sleep(std::time::Duration::from_secs(10));
    }
    registry_access()?;
    let stamp = format!("{DEPLOY_STAMP}={key}");
    ok(&mut kubectl(&[
        "annotate",
        "--overwrite",
        "namespace",
        "pedagog-system",
        &stamp,
    ]))
    .map(drop)
}

/// `kubectl apply` the rendered `manifests`.
fn apply(manifests: &str) -> Result<()> {
    let mut child = kubectl(&["apply", "-f", "-"])
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't run kubectl: {e}"))?;
    std::io::Write::write_all(
        child.stdin.as_mut().ok_or("no stdin")?,
        manifests.as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    drop(child.stdin.take());
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("kubectl apply failed ({status})"))
    }
}

/// The (namespace, name) of every Job in the rendered `manifests`: the one-off
/// setup Jobs, such as `garage-bootstrap`.
fn setup_jobs(manifests: &str) -> Vec<(String, String)> {
    let mut jobs = Vec::new();
    for doc in manifests.split("\n---\n") {
        let top = |key: &str| {
            doc.lines()
                .find_map(|l| l.strip_prefix(key)?.strip_prefix(": "))
                .map(str::trim)
        };
        if top("kind") != Some("Job") || top("apiVersion") != Some("batch/v1") {
            continue;
        }
        let meta = doc
            .lines()
            .skip_while(|l| *l != "metadata:")
            .skip(1)
            .take_while(|l| l.starts_with(' '));
        let (mut name, mut namespace) = (None, None);
        for l in meta {
            let field = |key: &str| {
                let v = l
                    .strip_prefix("  ")?
                    .strip_prefix(key)?
                    .strip_prefix(": ")?;
                Some(v.trim().trim_matches(['"', '\'']).to_owned())
            };
            name = name.or_else(|| field("name"));
            namespace = namespace.or_else(|| field("namespace"));
        }
        if let (Some(name), Some(namespace)) = (name, namespace) {
            jobs.push((namespace, name));
        }
    }
    jobs
}

/// Whether the live Job `job` (`kubectl get -o json`) has succeeded.
fn succeeded(job: &serde_json::Value) -> bool {
    job["status"]["conditions"].as_array().is_some_and(|cs| {
        cs.iter()
            .any(|c| c["type"] == "Complete" && c["status"] == "True")
    })
}

/// A Job's pod template can't change, so applying a changed setup Job over the
/// finished one fails. Delete the ones that succeeded (their scripts are
/// re-runnable) so the apply creates them again; leave running or failed ones.
fn recreate_setup_jobs(manifests: &str) -> Result<()> {
    for (namespace, name) in setup_jobs(manifests) {
        let live = ok(&mut kubectl(&[
            "-n",
            &namespace,
            "get",
            "job",
            &name,
            "-o",
            "json",
            "--ignore-not-found",
        ]))?;
        if live.trim().is_empty() {
            continue;
        }
        let job: serde_json::Value =
            serde_json::from_str(&live).map_err(|e| format!("job {namespace}/{name}: {e}"))?;
        if succeeded(&job) {
            println!("recreating the finished job {namespace}/{name}");
            shown(&mut kubectl(&[
                "-n",
                &namespace,
                "delete",
                "job",
                &name,
                "--ignore-not-found",
            ]))?;
        }
    }
    Ok(())
}

/// What jobs' log says of the ingredients the recipes pin.
#[derive(Debug, PartialEq, Eq)]
enum Ingredients {
    Ready,
    Syncing,
    /// A pass left some missing; jobs tries again in ten minutes.
    Failed(Vec<String>),
}

fn ingredients_in(log: &str) -> Ingredients {
    if log.lines().any(|l| l.contains("ingredients ready")) {
        return Ingredients::Ready;
    }
    let failed: Vec<String> = log
        .lines()
        .filter(|l| {
            l.contains("an ingredient couldn't be stored")
                || l.contains("syncing ingredients failed")
        })
        .map(str::to_owned)
        .collect();
    if failed.is_empty() {
        Ingredients::Syncing
    } else {
        Ingredients::Failed(failed)
    }
}

/// Wait until jobs has stored every ingredient the recipes pin, so the first
/// builds don't fail on one that isn't there yet.
fn wait_ingredients() -> Result<()> {
    const WITHIN: std::time::Duration = std::time::Duration::from_secs(600);
    shown(&mut kubectl(&[
        "-n",
        "pedagog-builds",
        "rollout",
        "status",
        "deploy/pedagog-jobs",
        "--timeout=300s",
    ]))?;
    let start = std::time::Instant::now();
    println!("waiting for jobs to store the ingredients the recipes pin");
    loop {
        let log = ok(&mut kubectl(&[
            "-n",
            "pedagog-builds",
            "logs",
            "deploy/pedagog-jobs",
        ]))?;
        match ingredients_in(&log) {
            Ingredients::Ready => {
                println!("ingredients ready ({}s)", start.elapsed().as_secs());
                return Ok(());
            }
            Ingredients::Failed(lines) => {
                return Err(format!(
                    "deployed, but jobs couldn't store every ingredient; builds that need one fail until its next try, in ten minutes:\n{}",
                    lines.join("\n")
                ));
            }
            Ingredients::Syncing if start.elapsed() > WITHIN => {
                return Err(format!(
                    "deployed, but jobs didn't say `ingredients ready` within {}s (an image older than this checkout never says it: cargo xtask kind-load jobs)",
                    WITHIN.as_secs()
                ));
            }
            Ingredients::Syncing => std::thread::sleep(std::time::Duration::from_secs(2)),
        }
    }
}

/// Let the node pull from the in-cluster registry by its Service name over
/// plain HTTP (validation pods run built images). Idempotent.
fn registry_access() -> Result<()> {
    let ip = ok(&mut kubectl(&[
        "-n",
        "pedagog-data",
        "get",
        "svc",
        "registry-service",
        "-o",
        "jsonpath={.spec.clusterIP}",
    ]))?;
    let node = "pedagog-control-plane";
    let enable = r#"grep -q config_path /etc/containerd/config.toml || {
  printf '\n[plugins."io.containerd.grpc.v1.cri".registry]\n  config_path = "/etc/containerd/certs.d"\n' >> /etc/containerd/config.toml
  systemctl restart containerd
}"#;
    ok(&mut here(&engine(), &["exec", node, "sh", "-c", enable]))?;
    let dir = "/etc/containerd/certs.d/registry-service.pedagog-data.svc:5000";
    let hosts = format!(
        "server = \"http://{ip}:5000\"\n\n[host.\"http://{ip}:5000\"]\n  capabilities = [\"pull\", \"resolve\"]\n"
    );
    ok(&mut here(
        &engine(),
        &[
            "exec",
            node,
            "sh",
            "-c",
            &format!("mkdir -p '{dir}' && cat > '{dir}/hosts.toml' <<'EOF'\n{hosts}EOF"),
        ],
    ))?;
    println!(
        "kind node ({CONTEXT}) pulls registry-service.pedagog-data.svc:5000 from http://{ip}:5000"
    );
    Ok(())
}

/// The first load's budget: wasm, js, css and the preloaded fonts, gzipped.
/// Going over warns; it doesn't fail.
const WEB_BUDGET: u64 = 1024 * 1024;

/// Where `web-budget` leaves the first load's size, in bytes, for the next
/// run to compare with (CI keeps main's).
const WEB_SIZE: &str = "target/web-size";

fn web_budget() -> Result<()> {
    run(Task::WebBuild)?;
    let dist = root().join("target/web");
    let index = std::fs::read_to_string(dist.join("index.html")).map_err(|e| e.to_string())?;
    let mut files: Vec<String> = std::fs::read_dir(&dist)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|f| [".wasm", ".js", ".css"].iter().any(|x| f.ends_with(x)))
        .collect();
    files.extend(preloaded(&index));
    let mut total = 0;
    for f in &files {
        let path = dist.join(f.trim_start_matches('/'));
        // woff2 is compressed already; gzip the rest as the api serves them.
        let size = if f.ends_with(".woff2") {
            std::fs::metadata(&path)
                .map(|m| m.len())
                .map_err(|e| format!("{f}: {e}"))?
        } else {
            ok(Command::new("sh")
                .arg("-c")
                .arg(format!("gzip -9c '{}' | wc -c", path.display())))?
            .trim()
            .parse::<u64>()
            .map_err(|e| e.to_string())?
        };
        println!("{:>8} KB  {f}", size / 1024);
        total += size;
    }
    // Main's size: from `WEB_SIZE_BASELINE` (CI), else this checkout's last run.
    let (baseline_file, than) = match std::env::var("WEB_SIZE_BASELINE") {
        Ok(f) => (std::path::PathBuf::from(f), "main"),
        Err(_) => (root().join(WEB_SIZE), "the last run"),
    };
    let baseline = std::fs::read_to_string(&baseline_file)
        .ok()
        .and_then(|s| s.trim().parse().ok());
    let said = size_report(total, WEB_BUDGET, baseline.map(|b| (b, than)));
    println!("{}", said.line);
    std::fs::write(root().join(WEB_SIZE), total.to_string()).map_err(|e| e.to_string())?;
    if let Ok(summary) = std::env::var("GITHUB_STEP_SUMMARY") {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(summary)
            .map_err(|e| e.to_string())?;
        writeln!(f, "### Web first load\n\n{}\n", said.line).map_err(|e| e.to_string())?;
    }
    if said.over {
        let warning = format!(
            "the web UI's first load is {} KB, over its {} KB budget",
            total / 1024,
            WEB_BUDGET / 1024
        );
        if std::env::var_os("GITHUB_ACTIONS").is_some() {
            println!("::warning title=Web budget::{warning}");
        } else {
            eprintln!("warning: {warning}");
        }
    }
    Ok(())
}

struct SizeReport {
    line: String,
    over: bool,
}

/// The first load against its budget, and its change from `baseline` (a size and what it was).
fn size_report(total: u64, budget: u64, baseline: Option<(u64, &str)>) -> SizeReport {
    let kb = |b: u64| b as f64 / 1024.0;
    let change = match baseline {
        Some((b, than)) if b == total => format!(", unchanged from {than}"),
        Some((b, than)) => format!(
            ", {}{:.1} KB from {than}",
            if total > b { "+" } else { "−" },
            kb(total.abs_diff(b))
        ),
        None => String::new(),
    };
    SizeReport {
        line: format!(
            "{:.1} KB first load (budget {} KB){change}",
            kb(total),
            budget / 1024
        ),
        over: total > budget,
    }
}

/// The fonts `index.html` preloads (`<link rel="preload" href="…" as="font">`).
fn preloaded(index: &str) -> Vec<String> {
    index
        .split("<link")
        .filter(|l| l.contains("rel=\"preload\"") && l.contains("as=\"font\""))
        .filter_map(|l| {
            l.split("href=\"")
                .nth(1)?
                .split('"')
                .next()
                .map(str::to_owned)
        })
        .collect()
}

fn web_test() -> Result<()> {
    let wanted = wasm_bindgen_version()?;
    let have = ok(&mut here("wasm-bindgen-test-runner", &["--version"])).unwrap_or_default();
    if !have.contains(&wanted) {
        println!("installing wasm-bindgen-cli {wanted} (it must match Cargo.lock)");
        shown(&mut here(
            "cargo",
            &[
                "install",
                "wasm-bindgen-cli",
                "--version",
                &wanted,
                "--locked",
            ],
        ))?;
    }
    let driver = find_chromedriver()?;
    shown(
        here(
            "cargo",
            &[
                "test",
                "-p",
                "pedagog-web",
                "--target",
                "wasm32-unknown-unknown",
            ],
        )
        .env("CHROMEDRIVER", driver),
    )
}

/// The `wasm-bindgen` version in Cargo.lock.
fn wasm_bindgen_version() -> Result<String> {
    let lock = std::fs::read_to_string(root().join("Cargo.lock")).map_err(|e| e.to_string())?;
    lock.split("[[package]]")
        .find(|p| p.contains("name = \"wasm-bindgen\"\n"))
        .and_then(|p| {
            p.split("version = \"")
                .nth(1)?
                .split('"')
                .next()
                .map(str::to_owned)
        })
        .ok_or_else(|| "no wasm-bindgen in Cargo.lock".into())
}

/// A chromedriver: `CHROMEDRIVER`, the GitHub runner's (`CHROMEWEBDRIVER`),
/// one on PATH, or one fetched for this machine's Chrome.
fn find_chromedriver() -> Result<String> {
    if let Ok(d) = std::env::var("CHROMEDRIVER") {
        return Ok(d);
    }
    if let Ok(dir) = std::env::var("CHROMEWEBDRIVER") {
        let d = Path::new(&dir).join("chromedriver");
        if d.exists() {
            return Ok(d.display().to_string());
        }
    }
    match ok(&mut here("which", &["chromedriver"])) {
        Ok(found) if !found.trim().is_empty() => Ok(found.trim().to_owned()),
        _ => chromedriver(),
    }
}

/// A chromedriver for this machine's Chrome, from Chrome for Testing, kept in target/tools.
fn chromedriver() -> Result<String> {
    let chrome = if cfg!(target_os = "macos") {
        "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    } else {
        "google-chrome"
    };
    let version = ok(Command::new(chrome).arg("--version"))
        .map_err(|_| "Chrome isn't installed (or set CHROMEDRIVER)".to_owned())?;
    let full = version
        .split_whitespace()
        .last()
        .unwrap_or_default()
        .to_owned();
    let build = full
        .rsplit_once('.')
        .map(|(b, _)| b.to_owned())
        .unwrap_or(full);
    let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "mac-arm64",
        ("macos", _) => "mac-x64",
        _ => "linux64",
    };
    let tools = root().join("target/tools");
    let driver = tools.join(format!("chromedriver-{platform}/chromedriver"));
    let stamp = tools.join(format!("chromedriver-{platform}/for-chrome"));
    if driver.exists() && std::fs::read_to_string(&stamp).is_ok_and(|s| s == build) {
        return Ok(driver.display().to_string());
    }
    let index = reqwest::blocking::get(
        "https://googlechromelabs.github.io/chrome-for-testing/latest-patch-versions-per-build-with-downloads.json",
    )
    .and_then(|r| r.text())
    .map_err(|e| format!("Chrome for Testing: {e}"))?;
    let url = chromedriver_url(&index, &build, platform)
        .ok_or_else(|| format!("no chromedriver for Chrome {build} ({platform})"))?;
    std::fs::create_dir_all(&tools).map_err(|e| e.to_string())?;
    let zip = tools.join("chromedriver.zip");
    let bytes = reqwest::blocking::get(&url)
        .and_then(|r| r.bytes())
        .map_err(|e| e.to_string())?;
    std::fs::write(&zip, &bytes).map_err(|e| e.to_string())?;
    ok(Command::new("unzip")
        .arg("-oq")
        .arg(&zip)
        .arg("-d")
        .arg(&tools))?;
    std::fs::write(&stamp, &build).map_err(|e| e.to_string())?;
    println!("chromedriver for Chrome {build}: {}", driver.display());
    Ok(driver.display().to_string())
}

/// The download URL for `platform`'s chromedriver for Chrome `build` (major.minor.build).
fn chromedriver_url(index: &str, build: &str, platform: &str) -> Option<String> {
    let index: serde_json::Value = serde_json::from_str(index).ok()?;
    index["builds"][build]["downloads"]["chromedriver"]
        .as_array()?
        .iter()
        .find(|d| d["platform"] == platform)?["url"]
        .as_str()
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_deploy_key_covers_the_kind_overlay_and_the_base() {
        let files: Vec<String> = deploy_files(&root())
            .unwrap()
            .iter()
            .map(|f| f.strip_prefix(root()).unwrap().display().to_string())
            .collect();
        for f in [
            "deploy/base/kustomization.yaml",
            "deploy/base/jobs/deployment.yaml",
            "deploy/overlays/kind/kustomization.yaml",
            "deploy/overlays/kind/patches/jobs-kind.yaml",
        ] {
            assert!(files.iter().any(|g| g == f), "{f}");
        }
        assert!(!files.iter().any(|f| f.starts_with("deploy/overlays/prod")));
        assert_eq!(deploy_key(&root()).unwrap(), deploy_key(&root()).unwrap());
    }

    #[test]
    fn setup_jobs_are_the_top_level_jobs_in_the_manifests() {
        let manifests = "\
apiVersion: apps/v1
kind: Deployment
metadata:
  name: pedagog-jobs
  namespace: pedagog-builds
spec:
  template:
    metadata:
      name: inner
      namespace: inner
    spec:
      containers:
      - env:
        - name: KIND
          value: Job
---
apiVersion: batch/v1
kind: Job
metadata:
  labels:
    name: not-this
  name: \"garage-bootstrap\"
  namespace: pedagog-data
spec:
  template:
    metadata:
      name: inner
---
apiVersion: example.io/v1
kind: Job
metadata:
  name: not-a-batch-job
  namespace: pedagog-data
";
        assert_eq!(
            setup_jobs(manifests),
            [("pedagog-data".to_owned(), "garage-bootstrap".to_owned())]
        );
    }

    #[test]
    fn the_kind_overlays_setup_jobs_are_found() {
        let manifests = ["garage", "glitchtip"]
            .map(|s| {
                std::fs::read_to_string(root().join(format!("deploy/base/{s}/bootstrap-job.yaml")))
                    .unwrap()
            })
            .join("\n---\n");
        assert_eq!(
            setup_jobs(&manifests),
            [
                ("pedagog-data".to_owned(), "garage-bootstrap".to_owned()),
                ("pedagog-data".to_owned(), "glitchtip-bootstrap".to_owned()),
            ]
        );
    }

    #[test]
    fn only_a_succeeded_job_is_recreated() {
        let job = |status: serde_json::Value| serde_json::json!({ "status": status });
        let condition = |kind: &str, status: &str| {
            job(serde_json::json!({ "conditions": [{ "type": kind, "status": status }] }))
        };
        assert!(succeeded(&condition("Complete", "True")));
        assert!(!succeeded(&condition("Complete", "False")));
        assert!(!succeeded(&condition("Failed", "True")));
        assert!(!succeeded(&job(serde_json::json!({ "active": 1 }))));
        assert!(!succeeded(&job(serde_json::json!({}))));
    }

    #[test]
    fn builds_run_without_what_cargo_run_adds() {
        for name in [
            "CARGO_MANIFEST_DIR",
            "CARGO_PKG_NAME",
            "CARGO",
            "DYLD_FALLBACK_LIBRARY_PATH",
            "RUSTUP_TOOLCHAIN",
        ] {
            assert!(set_by_cargo_run(name), "{name}");
        }
        for name in [
            "CARGO_HOME",
            "CARGO_TARGET_DIR",
            "RUSTUP_HOME",
            "PATH",
            "CC",
        ] {
            assert!(!set_by_cargo_run(name), "{name}");
        }
    }

    #[test]
    fn ingredients_are_ready_once_a_pass_left_none_missing() {
        let synced = "INFO pedagog_jobs: listening addr=0.0.0.0:8080\n\
            INFO pedagog_jobs::ingredients: ingredients synced stored=[\"a\"] deleted=[]\n";
        assert_eq!(ingredients_in(synced), Ingredients::Syncing);
        let ready = format!("{synced}INFO pedagog_jobs::ingredients: ingredients ready\n");
        assert_eq!(ingredients_in(&ready), Ingredients::Ready);
        let missing =
            "ERROR pedagog_jobs::ingredients: an ingredient couldn't be stored ingredient=x: 403\n";
        assert_eq!(
            ingredients_in(missing),
            Ingredients::Failed(vec![missing.trim_end().to_owned()])
        );
        // A later pass that stored it is what counts.
        let recovered = format!("{missing}INFO pedagog_jobs::ingredients: ingredients ready\n");
        assert_eq!(ingredients_in(&recovered), Ingredients::Ready);
        assert!(matches!(
            ingredients_in("ERROR pedagog_jobs::ingredients: syncing ingredients failed error=…"),
            Ingredients::Failed(_)
        ));
    }

    #[test]
    fn only_podman_is_told_the_archive_format() {
        assert_eq!(
            save_args("podman", "a.tar", "t"),
            ["save", "--format", "docker-archive", "-o", "a.tar", "t"]
        );
        assert_eq!(
            save_args("docker", "a.tar", "t"),
            ["save", "-o", "a.tar", "t"]
        );
    }

    #[test]
    fn the_size_report_says_the_change_and_warns_over_budget() {
        let r = size_report(600 * 1024, 650 * 1024, Some((500 * 1024, "main")));
        assert_eq!(
            r.line,
            "600.0 KB first load (budget 650 KB), +100.0 KB from main"
        );
        assert!(!r.over);
        let r = size_report(700 * 1024, 650 * 1024, Some((700 * 1024, "main")));
        assert_eq!(
            r.line,
            "700.0 KB first load (budget 650 KB), unchanged from main"
        );
        assert!(r.over);
        assert_eq!(
            size_report(512, 650 * 1024, Some((1024, "the last run"))).line,
            "0.5 KB first load (budget 650 KB), −0.5 KB from the last run"
        );
        assert!(!size_report(1, 2, None).line.contains("main"));
    }

    #[test]
    fn budgets_count_preloaded_fonts_and_drivers_match_chrome() {
        let index = r#"<link rel="preload" href="/fonts/a.woff2" as="font" type="font/woff2" crossorigin />
            <link rel="stylesheet" href="/x.css" />"#;
        assert_eq!(preloaded(index), ["/fonts/a.woff2"]);
        let cft = r#"{"builds": {"155.0.8059": {"downloads": {"chromedriver": [
            {"platform": "linux64", "url": "https://x/linux64.zip"},
            {"platform": "mac-arm64", "url": "https://x/mac-arm64.zip"}]}}}}"#;
        assert_eq!(
            chromedriver_url(cft, "155.0.8059", "mac-arm64").as_deref(),
            Some("https://x/mac-arm64.zip")
        );
        assert_eq!(chromedriver_url(cft, "154.0.1", "linux64"), None);
    }

    #[test]
    fn the_build_cache_is_kept_where_podman_would_lose_it() {
        assert_eq!(cache_care("docker", false, false), CacheCare::Nothing);
        assert_eq!(cache_care("podman", true, false), CacheCare::InMachine);
        // The host's own file says nothing about the machine's.
        assert_eq!(cache_care("podman", true, true), CacheCare::InMachine);
        assert_eq!(cache_care("podman", false, false), CacheCare::Hint);
        assert_eq!(cache_care("podman", false, true), CacheCare::Nothing);
        let script = cache_rule_script();
        assert!(script.contains("x /var/tmp/buildah-cache-*"), "{script}");
        assert!(
            script.ends_with("> /etc/tmpfiles.d/pedagog-buildah-cache.conf"),
            "{script}"
        );
        assert!(
            !script.contains('"'),
            "it's wrapped in double quotes: {script}"
        );
    }

    #[test]
    fn the_crds_applied_first_are_the_bases_own() {
        let base = std::fs::read_to_string(root().join("deploy/base/kustomization.yaml")).unwrap();
        for crds in CRDS {
            assert!(
                root().join(crds).join("kustomization.yaml").exists(),
                "{crds}"
            );
            let entry = format!("- {}/", crds.trim_start_matches("deploy/base/"));
            assert!(base.contains(&entry), "the base doesn't list {crds}");
        }
    }

    /// Every YAML document under `deploy/`, with its `kind` and `metadata.name`.
    fn deploy_docs() -> Vec<(String, String, String)> {
        fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap() {
                let path = e.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|x| x == "yaml") {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(&root().join("deploy"), &mut files);
        let mut docs = Vec::new();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            for doc in text.split("\n---\n") {
                let kind = doc.lines().find_map(|l| l.strip_prefix("kind: "));
                let name = doc
                    .lines()
                    .skip_while(|l| *l != "metadata:")
                    .find_map(|l| l.strip_prefix("  name: "));
                if let (Some(kind), Some(name)) = (kind, name) {
                    docs.push((
                        kind.trim().to_owned(),
                        name.trim().to_owned(),
                        doc.to_owned(),
                    ));
                }
            }
        }
        docs
    }

    // RWO is per node, so a rolling update can run two pods on one volume.
    #[test]
    fn deployments_on_a_read_write_once_volume_recreate() {
        let docs = deploy_docs();
        let rwo: Vec<&str> = docs
            .iter()
            .filter(|(kind, _, doc)| {
                kind == "PersistentVolumeClaim" && doc.contains("ReadWriteOnce")
            })
            .map(|(_, name, _)| name.as_str())
            .collect();
        assert!(rwo.contains(&"postgres-pvc"), "{rwo:?}");
        let mut checked = Vec::new();
        for (kind, name, doc) in &docs {
            let claims_rwo = doc.lines().any(|l| {
                l.trim()
                    .strip_prefix("claimName: ")
                    .is_some_and(|c| rwo.contains(&c.trim()))
            });
            if kind != "Deployment" || !claims_rwo {
                continue;
            }
            assert!(
                doc.contains("\n  strategy:\n    type: Recreate\n"),
                "{name} mounts a ReadWriteOnce volume but isn't Recreate"
            );
            checked.push(name.as_str());
        }
        for (kind, name, doc) in &docs {
            if kind == "Deployment" && checked.contains(&name.as_str()) {
                assert!(!doc.contains("RollingUpdate"), "a patch makes {name} roll");
            }
        }
        checked.sort_unstable();
        assert_eq!(checked, ["postgres", "registry"]);
    }

    // jobs may create Jobs in pedagog-data, so only this keeps the backups' keys from it.
    #[test]
    fn jobs_is_refused_the_backups_keys() {
        let docs = deploy_docs();
        let find = |kind: &str| {
            docs.iter()
                .find(|(k, n, _)| k == kind && n == "pedagog-jobs-no-backup-keys")
                .map(|(_, _, doc)| doc.as_str())
                .unwrap_or_else(|| panic!("no {kind} pedagog-jobs-no-backup-keys"))
        };
        let policy = find("ValidatingAdmissionPolicy");
        for needed in [
            "garage-backups-key",
            "garage-restore-key",
            "'system:serviceaccount:pedagog-builds:pedagog-jobs'",
            "kubernetes.io/metadata.name: pedagog-data",
            "failurePolicy: Fail",
            r#"resources: ["jobs", "cronjobs"]"#,
            r#"resources: ["pods"]"#,
        ] {
            assert!(policy.contains(needed), "the policy lacks {needed}");
        }
        let binding = find("ValidatingAdmissionPolicyBinding");
        assert!(binding.contains("policyName: pedagog-jobs-no-backup-keys"));
        assert!(binding.contains("validationActions: [Deny]"));
        let kustomization =
            std::fs::read_to_string(root().join("deploy/base/backup/kustomization.yaml")).unwrap();
        assert!(kustomization.contains("  - keys-policy.yaml\n"));
    }

    #[test]
    fn images_are_named_after_their_file() {
        assert_eq!(
            image_tag("examples/pointers.yaml"),
            "localhost/pedagog/pointers"
        );
    }

    #[test]
    fn query_changes_are_spotted() {
        let read = |f: &str| match f {
            "crates/store/src/db/x.rs" => Some("sqlx::query!(\"SELECT 1\")".to_owned()),
            _ => Some("fn main() {}".to_owned()),
        };
        let s = |files: &[&str]| files.iter().map(|f| f.to_string()).collect::<Vec<_>>();
        assert!(touches_queries(
            &s(&["crates/store/migrations/0016_x.up.sql"]),
            read
        ));
        assert!(touches_queries(&s(&[".sqlx/query-1.json"]), read));
        assert!(touches_queries(&s(&["crates/store/src/db/x.rs"]), read));
        assert!(!touches_queries(
            &s(&["crates/web/src/main.rs", "README.md"]),
            read
        ));
    }
}
