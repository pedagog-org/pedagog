//! `cargo xtask review <PR>`: the kind cluster on a pull request's build, with
//! review accounts and a course, and where to find them.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use pedagog_e2e::{API_PORT, Forward, MAILPIT_PORT, Persona, Result, answers, kubectl, ok, root};

use crate::{
    Task, build_hammer, build_image, keep_build_cache, kind, kind_deploy, load_image, restart, run,
    shown, wait_os_builds,
};

const COURSE: &str = "review";
const REVIEWER: &str = "reviewer@kind.local";
const STUDENT: &str = "student@kind.local";
const MIGRATIONS: &str = "crates/store/migrations/";

/// A file the pull request changed.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Change {
    path: String,
    added: bool,
}

#[derive(Debug)]
struct Pr {
    head: String,
    title: String,
    url: String,
    changes: Vec<Change>,
}

/// `gh pr view --json headRefOid,files,title,url`. gh lists at most 100 files,
/// so a longer list counts as touching everything.
fn parse_pr(json: &str) -> Result<Pr> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("gh: {e}"))?;
    let head = v["headRefOid"]
        .as_str()
        .ok_or("gh gave no head commit")?
        .to_owned();
    let mut changes: Vec<Change> = v["files"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            Some(Change {
                path: f["path"].as_str()?.to_owned(),
                added: f["changeType"] == "ADDED",
            })
        })
        .collect();
    if changes.len() >= 100 {
        changes.push(Change {
            path: "crates/(more than gh lists)".into(),
            added: false,
        });
    }
    Ok(Pr {
        head,
        title: v["title"].as_str().unwrap_or_default().to_owned(),
        url: v["url"].as_str().unwrap_or_default().to_owned(),
        changes,
    })
}

/// What a pull request's changes call for on the cluster.
#[derive(Debug, Default, PartialEq, Eq)]
struct Routes {
    api: bool,
    jobs: bool,
    /// The web UI changed.
    web: bool,
    /// Its manifests changed: `kind-deploy`.
    deploy: bool,
    /// It adds a migration: the app database starts over.
    new_migration: bool,
    /// hammer changed: the pull request's own hammer is the one to try.
    hammer: bool,
}

/// Files outside `crates/` that every image's build reads.
const BUILD_INPUTS: [&str; 6] = [
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain.toml",
    ".cargo",
    ".sqlx",
    ".containerignore",
];

/// Which images, manifests and data a pull request's changes touch. A crate
/// this doesn't know rebuilds both images.
fn routes(changes: &[Change]) -> Routes {
    let mut r = Routes::default();
    for c in changes {
        let p = c.path.as_str();
        if c.added && p.starts_with(MIGRATIONS) {
            r.new_migration = true;
        }
        if let Some(rest) = p.strip_prefix("crates/") {
            match rest.split('/').next().unwrap_or_default() {
                // The api image serves the web UI's files.
                "web" => (r.web, r.api) = (true, true),
                "api" | "store" | "telemetry" => r.api = true,
                "jobs" | "k8s" => r.jobs = true,
                "hammer" => r.hammer = true,
                // Not in either image.
                "xtask" | "e2e" | "cli" | "daemon" | "registry" => {}
                _ => (r.api, r.jobs) = (true, true),
            }
        } else if p.starts_with("deploy/") {
            r.deploy = true;
        } else if p == "recipes" {
            // The jobs image carries the recipes.
            r.jobs = true;
        } else if BUILD_INPUTS
            .iter()
            .any(|i| p == *i || p.starts_with(&format!("{i}/")))
        {
            (r.api, r.jobs) = (true, true);
        }
    }
    r
}

/// The migration versions (`0027_x.up.sql` → 27) among `files`.
fn versions(files: &[String]) -> Vec<i64> {
    files
        .iter()
        .filter_map(|f| f.split('_').next()?.parse().ok())
        .collect()
}

