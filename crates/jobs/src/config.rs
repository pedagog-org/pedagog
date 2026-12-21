//! Service configuration from the environment. Env-var *names* are constants;
//! shared ones live in `core`, these are jobs-specific.

use std::path::PathBuf;

use pedagog_core::env::Env;
use pedagog_core::recipe::primitives::Target;
use pedagog_k8s::Disk;
use pedagog_k8s::build::BuildEnv;
use pedagog_k8s::grade::RunSize;
use pedagog_store::objects::ObjectsConfig;

use crate::archive::Limits;
use crate::submissions::SubmissionLimits;

/// jobs builds for the processor it runs on: its build pods go to nodes like
/// it (`kubernetes.io/arch`), and each ingredient gives that target's file.
#[cfg(target_arch = "aarch64")]
pub const BUILD_TARGET: Target = Target::LinuxArm64;
#[cfg(target_arch = "x86_64")]
pub const BUILD_TARGET: Target = Target::LinuxX64;
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
compile_error!("jobs builds on linux-arm64 or linux-x64 nodes only");

pub const DATABASE_URL: &str = "DATABASE_URL";
pub const RECIPES_DIR: &str = "PEDAGOG_RECIPES_DIR";
pub const BUILD_NAMESPACE: &str = "PEDAGOG_BUILD_NAMESPACE";
pub const RUN_NAMESPACE: &str = "PEDAGOG_RUN_NAMESPACE";
pub const REGISTRY: &str = "PEDAGOG_REGISTRY";
pub const JOBS_INIT_IMAGE: &str = "PEDAGOG_JOBS_INIT_IMAGE";
pub const LISTEN_ADDR: &str = "PEDAGOG_LISTEN_ADDR";
pub const MAX_UPLOAD_BYTES: &str = "PEDAGOG_MAX_UPLOAD_BYTES";
pub const MAX_UNPACKED_BYTES: &str = "PEDAGOG_MAX_UNPACKED_BYTES";
pub const MAX_UPLOAD_FILES: &str = "PEDAGOG_MAX_UPLOAD_FILES";
pub const ASSIGNMENT_BUILD_DEADLINE: &str = "PEDAGOG_ASSIGNMENT_BUILD_DEADLINE";
pub const VALIDATION_DEADLINE: &str = "PEDAGOG_VALIDATION_DEADLINE";
pub const VALIDATION_CPU: &str = "PEDAGOG_VALIDATION_CPU";
pub const VALIDATION_MEMORY: &str = "PEDAGOG_VALIDATION_MEMORY";
pub const GRADING_DEADLINE: &str = "PEDAGOG_GRADING_DEADLINE";
pub const GRADING_CPU: &str = "PEDAGOG_GRADING_CPU";
pub const GRADING_MEMORY: &str = "PEDAGOG_GRADING_MEMORY";
pub const MAX_RUNNING: &str = "PEDAGOG_MAX_RUNNING_TESTS";
pub const BLOCKED_CIDRS: &str = "PEDAGOG_BLOCKED_CIDRS";
pub const BUILD_CACHE: &str = "PEDAGOG_BUILD_CACHE";
pub const MAX_SUBMISSION_BYTES: &str = "PEDAGOG_MAX_SUBMISSION_BYTES";
pub const MAX_SUBMISSION_FILES: &str = "PEDAGOG_MAX_SUBMISSION_FILES";
pub const DATA_NAMESPACE: &str = "PEDAGOG_DATA_NAMESPACE";
pub const REGISTRY_IMAGE: &str = "PEDAGOG_REGISTRY_IMAGE";
pub const REGISTRY_PVC: &str = "PEDAGOG_REGISTRY_PVC";
pub const POSTGRES_PVC: &str = "PEDAGOG_POSTGRES_PVC";
pub const REGISTRY_CLEANUP_AT: &str = "PEDAGOG_REGISTRY_CLEANUP_AT";
pub const DISK_WARN: &str = "PEDAGOG_DISK_WARN";
pub const DISK_ERROR: &str = "PEDAGOG_DISK_ERROR";
pub const BUILD_DISK_REQUEST: &str = "PEDAGOG_BUILD_EPHEMERAL_REQUEST";
pub const BUILD_DISK_LIMIT: &str = "PEDAGOG_BUILD_EPHEMERAL_LIMIT";
pub const TEST_DISK_REQUEST: &str = "PEDAGOG_TEST_EPHEMERAL_REQUEST";
pub const TEST_DISK_LIMIT: &str = "PEDAGOG_TEST_EPHEMERAL_LIMIT";
pub const SESSION_NAMESPACE: &str = "PEDAGOG_SESSION_NAMESPACE";
pub const REGISTRIES_NAMESPACE: &str = "PEDAGOG_REGISTRIES_NAMESPACE";
pub const SESSION_DOMAIN: &str = "PEDAGOG_SESSION_DOMAIN";
pub const SESSION_API: &str = "PEDAGOG_SESSION_API";
pub const SESSION_VOLUME: &str = "PEDAGOG_SESSION_VOLUME";
pub const SESSION_DAEMON_IMAGE: &str = "PEDAGOG_SESSION_DAEMON_IMAGE";

