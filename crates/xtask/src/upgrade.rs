//! `cargo xtask kind-upgrade`: kind onto this checkout the way production
//! upgrades (docs/SETUP.md): stop api and jobs, apply the new version, start
//! both. Old and new never run against the same schema.

use std::time::{Duration, Instant};

use pedagog_e2e::{Result, kubectl, ok, root, sql};

use crate::review::{build_images, load_images};
use crate::{deployed, kind_deploy, shown};

/// What an upgrade stops and starts: (namespace, deployment, whose pods are
/// labelled `app=<deployment>`).
const SERVICES: [(&str, &str); 2] = [
    ("pedagog-system", "pedagog-api"),
    ("pedagog-builds", "pedagog-jobs"),
];

const STOP_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) fn kind_upgrade() -> Result<()> {
    let dir = root();
    // Built while the old version still serves: the downtime is loading and starting.
    build_images(&dir, true, true)?;
    let before = migration();
    let stopped_at = Instant::now();
    let mut replicas = Vec::new();
    for (namespace, deployment) in SERVICES {
        replicas.push(stop(namespace, deployment)?);
    }
    let started = (|| {
        // Loaded only now: a restarted old pod would otherwise start on the new image.
        load_images(true, true)?;
        kind_deploy(&dir)?;
        for ((namespace, deployment), had) in SERVICES.into_iter().zip(replicas) {
            start(namespace, deployment, had)?;
        }
        Ok(())
    })();
    started.map_err(|why: String| {
        format!("{why}\napi and jobs may still be stopped: fix that, then run kind-upgrade again")
    })?;
    println!(
        "upgraded: database at migration {} (was {}), {}s without api and jobs",
        migration(),
        before,
        stopped_at.elapsed().as_secs()
    );
    Ok(())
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
fn stop(namespace: &str, deployment: &str) -> Result<Option<u32>> {
    if !deployed(namespace, deployment) {
        return Ok(None);
    }
    let had = replicas(&ok(&mut kubectl(&[
        "-n",
        namespace,
        "get",
        "deploy",
        deployment,
        "-o",
        "jsonpath={.spec.replicas}",
    ]))?)?;
    shown(&mut kubectl(&[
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
        let pods = ok(&mut kubectl(&[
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
fn start(namespace: &str, deployment: &str, had: Option<u32>) -> Result<()> {
    let target = format!("deploy/{deployment}");
    shown(&mut kubectl(&[
        "-n",
        namespace,
        "scale",
        &target,
        &format!("--replicas={}", restored(had)),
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
    fn api_and_jobs_are_both_stopped() {
        let names: Vec<&str> = SERVICES.iter().map(|(_, d)| *d).collect();
        assert_eq!(names, ["pedagog-api", "pedagog-jobs"]);
    }
}
