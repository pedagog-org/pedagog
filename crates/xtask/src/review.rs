//! `cargo xtask review <PR>`: the kind cluster on a pull request's build, with
//! review accounts and a course, and where to find them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use pedagog_e2e::{API_PORT, Forward, MAILPIT_PORT, Persona, Result, answers, kubectl, ok, root};

use crate::{
    Task, build_hammer, build_image, deploy_key, deploy_stamp, engine, keep_build_cache, kind,
    kind_deploy, load_image, restart, run, shown, wait_os_builds, without_cargo_run_env,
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
    /// It adds a migration: the app database starts over.
    new_migration: bool,
    /// hammer changed: the pull request's own hammer is the one to try.
    hammer: bool,
    /// The examples pointer moved: no image carries them, but the review
    /// fetches them into its worktree.
    examples: bool,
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
                // Served by trunk from the PR's checkout, not the api image.
                "web" => r.web = true,
                "api" | "store" | "telemetry" => r.api = true,
                "jobs" | "k8s" => r.jobs = true,
                "hammer" => r.hammer = true,
                // Not in either image.
                "xtask" | "e2e" | "cli" | "daemon" | "registry" => {}
                _ => (r.api, r.jobs) = (true, true),
            }
        } else if p == "recipes" {
            // The jobs image carries the recipes.
            r.jobs = true;
        } else if p == "examples" {
            r.examples = true;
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
    let listing = ok(Command::new("git")
        .args(["ls-tree", "-r", "HEAD"])
        .current_dir(&dir))?;
    let node = node_images()?;
    // The api's key is its server's and its web UI's: `<server>-<web>`.
    let api_key = format!(
        "{}-{}",
        key(&dir, &inputs(&listing, &API_INPUTS))?,
        key(&dir, &inputs(&listing, &WEB_INPUTS))?
    );
    let api = act(
        &dev(&node, API.repo),
        &api_key,
        tagged(&node, API.repo, &api_key),
        routes.api,
    );
    let jobs_key = key(&dir, &inputs(&listing, &JOBS_INPUTS))?;
    // jobs-init and the daemon come from the same build: what one needs,
    // all get.
    let jobs = [&JOBS, &JOBS_INIT, &DAEMON]
        .map(|i| {
            act(
                &dev(&node, i.repo),
                &jobs_key,
                tagged(&node, i.repo, &jobs_key),
                routes.jobs,
            )
        })
        .into_iter()
        .max()
        .unwrap_or(Act::Build);
    // A review that stopped between loading an image and restarting onto it
    // leaves pods on another image than `:dev`.
    let api_stale = !fresh
        && api == Act::Keep
        && stale(&node, &pods("pedagog-system", "pedagog-api")?, &[&API]);
    let jobs_stale = !fresh
        && jobs == Act::Keep
        && stale(
            &node,
            &pods("pedagog-builds", "pedagog-jobs")?,
            &[&JOBS, &JOBS_INIT, &DAEMON],
        );
    if jobs == Act::Build {
        submodule(&dir)?;
    }
    steps.time("images", || {
        images(&dir, api == Act::Build, jobs == Act::Build)?;
        for (images, act, key) in [
            (&[&API][..], api, &api_key),
            (&[&JOBS, &JOBS_INIT, &DAEMON][..], jobs, &jobs_key),
        ] {
            for i in images {
                match act {
                    Act::Keep => {}
                    Act::Retag if tagged(&node, i.repo, key) => {
                        ctr(&["tag", "--force", &review_tag(i.repo, key), &i.dev()])?
                    }
                    Act::Retag => {}
                    Act::Build => mark(&node, i, key)?,
                }
            }
        }
        Ok(())
    })?;
    if let Some(why) = redeploy(fresh, deploy_stamp().as_deref(), &deploy_key(&dir)?) {
        println!("kind-deploy: {why}");
        steps.time("kind-deploy", || kind_deploy(&dir))?;
    }
    let reset = !fresh && steps.time("database", || database(&dir, routes.new_migration))?;
    // A new cluster's pods start on the images just loaded.
    if let Some(why) = restart_for(fresh, jobs, reset, jobs_stale) {
        println!("restarting jobs: {why}");
        steps.time("restart jobs", || restart("pedagog-builds", "pedagog-jobs"))?;
    }
    if let Some(why) = restart_for(fresh, api, reset, api_stale) {
        println!("restarting the api: {why}");
        steps.time("restart api", || restart("pedagog-system", "pedagog-api"))?;
    }
    let hammer = if routes.hammer {
        Some(steps.time("hammer", || pr_hammer(&dir))?)
    } else {
        None
    };
    let assignment = assignment.map(|a| assignment_path(&dir, a));
    if routes.examples
        || assignment
            .as_ref()
            .is_some_and(|a| a.starts_with(dir.join("examples")))
    {
        steps.time("examples", || crate::examples::fetch(&dir))?;
    }
    let uploaded = steps.time("accounts", || {
        accounts(fresh || reset, assignment.as_deref())
    })?;
    let web_dev = web_dev(&dev(&node, API.repo), api, &api_key, routes.web);
    let restarted = |stale: bool| {
        if stale {
            ", its pod restarted onto it"
        } else {
            ""
        }
    };
    let mut cluster = vec![
        format!(
            "api {}{}",
            said(api, &dev(&node, API.repo), &api_key),
            restarted(api_stale)
        ),
        format!(
            "jobs {}{}",
            said(jobs, &dev(&node, JOBS.repo), &jobs_key),
            restarted(jobs_stale)
        ),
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
            web_dev,
            hammer: hammer.as_deref(),
            assignment: uploaded.as_deref(),
            cluster: &cluster,
            forwards: answers(API_PORT) && answers(MAILPIT_PORT),
            port_3000_taken: web_dev && answers(3000),
        })
    );
    steps.done(started.elapsed());
    Ok(())
}

