//! `cargo xtask seed-target`: start a worktree's `target/` as an APFS clone of
//! a warm build of origin/main, so its first build compiles only our crates
//! (docs/plans/2026-12-20-worktree-build-cache.md).
//!
//! The seed lives in the main checkout: `target/seed/src` (a detached worktree
//! at origin/main) and `target/seed/target` (its build). Agents run
//! `cargo xtask seed-target` in their worktree before their first build.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

use pedagog_e2e::{Result, ok};

use crate::{shown, without_cargo_run_env};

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
    /// One [`Use`] per line.
    fn uses(&self) -> PathBuf {
        self.dir.join("uses.log")
    }
    /// The commit `target` was built at, written by a refresh.
    fn commit(&self) -> PathBuf {
        self.dir.join("commit")
    }
}

pub(crate) fn seed_target(
    into: Option<&Path>,
    force: bool,
    refresh: bool,
    stats: bool,
) -> Result<()> {
    let here = match into {
        Some(dir) => dir.to_path_buf(),
        None => std::env::current_dir().map_err(|e| e.to_string())?,
    };
    let main = main_checkout_of(&here)?;
    if stats {
        print_stats(&main)
    } else if refresh {
        refresh_seed(&main)
    } else {
        seed_into(&here, &main, force)
    }
}

/// The main checkout `dir` belongs to (it may be a linked worktree).
pub(crate) fn main_checkout_of(dir: &Path) -> Result<PathBuf> {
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
    // `cargo xtask seed-target` in a fresh worktree: target/ is only xtask.
    let force = force || ran_from(&target, &std::env::current_exe().unwrap_or_default());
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
    let (at, started) = (SystemTime::now(), Instant::now());
    clone_tree(&seed.target(), &target, Some(CLONE_BUDGET))?;
    let clone = started.elapsed();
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
        clone.as_secs_f64()
    );
    let used = Use {
        at,
        worktree: into,
        commit: seed_commit(&seed),
        clone,
    };
    if let Err(e) = append_use(&seed, &used) {
        eprintln!("warning: seed: couldn't log this use: {e}");
    }
    Ok(())
}

/// One seeding, as a line of `uses.log`.
#[derive(Debug, PartialEq, Eq)]
struct Use {
    /// When the clone started.
    at: SystemTime,
    worktree: PathBuf,
    commit: String,
    clone: Duration,
}

impl Use {
    fn line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{:.1}s\n",
            rfc3339(self.at),
            self.worktree.display(),
            self.commit,
            self.clone.as_secs_f64()
        )
    }

    fn parse(line: &str) -> Option<Self> {
        let mut fields = line.split('\t');
        let at = parse_rfc3339(fields.next()?)?;
        let worktree = PathBuf::from(fields.next()?);
        let commit = fields.next()?.to_owned();
        let clone = fields.next()?.strip_suffix('s')?.parse().ok()?;
        Some(Self {
            at,
            worktree,
            commit,
            clone: Duration::try_from_secs_f64(clone).ok()?,
        })
    }
}

/// Seeds built before `commit` was written: the seed worktree's HEAD, which a
/// running refresh may already have moved on.
fn seed_commit(seed: &Seed) -> String {
    fs::read_to_string(seed.commit())
        .map(|c| c.trim().to_owned())
        .or_else(|_| git_out(&seed.src(), &["rev-parse", "--short=12", "HEAD"]))
        .unwrap_or_else(|_| "unknown".into())
}

/// A single short `O_APPEND` write, so concurrent seedings don't interleave.
fn append_use(seed: &Seed, used: &Use) -> Result<()> {
    use std::io::Write;
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(seed.uses())
        .and_then(|mut f| f.write_all(used.line().as_bytes()))
        .map_err(|e| format!("{}: {e}", seed.uses().display()))
}

/// `2026-12-20T09:05:00Z`, in UTC to the second.
fn rfc3339(t: SystemTime) -> String {
    let secs = t
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let s = secs % 86_400;
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        s / 3600,
        s / 60 % 60,
        s % 60
    )
}