const DEFAULT_RECIPES_DIR: &str = "/opt/pedagog/recipes";
const DEFAULT_NAMESPACE: &str = "pedagog-builds";
const DEFAULT_RUN_NAMESPACE: &str = "pedagog-grading";
const DEFAULT_REGISTRIES_NAMESPACE: &str = "pedagog-registries";
const DEFAULT_REGISTRY: &str = "registry-service.pedagog-data.svc:5000";
const DEFAULT_LISTEN: &str = "0.0.0.0:8080";
// Fallbacks until assignments can set their own.
const DEFAULT_ASSIGNMENT_BUILD_DEADLINE: u64 = 1800;
const DEFAULT_VALIDATION_DEADLINE: u64 = 600;
const DEFAULT_VALIDATION_CPU: &str = "1";
const DEFAULT_VALIDATION_MEMORY: &str = "1Gi";
// Kaniko unpacks the base image and toolchains; a test run holds a submission
// and what it writes.
const DEFAULT_BUILD_DISK: (&str, &str) = ("2Gi", "8Gi");
const DEFAULT_TEST_DISK: (&str, &str) = ("256Mi", "1Gi");
pub const DEFAULT_SUBMISSION_LIMITS: SubmissionLimits = SubmissionLimits {
    max_bytes: 50 << 20,
    max_files: 1_000,
};
pub const DEFAULT_LIMITS: Limits = Limits {
    max_compressed_bytes: 50 << 20,
    max_unpacked_bytes: 200 << 20,
    max_files: 10_000,
};

pub struct Config {
    pub env: Env,
    pub database_url: String,
    pub recipes_dir: PathBuf,
    pub namespace: String,
    /// Where test runs (validation, grading) and their network policies live.
    pub run_namespace: String,
    pub registry: String,
    /// The small image with only the jobs binary, for initContainers
    /// (`await-egress`, `fetch-context`, `fetch-ingredients`).
    pub init_image: String,
    pub listen_addr: String,
    /// Garage, for assignment archives and run results.
    pub objects: ObjectsConfig,
    /// Upload limits (compressed, unpacked, file count).
    pub limits: Limits,
    /// An assignment build Job's `activeDeadlineSeconds`.
    pub assignment_build_deadline: std::time::Duration,
    pub validation: ValidationConfig,
    pub grading: ValidationConfig,
    /// Optional ceiling on test runs at once, on top of the cluster's capacity.
    pub max_running: Option<usize>,
    /// Ranges excluded from `mode: allow` egress and registry interfaces'
    /// egress, beyond the private ones (e.g. a cluster on public addresses).
    pub blocked_cidrs: Vec<String>,
    /// Kaniko's layer cache in the registry (`PEDAGOG_BUILD_CACHE=false` turns it off).
    pub build_cache: bool,
    /// Ceiling for a submission; an assignment's `max_size` can only lower it.
    pub submission_limits: SubmissionLimits,
    /// Kaniko pods' local disk.
    pub build_disk: Disk,
    /// Where the registry and Postgres live, for their maintenance.
    pub data_namespace: String,
    /// The registry's image (its GC runs it) and PVC; Postgres's PVC.
    pub registry_image: String,
    pub registry_pvc: String,
    pub postgres_pvc: String,
    /// When the registry cleanup runs each day (UTC); `None`: never.
    pub cleanup_at: Option<(u8, u8)>,
    /// Percent used at which a disk is a warning, then an error.
    pub disk: crate::disk::Thresholds,
    /// Workspace sessions, when `PEDAGOG_SESSIONS` turns them on.
    pub sessions: Option<SessionsConfig>,
    /// Where enabled registries' interfaces run.
    pub registries_namespace: String,
}

/// Where the sessions controller makes sessions, and what they're given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionsConfig {
    pub namespace: String,
    /// What session hosts end in (`ws.example.edu`): each is
    /// `<assignment>-<code>.<domain>`. A port after it is the api's to use.
    pub domain: String,
    /// The api's Service (`host:port`), resolved here: session pods have no DNS.
    pub api: String,
    /// Each attempt's volume.
    pub volume_size: String,
    /// The `pedagog/daemon` image every session pod runs beside code-server.
    pub daemon_image: String,
}