/// What an image's build reads besides the workspace's manifests and
/// [`BUILD_INPUTS`]: whole crates, and other paths.
struct Inputs {
    crates: &'static [&'static str],
    paths: &'static [&'static str],
}

const API_INPUTS: Inputs = Inputs {
    crates: &["api", "core", "store", "telemetry"],
    paths: &[],
};
/// The web UI's files, which the api image also carries.
const WEB_INPUTS: Inputs = Inputs {
    crates: &["web", "core"],
    paths: &[],
};
const JOBS_INPUTS: Inputs = Inputs {
    crates: &["jobs", "core", "store", "k8s", "telemetry", "daemon", "cli"],
    paths: &["recipes"],
};

/// The lines of `git ls-tree -r HEAD` (mode, type, object, path) that an
/// image's build reads.
fn inputs(listing: &str, i: &Inputs) -> String {
    listing
        .lines()
        .filter(|l| {
            let Some((_, path)) = l.split_once('\t') else {
                return false;
            };
            let manifest = path.starts_with("crates/")
                && path.ends_with("/Cargo.toml")
                && path.matches('/').count() == 2;
            manifest
                || BUILD_INPUTS
                    .iter()
                    .chain(i.paths)
                    .any(|p| path == *p || path.starts_with(&format!("{p}/")))
                || i.crates
                    .iter()
                    .any(|c| path.starts_with(&format!("crates/{c}/")))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A short key for an image's inputs: git's hash of their listing.
pub(crate) fn key(dir: &Path, inputs: &str) -> Result<String> {
    let mut child = Command::new("git")
        .args(["hash-object", "--stdin"])
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(inputs.as_bytes())
        .map_err(|e| e.to_string())?;
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    let hash = String::from_utf8_lossy(&out.stdout);
    Ok(hash.trim().chars().take(12).collect())
}

const NODE: &str = "pedagog-control-plane";

/// The kind node's images, as (name, image id): each tag, and each repo digest
/// (`<repo>@sha256:…`, which pods report as the image they run).
fn node_images() -> Result<Vec<(String, String)>> {
    parse_node_images(&ok(
        Command::new(engine()).args(["exec", NODE, "crictl", "images", "-o", "json"])
    )?)
}

fn parse_node_images(json: &str) -> Result<Vec<(String, String)>> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("crictl: {e}"))?;
    Ok(v["images"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|i| {
            let id = i["id"].as_str().unwrap_or_default().to_owned();
            [&i["repoTags"], &i["repoDigests"]]
                .into_iter()
                .filter_map(|n| n.as_array())
                .flatten()
                .filter_map(move |t| Some((t.as_str()?.to_owned(), id.clone())))
        })
        .collect())
}

/// `ctr images ARGS` on the node.
fn ctr(args: &[&str]) -> Result<()> {
    ok(Command::new(engine())
        .args(["exec", NODE, "ctr", "-n", "k8s.io", "images"])
        .args(args))
    .map(drop)
}

fn review_tag(repo: &str, key: &str) -> String {
    format!("{repo}:review-{key}")
}

/// What the node's `<repo>:dev` is, as far as reviews know.
#[derive(Debug, PartialEq, Eq)]
enum Dev {
    Missing,
    /// Not loaded by a review (`kind-load`, say).
    Untracked,
    /// Loaded by a review: the key of its inputs.
    Built(String),
}

fn dev(node: &[(String, String)], repo: &str) -> Dev {
    let dev = format!("{repo}:dev");
    let Some((_, id)) = node.iter().find(|(t, _)| *t == dev) else {
        return Dev::Missing;
    };
    let prefix = format!("{repo}:review-");
    node.iter()
        .find_map(|(t, i)| (i == id).then(|| t.strip_prefix(&prefix)).flatten())
        .map_or(Dev::Untracked, |k| Dev::Built(k.to_owned()))
}

/// Whether the node has an image tagged with `key`.
fn tagged(node: &[(String, String)], repo: &str, key: &str) -> bool {
    let tag = review_tag(repo, key);
    node.iter().any(|(t, _)| *t == tag)
}

/// What a review does about an image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Act {
    Keep,
    /// The node has it from an earlier review: point `:dev` back at it.
    Retag,
    Build,
}

