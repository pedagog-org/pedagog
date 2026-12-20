# k3s and Cilium on Ubuntu 26.04

Date: 2026-12-20. Ticket: [#172][t172] (map [#166][t166]).

Question: do k3s 1.36 and Cilium 1.20 support Ubuntu 26.04 LTS on arm64 (Raspberry Pi 5,
`linux-raspi`) and amd64 (generic kernel)? Check the kernels and their configs, k3s's and
Cilium's stated support, known issues (including the Pi 5 Ethernet fix, cilium#43198), and
Longhorn's support.

Builds on [the Cilium host-rules research][prior-cilium] (BTF is required; the option list)
and [the cluster-hardware research][prior-hw] (24.04 kernel configs; 24.04's raspi kernel is
stuck on 6.8 without the macb fix). That work is not repeated here.

Legend: **[V]** verified against the cited primary source (for kernel configs: the
`/boot/config-*` file extracted from the `.deb`); **[I]** inferred.

---

## TL;DR

- **26.04 qualifies.** Every part of the stack lists or tests it: **[V]**
  - **k3s:** SUSE's k3s **v1.36** support matrix lists **Ubuntu 26.04** (with 24.04 and
    22.04), revised as of v1.36.8+k3s1, for x86_64 and arm64 ([matrix][k3s-matrix]). The k3s
    QA team validated 26.04 against v1.36.4+k3s1, on amd64 and arm64 ([k3s#14576][k3s14576]).
  - **Cilium 1.20:** needs AMD64 or AArch64, kernel ≥ 5.10 and BTF, and lists "Ubuntu
    ≥ 20.04" as known to work ([system requirements][cilium-sysreq]). Every 26.04 kernel
    checked has BTF and every option Cilium lists (table in §1).
  - **Longhorn:** 1.13 lists **Ubuntu 26.04** as its only verified Ubuntu; 1.12 lists 24.04
    and 26.04 ([1.13 matrix][lh-113], [1.12 matrix][lh-112]).
- **The Pi 5 Ethernet fix is in 26.04's raspi kernel from 7.0.0-1021** (now 7.0.0-1024).
  **But the 26.04.1 Pi image ships 7.0.0-1017, without it.** Upgrade the kernel before the
  node joins. **[V]**
- **Caveats, in order of weight:**
  1. **AppArmor (new in 26.04):** on 26.04's kernel, the embedded containerd's default
     profile blocked signals between processes in the same container. That breaks Postgres
     (`pg_ctl` stop, checkpoints) and MetalLB/FRR supervisors.
     - Fixed in **k3s v1.36.8+k3s1** (containerd v2.3.8). Pin k3s at or above that. **[V]**
     - A wider variant (a stack with a host profile, not `unconfined`) is still open upstream.
       **[V that it is reported; I that it does not hit us]**
  2. **Kernel 7.0 not in Cilium's e2e kernel matrix.** Cilium 1.20's full e2e runs on
     lvh kernels up to 6.18, and its verifier tests 6.18 and net-next (7.2). Several kind
     conformance jobs run straight on GitHub's `ubuntu-26.04` runners. **[V config; I for
     which kernel those jobs see]**
  3. **PostgreSQL on kernel 7.0:** Ubuntu lists a throughput and latency regression as a
     known issue (the 7.0 preemption change); huge pages avoid it. **[V that it is listed;
     I that it matters little at our load]**
  4. Smaller host changes: cgroup v1 is gone, `sudo` is sudo-rs (no `sudo -E`), coreutils
     are the Rust ones, the Pi needs an EEPROM dated 2025-02-11 or later. §5 has the list.
- **The changes that matter between 24.04 and 26.04**, for this stack (details in §5):
  - the kernel: 7.0 everywhere, against 6.8 (and a raspi kernel with no HWE path) on 24.04;
  - AppArmor stacking, as above;
  - support runs to May 2031, against May 2029 ([release cycle][ubuntu-cycle]). **[V]**

## 1. Kernels and configs

Packages from `resolute-updates` on 2026-12-20: **[V]**

| | arm64 (Pi 5) | arm64 generic | amd64 generic |
| --- | --- | --- | --- |
| Meta package | `linux-image-raspi` 7.0.0-1024.24 | `linux-image-generic` 7.0.0-48.48 | `linux-image-generic` 7.0.0-48.48 |
| Config read | `config-7.0.0-1024-raspi` | `config-7.0.0-48-generic` | `config-7.0.0-48-generic` |
| Source | [ports pool][ports-raspi] | [ports pool][ports-linux] | [archive pool][archive-linux] |

- `linux-image-generic-hwe-26.04` points at the same 7.0.0-48 today. There is no raspi HWE
  meta package yet (only `linux-raspi`, `linux-raspi-7.0` and `-realtime`). **[V]**
- What the 26.04.1 images install ([raspi manifest][m-raspi], [amd64 manifest][m-amd64],
  [arm64 manifest][m-arm64]): **[V]**
  - Pi server image: `linux-image-7.0.0-1017-raspi`.
  - amd64 and arm64 live-server ISOs: `linux-image-7.0.0-30-generic`.

Every value below is from `/boot/config-*` inside the `linux-modules-*` package. All three
kernels give the same answer on every row, so one column:

| Option | raspi 7.0.0-1024, generic 7.0.0-48 arm64 and amd64 |
| --- | --- |
| DEBUG_INFO_BTF / _MODULES | y / y |
| BPF, BPF_SYSCALL, BPF_JIT, BPF_EVENTS, CGROUP_BPF, PERF_EVENTS, SCHEDSTATS, CRYPTO_SHA1, NET_CLS_ACT | y |
| NET_CLS_BPF, NET_SCH_INGRESS, NET_SCH_FQ | m |
| Masquerade: NETFILTER_XT_SET, IP_SET, IP_SET_HASH_IP, XT_MATCH_COMMENT | m |
| Tunnel/routing: VXLAN, GENEVE, XT_MATCH_ADDRTYPE, XT_TARGET_CT / FIB_RULES | m / y |
| L7 and FQDN: XT_TARGET_TPROXY, XT_TARGET_MARK, XT_MATCH_MARK, XT_MATCH_SOCKET | m |
| NETKIT | y |
| INET_DIAG_DESTROY (socket LB termination, KPR only) | y |
| NF_TABLES, NFT_COMPAT / IP_NF_IPTABLES, IP_NF_NAT | m / m |
| NETFILTER_XTABLES_LEGACY (new gate, see §5) | y |
| MEMCG_V1, CPUSETS_V1 (cgroup v1 controllers) | not set |
| SECURITY_APPARMOR, DEFAULT_SECURITY_APPARMOR | y |
| Page size (arm64) | 4K |
| ARM64_VA_BITS (arm64) | 48 |
| PGTABLE_LEVELS | 4 (arm64), 5 (amd64; 4-level on CPUs without LA57) |
| Longhorn V1: ISCSI_TCP, DM_CRYPT | m |
| Longhorn V2: NVME_TCP, VFIO_PCI, UIO_PCI_GENERIC; HUGETLBFS | m; y |
| BLK_DEV_NVME, SATA_AHCI | m |
| PREEMPT_LAZY, PREEMPT_DYNAMIC | y |

All **[V]**.

- Every option in Cilium's base, masquerade, tunnel and L7/FQDN lists
  ([system requirements][cilium-sysreq]) is present. **[V]**
- 4K pages and 48-bit VA on arm64, so Envoy's tcmalloc problem with 39-bit VA does not
  apply. **[V config]**
- The modules ship in the main `linux-modules-*` package on all three: `vxlan`, `geneve`,
  `xt_TPROXY`, `xt_socket`, `cls_bpf`, `sch_ingress`, `xt_set`, `iscsi_tcp`, `nvme-tcp`,
  `dm-crypt`, `vfio-pci`, `uio_pci_generic`, `br_netfilter`, `overlay`. No
  `linux-modules-extra` package is needed. **[V]** Longhorn's maintainers say the same for
  `nvme_tcp` on 26.04 ([longhorn#13072][lh13072]). **[V]**
- The raspi package carries the Pi 5 and CM5 device trees (`bcm2712-rpi-5-b.dtb`,
  `bcm2712-rpi-cm5-*`). **[V]**
- The raspi `LSM` default string has no `bpf` (generic has `...,apparmor,bpf`). Cilium
  does not use BPF LSM, so this does not matter for us; it would for Tetragon-style tools.
  **[V config; I for impact]**
- Memory cgroup on the Pi:
  - Raspberry Pi OS turns the memory controller off by default, which is why k3s documents
    `cgroup_memory=1 cgroup_enable=memory` ([k3s requirements][k3s-req]). **[V]**
  - Ubuntu's raspi changelog carries "SAUCE: Revert "cgroup: Disable cgroup "memory" by
    default"" and "SAUCE: … bcm27xx: Don't disable memory cgroup"
    ([raspi changelog][raspi-cl]). So on Ubuntu the memory controller should be on with no
    `cmdline.txt` change. **[V changelog; I for the running image]** Check on first boot:
    `cat /sys/fs/cgroup/cgroup.controllers` should list `memory`.

## 2. k3s's stated support

- **Support matrix:** the [k3s v1.36 matrix][k3s-matrix] lists SLES, SLE Micro, RHEL and
  its rebuilds, and **Ubuntu 26.04, 24.04 and 22.04**. "This matrix is revised as of
  v1.36.8+k3s1." Architectures: x86_64 and arm64. Certified configurations are "on default
  OS kernel." **[V]**
- **OS validation:** [k3s#14576][k3s14576] ("Validate OS - Ubuntu 26.04 LTS", closed
  2026-09-02) ran, on v1.36.4+k3s1, v1.35.8+k3s1 and v1.34.11+k3s1: **[V]**
  - install with deployments on AMD64 and ARM64;
  - Docker CRI, external DB, cluster restore;
  - SUC upgrade on AMD64 and ARM64;
  - Sonobuoy conformance on a hardened cluster.
  - It did not test a Raspberry Pi or a non-default CNI. **[I from the test list]**
- **Requirements page:** the [k3s requirements][k3s-req] say for Ubuntu: turn off `ufw` (or
  open 6443 and the pod and service CIDRs), and the `linux-modules-extra-raspi` step is
  "not required for Ubuntu 24.04 and later." Nothing is specific to 26.04. **[V]**
- **k3s issues that touch 26.04:**
  - [k3s#15079][k3s15079] and [k3s#13625][k3s13625]: AppArmor signal denials (§4). Fixed
    by the containerd v2.3.8 bump in **v1.36.8+k3s1** ([release notes][k3s-1368]). **[V]**
  - [k3s#14915][k3s14915]: k3s's own CI broke on `ubuntu26` runners because sudo-rs ignores
    `sudo -E`. Test harness only, not k3s itself. **[V]**
  - [k3s#15115][k3s15115] (Service with no endpoints hangs instead of refusing) is about
    k3s's embedded network-policy controller. Not 26.04-specific, and Cilium replaces that
    controller (`--disable-network-policy`). **[V for the cause; I for impact]**

## 3. Cilium's stated support

- **[System requirements][cilium-sysreq] (v1.20.6):** **[V]**
  - AMD64 or AArch64 hosts.
  - Linux kernel ≥ 5.10. There is no upper bound.
  - The base kernel options, including `CONFIG_DEBUG_INFO_BTF=y` (all present, §1).
  - Distribution table: "Ubuntu >= 20.04". The note says "The above list is based on
    feedback by users".
  - The only Ubuntu-specific note is for **22.04 on Raspberry Pi** (`linux-modules-extra-raspi`).
    It does not apply to 26.04 (§1).
- **Kubernetes:** Cilium 1.20 is tested on Kubernetes 1.33–1.36
  ([compatibility][cilium-k8s]), so k3s 1.36 is in range. **[V, from prior research]**
- **What Cilium's CI runs:** **[V for the files; I for the runner kernel]**
  - Full e2e (lvh VMs) runs on 5.15, 6.1, 6.6, 6.12, 6.18 and RHEL 8.10
    ([kernel-versions.yml][cilium-kernels]).
  - The BPF verifier job adds net-next, labelled 7.2 ([verifier workflow][cilium-verifier]).
  - **7.0 is not in either list.** It sits between two tested kernels.
  - Kind conformance jobs such as [`conformance-kind-proxy-embedded`][cilium-kind-proxy]
    and `k8s-kind-network-policies-e2e` run on `runs-on: ubuntu-26.04` with no lvh VM, so
    they run on the 26.04 runner's own kernel. That kernel is Ubuntu's Azure 7.0, not
    `linux-raspi`. **[I]**
- **Cilium issues that mention 26.04 or kernel 7.0** (searched 2026-12-20):
  - [cilium#43198][c43198] (Pi 5 silent TX stall): closed; it was a kernel driver bug.
    The fix is in 26.04's kernels (§4). **[V]**
  - [cilium#50260][c50260] (open): the `mount-cgroup` init container clears the
    `nsdelegate,memory_recursiveprot` flags on the node's cgroup2 root.
    - Reported on 26.04 with k3s 1.36.6. **[V]**
    - Workaround from the issue: `cgroup.autoMount.enabled=false` with
      `cgroup.hostRoot=/sys/fs/cgroup`. **[V that it was reported]**
    - The mechanism is not 26.04-specific: systemd sets those flags on 24.04 too. **[I]**
    - Effect: `MemoryLow=` protection stops passing down to child cgroups. **[V]**
  - [cilium#49943][c49943] (open): proxied TCP stalls on Ubuntu 6.8.0-149 and 7.0. The
    reporter later could not reproduce it on fresh nodes with the same kernels, and blamed
    repeated in-place Cilium up/downgrades. **[V]**
  - [cilium#47940][c47940] (open): Gateway API Envoy on two 26.04 Pi 5s. The latest
    maintainer comment points at Tailscale setting `src_valid_mark=1` (same family as
    [cilium#48706][c48706], an FQDN-proxy drop). We use Traefik, not Gateway API. **[V that
    it was said; I for impact]**
  - [cilium#49009][c49009]: socket-LB termination is off on kernels without
    `INET_DIAG_DESTROY`. Ubuntu's kernels have it (§1), and it only affects KPR, which we
    don't use. **[V]**

## 4. Known issues

### Pi 5 Ethernet (cilium#43198)

- Fix: "net: macb: add TX stall timeout callback to recover from lost TSTART write". **[V]**
  - It sits in the 26.04 raspi changelog under **linux-raspi 7.0.0-1021.21**, in the
    "[ Ubuntu: 7.0.0-38.38 ]" block ([raspi changelog][raspi-cl]).
  - So `linux-raspi` ≥ 7.0.0-1021 has it, and so does generic ≥ 7.0.0-38. **[V raspi; I
    generic, from the shared block]**
  - The current raspi kernel, 7.0.0-1024, has it. **[V]**
- **The 26.04.1 Pi image ships 7.0.0-1017, which does not.** First boot has the bug until
  `apt full-upgrade` and a reboot. Do that before installing k3s. **[V manifest; I for
  the order of steps]**
- 24.04's raspi 6.8 does not have it, and 24.04 has no newer raspi kernel
  ([prior hardware research][prior-hw]). **[V]**

### AppArmor stacking: Postgres and MetalLB (new with 26.04's kernel)

- **What happens** ([containerd#14485][ctrd14485], [k3s#15079][k3s15079]): **[V as reported]**
  - Ubuntu sets `kernel.apparmor_restrict_unprivileged_unconfined=1`.
  - k3s's runc runs unconfined, so its switch into containerd's default profile is turned
    into a stack. Container processes get the label `cri-containerd.apparmor.d//&unconfined`.
  - The default profile only allowed signals to the plain name, so processes in one
    container could not signal each other.
  - Reported victims: PostgreSQL ("could not signal for checkpoint", `pg_ctl: could not
    send stop signal`, PG 18 `io_method=worker` hangs) and MetalLB/frr-k8s supervisors.
  - One report says the stacking was "already logged but rarely led to denials" on kernel
    7.0.0-38, and "applies to every non-privileged container" on 7.0.0-42.
- **We would hit it:** our Postgres is `postgres:16-alpine` (`deploy/base/postgres/`), and
  its entrypoint stops a temporary server with `pg_ctl` on first start. **[I]**
- **Fix:** containerd v2.3.8 adds `signal` and `ptrace` rules for `{{.Name}}//&unconfined`
  ([containerd v2.3.8][ctrd-238], PR [#14590][ctrd14590]). **[V]**
  - k3s **v1.36.8+k3s1** (2026-12-16) bumps to containerd v2.3.8 ([release][k3s-1368]).
  - The fork tag `v2.3.8-k3s1.36` has the new rules in `contrib/apparmor/template.go`;
    `v2.3.7-k3s1` does not ([k3s-io/containerd][k3s-ctrd-238]). **[V]**
  - **So pin k3s ≥ v1.36.8+k3s1 on 26.04.**
- **Still open:** a stack with another host profile (`cri-containerd.apparmor.d//&<host
  profile>`, when a host profile attached by path applies inside a container) is not
  covered. The fix for that is [containerd#12887][ctrd12887], open since February.
  - A workaround from the thread: give k3s's runc a named AppArmor profile, like Ubuntu's
    own profile for `/usr/bin/runc` ([k3s#13625 comment][k3s13625-c]).
  - k3s maintainers said they would rather not ship one. **[V that it was reported; I that
    our images don't trigger it]**
- **24.04:** no reports on the GA 6.8 kernel. Every report is on 6.17 or 7.0, so 24.04 with
  the 7.0 HWE kernel would likely behave like 26.04. **[I]**
- **Test:** in a pod, `sleep 30 & kill -TERM $!` must succeed. Also check
  `dmesg | grep 'apparmor="DENIED"'` after Postgres starts.

### PostgreSQL on kernel 7.0 (Ubuntu known issue)

- Ubuntu's 26.04 known issues: "a change introduced in Linux 7.0 may cause a significant
  throughput and latency regression on PostgreSQL". Systems using huge pages are not
  affected. Workaround: enable huge pages and set `huge_pages = on`
  ([26.04 known issues][ubuntu-known]). **[V]**
- The report bisects it to commit 7dadeaa6e851, "sched: Further restrict the preemption
  modes" (v7.0-rc1). It was posted as "[PATCH 0/1] sched: Restore PREEMPT_NONE as
  default". In the thread, Andres Freund (PostgreSQL) asks for a rerun with huge pages
  ([LKML reply][lkml-preempt]). **[V]**
  - Ubuntu's 7.0 kernels are `PREEMPT_LAZY` with `PREEMPT_DYNAMIC` (§1). **[V config]**
- The regression shows under heavy lock contention on a big server; the report's numbers
  were not checked here. Our database load is small, so the impact should be small. **[I]**

### Pi-specific known issues ([26.04 known issues][ubuntu-known]) **[V]**

- CM5 and possibly other Pi 5s draw much more power at boot. Use an official 5 A supply.
- If cloud-init relies on networking, set at least one interface to `optional: false` in
  the boot partition's `network-config` (LP #2060311).
- Pi 5, 500 and CM5 need boot firmware dated **2025-02-11** or later; check with
  `sudo rpi-eeprom-update` ([Ubuntu Pi docs][ubuntu-pi-docs], [LTS summary][ubuntu-summary]).
- Ubuntu's matrix marks the Pi 5 on 26.04 as **SDC** (server, desktop, certified) and CM5
  as **SD** ([Ubuntu Pi docs][ubuntu-pi-docs]).

## 5. What changed from 24.04 that touches k3s, Cilium or Longhorn

| Area | 24.04 | 26.04 | Effect on us |
| --- | --- | --- | --- |
| Kernel | GA 6.8 (HWE 7.0); raspi 6.8 only | 7.0 on all three | Pi gets the macb fix; also gets the AppArmor and PostgreSQL changes above **[V]** |
| BTF, options, page size, VA | all present, 4K, 48-bit | the same (§1) | none **[V]** |
| cgroups | v2 by default (v1 possible) | **v1 removed**; systemd 255 → 259; `MEMCG_V1` and `CPUSETS_V1` not built | none: k3s, Cilium and Longhorn run on v2 **[V change; I effect]** |
| iptables | nft backend by default | iptables 1.8.11, nftables 1.1.6; `iptables-nft` priority 20 vs `-legacy` 10 in the postinst | none: both default to nft **[V]** |
| Legacy xtables in kernel | always built | new upstream gate `NETFILTER_XTABLES_LEGACY` (6.17+); Ubuntu sets `y` | legacy still available; only matters if something forces legacy **[V]** |
| AppArmor | 4.0.1 | **5.0.2**; "many new profiles"; stacking hits containers | needs k3s ≥ v1.36.8+k3s1 (§4) **[V]** |
| containerd, runc (distro) | — | containerd 2.2.2, runc 1.4.0 | none: k3s ships its own (containerd 2.3.8, runc 1.6.0 in v1.36.8) **[V]** |
| `sudo` | sudo.ws | **sudo-rs** (`-E` is not supported) | SETUP.md uses no `sudo -E`; keep it that way **[V grep]** |
| coreutils | GNU | **uutils rust-coreutils** (`cp`, `mv`, `rm` still GNU) | the k3s install script uses coreutils; it passed k3s's 26.04 validation **[V change; I effect]** |
| initramfs | initramfs-tools | **dracut** | none expected **[I]** |
| Time sync | systemd-timesyncd | **chrony** (new installs) | none; etcd needs synced clocks either way **[I]** |
| `/tmp` | disk | **tmpfs** | none for k3s **[I]** |
| Pi firmware | no stated minimum | EEPROM ≥ 2025-02-11 | check before install **[V]** |
| Longhorn modules | `nvme_tcp` from modules-extra (per Longhorn) | in the main modules package | none **[V]** |
| Support | to May 2029 | to **May 2031** | longer **[V]** |

Sources: [LTS summary][ubuntu-summary], [changes and known issues][ubuntu-known], the
package indexes and `iptables` postinst from `resolute`, and §1.

## 6. Longhorn

- **[Longhorn 1.13 matrix][lh-113]** "Verified Operating Systems": SLES 16.0, SLE Micro 6.1,
  RHEL 10.2, **Ubuntu 26.04**. Kubernetes 1.36 is the tested version. AMD64 and ARM64.
  **[V]**
  - The page adds that this "does not imply that Longhorn exclusively supports these
    distributions". **[V]**
  - **24.04 is not on the 1.13 list.** It is on 1.12's (Ubuntu 24.04, 26.04;
    [1.12 matrix][lh-112]) and 1.11's (22.04, 24.04). **[V]**
- Packages Longhorn V1 needs are in the 26.04 images: `open-iscsi` 2.1.11, `cryptsetup`
  2.8.4 ([raspi manifest][m-raspi], [amd64 manifest][m-amd64]). `nfs-common` (RWX) is not
  in the manifests and must be installed. **[V for the manifests]**
- Longhorn 26.04 issues: only [longhorn#13072][lh13072] (the preflight CLI wanted
  `linux-modules-extra` on 26.04), fixed in 1.12. **[V]**

## 7. Answer for the map

- **26.04 qualifies on both architectures.** k3s 1.36 and Longhorn list it, Cilium's
  requirements are met, and its raspi kernel is the only Ubuntu Pi kernel with the macb fix.
  **[V]**
- Conditions for the plan:
  - k3s **≥ v1.36.8+k3s1** (AppArmor fix). **[V]**
  - On a Pi: `apt full-upgrade` and reboot to raspi ≥ 7.0.0-1021 before k3s; EEPROM
    ≥ 2025-02-11. **[V]**
  - Burn-in tests on a Pi 5 and on an x86 node:
    - Postgres start and restart;
    - a signal inside a pod;
    - `dmesg` for AppArmor denials;
    - Cilium FQDN rules;
    - cross-node pod traffic under load.
    - Kernel 7.0 is between Cilium's tested kernels. **[I]**
  - Decide on cilium#50260's workaround (`cgroup.autoMount.enabled=false`) only if we set
    `MemoryLow=` anywhere. **[I]**

## Open questions for the user

- Pin k3s at v1.36.8+k3s1 or later? Earlier 1.36 patches break Postgres on 26.04.
- Turn on huge pages for Postgres (the Ubuntu workaround), or accept the 7.0 regression at
  our load?
- Should the burn-in include the residual AppArmor case (containerd#12887), or wait for a
  report that touches our images?

## Sources

[t172]: https://github.com/pedagog-org/pedagog/issues/172
[t166]: https://github.com/pedagog-org/pedagog/issues/166
[prior-cilium]: https://github.com/pedagog-org/pedagog/blob/research/cilium-host-rules/docs/research/2026-12-19-cilium-host-rules.md
[prior-hw]: https://github.com/pedagog-org/pedagog/blob/research/cluster-hardware/docs/research/2026-12-20-cluster-hardware.md
[k3s-matrix]: https://www.suse.com/suse-k3s/support-matrix/all-supported-versions/k3s-v1-36/
[k3s-req]: https://docs.k3s.io/installation/requirements
[k3s14576]: https://github.com/k3s-io/k3s/issues/14576
[k3s15079]: https://github.com/k3s-io/k3s/issues/15079
[k3s13625]: https://github.com/k3s-io/k3s/issues/13625
[k3s13625-c]: https://github.com/k3s-io/k3s/issues/13625#issuecomment-7482394722
[k3s14915]: https://github.com/k3s-io/k3s/issues/14915
[k3s15115]: https://github.com/k3s-io/k3s/issues/15115
[k3s-1368]: https://github.com/k3s-io/k3s/releases/tag/v1.36.8%2Bk3s1
[k3s-ctrd-238]: https://github.com/k3s-io/containerd/blob/v2.3.8-k3s1.36/contrib/apparmor/template.go
[ctrd14485]: https://github.com/containerd/containerd/issues/14485
[ctrd14590]: https://github.com/containerd/containerd/pull/14590
[ctrd12887]: https://github.com/containerd/containerd/pull/12887
[ctrd-238]: https://github.com/containerd/containerd/releases/tag/v2.3.8
[cilium-sysreq]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/operations/system_requirements.rst
[cilium-k8s]: https://docs.cilium.io/en/stable/network/kubernetes/compatibility/
[cilium-kernels]: https://github.com/cilium/cilium/blob/v1.20.6/.github/actions/e2e/kernel-versions.yml
[cilium-verifier]: https://github.com/cilium/cilium/blob/v1.20.6/.github/workflows/tests-datapath-verifier.yaml
[cilium-kind-proxy]: https://github.com/cilium/cilium/blob/v1.20.6/.github/workflows/conformance-kind-proxy-embedded.yaml
[c43198]: https://github.com/cilium/cilium/issues/43198
[c50260]: https://github.com/cilium/cilium/issues/50260
[c49943]: https://github.com/cilium/cilium/issues/49943
[c47940]: https://github.com/cilium/cilium/issues/47940
[c48706]: https://github.com/cilium/cilium/issues/48706
[c49009]: https://github.com/cilium/cilium/issues/49009
[lh-113]: https://www.suse.com/suse-longhorn/support-matrix/all-supported-versions/longhorn-v1-13-x/
[lh-112]: https://www.suse.com/suse-longhorn/support-matrix/all-supported-versions/longhorn-v1-12-x/
[lh13072]: https://github.com/longhorn/longhorn/issues/13072
[ports-raspi]: http://ports.ubuntu.com/ubuntu-ports/pool/main/l/linux-raspi/
[ports-linux]: http://ports.ubuntu.com/ubuntu-ports/pool/main/l/linux/
[archive-linux]: http://archive.ubuntu.com/ubuntu/pool/main/l/linux/
[raspi-cl]: https://changelogs.ubuntu.com/changelogs/pool/main/l/linux-raspi/linux-raspi_7.0.0-1024.24/changelog
[m-raspi]: https://cdimage.ubuntu.com/releases/26.04/release/ubuntu-26.04.1-preinstalled-server-arm64+raspi.manifest
[m-amd64]: https://releases.ubuntu.com/26.04/ubuntu-26.04.1-live-server-amd64.manifest
[m-arm64]: https://cdimage.ubuntu.com/releases/26.04/release/ubuntu-26.04.1-live-server-arm64.manifest
[ubuntu-summary]: https://documentation.ubuntu.com/release-notes/26.04/summary-for-lts-users/
[ubuntu-known]: https://documentation.ubuntu.com/release-notes/26.04/changes-since-previous-interim/
[ubuntu-pi-docs]: https://ubuntu.com/hardware/docs/boards/how-to/ubuntu_supported/raspberry-pi/
[ubuntu-cycle]: https://ubuntu.com/about/release-cycle
[lkml-preempt]: https://lkml.iu.edu/hypermail/linux/kernel/2604.0/06736.html

- k3s: [v1.36 support matrix][k3s-matrix], [requirements][k3s-req], [v1.36.8+k3s1][k3s-1368],
  issues [#14576][k3s14576], [#15079][k3s15079], [#13625][k3s13625], [#14915][k3s14915],
  [#15115][k3s15115]; [k3s-io/containerd template.go][k3s-ctrd-238].
- containerd: [#14485][ctrd14485], [#14590][ctrd14590], [#12887][ctrd12887],
  [v2.3.8][ctrd-238].
- Cilium: [system requirements][cilium-sysreq], [compatibility][cilium-k8s],
  [CI kernels][cilium-kernels], [verifier workflow][cilium-verifier],
  [kind-proxy workflow][cilium-kind-proxy]; issues [#43198][c43198], [#50260][c50260],
  [#49943][c49943], [#47940][c47940], [#48706][c48706], [#49009][c49009].
- Longhorn: [1.13 matrix][lh-113], [1.12 matrix][lh-112], [#13072][lh13072].
- Ubuntu: [LTS summary][ubuntu-summary], [changes and known issues][ubuntu-known],
  [Pi docs][ubuntu-pi-docs], [release cycle][ubuntu-cycle], [raspi changelog][raspi-cl],
  image manifests ([raspi][m-raspi], [amd64][m-amd64], [arm64][m-arm64]), and the
  `resolute`/`resolute-updates` package indexes on `ports.ubuntu.com` and
  `archive.ubuntu.com`.
- Kernel configs: `/boot/config-7.0.0-1024-raspi` from
  `linux-modules-7.0.0-1024-raspi_7.0.0-1024.24_arm64.deb`, and `/boot/config-7.0.0-48-generic`
  from `linux-modules-7.0.0-48-generic_7.0.0-48.48_{arm64,amd64}.deb`. Upstream
  `NETFILTER_XTABLES_LEGACY`: `net/netfilter/Kconfig` at v7.0 (absent at v6.16, present at
  v6.17).
