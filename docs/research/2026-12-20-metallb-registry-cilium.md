# Registry image pulls through MetalLB under Cilium

Date: 2026-12-20. Question ([#169]): under Cilium, do nodes still pull images from the
in-cluster registry through its MetalLB IP when the registry pod is on another node, given
the registry's ingress NetworkPolicy? Follows finding 3 and §4 of the
[Cilium host-rules research][prev], which inferred they may be dropped.

Legend: **[V]** verified against the cited primary source or by the spike;
**[I]** inferred (reasoned from sources, not tested).

---

## TL;DR

- **Yes, they are dropped.** A node pulling through the MetalLB IP gets a timeout when the
  registry pod is on another node. Pulls on the registry's own node still work, so the
  failure depends on where the registry pod lands. **[V]**
  - Cilium logs `drop (Policy denied) … identity remote-node->…` at the registry pod. **[V]**
  - Cause: the traffic reaches the pod as Cilium's `remote-node` identity. Our policy only
    allows two namespaces. Kubernetes NetworkPolicy always allows the pod's *own* node
    ([Kubernetes docs][k8s-np]), but not other nodes. **[V]**
- **Fix (the documented pattern): add a `CiliumNetworkPolicy` that allows
  `fromEntities: [host, remote-node]` on TCP 5000** next to the existing NetworkPolicy.
  This is Cilium's documented example for "access to/from all nodes in the cluster"
  ([layer3 docs][cilium-l3-nodes], [example][cilium-nodes-yaml]). **[V]**
  - With it, all three nodes pulled, including a real pod using the in-cluster name
    mirrored to the MetalLB IP, as SETUP.md sets up. Pods in other namespaces were still
    blocked. **[V]**
- **New finding: pushes from outside the cluster through the MetalLB IP are dropped too**,
  with or without the fix. They arrive as `world`. This breaks SETUP.md's
  `podman push <registry-ip>:5000/…` for the `jobs` and `api` images. **[V]**
  - `kubectl port-forward` to the registry Service worked with no policy change. **[V]**
  - Opening it to the LAN instead needs `externalTrafficPolicy: Local` plus a
    `fromCIDR` rule. That works too, but the registry has no auth. **[V]** This is a
    decision for the user (§4).
- Ruled out by the spike: `externalTrafficPolicy: Local` alone, and an `ipBlock` for the
  node subnet even with `policyCIDRMatchMode: nodes`. **[V]**

---

## 1. Setup

- How nodes pull today (SETUP.md Phase 4 and Phase 5, "Registry pulls"):
  - Each k3s node's `/etc/rancher/k3s/registries.yaml` sends both `<registry-ip>:5000`
    and `registry-service.pedagog-data.svc:5000` to `http://<registry-ip>:5000`.
    `<registry-ip>` is the MetalLB IP of `registry-service` (a `LoadBalancer` Service,
    `deploy/base/registry/service.yaml`). **[V]**
  - So containerd on a node opens a host-network connection to the MetalLB IP. kube-proxy
    on that same node DNATs it to the registry pod. MetalLB only answers ARP ("From
    there, kube-proxy spreads the traffic", [MetalLB layer 2][metallb-l2]). **[V]**
  - `deploy/base/registry/network-policy.yaml` allows TCP 5000 only from the
    `pedagog-system` and `pedagog-builds` namespaces. Its comment assumes node traffic is
    "typically not subject to CNI NetworkPolicy". **[V]**
- Spike: a throwaway kind cluster `cilium-metallb-spike` on its **own podman network**
  (`KIND_EXPERIMENTAL_PODMAN_NETWORK`, `10.89.2.0/24`). This kept MetalLB's ARP away from
  the shared `kind` network. It used its own kubeconfig file. **[V]**
  - Nodes: one control-plane and two workers.
  - The registry pod was pinned to `worker`. `worker2` and `control-plane` are the remote
    pullers.
  - MetalLB gave `registry-service` `10.89.2.200`, announced from `worker`.
- The shared `pedagog` cluster was untouched: it had 21 Running and 1 Completed pods
  before and after, and the current context stayed `kind-pedagog`. **[V]**

Versions (macOS arm64):

| Piece | Version |
| --- | --- |
| kind | v0.33.0 |
| podman | 6.2.1 client, 6.1.2 machine (applehv), VM kernel 7.1.10-200.fc44.aarch64 |
| Node image | `kindest/node:v1.36.4@sha256:099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed` (Kubernetes 1.36.4, containerd 2.3.4) |
| Cilium | 1.20.6 (Helm chart `oci://quay.io/cilium/charts/cilium`), VXLAN tunnel, kube-proxy kept |
| MetalLB | v0.14.9 (our `deploy/base/metallb`), L2 mode |
| Registry | `registry:2`, from `deploy/base/registry` |
| Helm | 3.19.0 (downloaded, checksum verified, not installed system-wide) |
| Test image | `busybox:1.37.0` (arm64), pushed as `spike/busybox:1` |

Cilium 1.20 is tested on Kubernetes 1.33–1.36 ([compatibility][cilium-k8s]). The Cilium
flags match the earlier spike and the planned prod setup (keep kube-proxy). **[V]**

Commands (`$SP` = a scratch dir; `R` = `deploy/base`):

```sh
# kind.yaml: name cilium-metallb-spike, disableDefaultCNI: true,
#   podSubnet 10.20.0.0/16, serviceSubnet 10.21.0.0/16,
#   containerd config_path = /etc/containerd/certs.d, nodes: control-plane, worker, worker
KIND_EXPERIMENTAL_PROVIDER=podman KIND_EXPERIMENTAL_PODMAN_NETWORK=cilium-metallb-spike \
  kind create cluster --config $SP/kind.yaml --kubeconfig $SP/kubeconfig \
  --image kindest/node:v1.36.4@sha256:099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed
export KUBECONFIG=$SP/kubeconfig
helm install cilium oci://quay.io/cilium/charts/cilium --version 1.20.6 \
  --kube-context kind-cilium-metallb-spike --namespace kube-system \
  --set image.pullPolicy=IfNotPresent --set ipam.mode=kubernetes \
  --set kubeProxyReplacement=false --set socketLB.enabled=false --set operator.replicas=1
kubectl apply -k deploy/base/metallb
kubectl apply -f pool.yaml   # IPAddressPool 10.89.2.200-10.89.2.210 + L2Advertisement
kubectl apply -f $R/namespaces/pedagog-{data,system,builds}.yaml -f $R/registry/service.yaml
kubectl apply -f registry-deployment.yaml   # ours, with emptyDir for the PVC, nodeName: …-worker
# push from outside the cluster (a container on the spike's podman network), before any policy
podman run --rm --network cilium-metallb-spike quay.io/skopeo/stable:v1.20.0 copy \
  --override-arch arm64 --dest-tls-verify=false \
  docker://docker.io/library/busybox:1.37.0 docker://10.89.2.200:5000/spike/busybox:1
# on every node: /etc/containerd/certs.d/10.89.2.200:5000/hosts.toml (server = http://10.89.2.200:5000)
# and, on worker2, the same for registry-service.pedagog-data.svc:5000 (SETUP.md's mirror)
kubectl apply -f $R/registry/network-policy.yaml
podman exec cilium-metallb-spike-worker2 crictl pull 10.89.2.200:5000/spike/busybox:1
kubectl -n kube-system exec <cilium pod on worker> -c cilium-agent -- cilium-dbg monitor --type drop
KIND_EXPERIMENTAL_PROVIDER=podman kind delete cluster --name cilium-metallb-spike --kubeconfig $SP/kubeconfig
podman network rm cilium-metallb-spike
```

## 2. Results

Each row tests `crictl pull` or `curl http://10.89.2.200:5000/v2/` from the given place.
The registry pod runs on `worker`. Each "+" row adds to "our NetworkPolicy only", not to
the row above it.

| Policy in place | worker2 (remote) | control-plane (remote) | worker (registry's node) | outside the cluster |
| --- | --- | --- | --- | --- |
| None (baseline) | pull OK | curl 200 | pull OK | push OK, curl 200 |
| Our NetworkPolicy only | **timeout** | **timeout** | pull OK | **timeout** |
| + `externalTrafficPolicy: Local` | timeout | timeout | 200 | timeout |
| + `policyCIDRMatchMode: nodes` and an `ipBlock` for the node subnet `10.89.2.0/24` | timeout | timeout | 200 | timeout |
| Same, `ipBlock` also covering the pod CIDR `10.20.0.0/16` | 200 | 200 | 200 | timeout |
| + CNP `fromCIDR: [10.89.2.0/24]`, eTP `Cluster` | timeout | timeout | 200 | timeout |
| + CNP `fromCIDR: [10.89.2.0/24]`, eTP `Local` | timeout | timeout | 200 | **200** |
| **+ CNP `fromEntities: [host, remote-node]`** (the fix) | **pull OK** | **pull OK** | pull OK | timeout |

All results are **[V]**. Other checks:

- **Drops under our NetworkPolicy:** Cilium on `worker` logged
  `drop (Policy denied) … identity remote-node->45249: 10.20.1.250:… -> 10.20.2.147:5000 tcp SYN`.
  **[V]**
  - The source is `worker2`'s `cilium_host` address, not its node IP. In VXLAN mode a
    node reaches remote pods through `cilium_host`
    (`ip route get` → `dev cilium_host src 10.20.1.250`). **[V]**
  - `control-plane` showed the same, from `10.20.0.40`.
- **Outside traffic** (eTP `Cluster`) was dropped as `identity world`, from `worker`'s own
  `cilium_host` address. kube-proxy's SNAT hides the client IP, so a `fromCIDR` for the
  LAN cannot match it. With eTP `Local` the client IP is kept, and `fromCIDR` matches.
  **[V]**
- **Real pod pull (the kubelet path):** a pod on `worker2` with image
  `registry-service.pedagog-data.svc:5000/spike/busybox:1` behaved as follows. **[V]**
  - Without the fix: `ErrImagePull … dial tcp 10.89.2.200:5000: i/o timeout`.
  - After the fix was applied: Running.
  - Re-tested with the image removed from the node first:
    `Successfully pulled … in 558ms`.
- **Pods, with the fix in place:** a pod in `pedagog-builds` reached the registry by
  ClusterIP and by MetalLB IP (200). A pod in another namespace timed out on both. The fix
  does not widen pod access. **[V]**
- **`kubectl port-forward -n pedagog-data svc/registry-service 15000:5000`**, with only our
  NetworkPolicy: `skopeo copy` pushed `spike/busybox:pf` through it, and `_catalog` listed
  the tag. **[V]**

## 3. Why

- The Kubernetes NetworkPolicy spec says "traffic to and from the node where a Pod is
  running is always allowed". It makes no such exception for other nodes
  ([Kubernetes NetworkPolicy][k8s-np]). **[V]**
  - Cilium implements this as `allow-localhost`: "Kubernetes will automatically allow all
    communication from the local host of all local endpoints" ([layer3][cilium-l3-host]).
    **[V]**
  - That is why only the registry's own node can pull.
- Cilium labels traffic from other nodes, and from host-network pods on them, as the
  `remote-node` entity ([layer3, entities][cilium-l3-entities]). **[V]**
  - A `networking.k8s.io/v1` NetworkPolicy cannot name entities.
  - Its `ipBlock` does not match node or pod IPs by default ([Cilium NetworkPolicy
    docs][cilium-np]). **[V]**
- **Why `externalTrafficPolicy: Local` does not help:** kube-proxy short-circuits
  "internally-originated external-destination traffic" to the cluster-wide chain
  ([kube-proxy v1.36.0 `proxier.go`][kp-short]). **[V]** A node pulling through the
  MetalLB IP is internal traffic, so it can still go to a remote pod. The spike confirmed
  this. **[V]**
- **Why `policyCIDRMatchMode: nodes` is not the fix** ([layer3, selecting nodes by
  CIDR][cilium-l3-cidr]):
  - It is beta, and the docs say leaving it off "is recommended for most deployments".
    **[V]**
  - In VXLAN mode the source is the remote node's `cilium_host` address, from the pod
    CIDR. It is not the node IP, so a node-subnet `ipBlock` misses it. The identity it
    got was `cidr:10.20.1.250/32, reserved:remote-node`. **[V]**
  - Covering the pod CIDR in the `ipBlock` does work, but it depends on the routing mode.
    In native routing the source would be the node IP. **[I]**
- **Why the fix should hold in prod:** the planned prod setup is k3s with Cilium in its
  default VXLAN mode and kube-proxy kept ([prior research §1–2][prev]). That is the mode
  tested here. **[V for the mode; I for the k3s nodes themselves]**
  - The `remote-node` identity does not depend on the routing mode or on KPR. Only the
    source IP changes. So `fromEntities` is the choice that survives a later change to
    either. **[I]**

## 4. Recommendation and open questions

- **Add to `deploy/base/registry/`** (the established pattern; verified):

  ```yaml
  apiVersion: cilium.io/v2
  kind: CiliumNetworkPolicy
  metadata:
    name: registry-node-pulls
    namespace: pedagog-data
  spec:
    endpointSelector:
      matchLabels:
        app: registry
    ingress:
      - fromEntities: [host, remote-node]
        toPorts:
          - ports:
              - port: "5000"
                protocol: TCP
  ```

  - `host` is redundant while `allow-localhost` is at its default. Pulls on the registry's
    own node worked without it. Listing it states the intent and keeps working under
    `--allow-localhost=policy`. **[V for default behaviour; I for `policy` mode]**
  - Replace the NetworkPolicy's comment about node traffic. Under Cilium, node traffic
    *is* subject to policy.
  - This needs Cilium's CRDs. Every cluster (prod and kind) runs Cilium per map
    [#166], so the base can carry it. A cluster without Cilium would fail to apply the
    base. **[I]**
- **Trade-off to accept or harden:** `remote-node` also covers host-network pods on every
  node ([layer3][cilium-l3-entities]). **[V]**
  - Examples are Cilium's agents and MetalLB's speakers.
  - The registry has no auth, so these can push as well as pull.
  - This matches what the old comment assumed before Cilium.
  - A Cilium L7 HTTP rule could limit nodes to `GET` and `HEAD`, but it needs Envoy.
    **[I, not tested]**
- **Pushing from the admin machine (SETUP.md's `podman push <registry-ip>:5000/…` for
  `jobs` and `api`) breaks under Cilium.** Options for the user:
  - A. **`kubectl port-forward`** to `svc/registry-service` and push to `localhost`. No
    policy change; the registry stays closed to the LAN. **[V]** The registry name in the
    image tag then differs from the one nodes pull.
    - A re-tag, or a `localhost:<port>` entry in the node mirrors, would be needed. **[I]**
  - B. **`externalTrafficPolicy: Local` on `registry-service`, plus a CNP `fromCIDR` for
    the admin subnet.** **[V]**
    - This reopens the unauthenticated registry to that subnet, as before Cilium.
    - MetalLB then announces only from the registry's node. **[I, MetalLB L2 behaviour
      with `Local`]**
  - C. Push from inside the cluster (a Job in `pedagog-builds` or `pedagog-system`), as
    Kaniko already does. **[I]**
- **kind dev cluster:** it is single-node, and `cargo xtask kind-deploy` points containerd
  at the registry's ClusterIP. Its pulls come from the registry's own node, so they are
  allowed even without the fix. **[I]** A multi-node kind cluster would need the CNP.
  Applying the base fixes that too.
- Not tested:
  - KPR or native routing.
  - Real k3s nodes. The planned kind rehearsal from map [#166] covers this.

## Sources

[#169]: https://github.com/pedagog-org/pedagog/issues/169
[#166]: https://github.com/pedagog-org/pedagog/issues/166
[prev]: https://github.com/pedagog-org/pedagog/blob/research/cilium-host-rules/docs/research/2026-12-19-cilium-host-rules.md
[cilium-l3-entities]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/security/policy/layer3.rst?plain=1#L189-L246
[cilium-l3-host]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/security/policy/layer3.rst?plain=1#L261-L273
[cilium-l3-nodes]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/security/policy/layer3.rst?plain=1#L275-L284
[cilium-l3-cidr]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/security/policy/layer3.rst?plain=1#L400-L433
[cilium-nodes-yaml]: https://github.com/cilium/cilium/blob/v1.20.6/examples/policies/l3/entities/nodes.yaml
[cilium-np]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/network/kubernetes/policy.rst?plain=1#L51
[cilium-k8s]: https://docs.cilium.io/en/stable/network/kubernetes/compatibility/
[k8s-np]: https://kubernetes.io/docs/concepts/services-networking/network-policies/
[kp-short]: https://github.com/kubernetes/kubernetes/blob/v1.36.0/pkg/proxy/iptables/proxier.go#L580-L583
[metallb-l2]: https://metallb.io/concepts/layer2/
[metallb-addons]: https://metallb.io/installation/network-addons/

- Cilium v1.20.6 docs:
  - [layer3: entities][cilium-l3-entities], [local host][cilium-l3-host],
    [all nodes][cilium-l3-nodes] with its [example policy][cilium-nodes-yaml], and
    [selecting nodes by CIDR][cilium-l3-cidr].
  - [Kubernetes NetworkPolicy under Cilium][cilium-np].
  - [Kubernetes compatibility][cilium-k8s].
- Kubernetes:
  - [NetworkPolicy concepts][k8s-np] (the node exception for the pod's own node).
  - [kube-proxy iptables `proxier.go` v1.36.0][kp-short] (the short-circuit for local
    traffic under `externalTrafficPolicy: Local`).
- MetalLB:
  - [Layer 2 concepts][metallb-l2].
  - [Network add-on compatibility][metallb-addons] (Cilium: "Yes").
- The spike, 2026-12-20: drop logs from `cilium-dbg monitor --type drop`,
  `cilium-dbg identity get`, `crictl`, `curl` and `skopeo` output.
- Repo: `deploy/base/registry/*.yaml`, `deploy/base/metallb/kustomization.yaml`,
  `docs/SETUP.md` (Phases 4–5), `crates/xtask/src/main.rs` (`registry_access`).
