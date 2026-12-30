//! Workspace sessions' objects in their namespace: each attempt's volume
//! (kept while the attempt is stopped), and each session's pod, token
//! Secret, Service and IngressRoute. The Secret, Service and route are owned
//! by the pod, so they go with it. Pods are hardened, get no service account
//! token or service links, and (by the namespace's policies) no DNS.
//!
//! A pod runs code-server (the session image) and the daemon (`pedagog/daemon`,
//! its own user). Only the daemon's container mounts the session's token and
//! is told the api's address: student code runs in code-server's. Init
//! containers refill a lost volume from the attempt's checkpoint (with the
//! token, before any student code runs), else fill a fresh one with the
//! starter files, and copy the `pedagog` command into `/opt/pedagog`,
//! read-only to the student. The daemon reads the workspace (read-only) and
//! writes `~/history`, which the student reads but can't change.
//!
//! While the session's terminals are recorded (its `record_terminals` param),
//! the daemon is told so and the pod shares one process namespace, so the
//! daemon can list the programs run outside a terminal. It reads their
//! command lines only: as another user, it can't read their memory, files or
//! environment, nor can student code read the daemon's.
//!
//! An ended attempt whose daemon didn't send its final copy gets a Job that
//! mounts its volume and sends it (see [`final_job`]).

use std::collections::BTreeMap;

use k8s_openapi::api::batch::v1::{Job, JobSpec};
use k8s_openapi::api::core::v1::{
    Capabilities, Container, ContainerPort, EmptyDirVolumeSource, EnvVar, HTTPGetAction,
    PersistentVolumeClaim, PersistentVolumeClaimSpec, PersistentVolumeClaimVolumeSource, Pod,
    PodSecurityContext, PodSpec, PodTemplateSpec, Probe, ResourceQuota, ResourceRequirements,
    SeccompProfile, Secret, SecretVolumeSource, SecurityContext, Service, ServicePort, ServiceSpec,
    Volume, VolumeMount, VolumeResourceRequirements,
};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, OwnerReference};
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use k8s_openapi::serde_json::json;
use kube::api::{
    Api, ApiResource, DeleteParams, DynamicObject, GroupVersionKind, ListParams, PostParams,
    PropagationPolicy,
};

use crate::KubeClient;
use crate::grade::quantity;

/// Every session object carries its session's id.
pub const SESSION_LABEL: &str = "pedagog.io/session";
const ATTEMPT_LABEL: &str = "pedagog.io/attempt";
const APP: &str = "pedagog-session";
/// code-server's port (the workspace platform's default `port`).
pub const PORT: i32 = 8080;
/// The workspace platform's `student` (the first user the OS recipe adds).
const STUDENT_UID: i64 = 1000;
/// The daemon's own user (the daemon image's `nonroot`). The pod's
/// `fsGroup` (the student's group) lets it read the token, and later the
/// student's files.
const DAEMON_UID: i64 = 65532;
/// Where the init container puts the `pedagog` command (and later the
/// extension), read-only in code-server's container.
pub const TOOLS_DIR: &str = "/opt/pedagog";
/// Where the daemon's container mounts the session's token Secret.
pub const TOKEN_DIR: &str = "/var/run/pedagog";
/// The token's file in [`TOKEN_DIR`], and its key in the Secret.
pub const TOKEN_KEY: &str = "token";
/// The daemon's CPU and memory (requests, limits), on top of the session's.
const DAEMON_SIZE: [(&str, &str); 2] = [("10m", "250m"), ("48Mi", "128Mi")];
pub const WORKSPACE_DIR: &str = "/home/student/workspace";
/// `~/history`: the starter files and earlier copies, read-only to the
/// student (an emptyDir the daemon fills).
pub const HISTORY_DIR: &str = "/home/student/history";
/// The most `~/history` holds on the node.
const HISTORY_SIZE: &str = "768Mi";
/// Marks a final-copy Job (its value, the attempt's id) and its pod.
const FINAL_LABEL: &str = "pedagog.io/final-copy";
/// A final-copy Job's tries, and how long it may run.
const FINAL_TRIES: i32 = 2;
const FINAL_DEADLINE_SECS: i64 = 15 * 60;
/// A finished final-copy Job is removed after this; if its attempt still
/// has no final copy, the controller makes another.
const FINAL_KEPT_SECS: i32 = 10 * 60;
/// The runtime param that turns terminal records on, as the pod gets it.
pub const RECORD_TERMINALS: &str = "PEDAGOG_PARAM_RECORD_TERMINALS";
/// The starter files in a session image.
const STARTER_DIR: &str = "/pedagog/starter";
/// The route's middleware that checks each request with the api (ForwardAuth).
pub const AUTH_MIDDLEWARE: &str = "session-auth";
/// The wildcard certificate for every session host.
pub const TLS_SECRET: &str = "ws-tls";

/// A session pod's CPU and memory, as Kubernetes quantities.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSize {
    pub cpu_request: String,
    pub cpu_limit: String,
    pub memory_request: String,
    pub memory_limit: String,
}

impl Default for SessionSize {
    /// The namespace's LimitRange defaults.
    fn default() -> Self {
        SessionSize {
            cpu_request: "250m".into(),
            cpu_limit: "1".into(),
            memory_request: "512Mi".into(),
            memory_limit: "1536Mi".into(),
        }
    }
}