/// `want` is the key of the image's inputs at the PR's head; `changed`, whether
/// the PR touches them, decides for an image no review loaded.
fn act(dev: &Dev, want: &str, tagged: bool, changed: bool) -> Act {
    match dev {
        Dev::Built(k) if k == want => Act::Keep,
        _ if tagged => Act::Retag,
        // Only the web UI differs: trunk serves the PR's.
        Dev::Built(k) if server(k) == server(want) => Act::Keep,
        Dev::Untracked if !changed => Act::Keep,
        _ => Act::Build,
    }
}

/// The server part of an api key (`<server>-<web>`); a jobs key is all server.
fn server(key: &str) -> &str {
    key.split('-').next().unwrap_or(key)
}

/// Whether the api the review keeps serves a web UI other than the PR's, so
/// the PR's has to come from trunk. `web_changed`: the PR touches the web UI.
fn web_dev(dev: &Dev, act: Act, want: &str, web_changed: bool) -> bool {
    match (act, dev) {
        (Act::Build | Act::Retag, _) | (Act::Keep, Dev::Missing) => false,
        (Act::Keep, Dev::Built(k)) => k != want,
        (Act::Keep, Dev::Untracked) => web_changed,
    }
}

/// What the review did about an image whose inputs' key is `want`.
fn said(act: Act, dev: &Dev, want: &str) -> &'static str {
    match (act, dev) {
        (Act::Build, _) => "built from the PR",
        (Act::Retag, _) => "back on an earlier build of the PR's files",
        (Act::Keep, Dev::Built(k)) if k == want => "kept (already the PR's)",
        (Act::Keep, Dev::Built(_)) => "kept (the PR's but for its web UI)",
        (Act::Keep, _) => "kept (the PR doesn't change it)",
    }
}

/// The (image, image id) of each container in a deployment's pods, but for
/// pods on their way out.
fn pods(namespace: &str, deployment: &str) -> Result<Vec<(String, String)>> {
    let label = format!("app={deployment}");
    parse_pods(&ok(&mut kubectl(&[
        "-n", namespace, "get", "pods", "-l", &label, "-o", "json",
    ]))?)
}

fn parse_pods(json: &str) -> Result<Vec<(String, String)>> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("kubectl: {e}"))?;
    Ok(v["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|p| p["metadata"]["deletionTimestamp"].is_null())
        .flat_map(|p| {
            ["initContainerStatuses", "containerStatuses"]
                .into_iter()
                .filter_map(|s| p["status"][s].as_array())
                .flatten()
                .filter_map(|c| {
                    Some((
                        c["image"].as_str()?.to_owned(),
                        c["imageID"].as_str()?.to_owned(),
                    ))
                })
        })
        .collect())
}

/// Whether a pod in `running` (from [`pods`]) runs one of `images` other than
/// the node's `:dev` of it. A container yet to start has no image id; it
/// starts on `:dev`.
fn stale(node: &[(String, String)], running: &[(String, String)], images: &[&Image]) -> bool {
    running.iter().any(|(image, id)| {
        let Some(i) = images.iter().find(|i| i.dev() == *image) else {
            return false;
        };
        let dev = i.dev();
        let Some((_, dev_id)) = node.iter().find(|(t, _)| *t == dev) else {
            return true;
        };
        !id.is_empty() && id != dev_id && !node.iter().any(|(n, i)| n == id && i == dev_id)
    })
}

