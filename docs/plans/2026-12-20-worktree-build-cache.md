# Fast builds in agent worktrees

## Rationale

- Each background agent starts in a fresh worktree under `.claude/worktrees/` with no `target/`, so its first `cargo clippy` / `cargo test` builds all ~460 units cold.
- That costs time (measured below: ~2¼ min before the agent can test anything) and disk (5.6 GB per worktree), and with several agents at once they also fight over the CPU.
- What we need: a new worktree's first build reuses the registry dependencies and rebuilds only our own crates. It must never reuse a stale build of our own crates (the mtime bug from #191).

## Measurements

- Machine: 10 cores, APFS, cargo 1.97.1. Other agents were building at the same time (load average 10–35), so the timings are noisy. Each case ran once.
- Commands are the CI ones: `cargo clippy --locked --workspace --all-targets --all-features`, then `cargo test --locked --workspace --all-features --no-run`.

| Case | clippy | test build | Total | Rebuilt |
|---|---|---|---|---|
| Cold (empty `target/`) | 75.7 s | 62.5 s | **138 s** | 461 units, then 441 |
| Clone of the main checkout's `target/debug` | 19.8 s | 53.9 s | **74 s** | 31, then 351 |
| Clone of a warm seed (same commit, same commands), sources newer | 21.5 s | 11.3 s | **33 s** | our 13 crates only |
| Same warm seed, sources unchanged and older (another absolute path) | 0.8 s | 0.5 s | 1.3 s | nothing |

- Cloning with `cp -c -R` (clonefile): 2.9 s for main's `target/debug` (4.6 GB, 14,854 files) and 5.1 s for the warm 5.6 GB seed. It uses no extra disk until files are rewritten.
- Main's `target/` is an ad hoc mix (rust-analyzer, xtask runs, older feature sets). It had almost none of the `--all-features` test-profile artifacts, so the test build barely improved. A useful seed must be built with the commands agents actually run.
- Our crates rebuilt in the main-clone case because the worktree's files (checked out at 21:36) were newer than main's artifacts (01:08–14:39). Without that, cargo would have reused them.

### Path independence (verified)

- Fingerprint slots (`.fingerprint/<crate>-<hash>`) for our crates are **the same at any absolute path**. A seed built in one directory and copied to another (with its sources) rebuilt nothing.
- Registry dependencies live at the same `~/.cargo/registry/src/...` path for every worktree and are fingerprinted by version, not mtime, so a Cargo.lock change gives a new slot. They are safe to reuse.

### Mtime staleness (verified, the #191 failure mode)

- For our own crates, cargo decides freshness by comparing source mtimes with the artifact's dep-info mtime. It does not hash the sources.
- Test: I added a `#[test]` to `crates/core/src/lib.rs` and ran `touch -t 200001010000` on it, then ran the test build. **0 units rebuilt**, and core's test binary did not list the new test (a stale artifact). The control (same edit, current mtime) rebuilt 7 crates and listed the test.
- So a cloned `target/` is wrong whenever a worktree file is *older* than the seed's artifact for its crate but has *different contents*. That happens when:
  - the seed is refreshed after the worktree was checked out (files that are unchanged in the worktree stay older);
  - an existing worktree is re-seeded;
  - files arrive with their original mtimes preserved (`cp -p`, `tar`, `rsync -a`).
- A brand-new worktree seeded right away is safe, because git stamps every file it writes with the current time. Relying on that ordering is fragile, though.
- Mitigation (verified): make our crates rebuild once after cloning. `cargo clean -p <all 13 members>` fixed the stale test but also removed 29 shared registry crates (http, hyper, axum, kube…), so the test build took 24.8 s. Bumping the mtimes of our sources to "now" rebuilds only our 13 crates; that is the 33 s row above.

### Shared target directory (verified)

- A second cargo in the same target directory printed `Blocking waiting for file lock on build directory` and waited for the first to finish. Concurrent agents would build one at a time.
- Because slots don't depend on the path, two worktrees on different branches share our crates' slots. The newest build wins, and an older-mtime checkout silently reuses the other branch's code (the staleness above). With newer mtimes they rebuild each other's artifacts (thrash) instead.

## Alternatives considered

