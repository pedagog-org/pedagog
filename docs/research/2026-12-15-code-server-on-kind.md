# Research: running a code-server per session on kind

> Ticket: [#114](https://github.com/pedagog-org/pedagog/issues/114) (map [#112](https://github.com/pedagog-org/pedagog/issues/112)).
> Read on 2026-12-15 against `main` at `d92807d` and the recipes submodule at `799ffa7`.
> Facts and options with tradeoffs only. Nothing was run or measured. Safe Exam Browser
> and the Pi cluster are out of scope.

## Summary

- **Routing:** two workable shapes. **Traefik routes each session** (Pod + Service +
  IngressRoute per session, as the archived prototype did). Or **the api proxies**
  `/s/<id>/` to the pod itself. Traefik handles WebSockets with no extra config (the
  prototype saw the 101). code-server needs the prefix stripped, plus a redirect that adds
  the trailing slash. `--abs-proxy-base-path` is not a base-path flag for code-server itself.
- **Sign-in:** Traefik ForwardAuth can call the api with the request's headers, which
  include the `pedagog_session` cookie (`Path=/`). The api answers 2xx or 401 after
  checking that the session belongs to that user. code-server needs nothing beyond
  `--auth none`, which it already has. But by default the cookie also reaches the
  student's pod, and code-server would run in the app's origin. Both are risks to decide on.
- **Files:** kind gives `rancher.io/local-path`, which is a hostPath directory inside the
  node container. It's ReadWriteOnce, pinned to its node, has no size limit, and is
  deleted with the PVC. Longhorn (already in `deploy/base` for prod) adds replication and
  moving between nodes. NFS adds ReadWriteMany but has a single server.
- **Start time:** not measured. The first pull of the image on a node dominates.
  code-server's package alone is a 196 MB `.deb`. After that the image is cached
  (`IfNotPresent` plus tags by hash). Other costs: a Longhorn volume attach, init
  containers, waiting for the network policy, and code-server becoming ready.
- **Existing code:** `crates/k8s` has the client, typed APIs for Job, Pod, ConfigMap,
  ResourceQuota and NetworkPolicy, pod-shape helpers, a label watcher, and diagnosis of
  OOM and eviction. It has an ownerReference pattern, a quota-fit check and PVC capacity
  reads. It has nothing for Services, PVC creation or Traefik CRDs, and the api has no
  Kubernetes access today.

## 1. What is on main today

- **Traefik** (`deploy/base/traefik/deployment.yaml`) is `traefik:v3.2.3`. Its only
  provider is `--providers.kubernetesingress`. The CRD provider (IngressRoute, Middleware)
  is **not enabled**, the CRDs aren't installed, and the ClusterRole
  (`deploy/base/traefik/rbac.yaml`) covers only core resources and `networking.k8s.io`
  Ingresses. Port 80 redirects every request to `websecure` (443).
- **kind** (`deploy/overlays/kind`) deletes the api's Ingress (`patches/no-api-ingress.yaml`:
  "kind has no hostname or certificate issuer"). The browser reaches the api by
  `kubectl port-forward` (`cargo xtask kind-api`, `http://localhost:18082`) or by
  `cargo xtask web-dev` on `:3000`. Nothing reaches Traefik on kind today. Its Service is
  `type: LoadBalancer`, which kind doesn't satisfy without an add-on, and
  `deploy/kind/cluster.yaml` has no `extraPortMappings`.
- **The api's cookie** (`crates/api/src/http.rs`) is
  `pedagog_session=<token>; HttpOnly; SameSite=Lax; Path=/; Max-Age=…`. It is `Secure`
  except on kind (`PEDAGOG_COOKIE_SECURE=false`). `auth::token_of` reads a bearer header
  or this cookie. Cookie-authenticated changes need `X-Pedagog: web`
  (`auth::require_web_header`). Postgres stores only the token's blake3 hash.