/// Why `review` applies the PR's manifests, if it does: `stamp` is the
/// cluster's record of what it was last deployed from, `want` the PR's.
fn redeploy(fresh: bool, stamp: Option<&str>, want: &str) -> Option<&'static str> {
    match stamp {
        _ if fresh => Some("a new cluster"),
        None => Some("the cluster doesn't say which manifests it runs"),
        Some(s) if s != want => Some("the cluster's manifests aren't the PR's"),
        Some(_) => None,
    }
}

/// Why `review` restarts a deployment, if it does. `stale`: its pods run
/// another image than the one the review kept.
fn restart_for(fresh: bool, act: Act, reset: bool, stale: bool) -> Option<&'static str> {
    match act {
        // A new cluster's pods start on the images just loaded.
        _ if fresh => None,
        Act::Build => Some("its image was rebuilt"),
        Act::Retag => Some("its image went back to an earlier build"),
        Act::Keep if reset => Some("the database started over"),
        Act::Keep if stale => Some("its pod runs an image other than the one loaded"),
        Act::Keep => None,
    }
}

/// Tag a just-loaded image with its inputs' key, dropping other reviews' tags
/// for it (the node keeps one review build per image).
fn mark(node: &[(String, String)], image: &Image, key: &str) -> Result<()> {
    let tag = review_tag(image.repo, key);
    ctr(&["tag", "--force", &image.dev(), &tag])?;
    let prefix = format!("{}:review-", image.repo);
    for (old, _) in node
        .iter()
        .filter(|(t, _)| t.starts_with(&prefix) && *t != tag)
    {
        // Gone already is fine.
        let _ = ctr(&["rm", old]);
    }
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
    // Every review builds into one target/: without this, a checkout older
    // than another PR's build would reuse that PR's code.
    crate::seed::touch_sources(&dir)?;
    println!("{} at {}", dir.display(), &head[..head.len().min(12)]);
    Ok(dir)
}

/// Where `--assignment` points: `examples/…` in the pull request's worktree,
/// whose examples are the ones it pins; anything else as given.
fn assignment_path(worktree: &Path, assignment: &str) -> PathBuf {
    if Path::new(assignment).starts_with("examples") {
        worktree.join(assignment)
    } else {
        PathBuf::from(assignment)
    }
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
    /// Deployed as `<repo>:dev`.
    repo: &'static str,
    archive: &'static str,
}

impl Image {
    fn dev(&self) -> String {
        format!("{}:dev", self.repo)
    }
}

const API: Image = Image {
    containerfile: "crates/api/Containerfile",
    target: None,
    repo: "localhost/pedagog/api",
    archive: "api-image.tar",
};
const JOBS: Image = Image {
    containerfile: "crates/jobs/Containerfile",
    target: None,
    repo: "localhost/pedagog/jobs",
    archive: "jobs-image.tar",
};
const JOBS_INIT: Image = Image {
    containerfile: "crates/jobs/Containerfile",
    target: Some("init"),
    repo: "localhost/pedagog/jobs-init",
    archive: "jobs-init-image.tar",
};
const DAEMON: Image = Image {
    containerfile: "crates/jobs/Containerfile",
    target: Some("daemon"),
    repo: "localhost/pedagog/daemon",
    archive: "daemon-image.tar",
};

/// Build the api and jobs images, then load them into the node.
fn images(dir: &Path, api: bool, jobs: bool) -> Result<()> {
    build_images(dir, api, jobs)?;
    load_images(api, jobs)
}

/// Build the api and jobs images side by side (jobs-init and the daemon
/// after jobs: they reuse jobs' build stage) as `<repo>:dev`.
pub(crate) fn build_images(dir: &Path, api: bool, jobs: bool) -> Result<()> {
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
                build_logged(dir, &JOBS_INIT, &logs.join("jobs-init.log"))?;
                build_logged(dir, &DAEMON, &logs.join("daemon.log"))
            })
        });
        [api, jobs]
            .into_iter()
            .flatten()
            .map(|t| t.join().unwrap_or_else(|_| Err("a build panicked".into())))
            .collect::<Result<Vec<()>>>()
    });
    built?;
    Ok(())
}