1. **sccache (`RUSTC_WRAPPER`)**, a content-hashed cache.
   - Verified from the sccache v0.22.0 README, `docs/Rust.md` and `src/compiler/rust.rs` (the v0.22.0 tag, released 2026-12-19):
     - Incrementally compiled crates are not cached by default, and in the dev profile that is every workspace member. `SCCACHE_ALLOW_INCREMENTAL=cache` caches them, or set `CARGO_INCREMENTAL=0`.
     - `bin`, `dylib`, `cdylib` and `proc-macro` crates are not cached (they invoke the linker). `SCCACHE_CACHE_PROC_MACROS=1` opts proc-macros in. This build has 107 proc-macros and ~80 build scripts.
     - Build scripts *running* (for example aws-lc-sys and ring compiling C) are never cached, because sccache only wraps rustc.
     - The cache key leaves out `--out-dir`, `-L` and `--extern` paths (externs are hashed by content). It does hash `CARGO_*` env vars, the cwd, and env vars that a crate reads with `env!`. So a registry crate that does `include!(concat!(env!("OUT_DIR"), …))` misses across worktrees unless `SCCACHE_BASEDIRS` is set (sccache then also strips cargo's build root).
     - Local disk cache: `~/Library/Caches/Mozilla.sccache`, 10 GB by default. It runs a local server that exits after 10 minutes idle.
     - `docs/Rust.md` says `--emit` must include `link`, but the v0.22.0 source accepts metadata-only (`cargo check` / clippy) compiles. The docs are out of date here.
   - Assumed, not measured (sccache isn't installed): it would skip rustc for most registry libraries on a cold worktree, but not for build-script runs, proc-macros, links or our crates. It would land somewhere between the cold and warm-seed rows.
   - Cons: a new tool to install, a background server, and extra env/config in every shell. It adds little once a warm seed exists.
2. **APFS clone of an existing `target/`** (`cp -c -R`). No new tool, instant, copy-on-write.
   - Main's `target/` is the wrong seed (wrong feature sets, and other sessions may be writing to it mid-clone).
   - It needs the mtime bump above to be safe.
3. **One shared `CARGO_TARGET_DIR`**. Rejected: agents serialize on the lock, and branches share slots, which can give stale builds (above).
   - Note: `cargo xtask review` already does this (`target/review/target`, shared by every PR checkout). See open questions.
4. **Other cheap knobs** (not measured):
   - `CARGO_INCREMENTAL=0` for agents: smaller `target/` (main's `incremental/` is 2.1 of 4.6 GB) and our crates become cacheable by sccache. Cost: slower edit/rebuild loops inside the agent.
   - `[profile.dev.package."*"] debug = false` or `debug = "line-tables-only"`: smaller deps and faster links. It changes the user's own debugging, repo-wide.
   - Hardlink copies (`cp -al`) instead of clones: rustc/cargo could write through into the seed. Rejected.
   - `-Z checksum-freshness` (content hashes instead of mtimes) would remove the staleness class entirely, but it is nightly-only (cargo#14136).
   - `build.build-dir` (stable since 1.91) only moves the intermediates. It doesn't share them, and the lock and slots are the same.

## Recommendation

- **A dedicated warm seed plus an APFS clone per worktree, with an mtime bump**, as a `cargo xtask` command. No new tool or dependency.
  - **Seed:** `target/seed/` in the main checkout. It holds a detached worktree at `origin/main` (`target/seed/src`, like `target/review/<PR>`) and its own `target/seed/target`, built with exactly what agents run: clippy all-targets/all-features, `test --no-run --all-features`, and wasm32 clippy for `pedagog-web`.
  - **Seeding a worktree:** clone `target/seed/target` into the worktree's `target/`, then set the mtime of every tracked file under `crates/`, plus `Cargo.toml`, `Cargo.lock` and `.sqlx/`, to now. Only our 13 crates rebuild; registry deps are reused.
  - **Expected:** ~33 s to "tests built" instead of ~138 s. Disk is shared copy-on-write, except our rebuilt crates.
- sccache is not worth adding now. Revisit it if the seed goes stale often (Cargo.lock churn) or for CI.

## How agents would use it

- One line in agent briefs: "Before your first build, run `cargo xtask seed-target`". Better: a Claude Code hook runs it when a worktree is created (see open questions).
- `cargo xtask seed-target` in a worktree: clone and bump. Refuses if `target/` exists (`--force` replaces it).
- `cargo xtask seed-target --refresh` (in the main checkout): fast-forward the seed worktree to `origin/main` and rebuild it, incrementally.

## Implementation steps

1. Branch `feat/seed-target`.
2. xtask, `seed-target --refresh`: `git fetch`, add the seed worktree or `git checkout --detach origin/main` in it, then run the three builds with `CARGO_TARGET_DIR=target/seed/target`. Take a lock file so two refreshes don't overlap.
3. xtask, `seed-target`: find the main checkout (`git rev-parse --git-common-dir`), check the seed exists, and run `cp -c -R <seed>/target <worktree>/target` (APFS only; on another filesystem, fail with a message). Then set mtimes with `std::fs::File::set_modified`; `git ls-files` lists the files.
4. Unit tests (inline): the list of files to touch (crates/, manifests, .sqlx; not submodules), the "refuse if target exists" rule, and the mtime bump making files newer than a given artifact.
5. Manual check, repeating the probe above: refresh the seed, create a worktree, edit + `touch -t 2000` a core file, seed, test build. The new test must be listed.
6. Agent-brief line or hook. Then update `docs/ARCHITECTURE.md` (dev experience) and the README's dev section.

## Rollback

- Delete `target/seed/` and stop calling `seed-target`. Worktrees go back to cold builds. Nothing outside xtask changes.
- A worktree that seems wrong: `cargo clean` in it, then rebuild cold.

## Open questions

- Hook vs brief line: does Claude Code have a hook that runs when an agent's worktree is created? If it does, seed automatically.
- When to refresh the seed: by hand, after each merge to main, or automatically when `seed-target` sees its commit is behind `origin/main` on `Cargo.lock`?
- Seed scope: include the wasm32 clippy and `web-test` builds? `--profile web` (release, LTO) is likely too costly to keep warm.
- Worktree cleanup: Claude Code removes unchanged worktrees. Does a gitignored `target/` block or slow that? Disk is mostly shared anyway.
- **Existing risk to fix separately:** `cargo xtask review` builds every PR checkout into one shared `target/review/target`. Re-reviewing a PR whose checkout is older than another PR's build can run the other PR's code (the staleness mechanism verified above). A fix: per-PR target dirs seeded the same way, or the mtime bump after checkout.
- Side note: `aws-lc-sys` (a C build, slow when cold) comes in through `object_store`'s `aws` feature, although the rest of the tree uses ring. Is that intended?
