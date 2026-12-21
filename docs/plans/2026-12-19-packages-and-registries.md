# Packages and registries

Assignments list the **packages** they need (VS Code extensions now; Python libraries and others later) separately from toolchains. Each package comes from a **registry** (Open VSX, PyPI, …), and each registry has a small **registry interface** Pedagog talks to through a versioned Rust contract. A package is **cached** when `recipes` keeps it, and **fetched** otherwise. An `assignment.lock` pins everything, dependencies included, and the CLI tests, locks, sets up and audits exactly what the build will do.

- **How it was decided:** with the user on 2026-12-19, in conversation, starting from PR 3 of the [workspace sessions plan](2026-12-15-workspace-sessions.md) and the [extension registry research](https://github.com/pedagog-org/pedagog/blob/research/extension-registry/docs/research/2026-12-19-extension-registry.md).
- **What it replaces:** the sessions plan's *Extensions* decisions (toolchain addons `vscode:<id>`, the `collect` param, sha256 locked on first fetch) and its PR 3. That plan now points here.
- **Terms:** as defined in `GLOSSARY.md` (this PR adds Package, Registry, Cached, Fetched, Lock, Yank and Clearance).

## Rationale

- **Extensions aren't toolchain addons.** They don't install on an OS, they come from a registry with its own versions, licences and signatures, and the same questions will come back for Python libraries, npm packages and more.
- **Registries change faster than Pedagog.** Adding one shouldn't need a Pedagog release.
- **Licences decide what we may keep.** Many extensions can't be redistributed; Microsoft-only ones can't be used at all. The research found 14% declare no licence and 12% say "SEE LICENSE IN …".
- **Builds must be repeatable,** dependencies included, and instructors must be able to test locally exactly what the build and students get.
- **Upstream is slow and unreliable:** 6–86 s for three files from Open VSX against 0.02 s locally, with rate limits per address.
- **Nobody watches for updates, yanks or licence changes today.**

## Decisions

### Packages in the assignment

- **Their own list,** separate from toolchains:
  ```yaml
  environment:
    toolchains: [python:3.12]
    packages:
      - vscode:ms-python.python@2025.6.1
      - python:3.12/pypi:numpy@1.26.4
      - { id: pypi:sympy, version: 1.13.3, toolchain: python:3.12 }
  ```
- **Syntax:** `<registry namespace>:<id>@<version>`, and `<toolchain>/` in front when a package belongs to one. `+` stays for toolchain addons (`gcc:13+gdb:12`).
- **Ambiguity is an error that shows the fix:** a package whose registry needs a toolchain (`needs: { toolchain: python }`) with more than one matching toolchain, or a missing version, lists each way to write it.
- **Ranges** (from an import, e.g. `numpy>=1.20`) lock to the newest *cached* version in the range, and say so precisely: "requirements.txt allows numpy 1.20 or newer; assignment.lock will install exactly 1.26.4, the newest cached version in that range (the newest overall is 2.2.1)".

### Cached and fetched

- **Cached:** a package recipe in `recipes` keeps that version. It's vended to Garage and installed at build from inside the cluster. Only what `recipes` explicitly lists is ever kept.
- **Fetched:** anything else. Downloaded from its registry by URL and checksum and never kept by Pedagog.
  - Its licence allows redistribution → installed at build, into the image.
  - It doesn't → installed into the workspace at session start, before the student begins.
- **Sessions get everything allowed from the start, then nothing:** after start, sessions can't reach registries. A lab that teaches environment setup is an assignment with no packages whose network policy allows the registry hosts.
- **Dependencies:** a registry's `lock` returns the whole set; each dependency is cached or fetched on its own. A cached package may have uncached dependencies; checks warn and say why (downloaded every build, a build fails if the registry is down or removes them, nobody reviewed them).
- **Licences:** only SPDX expressions on an allow-list are cached or baked automatically; anything else needs a reviewed clearance. Microsoft-only extensions (Pylance, cpptools, C#, Remote, Copilot) are yanked with alternatives.

### Recipes

- **Package recipes:** `recipes/packages/<registry>/<id>.yaml`, with the id inside like toolchain recipes:
  ```yaml
  id: rust-lang.rust-analyzer
  registry: open-vsx
  licence: MIT OR Apache-2.0
  cached:
    "0.3.3113":
      depends: []
      files:
        linux-arm64: { url: …, sha256: …, size: …, provenance: … }
        linux-x64:   { url: …, sha256: …, size: …, provenance: … }
  yanked:
    - { versions: ">=0.3.3200", reason: security, note: …, since: 2026-12-19 }
  cleared:
    - { signal: licence-changed, value: "SEE LICENSE IN EULA.txt", since: 2026-12-19, by: rconde, note: … }
  alternatives: []
  ```
  A recipe may only yank or clear, without caching anything.
- **Each processor separately:** given an id and a version, the registry picks each target's file (or `universal`), each with its own checksum and signature.
- **Yanks:** a version, a range or `*`, with a reason (`licence`, `security`, `broken`, `end-of-life`) and a note. Checks and builds refuse yanked versions and show why; `update` never picks one. A licence yank is re-examined whenever a newer version's licence passes again, so a fix is never hidden.
- **Clearances:** tied to the exact value reviewed plus a date, so a later change alerts again.
- **The same for toolchains:** toolchain recipes gain `yanked`, `cleared` and `alternatives` (e.g. `python:3.8`, end of life → `python:3.12`).
- **Written by the tool:** `hammer recipes yank|clear|add|update` write these entries (`by` from git, `since` today).

### Registries

- **A registry is a recipe plus an interface:**
  ```yaml
  # recipes/registries/open-vsx.yaml
  id: open-vsx
  namespace: vscode
  contract: 1
  interface:
    image: ghcr.io/pedagog-org/registry-open-vsx:1.2.0@sha256:…   # optional: prebuilt and public
    build:                                                        # optional: from the interface's repo
      git: https://github.com/pedagog-org/registry-open-vsx
      rev: 9b77e03…
  network: [open-vsx.org]
  needs: { platform: workspace }
  context: { requires: { vscode: "{platform.vscode}" } }
  install:
    build:   code-server --install-extension {file}
    session: code-server --install-extension {file}
  ```
- **The contract is Rust:** a crate, `pedagog-registry`, with one module per contract version (`v1`, `v2`, …). Each holds the types and a trait with four operations:
  - `versions`: what exists (version, pre-release, licence, targets, what it requires);
  - `lock`: from what was asked for and the context (targets, `vscode: 1.127.0`, `python: 3.12`), the exact files, dependencies included;
  - `verify`: does a downloaded file match its provenance (signatures);
  - `signals`: what the registry itself says (deprecated, delisted, replacement).
  Errors are `NotFound`, `Incompatible`, `Unavailable { retry_after }` and `Invalid`. An interface is `fn main() { pedagog_registry::v1::serve(OpenVsx::new()) }`; Pedagog calls it through the crate's client. The encoding underneath is JSON; nobody writes it.
- **Contract versions:** new optional fields don't bump; a breaking change does. Pedagog supports the current and previous version for a while and refuses others with a message saying which to update.
- **Where an interface comes from:** at least one of `image` and `build`.
  - `image` is pinned by digest; its tag is the readable version (`1.2.0`). The tool writes both, and an image without a digest is refused.
  - `build` is a Containerfile in two stages, compiling the interface and then running it from a slim image. Its inputs are pinned: the interface repo's source at `rev`, base images by digest, `cargo build --locked`. A build is named by that commit (`built from 9b77e03`).
  - There's no separate `version` field. This also covers private forks: they give only `build`, so nobody holds a pull credential.
- **Each interface has its own repo** (`pedagog-org/registry-<id>`), not `recipes`, so `recipes` stays recipes only, and each interface has its own CI and releases. Pedagog mounts each one as a submodule at `registries/<id>`, like `test-frameworks/python-pytest`, so local work has the source next to the contract crate.
  - It depends on `pedagog-registry` by a cargo git dependency pinned by `rev` (and its `Cargo.lock`); a contract change means bumping the rev.
  - Its CI builds the image on one native runner per architecture (`ubuntu-24.04-arm` and x86-64), merges them into one multi-arch image and pushes it to `ghcr.io/pedagog-org/registry-<id>` on merges to main; PRs build and test without pushing.
  - A `recipes` PR then pins the published digest in `image:`. Later, `hammer recipes` writes it.
  - Local work against an unmerged contract change: `cargo xtask registry-dev <id>` builds and tests the interface against the working tree's `crates/registry` (cargo's `--config patch`), then restores its `Cargo.lock`.
- **Interfaces are container images** built by their repo's CI or by the instance, so they carry their own tools (Python and uv for PyPI), run fenced (only their `network` hosts, a scratch folder, a time limit), run the same everywhere, and need no Pedagog release.
- **On an instance:** an admin turns registries on (`hammer registries enable open-vsx`) and off.
  - Enabling uses the image when there is one (pulled on every node); with only `build`, or with `--build`, the instance builds it with its in-cluster builds into its own registry. Then a test call.
  - Upgrades are manual: `hammer registries list` warns when the recipes name a different image digest or build source than what's running ("update available"), and `hammer registries upgrade open-vsx` applies it.
  - Enabled registries run all the time as small Deployments. A pod answers calls over HTTP through the contract crate's opt-in `listen` feature (axum), which serves the same operations as the one-shot `serve`; every interface opts in.
  - Disabling refuses new locks for its packages; existing locks keep fetching by URL and checksum, without signature checks or audits.
- **hammer talks to the instance's registries** through the api (`/api/registries/<id>/…`). Local images only for building or testing a registry interface, or trying a `recipes` change the instance doesn't have (`--local`).
- **`{platform.vscode}`** expands to what the platform recipe declares it provides (`provides: { vscode: "1.127.0" }`); `{toolchain.python}` to the toolchain's version.
- **Installers:** the registry recipe's `install` lines. PyPI uses uv (`uv pip install --python {toolchain.python} --no-deps {files}`); the installer never picks versions.

### The lock

- **`assignment.lock`,** YAML, written by `hammer lock`, committed next to `assignment.yml`: the context, then every package (requested or needed by), its exact version, toolchain, and per target its URL, checksum, size and signature. Whether it's cached isn't stored; that's looked up at build.
- **No versions to know** (decided 2026-12-21):
  - An extension listed without a version locks to the newest stable version whose `engines.vscode` range includes the platform's VS Code, and says so: "ms-python.python@2026.14.0 (newest that fits VS Code 1.127.0)".
  - The VS Code version comes from the platform recipe's `provides`; nobody types it. `--requires` overrides it and is hidden from the short help.
  - A pinned version that doesn't fit is an error naming the newest that does.
  - Targets default to both `linux-x64` and `linux-arm64`, so an assignment builds natively on either; a build downloads only its own target's files. `--target` narrows it, with a warning when the instance's own architecture is left out.
- **Upload refuses a lock that doesn't match** `assignment.yml` and says to run `hammer lock`; `hammer lock --update` takes newer versions on purpose.
- **Import and export name the toolchain and the format;** the file name is never trusted:
  ```sh
  hammer lock --from uv-py312.lock --toolchain python:3.12 --format uv-lock
  hammer lock --export --toolchain python:3.12 --format requirements -o requirements-py312.txt
  ```
  Formats: `requirements` (pinned, with hashes), `uv-lock`, `pylock`; `poetry-lock` and `pyproject` for import. Imports are checked afterwards with the usual warnings and errors.
- **Drift:** checks compare any `requirements.txt`, `uv.lock` or `pyproject.toml` in the assignment folder with the lock and say how to reconcile.

### Testing and setting up locally

- **`hammer test`** runs the tests against `solution/` (or another folder); **`--validate`** does exactly what the build does, from the same lock and Containerfile generator; **`hammer upload --list`** shows what would be uploaded and what's ignored.
- **Local recipes by default,** with a warning when they differ from the instance's commit. **`--online`** asks the instance to plan the build and returns the Containerfile, base and platform images by digest, the `recipes` commit, download links for cached files, the validation's limits and network policy, the test framework image by digest, and the processor it builds for.
- **Private forks:** an opt-in admin setting lets staff `hammer recipes pull` the instance's recipes.
- **`hammer setup`** asks what to set up (flags for scripts): a venv with the locked packages, VS Code pointed at it, and (off by default) extension recommendations. It expects uv and explains how to install it if missing; it never installs it.

### Times

- **Measured:** every build records each toolchain's and package's install time, size and whether it was cached or fetched; validation can also do a **practice session start** (opt-in) and time the session-start installs; sessions record their own.
- **Estimated** from size and recent speed where nothing's measured, and labelled so.
- **Shown:** estimates and suggestions at `hammer check` and upload; the measured build table at the end of `hammer upload --wait` and on the build page; session-start times (median, p95) on the assignment's staff page.
- **Notes say what kind they are,** in one column: ⓘ why (muted), ➜ suggest (accent), ⚠ warning, ✗ error; never by colour alone. Suggestions name their basis ("median of 31 builds").
- **Wording depends on who's asking** (the api knows admins from instructors): instructors get "ask an admin if you'd like them cached"; admins get the command. Rate-limit warnings tell instructors that limits apply and sessions may start slowly or fail, without how the cluster works.

### Audits and the report

- **`hammer recipes audit [packages|toolchains]`** checks `recipes`: updates that fit, yanks, licence changes, the registry's signals, recipes that disagree with their registry (e.g. a dependency list).
  - `--assignment`, `--course`, `--instance` widen it to what those use, fetched packages included (CLI only for now; scheduled instance audits in `jobs` later).
  - `--issue` writes the report into one living GitHub issue in `recipes`.
- **A weekly Action in `recipes`** runs it against the recipes only.
- **Before and after a platform upgrade** (decided 2026-12-21), `--against <recipes commit>` (or `--vscode 1.151.0`) audits locks against a candidate platform; without it, against the current one. Three levels:
  1. **ranges:** each locked extension's `engines.vscode` against the new VS Code, offline, from the lock;
  2. **signals:** deprecated, delisted or replaced, from the registry;
  3. **trial builds** (`--build` only): each assignment rebuilt on the new platform without becoming its current build, listing the failures.

  Levels 1 and 2 run by default. The upgrade procedure runs them against the new platform first, lists what would break, and asks before going on.
  - Each finding names the newest version that fits and the one-step fix, `hammer lock --update <package>` (for course staff, on their courses).
  - The assignment's staff page shows a badge while a locked package doesn't fit the platform.
- **Acting on it from the issue or the CLI:** each item shows the same command for a terminal and as an issue comment (`/recipes yank …`). A comment from someone with write access runs the command in an Action, which opens a PR to `recipes` and replies with its link. Arguments are passed as arguments, never through a shell.

### Network rules

- **Cilium's host-name policies** enforce allow-lists for sessions, builds and labs: enforced by the platform for every protocol, so no tool needs proxy support. This replaces the egress proxy `ARCHITECTURE.md` plans. Its risks (Pi kernels, replacing k3s's and kind's networking, memory) are being checked first ([research](https://github.com/pedagog-org/pedagog/tree/research/cilium-host-rules)).
- **Rate limits** are accepted for now, with warnings.

## Design

### New crate: `crates/registry` (`pedagog-registry`)
- `v1`: the types (`Version`, `Context`, `Wanted`, `Locked`, `File`, `Provenance`, `Signal`, `Error`), the `Registry` trait, `serve` and `Client`.
- `Client` runs an image per call (local) or calls an instance's api; `serve` reads one request on stdin and writes one response on stdout.

### Core
- Assignment parsing: `environment.packages`, the short and long forms, toolchain prefixes, ambiguity errors with suggestions.
- Recipe parsing: package recipes (`cached`, `yanked`, `cleared`, `alternatives`), registry recipes (`namespace`, `contract`, `interface`, `network`, `needs`, `context`, `install`), toolchain `yanked`/`cleared`/`alternatives`, platform `provides`.
- `assignment.lock`: read, write, compare with `assignment.yml`; import and export formats.
- Check messages with kinds (why, suggest, warning, error) and audience (instructor, admin).

### Store
- `registries` (enabled, image, contract), `package_timings` (build, practice, session), the recipes-pull setting.

### Api
- `/api/registries` (list; enable/disable for admins), `/api/registries/<id>/{versions,lock,verify,signals}` for logged-in staff, the online plan route, timings on build and assignment pages.

### Jobs
- One Deployment per enabled registry; image pulls on enable.
- Builds install from the lock: cached files from Garage, fetched by URL and checksum, `verify` per file; session-start installs for packages that can't be redistributed; timings recorded.

### hammer
- `registries list|enable [--build]|upgrade|disable`, `lock [--update] [--from|--export --toolchain --format]`, `test [--validate] [--online]`, `upload --list`, `setup`, `recipes add|update|yank|clear|audit|pull`.

### Recipes repo
- `registries/`, `packages/`, the weekly audit Action and the comment-command Action.

### Registry repos
- One per interface (`pedagog-org/registry-open-vsx` first), each a submodule of pedagog at `registries/<id>`; the interface, its tests and the image CI.

### Web
- The build page's time table and the practice start; the assignment staff page's session-start times; notes with kind icons.

## Alternatives considered

- **A full Open VSX mirror:** mirror mode copies metadata only, needs object storage already holding upstream's files, a Java server and Postgres, every version on every target (~6 TB), and still pins nothing.
- **Extensions as toolchain addons with `collect`:** superseded; extensions and libraries aren't OS installs.
- **Caching whatever an instructor names on first fetch:** only `recipes` decides what's kept; the rest is fetched.
- **A PR-opening update bot:** a report tool, usable from the issue and the CLI, instead.
- **Registries compiled into Pedagog (a Rust trait):** every registry would need a release. **WebAssembly programs:** no fence for pip, immature networking, a new dependency. **Plain programs:** no fence, per-OS builds, their tools on every machine. **Recipe-only HTTP mappings:** can't resolve dependencies.
- **A container per call on the instance:** always-on Deployments instead; calls are few but latency matters to people.
- **Refusing packages with dependencies,** or letting pip pick at build: not usable, or not repeatable.
- **No lock file, dependencies picked per build:** re-uploads could change versions.
- **Clearing by date alone:** silences anything older than the date.
- **An egress proxy (Squid) or resolving names on a timer:** tools must honour a proxy, or rules break when CDNs move.
- **Installs during a session:** everything allowed is there from the start.

## Open questions

- **Cilium on the Pis and kind:** kernel features, the networking swap, memory and CDN hosts ([research](https://github.com/pedagog-org/pedagog/tree/research/cilium-host-rules)).
- **Targets for PyPI:** wheels vary by platform tag and Python version (`cp312`); how the registry names targets.
- **Signature checks for registries without them** (most of PyPI): provenance is optional; what checks say.
- **Instructor notices after audits:** the staff page only, or email too.
- **Where registry images are published** for private forks of `recipes`.

## Rollback

- **Registries:** disabling one keeps existing locks working by URL and checksum.
- **Each PR reverts on its own:** before the build PR lands, the old extension path (the workspace platform's `extensions.install/allow`) stays; after, reverting it restores that path for new uploads, and stored builds keep working.
- **Store:** each migration has a down.
- **Cilium:** its own plan with its own rollback, after the research.

## Steps (PRs)

Each PR updates `docs/ARCHITECTURE.md` for what it ships.

1. **The contract crate** (`feat/registry-contract`): `pedagog-registry` v1, `serve` and a local `Client` (podman); tests with a fake registry interface.
2. **Packages in assignments and recipes** (`feat/packages`): parsing, ambiguity errors, package and registry recipes, toolchain yanks and alternatives, platform `provides`; tests for each error and suggestion.
3. **The Open VSX registry** ([detailed plan](2026-12-20-registry-interfaces.md)):
   - first, a contract-crate PR (`feat/registry-listen`): the `listen` feature;
   - then the new repo `pedagog-org/registry-open-vsx`: the interface, its tests against recorded responses, and its image CI;
   - then a pedagog PR mounting it at `registries/open-vsx`, and a `recipes` PR adding the registry recipe with the published digest.
4. **Registries on the instance** (`feat/instance-registries`) ([detailed plan](2026-12-20-registry-interfaces.md)): store, api routes, `hammer registries`, Deployments, role-aware messages; kind e2e enabling Open VSX.
5. **The lock** (`feat/assignment-lock`): `assignment.lock`, `hammer lock` (versions optional, the platform's VS Code from `provides`, both targets by default), `--update <package>`, upload's mismatch check, check messages with kinds.
6. **Builds from the lock** (`feat/build-from-lock`): cached and fetched installs, `verify`, session-start installs, timings; replaces the sessions plan's PR 3; kind e2e builds a workspace with basedpyright (cached) and a fetched extension.
7. **Local testing** (`feat/hammer-test`): `hammer test`, `--validate`, `--online`, `upload --list`, the drift warning, `recipes pull`.
8. **Setting up** (`feat/hammer-setup`): `hammer setup`, lock import and export formats.
9. **Audits** (`feat/recipes-audit`): `hammer recipes add|update|yank|clear|audit`, `--against` and `--build` for platform upgrades, the upgrade procedure's check, the staff-page badge; then the weekly Action and comment commands in `recipes`.
10. **Times on the web** (`feat/package-times`): the build table, the practice session start, session-start times, notes with kind icons.

**Later:** the PyPI registry; scheduled instance audits in `jobs`; Cilium host-name rules (after the research).

## Docs this PR changes

- `GLOSSARY.md`: Package, Registry, Cached, Fetched, Lock, Yank, Clearance.
- `docs/plans/2026-12-15-workspace-sessions.md`: the Extensions decisions and PR 3 point here.