/// Load the images [`build_images`] built into the node.
pub(crate) fn load_images(api: bool, jobs: bool) -> Result<()> {
    let mut load = Vec::new();
    if jobs {
        load.extend([&JOBS, &JOBS_INIT, &DAEMON]);
    }
    if api {
        load.push(&API);
    }
    for image in load {
        load_image(&image.dev(), image.archive)?;
    }
    Ok(())
}

/// Build `image` with its output in `log`; on failure, the log's end.
fn build_logged(dir: &Path, image: &Image, log: &Path) -> Result<()> {
    let file = std::fs::File::create(log).map_err(|e| e.to_string())?;
    let err = file.try_clone().map_err(|e| e.to_string())?;
    let status = build_image(dir, image.containerfile, image.target, &image.dev())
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
        image.dev(),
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
    println!("deleting session volumes and test-run Jobs the new database doesn't know");
    for args in leftovers() {
        ok(&mut kubectl(&args))?;
    }
    Ok(true)
}

/// What a database started over leaves in kind that no row names: session
/// volumes, final-copy Jobs and test-run Jobs (their pods go with them).
/// Uids keep them from being reused; this keeps kind tidy at once.
fn leftovers() -> [Vec<&'static str>; 2] {
    [
        vec![
            "-n",
            "pedagog-sessions",
            "delete",
            "pvc,jobs",
            "-l",
            "app=pedagog-session",
            "--wait=false",
        ],
        vec![
            "-n",
            "pedagog-grading",
            "delete",
            "jobs",
            "-l",
            "pedagog.io/test-run=true",
            "--wait=false",
        ],
    ]
}

