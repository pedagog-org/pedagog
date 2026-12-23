# Pedagog — Setup Guide

## Prerequisites

- All nodes running a supported Linux distribution (Raspberry Pi OS or Debian/Ubuntu)
- `kubectl` installed on your local machine
- `open-iscsi` installed and enabled on every node (required by Longhorn):
  ```sh
  # Debian/Ubuntu/RPi OS
  sudo apt-get install -y open-iscsi
  sudo systemctl enable --now iscsid

  # Fedora/RHEL
  sudo dnf install -y iscsi-initiator-utils
  sudo systemctl enable --now iscsid
  ```
- Network connectivity between all nodes
- Firewalld disabled (or pod traffic allowed) — firewalld blocks pod-to-pod traffic by default:
  ```sh
  # Fedora/RHEL/Asahi Linux
  sudo systemctl disable --now firewalld

  # Alternative: allow only pod traffic (10.42.0.0/16 is k3s's default pod CIDR;
  # change this if you override --cluster-cidr at install time)
  sudo firewall-cmd --permanent --zone=trusted --add-interface=cni0
  sudo firewall-cmd --permanent --zone=trusted --add-source=10.42.0.0/16
  sudo firewall-cmd --reload
  ```
- An unused IP range on the cluster subnet for MetalLB (prod only — see Phase 2)
- A Cloudflare API token with `Zone:DNS:Edit` permission for your domain's zone

---

## Local Development

Working on the Rust crates doesn't need the cluster. For the crates that touch
Postgres (`store`, `jobs`), bring up a local dev database in podman:

```sh
cargo xtask db-up       # start postgres:16-alpine (db/user 'pedagog', localhost:5432)
cargo xtask db-prepare  # apply migrations + refresh the committed .sqlx/ offline cache
cargo xtask db-shell    # psql into it
cargo xtask db-down     # stop it (keeps the named volume)
```

`DATABASE_URL` defaults to `postgres://pedagog:pedagog@localhost:5432/pedagog`.
CI compiles offline via the committed `.sqlx/` cache (`SQLX_OFFLINE=true`); only
regenerating that cache needs a live DB.

### Agent worktrees

A new worktree has no `target/`, so its first build compiles everything. Before that build,
`cargo xtask seed-target` in the worktree clones the warm build in the main checkout's
`target/seed/` into it (an APFS clone, macOS only) and makes our sources newer than it, so
only our crates rebuild. It finds the seed through git, so it needs no setup in the
worktree. The seed refreshes itself in the background when origin/main's `Cargo.lock` or
toolchain changes; the first one is by hand:

```sh
cargo xtask seed-target --refresh   # in the main checkout: build target/seed at origin/main (minutes)
cargo xtask seed-target             # in a new worktree, before its first build
cargo xtask seed-target --stats     # checkouts per seed commit, bytes each worktree has written since
```

A new worktree has no `examples/` either (an opt-in submodule): `cargo xtask examples`
fetches it into that worktree, when a test or an upload needs it.

Without a seed, it warns and the worktree builds cold. Each seeding is logged in
`target/seed/uses.log`. `--stats` counts files written after the clone, not `du`, which counts
the shared clone blocks again in every worktree.

### Web UI