- **The api serves the web UI** (`crates/api/src/web.rs`): any path outside `/api` is a
  file or `index.html`. In prod one Ingress sends `/` (Prefix) to the api, so a session
  route needs a more specific rule.
- **The api has no Kubernetes access**: `automountServiceAccountToken: false`
  (`deploy/base/api/deployment.yaml`), no `pedagog-k8s` dependency. `jobs` has RBAC for
  Jobs, Pods, ConfigMaps, ResourceQuotas and NetworkPolicies in its namespaces
  (`deploy/base/{jobs,grading}/rbac.yaml`).
- **The workspace platform** (`recipes/platforms/ubuntu-22/workspace.yaml`, recipes
  `799ffa7`) installs the forked `code-server_*_arm64.deb` (v4.127.0-pedagog.1).
  Its entrypoint is `code-server --bind-addr 0.0.0.0:{port} --auth none --disable-file-downloads
  --disable-file-uploads --disable-update-check --disable-workspace-trust --extensions-dir
  /var/lib/code-server/extensions /home/student/workspace`. The port defaults to 8080, and
  the renderer emits `USER student` before `ENTRYPOINT`.
- **Starter files** are copied to `/pedagog/starter` in the image, not into
  `/home/student/workspace`. The same image also holds `/pedagog/tests` and
  `/pedagog/solution` (owned by `grader`, mode 0700), in
  `crates/core/src/recipe/render/containerfile.rs`.

## 2. Routing a student to their own pod

### What code-server needs behind a prefix