/// What [`rfc3339`] writes.
fn parse_rfc3339(s: &str) -> Option<SystemTime> {
    let b = s.as_bytes();
    let shape = b.len() == 20
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[13] == b':'
        && b[16] == b':'
        && b[19] == b'Z';
    if !shape {
        return None;
    }
    let num = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let days = days_from_civil(num(0..4)?, num(5..7)?, num(8..10)?);
    let secs = days * 86_400 + num(11..13)? * 3600 + num(14..16)? * 60 + num(17..19)?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_secs(u64::try_from(secs).ok()?))
}

// Howard Hinnant's civil-calendar algorithms (proleptic Gregorian).
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `seed-target --stats`: checkouts per seed commit, and what each seeded
/// worktree has written since its clone.
fn print_stats(main: &Path) -> Result<()> {
    let seed = Seed::new(main);
    let log = match fs::read_to_string(seed.uses()) {
        Ok(log) => log,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            println!("no seeded checkouts yet ({})", seed.uses().display());
            return Ok(());
        }
        Err(e) => return Err(format!("{}: {e}", seed.uses().display())),
    };
    let uses: Vec<Use> = log.lines().filter_map(Use::parse).collect();
    println!("checkouts per seed commit ({}):", seed.uses().display());
    for (commit, n) in per_commit(&uses) {
        println!("  {commit}  {n}");
    }
    println!("written in each worktree's target/ since its clone:");
    for used in latest_per_worktree(&uses) {
        let target = used.worktree.join("target");
        let written = match written_since(&target, used.at) {
            Ok(bytes) => human(bytes),
            Err(e) if e.kind() == ErrorKind::NotFound => "(gone)".into(),
            Err(e) => format!("({e})"),
        };
        println!(
            "  {written:>9}  {}  (seeded {}, {})",
            used.worktree.display(),
            rfc3339(used.at),
            used.commit
        );
    }
    println!(
        "(files modified after the clone, by mtime, hard links once: an upper bound on private \
         blocks, as a file changed in place counts whole. Not `du`, which counts the clone's \
         shared blocks in every worktree. A refresh deletes the old seed, after which the blocks \
         a worktree shared with it are its alone, uncounted here.)"
    );
    Ok(())
}

/// Checkouts per seed commit, in the order the commits were first seeded.
fn per_commit(uses: &[Use]) -> Vec<(&str, usize)> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for used in uses {
        match counts.iter_mut().find(|(c, _)| *c == used.commit) {
            Some((_, n)) => *n += 1,
            None => counts.push((&used.commit, 1)),
        }
    }
    counts
}

/// Each worktree's last seeding (`--force` replaces its target/).
fn latest_per_worktree(uses: &[Use]) -> Vec<&Use> {
    let mut latest: Vec<&Use> = Vec::new();
    for used in uses {
        latest.retain(|u| u.worktree != used.worktree);
        latest.push(used);
    }
    latest
}

/// Bytes allocated to files under `dir` modified at or after `since`. A clone
/// keeps the seed's mtimes, so those are the files written after it.
fn written_since(dir: &Path, since: SystemTime) -> std::io::Result<u64> {
    use std::collections::HashSet;
    use std::os::unix::fs::MetadataExt;
    let (mut total, mut seen, mut dirs) = (0, HashSet::new(), vec![dir.to_path_buf()]);
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.is_dir() {
                dirs.push(entry.path());
            } else if meta.is_file()
                && meta.modified()? >= since
                && seen.insert((meta.dev(), meta.ino()))
            {
                total += meta.blocks() * 512;
            }
        }
    }
    Ok(total)
}