/// Applied migrations the checkout doesn't have: the api would refuse to start.
fn unknown_migrations(applied: &[i64], files: &[String]) -> Vec<i64> {
    let known = versions(files);
    applied
        .iter()
        .filter(|v| !known.contains(v))
        .copied()
        .collect()
}

/// `cargo xtask review`.
pub(crate) fn review(pr: u32, fresh: bool, assignment: Option<&str>) -> Result<()> {
    let started = Instant::now();
    let mut steps = Steps::default();
    let info = parse_pr(&ok(Command::new("gh").args([
        "pr",
        "view",
        &pr.to_string(),
        "--json",
        "headRefOid,files,title,url",
    ]))?)?;
    let routes = routes(&info.changes);
    let dir = steps.time("worktree", || worktree(pr, &info.head))?;
    if fresh {
        steps.time("kind-up", || run(Task::KindUp))?;
    } else if !ok(&mut kind(&["get", "clusters"]))
        .unwrap_or_default()
        .lines()
        .any(|c| c == "pedagog")
    {
        return Err(format!(
            "there's no kind cluster: `cargo xtask review {pr} --fresh`"
        ));
    }
    let (api, jobs) = (fresh || routes.api, fresh || routes.jobs);
    if jobs {
        submodule(&dir)?;
    }
    steps.time("images", || images(&dir, api, jobs))?;
    if fresh || routes.deploy {
        steps.time("kind-deploy", || kind_deploy(&dir))?;
    }
    let reset = !fresh && steps.time("database", || database(&dir, routes.new_migration))?;
    // A new cluster's pods start on the images just loaded.
    if !fresh && (jobs || reset) {
        steps.time("restart jobs", || restart("pedagog-builds", "pedagog-jobs"))?;
    }
    if !fresh && (api || reset) {
        steps.time("restart api", || restart("pedagog-system", "pedagog-api"))?;
    }
    let hammer = if routes.hammer {
        Some(steps.time("hammer", || pr_hammer(&dir))?)
    } else {
        None
    };
    let uploaded = steps.time("accounts", || accounts(fresh || reset, assignment))?;
    let mut cluster = vec![
        format!("api: {}", if api { "built from the PR" } else { "kept" }),
        format!("jobs: {}", if jobs { "built from the PR" } else { "kept" }),
    ];
    if reset {
        cluster.push("database: reset (the OS images rebuild in the background)".into());
    }
    println!(
        "\n{}",
        where_block(&Where {
            pr,
            title: &info.title,
            url: &info.url,
            head: &info.head,
            dir: &dir,
            web_dev: false,
            hammer: hammer.as_deref(),
            assignment: uploaded.as_deref(),
            cluster: &cluster,
            forwards: answers(API_PORT) && answers(MAILPIT_PORT),
            port_3000_taken: false,
        })
    );
    steps.done(started.elapsed());
    Ok(())
}

/// How long each step took, printed at the end.
#[derive(Default)]
struct Steps(Vec<(&'static str, Duration)>);

impl Steps {
    fn time<T>(&mut self, name: &'static str, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let t = Instant::now();
        let out = f();
        self.0.push((name, t.elapsed()));
        out
    }

    fn done(&self, total: Duration) {
        let each: Vec<String> = self
            .0
            .iter()
            .map(|(n, d)| format!("{n} {:.0}s", d.as_secs_f64()))
            .collect();
        println!("\ntook {:.0}s ({})", total.as_secs_f64(), each.join(", "));
    }
}

/// The pull request's head checked out under `target/review/<PR>`.
fn worktree(pr: u32, head: &str) -> Result<PathBuf> {
    let dir = root().join("target/review").join(pr.to_string());
    let git = |args: &[&str]| {
        let mut cmd = Command::new("git");
        cmd.args(args).current_dir(root());
        ok(&mut cmd)
    };
    git(&["fetch", "-q", "origin", &format!("pull/{pr}/head")])?;
    let at = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&dir)
        .output()
        .ok()
        .filter(|o| o.status.success() && dir.join(".git").exists())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned());
    match at {
        Some(at) if at == head => {}
        Some(_) => {
            git(&[
                "-C",
                &dir.display().to_string(),
                "checkout",
                "-q",
                "--force",
                "--detach",
                head,
            ])?;
        }
        None => {
            // Left behind by `cargo clean`.
            let _ = std::fs::remove_dir_all(&dir);
            git(&["worktree", "prune"])?;
            git(&[
                "worktree",
                "add",
                "-q",
                "--detach",
                &dir.display().to_string(),
                head,
            ])?;
        }
    }
    println!("{} at {}", dir.display(), &head[..head.len().min(12)]);
    Ok(dir)
}