- code-server has **no base-path flag** for its own UI. It emits relative URLs and serves
  from `/`. Its guide shows a sub-path by stripping the prefix in the proxy (Caddy
  `uri strip_prefix /code`) ([code-server guide](https://coder.com/docs/code-server/guide)).
- **`--abs-proxy-base-path` is something else.** It prefixes requests through code-server's
  *own* port proxy, `/absproxy/<port>/`, which serves apps the student runs inside the pod.
  Source: `abs-proxy-base-path: "The base path to prefix to all absproxy requests"` in
  [src/node/cli.ts](https://github.com/coder/code-server/blob/main/src/node/cli.ts) and
  the routes in
  [src/node/routes/index.ts](https://github.com/coder/code-server/blob/main/src/node/routes/index.ts).
  It's only needed if students should preview web apps at `/s/<id>/absproxy/<port>/`. The
  related routes `/proxy/<port>/` can be turned off with `--disable-proxy` ("Disable domain
  and path proxy routes").
- **Trailing slash:** a bare `/s/<id>` must redirect to `/s/<id>/`. Otherwise code-server's
  relative redirect (`./?folder=…`) loses the id. This was verified in the prototype and
  recorded in [`docs/notes/session-routing.md`](../notes/session-routing.md).
- **Origin check on WebSockets:** code-server's `ensureOrigin` runs on its VS Code
  WebSocket route. It rejects a browser `Origin` whose host differs from the request's
  host, read from `Forwarded`, then `X-Forwarded-Host`, then `Host`. `--trusted-origins`
  relaxes this ([src/node/http.ts](https://github.com/coder/code-server/blob/main/src/node/http.ts),
  [routes/vscode.ts](https://github.com/coder/code-server/blob/main/src/node/routes/vscode.ts)).
  So any proxy in front must pass the browser's host through. Traefik does by default. A
  proxy in the api would have to set `Host` or `X-Forwarded-Host` itself.
- **Readiness:** `GET /healthz` returns
  `{"status":"alive"|"expired","lastHeartbeat":…}` and is skipped by the heartbeat
  ([routes/health.ts](https://github.com/coder/code-server/blob/main/src/node/routes/health.ts)).
  It works as an `httpGet` readiness probe. It answers 200 in both states, so it shows
  that code-server is up, not that someone is active.
- **Connection token:** code-server starts VS Code with `"without-connection-token": true`
  (routes/vscode.ts). With `--auth none` it sets no cookie of its own.

### Traefik facts that apply to either option

- **WebSockets:** the prototype (Traefik 3.1) got a 101 through Traefik with no extra
  config ([`docs/notes/session-routing.md`](../notes/session-routing.md)). Entrypoint
  timeouts in v3.2 default to `readTimeout` 60s, `writeTimeout` 0s and `idleTimeout` 180s
  ([entrypoints](https://doc.traefik.io/traefik/v3.2/routing/entrypoints/)). The docs don't
  say whether these apply to an upgraded connection. **To verify on kind** with a session
  left idle for several minutes.
- **StripPrefix** removes the prefix and sets `X-Forwarded-Prefix`. `forceSlash` is
  deprecated ([stripprefix](https://doc.traefik.io/traefik/v3.2/middlewares/http/stripprefix/)).
- **Priority:** by default a router's priority is the length of its rule ("the longest
  length has the highest priority"), so `PathPrefix(`/s/<id>`)` wins over the api's `/`
  ([routers](https://doc.traefik.io/traefik/v3.2/routing/routers/)).
- **How quickly routes appear:** the CRD provider uses client-go informers, which watch and
  don't poll (resync 10 min, in
  [crd/client.go@v3.2.3](https://github.com/traefik/traefik/blob/v3.2.3/pkg/provider/kubernetes/crd/client.go)).
  New configuration is applied at most every `providersThrottleDuration`, which defaults
  to 2s ([cmd/configuration.go@v3.2.3](https://github.com/traefik/traefik/blob/v3.2.3/cmd/configuration.go)).
  A Service with no ready endpoints returns 404 by default, or 503 with
  `allowEmptyServices` ([CRD provider](https://doc.traefik.io/traefik/v3.2/providers/kubernetes-crd/)).

### Option A: a per-session IngressRoute through Traefik (the prototype's shape)

- **Per session:** a Pod, a Service (IngressRoute targets Services), and an IngressRoute
  `PathPrefix(`/s/<id>`)` with middlewares `add-slash`, then ForwardAuth, then
  `stripPrefix`. All are in the session's namespace. The Service and IngressRoute can carry
  an ownerReference to the Pod, so deleting the Pod removes them. Owners must share the
  dependent's namespace ([garbage collection](https://kubernetes.io/docs/concepts/architecture/garbage-collection/)).
- **Setup needed:** enable `--providers.kubernetescrd`. Apply the v3.2 CRDs and RBAC
  (`kubernetes-crd-definition-v1.yml`, `kubernetes-crd-rbac.yml`). Set
  `allowCrossNamespace` (default false) if the shared middlewares live in another
  namespace than the sessions ([CRD provider](https://doc.traefik.io/traefik/v3.2/providers/kubernetes-crd/)).
  The alternative is to copy the middlewares into each session namespace.
- **Variants:** a standard Ingress plus the
  `traefik.ingress.kubernetes.io/router.middlewares` annotation still needs the CRD
  provider for the Middleware objects. A Gateway API HTTPRoute (v1.2.1 is supported in
  v3.2) can reference Traefik Middlewares via `ExtensionRef`, and that also needs the CRD
  provider ([Gateway provider](https://doc.traefik.io/traefik/v3.2/routing/providers/kubernetes-gateway/)).
- **Writing CRDs from Rust:** the workspace's `kube` has the features `client`, `runtime`
  and `rustls-tls`, but not `derive`. IngressRoute objects can be written as
  `kube::api::DynamicObject` without new features. A typed `#[derive(CustomResource)]` would
  need the `derive` feature, which means asking first.
- **For:** the api stays out of the data path. An api rollout doesn't cut open
  WebSockets, though with ForwardAuth each new request still needs an api replica. It's the shape that was already
  proven. Routes vanish with the pod.
- **Against:** it is new infrastructure (the CRD provider, CRDs, RBAC). Each session has 3
  objects for the controller to create. The `session_id` goes into a rule string and must
  be validated (see the "rule injection" note). On kind, Traefik has to be made reachable
  first (see section 6).

### Option B: a reverse proxy in the api

- **Shape:** one route, `/api/…` or `/s/{id}/{*rest}`. The api checks the cookie and the
  session's owner, looks up the pod's address (by pod IP, a per-session Service, or a
  headless Service), strips the prefix, sets `Host`/`X-Forwarded-Host`, and bridges
  WebSocket upgrades.
- **For:** no Traefik CRDs, no per-session route objects, no rule injection. Auth and
  routing happen in one place. It works on kind today through the existing api
  port-forward, on the same origin as the web UI. A session can be cut off at once by
  closing its proxied connections.
- **Against:** every byte of every editor goes through the api. That means memory and
  file descriptors per connection, and an api restart or rollout drops every open
  WebSocket. VS Code reconnects, but students see it. The api would need a NetworkPolicy
  path to session pods and a way to find them: either Kubernetes read access, which it has
  none of today, or the pod address stored in Postgres by whatever starts pods. A generic
  HTTP and upgrade proxy means using `hyper`/`hyper-util` directly, or a proxy crate. Those
  are new direct dependencies today (`axum`, `reqwest` and `tower-http` only use hyper
  underneath), so this needs asking first.

### Option C: a host per session instead of a path (it combines with A or B)

- **Shape:** `<id>.sessions.<host>` instead of `/s/<id>/`. There's no prefix to strip and
  no trailing-slash redirect.
- **For:** the browser keeps code-server in a different origin from the app (see section
  3's risks). The app's host-only cookie is never sent there.
- **Against:** it needs a wildcard DNS record and a wildcard certificate. Let's Encrypt
  issues wildcards only through DNS-01. The prod issuer already uses DNS-01 with
  Cloudflare (`deploy/overlays/prod/cluster-issuer.yaml`), so this is possible but
  untested. Sign-in needs a hand-off, because the app cookie doesn't reach the session host: the
  api mints a short-lived per-session token, redirects, and the session host sets its own
  cookie. On kind, `*.localhost` resolves to loopback in Chrome and Firefox, but this
  hasn't been verified for the e2e browser.

## 3. Putting pedagog's sign-in in front

### Traefik ForwardAuth (v3.2.3)

- **What Traefik sends:** a **GET** to `address` (it's hard-coded as
  `http.NewRequestWithContext(…, http.MethodGet, fa.address, nil)` in
  [forward.go@v3.2.3](https://github.com/traefik/traefik/blob/v3.2.3/pkg/middlewares/auth/forward.go)).
  It carries the original request's headers, all of them unless `authRequestHeaders`
  narrows them, so the `Cookie` header is included. Hop-by-hop headers such as
  `Connection` and `Upgrade` are removed. It adds `X-Forwarded-Method`, `-Proto`, `-Host`,
  `-Uri` and `-For` ([ForwardAuth v3.2](https://doc.traefik.io/traefik/v3.2/middlewares/http/forwardauth/)).
- **Result:** "If the service answers with a 2XX code, access is granted, and the original
  request is performed. Otherwise, the response from the authentication server is
  returned." `authResponseHeaders` copies headers such as a user id onto the request to
  code-server.
- **No caching:** the docs list no caching option, so every request through the router
  calls the api. That includes every static file code-server loads and each WebSocket
  handshake. The cost per call is one token hash plus a Postgres lookup, and likely a
  session-ownership query. Not measured.
- **Newer than v3.2:** `authSigninURL` (redirect on 401), `preserveRequestMethod`,
  `forwardBody` and `maxResponseBodySize` appear only in the current reference
  ([ForwardAuth reference](https://doc.traefik.io/traefik/reference/routing-configuration/http/middlewares/forwardauth/)).
  On v3.2.3, sending a signed-out user to login means the api returns a 302 (or a page)
  itself.
- **What the api endpoint would do:** read `pedagog_session` with the existing
  `auth::token_of`. Parse `<id>` from `X-Forwarded-Uri`. Check that the user owns the
  session (or is staff, if staff may open one) and that it is still running. Answer 2xx or
  401/403. The endpoint must be reachable from Traefik only. It could be on the api's
  Service under an internal path, or on a separate port the way `jobs` uses `/internal`.
- **WebSockets:** ForwardAuth runs on the upgrade request only. An open WebSocket isn't
  re-checked, so signing out, a session ending or time running out doesn't close it.
  Deleting the pod does. Whether removing the IngressRoute closes live connections isn't
  documented. **To verify.**
- **code-server needs nothing more:** it keeps `--auth none`. Its origin check (section 2)
  passes because Traefik keeps the `Host` header.

### Risks to decide on (whatever the option)

- **The cookie reaches the student's container.** By default Traefik forwards the
  `Cookie` header to the backend, so the session token is visible to code-server and to
  anything the student runs there. For a student's own session, that's their own token.
  For **staff opening a student's session**, the staff token would reach code the student
  controls.
  - Mitigations: remove the header with a Headers middleware
    (`customRequestHeaders: { Cookie: "" }` removes a header; the doc's example removes a
    custom header, and Cookie isn't confirmed: [headers](https://doc.traefik.io/traefik/v3.2/middlewares/http/headers/)).
    Or don't let staff use the app cookie there. Or use per-session hosts (option C).
- **Same origin as the app.** At `/s/<id>/` on the app's host, code-server's JavaScript,
  extension webviews and anything else it serves run in the app's origin. A script there
  can call `/api` with the cookie and set `X-Pedagog: web`, because the CSRF guard only
  stops cross-site requests. With student-written content (Markdown preview, extensions,
  the `/proxy/<port>` apps), that is a script from the student running with the viewer's
  rights. It matters most for staff viewers.
  - Mitigations: per-session hosts (option C), `--disable-proxy`, or no staff viewing in
    the browser. Where code-server serves webviews from wasn't checked. **To verify.**
- **The hidden tests and solution ship in the image a student runs.** Only mode 0700 and
  the `grader` owner protect them. A session pod must run as `student`, without privilege
  escalation. Test-run pods run as uid 0 with added capabilities (`validate.rs`), so the
  session pod can't copy that shape as is. Alternatively, a session image could be built
  without `/pedagog/{tests,solution}`.

### Other ways to put sign-in in front

- **The api's own proxy (option B):** the check happens inside the api, with no
  ForwardAuth. It closes connections on revocation.
- **oauth2-proxy or Pomerium:** code-server's guide suggests these for external sign-in
  ([guide](https://coder.com/docs/code-server/guide)). They don't know pedagog's sessions
  or who owns which session, so pedagog would still need its own check. It also adds a
  component.
- **Basic auth or code-server's `--auth password`:** these don't use pedagog's sign-in.
  The architecture rules them out.

## 4. Files: which volume, on kind and later

### kind's `local-path`

- kind ships `rancher.io/local-path` as the default StorageClass `standard`
  (`WaitForFirstConsumer`, `reclaimPolicy: Delete`). Its data path is
  `/var/local-path-provisioner`, and its setup script runs `mkdir -m 0777 "$VOL_DIR"`
  ([kind const_storage.go](https://github.com/kubernetes-sigs/kind/blob/main/pkg/build/nodeimage/const_storage.go)).
  The repo's kind overlay adds `pedagog-storage` with the same provisioner
  (`deploy/overlays/kind/storage-class.yaml`).
- It provisions a `hostPath` volume "only accessible on the node where it was
  provisioned". "No support for the volume capacity limit currently". Contents are
  "automatically cleaned up" when the PV is deleted
  ([local-path-provisioner README](https://github.com/rancher/local-path-provisioner/blob/master/README.md)).
- **What this means:**
  - Files survive a pod restart or deletion as long as the PVC exists.
  - They live inside the kind node's container, so `kind-up` (which recreates the cluster)
    wipes them.
  - There's no size limit, so a student can fill the node's disk.
  - The directory is mode 0777, so the non-root `student` can write without `fsGroup`.
  - On a multi-node cluster the pod stays on that node.
- **The mount hides the image's directory.** Mounting a PVC at `/home/student/workspace`
  replaces what the image has there, because Kubernetes doesn't pre-fill a volume from the
  image. The starter files are at `/pedagog/starter` anyway, so the first start has to copy
  them in. An init container could do that, like `fetch-context`.
- **The binding mode decides when provisioning happens.** With `WaitForFirstConsumer`,
  provisioning waits for the first pod and follows its scheduling, so a node is picked
  before the PV exists ([storage classes](https://kubernetes.io/docs/concepts/storage/storage-classes/#volume-binding-mode)).
  Never set `nodeName` with it, or the PVC stays Pending.

### Volume lifetime

- **A PVC per (student, assignment)**, separate from the pod, as `ARCHITECTURE.md`
  § Persistence describes, outlives sessions. Ending a session deletes the pod and keeps
  the files.
- **A PVC owned by the pod** is deleted with it, which is like `emptyDir` with extra steps.
- **`emptyDir`** loses everything when the pod is deleted. It's only fine if autosave or
  snapshots go elsewhere, such as Garage.
- **ReadWriteOncePod** guarantees "only one pod across the whole cluster" can mount it,
  where ReadWriteOnce only limits it to one node
  ([persistent volumes](https://kubernetes.io/docs/concepts/storage/persistent-volumes/#access-modes)).
  RWOP needs a CSI driver. local-path's README doesn't list it.

### Longhorn (prod overlays already use it) and NFS

- **Longhorn:** `deploy/base/longhorn` installs v1.7.2. The prod StorageClass uses
  `driver.longhorn.io`, 3 replicas, `Retain`, `Immediate`, and expansion. The dev class
  uses 1 replica.
  - A ReadWriteOnce volume is a replicated block device attached to one node at a time.
    A pod can move to another node, but each move waits for detach and attach. That time
    isn't documented here.
  - Nodes need `open-iscsi`/`iscsid`. ReadWriteMany uses one NFSv4 `share-manager` pod
    per volume, nodes need an NFSv4 client, and if the share-manager's node fails, "Client
    IO will be blocked" until it is recreated, then a lock grace period of 90s (30s with
    fast failover) ([Longhorn RWX](https://longhorn.io/docs/1.7.2/nodes-and-volumes/volumes/rwx-volumes/)).
  - With `Immediate` binding, the volume is created before the pod is scheduled.
  - With `Retain`, PVs stay after the PVC is deleted until someone cleans them up.
- **NFS** (e.g. [csi-driver-nfs](https://github.com/kubernetes-csi/csi-driver-nfs/blob/master/docs/driver-parameters.md)):
  it needs an existing NFS server. It creates a subdirectory per PV, can `chown` it
  (`uid`/`gid`), and keeps or deletes it per `onDelete`. Its docs don't describe a
  per-volume size limit. One server is a single point of failure, but any node can mount
  it, so pods reschedule without attach steps.
- **What changes from kind:** the StorageClass name stays `pedagog-storage`, so the
  manifests don't change. What does change:
  - size limits are enforced (Longhorn) or not (local-path, plain NFS);
  - rescheduling to another node works (Longhorn, NFS) or doesn't (local-path);
  - Longhorn adds attach time to each start;
  - reclaim is `Retain` (prod) or `Delete` (kind).
- **The architecture text disagrees with itself.** `ARCHITECTURE.md` says NFS in
  § Container Lifecycle and § Persistence, and Longhorn PVCs in § Infrastructure. The map
  already notes this.

## 5. Start time

- **Nothing is measured** for a workspace pod, in the repo or the archive. Known sizes:
  - the code-server `.deb` is about 196 MB (`code-server_4.127.0-pedagog.1_arm64.deb`,
    196,228,814 bytes, in the release assets of pedagog-org/code-server);
  - the `jobs` image used by the init containers is 530 MB
    (`docs/plans/2026-10-16-performance-and-cleanups.md`);
  - a workspace image has ubuntu-22, toolchains, code-server and extensions, which is
    likely over 1 GB but unmeasured.
- **What makes it slower:**
  - **Image pull.** It happens the first time on each node, and again after each new
    build (tags are by content hash, so a new build is a new image). With `IfNotPresent`,
    a cached image isn't pulled again. If you leave the field out, a non-`latest` tag
    defaults to `IfNotPresent`.
    - The kubelet pulls one image at a time by default (`serializeImagePulls: true`). So
      when a class starts together, *different* images on one node queue behind each
      other. The same image isn't pulled twice. The kubelet "never pulls multiple images
      in parallel on behalf of one Pod", so init container images are serial too
      ([images](https://kubernetes.io/docs/concepts/containers/images/),
      [KubeletConfiguration](https://kubernetes.io/docs/reference/config-api/kubelet-config.v1beta1/)).
  - **Losing a cached image.** Image GC runs above 85% disk use and deletes the least
    recently used unused images down to 80%. The minimum age is 2m, and
    `imageMaximumGCAge` is off by default. A pre-pulled image that sits unused can be
    deleted on a full node
    ([garbage collection](https://kubernetes.io/docs/concepts/architecture/garbage-collection/)).
  - **Volume.** On local-path this is a `mkdir` on the node. On Longhorn it is attach plus
    mount, plus a node move if the pod lands elsewhere.
  - **Init containers.** Each one adds a container start. `await-egress` waits until the
    network policy applies ("a few seconds after a pod starts", `validate.rs`). Seeding the
    starter files adds a copy.
  - **code-server's own start,** until `/healthz` answers. The readiness probe's
    `periodSeconds` adds up to one period on top.
  - **Route pickup** (option A): Traefik's 2s throttle, plus the Service's endpoints
    becoming ready.
- **Ways to make it faster:**
  - **Pre-pull** with a DaemonSet that references the image. Kubernetes' guidance on
    pre-pulled images assumes "you can control node configuration". It's subject to image
    GC, as above.
  - **Warm pods:** a pool of started pods waiting for a student. Each pod is tied to one
    assignment image, so a pool per assignment, and the volume has to be attached late.
  - **Staggered starts** before an exam.
  - **Smaller images:** split layers, so code-server and toolchains are shared base layers
    that new builds don't change.
- **On kind specifically:** there's one node, and it pulls from the in-cluster registry
  over HTTP (`xtask registry_access`). If a workspace assignment's validation run uses the
  same image (likely, since intake accepts `workspace` assignments), the image is probably
  already on the node when the first session starts. **Not checked.**
- **Architecture:** the recipe downloads only `code-server_*_arm64.deb`. kind on an Intel
  or AMD Linux host (amd64) couldn't build a working workspace image. Apple Silicon and the
  Pis are fine.

## 6. Reaching Traefik on kind

- **Today nothing does.** The ways to change that:
  - `kubectl port-forward svc/traefik-service` (as `kind-api` does for the api);
  - `extraPortMappings` in `deploy/kind/cluster.yaml` plus a NodePort or hostPort
    ([kind configuration](https://kind.sigs.k8s.io/docs/user/configuration/));
  - a LoadBalancer add-on such as cloud-provider-kind. This one is new tooling, so ask
    first.
- **The HTTPS redirect** on the `web` entrypoint sends everything to 443, where kind has
  only Traefik's default self-signed certificate. A kind patch could drop the redirect.
- **Cookies ignore the port.** "Cookies do not provide isolation by port"
  ([RFC 6265 §8.5](https://www.rfc-editor.org/rfc/rfc6265#section-8.5)). So the
  `pedagog_session` cookie set on `localhost:18082` is also sent to Traefik on another
  `localhost` port. ForwardAuth with the app cookie would work on kind without routing the
  web UI through Traefik. The pages would be on different origins (different ports), so
  links from the web UI to a session are cross-origin, but the cookie is `SameSite=Lax`,
  which is enough for a top-level navigation and a same-site WebSocket.
- **Or route everything through Traefik on kind,** with a host-less Ingress for `/` to
  the api, so `/` and `/s/<id>/` share one origin, as in prod.

## 7. What `crates/k8s` already has that sessions can reuse

- **`KubeClient`** (`lib.rs`): `connect` uses the in-cluster or kubeconfig settings, and
  `in_namespace`. It has typed `Api` accessors for `Job`, `Pod`, `ConfigMap`,
  `ResourceQuota` and `NetworkPolicy`, all `pub(crate)`. There are none for `Service`,
  `PersistentVolumeClaim` creation or Traefik CRDs.
- **`is_refusal`** separates permanent 4xx errors from retryable ones (409, 429, 5xx).
  The `Disk` type holds ephemeral-storage request and limit values.
- **Pod shape** (`validate.rs`): `test_run_job` and `helper_container`. They set
  security contexts (drop ALL capabilities, seccomp `RuntimeDefault`, no service-account
  token, no service links), resource limits including ephemeral storage, and
  `imagePullPolicy: IfNotPresent`. These are Jobs with `restartPolicy: Never` and a
  deadline. A session is a long-lived pod or Deployment instead, and it runs as `student`.
- **`await_egress`** is an init container that blocks until NetworkPolicies are in force.
  **`fetch-context`** downloads a tree from Garage into a volume, and could restore a
  workspace snapshot or seed starter files.
- **NetworkPolicies:** `base_policies` (DNS and Garage, or internet minus blocked ranges,
  selected by `pedagog.io/network`). `run_policy` gives a run its own policy, **owned by
  its Job through an ownerReference** so it is deleted with it. That's the pattern for
  per-session Service and IngressRoute objects.
- **Watching** (`runs.rs`): a `kube::runtime::watcher` on labelled pods with backoff,
  which reports pods that ended while nobody was watching. `stopped_pod` tells OOMKilled
  from ephemeral-storage eviction and from a deadline. Both fit session pods: watch for
  Ready, crashes and evictions.
- **Capacity:** `run_fits` (does a run's size fit every ResourceQuota) and `run_backlog`
  (pending pods) could gate session starts.
- **`Maintenance::pvc_capacity`** reads a PVC's capacity. It's the only PVC code there is.
- **Not there:** Services, creating or deleting PVCs, Deployments, CRD or `DynamicObject`
  objects, readiness waiting, and anything in the api. The `daemon` crate is
  `fn main() {}`. `ARCHITECTURE.md` reserves a `run` submodule "(later)" for session pods.

## Open questions to settle elsewhere (not decided here)

- Option A or B for routing (or C for hosts). If A: where the shared middlewares live, and
  whether to enable `allowCrossNamespace`.
- Whether staff may open a student's live session in the browser. This decides how much
  the cookie and same-origin risks matter.
- Which service creates session pods: `jobs`, which has Kubernetes access, or the api,
  which would need RBAC.
- To verify on kind:
  - whether Traefik's entrypoint timeouts cut idle WebSockets;
  - whether removing a route closes live connections;
  - whether `customRequestHeaders: { Cookie: "" }` strips the cookie;
  - where code-server serves webviews from;
  - the workspace image's size and pod start time, cold and warm.