/// The pull request's hammer, built beside other reviews' (its path).
fn pr_hammer(dir: &Path) -> Result<String> {
    shown(
        without_cargo_run_env(&mut Command::new("cargo"))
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
fn accounts(empty: bool, assignment: Option<&Path>) -> Result<Option<String>> {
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
    let path =
        std::fs::canonicalize(assignment).map_err(|e| format!("{}: {e}", assignment.display()))?;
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
        return Err(format!("uploading {} failed", assignment.display()));
    }
    Ok(Some(uploaded_id(&said.1).unwrap_or_else(|| {
        assignment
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
        "- Mail: http://localhost:{MAILPIT_PORT} (sign-in codes are in each message's Subject; on kind, the sign-in page also works without one)"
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
            "- The PR's hammer: `XDG_CONFIG_HOME=target/kind/reviewer HAMMER_RECIPES=recipes {}`",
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
        assert!(r.api && !r.jobs);
        let r = routes(&changed(&["crates/k8s/src/build.rs"]));
        assert!(!r.api && r.jobs);
        let r = routes(&changed(&["crates/core/src/lib.rs"]));
        assert!(r.api && r.jobs);
        let r = routes(&changed(&["recipes"]));
        assert!(!r.api && r.jobs);
        let r = routes(&changed(&["examples"]));
        assert_eq!(
            r,
            Routes {
                examples: true,
                ..Routes::default()
            }
        );
        // Whether to redeploy is the cluster's stamp's call (`redeploy`).
        let r = routes(&changed(&["deploy/base/api/deployment.yaml"]));
        assert_eq!(r, Routes::default());
        let r = routes(&changed(&["crates/hammer/src/main.rs"]));
        assert!(r.hammer && !r.api && !r.jobs);
    }

    #[test]
    fn example_assignments_resolve_in_the_worktree() {
        let wt = Path::new("/r/target/review/pr-1");
        assert_eq!(
            assignment_path(wt, "examples/linked-list-python"),
            wt.join("examples/linked-list-python")
        );
        assert_eq!(
            assignment_path(wt, "/abs/my-assignment"),
            PathBuf::from("/abs/my-assignment")
        );
        // Only the examples submodule, not a folder whose name starts the same.
        assert_eq!(
            assignment_path(wt, "examples-mine/a"),
            PathBuf::from("examples-mine/a")
        );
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
    fn a_database_started_over_takes_only_labelled_session_and_test_run_leftovers() {
        let [sessions, runs] = leftovers();
        assert_eq!(
            sessions[..5],
            ["-n", "pedagog-sessions", "delete", "pvc,jobs", "-l"]
        );
        assert_eq!(
            sessions[5], "app=pedagog-session",
            "not the namespace's other PVCs"
        );
        assert_eq!(runs[..4], ["-n", "pedagog-grading", "delete", "jobs"]);
        assert_eq!(runs[5], "pedagog.io/test-run=true");
        assert!(
            [&sessions, &runs]
                .iter()
                .all(|a| a.contains(&"--wait=false")),
            "a volume's delete waits for its pod, which the controller removes later"
        );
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
    fn image_inputs_are_their_crates_and_the_workspace_files() {
        let listing = [
            "100644 blob a1\tCargo.lock",
            "100644 blob a2\tcrates/api/src/main.rs",
            "100644 blob a3\tcrates/jobs/src/main.rs",
            "100644 blob a4\tcrates/jobs/Cargo.toml",
            "100644 blob a5\tcrates/hammer/src/main.rs",
            "100644 blob a6\tdocs/ARCHITECTURE.md",
            "160000 commit a7\trecipes",
            "100644 blob a8\t.sqlx/query-1.json",
            "100644 blob a9\tcrates/web/src/lib.rs",
            "100644 blob b1\tcrates/jobs/tests/fixtures/Cargo.toml",
            "100644 blob b2\tcrates/daemon/src/main.rs",
        ]
        .join("\n");
        let objects = |i: &Inputs| -> Vec<String> {
            inputs(&listing, i)
                .lines()
                .map(|l| l.split_whitespace().nth(2).unwrap().to_owned())
                .collect()
        };
        assert_eq!(objects(&API_INPUTS), ["a1", "a2", "a4", "a8"]);
        assert_eq!(objects(&WEB_INPUTS), ["a1", "a4", "a8", "a9"]);
        assert_eq!(
            objects(&JOBS_INPUTS),
            ["a1", "a3", "a4", "a7", "a8", "b1", "b2"],
            "the daemon's image comes from jobs' build"
        );
    }

    #[test]
    fn the_node_says_which_build_dev_is() {
        let node = parse_node_images(
            r#"{"images":[
                {"id":"sha256:1","repoTags":["localhost/pedagog/api:dev","localhost/pedagog/api:review-k1"]},
                {"id":"sha256:2","repoTags":["localhost/pedagog/api:review-k0"]},
                {"id":"sha256:3","repoTags":["localhost/pedagog/jobs:dev"]}]}"#,
        )
        .unwrap();
        assert_eq!(dev(&node, "localhost/pedagog/api"), Dev::Built("k1".into()));
        assert_eq!(dev(&node, "localhost/pedagog/jobs"), Dev::Untracked);
        assert_eq!(dev(&node, "localhost/pedagog/jobs-init"), Dev::Missing);
        assert!(tagged(&node, "localhost/pedagog/api", "k0"));
        assert!(!tagged(&node, "localhost/pedagog/api", "k2"));
    }

    #[test]
    fn images_build_only_when_the_node_lacks_them() {
        let built = |k: &str| Dev::Built(k.into());
        assert_eq!(act(&built("k1"), "k1", true, true), Act::Keep);
        assert_eq!(act(&built("k0"), "k1", true, false), Act::Retag);
        // Another review's build: this PR's own files need building.
        assert_eq!(act(&built("k0"), "k1", false, false), Act::Build);
        // kind-load's build: trusted to match the PR's base.
        assert_eq!(act(&Dev::Untracked, "k1", false, false), Act::Keep);
        assert_eq!(act(&Dev::Untracked, "k1", false, true), Act::Build);
        assert_eq!(act(&Dev::Missing, "k1", false, false), Act::Build);
        assert_eq!(act(&Dev::Missing, "k1", true, false), Act::Retag);
    }

    #[test]
    fn a_web_only_difference_keeps_the_api_and_serves_the_web_ui_with_trunk() {
        let deployed = Dev::Built("s1-w0".into());
        assert_eq!(act(&deployed, "s1-w1", false, false), Act::Keep);
        assert!(web_dev(&deployed, Act::Keep, "s1-w1", false));
        assert!(!web_dev(&deployed, Act::Keep, "s1-w0", false));
        assert_eq!(act(&deployed, "s2-w0", false, false), Act::Build);
        assert!(!web_dev(&deployed, Act::Build, "s2-w1", true));
        assert!(web_dev(&Dev::Untracked, Act::Keep, "s1-w1", true));
        assert!(!web_dev(&Dev::Untracked, Act::Keep, "s1-w1", false));
        let r = routes(&changed(&["crates/web/src/pages/login.rs"]));
        assert!(r.web && !r.api && !r.jobs);
    }

    #[test]
    fn the_cluster_redeploys_unless_its_stamp_is_the_prs() {
        assert_eq!(redeploy(false, Some("d1"), "d1"), None);
        assert_eq!(
            redeploy(false, Some("d0"), "d1"),
            Some("the cluster's manifests aren't the PR's")
        );
        assert!(
            redeploy(false, None, "d1").is_some(),
            "deployed before stamps"
        );
        assert!(redeploy(true, Some("d1"), "d1").is_some());
    }

    /// The node after a review loaded api `sha256:new` (pods report
    /// `import@sha256:b`) over `sha256:old` (`import@sha256:a`).
    fn loaded_over() -> Vec<(String, String)> {
        parse_node_images(
            r#"{"images":[
                {"id":"sha256:new","repoTags":["localhost/pedagog/api:dev","localhost/pedagog/api:review-k1"],
                 "repoDigests":["docker.io/library/import-2026-12-21@sha256:b"]},
                {"id":"sha256:old","repoTags":[],
                 "repoDigests":["docker.io/library/import-2026-12-21@sha256:a"]}]}"#,
        )
        .unwrap()
    }

    #[test]
    fn pods_say_which_image_they_run() {
        let running = parse_pods(
            r#"{"items":[
                {"metadata":{},"status":{"containerStatuses":[
                    {"image":"localhost/pedagog/api:dev","imageID":"docker.io/library/import-2026-12-21@sha256:a"}]}},
                {"metadata":{"deletionTimestamp":"2026-12-21T00:00:00Z"},"status":{"containerStatuses":[
                    {"image":"localhost/pedagog/api:dev","imageID":"x"}]}},
                {"metadata":{},"status":{"initContainerStatuses":[
                    {"image":"localhost/pedagog/jobs-init:dev","imageID":""}]}}]}"#,
        )
        .unwrap();
        assert_eq!(
            running,
            [
                (
                    "localhost/pedagog/api:dev".to_owned(),
                    "docker.io/library/import-2026-12-21@sha256:a".to_owned()
                ),
                ("localhost/pedagog/jobs-init:dev".to_owned(), String::new()),
            ],
            "a terminating pod doesn't count"
        );
    }

    #[test]
    fn a_pod_on_another_image_than_dev_is_stale() {
        let node = loaded_over();
        let on = |id: &str| vec![("localhost/pedagog/api:dev".to_owned(), id.to_owned())];
        assert!(stale(
            &node,
            &on("docker.io/library/import-2026-12-21@sha256:a"),
            &[&API]
        ));
        assert!(!stale(
            &node,
            &on("docker.io/library/import-2026-12-21@sha256:b"),
            &[&API]
        ));
        assert!(!stale(&node, &on("sha256:new"), &[&API]), "an image id");
        assert!(
            stale(&node, &on("sha256:gone"), &[&API]),
            "an image the node lost"
        );
        assert!(!stale(&node, &on(""), &[&API]), "not started yet");
        assert!(
            !stale(&node, &on("sha256:old"), &[&JOBS]),
            "not one of these images"
        );
        assert!(!stale(&node, &[], &[&API]), "no pods");
    }

    #[test]
    fn restarts_follow_the_image_the_database_and_the_pods() {
        assert_eq!(restart_for(false, Act::Keep, false, false), None);
        assert_eq!(
            restart_for(false, Act::Keep, false, true),
            Some("its pod runs an image other than the one loaded")
        );
        assert!(restart_for(false, Act::Keep, true, false).is_some());
        assert!(restart_for(false, Act::Build, false, false).is_some());
        assert!(restart_for(false, Act::Retag, false, false).is_some());
        assert_eq!(
            restart_for(true, Act::Build, true, true),
            None,
            "a new cluster"
        );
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
        let hammer = review_target().join("debug/hammer").display().to_string();
        let cluster = ["api: kept".to_owned()];
        let w = Where {
            pr: 7,
            title: "feat: x",
            url: "https://github.com/o/r/pull/7",
            head: "0123456789abcdef",
            dir: &dir,
            web_dev: true,
            hammer: Some(&hammer),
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
        assert!(
            text.contains("HAMMER_RECIPES=recipes target/review/target/debug/hammer`"),
            "{text}"
        );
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
