//! Backups and restores on a cluster (docs/SETUP.md, Backups and Restoring):
//! Jobs made from the `postgres-backup` and `postgres-restore` CronJobs
//! (deploy/base/backup), followed with kubectl in a given context.

use std::io::{BufRead, IsTerminal, Write};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pedagog_e2e::{CONTEXT, Result, kubectl_in, ok};

use crate::upgrade::{SERVICES, start, stop};

pub(crate) const NAMESPACE: &str = "pedagog-data";
const BACKUP_CRONJOB: &str = "postgres-backup";
const RESTORE_CRONJOB: &str = "postgres-restore";
const RESTORE_SETTINGS: &str = "postgres-restore";
/// Backups and restores take minutes; the Jobs' own deadline is two hours.
const JOB_TIMEOUT: Duration = Duration::from_secs(2 * 3600);

/// What kind of backup a Job makes, by its name's prefix (backup.sh).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Upgrade,
    /// Only the object copy, while the old version still serves.
    Objects,
    Manual,
    /// Taken by a restore before it changes anything (a manual backup).
    BeforeRestore,
}

impl Kind {
    fn prefix(self) -> &'static str {
        match self {
            Kind::Upgrade => "upgrade",
            Kind::Objects => "objects",
            Kind::Manual => "manual",
            Kind::BeforeRestore => "before-restore",
        }
    }
}

/// A Job's name: its prefix and the time, unique per second.
fn job_name(prefix: &str, now: SystemTime) -> String {
    let secs = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    format!("{prefix}-{secs}")
}

/// Whether the backup CronJob is deployed in `context`.
pub(crate) fn installed(context: &str) -> bool {
    kubectl_in(
        context,
        &["-n", NAMESPACE, "get", "cronjob", BACKUP_CRONJOB],
    )
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .status()
    .is_ok_and(|s| s.success())
}

/// Take a backup now and wait for it; its name (`manual/<time>`), or
/// `objects` for an object copy alone.
pub(crate) fn backup(context: &str, kind: Kind) -> Result<String> {
    let job = job_name(kind.prefix(), SystemTime::now());
    println!("backing up ({job})");
    let from = format!("--from=cronjob/{BACKUP_CRONJOB}");
    ok(&mut kubectl_in(
        context,
        &["-n", NAMESPACE, "create", "job", &from, &job],
    ))?;
    let logs = finish(context, &job)?;
    if kind == Kind::Objects {
        return Ok("objects".into());
    }
    done_name(&logs, "backup").ok_or_else(|| format!("backup {job} didn't say what it made"))
}

/// Wait for a Job to end; its logs, or an error with them if it failed.
fn finish(context: &str, job: &str) -> Result<String> {
    let started = Instant::now();
    let outcome = loop {
        let json = ok(&mut kubectl_in(
            context,
            &["-n", NAMESPACE, "get", "job", job, "-o", "json"],
        ))?;
        let status: serde_json::Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        if let Some(outcome) = ended(&status) {
            break outcome;
        }
        if started.elapsed() > JOB_TIMEOUT {
            break Err(format!("still running after {}s", JOB_TIMEOUT.as_secs()));
        }
        std::thread::sleep(Duration::from_secs(2));
    };
    let target = format!("job/{job}");
    let logs = ok(&mut kubectl_in(
        context,
        &[
            "-n",
            NAMESPACE,
            "logs",
            &target,
            "--all-containers",
            "--ignore-errors",
        ],
    ))
    .unwrap_or_default();
    let shown: Vec<&str> = logs.lines().filter(|l| worth_showing(l)).collect();
    println!("{}", shown.join("\n"));
    outcome
        .map(|()| logs.clone())
        .map_err(|why| format!("{job} failed: {why}"))
}

/// The script's own lines, without rclone's transfer statistics.
fn worth_showing(line: &str) -> bool {
    line.starts_with("backup: ")
        || line.starts_with("restore: ")
        || line.starts_with("  ")
        || line.contains("ERROR")
        || line.starts_with("pg_")
}

/// How a Job (`kubectl get job -o json`) ended, if it has.
fn ended(job: &serde_json::Value) -> Option<Result<()>> {
    let conditions = job["status"]["conditions"].as_array()?;
    let is = |kind: &str| {
        conditions
            .iter()
            .find(|c| c["type"] == kind && c["status"] == "True")
    };
    if is("Complete").is_some() {
        return Some(Ok(()));
    }
    is("Failed").map(|c| {
        Err(c["message"]
            .as_str()
            .or(c["reason"].as_str())
            .unwrap_or("failed")
            .to_owned())
    })
}

/// The name in a script's `<who>: done: <name>` line.
fn done_name(logs: &str, who: &str) -> Option<String> {
    let marker = format!("{who}: done: ");
    logs.lines()
        .rev()
        .find_map(|l| l.strip_prefix(&marker))
        .map(|n| n.split_whitespace().next().unwrap_or(n).to_owned())
}