/// What a session's pod needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionPod {
    pub session: i64,
    pub attempt: i64,
    /// The build's session image.
    pub image: String,
    /// The attempt's volume (see [`volume_name`]).
    pub volume: String,
    /// The session's whole host name, e.g. `ll-a1b2.ws.example.edu`.
    pub host: String,
    /// The workspace's environment: its runtime params.
    pub env: Vec<(String, String)>,
    pub size: SessionSize,
    /// The `pedagog/daemon` image.
    pub daemon_image: String,
    /// The api's address for the daemon (`http://<ip>:<port>`: no DNS).
    pub api: String,
    /// The build's `snapshot.exclude`, as a JSON list.
    pub snapshot_exclude: String,
    /// The build's `submission_dir` (`None`: the whole workspace).
    pub submission_dir: Option<String>,
}

/// A session pod as the controller sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PodState {
    pub session: i64,
    pub name: String,
    /// Its workspace answers.
    pub ready: bool,
    /// It ended, or can't run (a pod that ended never comes back).
    pub over: bool,
    /// When it was made (Unix ms).
    pub made_ms: Option<i64>,
}

pub fn pod_name(session: i64) -> String {
    format!("ws-{session}")
}

/// The session's token Secret.
pub fn token_name(session: i64) -> String {
    format!("ws-{session}-token")
}

/// An attempt's volume, by its uid: an attempt id is handed out again after
/// a database reset or restore, and a volume named by it would be mounted
/// for another student (#261). An attempt from before uids keeps its name.
pub fn volume_name(attempt_uid: &str) -> String {
    format!("ws-attempt-{attempt_uid}")
}

fn labels(session: i64, attempt: i64) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("app".to_owned(), APP.to_owned()),
        (SESSION_LABEL.to_owned(), session.to_string()),
        (ATTEMPT_LABEL.to_owned(), attempt.to_string()),
    ])
}

fn env(vars: &[(String, String)]) -> Vec<EnvVar> {
    vars.iter()
        .map(|(name, value)| EnvVar {
            name: name.clone(),
            value: Some(value.clone()),
            ..Default::default()
        })
        .collect()
}

fn quantities(cpu: &str, memory: &str) -> BTreeMap<String, Quantity> {
    BTreeMap::from([
        ("cpu".to_owned(), Quantity(cpu.to_owned())),
        ("memory".to_owned(), Quantity(memory.to_owned())),
    ])
}

fn daemon_resources() -> ResourceRequirements {
    let [(cpu_request, cpu_limit), (memory_request, memory_limit)] = DAEMON_SIZE;
    ResourceRequirements {
        requests: Some(quantities(cpu_request, memory_request)),
        limits: Some(quantities(cpu_limit, memory_limit)),
        ..Default::default()
    }
}