fn human(bytes: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut n = bytes as f64;
    let mut unit = 0;
    while n >= 1000.0 && unit + 1 < units.len() {
        n /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{n:.1} {}", units[unit])
    }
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

/// Whether `exe` (this xtask) was built into `target`, which seeding then
/// replaces: running files stay readable after their removal.
fn ran_from(target: &Path, exe: &Path) -> bool {
    match (target.canonicalize(), exe.canonicalize()) {
        (Ok(target), Ok(exe)) => exe.starts_with(target),
        _ => false,
    }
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
        shown(
            without_cargo_run_env(&mut Command::new("cargo"))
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
    let head = git_out(&seed.src(), &["rev-parse", "--short=12", "HEAD"])?;
    let _ = fs::remove_dir_all(seed.old());
    if seed.target().exists() {
        fs::rename(seed.target(), seed.old()).map_err(|e| e.to_string())?;
    }
    fs::rename(seed.next(), seed.target()).map_err(|e| e.to_string())?;
    fs::write(seed.stamp(), stamp).map_err(|e| e.to_string())?;
    fs::write(seed.commit(), &head).map_err(|e| e.to_string())?;
    let _ = fs::remove_dir_all(seed.old());
    println!(
        "seed: {} built at origin/main ({head}) in {:.0}s",
        seed.target().display(),
        started.elapsed().as_secs_f64()
    );
    Ok(())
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
    fn cargo_xtask_in_a_fresh_worktree_replaces_its_own_build() {
        let dir = scratch("ran-from");
        fs::create_dir_all(dir.join("target/debug")).unwrap();
        fs::write(dir.join("target/debug/xtask"), "").unwrap();
        fs::write(dir.join("xtask"), "").unwrap();
        assert!(ran_from(
            &dir.join("target"),
            &dir.join("target/debug/xtask")
        ));
        assert!(!ran_from(&dir.join("target"), &dir.join("xtask")));
        assert!(!ran_from(&dir.join("missing"), &dir.join("xtask")));
        fs::remove_dir_all(&dir).unwrap();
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

    /// A one-crate workspace laid out like ours (`crates/probe`), in git's
    /// index so [`touch_sources`] finds it.
    fn probe_project(dir: &Path, says: &str) {
        fs::create_dir_all(dir.join("crates/probe/src")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/probe\"]\nresolver = \"2\"\n",
        )
        .unwrap();
        fs::write(
            dir.join("crates/probe/Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        say(dir, says);
        ok(Command::new("git").args(["init", "-q"]).current_dir(dir)).unwrap();
        ok(Command::new("git").args(["add", "."]).current_dir(dir)).unwrap();
    }

    fn say(dir: &Path, says: &str) {
        let main = format!("fn main() {{ println!(\"{says}\"); }}\n");
        fs::write(dir.join("crates/probe/src/main.rs"), main).unwrap();
    }

    /// `cargo run` in `dir` with `target`: what the probe prints.
    fn probe_says(dir: &Path, target: &Path) -> String {
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let out = ok(without_cargo_run_env(&mut Command::new(cargo))
            .args(["run", "-q", "--offline", "-p", "probe"])
            .env("CARGO_TARGET_DIR", target)
            .current_dir(dir))
        .unwrap();
        out.trim().to_owned()
    }

    /// Seeding's copy: an APFS clone on macOS, elsewhere a copy that also
    /// keeps mtimes.
    fn copy_like_seeding(from: &Path, to: &Path) {
        if cfg!(target_os = "macos") {
            clone_tree(from, to, None).unwrap();
        } else {
            ok(Command::new("cp").arg("-R").arg("-p").arg(from).arg(to)).unwrap();
        }
    }

    /// #191, end to end: a seeded worktree whose changed source is older than
    /// the seed's build runs the seed's code, unless its sources are touched.
    #[test]
    fn touching_sources_rebuilds_a_backdated_change_that_cargo_would_skip() {
        let dir = scratch("probe");
        let (seed, worktree) = (dir.join("seed"), dir.join("worktree"));
        probe_project(&seed, "seed");
        assert_eq!(probe_says(&seed, &seed.join("target")), "seed");

        probe_project(&worktree, "seed");
        copy_like_seeding(&seed.join("target"), &worktree.join("target"));
        say(&worktree, "worktree");
        let y2k = SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800);
        let main = File::open(worktree.join("crates/probe/src/main.rs")).unwrap();
        main.set_modified(y2k).unwrap();

        // The control: cargo trusts the mtime and reuses the seed's build.
        let target = worktree.join("target");
        assert_eq!(probe_says(&worktree, &target), "seed");
        touch_sources(&worktree).unwrap();
        assert_eq!(probe_says(&worktree, &target), "worktree");
        fs::remove_dir_all(&dir).unwrap();
    }

    fn used(at: u64, worktree: &str, commit: &str) -> Use {
        Use {
            at: SystemTime::UNIX_EPOCH + Duration::from_secs(at),
            worktree: worktree.into(),
            commit: commit.into(),
            clone: Duration::from_millis(13_100),
        }
    }

    #[test]
    fn timestamps_are_rfc3339_in_utc_and_read_back() {
        let at = |s| SystemTime::UNIX_EPOCH + Duration::from_secs(s);
        assert_eq!(rfc3339(at(0)), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(at(951_782_400)), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(at(1_797_800_645)), "2026-12-20T21:04:05Z");
        for secs in [0, 951_782_400, 1_797_800_645, 4_102_444_799] {
            assert_eq!(parse_rfc3339(&rfc3339(at(secs))), Some(at(secs)));
        }
        assert_eq!(parse_rfc3339("2026-12-20 21:04:05Z"), None);
        assert_eq!(parse_rfc3339("2026-12-20T21:04:05+01:00"), None);
    }

    #[test]
    fn a_use_is_one_line_that_reads_back() {
        let u = used(
            1_797_800_645,
            "/code/pedagog/.claude/worktrees/a 1",
            "84ce703aaaaa",
        );
        assert_eq!(
            u.line(),
            "2026-12-20T21:04:05Z\t/code/pedagog/.claude/worktrees/a 1\t84ce703aaaaa\t13.1s\n"
        );
        assert_eq!(Use::parse(u.line().trim_end()), Some(u));
        assert_eq!(Use::parse("garbage"), None);
    }

    #[test]
    fn uses_append_to_the_seeds_log() {
        let dir = scratch("uses");
        let seed = Seed { dir: dir.clone() };
        append_use(&seed, &used(1, "/a", "c1")).unwrap();
        append_use(&seed, &used(2, "/b", "c1")).unwrap();
        let log = fs::read_to_string(seed.uses()).unwrap();
        let uses: Vec<Use> = log.lines().filter_map(Use::parse).collect();
        assert_eq!(uses, [used(1, "/a", "c1"), used(2, "/b", "c1")]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn stats_count_checkouts_per_commit_and_each_worktrees_last_seeding() {
        let uses = [
            used(1, "/a", "c1"),
            used(2, "/b", "c1"),
            used(3, "/a", "c2"),
            used(4, "/c", "c1"),
        ];
        assert_eq!(per_commit(&uses), [("c1", 3), ("c2", 1)]);
        let latest: Vec<_> = latest_per_worktree(&uses)
            .iter()
            .map(|u| (u.worktree.to_str().unwrap(), u.commit.as_str()))
            .collect();
        assert_eq!(latest, [("/b", "c1"), ("/a", "c2"), ("/c", "c1")]);
    }

    #[test]
    fn written_bytes_skip_cloned_files_and_count_hard_links_once() {
        let dir = scratch("written");
        fs::create_dir_all(dir.join("debug/deps")).unwrap();
        let cloned = dir.join("debug/deps/libdep.rlib");
        fs::write(&cloned, vec![0; 100_000]).unwrap();
        let y2k = SystemTime::UNIX_EPOCH + Duration::from_secs(946_684_800);
        File::open(&cloned).unwrap().set_modified(y2k).unwrap();
        let clone_at = SystemTime::now() - Duration::from_secs(1);
        assert_eq!(written_since(&dir, clone_at).unwrap(), 0);

        let built = dir.join("debug/deps/probe-1");
        fs::write(&built, vec![1; 50_000]).unwrap();
        fs::hard_link(&built, dir.join("debug/probe")).unwrap();
        let written = written_since(&dir, clone_at).unwrap();
        // Allocated blocks: at least the bytes, at most a block more.
        assert!((50_000..50_000 + 16_384).contains(&written), "{written}");
        assert!(written_since(&dir.join("missing"), clone_at).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sizes_are_human() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(999), "999 B");
        assert_eq!(human(1_500), "1.5 KB");
        assert_eq!(human(2_345_000_000), "2.3 GB");
    }

    #[test]
    fn a_failed_clone_leaves_nothing() {
        let dir = scratch("clone");
        let to = dir.join("target");
        assert!(clone_tree(&dir.join("missing"), &to, Some(CLONE_BUDGET)).is_err());
        assert!(!to.exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
