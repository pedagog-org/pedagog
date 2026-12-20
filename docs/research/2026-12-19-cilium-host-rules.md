# Cilium host-name (FQDN) egress rules: risk check

Date: 2026-12-19. Scope: risks of using Cilium `toFQDNs` policies for student workspace
sessions, image builds and labs, on k3s (Raspberry Pi, arm64) and kind (podman, macOS
arm64). The decision to use Cilium is not re-opened here.

Legend: **[V]** verified against the cited primary source or by the spike;
**[I]** inferred (reasoned from sources, not tested).

Current versions at time of writing:

- Cilium stable: v1.20.6, v1.19.12 and v1.18.18 (all 2026-12-17). The last three minors
  are maintained ([README, Stable Releases][cilium-readme]). v1.21 is in pre-release
  (v1.21.0-pre.5, 2026-12-03), so 1.18 goes end-of-life when 1.21 ships. **[V]**
- Raspberry Pi OS (trixie) stock kernel: `6.18.65+rpt` (`linux-image-rpi-v8` for the Pi 4,
  `linux-image-rpi-2712` for the Pi 5), from `archive.raspberrypi.com/debian`. **[V]**

---

## TL;DR: one blocker, with ways around it

- **Blocker: stock Raspberry Pi OS kernels cannot run current Cilium.** **[V]**
  - Cilium lists `CONFIG_DEBUG_INFO_BTF=y` as a base requirement ([system requirements][cilium-sysreq]).
  - The current stock kernels, both `rpi-v8` and `rpi-2712` 6.18.65, have no
    `CONFIG_DEBUG_INFO_BTF` and no `CONFIG_DEBUG_INFO`. I checked `/boot/config-*`
    extracted from the `.deb` packages, plus `bcm2711_defconfig` and `bcm2712_defconfig`
    on `rpi-6.12.y` and `rpi-6.18.y`.
  - Cilium 1.20.2+ and 1.19.8+ fail on these kernels. The agent loops on
    `no BTF found for kernel version 6.18.x+rpt-rpi-2712` and no new pod gets
    networking, while the agent still reports itself Ready
    ([cilium#48778][c48778], [cilium#47718][c47718]).
  - Upstream closed this as **won't fix** on 2026-12-18 and says BTF is a hard
    requirement from now on.
  - The Raspberry Pi kernel issue asking for BTF is still open
    ([raspberrypi/linux#6622][rpi6622]). The maintainers' concern is kernel size.
- **Ways around it** (pick one; see §1):
  - A. Run **Ubuntu Server 24.04 LTS** on the Pis. Its `linux-raspi` kernel has
    `CONFIG_DEBUG_INFO_BTF=y`, 4K pages and 48-bit VA (I checked `6.8.0-1068-raspi`). **[V]**
  - B. Build our own Raspberry Pi OS kernel with `DEBUG_INFO` and `DEBUG_INFO_BTF`.
    We would then have to maintain a kernel.
  - C. Generate a BTF file out of band and place it where Cilium looks for one. This is a
    community hack that must match the exact kernel build and is redone on every kernel
    update.
  - D. Pin Cilium 1.18.x, which users report works on stock kernels. It goes end-of-life
    soon, and it is only tested up to Kubernetes 1.33.
- Spike on kind (podman, macOS arm64): **it worked.** `pip download six` succeeded and
  `curl https://example.com` was blocked; details in §3. **[V]**
- Other findings that matter for the design:
  1. A host rule allows a **whole CDN IP**, not just the host name. Other sites on the same
     IPs are reachable. In the spike, `www.python.org` was reachable through a pypi.org
     IP. **[V]** A `serverNames` (TLS SNI) rule closes this gap **[V]**, but it needs
     Envoy, and Envoy crashes on the Pi 4's stock kernel **[V, from issue]**.
  2. Our standard DNS NetworkPolicy (`validate-base`) **widens** a Cilium DNS name
     allow-list to allow-all. Lookups still go through the proxy, so learning host names
     still works. **[V]**
  3. With Cilium, the registry's ingress NetworkPolicy may **drop image pulls** that a node
     makes through the MetalLB IP when the registry pod is on another node. **[I]**
  4. Today, any pod with DNS access can tunnel data out through DNS queries; this is
     true before Cilium too. A Cilium DNS name allow-list can close it. **[V for the fix]**

---

## 1. Kernel requirements vs Raspberry Pi OS kernels

Source of requirements: [Cilium system requirements][cilium-sysreq] (v1.20.6 docs).
Kernel configs: `/boot/config-6.18.65+rpt-rpi-v8` and `/boot/config-6.18.65+rpt-rpi-2712`,
extracted from `linux-image-6.18.65+rpt-rpi-{v8,2712}_6.18.65-1+rpt1_arm64.deb` from
`archive.raspberrypi.com/debian` (trixie). The defconfigs on GitHub only list values that
differ from the defaults, so the built `/boot/config` is the authoritative source.

- Minimum kernel: 5.10 or newer **[V]**. The stock 6.18 kernels qualify.

| Option (Cilium requirement) | rpi-v8 (Pi 4) | rpi-2712 (Pi 5) | Ubuntu 24.04 raspi |
| --- | --- | --- | --- |
| BPF, BPF_SYSCALL, BPF_JIT, BPF_EVENTS | y | y | — |
| NET_CLS_BPF, NET_CLS_ACT | y | y | — |
| NET_SCH_INGRESS | m | m | — |
| CGROUPS, CGROUP_BPF, PERF_EVENTS, SCHEDSTATS, CRYPTO_SHA1 | y | y | — |
| **DEBUG_INFO_BTF** | **not set** | **not set** | **y** |
| iptables masquerade: NETFILTER_XT_SET, IP_SET, IP_SET_HASH_IP, XT_MATCH_COMMENT | m | m | — |
| Tunnel: VXLAN | m | m | m |
| Tunnel: GENEVE | not set | not set | m |
| FIB_RULES, XT_MATCH_ADDRTYPE | y / m | y / m | — |
| **FQDN/L7**: XT_TARGET_TPROXY, XT_TARGET_MARK, XT_TARGET_CT, XT_MATCH_MARK, XT_MATCH_SOCKET | all m | all m | TPROXY m, SOCKET m |
| NET_SCH_FQ (bandwidth manager) | m | m | — |
| NETKIT | y | y | — |
| Page size | 4K | **16K** | 4K |
| ARM64_VA_BITS | **39** | 47 | 48 |

(— = not checked; every Ubuntu value I checked is listed.) **[V]**

- **FQDN policies specifically**: they need `enable-l7-proxy` (on by default) and the
  netfilter options in the FQDN/L7 row. All of these are present as modules on both Pi
  kernels **[V]**. The DNS proxy runs inside the agent, not in Envoy ([layer7 docs][cilium-l7]).
- **BTF is required whatever features we turn on.** In 1.20, the agent loads the
  socket-LB programs even with socket LB disabled, and those need BTF
  ([raspberrypi/linux#6622 comment][rpi6622]; [cilium#48778][c48778]). Cilium's datapath
  maintainers say BTF "is going to be a hard requirement to run Cilium going forward"
  ([cilium#47718][c47718]). **[V]**
- **Pi 4 + Raspberry Pi OS: Envoy cannot run.** The kernel uses a 39-bit VA, so
  `cilium-envoy` crashes in tcmalloc (`MmapAligned() failed`;
  [cilium/proxy#1027][proxy1027], still open). **[V, from issue]**
  - This does not break FQDN rules: in the spike they kept working with the Envoy
    DaemonSet removed (§3). **[V]**
  - It does break `serverNames` (SNI) rules and HTTP rules. **[I for the Pi]**
- **Pi 5 (`rpi-2712`) uses 16K pages.** No open Cilium issue for 16K pages was found.
  The #48778 reporters ran Cilium 1.20.1 on `rpi-2712` before the BTF regression, so
  16K pages work in practice. **[I]**
  - Our own SETUP.md notes that flannel's VXLAN broke on 16K-page kernels (Asahi). Cilium
    also defaults to VXLAN. Test pod-to-pod traffic across nodes on a Pi 5 early. **[I]**
- **Pi 5 networking hazard**: [cilium#43198][c43198] reports the RP1/macb Ethernet going
  silently dead. It was seen on Ubuntu kernel 6.17, all 3 reports were Cilium users, and
  it is believed to be a kernel driver bug. **[V that it was reported; cause unconfirmed]**
- **kube-proxy replacement (KPR)**: not needed for FQDN rules. **Recommendation: keep
  kube-proxy (`kubeProxyReplacement=false`, the chart default).** **[I]** Reasons:
  - It matches kind, and k3s keeps its embedded kube-proxy.
  - KPR adds risk on these boards, e.g. [cilium#46010][c46010]: KPR killed host networking
    on Talos.
  - KPR's hostPort and socket-LB needs (cgroup v2) are only relevant if we later want KPR.
- Options for the BTF blocker, in more detail:
  - **A. Ubuntu Server 24.04 LTS (`linux-raspi`)**: BTF on, 4K pages, 48-bit VA (so
    Envoy can run). Ubuntu turned BTF on for raspi in July 2024 (linked from
    [raspberrypi/linux#6622][rpi6622]). **[V config]**
    - Cost: changing OS on the Pis. SETUP.md's steps are Debian-family and should carry
      over. **[I]**
  - **B. Custom Raspberry Pi OS kernel** with `DEBUG_INFO`, `DEBUG_INFO_BTF` and `pahole`.
    Per the Raspberry Pi maintainer in #6622, `DEBUG_INFO_BTF` depends on `DEBUG_INFO`
    for the whole build. Cost: we own kernel builds and updates. **[V for the dependency]**
  - **C. External BTF file**: cilium/ebpf v0.22.0, which Cilium 1.20.6 uses, falls back
    from `/sys/kernel/btf/vmlinux` to `/boot/vmlinux-<release>`,
    `/lib/modules/<release>/vmlinux-<release>` and others ([btf/kernel.go][ebpf-kernel]).
    **[V]**
    - One user got 1.20.2 working on a Pi 5 this way, by regenerating BTF from the
      exact kernel commit and config and adding a `/boot` hostPath to the agent pod
      ([#6622][rpi6622]).
    - The workaround is fragile: an unattended kernel update leaves a BTF file that no
      longer matches, which takes networking down for new pods. **[I]**
  - **D. Pin Cilium 1.18.x**: works on stock 6.18 kernels per [cilium#48778][c48778]
    (1.18.15). This is a stopgap only: 1.18 goes end-of-life when 1.21 ships, and it is
    tested only on Kubernetes 1.30–1.33 ([1.18 compatibility][cilium-k8s-118]). **[V]**

## 2. k3s: install and migration

- **Supported install** ([Cilium k3s guide][cilium-k3s], [k3s requirements rst][cilium-k3s-req]): **[V]**
  - Server: `--flannel-backend=none --disable-network-policy`.
  - Add `--disable-kube-proxy` only for KPR (not recommended here).
  - Then `cilium install --version 1.20.6 --set=ipam.operator.clusterPoolIPv4PodCIDRList="10.42.0.0/16"`
    (or Helm with the same value).
  - k3s: "Flannel options can only be set on server nodes, and must be identical on all
    servers" ([k3s network options][k3s-net]).
  - Our SETUP.md install would gain: `--flannel-backend=none --disable-network-policy`
    (plus the existing `--disable=traefik --disable=local-storage`).
- **k3s pieces that conflict or need care:**
  - **Traefik**: we already disable k3s's copy. No conflict. **[V SETUP.md]**
  - **ServiceLB (Klipper)**: its pods "leverage hostPort" ([k3s services][k3s-svc]).
    **[V]**
    - Without KPR, Cilium needs `cni.chainingMode=portmap` for hostPort
      ([kube-proxy-free docs][cilium-kpr]). **[V docs; I that this applies to Klipper]**
    - Dev (which uses Klipper) must either set portmap chaining or move to MetalLB, or to
      Cilium's LB-IPAM + L2 announcements.
  - **Pre-existing issue, not caused by Cilium**: prod uses MetalLB, but SETUP.md Phase 0
    does not pass `--disable=servicelb`. k3s says to disable ServiceLB "if you wish to run
    a different LB, such as MetalLB" ([k3s services][k3s-svc]). **[V]**
  - **Stopping or uninstalling k3s**: delete `cilium_host`, `cilium_net` and
    `cilium_vxlan` and strip Cilium's iptables rules *before* `k3s-killall.sh` or
    `k3s-uninstall.sh`. Otherwise "you may lose network connectivity to the host"
    ([k3s network options][k3s-net]). Put this in the runbook. **[V]**
  - **Kubernetes version**: SETUP.md pins k3s **v1.31.4**. Cilium 1.20 is tested on
    1.33–1.36 ([compatibility][cilium-k8s]). The kind cluster runs **1.37.0**, which is
    also outside that range. **[V]**
- **Migrating the existing cluster:**
  - Cilium documents a live, node-by-node migration with two overlays side by side
    ([migration guide][cilium-migration]). It "has not been tested with … An existing
    NetworkPolicy provider" (k3s's kube-router is one). During migration, "NetworkPolicy
    and CiliumNetworkPolicy enforcement will be disabled". **[V]**
    - Disabled enforcement would leave grading pods with open egress, though
      `await-egress` would fail those runs.
  - k3s does not document changing `flannel-backend` on an existing cluster. **[V that it
    is undocumented]**
  - **Recommendation for a few Pis: a maintenance-window cutover.** It amounts to
    reinstalling cluster networking: pod networking is down for the whole cluster, and
    every pod restarts. Expect tens of minutes. **[I]** Steps:
    1. Pause grading (drain the jobs queue).
    2. On each server, set `flannel-backend: none` and `disable-network-policy: true` in
       `/etc/rancher/k3s/config.yaml`.
    3. Stop k3s everywhere.
    4. Reboot each node. This clears `flannel.1`, `cni0` and kube-router's iptables
       chains. **[I]**
    5. Start the servers, then the agents.
    6. Install Cilium.
    7. Restart every pod not on the host network.
  - Persistent data (Longhorn, Postgres) is not touched; Longhorn's own pods restart.
    **[I]**
  - **Rehearse on kind first.** Cilium's migration guide uses kind for practice.

## 3. kind (podman, macOS arm64), with spike

- Cilium's kind docs: `networking.disableDefaultCNI: true`, then
  `helm install cilium … --set image.pullPolicy=IfNotPresent --set ipam.mode=kubernetes`
  ([Cilium kind guide][cilium-kind]). kind calls disabling the default CNI "a power user
  feature with limited support" ([kind config][kind-config]). **[V]**
- The kind docs say nothing about podman. The spike shows it works on podman 5 (rootful,
  applehv). The podman VM runs Fedora kernel 7.1.10 with `/sys/kernel/btf/vmlinux` and
  cgroup v2, and kind node containers use a private cgroup namespace. **[V]**
- Safety: the spike used its own cluster name and its own kubeconfig file, so the user's
  `~/.kube/config` and current context (`kind-pedagog`) were never touched.
  - KPR stayed off (`kubeProxyReplacement=false`, `socketLB.enabled=false`), so no cgroup
    BPF programs that could reach the other cluster.
  - The `pedagog` cluster showed the same pod states before and after: 21 Running,
    1 Completed. **[V]**
- Free space before the spike: 34 GB free on the podman machine (100 GB disk), 5.3 GB RAM
  available. **[V]**

Commands (scratch files in a temp dir; `$SP` = that dir; Helm 3.19.0 downloaded to `$SP/bin`
from get.helm.sh, checksum verified, not installed system-wide):

```sh
# kind.yaml: name cilium-spike, disableDefaultCNI: true,
#            podSubnet 10.20.0.0/16, serviceSubnet 10.21.0.0/16, one control-plane node
KIND_EXPERIMENTAL_PROVIDER=podman kind create cluster --config $SP/kind.yaml \
  --kubeconfig $SP/kubeconfig \
  --image kindest/node:v1.36.4@sha256:099e049362a1526b2db71494e1947aae99bd16290d7c895f2b7ea312e3cbfaed
export KUBECONFIG=$SP/kubeconfig
helm install cilium oci://quay.io/cilium/charts/cilium --version 1.20.6 \
  --kube-context kind-cilium-spike --namespace kube-system \
  --set image.pullPolicy=IfNotPresent --set ipam.mode=kubernetes \
  --set kubeProxyReplacement=false --set socketLB.enabled=false --set operator.replicas=1
# pod spike/probe (label app=probe): containers python:3.13-slim and curlimages/curl:8.17.0
kubectl apply -f cnp.yaml      # below
kubectl -n spike exec probe -c py   -- pip download --no-cache-dir -d d six
kubectl -n spike exec probe -c curl -- curl -4 -m 10 https://example.com
KIND_EXPERIMENTAL_PROVIDER=podman kind delete cluster --name cilium-spike --kubeconfig $SP/kubeconfig
```

Policy used:

```yaml
apiVersion: cilium.io/v2
kind: CiliumNetworkPolicy
metadata: {name: pypi-only, namespace: spike}
spec:
  endpointSelector: {matchLabels: {app: probe}}
  egress:
    - toEndpoints:
        - matchLabels: {io.kubernetes.pod.namespace: kube-system, k8s-app: kube-dns}
      toPorts:
        - ports: [{port: "53", protocol: ANY}]
          rules: {dns: [{matchPattern: "*"}]}
    - toFQDNs: [{matchName: pypi.org}, {matchName: files.pythonhosted.org}]
      toPorts:
        - ports: [{port: "443", protocol: TCP}]
```

Results (Cilium 1.20.6, Kubernetes 1.36.4, arm64): **[V]**

| Test | Result |
| --- | --- |
| Rollout of agent, operator and envoy (arm64 images) | Ready in about 35 s |
| Baseline (no policy): `pip download six`, `curl -4 https://example.com` | both OK (200) |
| With policy: `pip download six` | `Successfully downloaded six` |
| With policy: `curl https://example.com` | timed out; Hubble: `172.66.147.243:443 (world) Policy denied DROPPED` |
| With policy: `http://pypi.org/` (port 80) | timed out (port not allowed) |
| With policy: CoreDNS `:9153` (our `await-egress` probe target) | blocked (`Policy denied DROPPED`) |
| `cilium-dbg fqdn cache list` | `pypi.org.` → 4 Fastly IPs, TTL 5 |
| + K8s NP shaped like `validate-base` (DNS to kube-dns) | DNS still proxied (`dns-request proxy FORWARDED`), pip OK, example.com blocked |
| `www.python.org` pinned to a pypi.org IP (`curl --resolve`) | **200: the CDN IP is shared** |
| Same, with `serverNames: [pypi.org, files.pythonhosted.org]` added | reset (blocked); pip still OK |
| DNS rule narrowed to `pypi.org`, `files.pythonhosted.org`, `**.cluster.local`, **with** the K8s DNS NP | other names **still resolved** (NP widens the L7 DNS rule) |
| Same, **without** the K8s DNS NP | other names `DROPPED` at the proxy; pip still OK (glibc moves past REFUSED search suffixes) |
| Hubble off (`hubble.enabled=false`), agent restarted | policy still enforced; pip OK |
| Envoy DaemonSet removed, FQDN-only policy | FQDN enforcement still works (DNS proxy is in the agent) |
| K8s NP shaped like `validate-internet` (0.0.0.0/0 minus private ranges) | example.com 200; CoreDNS :9153, node IP :6443, `kubernetes.default` all blocked |

- Side observation (podman, not Cilium): in the spike cluster, CoreDNS returned
  `REFUSED` for `AAAA example.com`. musl images (curlimages, Alpine) then fail the whole
  lookup, so the tests used `curl -4`. Not checked in the `pedagog` cluster. **[V spike only]**

## 4. Our existing Kubernetes NetworkPolicy objects under Cilium

- Cilium enforces standard `networking.k8s.io/v1` NetworkPolicy unchanged:
  `enable-k8s-networkpolicy=true` by default ([network policy docs][cilium-netpol]).
  The spike reproduced `validate-base` and `validate-internet` and got the expected
  results. **[V]**
- Known differences that touch us:
  - **`ipBlock` does not match pod or node IPs** by default. Changing that needs
    `policyCIDRMatchMode: pods|nodes` (beta) ([network policy docs][cilium-netpol],
    [layer3 docs][cilium-l3]). **[V]**
    - Our `validate-internet` already excludes private ranges, so it is unaffected.
    - An instructor `cidr` allow (`run_policy`) that points at a node or pod IP will
      silently stop working; that is a behaviour change. **[I]**
  - **Host vs other nodes.** "Kubernetes will automatically allow all communication from
    the local host of all local endpoints" (`allow-localhost=auto`). Traffic from *other*
    nodes has the `remote-node` identity, and policy applies to it ([layer3][cilium-l3]).
    **[V]**
    - The registry policy (`deploy/base/registry/network-policy.yaml`) only allows the
      `pedagog-system` and `pedagog-builds` namespaces. Its comment relies on node
      traffic "typically not subject to CNI NetworkPolicy".
    - Under Cilium, a node pulling from the MetalLB IP while the registry pod runs on a
      **different** node may be dropped. **[I, test on a 2-node kind cluster before cutover]**
    - Possible fix: a `CiliumNetworkPolicy` with `fromEntities: [host, remote-node]` on
      port 5000.
  - **Combining policy types.** The docs warn that mixing NetworkPolicy and
    CiliumNetworkPolicy "can be confusing … may lead to unintended policy allow
    behavior" ([network policy docs][cilium-netpol]). The DNS-widening result in §3 is
    an instance of this. **[V]**
    - For pods with host rules, the DNS allow should come only from the Cilium policy,
      not from `validate-base`.
  - **Policy timing**: our `await-egress` probe (CoreDNS :9153) was blocked as expected
    under Cilium, so the guard still works. **[V]**
    - Cilium documents a `reserved:init` identity for endpoints whose labels are not yet
      known ([endpoint lifecycle][cilium-lifecycle]). Keep `await-egress`. **[I]**
  - Migration: Cilium turns policy enforcement off while a live migration is in progress
    (§2). **[V]**

## 5. How `toFQDNs` behaves, CDNs, and which hosts we need

- **Mechanism** ([layer3 DNS-based][cilium-l3], [layer7 DNS][cilium-l7]): **[V]**
  - A DNS proxy in each agent intercepts DNS on the ports a `rules.dns` rule selects. It
    needs `enable-l7-proxy=true`.
  - It records the IPs in the answers and adds them to a CIDR-like allow for the matching
    `toFQDNs` selectors.
  - "DNS TTLs are respected." Selected IPs are shared across all pods on the node for
    that name.
  - `toFQDNs` cannot be combined with `toEndpoints` or `toCIDR` in one rule; `toPorts` is
    fine.
- **Wildcards** **[V]**:
  - `*.x.org` matches exactly one label (not `x.org`, not `a.b.x.org`).
  - `**.x.org` matches any depth (not `x.org`).
  - `*` alone matches everything.
  - The ARCHITECTURE.md schema allows "a single leading `*.`", so we must decide whether
    that means `*.` (one label) or `**.` (any depth). See open questions.
- **DNS must go through the proxy.** Without a `rules.dns` rule, no IPs are learned and
  `toFQDNs` allows nothing. **[V docs]**
  - Pods should only be able to use cluster DNS. The threat model says "strongly prefer
    intercepting DNS traffic only to the cluster DNS service"; a workload that controls a
    DNS server could otherwise influence which IPs are allowed
    ([threat model][cilium-threat]). **[V]**
  - Hard-coded IPs and DoH to public resolvers are blocked, because those IPs are never
    learned. **[I]**
- **Long-lived connections**: "live connections are not expired until they terminate",
  even after the TTL runs out ([layer3][cilium-l3]). **[V]**
  - `tofqdns-idle-connection-grace-period` defaults to 0s, and
    `tofqdns-max-deferred-connection-deletes` to 10000 (agent `--help`). **[V]**
  - A long pip or extension download should therefore survive a 5–60 s CDN TTL. **[I]**
- **Many IPs**: the limit is per endpoint and host name, oldest first. **[V]**
  - The docs say the default is 50, but the 1.20.6 agent and chart default
    `tofqdns-endpoint-max-ip-per-hostname` is **1000** (from `cilium-dbg` config and
    `--help`). Trust the binary.
- **Agent restarts and upgrades**: "DNS requests targeted by policies depend on the
  availability of the Cilium agent pod" ([layer3][cilium-l3]). **[V]**
  - While the agent restarts, new lookups in policed pods fail, but established
    connections continue. **[I]**
  - The HA option, the Standalone DNS Proxy, is **alpha** ([standalone DNS proxy][cilium-sdp]).
    **[V]**
- **IPv6**: Cilium's chart has `ipv6.enabled=false` by default, and our clusters are IPv4.
  AAAA answers are proxied but unused. Test again if we ever go dual-stack. **[I]**
- **musl and REFUSED**: when the proxy rejects a name, the default answer is `REFUSED`,
  and musl then stops trying the search list. Set
  `tofqdns-dns-reject-response-code=nameError` or `ndots` in the pod's dnsConfig
  ([layer7][cilium-l7]). **[V docs]** Relevant if we narrow DNS to the allow-list.
- **CDNs share IPs (the main residual risk):** **[V]**
  - A host rule allows the IP, not the TLS name. Spike: `www.python.org` was reachable
    through a pypi.org IP.
  - From the dev machine, a Fastly IP for `openvsx.eclipsecontent.org` (CNAME
    `x.sni.global.fastly.net`) also served `open-vsx.org`. Other sites tried
    (reddit, nytimes, pypi) were refused. The spill-over seems limited to the same
    customer or certificate pool, but that is not guaranteed. **[I]**
  - Mitigation: add `serverNames` (SNI) to the `toPorts` of each host rule. This worked
    in the spike. **[V]**
    - It needs Envoy, which rules out the Pi 4 on Raspberry Pi OS (39-bit VA). It does
      not help against TLS Encrypted Client Hello. **[I]**
- **Hosts the tools actually use** (checked 2026-12-19): **[V]**
  - pip and uv: `pypi.org` (simple index and JSON API), plus `files.pythonhosted.org`
    for the files. The latter is a CNAME for `dualstack.python.map.fastly.net`.
    - The spike's Hubble DNS log showed exactly these two names. pip succeeded with only
      these two allowed.
    - CNAME chains work: the queried name gets the final IPs.
  - uv also downloads managed Python builds (python-build-standalone) when no suitable
    Python is on the system, and turning that off needs `python-downloads = "manual"`
    ([uv docs][uv-python]). Images should ship Python. **[V that uv downloads; I for the hosts]**
  - Open VSX (code-server's default gallery):
    - `open-vsx.org` serves the API and gallery (Fastly).
    - Both `/api/<ns>/<ext>/<ver>/file/<x>.vsix` and
      `/vscode/asset/<ns>/<ext>/<ver>/Microsoft.VisualStudio.Services.VSIXPackage` return
      **302** to `https://openvsx.eclipsecontent.org/<ns>/<ext>/<ver>/<x>.vsix` (Fastly,
      CNAME `x.sni.global.fastly.net`).
    - So the allow-list is **`open-vsx.org` + `openvsx.eclipsecontent.org`**.
  - TTLs seen: `dualstack.python.map.fastly.net` 60 s, `open-vsx.org` ≤ 60 s,
    `x.sni.global.fastly.net` under 60 s. Through the kind CoreDNS, pypi.org showed TTL 5.
    IPs rotate often, which is what `toFQDNs` is built for.

## 6. Resources

- Cilium documents no minimum memory or CPU for the agent or operator. The system
  requirements page has none, and the chart's default `resources: {}` sets no requests
  or limits. **[V]**
- Spike measurements (one node, 6 vCPU, idle, `crictl stats` working set): **[V]**
  - Agent: ~272 MB with Hubble on (about 6 min after start). ~96 MB working set
    (~172 MB RSS) shortly after a restart with Hubble off. These two numbers are not
    directly comparable.
  - Operator: 36–45 MB.
  - cilium-envoy: 15–22 MB.
- Inference for the Pis: plan for about **200–300 MB per node** (agent + Envoy) plus one
  operator. That is fine on 4 GB boards and tight on 2 GB ones. Some BPF maps are per CPU
  (4 cores on Pi 4 and Pi 5). **[I]**
- The chart defaults to `operator.replicas: 2` **[V]**; 1 is enough for a small cluster.
- **Hubble is optional.** `hubble.enabled` defaults to true and is embedded in the
  agent; Relay and UI are off by default. Turning it off did not affect enforcement in
  the spike. **[V]**
  - Hubble is the easiest way to see why a host was dropped (`hubble observe --verdict
    DROPPED`, used above), so keep the embedded part and leave Relay and UI off. **[I]**
- Hubble has a history of a segfault on Pi 4 ([cilium#41466][c41466], closed as a
  duplicate). **[V that it was reported]**

## 7. Other things that could bite us

- **arm64 images**: published for AMD64 and AArch64 ([README][cilium-readme]). The spike
  ran native arm64 images on kind. **[V]**
- **Upgrades** ([upgrade guide][cilium-upgrade]): **[V]**
  - Move to the latest patch of the current minor before going to the next minor.
  - Don't use `--reuse-values` across minors.
  - The pre-flight image pre-pull reduces agent downtime.
  - Each agent restart briefly pauses DNS for policed pods (§5).
  - The BTF regression above landed in a **patch** release (1.20.2, 1.19.8). Pin exact
    versions and test patch upgrades on a spare Pi. **[V]**
- **Readiness hides datapath failure**: in #48778 the agents stayed `1/1 Ready` while no
  new pod could get networking. Add a canary (e.g. a pod that must start, then reach
  DNS) to the post-upgrade checks. **[V]**
- **k3s pieces**: Traefik is already disabled. ServiceLB/Klipper needs portmap chaining
  without KPR. MetalLB is unaffected by the CNI choice, apart from the registry ingress
  risk in §4. **[I]**
- **Kubernetes versions**: prod k3s 1.31.4 and kind 1.37.0 are both outside Cilium 1.20's
  tested range (1.33–1.36). **[V]**
- **DNS exfiltration exists today**, independent of Cilium: deny-mode pods still get
  DNS to kube-dns (`validate-base`). They can tunnel data through CoreDNS's upstream
  lookups. **[I]**
  - Cilium can restrict which names a pod may resolve. The spike verified this, as long
    as no plain NetworkPolicy also allows DNS. **[V]**
- **Image builds (Kaniko)**: apt, pip and similar steps also hit CDN hosts (e.g.
  Debian's `deb.debian.org`, also on a CDN). The same shared-IP caveat applies. **[I]**

## Open questions for the user

- Which kernel route: Ubuntu 24.04 on the Pis, a custom Raspberry Pi OS kernel, an
  external BTF file, or Cilium 1.18 as a stopgap?
- Does the Pi 4 fleet stay on Raspberry Pi OS (no Envoy, so no SNI rules), or move OS?
- Is the CDN shared-IP gap acceptable for courses, or do host rules require SNI rules
  too (and so Envoy)?
- Does the schema's `*.` mean one label (`*.`) or any depth (`**.`) in Cilium terms?
- Should host-rule pods resolve only their allowed names (closing DNS tunnelling)? That
  means their DNS allow must come only from the Cilium policy.
- Is the k3s pin (1.31.4) still what prod runs? Cilium 1.20 wants 1.33 or newer.

## Sources

[cilium-readme]: https://github.com/cilium/cilium/blob/main/README.rst
[cilium-sysreq]: https://docs.cilium.io/en/stable/operations/system_requirements/
[cilium-l3]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/security/policy/layer3.rst
[cilium-l7]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/security/policy/layer7.rst
[cilium-netpol]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/network/kubernetes/policy.rst
[cilium-lifecycle]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/security/policy/lifecycle.rst
[cilium-threat]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/security/threat-model.rst
[cilium-sdp]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/security/standalone-dns-proxy.rst
[cilium-kpr]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/network/kubernetes/kubeproxy-free.rst
[cilium-k3s]: https://docs.cilium.io/en/stable/installation/k3s/
[cilium-k3s-req]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/installation/requirements-k3s.rst
[cilium-migration]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/installation/k8s-install-migration.rst
[cilium-kind]: https://docs.cilium.io/en/stable/installation/kind/
[cilium-k8s]: https://docs.cilium.io/en/stable/network/kubernetes/compatibility/
[cilium-k8s-118]: https://docs.cilium.io/en/v1.18/network/kubernetes/compatibility/
[cilium-upgrade]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/operations/upgrade.rst
[c48778]: https://github.com/cilium/cilium/issues/48778
[c47718]: https://github.com/cilium/cilium/issues/47718
[c43198]: https://github.com/cilium/cilium/issues/43198
[c46010]: https://github.com/cilium/cilium/issues/46010
[c41466]: https://github.com/cilium/cilium/issues/41466
[proxy1027]: https://github.com/cilium/proxy/issues/1027
[rpi6622]: https://github.com/raspberrypi/linux/issues/6622
[ebpf-kernel]: https://github.com/cilium/ebpf/blob/v0.22.0/btf/kernel.go
[k3s-net]: https://docs.k3s.io/networking/basic-network-options
[k3s-svc]: https://docs.k3s.io/networking/networking-services
[kind-config]: https://kind.sigs.k8s.io/docs/user/configuration/
[uv-python]: https://docs.astral.sh/uv/concepts/python-versions/

- Cilium docs and source: [README][cilium-readme], [system requirements][cilium-sysreq],
  [layer3][cilium-l3], [layer7][cilium-l7], [network policy][cilium-netpol],
  [endpoint lifecycle][cilium-lifecycle], [threat model][cilium-threat],
  [standalone DNS proxy][cilium-sdp], [kube-proxy-free][cilium-kpr], [k3s][cilium-k3s],
  [k3s requirements][cilium-k3s-req], [migration][cilium-migration], [kind][cilium-kind],
  [k8s compatibility 1.20][cilium-k8s], [k8s compatibility 1.18][cilium-k8s-118],
  [upgrade][cilium-upgrade], [cilium/ebpf btf/kernel.go v0.22.0][ebpf-kernel].
- Issues: [cilium#48778][c48778], [cilium#47718][c47718], [cilium#43198][c43198],
  [cilium#46010][c46010], [cilium#41466][c41466], [cilium/proxy#1027][proxy1027],
  [raspberrypi/linux#6622][rpi6622].
- Kernel configs: `archive.raspberrypi.com/debian` trixie, `linux-image-6.18.65+rpt-rpi-{v8,2712}`;
  `ports.ubuntu.com` noble-updates, `linux-modules-6.8.0-1068-raspi`;
  `raspberrypi/linux` `arch/arm64/configs/bcm271{1,2}_defconfig` on `rpi-6.12.y` and
  `rpi-6.18.y`.
- k3s: [network options][k3s-net], [services][k3s-svc]. kind: [configuration][kind-config].
  uv: [Python versions][uv-python].
- Open VSX and PyPI host behaviour: `curl` and `dig` from the dev machine, 2026-12-19,
  and the spike's Hubble DNS log.
