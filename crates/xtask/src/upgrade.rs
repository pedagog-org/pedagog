//! `cargo xtask kind-upgrade`: kind onto this checkout the way production
//! upgrades (docs/SETUP.md): copy the objects while the old version serves,
//! stop api and jobs, back up, apply the new version, start both. Old and new
//! never run against the same schema.

use std::path::Path;
use std::process::Stdio;
use std::time::{Duration, Instant};

use pedagog_e2e::{Result, kubectl, kubectl_in, ok, root, sql};

use crate::backup::{self, Kind};
use crate::review::{build_images, load_images};
use crate::{apply, deployed, kind_deploy, recreate_setup_jobs, shown};

/// What an upgrade stops and starts: (namespace, deployment, whose pods are
/// labelled `app=<deployment>`).
pub(crate) const SERVICES: [(&str, &str); 2] = [
    ("pedagog-system", "pedagog-api"),
    ("pedagog-builds", "pedagog-jobs"),
];

const STOP_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) fn kind_upgrade() -> Result<()> {
    let dir = root();
    let context = backup::kind();
    // Built while the old version still serves: the downtime is loading and starting.
    build_images(&dir, true, true)?;
    let backups = deployed("pedagog-data", "postgres");
    if backups {
        // The new release's backup Jobs, and the day's objects copied before anything stops.
        backup_pieces(&dir)?;
        backup::backup(context, Kind::Objects)?;
    } else {
        println!("nothing deployed yet: no backup");
    }
    let before = migration();
    let stopped_at = Instant::now();
    let mut replicas = Vec::new();
    for (namespace, deployment) in SERVICES {
        replicas.push(stop(context, namespace, deployment)?);
    }
    let taken = if backups {
        match backup::backup(context, Kind::Upgrade) {
            Ok(name) => Some(name),
            Err(why) => {
                // Nothing is loaded or applied yet, so both start on the old images.
                for ((namespace, deployment), had) in SERVICES.into_iter().zip(replicas) {
                    start(context, namespace, deployment, had)?;
                }
                return Err(format!(
                    "{why}\nthe backup failed, so nothing was upgraded: api and jobs are back on the old version"
                ));
            }
        }
    } else {
        None
    };
    let started = (|| {
        // Loaded only now: a restarted old pod would otherwise start on the new image.
        load_images(true, true)?;
        kind_deploy(&dir)?;
        for ((namespace, deployment), had) in SERVICES.into_iter().zip(replicas) {
            start(context, namespace, deployment, had)?;
        }
        Ok(())
    })();
    started.map_err(|why: String| {
        format!("{why}\napi and jobs may still be stopped: fix that, then run kind-upgrade again")
    })?;
    println!(
        "upgraded: database at migration {} (was {}), {}s without api and jobs{}",
        migration(),
        before,
        stopped_at.elapsed().as_secs(),
        taken.map(|n| format!(", backup {n}")).unwrap_or_default()
    );
    Ok(())
}

/// Apply only what backups need from the kind overlay at `dir` (their Jobs'
/// templates, Garage's keys and bucket), so the backup before an upgrade is
/// the new release's even the first time.
fn backup_pieces(dir: &Path) -> Result<()> {
    let manifests = ok(kubectl(&["kustomize", "deploy/overlays/kind"]).current_dir(dir))?;
    let pieces = for_backups(&manifests);
    recreate_setup_jobs(&pieces)?;
    apply(&pieces)?;
    shown(&mut kubectl(&[
        "-n",
        "pedagog-data",
        "wait",
        "--for=condition=complete",
        "job/garage-bootstrap",
        "--timeout=300s",
    ]))
}

/// What Garage's bootstrap needs for the backups' bucket and keys.
const GARAGE_PIECES: [(&str, &str); 5] = [
    ("ConfigMap", "garage-config"),
    ("Job", "garage-bootstrap"),
    ("NetworkPolicy", "garage"),
    ("Secret", "garage-backups-key"),
    ("Secret", "garage-restore-key"),
];

/// The documents of the rendered `manifests` that backups need: those
/// labelled part of them, and [`GARAGE_PIECES`].
fn for_backups(manifests: &str) -> String {
    manifests
        .split("\n---\n")
        .filter(|doc| {
            let top = |key: &str| {
                doc.lines()
                    .find_map(|l| l.strip_prefix(key)?.strip_prefix(": "))
                    .map(str::trim)
            };
            let name = doc
                .lines()
                .skip_while(|l| *l != "metadata:")
                .skip(1)
                .take_while(|l| l.starts_with(' '))
                .find_map(|l| l.strip_prefix("  name: "))
                .map(str::trim);
            doc.lines()
                .any(|l| l.trim() == "app.kubernetes.io/part-of: pedagog-backup")
                || GARAGE_PIECES
                    .iter()
                    .any(|&(k, n)| top("kind") == Some(k) && name == Some(n))
        })
        .collect::<Vec<_>>()
        .join("\n---\n")
}

