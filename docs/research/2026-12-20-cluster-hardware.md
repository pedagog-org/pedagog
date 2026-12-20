# Which machines can run a node

Date: 2026-12-20. Ticket: [#167][t167] (map [#166][t166]).

Question: which candidate machines can run a node of this cluster (Ubuntu 24.04 with a BTF
kernel, k3s 1.36, Cilium 1.20 host-name rules), and what does each need? Candidates: Raspberry
Pi CM5 in a Turing Pi 2, Turing RK1, Raspberry Pi 5, and old Intel x86 PCs. This note records
facts and does not recommend purchases.

Builds on [the Cilium host-rules research][prior] (BTF is required; Ubuntu `linux-raspi` 6.8
has BTF, 4K pages and 48-bit VA; cilium#43198; Envoy needs more than 39 VA bits). That work is
not repeated here.

Legend: **[V]** verified against the cited primary source (for kernel configs: the
`/boot/config-*` file extracted from the `.deb`); **[I]** inferred.

---

## TL;DR

- **Raspberry Pi 5: can run a node.** Ubuntu certifies 24.04 on it. The kernel has BTF, 4K
  pages and 48-bit VA. One concern: the Pi 5 Ethernet "silent TX stall" bug (cilium#43198).
  The fix is in Ubuntu 26.04's raspi kernel but not in 24.04's. **[V]**
- **Old Intel x86 PCs: can run a node.** Ubuntu's generic kernel (6.8, or the 7.0 HWE kernel)
  has BTF and 4K pages. The real limits are CPU level, RAM and disks (see §4). **[V]**
- **CM5 in a Turing Pi 2: blocked by the board, not by Ubuntu.** Ubuntu 24.04 supports CM5
  and its kernel carries the CM5 device trees. **[V]** But:
  - Turing does not list CM5 as supported, and the CM4 adapter lists only CM4. **[V]**
  - The BMC's USB flasher only recognises the CM4's USB ID. **[V code; I that flashing fails]**
  - On the Turing Pi 2, a CM4 gets no M.2 NVMe. CM5 has the same single PCIe lane, so it
    likely gets none either. **[V for CM4; I for CM5]**
- **Turing RK1: no well-supported Ubuntu 24.04.** Turing's official images are Ubuntu 22.04
  on the vendor 5.10 kernel. **[V]**
  - The community 24.04 image (`ubuntu-rockchip`, vendor kernel 6.1) has BTF, 4K pages and
    48-bit VA. But the project is archived, and its kernel last got an update on 2024-09-29.
    **[V]**
  - What remains is community or do-it-yourself: Armbian (community board with no
    maintainer), or mainline U-Boot plus Ubuntu's generic kernel. Ubuntu's generic kernel
    does ship the RK1 device tree. **[V for the parts; I that the combination works]**
- On every Ubuntu kernel checked, BTF is on, pages are 4K and VA is 48 bits, so the Pi 4's
  Envoy crash (39-bit VA) and the Pi 5's 16K pages under Raspberry Pi OS do not apply.
  **[V]**

## 1. What every node needs (from the stack)

- **Cilium 1.20.6** needs AMD64 or AArch64, Linux ≥ 5.10, and `CONFIG_DEBUG_INFO_BTF=y`
  ([system requirements][cilium-sysreq]). **[V]**
- **k3s** needs x86_64, armhf or arm64. A server needs at least 2 cores and 2 GB RAM; an agent
  needs 1 core and 512 MB ([k3s requirements][k3s-req]). **[V]**
  - "etcd is write intensive; SD cards and eMMC cannot handle the IO load": servers should
    use an SSD. **[V]**
  - On Raspberry Pi, cgroups may need `cgroup_memory=1 cgroup_enable=memory` in
    `/boot/firmware/cmdline.txt`. The separate `linux-modules-extra-raspi` VXLAN package is
    needed only on Ubuntu 21.10 to 23.10, not on 24.04. **[V]**
  - On 24.04, `vxlan`, `geneve`, `xt_TPROXY`, `xt_socket`, `cls_bpf` and `sch_ingress` are
    all in the main `linux-modules-6.8.0-1068-raspi` package. **[V]**
- **Longhorn 1.13.1** ([install][lh-install], [best practices][lh-best]): **[V]**
  - Kubernetes ≥ 1.34 (k3s 1.36 qualifies).
  - The V1 engine needs open-iscsi (`iscsi_tcp`) and ext4 or XFS.
  - Minimum recommended: 3 nodes, 4 vCPU and 4 GiB RAM per node.
  - Disks: SSD/NVMe is recommended (HDD is "verified"), and a dedicated disk rather than the
    root disk is recommended for production.
  - Performance tuning mentions 10 Gbps between nodes. All four candidates here have 1 GbE
    as standard. **[I]**
  - The V2 (SPDK) engine adds: kernel ≥ 6.7, 2 GiB of huge pages, a dedicated core, local
    NVMe, the `vfio_pci`, `uio_pci_generic` and `nvme-tcp` modules, and **SSE4.2 on AMD64**.

### Kernel configs checked

Every value is from `/boot/config-*` inside the package. Package sources:
[noble-updates ports][ports] (arm64), [noble-updates archive][archive] (amd64), and the
[jjriek/rockchip PPA][rk-ppa] (noble).

| Option | raspi 6.8.0-1068 (Pi 5, CM5) | generic 6.8.0-155 amd64 | generic 6.8.0-155 arm64 | HWE 7.0.0-44 amd64 | rockchip 6.1.0-1026 (RK1) |
| --- | --- | --- | --- | --- | --- |
| DEBUG_INFO_BTF / _MODULES | y / y | y / y | y / y | y / y | y / y |
| BPF_SYSCALL, BPF_JIT, CGROUP_BPF | y | y | y | y | y |
| NET_CLS_BPF, NET_SCH_INGRESS | m | m | m | m | m |
| VXLAN, GENEVE | m | m | m | m | m |
| XT_TARGET_TPROXY, XT_TARGET_CT, XT_MATCH_SOCKET | m | m | m | m | m |
| NETFILTER_XT_SET, IP_SET_HASH_IP | m | m | m | m | m |
| NETKIT | y | y | y | y | not present (6.1 predates it) |
| Page size | 4K | 4K (x86) | 4K | 4K (x86) | 4K |
| ARM64_VA_BITS | 48 | n/a (4-level, or 5-level with LA57) | 48 | n/a | 48 |
| BLK_DEV_NVME, SATA_AHCI | m, m | m, m | m, m | m, m | y, y |
| ISCSI_TCP, DM_CRYPT (Longhorn V1) | m, m | m, m | m, m | m, m | m, m |
| NVME_TCP, VFIO_PCI, UIO_PCI_GENERIC (Longhorn V2) | m, m, m | m, m, m | m, m, m | m, m, m | m, y, m |

All **[V]**.

- On x86, `PGTABLE_LEVELS=5` is compiled in, but 5-level paging is used only on CPUs with
  LA57 (recent server parts). Old desktop CPUs run 4-level paging: 47-bit user VA, more than
  Envoy's tcmalloc needs. **[I]**
- NETKIT is only needed if Cilium's netkit datapath mode is chosen; the default is veth. **[I]**

### Which kernel each image installs

- Pi: the `ubuntu-24.04.5-preinstalled-server-arm64+raspi` manifest ships
  `linux-image-6.8.0-1064-raspi`. It updates to 6.8.0-1068 ([manifest][raspi-manifest]).
  **[V]**
- **There is no HWE kernel for raspi on 24.04.** noble-updates has only `linux-raspi`
  6.8 and `linux-raspi-realtime`. The Pi stays on 6.8 for the life of 24.04. **[V]**
- x86 and generic arm64: the 24.04.5 live-server ISOs ship GA `linux-generic` 6.8.0-139
  ([amd64 manifest][amd64-manifest]). `linux-generic-hwe-24.04` is now 7.0.0-44. **[V]**
- Ubuntu 26.04 LTS is out, with raspi kernel 7.0.0-1024 in resolute-updates. Ubuntu's Pi
  download page now offers only 26.04 and Core 24 ([download page][ubuntu-pi-dl]), but the
  24.04.3 to 24.04.5 raspi images are still listed ([Ubuntu Pi docs][ubuntu-pi-docs]). **[V]**

## 2. Raspberry Pi 5

- **Image:** Ubuntu Server 24.04.5 preinstalled `arm64+raspi` image, kernel `linux-raspi`
  6.8 ([cdimage][cdimage-2404]). **[V]**
  - Ubuntu's support matrix marks the Pi 5 on 24.04 as **S D C** (server, desktop,
    certified) ([Ubuntu Pi docs][ubuntu-pi-docs]). **[V]**
  - That page gives no minimum EEPROM date for 24.04; for 26.04 the minimum is 2025-02-11.
    The image includes `rpi-eeprom` ([manifest][raspi-manifest]). **[V]**
- **BTF, page size, VA bits:** BTF on, 4K pages, 48-bit VA (table above). **[V]**
  - Raspberry Pi OS's Pi 5 kernel uses 16K pages, and that concern (flannel/VXLAN on 16K)
    does not apply to Ubuntu. **[V config]**
- **Known Cilium problems:**
  - [cilium#43198][c43198], the RP1/macb Ethernet "silent TX stall", was closed on
    2026-09-02. **[V]**
    - Root cause: "the Cadence macb driver on BCM2712/RP1 losing a TSTART write, nothing on
      the Cilium side". It was also reproduced with Calico and flannel.
    - Fix: mainline commit `e438ec3e9e95` ("net: macb: add TX stall timeout callback…", in
      v7.2), plus raspberrypi/linux PR #7340 on rpi-6.18.y.
    - Ubuntu 26.04's `linux-raspi` has it from **7.0.0-1021**
      ([7.0.0-1024 changelog][raspi-cl-70]). **[V]**
    - Ubuntu 24.04's `linux-raspi` **6.8.0-1068 does not** (no `TSTART` entry in its
      [changelog][raspi-cl-68]). **[V]**
    - All reports were on 6.17, 6.18 or 7.0 kernels. None was on 6.8, so whether 6.8 is
      affected is unknown. **[I]**
    - Workarounds from the issue: `ethtool -K eth0 tso off sg off` at boot (both must be
      off), or reload `macb`. **[V that they were reported; not tested]**
  - [cilium#47940][c47940] (open): Gateway API Envoy loses same-node backend replies on two
    Pi 5s running Ubuntu 26.04, kernel 7.0 raspi. It is about Gateway API (we use Traefik),
    not host rules. **[V that it is reported; I that it does not affect us]**
- **Storage for Longhorn:**
  - One PCIe 2.0 x1 lane through the FFC connector, so one NVMe drive via the M.2 HAT+ or
    HAT+ Compact. Gen 3 is "not certified" and "might be unstable"
    ([M.2 HAT+ docs][m2hat]). **[V]**
  - USB 3 for SATA/USB SSDs. **[I]**
  - To give Longhorn a dedicated disk, boot from SD or USB and keep NVMe for data, or the
    reverse. Not from SD if the node is a k3s server (etcd). **[I from §1]**
- **Boot and flashing:**
  - Write the image to SD, USB or NVMe ("on the CM4 or Pi 5, NVMe storage")
    ([Ubuntu Pi docs][ubuntu-pi-docs]). **[V]**
  - The EEPROM bootloader boots NVMe when `BOOT_ORDER` includes mode `6`, and boots NVMe
    automatically when no SD card is present ([NVMe boot][rpi-nvme], [M.2 HAT+][m2hat]).
    **[V]**
  - Ubuntu has no `raspi-config`; the boot order is set with `rpi-eeprom-config`. **[I]**
- **Rules it out?** No. The open risk is the macb stall on a 6.8 kernel. **[I]**

## 3. Raspberry Pi CM5 in a Turing Pi 2

- **Image:** the same Ubuntu 24.04 `arm64+raspi` image and kernel as the Pi 5.
  - The matrix marks CM5 on 24.04 as **S D** (supported, not certified)
    ([Ubuntu Pi docs][ubuntu-pi-docs]). **[V]**
  - `linux-modules-6.8.0-1068-raspi` ships `bcm2712-rpi-cm5-cm4io.dtb`, `-cm5-cm5io.dtb`
    and the `cm5l` (Lite) variants. **[V]**
  - CM5 entries were added to noble's `flash-kernel`
    ([LP#2086774][lp-cm5-fk], [LP#2097008][lp-cm5l-fk]). **[V from bug titles]**
- **BTF, page size, VA bits:** the same kernel as the Pi 5: BTF on, 4K, 48-bit. **[V]**
- **Known Cilium problems:** the same as the Pi 5. CM5 is "loosely based on Raspberry Pi 5"
  ([CM5 datasheet][cm5-ds]), with the same BCM2712 SoC and RP1 Ethernet, so cilium#43198
  likely applies. **[I]**
- **Turing Pi 2 support:**
  - Turing's [supported modules][tp-modules] list RK1, CM4 ("requires adapter board") and
    Jetsons. **CM5 is not listed.** **[V]**
  - The [CM4 adapter][tp-cm4a] page lists "Compatible compute modules: Raspberry Pi CM4".
    **[V]**
  - CM5 is "mostly compatible" with CM4 carriers. Its datasheet lists pin changes (Appendix
    B) ([CM5 datasheet][cm5-ds]): **[V]**
    - pin 92 `RUN_PG` → `PWR_Button`;
    - the CM4's CAM0 and DSI0 pins become two USB 3.0 ports;
    - pin 111 → `VBUS_EN`;
    - a 5 V / 2.5 A power budget.
    - What these do on the Turing Pi 2's adapter is not documented. **[I]**
  - Community reports on the Turing Pi forum are mixed: "not currently supported" versus "a
    direct replacement". I could not read the thread (HTTP 429), so treat these as
    unverified ([forum][tp-forum-cm5]).
- **Storage for Longhorn:**
  - CM5 has one PCIe Gen 2 lane, 16/32/64 GB eMMC (none on CM5 Lite), and two USB 3.0
    ports ([CM5 datasheet][cm5-ds]). **[V]**
  - On the Turing Pi 2, the M.2 slots are listed for RK1 (PCIe 3.0 x4) and Jetsons. The
    docs say: "the Raspberry Pi CM4 does not support connections via an M.2 (NVMe) port"
    ([specs][tp-specs]). **[V]**
  - CM5's one lane would go the same way, to the node's own peripheral: node 1 or 2 Mini
    PCIe, node 3 two SATA ports, node 4 USB 3. **[I]** So:
    - only the node 3 slot gets SATA SSDs;
    - nodes 1 and 2 need a Mini PCIe SATA or NVMe adapter;
    - node 4 gets USB 3.
- **Boot and flashing:**
  - For CM4, Turing documents rpiboot over the board's USB port, with the node switched by
    `tpi usb` ([CM4 flashing][tp-cm4-flash]). **[V]**
  - The BMC's own flasher (`bmcd`) matches only USB ID `0x0a5c:0x2711` (BCM2711, the CM4)
    ([rpiboot.rs][bmcd-rpiboot]). The BMC firmware packages raspberrypi/usbboot
    **v2021.07.01** ([buildroot package][bmc-usbboot]), which predates CM5. **[V]**
    - CM5 enumerates as `0x2712` ([usbboot main.c][usbboot]). **[V]**
    - So the BMC's "Flash node" would not detect a CM5. **[I]**
  - Flashing from a PC with current rpiboot over the board's USB port may work, since CM5
    uses nRPIBOOT on the same pin 93 ([CM5 datasheet][cm5-ds]). **[I, untested]**
- **Rules it out?** On current evidence, yes, for the Turing Pi 2:
  - it is not on Turing's supported list;
  - the BMC cannot flash it;
  - it likely gets no M.2 NVMe.
  - This is a board problem. A CM5 on another carrier (for example the CM5IO, which has an
    M.2 slot) would be in the same position as a Pi 5. **[I]**

## 4. Turing RK1 (RK3588) in a Turing Pi 2

- **Image:**
  - Turing's [RK1 flashing docs][tp-rk1] list three images: Ubuntu 22.04 Server and Desktop
    "based on the BSP Linux 5.10", and an experimental 22.04 server on mainline. **[V]**
    - The [product page][tp-rk1-product] says "full support for Ubuntu 22.04". There is
      **no official 24.04.** **[V]**
  - Those images are built by Joshua Riek's [ubuntu-rockchip][ubuntu-rockchip], which
    offered 24.04 with "Rockchip Linux 6.1". The repository is **archived** (last push
    2025-09-13; last release v2.4.0, 2024-10-23). **[V]**
  - Its noble kernel comes from the [jjriek/rockchip PPA][rk-ppa]. The newest is
    `linux-rockchip` **6.1.0-1026.26, published 2024-09-29**, so it has had no kernel
    security updates since then. **[V]**
  - Other routes to an Ubuntu 24.04 userspace, none official:
    - **Armbian:** `turing-rk1.csc` is a community board with an empty `BOARD_MAINTAINER`.
      It offers `vendor` (6.1), `current` and `edge` kernels ([board config][armbian-rk1]).
      **[V]**
    - **Ubuntu's generic arm64 kernel plus mainline U-Boot:**
      - The generic 6.8 package ships `rockchip/rk3588-turing-rk1.dtb`, and has
        `ARCH_ROCKCHIP=y` and `PCIE_ROCKCHIP_DW_HOST=y`. **[V]**
      - Mainline's RK1 device tree (added 2023-10, `2806a69f3fef`) enables `gmac1`,
        `pcie3x4`, `pcie2x1l1` and `sdhci` at v6.8 ([dtsi at v6.8][rk1-dtsi]). **[V]**
      - Mainline U-Boot has `turing-rk1-rk3588_defconfig` ([U-Boot rockchip docs][uboot-rk]).
        **[V]**
      - Ubuntu's own `u-boot-rockchip` (2025.10) has no RK3588 targets (only rk3328 and
        rk3399 boards). **[V]**
      - The EDK2 UEFI port does not list RK1 ([edk2-rk3588][edk2]). **[V]**
      - So the bootloader would be built and maintained by us. **[I]**
- **BTF, page size, VA bits:**
  - `ubuntu-rockchip` 6.1.0-1026: BTF on (`DEBUG_INFO=y`, DWARF5, pahole 1.25), 4K pages,
    48-bit VA. **[V]**
  - Armbian's `linux-rk35xx-vendor.config` and `linux-rockchip64-current.config` set
    `DEBUG_INFO_BTF=y` and `ARM64_VA_BITS_48=y` ([kernel configs][armbian-kcfg]). **[V
    config; I that published images keep BTF]**
  - Ubuntu generic arm64: see the table. **[V]**
  - The 22.04 BSP 5.10 kernel was not checked, because it is not 24.04.
- **Known Cilium problems:**
  - None found for RK3588 or RK1 in cilium/cilium.
  - The one RK3588-adjacent hit, [cilium#44216][c44216], was a 6.18.5 BPF verifier
    regression on Talos. It was a kernel bug and is closed. **[V]**
- **Storage for Longhorn (best of the four boards):**
  - On the Turing Pi 2, each node's M.2 slot gets PCIe 3.0 x4 for RK1. RK1 can also use
    Mini PCIe (nodes 1 and 2), SATA (node 3) and USB 3 (node 4) ([specs][tp-specs]). **[V]**
  - Turing: "NVMe – supported on each node". **[V]**
- **Boot and flashing:**
  - With BMC firmware 2.x: BMC UI "Flash Node" or `tpi flash` (rockusb, about 8 min per GB).
    Or from a PC with `rkdeveloptool` after `tpi usb -n N flash` ([RK1 flashing][tp-rk1]).
    **[V]**
  - The bootloader must stay on eMMC. Boot order: NVMe, SATA, USB, eMMC.
    `ubuntu-rockchip-install` copies a running system to NVMe or SATA. **[V]**
- **Rules it out?** Not the kernel: the community kernel meets every Cilium requirement.
  **It fails the "official or well-supported Ubuntu 24.04 image" test.** **[V]**
  - The official image is 22.04.
  - The 24.04 image's kernel is unmaintained.
  - The remaining paths are community-maintained (Armbian) or self-maintained (U-Boot plus
    the generic kernel).
  - The product page also shows "Notify Me" rather than a price, so availability is unclear.
    **[I]**

## 5. Old Intel x86 PCs

- **Image:** Ubuntu Server 24.04.5 live-server amd64 ISO. It installs GA `linux-generic` 6.8;
  HWE 7.0 is optional ([amd64 manifest][amd64-manifest]). **[V]**
  - Ubuntu's stated amd64 minimums: 1.5 GB RAM and 5 GB disk for an ISO install; 3 GB and
    25 GB suggested ([system requirements][ubuntu-sysreq]). That page names no CPU level and
    no firmware type. **[V]**
- **BTF, page size, VA bits:** BTF on, 4K pages, 4-level paging (47-bit user VA) on non-LA57
  CPUs. **[V config; I for the runtime]**
- **Known Cilium problems:** none found specific to x86 desktops. amd64 is Cilium's
  primary platform. **[I]**
- **What "old" can mean, as bounds:**
  - **CPU level.**
    - Ubuntu's amd64 baseline is still x86-64-v1. 25.10 added an opt-in `amd64v3` variant,
      and 26.04 did not change the default ([Ubuntu announcement][ubuntu-amd64v3]). So any
      64-bit Intel CPU boots Ubuntu. **[V]**
    - Workloads can raise the bar:
      - Longhorn's V2 engine needs SSE4.2, i.e. x86-64-v2 ([Longhorn install][lh-install]).
        **[V]**
      - RHEL 9 userspace targets x86-64-v2 and RHEL 10 targets x86-64-v3
        ([Red Hat][rh-v3]). Container images built on UBI 9 or 10 would inherit that. **[V
        for RHEL; I for images we might run]**
      - cilium/proxy (Envoy) sets no `-march` flags in its Bazel config, so no extra level is
        expected. **[I]**
    - Practical reading:
      - v2 is about Nehalem (2008) and later Core CPUs. Core 2 is v1 only.
      - v3 needs AVX2 (Haswell, 2013, and later Core i-series). Many Pentium and Celeron
        parts lack AVX until about 2020.
      - Check with `/lib64/ld-linux-x86-64.so.2 --help` ("supported" levels). **[I]**
  - **CPU and RAM.** Longhorn recommends 4 vCPU and 4 GiB per node, and a k3s server needs 2
    cores and 2 GB. That rules out old dual-core, 2 to 4 GB machines as Longhorn nodes,
    though they could be agents with no Longhorn disk. **[V numbers; I conclusion]**
  - **Firmware.** UEFI and legacy BIOS both boot Ubuntu 24.04. **[I]** Secure Boot is not
    needed.
    - Booting from NVMe needs a firmware NVMe driver, which most pre-2015 boards lack. Such
      a machine can boot from SATA and still give an NVMe drive on a PCIe adapter to
      Longhorn. **[I]**
  - **Disks.** SATA (AHCI) is universal on these machines; NVMe through an M.2 slot or a PCIe
    adapter. Both drivers are in the kernel (table). **[V config]**
  - **NIC.** Common onboard Intel (`e1000e`, `igb`) and Realtek (`r8169`) drivers are
    built. **[V config]**
- **Boot and flashing:** USB installer, or PXE. Nothing board-specific. **[I]**
- **Rules it out?** No, as long as the machine is x86-64 with enough cores, RAM and a
  dedicated SSD. **[I]**

## 6. Comparison

| | Raspberry Pi 5 | CM5 in Turing Pi 2 | Turing RK1 | Old Intel x86 PC |
| --- | --- | --- | --- | --- |
| Ubuntu 24.04 image | Official, certified (`arm64+raspi`) | Official, supported (same image) | **None official** (22.04 only); community 24.04 is archived | Official (amd64 ISO) |
| Kernel | `linux-raspi` 6.8 (no HWE) | `linux-raspi` 6.8 | vendor 6.1 (last update 2024-09) or DIY generic | `linux-generic` 6.8 or HWE 7.0 |
| BTF / page / VA | y / 4K / 48 | y / 4K / 48 | y / 4K / 48 | y / 4K / 47-bit user (4-level) |
| Known Cilium-relevant issue | macb TX stall (#43198); fix not in 24.04's 6.8 | same (same SoC and RP1) [I] | none found | none found |
| Longhorn storage | 1× NVMe (PCIe 2.0 x1 HAT) or USB 3 | **No M.2** [I]; SATA only in node 3, Mini PCIe in nodes 1–2, USB 3 in node 4 | M.2 NVMe PCIe 3.0 x4 per node, plus SATA in node 3 | SATA, plus NVMe via M.2 or a PCIe card |
| Boot / flash | SD, USB or NVMe; EEPROM `BOOT_ORDER` | eMMC via rpiboot; **BMC flasher only knows CM4** | BMC "Flash node" or `rkdeveloptool`; bootloader on eMMC | USB or PXE; UEFI or BIOS |
| Rules it out? | No | **Yes on the Turing Pi 2** (unsupported module, no BMC flashing, no NVMe) | **Yes for "well-supported 24.04"** (official 22.04; 24.04 kernel unmaintained) | No, if ≥ 4 cores, ≥ 4 GiB and an SSD; v2 or v3 CPU only if workloads need it |

## 7. Things that change the plan's assumptions

- **24.04 on the Pi pins the kernel to 6.8 with no HWE path.** The macb stall fix shipped in
  26.04's raspi kernel and not in 24.04's. Whether 6.8 is affected is untested. **[V/I as
  above]**
- **Mixed processors.** The architecture doc says grading and session pods "aren't pinned
  yet: every cluster so far has one processor" (`docs/ARCHITECTURE.md`, build targets).
  - Mixing arm64 boards with x86 PCs means those pods need arch-aware scheduling, and every
    image needs both architectures.
  - Kaniko build pods are already pinned by `kubernetes.io/arch`. **[V repo]**
- **Network.** Every candidate has 1 GbE as standard. On the Turing Pi 2 all four nodes
  share one onboard 1 Gbps switch (RTL8370MB) ([specs][tp-specs]). Longhorn's performance
  guidance assumes 10 Gbps. **[V numbers; I impact]**

[t167]: https://github.com/pedagog-org/pedagog/issues/167
[t166]: https://github.com/pedagog-org/pedagog/issues/166
[prior]: https://github.com/pedagog-org/pedagog/blob/research/cilium-host-rules/docs/research/2026-12-19-cilium-host-rules.md
[cilium-sysreq]: https://github.com/cilium/cilium/blob/v1.20.6/Documentation/operations/system_requirements.rst
[k3s-req]: https://docs.k3s.io/installation/requirements
[lh-install]: https://longhorn.io/docs/latest/deploy/install/
[lh-best]: https://longhorn.io/docs/latest/best-practices/
[ports]: http://ports.ubuntu.com/ubuntu-ports/dists/noble-updates/main/binary-arm64/
[archive]: http://archive.ubuntu.com/ubuntu/dists/noble-updates/main/binary-amd64/
[rk-ppa]: https://launchpad.net/~jjriek/+archive/ubuntu/rockchip
[raspi-manifest]: https://cdimage.ubuntu.com/releases/24.04/release/ubuntu-24.04.5-preinstalled-server-arm64+raspi.manifest
[amd64-manifest]: https://releases.ubuntu.com/24.04/ubuntu-24.04.5-live-server-amd64.manifest
[cdimage-2404]: https://cdimage.ubuntu.com/releases/24.04/release/
[ubuntu-pi-dl]: https://ubuntu.com/download/raspberry-pi
[ubuntu-pi-docs]: https://ubuntu.com/hardware/docs/boards/how-to/ubuntu_supported/raspberry-pi/
[ubuntu-sysreq]: https://ubuntu.com/server/docs/reference/installation/system-requirements/
[ubuntu-amd64v3]: https://discourse.ubuntu.com/t/introducing-architecture-variants-amd64v3-now-available-in-ubuntu-25-10/71312
[raspi-cl-70]: https://changelogs.ubuntu.com/changelogs/pool/main/l/linux-raspi/linux-raspi_7.0.0-1024.24/changelog
[raspi-cl-68]: https://changelogs.ubuntu.com/changelogs/pool/main/l/linux-raspi/linux-raspi_6.8.0-1068.72/changelog
[c43198]: https://github.com/cilium/cilium/issues/43198
[c47940]: https://github.com/cilium/cilium/issues/47940
[c44216]: https://github.com/cilium/cilium/issues/44216
[m2hat]: https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/accessories/m2-hat-plus/about.adoc
[rpi-nvme]: https://github.com/raspberrypi/documentation/blob/master/documentation/asciidoc/computers/raspberry-pi/boot-nvme.adoc
[cm5-ds]: https://datasheets.raspberrypi.com/cm5/cm5-datasheet.pdf
[usbboot]: https://github.com/raspberrypi/usbboot
[lp-cm5-fk]: https://bugs.launchpad.net/bugs/2086774
[lp-cm5l-fk]: https://bugs.launchpad.net/bugs/2097008
[tp-modules]: https://docs.turingpi.com/docs/turing-pi2-supported-compute-modules
[tp-specs]: https://docs.turingpi.com/docs/turing-pi2-specs-and-io-ports
[tp-cm4a]: https://turingpi.com/product/cm4-adapter/
[tp-cm4-flash]: https://docs.turingpi.com/docs/raspberry-pi-cm4-flashing-os
[tp-rk1]: https://docs.turingpi.com/docs/turing-rk1-flashing-os
[tp-rk1-product]: https://turingpi.com/product/turing-rk1/
[tp-forum-cm5]: https://forum.turingpi.com/t/23484197/rpi-cm5
[bmcd-rpiboot]: https://github.com/turing-machines/bmcd/blob/master/bmcd/src/usb_boot/rpiboot.rs
[bmc-usbboot]: https://github.com/turing-machines/BMC-Firmware/blob/master/tp2bmc/package/raspberrypi-target-usbboot/raspberrypi-target-usbboot.mk
[ubuntu-rockchip]: https://github.com/Joshua-Riek/ubuntu-rockchip
[armbian-rk1]: https://github.com/armbian/build/blob/main/config/boards/turing-rk1.csc
[armbian-kcfg]: https://github.com/armbian/build/tree/main/config/kernel
[rk1-dtsi]: https://github.com/torvalds/linux/blob/v6.8/arch/arm64/boot/dts/rockchip/rk3588-turing-rk1.dtsi
[uboot-rk]: https://github.com/u-boot/u-boot/blob/main/doc/board/rockchip/rockchip.rst
[edk2]: https://github.com/edk2-porting/edk2-rk3588
[rh-v3]: https://developers.redhat.com/articles/2024/01/02/exploring-x86-64-v3-red-hat-enterprise-linux-10