impl SessionsConfig {
    fn from_vars(var: impl Fn(&str) -> Option<String>) -> anyhow::Result<Option<Self>> {
        if !pedagog_core::env::sessions_on(var(pedagog_core::env::PEDAGOG_SESSIONS).as_deref()) {
            return Ok(None);
        }
        let domain = var(SESSION_DOMAIN)
            .filter(|d| !d.trim().is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "sessions are on, so {SESSION_DOMAIN} must name the session hosts' domain"
                )
            })?;
        let domain = domain.trim().trim_start_matches('.');
        let daemon_image = var(SESSION_DAEMON_IMAGE)
            .filter(|i| !i.trim().is_empty())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "sessions are on, so {SESSION_DAEMON_IMAGE} must name the pedagog/daemon image"
                )
            })?;
        Ok(Some(SessionsConfig {
            namespace: var(SESSION_NAMESPACE).unwrap_or_else(|| "pedagog-sessions".into()),
            domain: domain.split(':').next().unwrap_or(domain).to_owned(),
            api: var(SESSION_API).unwrap_or_else(|| "pedagog-api.pedagog-system.svc:8080".into()),
            volume_size: var(SESSION_VOLUME).unwrap_or_else(|| "1Gi".into()),
            daemon_image: daemon_image.trim().to_owned(),
        }))
    }
}

/// A kind of test run's limits.
pub struct ValidationConfig {
    /// The Job's `activeDeadlineSeconds`.
    pub deadline: std::time::Duration,
    pub cpu: String,
    pub memory: String,
    /// Local disk; validation and grading share it.
    pub disk: Disk,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let database_url = std::env::var(DATABASE_URL)
            .map_err(|_| anyhow::anyhow!("{DATABASE_URL} must be set"))?;
        let test_disk = disk(TEST_DISK_REQUEST, TEST_DISK_LIMIT, DEFAULT_TEST_DISK);
        Ok(Self {
            env: Env::current(),
            database_url,
            recipes_dir: var_or(RECIPES_DIR, DEFAULT_RECIPES_DIR).into(),
            namespace: var_or(BUILD_NAMESPACE, DEFAULT_NAMESPACE),
            run_namespace: var_or(RUN_NAMESPACE, DEFAULT_RUN_NAMESPACE),
            registry: var_or(REGISTRY, DEFAULT_REGISTRY),
            init_image: std::env::var(JOBS_INIT_IMAGE).unwrap_or_default(),
            listen_addr: var_or(LISTEN_ADDR, DEFAULT_LISTEN),
            objects: ObjectsConfig::from_env().map_err(|e| anyhow::anyhow!(e))?,
            limits: Limits {
                max_compressed_bytes: num_or(
                    MAX_UPLOAD_BYTES,
                    DEFAULT_LIMITS.max_compressed_bytes,
                )?,
                max_unpacked_bytes: num_or(MAX_UNPACKED_BYTES, DEFAULT_LIMITS.max_unpacked_bytes)?,
                max_files: num_or(MAX_UPLOAD_FILES, DEFAULT_LIMITS.max_files)?,
            },
            assignment_build_deadline: std::time::Duration::from_secs(num_or(
                ASSIGNMENT_BUILD_DEADLINE,
                DEFAULT_ASSIGNMENT_BUILD_DEADLINE,
            )?),
            validation: ValidationConfig {
                deadline: std::time::Duration::from_secs(num_or(
                    VALIDATION_DEADLINE,
                    DEFAULT_VALIDATION_DEADLINE,
                )?),
                cpu: var_or(VALIDATION_CPU, DEFAULT_VALIDATION_CPU),
                memory: var_or(VALIDATION_MEMORY, DEFAULT_VALIDATION_MEMORY),
                disk: test_disk.clone(),
            },
            grading: ValidationConfig {
                deadline: std::time::Duration::from_secs(num_or(
                    GRADING_DEADLINE,
                    DEFAULT_VALIDATION_DEADLINE,
                )?),
                cpu: var_or(GRADING_CPU, DEFAULT_VALIDATION_CPU),
                memory: var_or(GRADING_MEMORY, DEFAULT_VALIDATION_MEMORY),
                disk: test_disk,
            },
            max_running: std::env::var(MAX_RUNNING)
                .ok()
                .map(|v| {
                    v.parse()
                        .map_err(|_| anyhow::anyhow!("{MAX_RUNNING} must be a number, got {v:?}"))
                })
                .transpose()?,
            build_cache: var_or(BUILD_CACHE, "true") != "false",
            build_disk: disk(BUILD_DISK_REQUEST, BUILD_DISK_LIMIT, DEFAULT_BUILD_DISK),
            data_namespace: var_or(DATA_NAMESPACE, "pedagog-data"),
            registry_image: var_or(REGISTRY_IMAGE, "registry:2"),
            registry_pvc: var_or(REGISTRY_PVC, "registry-pvc"),
            postgres_pvc: var_or(POSTGRES_PVC, "postgres-pvc"),
            cleanup_at: crate::registry::parse_at(&var_or(REGISTRY_CLEANUP_AT, "03:00"))
                .map_err(|e| anyhow::anyhow!("{REGISTRY_CLEANUP_AT}: {e}"))?,
            disk: thresholds()?,
            submission_limits: SubmissionLimits {
                max_bytes: num_or(MAX_SUBMISSION_BYTES, DEFAULT_SUBMISSION_LIMITS.max_bytes)?,
                max_files: num_or(MAX_SUBMISSION_FILES, DEFAULT_SUBMISSION_LIMITS.max_files)?,
            },
            sessions: SessionsConfig::from_vars(|k| std::env::var(k).ok())?,
            registries_namespace: var_or(REGISTRIES_NAMESPACE, DEFAULT_REGISTRIES_NAMESPACE),
            blocked_cidrs: var_or(BLOCKED_CIDRS, "")
                .split(',')
                .map(|c| c.trim().to_owned())
                .filter(|c| !c.is_empty())
                .collect(),
        })
    }

    /// A validation's and a grading run's sizes: the next released run may be
    /// either, so admission checks that both would fit.
    pub fn run_sizes(&self) -> [RunSize; 2] {
        [&self.validation, &self.grading].map(|c| RunSize {
            cpu: c.cpu.clone(),
            memory: c.memory.clone(),
            disk: c.disk.clone(),
        })
    }

    /// The build pods' environment, with the recipes' `vend` script.
    pub fn build_env(&self) -> anyhow::Result<BuildEnv> {
        let vend = self.recipes_dir.join("lib/vend");
        Ok(BuildEnv {
            kind: self.env,
            init_image: self.init_image.clone(),
            vend_script: std::fs::read_to_string(&vend)
                .map_err(|e| anyhow::anyhow!("reading {}: {e}", vend.display()))?,
            cache_repo: self
                .build_cache
                .then(|| format!("{}/pedagog/cache", self.registry)),
            disk: self.build_disk.clone(),
            target: BUILD_TARGET,
        })
    }
}

