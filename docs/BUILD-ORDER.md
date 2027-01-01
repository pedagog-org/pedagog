# Build Order

How `hammer` turns an assignment and its recipes into an image, in the order things
run. Use this to reason about why a step sees (or doesn't see) something, and to debug
recipes.

## Phase order

Every assignment image is built in this order. Each phase is one or more `RUN` layers.

| # | Phase | Runs | Source |
| --- | --- | --- | --- |
| 1 | **BASE** | OS package-manager init, `student` user, `vend` helper | OS recipe `hooks.build.init` |
| 2 | **PLATFORM** | Platform install (`workspace`: code-server, extensions, policy; `upload`: nothing) | Platform recipe `hooks.build.steps` |
| 3 | **TOOLCHAIN** | Each toolchain in the order listed, each followed by its addons; what a toolchain requires comes before it | Toolchain recipes `steps` |
| 4 | **ASSIGNMENT** | The assignment's own build steps | Assignment `environment.steps` |
| 5 | **OS CLEANUP** | Package caches and other build leftovers removed | OS recipe `hooks.build.cleanup` |
| 6 | **FRAMEWORK OPTIONS** | `testing.framework`'s `options`, as YAML → `/pedagog/framework.yaml` (root, `0644`); `{}` without `options`; skipped without `testing:` | `assignment.yml` |
| 7 | **ASSIGNMENT FILES** | `starter/` → `/pedagog/starter` (root, read-only); on `upload`, also `tests/` and `solution/` → `/pedagog/tests`, `/pedagog/solution` (`grader:grader`, `0700`) | The archive's directories (`files:` in `assignment.yml` names them) |
| — | **RUNTIME** | `EXPOSE` ports, `USER student`, exec-form `ENTRYPOINT` (none on `upload`: it has no session) | Platform recipe `entrypoint` / `ports` |
| 8 | **GRADING FILES** | `workspace` only: `tests/` and `solution/` → `/pedagog/tests`, `/pedagog/solution` (`grader:grader`, `0700`), in the `grading` stage | The archive's directories |

Phases with no steps are skipped. Test runs override the entrypoint with the helper's
launcher (`/pedagog/bin/run-tests`), against `/pedagog/solution` for validation or the
submission at `/pedagog/submission` for grading.

### Two images for a workspace

A workspace's Containerfile has two stages, and its build pushes both:

```dockerfile
ARG SESSION=session
FROM pedagog/ubuntu:22 AS session
# phases 2–7 (starter files only), then RUNTIME
FROM ${SESSION} AS grading
USER root
# GRADING FILES: the tests and solution
USER student
```

- **The session image** (`…:<hash>-session`) is the `session` stage: everything a
  student works with, the test framework included, but no tests or solution.
  Sessions run it.
- **The grading image** (`…:<hash>`) is the session image plus the tests and
  solution. Validation and grading run it.
- In the cluster, Kaniko builds `--target=session` and pushes it, then builds the
  grading stage on the pushed image (`--build-arg SESSION=<ref>`). Locally `SESSION`
  names the stage, so `podman build` gives the grading image and `--target session`
  the session image.

### Why this order

- **BASE first:** everything else assumes the [OS init contract](ARCHITECTURE.md#os-init-contract):
  a working package manager, the `student` user and workspace, `curl`,
  `ca-certificates`, and `vend`.
- **PLATFORM before TOOLCHAIN:** platform steps may only rely on the OS contract, never
  on a toolchain. Toolchains can rely on the platform being installed.
- **Addons right after their parent:** an addon (e.g. `gdb` for `gcc`) may assume its
  parent is already installed.
- **Required toolchains before their requirer:** a toolchain whose recipe `requires`
  another (e.g. `pedagog-c-cpp` requires `python`) may assume it's installed. The
  required one moves up, bringing its parent along if it's an addon.
- **ASSIGNMENT after toolchains:** assignment steps can use every compiler and tool the
  assignment selected. A step that installs with apt runs `apt-get update` first
  (`apt-get update && apt-get install -y …`): no layer keeps apt's package index, so
  `apt-get install` on its own finds no packages ("Unable to locate package").
- **OS CLEANUP after the installs:** it sweeps up after every earlier phase, so caches
  from any phase don't end up in the image.
- **ASSIGNMENT FILES last:** they change most often, so editing tests or the solution
  rebuilds only these layers (the in-cluster build cache reuses everything before them).
  On a workspace the runtime comes before the tests and solution, so the session image
  is exactly the grading image's lower layers.
  A directory that's missing under its default name just isn't baked; environment-only
  renders (`hammer plan` without an archive's files) skip the phase.

### How steps run

A single-line command is one `RUN`. A multi-line command runs as one script with
`sh -e`, so any failing command fails the step; it's shown in the Containerfile as
comments, followed by a `RUN` that decodes it from base64 (Kaniko doesn't support
heredoc `RUN`s). The in-cluster build cache keys a `RUN` layer by this text, so a step
whose inputs change (e.g. a bumped ingredient) must change its script too.

### Pre-built base images

By default an assignment builds `FROM` the pre-built base image (e.g.
`pedagog/ubuntu:22`, built with `hammer plan --os ubuntu-22`), which already contains
phase 1, so BASE is left out. `hammer plan --show-base` emits a self-contained build
`FROM` the upstream image with BASE included.

`--registry` prefixes only the pre-built base image (`localhost/pedagog/ubuntu:22`).
Upstream images such as `ubuntu:22.04` are always pulled as written.

## Toolchains and addons

Every version is pinned in the assignment; there is no "latest". The assignment file is
the lockfile.

```yaml
toolchains:
  - gcc:13+gdb:12+valgrind:3      # shorthand: parent, then its addons
  - id: python:3.12               # object form, same meaning
    addons: [pytest:8]
```

- An addon must be one of the versions its parent recipe declares:

  ```yaml
  # toolchains/ubuntu-22/gcc/13.yaml
  addons:
    gdb: ["12"]
    valgrind: ["3"]
  ```

- The same toolchain at the same version, requested in several places (top level, or
  as an addon of more than one parent), is installed once, at its first position.
- A recipe's `requires:` lists the toolchains it needs, with the versions it accepts:

  ```yaml
  # toolchains/ubuntu-22/pedagog-c-cpp/1.yaml
  requires:
    python: ["3.11", "3.12", "3.13"]
    pedagog-pytest: ["3"]
  ```

  The assignment's pick is used if it's accepted; otherwise it's refused. One the
  assignment doesn't pick is added at the newest version every requirer accepts, and
  shows as `Toolchain: python:3.12 (required by pedagog-c-cpp:1) (newest it accepts)`.

### Several versions of one toolchain

Two versions of the same toolchain in one image (e.g. `gdb:13` and `gdb:15`) are
refused unless **each** of those versions allows it, in one of two ways:

- **In its recipe**, `coexist: true` means the recipe installs side by side (e.g. into
  `/opt/<id>-<version>`). This is the preferred way.
- **In the assignment**, a trailing `!` on **every** entry for that version
  (`gcc:13+gdb:15!`, or `id: gcc:13!` / `allow_coexist: true` in object form) means "install it anyway".
  The instructor takes responsibility: if the recipes overwrite each other, the image is
  broken.

Which coexisting version is the default on `PATH` is up to the recipes, not hammer.
The convention in the bundled recipes: install versioned binaries (`gcc-12`,
`python3.11`) and register them with `update-alternatives` at a priority derived from
the version, so the newest installed version is the default and the others stay
available by name. See `compiler-comparison.yaml` and `python-versions.yaml` in the
examples repo (`examples/`, fetched by `cargo xtask examples`).

When versions conflict, hammer lists each version, where it was requested, the versions
each parent allows and their overlap, and how to fix it:

```text
× toolchain `gdb` is selected at 2 versions, and not all of them allow coexisting:
    gdb:15  addon of gcc:13 (allows 14, 15)  coexist: recipe=no assignment=no
    gdb:13  addon of clang:17 (allows 13, 14)  coexist: recipe=no assignment=no
    versions allowed by every parent: 14
help: use gdb:14 everywhere, or set `coexist: true` in the gdb:15, gdb:13 recipe(s),
      or allow it in the assignment by marking every such entry: gdb:15!, gdb:13!
```

## Network

`environment.network` does **not** change the image. It is policy the platform enforces
with Kubernetes NetworkPolicies (validation runs now; sessions and grading later), and it
can change without a rebuild. Omitted, it denies all egress. Build steps always have
network access.

A workspace's `session.network` (same schema) is a session's own policy, separate from
validation's and grading's; omitted, it denies all egress. It doesn't change the image
either.

## Debugging

`hammer plan -f describe` prints the resolved order as a tree, which is the quickest way
to check what runs where:

```text
Assignment: pointers-and-memory
├── FROM ubuntu:22.04
├── BASE
│   └── OS: ubuntu-22
│       └── Step 1
├── PLATFORM
│   └── Platform: workspace
│       ├── Install code-server
│       ├── …
│       └── Write the start-up script
├── TOOLCHAIN
│   ├── Toolchain: gcc:13
│   │   ├── Install gcc 13
│   │   └── Set as default compiler
│   ├── Toolchain: gdb:12 (addon of gcc:13)
│   │   └── Install gdb
│   └── Toolchain: valgrind:3 (addon of gcc:13)
│       └── Install valgrind
├── ASSIGNMENT
│   └── Assignment: pointers-and-memory
│       └── Copy starter files
├── OS CLEANUP
│   └── OS Cleanup: ubuntu-22
│       └── Step 1
├── ASSIGNMENT FILES
│   └── starter/ → /pedagog/starter (read-only)
├── GRADING FILES (not in the session image)
│   ├── tests/ → /pedagog/tests (grader only)
│   └── solution/ → /pedagog/solution (grader only)
└── RUNTIME
    ├── user: student
    ├── entrypoint: /usr/local/bin/pedagog-start --bind-addr 0.0.0.0:8080 …
    ├── session params: file_uploads=false, file_downloads=false, terminal=true (courses may change them)
    ├── ports: 8080
    ├── network: deny by default; allow *.ubuntu.com:80,443
    └── session network: deny all egress
```

Give steps a `name:` so they're identifiable here; unnamed steps show as `Step N`.