The web UI (`crates/web`) is a Leptos app compiled to WebAssembly and built with
[trunk](https://trunkrs.dev); the wasm target comes with `rust-toolchain.toml`.

```sh
brew install trunk   # or: cargo install trunk --locked
cargo xtask kind-api        # in one terminal: the api (and Mailpit, GlitchTip) from kind
cargo xtask web-dev         # in another: http://localhost:3000, /api/ proxied to the api
cargo xtask web-build       # the static files, into target/web
cargo xtask web-test        # component tests in headless Chrome (fetches a matching chromedriver)
cargo xtask web-budget      # the first load against its 1 MB (gzipped) budget; over it warns
```

### Registry interfaces

Each registry interface (`registries/<id>`, e.g. `registries/open-vsx`) is a submodule
with its own workspace, taking the contract crate (`crates/registry`) by a git pin. To try
an unmerged contract change against one:

```sh
git submodule update --init registries/open-vsx
cargo xtask registry-dev open-vsx   # build + test it against this checkout's crates/registry
```

It patches the pin for that run only and restores the interface's `Cargo.lock` after
(if interrupted, `git -C registries/open-vsx checkout Cargo.lock`). Once the contract
change merges, bump the `rev` in the interface's `Cargo.toml` there.

### Local cluster (kind)

To exercise in-cluster builds without the Pi cluster, run the platform on a local
[kind](https://kind.sigs.k8s.io/) cluster inside the podman machine. This is not k3s
(different Kubernetes version and storage), so the real cluster still needs its own run.

One-time setup (macOS):

```sh
brew install kind kubectl
podman machine stop && podman machine set --rootful && podman machine start
```

Rootful mode switches podman to a separate container store; containers created before
the switch are still reachable with `podman --connection podman-machine-default …`.

```sh
cargo xtask kind-up                     # (re)create the cluster, recipes/ mounted into the node
cargo xtask kind-load all               # build the jobs and api images, load them into the node
                                        # (and restart their deployments once deployed)
cargo xtask kind-deploy                 # the CRDs, then deploy/overlays/kind; let the node pull from the registry;
                                        # wait until jobs has stored the pinned ingredients
cargo xtask kind-upgrade                # as production upgrades: build the images, set up the backups and
                                        # copy the objects, stop api and jobs, back up, load the images,
                                        # kind-deploy, start both (the first migrates)
cargo xtask kind-backup                 # a manual backup (kind's nightly ones are suspended)
cargo xtask kind-restore [<backup>] [--what …] [--check] [--newer keep|delete]
                                        # restore one, as in Restoring (default latest-nightly)
cargo xtask kind-restore-check          # back up, change, restore and check (the nightly e2e runs it)
cargo xtask kind-rebuild --wait         # build the OS images (`force=true` to rebuild them)
cargo xtask kind-add-admin <email>      # the first admin
cargo xtask kind-login <email> [name]   # log a persona in with the code from Mailpit (target/kind/<name>)
cargo xtask kind-as <name> <hammer args>  # hammer as that persona
cargo xtask kind-api                    # forward the api (:18082), Mailpit (:18025), GlitchTip (:18000)
cargo xtask e2e [filter…]               # the end-to-end tests through the api
cargo xtask review <PR> [--fresh] [--assignment <dir>]
                                        # kind on a PR's build, reviewer@ and student@kind.local in
                                        # course `review`; prints where (.claude/skills/review)
cargo xtask kind-down                   # delete the cluster
```

`kind-load` also tells the podman machine to leave podman's build cache alone
(`/etc/tmpfiles.d/pedagog-buildah-cache.conf`). The cache (cargo's downloads and compiled
dependencies) lives in the machine's `/var/tmp`, where systemd otherwise deletes whatever
sat unused for 30 days, and the next build fails on a crate with no source. If that has
already happened, clear it once: `podman machine ssh -- 'sudo rm -rf /var/tmp/buildah-cache-*/*'`.
With podman on the host itself (Linux), `kind-load` prints the one `sudo` command instead.

The kind overlay generates dev-only secrets (password `pedagog`) and runs `jobs` in dev
mode: no build at startup, Kaniko reads the recipes mounted into the node, and
`kind-rebuild` is the trigger. Results land in the in-cluster registry
(`registry-service.pedagog-data.svc:5000`) and in the `os_builds` / `build_runs` tables.

Assignments: build the OS image first (`cargo xtask kind-rebuild`), make yourself admin and
staff and create a course (`cargo xtask kind-add-admin you@kind.local`, `cargo xtask kind-login
you@kind.local me`, `cargo xtask kind-as me users role you@kind.local staff`, `cargo xtask kind-as me
courses create demo "Demo"`), then, after `cargo xtask examples` (once), `cargo xtask
kind-as me upload examples/linked-list-python -c demo --wait` checks, packs and uploads the
example; `jobs` stores it in Garage, builds it with Kaniko, validates the reference
solution, and `--wait` prints the verdict. `kind-deploy` also configures containerd so
the node pulls images from the in-cluster registry (validation pods run the
built image); clusters created by `kind-up` already have containerd's per-registry config
enabled, and older ones get it (with a containerd restart) on the first run.

Workspace session hosts are `https://<host>.ws.localhost:18443` (`kind-up` maps the port;
a cluster made before that needs `kind-up` again). Their certificate comes from a CA made
in the cluster, new with each cluster; to open them in a browser without a warning, trust
it on your own machine (macOS):

```sh
kubectl --context kind-pedagog -n pedagog-sessions get secret ws-tls \
  -o 'go-template={{index .data "ca.crt" | base64decode}}' > target/kind-ws-ca.crt
sudo security add-trusted-cert -d -r trustRoot -k /Library/Keychains/System.keychain target/kind-ws-ca.crt
```

Remove the old one ("Pedagog kind sessions CA" in Keychain Access) after a new `kind-up`.

---

## Pinned Versions

| Component | Version |
| --- | --- |
| k3s | v1.31.4+k3s1 |
| Longhorn | v1.7.2 |
| MetalLB | v0.14.9 |
| cert-manager | v1.16.2 |
| Traefik | v3.2.3 (the image and its CRDs) |
| Postgres | 16-alpine |
| Registry | 2 |
| `k8s-openapi` feature (crate) | `v1_32` — nearest offered by k8s-openapi 0.28 (kube 4.2); compatible with k3s 1.31 for the stable Job/Pod/ConfigMap APIs |

---

## Phase 0 — k3s Install

### Server node (first node)

**Dev:**

```sh
curl -sfL https://get.k3s.io | INSTALL_K3S_VERSION=v1.31.4+k3s1 sh -s - \
  --disable=traefik \
  --disable=local-storage
```

**Prod:** also disable k3s's built-in ServiceLB, because prod uses MetalLB (Phase 2) and
k3s says to turn ServiceLB off when another load balancer runs
([k3s docs](https://docs.k3s.io/networking/networking-services#disabling-servicelb)):

```sh
curl -sfL https://get.k3s.io | INSTALL_K3S_VERSION=v1.31.4+k3s1 sh -s - \
  --disable=traefik \
  --disable=local-storage \
  --disable=servicelb
```

> **Already installed prod without `--disable=servicelb`?** On the server node, re-run the
> prod command above with every flag (the installer drops any flag you leave out); it
> restarts k3s. Agent nodes need no change. Then check that ServiceLB's pods are gone:
>
> ```sh
> kubectl get daemonset -n kube-system | grep svclb   # should print nothing
> ```
>
> If any remain, delete them: `kubectl delete daemonset -n kube-system <name>`.

> **Apple Silicon / 16K page kernels (e.g. Asahi Linux):** Add `--flannel-backend=host-gw`
> to the server command above. The default VXLAN backend breaks pod-to-pod networking on kernels
> with a 16K page size.

Note the node token for joining agents:

```sh
cat /var/lib/rancher/k3s/server/node-token
```

### Agent nodes (RPi cluster only)

Get the server's IP address:

```sh
ip addr show | grep 'inet ' | grep -v 127.0.0.1
```

Run on each additional node, substituting the server IP and token from above:

```sh
curl -sfL https://get.k3s.io | INSTALL_K3S_VERSION=v1.31.4+k3s1 \
  K3S_URL=https://<server-ip>:6443 \
  K3S_TOKEN=<node-token> \
  sh -
```

### Configure kubectl

**On the server node itself:**

```sh
mkdir -p ~/.kube && sudo cat /etc/rancher/k3s/k3s.yaml > ~/.kube/config
```

**On a separate local machine:**

Copy `/etc/rancher/k3s/k3s.yaml` from the server node to `~/.kube/config` and replace
`127.0.0.1` with the server node's IP.

---

## Phase 1 — Secrets

Copy `.env.example` to `.env` and fill in the values:

```sh
cp .env.example .env
# edit .env with your values
```

Then create the secrets:

```sh
set -a && source .env && set +a

kubectl create namespace cert-manager
kubectl create secret generic cloudflare-api-token \
  --from-literal=api-token="$CF_API_TOKEN" \
  --namespace=cert-manager

kubectl create namespace pedagog-data
kubectl create secret generic postgres-credentials \
  --from-literal=password="$POSTGRES_PW" \
  --namespace=pedagog-data

# jobs service reads its DATABASE_URL from a secret in its own namespace
kubectl create namespace pedagog-builds
kubectl create secret generic pedagog-jobs-db \
  --from-literal=url="postgres://pedagog:${POSTGRES_PW}@postgres-service.pedagog-data.svc:5432/pedagog" \
  --namespace=pedagog-builds

# The api reads its DATABASE_URL from its own namespace too
kubectl create namespace pedagog-system
kubectl create secret generic pedagog-api-db \
  --from-literal=url="postgres://pedagog:${POSTGRES_PW}@postgres-service.pedagog-data.svc:5432/pedagog" \
  --namespace=pedagog-system
# Only if the mail relay wants a login:
[ -n "$SMTP_USER" ] && kubectl create secret generic pedagog-api-smtp \
  --from-literal=user="$SMTP_USER" --from-literal=password="$SMTP_PASSWORD" \
  --namespace=pedagog-system

# GlitchTip (error tracking): its database role's password and URL, Django's
# secret key, the mail relay, and its superuser (the bootstrap Job creates both)
kubectl create secret generic glitchtip-db \
  --from-literal=password="$GLITCHTIP_DB_PW" \
  --from-literal=url="postgres://glitchtip:${GLITCHTIP_DB_PW}@postgres-service.pedagog-data.svc:5432/glitchtip" \
  --namespace=pedagog-data
kubectl create secret generic glitchtip-secrets \
  --from-literal=secret-key="$(openssl rand -hex 32)" \
  --from-literal=email-url="$GLITCHTIP_EMAIL_URL" \
  --from-literal=admin-email="$GLITCHTIP_ADMIN_EMAIL" \
  --from-literal=admin-password="$GLITCHTIP_ADMIN_PW" \
  --namespace=pedagog-data

# Garage object store: cluster RPC secret (64 hex chars) and admin API token
kubectl create secret generic garage-secrets \
  --from-literal=rpc-secret="$(openssl rand -hex 32)" \
  --from-literal=admin-token="$(openssl rand -hex 32)" \
  --namespace=pedagog-data

# The platform's S3 key (Garage format: GK + 24 hex chars, 64-hex secret). The
# bootstrap Job imports it with read/write on the `pedagog` bucket only; jobs
# reads it from its own namespace.
GARAGE_KEY_ID="GK$(openssl rand -hex 12)"; GARAGE_KEY_SECRET="$(openssl rand -hex 32)"
for ns in pedagog-data pedagog-builds; do
  kubectl create secret generic garage-s3-key \
    --from-literal=access-key-id="$GARAGE_KEY_ID" \
    --from-literal=secret-access-key="$GARAGE_KEY_SECRET" \
    --namespace="$ns"
done

# The workspace copies' key, which only the api holds: the bootstrap Job imports
# it with read/write on the `pedagog-workspaces` bucket only.
WS_KEY_ID="GK$(openssl rand -hex 12)"; WS_KEY_SECRET="$(openssl rand -hex 32)"
for ns in pedagog-data pedagog-system; do
  kubectl create secret generic garage-workspaces-key \
    --from-literal=access-key-id="$WS_KEY_ID" \
    --from-literal=secret-access-key="$WS_KEY_SECRET" \
    --namespace="$ns"
done

# Backups' two keys, only in pedagog-data (see Backups): the bootstrap Job gives
# the backups key read on the app buckets and read/write on `pedagog-backups`,
# and the restore key read on `pedagog-backups` and read/write on the app buckets.
for k in backups restore; do
  kubectl create secret generic garage-$k-key \
    --from-literal=access-key-id="GK$(openssl rand -hex 12)" \
    --from-literal=secret-access-key="$(openssl rand -hex 32)" \
    --namespace=pedagog-data
done
```

Keep `.env` and your kubeconfig somewhere safe, off the cluster: backups don't cover
Secrets, and `.env` recreates them.

---

## Before Applying Overlays

Edit the ClusterIssuer for your target overlay and set your contact email and domain:

```yaml
# deploy/overlays/dev/cluster-issuer.yaml
# deploy/overlays/prod/cluster-issuer.yaml
spec:
  acme:
    email: <your-email>   # Let's Encrypt sends expiry notifications here
```

Build and push the `jobs` images, then point the overlay at them (substitute your
registry IP from `kubectl get svc registry-service -n pedagog-data`). `pedagog/jobs`
is the service, with the recipes baked in; `pedagog/jobs-init` (~66 MB) has only its
binary, for the initContainers of every test run and build, so a node pulls the big
image only for builds; `pedagog/daemon` runs beside code-server in every workspace
session's pod:

```sh
podman build -f crates/jobs/Containerfile -t <registry-ip>:5000/pedagog/jobs:dev .
podman build -f crates/jobs/Containerfile --target init -t <registry-ip>:5000/pedagog/jobs-init:dev .
podman build -f crates/jobs/Containerfile --target daemon -t <registry-ip>:5000/pedagog/daemon:dev .
podman push <registry-ip>:5000/pedagog/jobs:dev
podman push <registry-ip>:5000/pedagog/jobs-init:dev
podman push <registry-ip>:5000/pedagog/daemon:dev
```

Then edit for your target overlay:

- `deploy/overlays/{dev,prod}/kustomization.yaml` → `images:` `newName` = `<registry-ip>:5000/pedagog/jobs`
- **dev:** `deploy/overlays/dev/patches/jobs-dev.yaml` → set both host paths to your recipes checkout on the node, and `PEDAGOG_JOBS_INIT_IMAGE` to the pushed ref
- **prod:** `deploy/overlays/prod/patches/jobs-prod.yaml` → the registry in `PEDAGOG_JOBS_INIT_IMAGE` (its tag follows the jobs image's). Prod images are tagged by release, not `dev`: build, push and set the tag as in [Upgrades and Rollback](#upgrades-and-rollback) (Upgrading, steps 1 and 2)

---

## Phase 2 — Storage and Load Balancing

### Dev

Dev uses k3s's built-in ServiceLB (Klipper) for `LoadBalancer` services — no MetalLB needed.
Only Longhorn is required in this phase:

```sh
kubectl apply -k deploy/base/longhorn
kubectl wait --for=condition=ready pod \
  --selector=app=longhorn-manager \
  --namespace=longhorn-system \
  --timeout=300s
```

### Prod

Prod uses MetalLB for stable L2 LoadBalancer IPs, with k3s's ServiceLB disabled
(`--disable=servicelb`, Phase 0). Before applying, edit
`deploy/overlays/prod/metallb-pool.yaml` and replace the placeholder with unused IPs
on your subnet (carve them out of your router's DHCP pool):

```yaml
spec:
  addresses:
    - 192.168.1.210-192.168.1.220  # replace with your range
```

Then apply:

```sh
kubectl apply -k deploy/base/longhorn
kubectl wait --for=condition=ready pod \
  --selector=app=longhorn-manager \
  --namespace=longhorn-system \
  --timeout=300s

kubectl apply -k deploy/base/metallb
kubectl wait --for=condition=ready pod \
  --selector=app=metallb,component=controller \
  --namespace=metallb-system \
  --timeout=120s
```

---

## Phase 3 — Platform Infrastructure

Apply twice: the first pass registers cert-manager's and Traefik's CRDs; the second
applies resources that depend on them (the ClusterIssuer, the sessions' Certificate).

```sh
# dev
kubectl apply -k deploy/overlays/dev
kubectl apply -k deploy/overlays/dev

# or prod
kubectl apply -k deploy/overlays/prod
kubectl apply -k deploy/overlays/prod
```

---

## Phase 4 — Configure Registry Access on Each Node

Get the registry's external IP:

```sh
kubectl get svc registry-service -n pedagog-data
```

- **Dev:** Klipper assigns the node's own IP (e.g. `192.168.1.23`).
- **Prod:** MetalLB assigns an IP from the pool configured in Phase 2.

On **each k3s node**, create or update `/etc/rancher/k3s/registries.yaml`,
substituting the actual IP:

```yaml
mirrors:
  "<registry-ip>:5000":
    endpoint:
      - "http://<registry-ip>:5000"
configs:
  "<registry-ip>:5000":
    tls:
      insecure_skip_verify: true
```

Then restart k3s on each node:

```sh
# server node
sudo systemctl restart k3s

# agent nodes
sudo systemctl restart k3s-agent
```

To push images to the registry from the host machine, configure podman to treat it as
insecure. Create `/etc/containers/registries.conf.d/pedagog-registry.conf`:

```toml
[[registry]]
location = "<registry-ip>:5000"
insecure = true
```

---

## Phase 5 — Assignment Builds and Grading

`jobs` takes assignment uploads, builds them with Kaniko and validates them, then takes
submissions and grades them; the defaults suit a small cluster. Set these on the `pedagog-jobs` Deployment when they don't:

| Env var | Default | Notes |
| --- | --- | --- |
| `PEDAGOG_BLOCKED_CIDRS` | (none) | Extra ranges excluded from `mode: allow` egress; private, shared (`100.64.0.0/10`) and link-local ranges (which cover the cluster, node IPs and the LAN) are always excluded |
| `PEDAGOG_BUILD_CACHE` | `true` | Kaniko layer cache in `<registry>/pedagog/cache` |
| `PEDAGOG_ASSIGNMENT_BUILD_DEADLINE` | `1800` | Seconds |
| `PEDAGOG_VALIDATION_DEADLINE` | `600` | Seconds |
| `PEDAGOG_VALIDATION_CPU` / `_MEMORY` | `1` / `1Gi` | Per validation pod |
| `PEDAGOG_RUN_NAMESPACE` | `pedagog-grading` | Where validation and grading pods run |
| `PEDAGOG_GRADING_DEADLINE` | `600` | Seconds |
| `PEDAGOG_GRADING_CPU` / `_MEMORY` | `1` / `1Gi` | Per grading pod |
| `PEDAGOG_MAX_RUNNING_TESTS` | (none) | Optional ceiling on test runs at once; otherwise the namespace's quota and the scheduler decide |
| `PEDAGOG_MAX_SUBMISSION_BYTES` / `PEDAGOG_MAX_SUBMISSION_FILES` | 50 MiB / 1000 | Submission ceiling; an assignment's `max_size` can only lower it |
| `PEDAGOG_MAX_UPLOAD_BYTES` / `PEDAGOG_MAX_UNPACKED_BYTES` / `PEDAGOG_MAX_UPLOAD_FILES` | 50 MiB / 200 MiB / 10 000 | Upload limits |

- **Test-run namespace:** validation (and grading) pods run in `pedagog-grading`, with
  their own quota (`deploy/base/grading/resource-quota.yaml`: three 1-CPU runs at once by
  default; raise it with your nodes). They start as root with a few added capabilities
  (see ARCHITECTURE.md, Assignment Uploads), so the namespace enforces Pod Security
  `baseline`; `restricted` would refuse them.
- **Network policies:** `jobs` installs the test-run policies in `pedagog-grading` itself
  at startup (RBAC in `deploy/base/grading/rbac.yaml`); the cluster's CNI must enforce
  NetworkPolicy (k3s does). Each run waits until its policies are in force before
  starting (`await-egress`, which probes CoreDNS on port 9153: keep the CoreDNS metrics
  port enabled, as k3s does by default).
- **Registry pulls:** validation and grading pods pull the built image by its in-cluster name
  (`registry-service.pedagog-data.svc:5000/...`) through each node's containerd, which
  can't resolve cluster DNS. Add that name to each node's
  `/etc/rancher/k3s/registries.yaml` (Phase 4), pointing at the registry's IP, and
  restart k3s:

  ```yaml
  mirrors:
    "registry-service.pedagog-data.svc:5000":
      endpoint:
        - "http://<registry-ip>:5000"
  ```
- **Uploading:** through the api (Phase 6): `hammer upload <dir> -c <course> --wait`
  (with `HAMMER_RECIPES` set for the local check). Add `--regrade [--notify changed]` to
  regrade every student's latest submission once the new build is current.
- **Submitting:** `hammer submit <assignment> <files|dir|archive> --wait` prints the
  receipt, then the results. Only assignments on the `upload` platform take submissions
  for now.
- **Capacity:** test runs wait in jobs' queue until there's room; if submissions sit
  queued, look at `pedagog-grading`'s quota (`kubectl -n pedagog-grading describe
  resourcequota`) and pending pods before raising anything.
- **Disk:** images are the biggest consumer: assignment images in the registry's volume,
  and every image a node has pulled in its image store.
  - Put the image store on an SSD, not the SD card, on Pis (k3s:
    `/var/lib/rancher/k3s/agent/containerd`; symlink or mount it before installing).
  - Let the kubelet remove unused images before the disk fills, e.g. in
    `/etc/rancher/k3s/config.yaml`:

    ```yaml
    kubelet-arg:
      - image-gc-high-threshold=80
      - image-gc-low-threshold=70
      - eviction-hard=nodefs.available<10%,imagefs.available<10%
    ```

  - The registry is cleaned nightly (03:00 UTC, `PEDAGOG_REGISTRY_CLEANUP_AT` on jobs);
    to clean it now, `kubectl -n pedagog-builds port-forward svc/pedagog-jobs 18081:8080`
    and `curl -X POST localhost:18081/internal/registry/cleanup`, then
    `kubectl -n pedagog-data logs job/registry-gc`.
  - Disk warnings (over 80%) and errors (over 90%) reach GlitchTip (Phase 7): a node's
    disk or image store (`pedagog-disk` DaemonSet; if a node's image store lives
    elsewhere, patch its `images` hostPath), the registry's volume, Postgres's.

## Phase 6 — The api and Login

The api is the public entry point: people log in with a code sent to their email.

1. **Image:** build and push `pedagog/api` like the jobs images
   (`podman build -f crates/api/Containerfile -t <registry-ip>:5000/pedagog/api:<tag> .`),
   and set it in the overlay's `images:`.
2. **Hostname and certificate:** in `deploy/base/api/ingress.yaml` (or an overlay
   patch), replace `REPLACE-WITH-HOSTNAME`; cert-manager's `letsencrypt` issuer gets
   the certificate. Set `PEDAGOG_PUBLIC_URL` to `https://<hostname>` (links in emails).
3. **Mail:** set on the `pedagog-api` Deployment:

   | Env var | Default | Notes |
   | --- | --- | --- |
   | `PEDAGOG_SMTP_HOST` | (required) | The relay |
   | `PEDAGOG_SMTP_TLS` | `none` | `none` (a trusted relay), `starttls` or `tls` |
   | `PEDAGOG_SMTP_PORT` | 25 / 587 / 465 | By TLS mode |
   | `PEDAGOG_SMTP_USER` / `_PASSWORD` | (none) | From the `pedagog-api-smtp` Secret (Phase 1), only if the relay wants a login |
   | `PEDAGOG_MAIL_FROM_NAME` / `_ADDRESS` | `Pedagog` / (required) | The sender |
   | `PEDAGOG_MAIL_REPLY_TO` | (none) | Optional |
   | `PEDAGOG_MAIL_PER_SECOND` | 5 | Notices sent per second per replica (keep under the relay's limit) |
   | `PEDAGOG_JOBS_URL` | `http://pedagog-jobs.pedagog-builds.svc:8080` | Where uploads and submissions go |
   | `PEDAGOG_MAX_UPLOAD_BYTES` | 50 MiB | The largest assignment archive passed on (match `jobs`') |
   | `PEDAGOG_REGISTRY_URL` | `http://registry-{id}.pedagog-registries.svc:8080` | Where a registry's interface answers (`{id}` is the registry's id) |
   | `PEDAGOG_INSTANCE_TARGET` | the api's own processor | `linux-arm64` or `linux-x64`: what sessions run on, for lock warnings. Clusters that mix architectures aren't supported yet |
   | `PEDAGOG_WEB_DIR` | `/usr/share/pedagog/web` (in the image) | The web UI's files, served outside `/api`; unset: the api alone |
   | `PEDAGOG_DEV_SIGN_IN` | unset (kind: `1`) | Testing mode: the login page signs in as anyone, no code. Never set it where real people sign in |

4. **The first admin:**

   ```sh
   kubectl -n pedagog-system exec deploy/pedagog-api -- /usr/local/bin/pedagog-api add-admin you@ufl.edu
   hammer login --api https://<hostname> --email you@ufl.edu
   hammer whoami
   ```

Then let an instructor create their course (or create it for them with
`--instructor`), and fill it:

```sh
hammer users role prof@ufl.edu staff                    # admin: prof may create courses
hammer courses create cop3502-f26 "COP3502 (Fall 2026)" # prof: and teaches it
hammer use cop3502-f26                                  # or -c on each command, or a course.yml
hammer members import canvas-gradebook.csv              # students; --sync also drops missing ones
hammer members add ta@ufl.edu --role grader
hammer members list
hammer members show gator                               # part of an email or name
hammer upload ./linked-list --wait                      # build and validate
hammer assignments list
hammer dates set linked-list --open always --due 2026-09-08T23:59:00-04:00
hammer visibility show linked-list                      # what students see of each test
hammer visibility set linked-list --error hidden         # e.g. on an exam
hammer results list linked-list                         # one row per student who submitted
hammer results show linked-list gator                   # one student, in full
hammer results release linked-list
hammer submit linked-list ./my-solution --wait          # a staff submission
hammer submit linked-list ./fixed --for albert.gator@ufl.edu --at last
hammer submissions linked-list --for albert.gator@ufl.edu
```

A course repo can carry a `course.yml` at its root (`course: cop3502-f26`, optionally
`api: https://<hostname>`); every command run inside it uses that course.

Admins find people with `hammer users list --role staff`, `hammer users show <email or
name>`, and every course with `hammer courses list --all --search cop3502`.

**Upgrading:** stop both, apply, start both: see [Upgrades and Rollback](#upgrades-and-rollback).

On kind: `cargo xtask kind-load api`, `cargo xtask kind-deploy`, `cargo xtask kind-add-admin <email>`, then
`cargo xtask kind-api` port-forwards the api (http://localhost:18082) and Mailpit's inbox
(http://localhost:18025), where the login code arrives.

---

## Phase 7 — Error Tracking (GlitchTip)

`api` and `jobs` report every warning and error (and panic) to GlitchTip, which groups
repeats and emails alerts. It runs in `pedagog-data` as one process, with its database
in our Postgres; nothing leaves the cluster.

1. **Hostname:** in `deploy/base/glitchtip/` (or an overlay patch), replace
   `REPLACE-WITH-GLITCHTIP-HOSTNAME` (ingress and `GLITCHTIP_DOMAIN`, e.g.
   `glitchtip.<domain>`) and `REPLACE-WITH-SENDER-ADDRESS`. Apply; the
   `glitchtip-bootstrap` Job creates its role, database and superuser (from Phase 1's
   Secrets; re-runnable: `kubectl -n pedagog-data delete job glitchtip-bootstrap`, then
   apply again).
2. **Projects:** sign in at `https://<glitchtip host>` as the superuser, create an
   organization and a project per service (`api`, `jobs`; platform Rust), and copy each
   project's DSN (Settings → Client Keys). Under Alerts, add an email alert.
3. **DSNs:** give each service its DSN with the host swapped for the internal Service,
   so events stay in the cluster:

   ```sh
   # https://<key>@<glitchtip host>/1  ->  http://<key>@glitchtip.pedagog-data.svc:8000/1
   kubectl -n pedagog-system create secret generic pedagog-api-sentry --from-literal=dsn=<api DSN>
   kubectl -n pedagog-builds create secret generic pedagog-jobs-sentry --from-literal=dsn=<jobs DSN>
   kubectl -n pedagog-system rollout restart deploy/pedagog-api
   kubectl -n pedagog-builds rollout restart deploy/pedagog-jobs
   ```

   Each logs `reporting warnings and errors to PEDAGOG_SENTRY_DSN's host` at start.
   Without the Secret (`PEDAGOG_SENTRY_DSN` unset), nothing is reported; a malformed DSN
   stops the service from starting.

Events are kept 90 days (`GLITCHTIP_RETENTION_DAYS`). It needs about 256–512 MiB.

On kind: the overlay sets dev secrets (superuser `admin@pedagog.dev` / `pedagog-dev`) and
mails Mailpit; `cargo xtask kind-api` also forwards GlitchTip (http://localhost:18000).

---

## Phase 8 — Workspace Sessions' Infrastructure

Sessions themselves arrive later (`docs/plans/2026-12-15-workspace-sessions.md`); the
infrastructure they run on is part of the base already. Each session is served at its own
host, `<assignment>-<code>.ws.<hostname>`, through Traefik.

1. **DNS:** a wildcard record, `*.ws.<hostname>`, to the same address as `<hostname>`
   (Traefik's load balancer IP, `kubectl get svc traefik-service -n pedagog-system`).
2. **Certificate:** in `deploy/base/sessions/certificate.yaml`, replace
   `REPLACE-WITH-HOSTNAME`. cert-manager's `letsencrypt` issuer gets one wildcard
   certificate (`ws-tls` in `pedagog-sessions`) over DNS-01, so the Cloudflare token
   (Phase 1) must cover that zone.
3. **Capacity:** the `pedagog-sessions` quota (`deploy/base/sessions/resource-quota.yaml`)
   is how many sessions run at once: eight at the default 0.25 CPU and 512 MiB each.
   Raise it with your nodes.
4. **Network policies:** the namespace lets only Traefik in, and out only to the api (no
   DNS); as for test runs, the CNI must enforce NetworkPolicy (k3s does).

---

## Upgrades and Rollback

An upgrade is planned downtime, a minute or two: schedule it outside exams. `api` and
`jobs` stop, the new version is applied, and both start on it; the first to start runs
the new migrations, once, under a lock. Old and new code never run against the same
schema: each refuses a database with migrations it doesn't know. A crash needs none of
this: Kubernetes restarts the pod on the same version.

### Upgrading

1. **Images, tagged by release** (the release's commit), from a checkout of it. Keep
   the previous release's in the registry: a rollback deploys them again. Never reuse a
   tag: a node that has it keeps its copy.

   ```sh
   TAG=$(git rev-parse --short=12 HEAD)
   R=<registry-ip>:5000/pedagog
   podman build -f crates/api/Containerfile -t $R/api:$TAG .
   podman build -f crates/jobs/Containerfile -t $R/jobs:$TAG .
   podman build -f crates/jobs/Containerfile --target init -t $R/jobs-init:$TAG .
   podman build -f crates/jobs/Containerfile --target daemon -t $R/daemon:$TAG .
   for i in api jobs jobs-init daemon; do podman push $R/$i:$TAG; done
   ```

2. **Point the overlay at them:** both images' `newTag` (jobs-init's and the daemon's follow jobs'):

   ```sh
   sed -i.bak "s/newTag: .*/newTag: $TAG/" deploy/overlays/prod/kustomization.yaml
   rm deploy/overlays/prod/kustomization.yaml.bak
   ```

3. **Note the release running now and the database's migration** (a rollback goes back
   to both):

   ```sh
   kubectl -n pedagog-system get deploy pedagog-api -o jsonpath='{.spec.template.spec.containers[0].image}'
   kubectl -n pedagog-data exec deploy/postgres -- \
     psql -U pedagog -d pedagog -tAc 'SELECT max(version) FROM _sqlx_migrations'
   ```

4. **Set up this release's backups, and copy the day's objects** while the old version
   still serves, so the backup after the stop only catches up. Every upgrade does this,
   so the first onto a release with backups (or with changed ones) gets one:

   ```sh
   kubectl -n pedagog-data delete job garage-bootstrap --ignore-not-found
   kubectl apply -f deploy/base/garage/configmap.yaml -f deploy/base/garage/network-policy.yaml \
     -f deploy/base/garage/bootstrap-job.yaml
   kubectl -n pedagog-data wait --for=condition=complete job/garage-bootstrap --timeout=300s
   kubectl kustomize deploy/overlays/prod | kubectl apply -l app.kubernetes.io/part-of=pedagog-backup -f -
   J=objects-$(date +%s)    # objects-*: the objects only
   kubectl -n pedagog-data create job --from=cronjob/postgres-backup $J
   ```

   Wait for it as in step 6; it ends `backup: objects copied`.

5. **Stop both,** and wait until their pods are gone:

   ```sh
   kubectl -n pedagog-system scale deploy/pedagog-api --replicas=0
   kubectl -n pedagog-builds scale deploy/pedagog-jobs --replicas=0
   kubectl -n pedagog-system wait --for=delete pod -l app=pedagog-api --timeout=120s
   kubectl -n pedagog-builds wait --for=delete pod -l app=pedagog-jobs --timeout=120s
   ```

6. **Back up** (a rollback's downs drop what the new release added, data included):

   ```sh
   J=upgrade-$(date +%s)    # upgrade-*: kept as an upgrade backup
   kubectl -n pedagog-data create job --from=cronjob/postgres-backup $J
   until kubectl -n pedagog-data get job $J -o jsonpath='{.status.conditions[*].type}' \
     | grep -qE 'Complete|Failed'; do sleep 5; done
   kubectl -n pedagog-data logs job/$J --all-containers | grep -E '^(backup|pg_)'
   ```

   It ends `backup: done: upgrade/<time>`: note that name. If it failed instead, stop
   here: nothing is upgraded yet, so start both again on the old version (`kubectl -n
   pedagog-system scale deploy/pedagog-api --replicas=1`, and the same for `pedagog-jobs`
   in `pedagog-builds`) and fix the backup first.

7. **Apply and start:** the apply sets both back to the manifests' replicas.

   ```sh
   kubectl apply -k deploy/overlays/prod
   kubectl -n pedagog-system rollout status deploy/pedagog-api --timeout=300s
   kubectl -n pedagog-builds rollout status deploy/pedagog-jobs --timeout=300s
   ```

   A migration that fails is rolled back (each runs in a transaction) and its pod
   restarts with the error in `kubectl logs`; roll back.

On kind, `cargo xtask kind-upgrade` does steps 4 to 7 with this checkout's images,
built first, while the old ones still serve; a failed backup starts both on the old
images and stops.

### Rolling back

1. **Stop both** (Upgrading, step 5).
2. **Revert the newer release's migrations** with the **newer** api image (only it has
   their `.down.sql`), down to the version noted in step 3 (or the older release's last,
   `git ls-tree --name-only <older-commit> crates/store/migrations/ | tail -1`). Skip
   this if the release added none.

   ```sh
   IMAGE=<registry-ip>:5000/pedagog/api:<newer-tag>
   kubectl -n pedagog-system run pedagog-migrate-down --restart=Never --image=$IMAGE \
     --overrides='{"spec":{"containers":[{"name":"pedagog-migrate-down","image":"'$IMAGE'",
       "args":["migrate-down","<version>"],
       "env":[{"name":"DATABASE_URL","valueFrom":{"secretKeyRef":{"name":"pedagog-api-db","key":"url"}}}]}]}}'
   kubectl -n pedagog-system wait --for=jsonpath='{.status.phase}'=Succeeded pod/pedagog-migrate-down --timeout=300s
   kubectl -n pedagog-system logs pod/pedagog-migrate-down    # reverted 28, 27; the database is at 26
   kubectl -n pedagog-system delete pod pedagog-migrate-down
   ```

   It refuses while api or jobs is still connected to the database (`--force`, before
   `<version>`, overrides). If the wait times out, the logs say why. What was written into the reverted
   migrations' tables and columns since the upgrade is gone; the upgrade's backup
   (Upgrading, step 6) has it as of the upgrade (Restoring).
3. **Deploy the previous release's tag** (noted in step 3 of Upgrading): Upgrading,
   step 2 with `TAG=<previous>`, then step 7.

---

## Backups

What they are and why: ARCHITECTURE.md (Backups). In short:

- **Covered:** the `pedagog` database and every object in Garage's `pedagog` and
  `pedagog-workspaces` buckets (submissions, uploads, logs, workspace copies), in Garage's
  `pedagog-backups` bucket. **Not covered:** GlitchTip's events, the registry's images
  (rebuildable), Secrets (keep `.env` and the kubeconfig safe), and losing the cluster or
  Garage's disk: backups share the cluster's disks until off-site copies arrive (#243).
- **When:** nightly at 04:00 `America/New_York`, before each upgrade (Upgrading, step 6),
  before each restore, and by hand. Each is `<reason>/<time>`, e.g.
  `nightly/2026-12-23T090000Z`.
- **Kept:** the newest 14 nightly, 10 upgrade and 5 manual (the `postgres-backup-settings`
  ConfigMap, from `deploy/base/backup/kustomization.yaml`). Objects deleted from the app
  stay in the backups until every kept backup is newer than the delete.
- **Alerts:** `jobs` warns in GlitchTip when the last nightly backup succeeded over 26 h
  ago, and raises an error over 50 h.

**A backup by hand:**

```sh
cargo xtask backup --context <ctx>          # prints its name: manual/<time>
```

or with kubectl (any Job name not starting `upgrade-`, `objects-` or `postgres-backup-` is
manual):

```sh
J=manual-$(date +%s)
kubectl -n pedagog-data create job --from=cronjob/postgres-backup $J
kubectl -n pedagog-data logs -f job/$J --all-containers
```

**Removing backups** (e.g. to shorten how long deleted data is kept): lower the counts in
`deploy/base/backup/kustomization.yaml` and apply the backups' part alone; the next backup
that succeeds removes the older ones and the deleted objects only they needed:

```sh
kubectl kustomize deploy/overlays/prod | kubectl apply -l app.kubernetes.io/part-of=pedagog-backup -f -
```

**The term drill:** at the start of each term, check that the latest nightly backup
restores. It stops and changes nothing:

```sh
cargo xtask restore --context <ctx> --check
```

### Restoring

A restore puts a backup's database in place of `pedagog` (the replaced one stays as
`pedagog_replaced_<time>`) and copies back the objects missing or changed since. Objects
newer than the backup are counted first; you keep them (the default: the restored
database doesn't name them) or delete them. Every restore first takes a manual backup of
how things are, so it can itself be undone.

```sh
cargo xtask restore --context <ctx> [<backup>] [--what <what>] [--check] [--newer keep|delete] [--yes <ctx>]
```

- `<backup>`: a name such as `upgrade/2026-12-23T031500Z`, or `latest-nightly` (the
  default), `latest-upgrade` or `latest-manual`. A name that isn't a backup lists them all.
- `--what`: `all` (the default), `database`, `objects`, or `objects:<bucket>/<prefix>` (say
  one course's submissions after a bad delete: `objects:pedagog/submissions/<course>/`).
  Objects alone stop nothing.
- `--check`: restore into a scratch database and drop it, and count what's newer; nothing
  stops or changes.

It checks first, asks about newer objects if there are any, asks you to type the context's
name, then stops `api` and `jobs` (when the database is restored), backs up, restores and
starts both. The restore fails, swapping nothing, unless the database's migration and every
table's row count match the backup's note, and every object the restored database names
is in Garage.

**Afterwards:**

- **Redo access changes** made since the backup: a member dropped or a role removed then is
  back.
- **The release:** the restored database is at the backup's migration (its `.txt`). If
  that's older than the release running, roll back to the release it was taken on
  (Rolling back, steps 1 and 3; skip step 2).
- **Drop the replaced database** once satisfied:
  `kubectl -n pedagog-data exec deploy/postgres -- psql -U pedagog -d postgres -c 'DROP DATABASE pedagog_replaced_<time>'`.

**With kubectl,** if the command can't run:

```sh
kubectl -n pedagog-data create configmap postgres-restore --dry-run=client -o yaml \
  --from-literal=backup=<backup> --from-literal=mode=check \
  --from-literal=what=all --from-literal=newer=keep | kubectl apply -f -
kubectl -n pedagog-data create job --from=cronjob/postgres-restore restore-check-$(date +%s)
```

Read its log (`restore: …`). Then stop both (Upgrading, step 5), take a manual backup
(above), set `mode=swap` (and `newer=delete` to remove the newer objects), create a Job
named `restore-swap-<time>` the same way, and start both again (`kubectl -n
pedagog-system scale deploy/pedagog-api --replicas=1`, and `pedagog-jobs` in
`pedagog-builds`).

---

## Verification

Run these checks after all phases complete.

### Longhorn

```sh
kubectl get pods -n longhorn-system
```

All pods should be `Running`. Access the Longhorn UI via port-forward:

```sh
kubectl port-forward svc/longhorn-frontend 8080:80 -n longhorn-system
```

Open `http://localhost:8080` — all nodes should show as healthy.

### MetalLB (prod only)

```sh
kubectl get svc -A | grep LoadBalancer
```

Both `traefik-service` (pedagog-system) and `registry-service` (pedagog-data) should show
an assigned external IP (not `<pending>`).

### Traefik

```sh
kubectl get pods -n pedagog-system
kubectl get svc traefik-service -n pedagog-system
```

Pod should be `Running`. Verify port-forward health check:

```sh
kubectl port-forward svc/traefik-service 9000:9000 -n pedagog-system
curl http://localhost:9000/ping  # should return: OK
```

### cert-manager

```sh
kubectl get clusterissuer letsencrypt
```

`READY` should be `True`. If not, check events:

```sh
kubectl describe clusterissuer letsencrypt
```

The sessions' wildcard certificate (Phase 8) should be `READY` too:

```sh
kubectl get certificate ws-tls -n pedagog-sessions
```

### Postgres

```sh
kubectl get pods -n pedagog-data -l app=postgres
```

Pod should be `Running`. Verify connectivity:

```sh
kubectl exec -it deploy/postgres -n pedagog-data -- psql -U pedagog -c '\l'
```

### Registry

```sh
kubectl get pods -n pedagog-data -l app=registry
```

Pod should be `Running`. Verify from within the cluster:

```sh
kubectl run registry-test --image=busybox --restart=Never -- \
  wget -qO- http://registry-service.pedagog-data.svc.cluster.local:5000/v2/
kubectl delete pod registry-test
```

Should return `{}`.

### Garage

```sh
kubectl get pods -n pedagog-data -l app=garage
kubectl logs -n pedagog-data job/garage-bootstrap
```

The pod should be `Running` and ready, and the bootstrap log should end with
`garage bootstrap complete` (it applies the single-node layout, imports the
`garage-s3-key` and `garage-workspaces-key` keys, and creates the `pedagog` and
`pedagog-workspaces` buckets, each key reading and writing only its own bucket;
re-running it is safe). Garage
reports unhealthy until that layout exists, so the pod only turns ready after bootstrap.