/// The backup a restore's plan found (`latest-*` resolved to its name).
fn planned_name(logs: &str) -> Option<String> {
    logs.lines()
        .find_map(|l| l.strip_prefix("restore: backup "))
        .and_then(|rest| rest.split(',').next())
        .map(str::to_owned)
}

/// How many objects a restore's plan found newer than the backup.
fn newer_count(logs: &str) -> Option<u64> {
    logs.lines()
        .find_map(|l| l.strip_prefix("restore: objects newer than the backup: "))
        .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
}

/// What a restore brings back (the restore Job's `WHAT`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct What(String);

impl What {
    pub(crate) fn all() -> Self {
        Self("all".to_owned())
    }

    pub(crate) fn parse(text: &str) -> Result<Self> {
        let ok = matches!(text, "all" | "database" | "objects")
            || text
                .strip_prefix("objects:")
                .is_some_and(|p| p.starts_with("pedagog/") || p.starts_with("pedagog-workspaces/"));
        if ok {
            Ok(Self(text.to_owned()))
        } else {
            Err(format!(
                "--what is all, database, objects or objects:<bucket>/<prefix> (the buckets are pedagog and pedagog-workspaces), not {text:?}"
            ))
        }
    }

    fn database(&self) -> bool {
        matches!(self.0.as_str(), "all" | "database")
    }

    fn objects(&self) -> bool {
        self.0 != "database"
    }
}

/// What to do with objects newer than the backup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Newer {
    Keep,
    Delete,
}

impl Newer {
    pub(crate) fn parse(text: &str) -> Result<Self> {
        match text {
            "keep" => Ok(Self::Keep),
            "delete" => Ok(Self::Delete),
            _ => Err(format!("--newer is keep or delete, not {text:?}")),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Keep => "keep",
            Self::Delete => "delete",
        }
    }
}

pub(crate) struct Restore {
    /// A backup's name (`nightly/<time>`) or `latest-nightly`, `latest-upgrade`, `latest-manual`.
    pub backup: String,
    pub what: What,
    /// Only check that it restores (nothing stops or changes).
    pub check: bool,
    /// Asked when there are newer objects and this isn't given.
    pub newer: Option<Newer>,
}

/// Run one restore Job; its logs.
fn restore_job(
    context: &str,
    backup: &str,
    r: &Restore,
    mode: &str,
    newer: Newer,
) -> Result<String> {
    let settings = ok(&mut kubectl_in(
        context,
        &[
            "-n",
            NAMESPACE,
            "create",
            "configmap",
            RESTORE_SETTINGS,
            &format!("--from-literal=backup={backup}"),
            &format!("--from-literal=mode={mode}"),
            &format!("--from-literal=what={}", r.what.0),
            &format!("--from-literal=newer={}", newer.as_str()),
            "--dry-run=client",
            "-o",
            "yaml",
        ],
    ))?;
    apply(context, &settings)?;
    let job = job_name(&format!("restore-{mode}"), SystemTime::now());
    println!("restoring {backup} ({mode}, {}; {job})", r.what.0);
    let from = format!("--from=cronjob/{RESTORE_CRONJOB}");
    ok(&mut kubectl_in(
        context,
        &["-n", NAMESPACE, "create", "job", &from, &job],
    ))?;
    finish(context, &job)
}

fn apply(context: &str, manifest: &str) -> Result<()> {
    let mut child = kubectl_in(context, &["apply", "-f", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .map_err(|e| format!("couldn't run kubectl: {e}"))?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(manifest.as_bytes())
        .map_err(|e| e.to_string())?;
    let status = child.wait().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("kubectl apply failed ({status})"))
    }
}

/// Restore a backup: check it first (and count the objects newer than it),
/// then stop api and jobs if the database is restored, take a backup of how
/// things are now, restore, and start both again. Returns the check's newer
/// count.
pub(crate) fn restore(context: &str, r: &Restore) -> Result<u64> {
    let checked = restore_job(context, &r.backup, r, "check", Newer::Keep)?;
    let newer = newer_count(&checked).unwrap_or(0);
    // Named, not latest-*: the backup taken before the restore could be the latest.
    let name =
        planned_name(&checked).ok_or("the restore check didn't say which backup it found")?;
    if r.check {
        return Ok(newer);
    }
    let what_newer = match r.newer {
        Some(n) => n,
        None if newer == 0 || !r.what.objects() => Newer::Keep,
        None => ask_newer(newer)?,
    };
    let mut replicas = Vec::new();
    if r.what.database() {
        for (namespace, deployment) in SERVICES {
            replicas.push(stop(context, namespace, deployment)?);
        }
    }
    let restored = (|| {
        let before = backup(context, Kind::BeforeRestore)?;
        println!("the state before this restore is backup {before}");
        restore_job(context, &name, r, "swap", what_newer)
    })();
    for ((namespace, deployment), had) in SERVICES.into_iter().zip(replicas) {
        start(context, namespace, deployment, had)?;
    }
    restored.map(|_| newer)
}

