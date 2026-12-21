//! Registry interfaces in their namespace (`pedagog-registries`): a
//! Deployment and a Service per enabled registry. The Service is owned by the
//! Deployment, so deleting the Deployment removes both. The interface runs
//! `<entrypoint> listen` as the image's own non-root user, with a read-only
//! root filesystem and an `emptyDir` at `/tmp`. The namespace's policies
//! fence it: the manifests let the api and jobs in and DNS out, and jobs
//! applies [`internet_policy`] (with the instance's blocked ranges).

use std::collections::BTreeMap;

use k8s_openapi::api::apps::v1::{Deployment, DeploymentSpec};
use k8s_openapi::api::core::v1::{
    Capabilities, Container, ContainerPort, EmptyDirVolumeSource, EnvVar, HTTPGetAction, Pod,
    PodSecurityContext, PodSpec, PodTemplateSpec, Probe, ResourceRequirements, SeccompProfile,
    SecurityContext, Service, ServicePort, ServiceSpec, Volume, VolumeMount,
};
use k8s_openapi::api::networking::v1::{NetworkPolicy, NetworkPolicySpec};
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{LabelSelector, ObjectMeta, OwnerReference};
use k8s_openapi::apimachinery::pkg::util::intstr::IntOrString;
use kube::api::{Api, DeleteParams, ListParams, Patch, PatchParams, PropagationPolicy};

use crate::KubeClient;

/// Every registry object carries its registry's id.
pub const REGISTRY_LABEL: &str = "pedagog.io/registry";
const APP: &str = "pedagog-registry";
/// Where the interface listens (`PEDAGOG_LISTEN`), and the Service's port.
pub const PORT: i32 = 8080;
/// Each call's time limit in the interface (`PEDAGOG_CALL_DEADLINE`), in seconds.
const CALL_DEADLINE: &str = "15";
/// The interface's only writable folder.
const SCRATCH: &str = "/tmp";
const SCRATCH_SIZE: &str = "256Mi";
/// A rollout not done in this long has failed.
pub const PROGRESS_DEADLINE_SECS: i32 = 300;
const FIELD_MANAGER: &str = "pedagog-jobs";

/// The namespace's internet egress policy, which jobs applies.
pub const INTERNET_POLICY: &str = "to-internet";

/// Variables the interface is given by Pedagog, never by an admin.
pub const RESERVED_ENV_PREFIX: &str = "PEDAGOG_";

/// An enabled registry's interface, as it should run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interface {
    pub id: String,
    pub image: String,
    /// The admin's variables.
    pub env: Vec<(String, String)>,
}

/// How a registry's Deployment is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rollout {
    Progressing,
    /// Every replica runs the current spec and is ready.
    Done,
    Failed(String),
}

/// A registry's Deployment as the controller sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Running {
    pub id: String,
    pub name: String,
    pub image: Option<String>,
    /// Its whole environment, Pedagog's variables included.
    pub env: Vec<(String, String)>,
    pub rollout: Rollout,
}

impl Running {
    /// It runs `interface`'s image and variables.
    pub fn runs(&self, interface: &Interface) -> bool {
        self.image.as_deref() == Some(interface.image.as_str()) && self.env == env(interface)
    }
}

pub fn name(id: &str) -> String {
    format!("registry-{id}")
}

fn labels(id: &str) -> BTreeMap<String, String> {
    BTreeMap::from([
        ("app".to_owned(), APP.to_owned()),
        (REGISTRY_LABEL.to_owned(), id.to_owned()),
    ])
}

/// The admin's variables, then Pedagog's.
fn env(i: &Interface) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = i
        .env
        .iter()
        .filter(|(k, _)| !k.starts_with(RESERVED_ENV_PREFIX))
        .cloned()
        .collect();
    env.push(("PEDAGOG_LISTEN".into(), format!("0.0.0.0:{PORT}")));
    env.push(("PEDAGOG_CALL_DEADLINE".into(), CALL_DEADLINE.into()));
    env
}

