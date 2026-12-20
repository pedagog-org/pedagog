//! Workspace sessions' objects in their namespace: each attempt's volume
//! (kept while the attempt is stopped), and each session's pod, Service and
//! IngressRoute. The Service and route are owned by the pod, so they go with
//! it. Pods are hardened, get no service account token or service links, and
//! (by the namespace's policies) no DNS: they're given the api's address.

use std::collections::BTreeMap;

use k8s_openapi::api::core::v1::{
    Capabilities, Container, ContainerPort, EnvVar, HTTPGetAction, PersistentVolumeClaim,
    PersistentVolumeClaimSpec, PersistentVolumeClaimVolumeSource, Pod, PodSecurityContext, PodSpec,
    Probe, ResourceQuota, ResourceRequirements, SeccompProfile, SecurityContext, Service,
    ServicePort, ServiceSpec, Volume, VolumeMount, VolumeResourceRequirements,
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
pub const WORKSPACE_DIR: &str = "/home/student/workspace";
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
    /// The workspace's environment: runtime params and the api's address.
    pub env: Vec<(String, String)>,
    pub size: SessionSize,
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

pub fn volume_name(attempt: i64) -> String {
    format!("ws-attempt-{attempt}")
}

fn labels(session: i64, attempt: i64) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("app".to_owned(), APP.to_owned()),
        (SESSION_LABEL.to_owned(), session.to_string()),
        (ATTEMPT_LABEL.to_owned(), attempt.to_string()),
    ])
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

/// A session's pod: an init container fills a fresh volume with the starter
/// files, then code-server (the image's entrypoint) serves the workspace.
pub(crate) fn session_pod(s: &SessionPod) -> Pod {
    let mount = VolumeMount {
        name: "workspace".into(),
        mount_path: WORKSPACE_DIR.into(),
        ..Default::default()
    };
    let quantities = |cpu: &str, memory: &str| {
        BTreeMap::from([
            ("cpu".to_owned(), Quantity(cpu.to_owned())),
            ("memory".to_owned(), Quantity(memory.to_owned())),
        ])
    };
    let resources = ResourceRequirements {
        requests: Some(quantities(&s.size.cpu_request, &s.size.memory_request)),
        limits: Some(quantities(&s.size.cpu_limit, &s.size.memory_limit)),
        ..Default::default()
    };
    let starter = Container {
        name: "starter".into(),
        image: Some(s.image.clone()),
        image_pull_policy: Some("IfNotPresent".into()),
        command: Some(vec!["/bin/sh".into(), "-c".into()]),
        args: Some(vec![format!(
            "if [ -d {STARTER_DIR} ] && [ -z \"$(ls -A {WORKSPACE_DIR})\" ]; then \
             cp -R {STARTER_DIR}/. {WORKSPACE_DIR}/; fi"
        )]),
        volume_mounts: Some(vec![mount.clone()]),
        resources: Some(resources.clone()),
        security_context: Some(hardened(STUDENT_UID)),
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
        env: Some(
            s.env
                .iter()
                .map(|(name, value)| EnvVar {
                    name: name.clone(),
                    value: Some(value.clone()),
                    ..Default::default()
                })
                .collect(),
        ),
        readiness_probe: Some(Probe {
            http_get: Some(HTTPGetAction {
                path: Some("/healthz".into()),
                port: IntOrString::String("http".into()),
                ..Default::default()
            }),
            period_seconds: Some(2),
            ..Default::default()
        }),
        volume_mounts: Some(vec![mount]),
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
            init_containers: Some(vec![starter]),
            containers: vec![workspace],
            volumes: Some(vec![Volume {
                name: "workspace".into(),
                persistent_volume_claim: Some(PersistentVolumeClaimVolumeSource {
                    claim_name: s.volume.clone(),
                    ..Default::default()
                }),
                ..Default::default()
            }]),
            restart_policy: Some("Always".into()),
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

/// Whether one more session of `size` fits `quota`'s requests and limits.
fn fits(quota: &ResourceQuota, size: &SessionSize) -> bool {
    let Some(status) = &quota.status else {
        return true;
    };
    let (Some(hard), used) = (&status.hard, status.used.clone().unwrap_or_default()) else {
        return true;
    };
    let needs = [
        ("requests.cpu", &size.cpu_request),
        ("cpu", &size.cpu_request),
        ("limits.cpu", &size.cpu_limit),
        ("requests.memory", &size.memory_request),
        ("memory", &size.memory_request),
        ("limits.memory", &size.memory_limit),
        ("pods", &"1".to_owned()),
        ("count/pods", &"1".to_owned()),
    ];
    needs.iter().all(|(key, need)| {
        let Some(limit) = hard.get(*key).and_then(|q| quantity(&q.0)) else {
            return true;
        };
        let in_use = used.get(*key).and_then(|q| quantity(&q.0)).unwrap_or(0.0);
        quantity(need).is_none_or(|need| in_use + need <= limit + 1e-9)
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

    /// Make the attempt's volume (unless it exists, of `volume_size`), the
    /// session's pod, and its Service and route.
    pub async fn create(&self, s: &SessionPod, volume_size: &str) -> kube::Result<()> {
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
            volume: volume_name(3),
            host: "ll-a1b2.ws.localhost".into(),
            env: vec![
                ("PEDAGOG_PARAM_TERMINAL".into(), "false".into()),
                ("PEDAGOG_API".into(), "http://10.96.0.9:8080".into()),
            ],
            size: SessionSize::default(),
        }
    }

    #[test]
    fn a_session_pod_is_hardened_and_told_the_api() {
        let pod = session_pod(&request());
        assert_eq!(pod.metadata.name.as_deref(), Some("ws-7"));
        assert_eq!(pod.metadata.labels.as_ref().unwrap()[SESSION_LABEL], "7");
        let spec = pod.spec.unwrap();
        assert_eq!(spec.automount_service_account_token, Some(false));
        assert_eq!(spec.enable_service_links, Some(false));
        let workspace = &spec.containers[0];
        assert_eq!(
            workspace.command, None,
            "the image's entrypoint: code-server"
        );
        let env: Vec<(String, String)> = workspace
            .env
            .clone()
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.value.unwrap()))
            .collect();
        assert!(env.contains(&("PEDAGOG_API".into(), "http://10.96.0.9:8080".into())));
        assert!(env.contains(&("PEDAGOG_PARAM_TERMINAL".into(), "false".into())));
        for c in spec.init_containers.unwrap().iter().chain(&spec.containers) {
            let sc = c.security_context.as_ref().unwrap();
            assert_eq!(
                (
                    sc.run_as_non_root,
                    sc.run_as_user,
                    sc.allow_privilege_escalation
                ),
                (Some(true), Some(1000), Some(false)),
                "{}",
                c.name
            );
            let mounts = c.volume_mounts.as_ref().unwrap();
            assert_eq!(mounts[0].mount_path, WORKSPACE_DIR);
        }
        assert_eq!(
            spec.volumes.unwrap()[0]
                .persistent_volume_claim
                .as_ref()
                .unwrap()
                .claim_name,
            "ws-attempt-3"
        );
        let limits = workspace.resources.clone().unwrap().limits.unwrap();
        assert_eq!(limits["memory"].0, "1536Mi");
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
        assert!(fits(&quota(&hard, &[("requests.cpu", "1750m")]), &size));
        assert!(
            !fits(&quota(&hard, &[("requests.cpu", "1800m")]), &size),
            "250m more won't fit"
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