/// Keep or delete the objects newer than the backup, asked on a terminal.
fn ask_newer(newer: u64) -> Result<Newer> {
    if !std::io::stdin().is_terminal() {
        return Err(format!(
            "{newer} objects are newer than the backup, and there's no terminal to ask which to do\nhelp: add `--newer keep` to leave them, or `--newer delete` to remove them"
        ));
    }
    print!("{newer} objects are newer than the backup (counted above). keep or delete? [keep] ");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    match line.trim() {
        "" => Ok(Newer::Keep),
        answer => Newer::parse(answer),
    }
}

/// `--context` for another cluster: never kind's (the `kind-` commands are
/// those), and a restore that changes anything is confirmed by typing the
/// context's name, or by `--yes <context>`.
pub(crate) fn production(context: &str) -> Result<()> {
    if context.starts_with("kind-") {
        return Err(format!(
            "{context} is a kind cluster, and this command is for production\nhelp: on kind, use `cargo xtask kind-backup` or `cargo xtask kind-restore`"
        ));
    }
    Ok(())
}

pub(crate) fn confirm(context: &str, yes: Option<&str>, doing: &str) -> Result<()> {
    if yes == Some(context) {
        return Ok(());
    }
    if yes.is_some() {
        return Err(format!(
            "--yes names another context than {context}, so nothing changed\nhelp: --yes takes the context's name: `--yes {context}`"
        ));
    }
    let server = ok(&mut kubectl_in(
        context,
        &[
            "config",
            "view",
            "--minify",
            "-o",
            "jsonpath={.clusters[0].cluster.server}",
        ],
    ))
    .unwrap_or_default();
    print!("{doing} on {context} ({server}). Type the context's name to go on: ");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    if line.trim() == context {
        Ok(())
    } else {
        Err(format!(
            "that isn't {context}, so nothing changed\nhelp: type the context's name exactly, or pass `--yes {context}`"
        ))
    }
}

/// kind's context, for the `kind-` commands.
pub(crate) fn kind() -> &'static str {
    CONTEXT
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_names_carry_their_kind_and_time() {
        let at = UNIX_EPOCH + Duration::from_secs(1_766_450_123);
        assert_eq!(job_name(Kind::Upgrade.prefix(), at), "upgrade-1766450123");
        assert_eq!(job_name(Kind::Objects.prefix(), at), "objects-1766450123");
        assert_eq!(
            job_name(Kind::BeforeRestore.prefix(), at),
            "before-restore-1766450123"
        );
    }

    #[test]
    fn a_job_has_ended_when_it_says_so() {
        let job = |conditions: serde_json::Value| serde_json::json!({ "status": { "conditions": conditions } });
        assert_eq!(ended(&serde_json::json!({ "status": {} })), None);
        assert_eq!(
            ended(&job(
                serde_json::json!([{ "type": "Complete", "status": "True" }])
            )),
            Some(Ok(()))
        );
        assert_eq!(
            ended(&job(serde_json::json!([
                { "type": "Failed", "status": "True", "reason": "BackoffLimitExceeded",
                  "message": "Job has reached the specified backoff limit" }
            ]))),
            Some(Err("Job has reached the specified backoff limit".into()))
        );
        assert_eq!(
            ended(&job(
                serde_json::json!([{ "type": "Failed", "status": "False" }])
            )),
            None
        );
    }

    #[test]
    fn the_scripts_say_what_they_made_and_found() {
        let logs =
            "backup: dumped 96500 bytes, migration=33\nbackup: done: upgrade/2026-12-23T005839Z\n";
        assert_eq!(
            done_name(logs, "backup").as_deref(),
            Some("upgrade/2026-12-23T005839Z")
        );
        assert_eq!(done_name("backup: objects copied\n", "backup"), None);
        let plan = "restore: objects in the backup: 5; missing or changed now: 2\nrestore: objects newer than the backup: 12 (keep)\n  12 pedagog/assignments/\n";
        assert_eq!(newer_count(plan), Some(12));
        assert_eq!(newer_count("restore: database: migration=33\n"), None);
        assert_eq!(
            planned_name("restore: backup manual/2026-12-23T010124Z, mode check, restoring all\n")
                .as_deref(),
            Some("manual/2026-12-23T010124Z")
        );
    }

    #[test]
    fn restores_name_what_they_bring_back() {
        assert!(What::parse("all").unwrap().database());
        assert!(What::parse("all").unwrap().objects());
        assert!(!What::parse("database").unwrap().objects());
        let prefix = What::parse("objects:pedagog/submissions/cop3502/").unwrap();
        assert!(prefix.objects() && !prefix.database());
        assert!(What::parse("objects:elsewhere/x").is_err());
        assert!(What::parse("everything").is_err());
        assert_eq!(Newer::parse("delete"), Ok(Newer::Delete));
        assert!(Newer::parse("maybe").is_err());
    }

    #[test]
    fn kind_contexts_have_their_own_commands() {
        assert!(production("kind-pedagog").is_err());
        assert!(production("pedagog-prod").is_ok());
        assert!(confirm("pedagog-prod", Some("pedagog-prod"), "restoring").is_ok());
        assert!(confirm("pedagog-prod", Some("kind-pedagog"), "restoring").is_err());
    }
}