fn num_or<T: std::str::FromStr>(key: &str, default: T) -> anyhow::Result<T> {
    match std::env::var(key) {
        Ok(v) => v
            .parse()
            .map_err(|_| anyhow::anyhow!("{key} must be a number, got {v:?}")),
        Err(_) => Ok(default),
    }
}

/// `PEDAGOG_DISK_WARN` / `_ERROR` (percent used; 80 and 90).
pub fn thresholds() -> anyhow::Result<crate::disk::Thresholds> {
    Ok(crate::disk::Thresholds {
        warn: num_or(DISK_WARN, 80.0)?,
        error: num_or(DISK_ERROR, 90.0)?,
    })
}

fn disk(request: &str, limit: &str, (default_request, default_limit): (&str, &str)) -> Disk {
    Disk {
        request: var_or(request, default_request),
        limit: var_or(limit, default_limit),
    }
}

fn var_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::collections::HashMap;

    fn sessions(pairs: &[(&str, &str)]) -> anyhow::Result<Option<SessionsConfig>> {
        let vars: HashMap<&str, &str> = pairs.iter().copied().collect();
        SessionsConfig::from_vars(|k| vars.get(k).map(|v| (*v).to_owned()))
    }

    #[test]
    fn sessions_are_off_unless_turned_on_with_a_domain() {
        assert_eq!(sessions(&[]).unwrap(), None);
        assert_eq!(sessions(&[(SESSION_DOMAIN, "ws.localhost")]).unwrap(), None);
        assert!(
            sessions(&[
                ("PEDAGOG_SESSIONS", "on"),
                (SESSION_DAEMON_IMAGE, "pedagog/daemon:dev")
            ])
            .is_err(),
            "no domain"
        );
        assert!(
            sessions(&[
                ("PEDAGOG_SESSIONS", "on"),
                (SESSION_DOMAIN, "ws.localhost:18443"),
            ])
            .is_err(),
            "no daemon"
        );
        let on = sessions(&[
            ("PEDAGOG_SESSIONS", "on"),
            (SESSION_DOMAIN, "ws.localhost:18443"),
            (SESSION_DAEMON_IMAGE, "pedagog/daemon:dev"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(on.daemon_image, "pedagog/daemon:dev");
        assert_eq!(on.domain, "ws.localhost", "the port is the api's");
        assert_eq!(on.namespace, "pedagog-sessions");
        assert_eq!(on.api, "pedagog-api.pedagog-system.svc:8080");
    }
}