/// The recipes, which the jobs image carries.
fn submodule(dir: &Path) -> Result<()> {
    ok(Command::new("git")
        .args(["submodule", "update", "--init", "-q", "recipes"])
        .current_dir(dir))
    .map(drop)
}

/// An image a review can build: its Containerfile, target and tag.
struct Image {
    containerfile: &'static str,
    target: Option<&'static str>,
    tag: &'static str,
    archive: &'static str,
}

const API: Image = Image {
    containerfile: "crates/api/Containerfile",
    target: None,
    tag: "localhost/pedagog/api:dev",
    archive: "api-image.tar",
};
const JOBS: Image = Image {
    containerfile: "crates/jobs/Containerfile",
    target: None,
    tag: "localhost/pedagog/jobs:dev",
    archive: "jobs-image.tar",
};
const JOBS_INIT: Image = Image {
    containerfile: "crates/jobs/Containerfile",
    target: Some("init"),
    tag: "localhost/pedagog/jobs-init:dev",
    archive: "jobs-init-image.tar",
};

/// Build the api and jobs images side by side (jobs-init after jobs: it
/// reuses jobs' build stage), then load them into the node.
fn images(dir: &Path, api: bool, jobs: bool) -> Result<()> {
    if !api && !jobs {
        return Ok(());
    }
    keep_build_cache();
    let logs = root().join("target/review/logs");
    std::fs::create_dir_all(&logs).map_err(|e| e.to_string())?;
    println!(
        "building{}{} (logs in {})",
        if api { " api" } else { "" },
        if jobs { " jobs" } else { "" },
        logs.strip_prefix(root()).unwrap_or(&logs).display()
    );
    let built = std::thread::scope(|s| {
        let api = api.then(|| s.spawn(|| build_logged(dir, &API, &logs.join("api.log"))));
        let jobs = jobs.then(|| {
            s.spawn(|| {
                build_logged(dir, &JOBS, &logs.join("jobs.log"))?;
                build_logged(dir, &JOBS_INIT, &logs.join("jobs-init.log"))
            })
        });
        [api, jobs]
            .into_iter()
            .flatten()
            .map(|t| t.join().unwrap_or_else(|_| Err("a build panicked".into())))
            .collect::<Result<Vec<()>>>()
    });
    built?;
    let mut load = Vec::new();
    if jobs {
        load.extend([&JOBS, &JOBS_INIT]);
    }
    if api {
        load.push(&API);
    }
    for image in load {
        load_image(image.tag, image.archive)?;
    }
    Ok(())
}

/// Build `image` with its output in `log`; on failure, the log's end.
fn build_logged(dir: &Path, image: &Image, log: &Path) -> Result<()> {
    let file = std::fs::File::create(log).map_err(|e| e.to_string())?;
    let err = file.try_clone().map_err(|e| e.to_string())?;
    let status = build_image(dir, image.containerfile, image.target, image.tag)
        .stdout(file)
        .stderr(err)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() {
        return Ok(());
    }
    let text = std::fs::read_to_string(log).unwrap_or_default();
    let tail: Vec<&str> = text.lines().rev().take(30).collect();
    let tail: Vec<&str> = tail.into_iter().rev().collect();
    Err(format!(
        "building {} failed ({status}); the end of {}:\n{}",
        image.tag,
        log.display(),
        tail.join("\n")
    ))
}

