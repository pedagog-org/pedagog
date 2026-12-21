//! `cargo xtask seed-target`: start a worktree's `target/` as an APFS clone of
//! a warm build of origin/main, so its first build compiles only our crates
//! (docs/plans/2026-12-20-worktree-build-cache.md).
//!
//! The seed lives in the main checkout: `target/seed/src` (a detached worktree
//! at origin/main) and `target/seed/target` (its build). Claude Code's
//! WorktreeCreate hook (`scripts/worktree-hook`) runs the seed's own xtask.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use pedagog_e2e::{Result, ok};

use crate::shown;

/// Past this, cloning gives up and the worktree builds cold: the hook that
/// waits on it must stay well inside its timeout.
const CLONE_BUDGET: Duration = Duration::from_secs(30);

/// What agents run (CI's clippy, the test build, the wasm clippy, `cargo
/// xtask`), so their dependencies are in the seed with the same features.
/// `-D warnings` only reaches our crates, which rebuild anyway.
const SEED_BUILDS: [&[&str]; 4] = [
    &[
        "clippy",
        "--locked",
        "--workspace",
        "--all-targets",
        "--all-features",
    ],
    &[
        "test",
        "--locked",
        "--workspace",
        "--all-features",
        "--no-run",
    ],
    &[
        "clippy",
        "--locked",
        "-p",
        "pedagog-web",
        "--target",
        "wasm32-unknown-unknown",
    ],
    &["build", "--locked", "-p", "xtask"],
];

/// The seed's files, under the main checkout's `target/seed/`.
struct Seed {
    dir: PathBuf,
}

impl Seed {
    fn new(main: &Path) -> Self {
        Self {
            dir: main.join("target/seed"),
        }
    }
    /// The detached worktree at origin/main the seed is built from.
    fn src(&self) -> PathBuf {
        self.dir.join("src")
    }
    /// What worktrees clone.
    fn target(&self) -> PathBuf {
        self.dir.join("target")
    }
    /// A refresh builds here, then swaps it in, so nobody clones a half build.
    fn next(&self) -> PathBuf {
        self.dir.join("next")
    }
    fn old(&self) -> PathBuf {
        self.dir.join("old")
    }
    /// [`stamp`] of the commit `target` was built at.
    fn stamp(&self) -> PathBuf {
        self.dir.join("stamp")
    }
    fn lock(&self) -> PathBuf {
        self.dir.join("refresh.lock")
    }
    fn log(&self) -> PathBuf {
        self.dir.join("refresh.log")
    }
}

pub(crate) fn seed_target(into: Option<&Path>, force: bool, refresh: bool) -> Result<()> {
    let here = match into {
        Some(dir) => dir.to_path_buf(),
        None => std::env::current_dir().map_err(|e| e.to_string())?,
    };
    let main = main_checkout_of(&here)?;
    if refresh {
        refresh_seed(&main)
    } else {
        seed_into(&here, &main, force)
    }
}