fn quantities(cpu: &str, memory: &str) -> BTreeMap<String, Quantity> {
    BTreeMap::from([
        ("cpu".to_owned(), Quantity(cpu.to_owned())),
        ("memory".to_owned(), Quantity(memory.to_owned())),
    ])
}

pub(crate) fn deployment(i: &Interface) -> Deployment {
    let scratch = "scratch";
    let container = Container {
        name: "interface".into(),
        image: Some(i.image.clone()),
        // Digests don't change, and a local build can't be pulled.
        image_pull_policy: Some("IfNotPresent".into()),
        args: Some(vec!["listen".into()]),
        env: Some(
            env(i)
                .into_iter()
                .map(|(name, value)| EnvVar {
                    name,
                    value: Some(value),
                    ..Default::default()
                })
                .collect(),
        ),
        ports: Some(vec![ContainerPort {
            name: Some("http".into()),
            container_port: PORT,
            ..Default::default()
        }]),
        readiness_probe: Some(Probe {
            http_get: Some(HTTPGetAction {
                path: Some("/ready".into()),
                port: IntOrString::String("http".into()),
                ..Default::default()
            }),
            period_seconds: Some(5),
            ..Default::default()
        }),
        resources: Some(ResourceRequirements {
            requests: Some(quantities("50m", "64Mi")),
            limits: Some(quantities("500m", "256Mi")),
            ..Default::default()
        }),
        security_context: Some(SecurityContext {
            run_as_non_root: Some(true),
            read_only_root_filesystem: Some(true),
            allow_privilege_escalation: Some(false),
            capabilities: Some(Capabilities {
                drop: Some(vec!["ALL".into()]),
                ..Default::default()
            }),
            ..Default::default()
        }),
        volume_mounts: Some(vec![VolumeMount {
            name: scratch.into(),
            mount_path: SCRATCH.into(),
            ..Default::default()
        }]),
        ..Default::default()
    };
    Deployment {
        metadata: ObjectMeta {
            name: Some(name(&i.id)),
            labels: Some(labels(&i.id)),
            ..Default::default()
        },
        spec: Some(DeploymentSpec {
            replicas: Some(1),
            revision_history_limit: Some(2),
            progress_deadline_seconds: Some(PROGRESS_DEADLINE_SECS),
            selector: LabelSelector {
                match_labels: Some(BTreeMap::from([(REGISTRY_LABEL.to_owned(), i.id.clone())])),
                ..Default::default()
            },
            template: PodTemplateSpec {
                metadata: Some(ObjectMeta {
                    labels: Some(labels(&i.id)),
                    ..Default::default()
                }),
                spec: Some(PodSpec {
                    containers: vec![container],
                    volumes: Some(vec![Volume {
                        name: scratch.into(),
                        empty_dir: Some(EmptyDirVolumeSource {
                            size_limit: Some(Quantity(SCRATCH_SIZE.into())),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }]),
                    automount_service_account_token: Some(false),
                    enable_service_links: Some(false),
                    security_context: Some(PodSecurityContext {
                        run_as_non_root: Some(true),
                        seccomp_profile: Some(SeccompProfile {
                            type_: "RuntimeDefault".into(),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                }),
            },
            ..Default::default()
        }),
        ..Default::default()
    }
}

pub(crate) fn service(id: &str, owner: &Deployment) -> Service {
    Service {
        metadata: ObjectMeta {
            name: Some(name(id)),
            labels: Some(labels(id)),
            owner_references: Some(vec![OwnerReference {
                api_version: "apps/v1".into(),
                kind: "Deployment".into(),
                name: owner.metadata.name.clone().unwrap_or_default(),
                uid: owner.metadata.uid.clone().unwrap_or_default(),
                ..Default::default()
            }]),
            ..Default::default()
        },
        spec: Some(ServiceSpec {
            selector: Some(BTreeMap::from([(REGISTRY_LABEL.to_owned(), id.to_owned())])),
            ports: Some(vec![ServicePort {
                name: Some("http".into()),
                port: PORT,
                target_port: Some(IntOrString::String("http".into())),
                ..Default::default()
            }]),
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// Every interface may reach any public address, never the private ranges
/// or `blocked` (`PEDAGOG_BLOCKED_CIDRS`), as for test runs with
/// `mode: allow`. Host rules wait for Cilium.
pub fn internet_policy(blocked: &[String]) -> NetworkPolicy {
    NetworkPolicy {
        metadata: ObjectMeta {
            name: Some(INTERNET_POLICY.into()),
            labels: Some(BTreeMap::from([("app".to_owned(), APP.to_owned())])),
            ..Default::default()
        },
        spec: Some(NetworkPolicySpec {
            pod_selector: Some(LabelSelector::default()),
            policy_types: Some(vec!["Egress".into()]),
            egress: Some(vec![crate::validate::internet(blocked)]),
            ingress: None,
        }),
    }
}

/// Why a pod of the current spec won't come up, if it won't by itself.
fn stuck(pod: &Pod, image: &str) -> Option<String> {
    let statuses = pod.status.as_ref()?.container_statuses.as_ref()?;
    statuses.iter().find_map(|c| {
        if c.image != image && !c.image.ends_with(image) {
            return None;
        }
        let waiting = c.state.as_ref()?.waiting.as_ref()?;
        let message = waiting.message.clone().unwrap_or_default();
        match waiting.reason.as_deref()? {
            // ErrImagePull is often passing; its back-off means it was tried again.
            "ImagePullBackOff" | "InvalidImageName" | "ErrImageNeverPull" => {
                Some(format!("its image can't be pulled: {message}"))
            }
            "CrashLoopBackOff" => {
                let code = c
                    .last_state
                    .as_ref()
                    .and_then(|s| s.terminated.as_ref())
                    .map(|t| format!(" (exit code {})", t.exit_code))
                    .unwrap_or_default();
                Some(format!("its interface keeps crashing{code}"))
            }
            "CreateContainerConfigError" | "CreateContainerError" => {
                Some(format!("its container can't start: {message}"))
            }
            _ => None,
        }
    })
}

/// How `deployment` is doing, with its `pods` for why it's stuck.
fn rollout(deployment: &Deployment, pods: &[Pod]) -> Rollout {
    let status = deployment.status.clone().unwrap_or_default();
    let want = deployment
        .spec
        .as_ref()
        .and_then(|s| s.replicas)
        .unwrap_or(1);
    let observed = status.observed_generation >= deployment.metadata.generation;
    let count = |n: Option<i32>| n.unwrap_or(0);
    if observed
        && count(status.updated_replicas) == want
        && count(status.available_replicas) == want
        && count(status.replicas) == want
    {
        return Rollout::Done;
    }
    let image = image_of(deployment).unwrap_or_default();
    if let Some(why) = pods.iter().find_map(|p| stuck(p, &image)) {
        return Rollout::Failed(why);
    }
    let timed_out = status.conditions.iter().flatten().any(|c| {
        c.type_ == "Progressing"
            && c.status == "False"
            && c.reason.as_deref() == Some("ProgressDeadlineExceeded")
    });
    if timed_out {
        return Rollout::Failed(format!(
            "its interface wasn't ready within {} minutes",
            PROGRESS_DEADLINE_SECS / 60
        ));
    }
    Rollout::Progressing
}

fn container(deployment: &Deployment) -> Option<&Container> {
    deployment
        .spec
        .as_ref()?
        .template
        .spec
        .as_ref()?
        .containers
        .first()
}

fn image_of(deployment: &Deployment) -> Option<String> {
    container(deployment)?.image.clone()
}

fn running(deployment: &Deployment, pods: &[Pod]) -> Option<Running> {
    let id = deployment.metadata.labels.as_ref()?.get(REGISTRY_LABEL)?;
    let mine: Vec<Pod> = pods
        .iter()
        .filter(|p| {
            p.metadata
                .labels
                .as_ref()
                .and_then(|l| l.get(REGISTRY_LABEL))
                == Some(id)
        })
        .cloned()
        .collect();
    let env = container(deployment)
        .and_then(|c| c.env.as_ref())
        .map(|env| {
            env.iter()
                .map(|e| (e.name.clone(), e.value.clone().unwrap_or_default()))
                .collect()
        })
        .unwrap_or_default();
    Some(Running {
        id: id.clone(),
        name: deployment.metadata.name.clone()?,
        image: image_of(deployment),
        env,
        rollout: rollout(deployment, &mine),
    })
}

/// The registries namespace.
#[derive(Clone)]
pub struct Registries {
    client: KubeClient,
}

impl Registries {
    pub fn new(client: KubeClient) -> Self {
        Self { client }
    }

    /// What the cluster's nodes run, for warnings about locks without it.
    pub async fn node_targets(
        &self,
    ) -> kube::Result<Vec<pedagog_core::recipe::primitives::Target>> {
        self.client.node_targets().await
    }

    fn deployments(&self) -> Api<Deployment> {
        Api::namespaced(self.client.client.clone(), self.client.namespace())
    }

    fn services(&self) -> Api<Service> {
        Api::namespaced(self.client.client.clone(), self.client.namespace())
    }

    /// Where a registry's interface answers, inside the cluster.
    pub fn url(&self, id: &str) -> String {
        format!("http://{}.{}.svc:{PORT}", name(id), self.client.namespace())
    }

    /// Every registry's Deployment in the namespace.
    pub async fn running(&self) -> kube::Result<Vec<Running>> {
        let by_label = ListParams::default().labels(REGISTRY_LABEL);
        let deployments = self.deployments().list(&by_label).await?;
        let pods = self.client.pods().list(&by_label).await?;
        Ok(deployments
            .items
            .iter()
            .filter_map(|d| running(d, &pods.items))
            .collect())
    }

    /// Make or update a registry's Deployment, and its Service.
    pub async fn apply(&self, interface: &Interface) -> kube::Result<()> {
        let params = PatchParams::apply(FIELD_MANAGER).force();
        let deployment = self
            .deployments()
            .patch(
                &name(&interface.id),
                &params,
                &Patch::Apply(deployment(interface)),
            )
            .await?;
        self.services()
            .patch(
                &name(&interface.id),
                &params,
                &Patch::Apply(service(&interface.id, &deployment)),
            )
            .await?;
        Ok(())
    }

    /// Install (or update) the namespace's internet egress policy.
    pub async fn apply_fence(&self, blocked: &[String]) -> kube::Result<()> {
        self.client
            .network_policies()
            .patch(
                INTERNET_POLICY,
                &PatchParams::apply(FIELD_MANAGER).force(),
                &Patch::Apply(internet_policy(blocked)),
            )
            .await
            .map(drop)
    }

    /// Delete a registry's Deployment (its Service and pods go with it).
    pub async fn delete(&self, name: &str) -> kube::Result<()> {
        let dp = DeleteParams {
            propagation_policy: Some(PropagationPolicy::Background),
            ..Default::default()
        };
        match self.deployments().delete(name, &dp).await {
            Err(kube::Error::Api(s)) if s.code == 404 => Ok(()),
            other => other.map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use k8s_openapi::api::apps::v1::{DeploymentCondition, DeploymentStatus};
    use k8s_openapi::api::core::v1::{
        ContainerState, ContainerStateTerminated, ContainerStateWaiting, ContainerStatus, PodStatus,
    };

    fn interface() -> Interface {
        Interface {
            id: "open-vsx".into(),
            image: "ghcr.io/pedagog-org/registry-open-vsx:0.1.0@sha256:aa".into(),
            env: vec![
                ("OPEN_VSX_URL".into(), "http://replay".into()),
                ("PEDAGOG_LISTEN".into(), "0.0.0.0:1".into()),
            ],
        }
    }

    #[test]
    fn an_interface_listens_fenced_in() {
        let d = deployment(&interface());
        assert_eq!(d.metadata.name.as_deref(), Some("registry-open-vsx"));
        let spec = d.spec.unwrap();
        let pod = spec.template.spec.unwrap();
        assert_eq!(pod.automount_service_account_token, Some(false));
        assert_eq!(pod.enable_service_links, Some(false));
        let c = &pod.containers[0];
        assert_eq!(c.args.as_deref(), Some(&["listen".to_owned()][..]));
        assert_eq!(c.command, None, "the image's entrypoint is the interface");
        let env: Vec<(String, String)> = c
            .env
            .clone()
            .unwrap()
            .into_iter()
            .map(|e| (e.name, e.value.unwrap()))
            .collect();
        assert_eq!(
            env,
            [
                ("OPEN_VSX_URL".to_owned(), "http://replay".to_owned()),
                ("PEDAGOG_LISTEN".to_owned(), "0.0.0.0:8080".to_owned()),
                ("PEDAGOG_CALL_DEADLINE".to_owned(), "15".to_owned()),
            ],
            "Pedagog's own variables can't be overridden"
        );
        let sc = c.security_context.clone().unwrap();
        assert_eq!(
            (
                sc.run_as_non_root,
                sc.read_only_root_filesystem,
                sc.allow_privilege_escalation
            ),
            (Some(true), Some(true), Some(false))
        );
        assert_eq!(c.volume_mounts.as_ref().unwrap()[0].mount_path, "/tmp");
        assert!(pod.volumes.unwrap()[0].empty_dir.is_some());
        let probe = c.readiness_probe.clone().unwrap().http_get.unwrap();
        assert_eq!(probe.path.as_deref(), Some("/ready"));
        let limits = c.resources.clone().unwrap().limits.unwrap();
        assert_eq!(
            (limits["cpu"].0.as_str(), limits["memory"].0.as_str()),
            ("500m", "256Mi")
        );
    }

    fn excepted(policy: &NetworkPolicy) -> Vec<(String, Vec<String>)> {
        let spec = policy.spec.clone().unwrap();
        assert_eq!(
            spec.policy_types.as_deref(),
            Some(&["Egress".to_owned()][..])
        );
        assert_eq!(
            spec.pod_selector,
            Some(LabelSelector::default()),
            "every pod"
        );
        let rules = spec.egress.unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].ports, None, "any port");
        rules[0]
            .to
            .clone()
            .unwrap()
            .into_iter()
            .map(|p| {
                let block = p.ip_block.unwrap();
                (block.cidr, block.except.unwrap())
            })
            .collect()
    }

    #[test]
    fn interfaces_reach_only_public_addresses() {
        let policy = internet_policy(&[]);
        assert_eq!(policy.metadata.name.as_deref(), Some(INTERNET_POLICY));
        assert_eq!(
            excepted(&policy),
            [
                (
                    "0.0.0.0/0".to_owned(),
                    [
                        "10.0.0.0/8",
                        "172.16.0.0/12",
                        "192.168.0.0/16",
                        "100.64.0.0/10",
                        "169.254.0.0/16"
                    ]
                    .map(str::to_owned)
                    .to_vec()
                ),
                (
                    "::/0".to_owned(),
                    ["fc00::/7", "fe80::/10"].map(str::to_owned).to_vec()
                ),
            ]
        );
    }

    #[test]
    fn the_instances_blocked_ranges_are_fenced_off_too() {
        let blocked = ["203.0.113.0/24", "2001:db8::/32", "10.0.0.0/8"].map(str::to_owned);
        let [(_, v4), (_, v6)] = excepted(&internet_policy(&blocked)).try_into().unwrap();
        assert_eq!(v4.len(), 6, "a private range isn't listed twice");
        assert_eq!(v4.last().map(String::as_str), Some("203.0.113.0/24"));
        assert_eq!(v6, ["fc00::/7", "fe80::/10", "2001:db8::/32"]);
    }

    #[test]
    fn the_service_goes_with_the_deployment() {
        let mut d = deployment(&interface());
        d.metadata.uid = Some("uid-1".into());
        let s = service("open-vsx", &d);
        let owner = &s.metadata.owner_references.unwrap()[0];
        assert_eq!(
            (owner.kind.as_str(), owner.name.as_str(), owner.uid.as_str()),
            ("Deployment", "registry-open-vsx", "uid-1")
        );
        let spec = s.spec.unwrap();
        assert_eq!(spec.selector.unwrap()[REGISTRY_LABEL], "open-vsx");
        assert_eq!(spec.ports.unwrap()[0].port, PORT);
    }

    fn status(generation: i64, observed: i64, updated: i32, available: i32) -> Deployment {
        let mut d = deployment(&interface());
        d.metadata.generation = Some(generation);
        d.status = Some(DeploymentStatus {
            observed_generation: Some(observed),
            replicas: Some(1),
            updated_replicas: Some(updated),
            available_replicas: Some(available),
            ..Default::default()
        });
        d
    }

    fn waiting(image: &str, reason: &str, exit: Option<i32>) -> Pod {
        Pod {
            status: Some(PodStatus {
                container_statuses: Some(vec![ContainerStatus {
                    image: image.into(),
                    state: Some(ContainerState {
                        waiting: Some(ContainerStateWaiting {
                            reason: Some(reason.into()),
                            message: Some("not found".into()),
                        }),
                        ..Default::default()
                    }),
                    last_state: exit.map(|exit_code| ContainerState {
                        terminated: Some(ContainerStateTerminated {
                            exit_code,
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    ..Default::default()
                }]),
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn a_rollout_is_done_when_the_current_spec_is_available() {
        assert_eq!(rollout(&status(2, 2, 1, 1), &[]), Rollout::Done);
        assert_eq!(
            rollout(&status(2, 1, 1, 1), &[]),
            Rollout::Progressing,
            "the new spec isn't seen yet"
        );
        assert_eq!(rollout(&status(2, 2, 1, 0), &[]), Rollout::Progressing);
    }

    #[test]
    fn a_rollout_fails_with_why() {
        let image = interface().image;
        let d = status(1, 1, 1, 0);
        assert_eq!(
            rollout(&d, &[waiting(&image, "ImagePullBackOff", None)]),
            Rollout::Failed("its image can't be pulled: not found".into())
        );
        assert_eq!(
            rollout(&d, &[waiting(&image, "CrashLoopBackOff", Some(1))]),
            Rollout::Failed("its interface keeps crashing (exit code 1)".into())
        );
        assert_eq!(
            rollout(&d, &[waiting(&image, "ErrImagePull", None)]),
            Rollout::Progressing,
            "tried once"
        );
        assert_eq!(
            rollout(&d, &[waiting("other:1", "CrashLoopBackOff", None)]),
            Rollout::Progressing,
            "an older spec's pod"
        );
        let mut late = d.clone();
        late.status.as_mut().unwrap().conditions = Some(vec![DeploymentCondition {
            type_: "Progressing".into(),
            status: "False".into(),
            reason: Some("ProgressDeadlineExceeded".into()),
            ..Default::default()
        }]);
        assert_eq!(
            rollout(&late, &[]),
            Rollout::Failed("its interface wasn't ready within 5 minutes".into())
        );
    }

    #[test]
    fn a_deployment_runs_an_interface_or_not() {
        let i = interface();
        let r = running(&status(1, 1, 1, 1), &[]).unwrap();
        assert_eq!(
            (r.id.as_str(), r.name.as_str()),
            ("open-vsx", "registry-open-vsx")
        );
        assert!(r.runs(&i));
        let mut other = i.clone();
        other.env.pop();
        assert!(r.runs(&other), "a reserved variable is dropped either way");
        other.env.clear();
        assert!(!r.runs(&other));
        other = i.clone();
        other.image = "localhost/registry-open-vsx:dev".into();
        assert!(!r.runs(&other));
    }
}