/// The latest applied migration, or `none`.
fn migration() -> String {
    sql("SELECT max(version) FROM _sqlx_migrations")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "none".into())
}

/// Scale a deployment to 0 and wait until its pods are gone; the replicas it
/// had, or `None` if it isn't deployed.
pub(crate) fn stop(context: &str, namespace: &str, deployment: &str) -> Result<Option<u32>> {
    let k = |args: &[&str]| kubectl_in(context, args);
    let exists = k(&["-n", namespace, "get", "deploy", deployment])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !exists {
        return Ok(None);
    }
    let had = replicas(&ok(&mut k(&[
        "-n",
        namespace,
        "get",
        "deploy",
        deployment,
        "-o",
        "jsonpath={.spec.replicas}",
    ]))?)?;
    shown(&mut k(&[
        "-n",
        namespace,
        "scale",
        "deploy",
        deployment,
        "--replicas=0",
    ]))?;
    let selector = format!("app={deployment}");
    let started = Instant::now();
    loop {
        let pods = ok(&mut k(&[
            "-n", namespace, "get", "pods", "-l", &selector, "-o", "name",
        ]))?;
        if pods.trim().is_empty() {
            println!("{deployment} stopped");
            return Ok(Some(had));
        }
        if started.elapsed() > STOP_TIMEOUT {
            return Err(format!(
                "{deployment}'s pods are still there after {}s: {}",
                STOP_TIMEOUT.as_secs(),
                pods.split_whitespace().collect::<Vec<_>>().join(", ")
            ));
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Scale a deployment back up and wait until it's ready.
pub(crate) fn start(
    context: &str,
    namespace: &str,
    deployment: &str,
    had: Option<u32>,
) -> Result<()> {
    let target = format!("deploy/{deployment}");
    shown(&mut kubectl_in(
        context,
        &[
            "-n",
            namespace,
            "scale",
            &target,
            &format!("--replicas={}", restored(had)),
        ],
    ))?;
    shown(&mut kubectl_in(
        context,
        &[
            "-n",
            namespace,
            "rollout",
            "status",
            &target,
            "--timeout=300s",
        ],
    ))
}

/// `.spec.replicas` as kubectl prints it.
fn replicas(printed: &str) -> Result<u32> {
    printed
        .trim()
        .parse()
        .map_err(|_| format!("expected a replica count, got {printed:?}"))
}

/// The replicas to start with: what it had, and at least one (an upgrade
/// starts both, even one stopped before it).
fn restored(had: Option<u32>) -> u32 {
    had.unwrap_or(1).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replicas_are_read_from_kubectl() {
        assert_eq!(replicas("2"), Ok(2));
        assert_eq!(replicas("1\n"), Ok(1));
        assert!(replicas("").is_err());
        assert!(replicas("-1").is_err());
    }

    #[test]
    fn both_start_again_with_the_replicas_they_had() {
        assert_eq!(restored(Some(3)), 3);
        assert_eq!(restored(Some(0)), 1);
        assert_eq!(restored(None), 1);
    }

    #[test]
    fn only_what_backups_need_is_applied_first() {
        let rendered = "apiVersion: v1
kind: ConfigMap
metadata:
  labels:
    app.kubernetes.io/part-of: pedagog-backup
  name: postgres-backup-scripts-abc
  namespace: pedagog-data
---
apiVersion: v1
kind: Secret
metadata:
  name: garage-backups-key
  namespace: pedagog-data
---
apiVersion: apps/v1
kind: Deployment
metadata:
  name: pedagog-api
  namespace: pedagog-system
---
apiVersion: v1
kind: Secret
metadata:
  name: garage-s3-key
  namespace: pedagog-data
---
apiVersion: batch/v1
kind: Job
metadata:
  name: garage-bootstrap
  namespace: pedagog-data
";
        let kept = for_backups(rendered);
        let names: Vec<&str> = kept
            .lines()
            .filter_map(|l| l.strip_prefix("  name: "))
            .collect();
        assert_eq!(
            names,
            [
                "postgres-backup-scripts-abc",
                "garage-backups-key",
                "garage-bootstrap"
            ]
        );
    }

    #[test]
    fn api_and_jobs_are_both_stopped() {
        let names: Vec<&str> = SERVICES.iter().map(|(_, d)| *d).collect();
        assert_eq!(names, ["pedagog-api", "pedagog-jobs"]);
    }
}