/// The main checkout `dir` belongs to (it may be a linked worktree).
fn main_checkout_of(dir: &Path) -> Result<PathBuf> {
    let common = git_out(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    main_checkout(Path::new(&common))
        .map(Path::to_path_buf)
        .ok_or_else(|| format!("{common} isn't a checkout's .git"))
}

/// The main checkout from git's common dir (`<main>/.git`).
fn main_checkout(common_dir: &Path) -> Option<&Path> {
    if common_dir.file_name()? == ".git" {
        common_dir.parent()
    } else {
        None
    }
}

fn seed_into(here: &Path, main: &Path, force: bool) -> Result<()> {
    let into = PathBuf::from(git_out(here, &["rev-parse", "--show-toplevel"])?);
    let target = into.join("target");
    check_into(&into, main, target.exists(), force)?;
    let seed = Seed::new(main);
    let built_at = fs::read_to_string(seed.stamp()).ok();
    let upstream = stamp(main, "origin/main").ok();
    let plan = plan(
        seed.target().is_dir(),
        built_at.as_deref().map(str::trim),
        upstream.as_deref(),
    );
    if plan.refresh {
        match start_refresh(main, &seed) {
            Ok(true) => eprintln!(
                "seed: behind origin/main's Cargo.lock (or missing); refreshing in the background (log: {})",
                seed.log().display()
            ),
            Ok(false) => eprintln!("seed: a refresh is already running"),
            Err(e) => eprintln!("warning: seed: couldn't start a refresh: {e}"),
        }
    }
    if !plan.clone {
        eprintln!(
            "warning: seed: there's no seed yet, so the first build here is cold (`cargo xtask seed-target` once it's built)"
        );
        return Ok(());
    }
    if force && target.exists() {
        fs::remove_dir_all(&target).map_err(|e| format!("{}: {e}", target.display()))?;
    }
    let started = Instant::now();
    clone_tree(&seed.target(), &target, Some(CLONE_BUDGET))?;
    let touched = match touch_sources(&into) {
        Ok(n) => n,
        Err(e) => {
            // A clone with old source mtimes could reuse stale builds.
            let _ = fs::remove_dir_all(&target);
            return Err(e);
        }
    };
    eprintln!(
        "seed: {} cloned from the seed in {:.1}s and {touched} sources touched: dependencies are reused, our crates rebuild once",
        target.display(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// Seeding goes into a worktree's own, absent `target/`.
fn check_into(into: &Path, main: &Path, target_exists: bool, force: bool) -> Result<()> {
    if into == main {
        return Err(
            "this is the main checkout, which keeps its own target/: seed worktrees".into(),
        );
    }
    if target_exists && !force {
        return Err(format!(
            "{} already exists (--force replaces it)",
            into.join("target").display()
        ));
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct Plan {
    clone: bool,
    refresh: bool,
}

/// Clone whatever seed there is; refresh it when there's none or when it was
/// built at another `stamp` than origin/main's (unknown: leave it).
fn plan(seed: bool, built_at: Option<&str>, upstream: Option<&str>) -> Plan {
    let behind = match (built_at, upstream) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(built), Some(up)) => built != up,
    };
    Plan {
        clone: seed,
        refresh: !seed || behind,
    }
}

/// What makes a seed's dependency builds useless: `rev`'s Cargo.lock and
/// toolchain (their blob ids).
fn stamp(dir: &Path, rev: &str) -> Result<String> {
    let out = git_out(
        dir,
        &[
            "rev-parse",
            &format!("{rev}:Cargo.lock"),
            &format!("{rev}:rust-toolchain.toml"),
        ],
    )?;
    Ok(out.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Make cargo rebuild our crates in `dir` once, instead of trusting a build of
/// other sources: it compares their mtimes with the build's, not contents.
pub(crate) fn touch_sources(dir: &Path) -> Result<usize> {
    let listing = ok(Command::new("git")
        .args(["ls-files", "-s", "-z"])
        .current_dir(dir))?;
    let files = sources(&listing);
    touch(dir, &files, SystemTime::now())?;
    Ok(files.len())
}

/// Our crates' sources from `git ls-files -s -z`: crates/, the workspace
/// manifests, .sqlx/ (read by the query macros) and clippy.toml. Not
/// submodules (mode 160000), which aren't files.
fn sources(listing: &str) -> Vec<&str> {
    listing
        .split('\0')
        .filter_map(|entry| {
            let (meta, path) = entry.split_once('\t')?;
            let ours = path.starts_with("crates/")
                || path.starts_with(".sqlx/")
                || matches!(path, "Cargo.toml" | "Cargo.lock" | "clippy.toml");
            (ours && !meta.starts_with("160000")).then_some(path)
        })
        .collect()
}

/// Set the mtime of `files` (under `dir`) to `now`; skips deleted ones.
fn touch(dir: &Path, files: &[&str], now: SystemTime) -> Result<()> {
    for f in files {
        match File::open(dir.join(f)) {
            Ok(file) => file.set_modified(now).map_err(|e| format!("{f}: {e}"))?,
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{f}: {e}")),
        }
    }
    Ok(())
}

/// `cp -c -R`: an APFS clone, copy-on-write. Leaves nothing behind on failure.
fn clone_tree(from: &Path, to: &Path, budget: Option<Duration>) -> Result<()> {
    let mut child = Command::new("cp")
        .arg("-c")
        .arg("-R")
        .arg(from)
        .arg(to)
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("couldn't run cp: {e}"))?;
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break Some(status);
        }
        if budget.is_some_and(|b| started.elapsed() > b) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    match status {
        Some(s) if s.success() => Ok(()),
        _ => {
            let _ = fs::remove_dir_all(to);
            Err(match status {
                Some(_) => format!(
                    "cloning {} failed (`cp -c` clones on APFS, so macOS only)",
                    from.display()
                ),
                None => format!(
                    "cloning {} took over {}s: gave up",
                    from.display(),
                    budget.unwrap_or_default().as_secs()
                ),
            })
        }
    }
}

/// Start `seed-target --refresh` detached (its own process group, output to
/// the log), unless one is running. Whether it started one.
fn start_refresh(main: &Path, seed: &Seed) -> Result<bool> {
    fs::create_dir_all(&seed.dir).map_err(|e| e.to_string())?;
    if try_lock(&seed.lock())?.is_none() {
        return Ok(false);
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let log = File::create(seed.log()).map_err(|e| e.to_string())?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    Command::new("nice")
        .args(["-n", "10"])
        .arg(exe)
        .args(["seed-target", "--refresh"])
        .current_dir(main)
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(err)
        .process_group(0)
        .spawn()
        .map_err(|e| format!("couldn't start the refresh: {e}"))?;
    Ok(true)
}

/// The lock, if nobody else holds it. Released when the file is dropped,
/// including when its process dies.
fn try_lock(path: &Path) -> Result<Option<File>> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(format!("{}: {e}", path.display())),
    }
}

/// Bring the seed to origin/main: build a clone of it there, then swap it in.
fn refresh_seed(main: &Path) -> Result<()> {
    let seed = Seed::new(main);
    fs::create_dir_all(&seed.dir).map_err(|e| e.to_string())?;
    let Some(_lock) = try_lock(&seed.lock())? else {
        println!(
            "a seed refresh is already running (log: {})",
            seed.log().display()
        );
        return Ok(());
    };
    let started = Instant::now();
    git_out(main, &["fetch", "-q", "origin", "main"])?;
    checkout_src(main, &seed.src())?;
    let _ = fs::remove_dir_all(seed.next());
    if seed.target().is_dir() {
        clone_tree(&seed.target(), &seed.next(), None)?;
    }
    let built = SEED_BUILDS.iter().try_for_each(|args| {
        println!("seed: cargo {}", args.join(" "));
        let mut cargo = Command::new("cargo");
        for (name, _) in std::env::vars_os() {
            if name.to_str().is_some_and(set_by_cargo_run) {
                cargo.env_remove(name);
            }
        }
        shown(
            cargo
                .args(*args)
                .env("CARGO_TARGET_DIR", seed.next())
                .env("SQLX_OFFLINE", "true")
                .current_dir(seed.src()),
        )
    });
    if let Err(e) = built {
        let _ = fs::remove_dir_all(seed.next());
        return Err(format!(
            "the seed's build failed, so it stays as it was: {e}"
        ));
    }
    let stamp = stamp(&seed.src(), "HEAD")?;
    let _ = fs::remove_dir_all(seed.old());
    if seed.target().exists() {
        fs::rename(seed.target(), seed.old()).map_err(|e| e.to_string())?;
    }
    fs::rename(seed.next(), seed.target()).map_err(|e| e.to_string())?;
    fs::write(seed.stamp(), stamp).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(seed.old());
    let head = git_out(&seed.src(), &["rev-parse", "--short=12", "HEAD"])?;
    println!(
        "seed: {} built at origin/main ({head}) in {:.0}s",
        seed.target().display(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
}

/// What `cargo xtask` (`cargo run`) adds to xtask's environment. Build scripts
/// watch some of it (ring: CARGO_MANIFEST_DIR), so a seed built with it would
/// rebuild ring and everything above it in every worktree.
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

/// The seed's source: a detached worktree at origin/main.
fn checkout_src(main: &Path, src: &Path) -> Result<()> {
    if src.join(".git").exists() {
        git_out(
            src,
            &["checkout", "-q", "--force", "--detach", "origin/main"],
        )
        .map(drop)
    } else {
        // Left behind by `cargo clean`.
        let _ = fs::remove_dir_all(src);
        git_out(main, &["worktree", "prune"])?;
        let src = src.display().to_string();
        git_out(
            main,
            &["worktree", "add", "-q", "--detach", &src, "origin/main"],
        )
        .map(drop)
    }
}

fn git_out(dir: &Path, args: &[&str]) -> Result<String> {
    ok(Command::new("git")
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(dir))
    .map(|out| out.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh directory under the system's temp dir.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xtask-seed-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_main_checkout_is_the_parent_of_the_common_git_dir() {
        assert_eq!(
            main_checkout(Path::new("/code/pedagog/.git")),
            Some(Path::new("/code/pedagog"))
        );
        assert_eq!(main_checkout(Path::new("/code/pedagog.git")), None);
    }

    #[test]
    fn the_seed_lives_in_the_main_checkouts_target() {
        let seed = Seed::new(Path::new("/code/pedagog"));
        assert_eq!(seed.src(), Path::new("/code/pedagog/target/seed/src"));
        assert_eq!(seed.target(), Path::new("/code/pedagog/target/seed/target"));
        assert_eq!(seed.next(), Path::new("/code/pedagog/target/seed/next"));
    }

    #[test]
    fn only_our_crates_sources_are_touched() {
        let listing = [
            "100644 aaa 0\tCargo.toml",
            "100644 aaa 0\tCargo.lock",
            "100644 aaa 0\tclippy.toml",
            "100644 aaa 0\tcrates/core/src/lib.rs",
            "100644 aaa 0\tcrates/web/my file.rs",
            "100644 aaa 0\t.sqlx/query-1.json",
            "100644 aaa 0\tREADME.md",
            "100644 aaa 0\tdocs/crates/x.md",
            "100644 aaa 0\tdeploy/Cargo.toml",
            "160000 bbb 0\trecipes",
            "160000 bbb 0\tcrates/vendored",
            "",
        ]
        .join("\0");
        assert_eq!(
            sources(&listing),
            [
                "Cargo.toml",
                "Cargo.lock",
                "clippy.toml",
                "crates/core/src/lib.rs",
                "crates/web/my file.rs",
                ".sqlx/query-1.json",
            ]
        );
    }

    #[test]
    fn touched_sources_are_newer_than_a_build_of_older_ones() {
        let dir = scratch("touch");
        fs::create_dir_all(dir.join("crates/core")).unwrap();
        fs::write(dir.join("crates/core/lib.rs"), "").unwrap();
        let y2k = SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800);
        let file = File::open(dir.join("crates/core/lib.rs")).unwrap();
        file.set_modified(y2k).unwrap();
        let built = SystemTime::now() - Duration::from_secs(60);
        touch(
            &dir,
            &["crates/core/lib.rs", "crates/gone.rs"],
            SystemTime::now(),
        )
        .unwrap();
        let mtime = fs::metadata(dir.join("crates/core/lib.rs"))
            .unwrap()
            .modified()
            .unwrap();
        assert!(mtime > built, "{mtime:?} isn't newer than {built:?}");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn seeding_refuses_the_main_checkout_and_an_existing_target() {
        let main = Path::new("/code/pedagog");
        let wt = Path::new("/code/pedagog/.claude/worktrees/agent-1");
        assert!(check_into(main, main, false, false).is_err());
        assert!(check_into(main, main, true, true).is_err());
        assert!(check_into(wt, main, true, false).is_err());
        assert!(check_into(wt, main, true, true).is_ok());
        assert!(check_into(wt, main, false, false).is_ok());
    }

    #[test]
    fn a_seed_refreshes_when_missing_or_built_at_another_lock() {
        let fresh = Plan {
            clone: true,
            refresh: false,
        };
        assert_eq!(plan(true, Some("a t"), Some("a t")), fresh);
        assert_eq!(
            plan(true, Some("a t"), Some("b t")),
            Plan {
                clone: true,
                refresh: true
            }
        );
        // No stamp: built by hand, or interrupted after the swap.
        assert_eq!(
            plan(true, None, Some("a t")),
            Plan {
                clone: true,
                refresh: true
            }
        );
        // origin/main unknown (no remote): keep what there is.
        assert_eq!(plan(true, Some("a t"), None), fresh);
        let none = Plan {
            clone: false,
            refresh: true,
        };
        assert_eq!(plan(false, None, Some("a t")), none);
        assert_eq!(plan(false, None, None), none);
    }

    #[test]
    fn the_seed_builds_without_what_cargo_run_adds() {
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
    fn a_second_refresh_waits_its_turn() {
        let dir = scratch("lock");
        let lock = dir.join("refresh.lock");
        let held = try_lock(&lock).unwrap();
        assert!(held.is_some());
        assert!(try_lock(&lock).unwrap().is_none());
        // Not asserted: that dropping releases it. Another test's child,
        // forked before its exec, can hold the file for a moment.
        drop(held);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_failed_clone_leaves_nothing() {
        let dir = scratch("clone");
        let to = dir.join("target");
        assert!(clone_tree(&dir.join("missing"), &to, Some(CLONE_BUDGET)).is_err());
        assert!(!to.exists());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// `git` in `dir`, isolated from the user's and the system's config.
    fn git(dir: &Path, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(dir)
            .envs(GIT_ENV)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    const GIT_ENV: [(&str, &str); 6] = [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@example.com"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@example.com"),
    ];

    /// Run `scripts/worktree-hook <event>` with `json` on stdin: (succeeded,
    /// stdout, stderr).
    fn hook(event: &str, json: &str) -> (bool, String, String) {
        let mut child = Command::new(pedagog_e2e::root().join("scripts/worktree-hook"))
            .arg(event)
            .envs(GIT_ENV)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(child.stdin.as_mut().unwrap(), json.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// A clone whose origin's main moved on since (unfetched), with a local
    /// commit on top of the old main: (clone, origin's new main).
    fn repo(name: &str) -> (PathBuf, String) {
        let dir = scratch(name).canonicalize().unwrap();
        let work = dir.join("work");
        fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        git(&work, &["commit", "-q", "--allow-empty", "-m", "a"]);
        git(&dir, &["clone", "-q", "--bare", "work", "origin.git"]);
        git(&dir, &["clone", "-q", "origin.git", "repo"]);
        git(&work, &["commit", "-q", "--allow-empty", "-m", "b"]);
        git(&work, &["push", "-q", "../origin.git", "main"]);
        let new_main = git(&work, &["rev-parse", "HEAD"]);
        let repo = dir.join("repo");
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "local"]);
        (repo, new_main)
    }

    fn input(event: &str, cwd: &Path, field: &str, value: &str) -> String {
        format!(
            r#"{{"session_id":"s","transcript_path":"/t.jsonl","cwd":"{}","hook_event_name":"{event}","{field}":"{value}"}}"#,
            cwd.display()
        )
    }

    fn seeder(repo: &Path, script: &str) {
        let dir = repo.join("target/seed/target/debug");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("xtask"), script).unwrap();
        let chmod = Command::new("chmod")
            .arg("+x")
            .arg(dir.join("xtask"))
            .status();
        assert!(chmod.unwrap().success());
    }

    #[test]
    fn the_hook_creates_worktrees_as_claude_code_does_and_seeds_them() {
        let (repo, new_main) = repo("hook-create");
        // Records how it was called.
        seeder(&repo, "#!/bin/sh\necho \"$@\" > \"$3/seeded\"\n");
        let (created, stdout, stderr) = hook(
            "create",
            &input("WorktreeCreate", &repo, "name", "agent-a1"),
        );
        assert!(created, "{stderr}");
        let dir = repo.join(".claude/worktrees/agent-a1");
        assert_eq!(
            stdout.lines().last(),
            Some(dir.to_str().unwrap()),
            "{stderr}"
        );
        assert_eq!(
            stdout.lines().count(),
            1,
            "stdout is the path only: {stdout}"
        );
        assert_eq!(
            git(&dir, &["symbolic-ref", "--short", "HEAD"]),
            "worktree-agent-a1"
        );
        // From origin's main, fetched: not the local commit or the stale ref.
        assert_eq!(git(&dir, &["rev-parse", "HEAD"]), new_main);
        let base = git(&dir, &["rev-parse", "--path-format=absolute", "--git-dir"]);
        assert_eq!(
            fs::read_to_string(Path::new(&base).join("CLAUDE_BASE")).unwrap(),
            new_main
        );
        assert_eq!(
            fs::read_to_string(dir.join("seeded")).unwrap().trim(),
            format!("seed-target --into {}", dir.display())
        );
        // From inside a worktree, worktrees still go to the main checkout.
        let (created, stdout, _) =
            hook("create", &input("WorktreeCreate", &dir, "name", "agent-a2"));
        assert!(created);
        assert_eq!(
            stdout.trim(),
            repo.join(".claude/worktrees/agent-a2").to_str().unwrap()
        );
        fs::remove_dir_all(repo.parent().unwrap()).unwrap();
    }

    #[test]
    fn seeding_trouble_never_stops_a_worktree() {
        let (repo, _) = repo("hook-no-seed");
        let (created, stdout, stderr) = hook(
            "create",
            &input("WorktreeCreate", &repo, "name", "agent-b1"),
        );
        assert!(created, "{stderr}");
        assert!(stdout.trim().ends_with("/.claude/worktrees/agent-b1"));
        assert!(stderr.contains("no build seed yet"), "{stderr}");

        seeder(&repo, "#!/bin/sh\necho broken >&1\nexit 3\n");
        let (created, stdout, stderr) = hook(
            "create",
            &input("WorktreeCreate", &repo, "name", "agent-b2"),
        );
        assert!(created, "{stderr}");
        // The seeder's stdout went to stderr.
        assert!(
            stdout.trim().ends_with("/.claude/worktrees/agent-b2"),
            "{stdout}"
        );
        assert!(
            stderr.contains("broken") && stderr.contains("seeding failed"),
            "{stderr}"
        );

        for name in ["", "../x", "-x", "a b", "a\\\"b"] {
            let (created, stdout, _) =
                hook("create", &input("WorktreeCreate", &repo, "name", name));
            assert!(!created && stdout.is_empty(), "{name:?}: {stdout}");
        }
        fs::remove_dir_all(repo.parent().unwrap()).unwrap();
    }

    #[test]
    fn removing_keeps_branches_with_unpushed_work() {
        let (repo, _) = repo("hook-remove");
        let mut dirs = vec![];
        for name in ["agent-c1", "agent-c2"] {
            let (created, stdout, stderr) =
                hook("create", &input("WorktreeCreate", &repo, "name", name));
            assert!(created, "{stderr}");
            dirs.push(PathBuf::from(stdout.trim()));
        }
        git(&dirs[1], &["commit", "-q", "--allow-empty", "-m", "work"]);
        fs::write(dirs[1].join("untracked"), "").unwrap();
        for dir in &dirs {
            let path = dir.to_str().unwrap();
            let (removed, _, stderr) = hook(
                "remove",
                &input("WorktreeRemove", &repo, "worktree_path", path),
            );
            assert!(removed, "{stderr}");
            assert!(!dir.exists());
        }
        let branches = git(&repo, &["branch", "--format=%(refname:short)"]);
        assert!(!branches.contains("worktree-agent-c1"), "{branches}");
        assert!(branches.contains("worktree-agent-c2"), "{branches}");

        let main = repo.to_str().unwrap();
        for path in [main, "/elsewhere"] {
            let (removed, _, _) = hook(
                "remove",
                &input("WorktreeRemove", &repo, "worktree_path", path),
            );
            assert!(!removed, "{path}");
        }
        assert!(repo.join(".git").exists());
        fs::remove_dir_all(repo.parent().unwrap()).unwrap();
    }
}
