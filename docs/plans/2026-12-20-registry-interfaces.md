# Registry interfaces: Open VSX and registries on the instance (packages steps 3–4)

Steps 3 and 4 of the [packages plan](2026-12-19-packages-and-registries.md): the Open VSX
registry interface, and an instance that runs enabled registry interfaces and answers
calls to them through the api.

## Rationale

- Locks (step 5) and builds from the lock (step 6) need a registry to ask. Open VSX comes
  first because workspaces need VS Code extensions.
- The contract crate is merged (step 1), and so are packages in assignments and recipes
  (step 2). Nothing yet runs a registry interface outside tests.

## Decisions

- **Each interface has its own repo,** `pedagog-org/registry-<id>`, mounted in pedagog as a
  submodule at `registries/<id>`, like `test-frameworks/python-pytest`. `recipes` stays
  recipes only.
- **The contract crate comes by a git pin:** `pedagog-registry = { git =
  "https://github.com/pedagog-org/pedagog", rev = "…", features = ["listen"] }`, locked by
  `Cargo.lock`. A contract change means bumping the rev.
- **Local work against an unmerged contract change:** `cargo xtask registry-dev <id>`
  builds and tests `registries/<id>` with cargo's `--config 'patch."https://github.com/pedagog-org/pedagog".pedagog-registry.path="…/crates/registry"'`,
  then restores its `Cargo.lock`. Opt-in, and nothing is committed.
- **Images:** the interface repo's CI builds on one native runner per architecture
  (`ubuntu-24.04-arm`, `ubuntu-24.04`), merges the two into one multi-arch image with
  `docker buildx imagetools create`, and pushes it to `ghcr.io/pedagog-org/registry-<id>`
  on merges to main. PRs build and test without pushing. A `recipes` PR then pins the
  digest (`image: …:0.1.0@sha256:…`).