/// Start the app database over if the pull request adds a migration, or if it
/// has migrations this checkout lacks (an earlier review's). Whether it did.
fn database(dir: &Path, new_migration: bool) -> Result<bool> {
    let applied: Vec<i64> = pedagog_e2e::sql("SELECT version FROM _sqlx_migrations")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .collect();
    let files: Vec<String> = std::fs::read_dir(dir.join(MIGRATIONS))
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .collect();
    let unknown = unknown_migrations(&applied, &files);
    if !new_migration && unknown.is_empty() {
        return Ok(false);
    }
    if !unknown.is_empty() {
        println!("the database has migrations this PR lacks ({unknown:?}): starting it over");
    } else {
        println!("the PR adds a migration: starting the database over");
    }
    ok(&mut kubectl(&[
        "-n",
        "pedagog-data",
        "exec",
        "deploy/postgres",
        "--",
        "psql",
        "-U",
        "pedagog",
        "-d",
        "postgres",
        "-q",
        "-c",
        "DROP DATABASE IF EXISTS pedagog WITH (FORCE)",
        "-c",
        "CREATE DATABASE pedagog",
    ]))?;
    Ok(true)
}

/// The pull request's hammer, built beside other reviews' (its path).
fn pr_hammer(dir: &Path) -> Result<String> {
    shown(
        Command::new("cargo")
            .args(["build", "-q", "-p", "hammer"])
            .env("CARGO_TARGET_DIR", review_target())
            .current_dir(dir),
    )?;
    Ok(review_target().join("debug/hammer").display().to_string())
}

/// Where review checkouts build (shared, so the next review starts warm).
fn review_target() -> PathBuf {
    root().join("target/review/target")
}

/// The reviewer (an admin, teaching the review course) and a student in it,
/// both logged in. `empty` says the database is new, so OS images are still
/// building. Uploads `assignment`; its id.
fn accounts(empty: bool, assignment: Option<&str>) -> Result<Option<String>> {
    build_hammer()?;
    let _forwards = Forward::api_and_mail()?;
    ok(&mut kubectl(&[
        "-n",
        "pedagog-system",
        "exec",
        "deploy/pedagog-api",
        "--",
        "/usr/local/bin/pedagog-api",
        "add-admin",
        REVIEWER,
    ]))?;
    let reviewer = Persona::new("reviewer", REVIEWER);
    reviewer.session()?;
    let say = |args: &[&str]| -> Result<String> {
        let (done, text) = reviewer.says(args)?;
        if done {
            Ok(text)
        } else {
            Err(format!("hammer {}: {text}", args.join(" ")))
        }
    };
    if !reviewer.says(&["courses", "show", "-c", COURSE])?.0 {
        say(&["courses", "create", COURSE, "Review"])?;
    }
    say(&["members", "add", STUDENT, "-c", COURSE])?;
    Persona::new("student", STUDENT).session()?;
    let Some(assignment) = assignment else {
        return Ok(None);
    };
    if empty {
        println!("waiting for the OS images before uploading");
        wait_os_builds()?;
    }
    let path = std::fs::canonicalize(assignment).map_err(|e| format!("{assignment}: {e}"))?;
    let path = path.display().to_string();
    let upload = ["upload", &path, "-c", COURSE, "--wait"];
    // Just after jobs restarts, the api can briefly reach no replica.
    let mut said = reviewer.says(&upload)?;
    for _ in 0..12 {
        if !said.1.contains("the build service is") {
            break;
        }
        std::thread::sleep(Duration::from_secs(5));
        said = reviewer.says(&upload)?;
    }
    println!("{}", said.1.trim_end());
    if !said.0 {
        return Err(format!("uploading {assignment} failed"));
    }
    Ok(Some(uploaded_id(&said.1).unwrap_or_else(|| {
        Path::new(assignment)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    })))
}