fn hardened(run_as: i64) -> SecurityContext {
    SecurityContext {
        run_as_non_root: Some(true),
        run_as_user: Some(run_as),
        run_as_group: Some(run_as),
        allow_privilege_escalation: Some(false),
        capabilities: Some(Capabilities {
            drop: Some(vec!["ALL".into()]),
            ..Default::default()
        }),
        seccomp_profile: Some(SeccompProfile {
            type_: "RuntimeDefault".into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// A session's pod: init containers fill a fresh volume with the starter
/// files and copy the `pedagog` command into [`TOOLS_DIR`]; then code-server
/// (the image's entrypoint) serves the workspace, and the daemon follows the
/// session with its token.
pub(crate) fn session_pod(s: &SessionPod) -> Pod {
    let mount = VolumeMount {
        name: "workspace".into(),
        mount_path: WORKSPACE_DIR.into(),
        ..Default::default()
    };
    let tools = |read_only: bool| VolumeMount {
        name: "tools".into(),
        mount_path: TOOLS_DIR.into(),
        read_only: Some(read_only),
        ..Default::default()
    };
    let resources = ResourceRequirements {
        requests: Some(quantities(&s.size.cpu_request, &s.size.memory_request)),
        limits: Some(quantities(&s.size.cpu_limit, &s.size.memory_limit)),
        ..Default::default()
    };
    let history = |read_only: bool| VolumeMount {
        name: "history".into(),
        mount_path: HISTORY_DIR.into(),
        read_only: Some(read_only),
        ..Default::default()
    };
    let token_mount = VolumeMount {
        name: "token".into(),
        mount_path: TOKEN_DIR.into(),
        read_only: Some(true),
        ..Default::default()
    };
    let token_env = (
        "PEDAGOG_TOKEN_FILE".to_owned(),
        format!("{TOKEN_DIR}/{TOKEN_KEY}"),
    );
    let records = s
        .env
        .iter()
        .find(|(name, _)| name == RECORD_TERMINALS)
        .cloned();
    let recording = records.as_ref().is_some_and(|(_, v)| v == "true");
    // As the student, before any student code runs: the files it writes
    // are theirs.
    let refill = Container {
        name: "refill".into(),
        image: Some(s.daemon_image.clone()),
        image_pull_policy: Some("IfNotPresent".into()),
        args: Some(vec!["refill".into(), WORKSPACE_DIR.into()]),
        env: Some(env(&[
            ("PEDAGOG_API".into(), s.api.clone()),
            token_env.clone(),
        ])),
        volume_mounts: Some(vec![mount.clone(), token_mount.clone()]),
        resources: Some(daemon_resources()),
        security_context: Some(hardened(STUDENT_UID)),
        ..Default::default()
    };
    let starter = Container {
        name: "starter".into(),
        image: Some(s.image.clone()),
        image_pull_policy: Some("IfNotPresent".into()),
        command: Some(vec!["/bin/sh".into(), "-c".into()]),
        args: Some(vec![format!(
            "if [ -d {STARTER_DIR} ]; then \
             mkdir -p {HISTORY_DIR}/starter && cp -R {STARTER_DIR}/. {HISTORY_DIR}/starter/; \
             if [ -z \"$(ls -A {WORKSPACE_DIR} | grep -vx lost+found)\" ]; then cp -R {STARTER_DIR}/. {WORKSPACE_DIR}/; fi; fi"
        )]),
        volume_mounts: Some(vec![mount.clone(), history(false)]),
        resources: Some(resources.clone()),
        security_context: Some(hardened(STUDENT_UID)),
        ..Default::default()
    };
    let install = Container {
        name: "tools".into(),
        image: Some(s.daemon_image.clone()),
        image_pull_policy: Some("IfNotPresent".into()),
        args: Some(vec!["install".into(), TOOLS_DIR.into()]),
        volume_mounts: Some(vec![tools(false)]),
        resources: Some(daemon_resources()),
        security_context: Some(hardened(DAEMON_UID)),
        ..Default::default()
    };
    let daemon = Container {
        name: "daemon".into(),
        image: Some(s.daemon_image.clone()),
        image_pull_policy: Some("IfNotPresent".into()),
        env: Some(env(&[
            ("PEDAGOG_API".into(), s.api.clone()),
            ("PEDAGOG_SESSION".into(), s.session.to_string()),
            token_env,
            (
                "PEDAGOG_WORKSPACE".into(),
                format!("http://127.0.0.1:{PORT}"),
            ),
            ("PEDAGOG_WORKSPACE_DIR".into(), WORKSPACE_DIR.into()),
            ("PEDAGOG_HISTORY_DIR".into(), HISTORY_DIR.into()),
            (
                "PEDAGOG_SNAPSHOT_EXCLUDE".into(),
                s.snapshot_exclude.clone(),
            ),
            (
                "PEDAGOG_SUBMISSION_DIR".into(),
                s.submission_dir.clone().unwrap_or_else(|| ".".into()),
            ),
        ]
        .into_iter()
        .chain(records)
        .collect::<Vec<_>>())),
        volume_mounts: Some(vec![
            token_mount,
            VolumeMount {
                read_only: Some(true),
                ..mount.clone()
            },
            history(false),
        ]),
        resources: Some(daemon_resources()),
        security_context: Some(hardened(DAEMON_UID)),
        ..Default::default()
    };
    let workspace = Container {
        name: "workspace".into(),
        image: Some(s.image.clone()),
        image_pull_policy: Some("IfNotPresent".into()),
        ports: Some(vec![ContainerPort {
            name: Some("http".into()),
            container_port: PORT,
            ..Default::default()
        }]),
        env: Some(env(&s.env)),
        readiness_probe: Some(Probe {
            http_get: Some(HTTPGetAction {
                path: Some("/healthz".into()),
                port: IntOrString::String("http".into()),
                ..Default::default()
            }),
            period_seconds: Some(2),
            ..Default::default()
        }),
        volume_mounts: Some(vec![mount, tools(true), history(true)]),
        resources: Some(resources),
        security_context: Some(hardened(STUDENT_UID)),
        ..Default::default()
    };
    Pod {
        metadata: ObjectMeta {
            name: Some(pod_name(s.session)),
            labels: Some(labels(s.session, s.attempt)),
            ..Default::default()
        },
        spec: Some(PodSpec {
            init_containers: Some(vec![refill, starter, install]),
            containers: vec![workspace, daemon],
            volumes: Some(vec![
                Volume {
                    name: "workspace".into(),
                    persistent_volume_claim: Some(PersistentVolumeClaimVolumeSource {
                        claim_name: s.volume.clone(),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                Volume {
                    name: "tools".into(),
                    empty_dir: Some(EmptyDirVolumeSource::default()),
                    ..Default::default()
                },
                Volume {
                    name: "history".into(),
                    empty_dir: Some(EmptyDirVolumeSource {
                        size_limit: Some(Quantity(HISTORY_SIZE.into())),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                Volume {
                    name: "token".into(),
                    secret: Some(SecretVolumeSource {
                        secret_name: Some(token_name(s.session)),
                        // Read by the daemon through the pod's fsGroup.
                        default_mode: Some(0o440),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            ]),
            restart_policy: Some("Always".into()),
            share_process_namespace: recording.then_some(true),
            automount_service_account_token: Some(false),
            enable_service_links: Some(false),
            security_context: Some(PodSecurityContext {
                fs_group: Some(STUDENT_UID),
                seccomp_profile: Some(SeccompProfile {
                    type_: "RuntimeDefault".into(),
                    ..Default::default()
                }),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// What an ended attempt's final-copy Job needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinalCopy {
    pub attempt: i64,
    /// The attempt's uid, which names the Job.
    pub uid: String,
    pub volume: String,
    pub daemon_image: String,
    /// The api's address (`http://<ip>:<port>`: no DNS).
    pub api: String,
    /// The build's `snapshot.exclude`, as a JSON list.
    pub snapshot_exclude: String,
}

/// An attempt's final-copy Job, by its uid (see [`volume_name`]).
pub fn final_job_name(attempt_uid: &str) -> String {
    format!("ws-final-{attempt_uid}")
}

fn final_labels(f: &FinalCopy) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("app".to_owned(), APP.to_owned()),
        (FINAL_LABEL.to_owned(), f.uid.clone()),
        (ATTEMPT_LABEL.to_owned(), f.attempt.to_string()),
    ])
}

/// The Job that takes an ended attempt's final copy when its daemon didn't:
/// the daemon's image (`pedagog-daemon final`), as the student (whose files
/// they are; no student code runs here), with the volume read-only and a
/// token of its own. Its pod isn't a session's: the controller leaves it be.
pub(crate) fn final_job(f: &FinalCopy) -> Job {
    let name = final_job_name(&f.uid);
    let container = Container {
        name: "final".into(),
        image: Some(f.daemon_image.clone()),
        image_pull_policy: Some("IfNotPresent".into()),
        args: Some(vec!["final".into(), WORKSPACE_DIR.into()]),
        env: Some(env(&[
            ("PEDAGOG_API".into(), f.api.clone()),
            (
                "PEDAGOG_TOKEN_FILE".into(),
                format!("{TOKEN_DIR}/{TOKEN_KEY}"),
            ),
            (
                "PEDAGOG_SNAPSHOT_EXCLUDE".into(),
                f.snapshot_exclude.clone(),
            ),
        ])),
        volume_mounts: Some(vec![
            VolumeMount {
                name: "workspace".into(),
                mount_path: WORKSPACE_DIR.into(),
                read_only: Some(true),
                ..Default::default()
            },
            VolumeMount {
                name: "token".into(),
                mount_path: TOKEN_DIR.into(),
                read_only: Some(true),
                ..Default::default()
            },
        ]),
        resources: Some(daemon_resources()),
        security_context: Some(hardened(STUDENT_UID)),
        ..Default::default()
    };
    let pod = PodSpec {
        containers: vec![container],
        volumes: Some(vec![
            Volume {
                name: "workspace".into(),
                persistent_volume_claim: Some(PersistentVolumeClaimVolumeSource {
                    claim_name: f.volume.clone(),
                    read_only: Some(true),
                }),
                ..Default::default()
            },
            Volume {
                name: "token".into(),
                secret: Some(SecretVolumeSource {
                    secret_name: Some(format!("{name}-token")),
                    default_mode: Some(0o440),
                    ..Default::default()
                }),
                ..Default::default()
            },
        ]),
        restart_policy: Some("Never".into()),
        automount_service_account_token: Some(false),
        enable_service_links: Some(false),
        security_context: Some(PodSecurityContext {
            fs_group: Some(STUDENT_UID),
            seccomp_profile: Some(SeccompProfile {
                type_: "RuntimeDefault".into(),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    };
    Job {
        metadata: ObjectMeta {
            name: Some(name),
            labels: Some(final_labels(f)),
            ..Default::default()
        },
        spec: Some(JobSpec {
            backoff_limit: Some(FINAL_TRIES),
            active_deadline_seconds: Some(FINAL_DEADLINE_SECS),
            ttl_seconds_after_finished: Some(FINAL_KEPT_SECS),
            template: PodTemplateSpec {
                metadata: Some(ObjectMeta {
                    labels: Some(final_labels(f)),
                    ..Default::default()
                }),
                spec: Some(pod),
            },
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// The final-copy Job's token, owned by the Job (so it goes with it).
pub(crate) fn final_token(f: &FinalCopy, job: &Job, token: &str) -> Secret {
    Secret {
        metadata: ObjectMeta {
            name: Some(format!("{}-token", final_job_name(&f.uid))),
            labels: Some(final_labels(f)),
            owner_references: Some(vec![OwnerReference {
                api_version: "batch/v1".into(),
                kind: "Job".into(),
                name: job.metadata.name.clone().unwrap_or_default(),
                uid: job.metadata.uid.clone().unwrap_or_default(),
                ..Default::default()
            }]),
            ..Default::default()
        },
        type_: Some("Opaque".into()),
        immutable: Some(true),
        string_data: Some(BTreeMap::from([(TOKEN_KEY.to_owned(), token.to_owned())])),
        ..Default::default()
    }
}

pub(crate) fn session_volume(name: &str, attempt: i64, size: &str) -> PersistentVolumeClaim {
    PersistentVolumeClaim {
        metadata: ObjectMeta {
            name: Some(name.to_owned()),
            labels: Some(BTreeMap::from([
                ("app".to_owned(), APP.to_owned()),
                (ATTEMPT_LABEL.to_owned(), attempt.to_string()),
            ])),
            ..Default::default()
        },
        spec: Some(PersistentVolumeClaimSpec {
            access_modes: Some(vec!["ReadWriteOnce".into()]),
            resources: Some(VolumeResourceRequirements {
                requests: Some(BTreeMap::from([(
                    "storage".to_owned(),
                    Quantity(size.to_owned()),
                )])),
                ..Default::default()
            }),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn owned_by(pod: &Pod) -> Vec<OwnerReference> {
    vec![OwnerReference {
        api_version: "v1".into(),
        kind: "Pod".into(),
        name: pod.metadata.name.clone().unwrap_or_default(),
        uid: pod.metadata.uid.clone().unwrap_or_default(),
        ..Default::default()
    }]
}

/// The session's token, for its daemon only (the pod waits for it to mount).
pub(crate) fn session_token(s: &SessionPod, pod: &Pod, token: &str) -> Secret {
    Secret {
        metadata: ObjectMeta {
            name: Some(token_name(s.session)),
            labels: Some(labels(s.session, s.attempt)),
            owner_references: Some(owned_by(pod)),
            ..Default::default()
        },
        type_: Some("Opaque".into()),
        immutable: Some(true),
        string_data: Some(BTreeMap::from([(TOKEN_KEY.to_owned(), token.to_owned())])),
        ..Default::default()
    }
}

pub(crate) fn session_service(s: &SessionPod, pod: &Pod) -> Service {
    Service {
        metadata: ObjectMeta {
            name: Some(pod_name(s.session)),
            labels: Some(labels(s.session, s.attempt)),
            owner_references: Some(owned_by(pod)),
            ..Default::default()
        },
        spec: Some(ServiceSpec {
            selector: Some(BTreeMap::from([(
                SESSION_LABEL.to_owned(),
                s.session.to_string(),
            )])),
            ports: Some(vec![ServicePort {
                port: 80,
                target_port: Some(IntOrString::String("http".into())),
                ..Default::default()
            }]),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn ingress_routes() -> ApiResource {
    ApiResource::from_gvk_with_plural(
        &GroupVersionKind::gvk("traefik.io", "v1alpha1", "IngressRoute"),
        "ingressroutes",
    )
}

/// The session's route: its host, through ForwardAuth, to its Service.
pub(crate) fn session_route(s: &SessionPod, pod: &Pod) -> DynamicObject {
    let mut route = DynamicObject::new(&pod_name(s.session), &ingress_routes());
    route.metadata.labels = Some(labels(s.session, s.attempt));
    route.metadata.owner_references = Some(owned_by(pod));
    route.data = json!({
        "spec": {
            "entryPoints": ["websecure"],
            "routes": [{
                "kind": "Rule",
                "match": format!("Host(`{}`)", s.host),
                "middlewares": [{"name": AUTH_MIDDLEWARE}],
                "services": [{"name": pod_name(s.session), "port": 80}],
            }],
            "tls": {"secretName": TLS_SECRET},
        }
    });
    route
}

fn pod_state(pod: &Pod) -> Option<PodState> {
    let session = pod
        .metadata
        .labels
        .as_ref()?
        .get(SESSION_LABEL)?
        .parse()
        .ok()?;
    let status = pod.status.as_ref();
    let ready = status
        .and_then(|s| s.conditions.as_ref())
        .is_some_and(|c| c.iter().any(|c| c.type_ == "Ready" && c.status == "True"));
    let phase = status.and_then(|s| s.phase.as_deref());
    Some(PodState {
        session,
        name: pod.metadata.name.clone()?,
        ready,
        over: matches!(phase, Some("Succeeded" | "Failed"))
            || pod.metadata.deletion_timestamp.is_some(),
        made_ms: pod
            .metadata
            .creation_timestamp
            .as_ref()
            .map(|t| t.0.as_millisecond()),
    })
}

/// Whether one more session of `size` (and its daemon) fits `quota`'s
/// requests and limits.
fn fits(quota: &ResourceQuota, size: &SessionSize) -> bool {
    let Some(status) = &quota.status else {
        return true;
    };
    let (Some(hard), used) = (&status.hard, status.used.clone().unwrap_or_default()) else {
        return true;
    };
    let [(cpu_request, cpu_limit), (memory_request, memory_limit)] = DAEMON_SIZE;
    let needs = [
        ("requests.cpu", &size.cpu_request, cpu_request),
        ("cpu", &size.cpu_request, cpu_request),
        ("limits.cpu", &size.cpu_limit, cpu_limit),
        ("requests.memory", &size.memory_request, memory_request),
        ("memory", &size.memory_request, memory_request),
        ("limits.memory", &size.memory_limit, memory_limit),
        ("pods", &"1".to_owned(), "0"),
        ("count/pods", &"1".to_owned(), "0"),
    ];
    needs.iter().all(|(key, need, daemon)| {
        let Some(limit) = hard.get(*key).and_then(|q| quantity(&q.0)) else {
            return true;
        };
        let in_use = used.get(*key).and_then(|q| quantity(&q.0)).unwrap_or(0.0);
        let daemon = quantity(daemon).unwrap_or(0.0);
        quantity(need).is_none_or(|need| in_use + need + daemon <= limit + 1e-9)
    })
}

/// The sessions namespace.
#[derive(Clone)]
pub struct Sessions {
    client: KubeClient,
}

impl Sessions {
    pub fn new(client: KubeClient) -> Self {
        Self { client }
    }

    fn routes(&self) -> Api<DynamicObject> {
        Api::namespaced_with(
            self.client.client.clone(),
            self.client.namespace(),
            &ingress_routes(),
        )
    }

    fn services(&self) -> Api<Service> {
        Api::namespaced(self.client.client.clone(), self.client.namespace())
    }

    fn volumes(&self) -> Api<PersistentVolumeClaim> {
        Api::namespaced(self.client.client.clone(), self.client.namespace())
    }

    /// Whether one more session of `size` fits every quota in the namespace.
    pub async fn fits(&self, size: &SessionSize) -> kube::Result<bool> {
        let quotas = self
            .client
            .resource_quotas()
            .list(&ListParams::default())
            .await?;
        Ok(quotas.items.iter().all(|q| fits(q, size)))
    }

    fn secrets(&self) -> Api<Secret> {
        Api::namespaced(self.client.client.clone(), self.client.namespace())
    }

    /// Make the attempt's volume (unless it exists, of `volume_size`), the
    /// session's pod, and its token Secret (holding `token`), Service and
    /// route.
    pub async fn create(&self, s: &SessionPod, volume_size: &str, token: &str) -> kube::Result<()> {
        if self.volumes().get_opt(&s.volume).await?.is_none() {
            self.volumes()
                .create(
                    &PostParams::default(),
                    &session_volume(&s.volume, s.attempt, volume_size),
                )
                .await?;
        }
        let pod = self
            .client
            .pods()
            .create(&PostParams::default(), &session_pod(s))
            .await?;
        self.secrets()
            .create(&PostParams::default(), &session_token(s, &pod, token))
            .await?;
        self.services()
            .create(&PostParams::default(), &session_service(s, &pod))
            .await?;
        self.routes()
            .create(&PostParams::default(), &session_route(s, &pod))
            .await?;
        Ok(())
    }

    /// Every session pod in the namespace.
    pub async fn pods(&self) -> kube::Result<Vec<PodState>> {
        let pods = self
            .client
            .pods()
            .list(&ListParams::default().labels(SESSION_LABEL))
            .await?;
        Ok(pods.items.iter().filter_map(pod_state).collect())
    }

    /// Whether the volume is there.
    pub async fn has_volume(&self, name: &str) -> kube::Result<bool> {
        Ok(self.volumes().get_opt(name).await?.is_some())
    }

    /// The attempts with a final-copy Job, running or finished (it's removed
    /// a while after it finishes).
    /// The attempt uids of the final-copy Jobs there are.
    pub async fn final_jobs(&self) -> kube::Result<Vec<String>> {
        let jobs = self
            .client
            .jobs()
            .list(&ListParams::default().labels(FINAL_LABEL))
            .await?;
        Ok(jobs
            .items
            .iter()
            .filter_map(|j| j.metadata.labels.as_ref()?.get(FINAL_LABEL).cloned())
            .collect())
    }

    /// Start the attempt's final-copy Job, with `token`.
    pub async fn create_final(&self, f: &FinalCopy, token: &str) -> kube::Result<()> {
        let job = self
            .client
            .jobs()
            .create(&PostParams::default(), &final_job(f))
            .await?;
        self.secrets()
            .create(&PostParams::default(), &final_token(f, &job, token))
            .await?;
        Ok(())
    }

    /// Delete an attempt's volume (once its final copy is stored). A pod
    /// still using it keeps it until that pod goes.
    pub async fn delete_volume(&self, name: &str) -> kube::Result<()> {
        match self.volumes().delete(name, &DeleteParams::default()).await {
            Err(kube::Error::Api(s)) if s.code == 404 => Ok(()),
            other => other.map(drop),
        }
    }

    /// Delete a session's pod (its Service and route go with it).
    pub async fn delete(&self, pod: &str) -> kube::Result<()> {
        let dp = DeleteParams {
            propagation_policy: Some(PropagationPolicy::Background),
            ..Default::default()
        };
        match self.client.pods().delete(pod, &dp).await {
            Err(kube::Error::Api(s)) if s.code == 404 => Ok(()),
            other => other.map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use k8s_openapi::api::core::v1::{PodCondition, PodStatus, ResourceQuotaStatus};

    fn request() -> SessionPod {
        SessionPod {
            session: 7,
            attempt: 3,
            image: "reg:5000/pedagog/assignments/ll:abc-session".into(),
            volume: volume_name("3"),
            host: "ll-a1b2.ws.localhost".into(),
            env: vec![("PEDAGOG_PARAM_TERMINAL".into(), "false".into())],
            size: SessionSize::default(),
            daemon_image: "reg:5000/pedagog/daemon:dev".into(),
            api: "http://10.96.0.9:8080".into(),
            snapshot_exclude: r#"["data/"]"#.into(),
            submission_dir: Some("src".into()),
        }
    }

    fn env_of(c: &Container) -> Vec<(String, String)> {
        c.env
            .clone()
            .unwrap_or_default()
            .into_iter()
            .map(|e| (e.name, e.value.unwrap()))
            .collect()
    }

    fn mounts_of(c: &Container) -> Vec<(String, bool)> {
        c.volume_mounts
            .iter()
            .flatten()
            .map(|m| (m.mount_path.clone(), m.read_only.unwrap_or(false)))
            .collect()
    }

    #[test]
    fn a_session_pod_is_hardened() {
        let pod = session_pod(&request());
        assert_eq!(pod.metadata.name.as_deref(), Some("ws-7"));
        assert_eq!(pod.metadata.labels.as_ref().unwrap()[SESSION_LABEL], "7");
        let spec = pod.spec.unwrap();
        assert_eq!(spec.automount_service_account_token, Some(false));
        assert_eq!(spec.enable_service_links, Some(false));
        let inits = spec.init_containers.clone().unwrap();
        let users: Vec<(&str, Option<i64>)> = inits
            .iter()
            .chain(&spec.containers)
            .map(|c| {
                let sc = c.security_context.as_ref().unwrap();
                assert_eq!(
                    (
                        sc.run_as_non_root,
                        sc.allow_privilege_escalation,
                        sc.capabilities.as_ref().unwrap().drop.as_deref()
                    ),
                    (Some(true), Some(false), Some(&["ALL".to_owned()][..])),
                    "{}",
                    c.name
                );
                (c.name.as_str(), sc.run_as_user)
            })
            .collect();
        assert_eq!(
            users,
            [
                ("refill", Some(1000)),
                ("starter", Some(1000)),
                ("tools", Some(DAEMON_UID)),
                ("workspace", Some(1000)),
                ("daemon", Some(DAEMON_UID)),
            ],
            "the daemon runs as its own user; refilled files are the student's"
        );
        assert_eq!(
            spec.volumes.unwrap()[0]
                .persistent_volume_claim
                .as_ref()
                .unwrap()
                .claim_name,
            "ws-attempt-3"
        );
        let workspace = &spec.containers[0];
        let limits = workspace.resources.clone().unwrap().limits.unwrap();
        assert_eq!(limits["memory"].0, "1536Mi");
        let daemon = spec.containers[1]
            .resources
            .clone()
            .unwrap()
            .requests
            .unwrap();
        assert_eq!(
            daemon["cpu"].0, "10m",
            "the daemon's own, not the session's"
        );
    }

    #[test]
    fn recorded_terminals_share_the_process_list_with_the_daemon() {
        let off = session_pod(&request()).spec.unwrap();
        assert_eq!(off.share_process_namespace, None);
        assert!(
            !env_of(&off.containers[1])
                .iter()
                .any(|(n, _)| n == RECORD_TERMINALS),
            "a platform without the param: nothing's recorded"
        );
        let mut on = request();
        on.env.push((RECORD_TERMINALS.into(), "true".into()));
        let spec = session_pod(&on).spec.unwrap();
        assert_eq!(spec.share_process_namespace, Some(true));
        assert!(env_of(&spec.containers[1]).contains(&(RECORD_TERMINALS.into(), "true".into())));
        assert!(
            env_of(&spec.containers[0]).contains(&(RECORD_TERMINALS.into(), "true".into())),
            "the start-up script reads it too"
        );
        let mut turned_off = request();
        turned_off
            .env
            .push((RECORD_TERMINALS.into(), "false".into()));
        let spec = session_pod(&turned_off).spec.unwrap();
        assert_eq!(spec.share_process_namespace, None);
        assert!(env_of(&spec.containers[1]).contains(&(RECORD_TERMINALS.into(), "false".into())));
    }

    #[test]
    fn only_the_daemon_holds_the_token_and_knows_the_api() {
        let pod = session_pod(&request());
        let spec = pod.spec.unwrap();
        let (workspace, daemon) = (&spec.containers[0], &spec.containers[1]);
        assert_eq!(
            (workspace.name.as_str(), daemon.name.as_str()),
            ("workspace", "daemon")
        );
        assert_eq!(
            workspace.command, None,
            "the image's entrypoint: code-server"
        );
        assert_eq!(
            env_of(workspace),
            [("PEDAGOG_PARAM_TERMINAL".to_owned(), "false".to_owned())],
            "student code gets its params only"
        );
        let told = env_of(daemon);
        assert!(told.contains(&("PEDAGOG_API".into(), "http://10.96.0.9:8080".into())));
        assert!(told.contains(&("PEDAGOG_SESSION".into(), "7".into())));
        assert!(told.contains(&("PEDAGOG_TOKEN_FILE".into(), "/var/run/pedagog/token".into())));
        assert_eq!(daemon.image.as_deref(), Some("reg:5000/pedagog/daemon:dev"));

        let token = spec
            .volumes
            .iter()
            .flatten()
            .find(|v| v.secret.is_some())
            .unwrap();
        assert_eq!(
            token.secret.as_ref().unwrap().secret_name.as_deref(),
            Some("ws-7-token")
        );
        let mounting: Vec<&str> = spec
            .init_containers
            .iter()
            .flatten()
            .chain(&spec.containers)
            .filter(|c| {
                c.volume_mounts
                    .iter()
                    .flatten()
                    .any(|m| m.name == token.name)
            })
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(
            mounting,
            ["refill", "daemon"],
            "the token's only in the daemon's container, and the refill's before any \
             student code runs"
        );
        assert_eq!(
            mounts_of(daemon),
            [
                (TOKEN_DIR.to_owned(), true),
                (WORKSPACE_DIR.to_owned(), true),
                (HISTORY_DIR.to_owned(), false)
            ],
            "the daemon reads the workspace and writes the history"
        );
        assert!(told.contains(&("PEDAGOG_SNAPSHOT_EXCLUDE".into(), r#"["data/"]"#.into())));
        assert!(told.contains(&("PEDAGOG_SUBMISSION_DIR".into(), "src".into())));
        assert_eq!(
            mounts_of(workspace),
            [
                (WORKSPACE_DIR.to_owned(), false),
                (TOOLS_DIR.to_owned(), true),
                (HISTORY_DIR.to_owned(), true)
            ],
            "the student may run the command and read the history, not change them"
        );
        let refill = &spec.init_containers.as_ref().unwrap()[0];
        assert_eq!(
            refill.args.clone().unwrap(),
            ["refill", WORKSPACE_DIR],
            "before the starter files, which fill only an empty volume"
        );
        assert!(env_of(refill).contains(&("PEDAGOG_API".into(), "http://10.96.0.9:8080".into())));
        let tools = &spec.init_containers.as_ref().unwrap()[2];
        assert_eq!(
            (tools.image.as_deref(), tools.args.clone()),
            (
                Some("reg:5000/pedagog/daemon:dev"),
                Some(vec!["install".to_owned(), TOOLS_DIR.to_owned()])
            )
        );
        assert_eq!(mounts_of(tools), [(TOOLS_DIR.to_owned(), false)]);
    }

    #[test]
    fn the_token_secret_goes_with_the_pod() {
        let mut pod = session_pod(&request());
        pod.metadata.uid = Some("uid-7".into());
        let secret = session_token(&request(), &pod, "s3cret");
        assert_eq!(secret.metadata.name.as_deref(), Some("ws-7-token"));
        assert_eq!(secret.string_data.unwrap()[TOKEN_KEY], "s3cret");
        assert_eq!(secret.immutable, Some(true));
        let owner = &secret.metadata.owner_references.unwrap()[0];
        assert_eq!((owner.kind.as_str(), owner.uid.as_str()), ("Pod", "uid-7"));
    }

    #[test]
    fn the_route_checks_each_request_and_goes_with_the_pod() {
        let mut pod = session_pod(&request());
        pod.metadata.uid = Some("uid-7".into());
        let route = session_route(&request(), &pod);
        let spec = &route.data["spec"];
        assert_eq!(spec["routes"][0]["match"], "Host(`ll-a1b2.ws.localhost`)");
        assert_eq!(spec["routes"][0]["middlewares"][0]["name"], AUTH_MIDDLEWARE);
        assert_eq!(spec["routes"][0]["services"][0]["name"], "ws-7");
        assert_eq!(spec["tls"]["secretName"], TLS_SECRET);
        let owner = &route.metadata.owner_references.unwrap()[0];
        assert_eq!((owner.kind.as_str(), owner.uid.as_str()), ("Pod", "uid-7"));
        let service = session_service(&request(), &pod);
        assert_eq!(
            service.spec.unwrap().selector.unwrap()[SESSION_LABEL],
            "7",
            "its own pod only"
        );
        assert_eq!(service.metadata.owner_references.unwrap()[0].name, "ws-7");
    }

    #[test]
    fn volumes_are_named_by_the_attempt_s_uid() {
        assert_eq!(
            volume_name("u0123456789abcde"),
            "ws-attempt-u0123456789abcde"
        );
        assert_eq!(
            volume_name("3"),
            "ws-attempt-3",
            "an attempt from before uids (its uid is its id) keeps its volume"
        );
    }

    #[test]
    fn a_final_copy_job_reads_the_volume_as_the_student_with_its_own_token() {
        let f = FinalCopy {
            attempt: 3,
            uid: "u0123456789abcde".into(),
            volume: volume_name("u0123456789abcde"),
            daemon_image: "reg:5000/pedagog/daemon:dev".into(),
            api: "http://10.96.0.9:8080".into(),
            snapshot_exclude: "[]".into(),
        };
        let mut job = final_job(&f);
        assert_eq!(
            job.metadata.name.as_deref(),
            Some("ws-final-u0123456789abcde")
        );
        let spec = job.spec.clone().unwrap();
        let labels = spec.template.metadata.unwrap().labels.unwrap();
        assert!(
            !labels.contains_key(SESSION_LABEL),
            "not a session's pod: the controller would delete it"
        );
        assert_eq!(
            (labels[FINAL_LABEL].as_str(), labels[ATTEMPT_LABEL].as_str()),
            ("u0123456789abcde", "3")
        );
        assert_eq!(spec.ttl_seconds_after_finished, Some(FINAL_KEPT_SECS));
        let pod = spec.template.spec.unwrap();
        assert_eq!(pod.restart_policy.as_deref(), Some("Never"));
        assert_eq!(pod.automount_service_account_token, Some(false));
        let c = &pod.containers[0];
        assert_eq!(c.args.clone().unwrap(), ["final", WORKSPACE_DIR]);
        assert_eq!(c.security_context.as_ref().unwrap().run_as_user, Some(1000));
        assert_eq!(
            mounts_of(c),
            [
                (WORKSPACE_DIR.to_owned(), true),
                (TOKEN_DIR.to_owned(), true)
            ]
        );
        let volumes = pod.volumes.unwrap();
        let claim = volumes[0].persistent_volume_claim.as_ref().unwrap();
        assert_eq!(
            (claim.claim_name.as_str(), claim.read_only),
            ("ws-attempt-u0123456789abcde", Some(true))
        );
        assert_eq!(
            volumes[1].secret.as_ref().unwrap().secret_name.as_deref(),
            Some("ws-final-u0123456789abcde-token")
        );
        job.metadata.uid = Some("uid-j".into());
        let token = final_token(&f, &job, "s3cret");
        assert_eq!(
            token.metadata.name.as_deref(),
            Some("ws-final-u0123456789abcde-token")
        );
        let owner = &token.metadata.owner_references.unwrap()[0];
        assert_eq!((owner.kind.as_str(), owner.uid.as_str()), ("Job", "uid-j"));
    }

    fn quota(hard: &[(&str, &str)], used: &[(&str, &str)]) -> ResourceQuota {
        let q = |l: &[(&str, &str)]| {
            l.iter()
                .map(|(k, v)| ((*k).to_owned(), Quantity((*v).to_owned())))
                .collect()
        };
        ResourceQuota {
            status: Some(ResourceQuotaStatus {
                hard: Some(q(hard)),
                used: Some(q(used)),
            }),
            ..Default::default()
        }
    }

    #[test]
    fn sessions_are_admitted_while_the_quota_has_room() {
        let hard = [("requests.cpu", "2"), ("limits.memory", "12Gi")];
        let size = SessionSize::default();
        assert!(fits(&quota(&hard, &[("requests.cpu", "1740m")]), &size));
        assert!(
            !fits(&quota(&hard, &[("requests.cpu", "1750m")]), &size),
            "250m and the daemon's 10m more won't fit"
        );
        assert!(
            !fits(&quota(&hard, &[("limits.memory", "11Gi")]), &size),
            "1.5Gi more won't fit"
        );
        assert!(fits(&ResourceQuota::default(), &size), "no status yet");
    }

    #[test]
    fn pods_read_as_ready_or_over() {
        let mut pod = session_pod(&request());
        assert_eq!(
            pod_state(&pod),
            Some(PodState {
                session: 7,
                name: "ws-7".into(),
                ready: false,
                over: false,
                made_ms: None,
            })
        );
        pod.status = Some(PodStatus {
            phase: Some("Running".into()),
            conditions: Some(vec![PodCondition {
                type_: "Ready".into(),
                status: "True".into(),
                ..Default::default()
            }]),
            ..Default::default()
        });
        assert!(pod_state(&pod).unwrap().ready);
        pod.status.as_mut().unwrap().phase = Some("Failed".into());
        assert!(pod_state(&pod).unwrap().over);
    }
}
