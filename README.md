# Pedagog

A platform for secure browser-based coding assignments.

## Getting Started

See [docs/SETUP.md](docs/SETUP.md) for infrastructure setup instructions.

## Development

Run once per clone to enable the git hooks. The pre-commit hook runs `cargo fmt --check`
(seconds). The pre-push hook runs `cargo clippy` for the workspace and for wasm (warnings
are errors) and, when a query or migration changed since main, checks the `.sqlx/` cache
against an empty database (`cargo xtask db-prepare-check`; needs `cargo xtask db-up`).
Bypass with `--no-verify`):

```sh
cargo xtask install-hooks
```

CI (`.github/workflows/ci.yml`) runs the same checks plus `cargo test --workspace` on
every pull request and push to `main`, with a Postgres service for the database tests, and
fails if the committed `.sqlx/` query cache is stale (regenerate with `cargo xtask db-prepare`).
The toolchain is pinned in `rust-toolchain.toml`; a bump also changes `RUST_VERSION` in the api and
jobs Containerfiles (their builds fail until it matches).

To keep `git blame` from attributing lines to bulk-formatting commits:

```sh
git config blame.ignoreRevsFile .git-blame-ignore-revs
```

Tests resolve the real recipe corpus in the `recipes/` submodule and fail if it isn't
checked out. Fetch it once per clone (or set `PEDAGOG_SKIP_RECIPE_CORPUS=1` to skip
those tests):

```sh
git submodule update --init recipes
```

The example assignments live in their own repo,
[pedagog-org/examples](https://github.com/pedagog-org/examples), checked out at `examples/`
as an opt-in submodule: clones, `--recursive` and plain `git submodule update` skip it, so
its judge data stays out of every clone. Their tests skip with a note until it's fetched
(CI sets `PEDAGOG_REQUIRE_EXAMPLES=1`, so there they fail instead), and warn when the
checkout is behind the commit pedagog pins. Fetch it, or move it to the pinned commit:

```sh
cargo xtask examples   # git submodule update --init --checkout examples
```

## Development tasks (`cargo xtask`)

Every development task is a `cargo xtask` subcommand (Rust, in `crates/xtask`; no shell
scripts): `cargo xtask --help` lists them. The main ones:

| Task | What it does |
| --- | --- |
| `db-up`, `db-down`, `db-shell` | The dev Postgres in podman |
| `db-prepare`, `db-prepare-check` | Refresh or check `.sqlx/` against an empty, migrated database |
| `precommit`, `prepush` | What the git hooks run: fmt; then clippy (native and wasm) and the sqlx cache when queries changed |
| `web-dev`, `web-build` | The web UI with trunk (http://localhost:3000) |
| `kind-up`, `kind-load all`, `kind-deploy`, `kind-down` | The local kind cluster |
| `kind-api` | Port-forward the api, Mailpit and GlitchTip |
| `kind-ca` | Make kind's local CA if needed and print how to trust it (session hosts without a browser warning) |
| `kind-add-admin EMAIL`, `kind-login EMAIL`, `kind-as NAME ARGS…` | Personas on kind |
| `e2e [--reuse] [--web-dev] [FILTER…]` | The end-to-end tests on kind. `--reuse` keeps the last run's course and counts the checks it passed as done (unless a filter names them), so only what changed runs again; `--web-dev` opens the browser checks on `web-dev` (http://localhost:3000), so a web change needs no `kind-load` |
| `plan`, `describe`, `vend`, `build-base`, `build`, `squash`, `run`, `dev` | Build and run assignment images locally |
| `examples`, `validate [--since REF \| --all \| DIR…]` | Fetch `examples/` at the pinned commit; build examples with podman and run their reference solutions as jobs validates an upload (`--since` takes a ref of the examples repo; validate uses `examples/` as checked out) |
| `registry-dev ID` | Build and test `registries/ID` (a registry interface submodule) against this checkout's contract crate, then restore its `Cargo.lock` |
| `seed-target [--refresh]` | Start a worktree's `target/` as a clone of a warm build of origin/main (`target/seed/` in the main checkout), so only our crates rebuild; `--refresh` rebuilds the seed. Agents run it in their worktree before their first build |

### Building & running assignments locally

Needs `podman` and a `recipes` checkout (`os/`, `platforms/`, `toolchains/`) in
`HAMMER_RECIPES`. Images are tagged `localhost/pedagog/<assignment-basename>`; `run`
mounts a working directory at `/workspace` (`--workdir`, default `.`), exposes a port
(`--port`, default 8080) and caps each container at 512 MiB, 1 CPU and 256 processes.

- **`plan ASSIGNMENT`**: the generated Containerfile (FROM the pre-built base image).
- **`describe ASSIGNMENT`**: what it builds, as a tree: phases, layers, steps, runtime and
  network policy.
- **`vend [FILTERS…]`**: download recipe ingredients (e.g. the code-server `.deb`) into
  `recipes/ingredients/`, so builds don't download at build time
  (`--os/--platform/--toolchain <ID>`).
- **`build-base OS_ID IMAGE_TAG`**: a base OS image from an OS recipe (once per OS recipe,
  or when it changes).
- **`build ASSIGNMENT`**, **`squash ASSIGNMENT`** (reclaim space from deleted files),
  **`run ASSIGNMENT [ARGS…]`**, **`dev ASSIGNMENT [ARGS…]`** (build, then run).

```sh
cargo xtask build-base ubuntu-22 pedagog/ubuntu:22   # once per OS recipe
cargo xtask examples                                 # once: fetch examples/
cargo xtask plan examples/pointers.yaml              # what it will build
cargo xtask dev examples/pointers.yaml               # build + run
cargo xtask squash examples/pointers.yaml            # optionally, after a build
```
