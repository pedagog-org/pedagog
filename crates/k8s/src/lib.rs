//! Kubernetes client wrapper and Kaniko build orchestration.
//!
//! The only crate that touches `kube`/`k8s-openapi`. `build` owns image builds;
//! `validate` runs assignment validation Jobs (and the pod shape every test
//! run shares); `grade` runs grading Jobs and reports test-run capacity;
//! `sessions` makes workspace sessions' pods, volumes and routes; `registries`
//! runs enabled registries' interfaces.

use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::core::v1::{ConfigMap, Node, Pod, ResourceQuota};
use k8s_openapi::api::networking::v1::NetworkPolicy;
use kube::{Api, Client};
use pedagog_core::recipe::primitives::Target;

pub use kube::Error as KubeError;

pub mod build;
pub mod grade;
pub mod logs;
pub mod maintenance;
pub mod registries;
pub mod runs;
pub mod sessions;
pub mod validate;

/// Whether the API refused a request outright (a 4xx other than a conflict or
/// rate limit): retrying it won't help.
pub fn is_refusal(e: &kube::Error) -> bool {
    matches!(e, kube::Error::Api(status) if (400..500).contains(&status.code) && status.code != 409 && status.code != 429)
}

/// Local disk (ephemeral storage) a pod may use, as Kubernetes quantities
/// (`2Gi`, `256Mi`): requested for scheduling, and the limit over which the
/// kubelet evicts it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    pub request: String,
    pub limit: String,
}

/// Thin wrapper over [`kube::Client`] pinned to a namespace, shared by build/run.
#[derive(Clone)]
pub struct KubeClient {
    client: Client,
    namespace: String,
}

impl KubeClient {
    /// Connect using the ambient config (in-cluster service account, or kubeconfig in dev).
    pub async fn connect(namespace: impl Into<String>) -> kube::Result<Self> {
        Ok(Self {
            client: Client::try_default().await?,
            namespace: namespace.into(),
        })
    }

    /// The same connection, pinned to another namespace.
    pub fn in_namespace(&self, namespace: impl Into<String>) -> Self {
        Self {
            client: self.client.clone(),
            namespace: namespace.into(),
        }
    }

    pub fn namespace(&self) -> &str {
        &self.namespace
    }

    pub(crate) fn jobs(&self) -> Api<Job> {
        Api::namespaced(self.client.clone(), &self.namespace)
    }

    pub(crate) fn pods(&self) -> Api<Pod> {
        Api::namespaced(self.client.clone(), &self.namespace)
    }

    pub(crate) fn configmaps(&self) -> Api<ConfigMap> {
        Api::namespaced(self.client.clone(), &self.namespace)
    }

    pub(crate) fn resource_quotas(&self) -> Api<ResourceQuota> {
        Api::namespaced(self.client.clone(), &self.namespace)
    }

    pub(crate) fn network_policies(&self) -> Api<NetworkPolicy> {
        Api::namespaced(self.client.clone(), &self.namespace)
    }

    /// The targets the cluster's nodes run, from their `kubernetes.io/arch`
    /// labels (reading nodes is cluster-wide).
    pub async fn node_targets(&self) -> kube::Result<Vec<Target>> {
        let nodes = Api::<Node>::all(self.client.clone())
            .list(&Default::default())
            .await?;
        Ok(node_targets(nodes.items.iter().filter_map(|node| {
            node.metadata
                .labels
                .as_ref()?
                .get("kubernetes.io/arch")
                .map(String::as_str)
        })))
    }
}

/// Each target among these node architectures once, in `Target::ALL`'s
/// order; other architectures are left out.
pub fn node_targets<'a>(arches: impl IntoIterator<Item = &'a str>) -> Vec<Target> {
    let arches: Vec<&str> = arches.into_iter().collect();
    Target::ALL
        .into_iter()
        .filter(|t| arches.contains(&t.node_arch()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(code: u16) -> kube::Error {
        kube::Error::Api(
            kube::core::Status {
                code,
                ..Default::default()
            }
            .boxed(),
        )
    }

    #[test]
    fn nodes_name_their_targets_once() {
        assert_eq!(
            node_targets(["arm64", "arm64", "s390x"]),
            [Target::LinuxArm64]
        );
        assert_eq!(
            node_targets(["amd64", "arm64"]),
            [Target::LinuxArm64, Target::LinuxX64],
            "a mixed cluster"
        );
        assert!(node_targets([]).is_empty());
    }

    #[test]
    fn only_outright_refusals_are_permanent() {
        for code in [400, 403, 422] {
            assert!(is_refusal(&api(code)), "{code}");
        }
        for code in [409, 429, 500, 503] {
            assert!(!is_refusal(&api(code)), "{code}");
        }
    }
}