- **The contract is async** (revised in #181's review): the `Registry` trait's operations
  are `async`, and `Client` is async for every runner (process, container, HTTP); hammer
  runs a small runtime where it calls it. tokio is a required dependency of the contract
  crate. A sync trait left a call past its deadline running on its thread; an async one
  is dropped, which cancels its upstream requests.
- **Always-on interfaces answer over HTTP** through an opt-in `listen` feature of the
  contract crate (axum, and tokio as above, both already in pedagog's lock). The one-shot
  `serve` runs one call on a current-thread runtime, and `serve` with the argument
  `listen` serves HTTP instead (the registry must then be `Send + Sync + 'static`):
  - `POST /v1/<operation>` with the same JSON request as stdin, answering the same JSON as
    stdout; `GET /ready`;
  - the time limit per call is enforced in the server with `tokio::time::timeout`
    (`PEDAGOG_CALL_DEADLINE`, default 15 s);
  - calls that share files (`verify`) are refused over HTTP (see `verify` below).
  - The client gets an async `HttpRunner` behind a `http` feature (reqwest, already in
    the lock), waiting 20 s by default so the server's own timeout answers first.
- **hammer goes through the instance** (decided in #181's review). Logged in, hammer's
  `versions`, `lock` and `signals` call the instance's api (step 4a), so authors pull no
  interface images and get the answers the instance's builds will use. `--local`, or no
  instance logged in, runs the interface's container instead (interface authors,
  offline work).
- **`verify` through the api waits for step 6.** Builds call `verify` inside the cluster.
  A local `hammer build` verifies with `Client::container`: it needs podman or docker
  anyway, and pulls each interface's image once (cached). Hash-only checks and verifying
  inside `lock` were considered and rejected: the first is weaker locally, the second
  changes what `lock` promises and slows every lock.
- **The fence until Cilium:** a `pedagog-registries` namespace.
  - Egress: DNS to kube-dns, and the public internet only. Private, link-local and
    `100.64.0.0/10` ranges are excluded, as for test runs with `mode: allow`.
  - Ingress: only the api's pods, on the listen port.
  - The recipe's `network` hosts are recorded for Cilium later, and enabling warns that
    host rules aren't enforced yet.
  - Pods run as non-root with a read-only root filesystem, an `emptyDir` scratch folder and
    CPU and memory limits.
- **The e2e image (G1):** the e2e builds the image from the `registries/open-vsx`
  submodule with the runner's engine, kind-loads it, and enables with that local
  reference (`--image`).
- **Instances building interfaces themselves (`--build`, H1):** a follow-up after step 4.
  Step 4 enables from an image only.
- **The e2e replays Open VSX (F):** it doesn't call open-vsx.org, but the interface still
  talks real HTTP to something that answers like it.
  - The interface reads its upstream from `OPEN_VSX_URL` (default `https://open-vsx.org`).
    The variable is also useful for instances that run their own Open VSX.
  - The interface repo keeps recorded responses for its tests, and ships a second binary
    in the same image, `open-vsx-replay`, that serves them over HTTP. The replay includes
    the CDN's 302 redirects.
  - The e2e runs the replay as a Deployment and adds a NetworkPolicy, in the e2e only,
    that lets `pedagog-registries` reach it (the fence blocks private ranges).
  - It enables with `--env OPEN_VSX_URL=http://open-vsx-replay…` (stored with the
    registry, as a self-hosted Open VSX would be set), then checks `signals([])`,
    `versions` and `lock` for the recorded extension: the files' URLs, sha256 and sizes,
    its dependency and pack included.
- **The recorded extension is `ms-python.debugpy`,** which a Python course would use. It
  has per-platform builds (`linux-x64`, `linux-arm64`), a signature, and a dependency
  (`ms-python.python`). That dependency is an extension pack, one of whose members
  (`ms-python.vscode-pylance`) isn't on Open VSX.
- **Lock resolves packs and dependencies differently:** a missing dependency is an error
  (`NotFound`), but a missing pack member is left out with a note in the lock, since a
  pack is a convenience bundle.
  - A script in the interface repo re-records from the real Open VSX by hand.

## Design

### PR 0: names (pedagog, `refactor/registry-interface`)

- "Registry program" becomes "registry interface" in `crates/registry` and
  `crates/core/src/recipe/registry.rs`: doc comments, error messages, tests.
- The registry recipe's key `program:` becomes `interface:` (type `Program` becomes
  `Interface`). No recipe uses the key yet.

### Step 3a: the `listen` feature (pedagog, `feat/registry-listen`)

- `crates/registry`, feature `listen`: `serve` handles the argument `listen` (address from
  `PEDAGOG_LISTEN`, default `0.0.0.0:8080`).
- Feature `http`: `HttpRunner` for `Client`.
- Tests: the fake registry over HTTP, through `HttpRunner`. The time limit, a refused
  shared-file call, `/ready`, and a contract mismatch.

### Step 3b: the Open VSX interface (new repo `pedagog-org/registry-open-vsx`)

- **One crate, two binaries:** `open-vsx`, the interface, and `open-vsx-replay`.
- **Dependencies, new in that repo** (all already in pedagog's lock):
  - `pedagog-registry` (git pin);
  - `reqwest` (blocking, rustls), `serde`, `serde_json`, `semver`;
  - for verify: `sha2`, `base64`, `zip`, `ring`;
  - for the replay: `axum`, `tokio`.
- **Operations:**
  - `versions`: from the Open VSX API, with targets and the `engines.vscode` range of
    each version;
  - `lock`: the newest version matching the wanted version, the context's
    `vscode` and the target. Resolves `extensionDependencies` and `extensionPack`
    recursively. Each file: the VSIX URL, sha256 and size; provenance: the `.sigzip` URL
    and the signing key (PEM);
  - `verify`: Ed25519 over the whole VSIX, offline, with the key from provenance;
  - `signals`: deprecated and replacement, from the API.
- **Tests** against the recorded responses (`fixtures/`), the same ones the replay serves.
- **Containerfile:** two stages, with the base images pinned by digest and
  `cargo build --locked`. Runs as non-root.
- **CI:** `ci.yml` (fmt, clippy, test) and `image.yml` (native runners, multi-arch, ghcr
  on main). An org admin makes the ghcr package public once, by hand.

### Step 3c: wiring (pedagog and recipes)

- **pedagog** (`feat/registry-open-vsx-submodule`): the submodule at
  `registries/open-vsx`, and `cargo xtask registry-dev`.
- **recipes** (merge commit, never squash): `registries/open-vsx.yaml` with
  `interface.image` pinned by digest and `network: [open-vsx.org,
  openvsx.eclipsecontent.org]`. In the same PR, `provides: { vscode: "<version>" }` on the
  workspace platform; without it the registry recipe doesn't load.

### Step 4a: registries on the instance (pedagog, `feat/instance-registries`)

- **store:** migration (the next free number; 0028 after #159, #174 and #175) with a
  `registries` table:
  - `id`, `image`, `env` (JSONB), `enabled_at`, `enabled_by`, `state`;
  - disabling deletes the row; locks keep their files.
- **jobs:** reconciles a Deployment and a Service per enabled registry in
  `pedagog-registries`. Images are pulled on enable. The fence is above. After the
  rollout, a test call (`signals([])`) sets `state` to ready or failed, with the reason.
- **api (admins):**
  - `GET /api/registries` lists each registry in the recipes with its state: off,
    starting, ready, failed, or update available when the recipes name another digest;
  - `POST /api/registries/<id>/enable` (`image`, `env`), `…/upgrade`, `…/disable`.
- **api (calls, for instructors and admins):** `POST /api/registries/<id>/versions|lock|signals`
  through `HttpRunner`.
  - Role-aware messages when a registry is off: an admin is told
    `hammer registries enable <id>`, an instructor to ask an admin.
- **hammer:** `registries list | enable <id> [--image REF] [--env K=V]… | upgrade <id> |
  disable <id>`.
- **Notes in the lock answer** (decided in 3b's review): the contract's lock answer gains
  an optional `notes` list (no contract bump), and hammer and the api show each note as an
  upload warning; e.g. Open VSX leaving Pylance out of `ms-python.python`'s pack, which
  today only reaches the interface's log. The Open VSX interface then returns its note.
- **hammer through the instance:** `versions`, `lock` and `signals` (`hammer plan` and
  anything else that locks) call the routes above when logged in; `--local`, or no
  instance, runs the interface's container. Errors say which was used.
- **Docs:** ARCHITECTURE's "Package Registries" section loses its "Not yet" about the
  instance's client, and says which calls go through the instance and that local builds
  need podman or docker and pull each interface's image for `verify`; hammer's help for
  `--local` and `build` says the same.

### Step 4b: the e2e (pedagog, `test/registries-e2e`)

- `cargo xtask` builds the Open VSX image from the submodule and kind-loads it.
- The e2e runs `open-vsx-replay`, adds its NetworkPolicy, and enables with `--image` and
  `--env`.
- Checks as admin: `list` shows ready, then `signals([])`, `versions` and `lock`, as
  under the replay decision above. Checks as instructor: enable is refused with the
  instructor's message.
- Disable: the Deployment is gone, and a call says the registry is off.

## Alternatives considered

- **The interface in `recipes`:** needed CI and Rust in a recipes repo, and a recipe that
  can't name the digest of an image built from its own commit.
- **The contract from crates.io or vendored:** a release process, while versioning is
  deferred; or two copies that drift.
- **QEMU or cross-compiling for arm64:** a 20-minute or longer emulated build, or a C
  cross-toolchain for `ring`.
- **Kubernetes exec into idle pods:** a new dependency (`tokio-tungstenite`) and broad
  `pods/exec` rights for the api. **A shim binary in each pod:** a static musl build, and
  a new image.
- **A `verify` upload route now:** VSIX files reach 300 MB, and nothing needs it before
  step 6.
- **`signals([])` only in the e2e:** proves the wiring but not that Open VSX's answers parse
  over real HTTP. Replay costs a second binary and an e2e NetworkPolicy.
- **One step 4 PR:** large; the e2e and its replay wiring are a review of their own.

## Open questions

- **ghcr visibility:** the first push creates a private package, and an org admin must
  make it public by hand.

## Rollback

- Each PR reverts on its own. PR 0 only renames.
- The `listen` feature is opt-in, so nothing else changes.
- The new repo can be archived, and the submodule removed.
- Reverting the recipes PR removes the registry recipe.
- Step 4's migration has a down, and disabling removes a registry's Deployment.

## Steps

1. **PR 0, names** (`refactor/registry-interface`): rename, tests unchanged in behaviour.
2. **3a, `listen`** (`feat/registry-listen`): the feature, `HttpRunner`, tests.
3. **3b, the interface** (in `registry-open-vsx`): the crate with recorded responses
   and tests, the replay binary, the Containerfile, CI. Then the first image published and
   made public.
4. **3c, wiring:** the pedagog submodule and `registry-dev` PR, then the recipes PR with
   the digest and `provides`, merged by merge commit before the pedagog pointer bump.
5. **4a, the instance** (`feat/instance-registries`): store, jobs, api, hammer (its
   registry calls through the instance, `--local`), docs.
6. **4b, the e2e** (`test/registries-e2e`): the image build, replay, and checks.

Each PR updates `docs/ARCHITECTURE.md` for what it ships.