/// The assignment id in hammer's "uploaded <course>/<id> (…)".
fn uploaded_id(said: &str) -> Option<String> {
    said.lines()
        .find_map(|l| l.strip_prefix("uploaded "))
        .and_then(|l| l.split_whitespace().next()?.split_once('/'))
        .map(|(_, id)| id.to_owned())
}

struct Where<'a> {
    pr: u32,
    title: &'a str,
    url: &'a str,
    head: &'a str,
    dir: &'a Path,
    /// The PR's web UI isn't in the api image: serve it with trunk.
    web_dev: bool,
    hammer: Option<&'a str>,
    assignment: Option<&'a str>,
    cluster: &'a [String],
    /// `cargo xtask kind-api` (or another forward) is up.
    forwards: bool,
    port_3000_taken: bool,
}

/// The block a review presents under "Where".
fn where_block(w: &Where) -> String {
    let short = &w.head[..w.head.len().min(7)];
    let dir = w
        .dir
        .strip_prefix(root())
        .unwrap_or(w.dir)
        .display()
        .to_string();
    let web = if w.web_dev {
        format!("http://localhost:3000/courses/{COURSE}")
    } else {
        format!("http://localhost:{API_PORT}/courses/{COURSE}")
    };
    let mut out = vec![
        format!("Where (PR #{} at {short}: {})", w.pr, w.title),
        format!("- PR: {}", w.url),
        format!("- Web: {web}"),
    ];
    if w.web_dev {
        out.push(format!(
            "  - The PR's web UI isn't the deployed one: serve it with `cd {dir}/crates/web && CARGO_TARGET_DIR={} trunk serve`",
            review_target().strip_prefix(root()).unwrap_or(&review_target()).display()
        ));
        if w.port_3000_taken {
            out.push("  - Something already serves :3000 (another web-dev?): stop it first".into());
        }
    }
    out.push(format!(
        "- Mail: http://localhost:{MAILPIT_PORT} (login codes are in the Subject; kind's login page also signs in without one)"
    ));
    if !w.forwards {
        out.push(format!(
            "  - Not reachable now: run `cargo xtask kind-api` (keeps :{API_PORT} and :{MAILPIT_PORT} open)"
        ));
    }
    out.push(format!(
        "- Accounts: {REVIEWER} (admin, instructor of {COURSE}; hammer: `cargo xtask kind-as reviewer …`), {STUDENT} (student; `cargo xtask kind-as student …`)"
    ));
    out.push(format!("- Course: {COURSE}"));
    if let Some(a) = w.assignment {
        out.push(format!(
            "- Assignment: {a} (uploaded): {}/assignments/{a}",
            web
        ));
    }
    if let Some(h) = w.hammer {
        out.push(format!(
            "- The PR's hammer: `XDG_CONFIG_HOME=target/kind/reviewer {}`",
            Path::new(h)
                .strip_prefix(root())
                .unwrap_or(Path::new(h))
                .display()
        ));
    }
    out.push(format!("- Checkout: {dir}"));
    out.push(format!("- Cluster: {}", w.cluster.join("; ")));
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(paths: &[&str]) -> Vec<Change> {
        paths
            .iter()
            .map(|p| Change {
                path: p.to_string(),
                added: false,
            })
            .collect()
    }

    #[test]
    fn changes_route_to_the_images_they_build_into() {
        let r = routes(&changed(&["crates/api/src/main.rs"]));
        assert!(r.api && !r.jobs && !r.deploy);
        let r = routes(&changed(&["crates/k8s/src/build.rs"]));
        assert!(!r.api && r.jobs);
        let r = routes(&changed(&["crates/core/src/lib.rs"]));
        assert!(r.api && r.jobs);
        let r = routes(&changed(&["recipes"]));
        assert!(!r.api && r.jobs);
        let r = routes(&changed(&["deploy/base/api/deployment.yaml"]));
        assert_eq!(
            r,
            Routes {
                deploy: true,
                ..Routes::default()
            }
        );
        let r = routes(&changed(&["crates/hammer/src/main.rs"]));
        assert!(r.hammer && !r.api && !r.jobs);
    }

    #[test]
    fn unknown_crates_and_build_files_rebuild_both() {
        for p in [
            "crates/newthing/src/lib.rs",
            "Cargo.lock",
            ".sqlx/query-1.json",
        ] {
            let r = routes(&changed(&[p]));
            assert!(r.api && r.jobs, "{p}");
        }
        let r = routes(&changed(&[
            "docs/ARCHITECTURE.md",
            "crates/registry/src/lib.rs",
        ]));
        assert_eq!(r, Routes::default());
    }

    #[test]
    fn only_an_added_migration_starts_the_database_over() {
        let mut c = changed(&["crates/store/migrations/0028_x.up.sql"]);
        assert!(!routes(&c).new_migration);
        c[0].added = true;
        assert!(routes(&c).new_migration);
        let files = ["0026_a.up.sql", "0026_a.down.sql", "0027_b.up.sql"].map(String::from);
        assert_eq!(unknown_migrations(&[26, 27], &files), Vec::<i64>::new());
        assert_eq!(unknown_migrations(&[26, 27, 28], &files), [28]);
    }

    #[test]
    fn gh_says_the_head_and_files() {
        let pr = parse_pr(
            r#"{"headRefOid":"abc","title":"t","url":"u","files":[
                {"path":"crates/store/migrations/0028_x.up.sql","changeType":"ADDED"},
                {"path":"README.md","changeType":"MODIFIED"}]}"#,
        )
        .unwrap();
        assert_eq!(pr.head, "abc");
        assert_eq!(
            pr.changes,
            [
                Change {
                    path: "crates/store/migrations/0028_x.up.sql".into(),
                    added: true
                },
                Change {
                    path: "README.md".into(),
                    added: false
                }
            ]
        );
        let many: Vec<String> = (0..100)
            .map(|i| format!(r#"{{"path":"docs/{i}.md","changeType":"MODIFIED"}}"#))
            .collect();
        let pr = parse_pr(&format!(
            r#"{{"headRefOid":"abc","files":[{}]}}"#,
            many.join(",")
        ))
        .unwrap();
        let r = routes(&pr.changes);
        assert!(r.api && r.jobs, "a truncated list rebuilds both");
    }

    #[test]
    fn uploads_name_their_assignment() {
        let said = "uploaded review/linked-list (tree 0123456789ab, 10 bytes) as upload 3\nbuild 4 dispatched";
        assert_eq!(uploaded_id(said).as_deref(), Some("linked-list"));
        assert_eq!(uploaded_id("nothing"), None);
    }

    #[test]
    fn the_where_block_says_how_to_reach_everything() {
        let dir = root().join("target/review/7");
        let cluster = ["api: kept".to_owned()];
        let w = Where {
            pr: 7,
            title: "feat: x",
            url: "https://github.com/o/r/pull/7",
            head: "0123456789abcdef",
            dir: &dir,
            web_dev: true,
            hammer: None,
            assignment: Some("linked-list"),
            cluster: &cluster,
            forwards: false,
            port_3000_taken: true,
        };
        let text = where_block(&w);
        assert!(
            text.starts_with("Where (PR #7 at 0123456: feat: x)"),
            "{text}"
        );
        assert!(
            text.contains("- Web: http://localhost:3000/courses/review"),
            "{text}"
        );
        assert!(text.contains("cd target/review/7/crates/web"), "{text}");
        assert!(text.contains("stop it first"), "{text}");
        assert!(text.contains("cargo xtask kind-api"), "{text}");
        assert!(
            text.contains("http://localhost:3000/courses/review/assignments/linked-list"),
            "{text}"
        );
        let text = where_block(&Where {
            web_dev: false,
            forwards: true,
            ..w
        });
        assert!(
            text.contains("- Web: http://localhost:18082/courses/review"),
            "{text}"
        );
        assert!(!text.contains("kind-api"), "{text}");
    }
}
