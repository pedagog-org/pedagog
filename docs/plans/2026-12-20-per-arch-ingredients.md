# Per-architecture ingredients

An ingredient can pin one file for every architecture, as today, or one file and sha256 per **target**: `linux-arm64` or `linux-x64` (the targets of the [packages and registries plan](2026-12-19-packages-and-registries.md)). A build uses its own target's file.

- **How it was decided:** the user chose this on 2026-12-20, out of three options for the kind e2e's `example_validates` failure in CI (#151).
- **Status:** the user accepted every recommendation below on 2026-12-20 (1A, 2 wait, 3 its own target, 4A, 5 stacked).

## Rationale

- **The workspace platform pins code-server's arm64 `.deb` only.** On an amd64 node its build fails with `dpkg: package architecture (arm64) does not match system (amd64)`. That breaks GitHub's runners (the e2e) and anyone on amd64.
- **Releases already ship both.** `pedagog-org/code-server` v4.127.0-pedagog.1 has an `_amd64.deb` and an `_arm64.deb`, but an ingredient can only pin one asset and one sha256.
- **Packages will need the same thing.** Package recipes already plan `files:` keyed by target, so ingredients should use the same shape.

## Decisions

- **Two forms.** Today's form stays valid and means the file is the same for every target (`any`):
  ```yaml
  - output: tool.tar.gz
    sha256: …
    url: https://…
  ```
  The new form pins one file per target, each with its own source and sha256:
  ```yaml
  - output: code-server.deb
    files:
      linux-arm64:
        sha256: 19831ffc…
        github: { repo: pedagog-org/code-server, asset: "code-server_*_arm64.deb", tag: v4.127.0-pedagog.1 }
      linux-x64:
        sha256: 92a1b4a3…
        github: { repo: pedagog-org/code-server, asset: "code-server_*_amd64.deb", tag: v4.127.0-pedagog.1 }
  ```
  An ingredient has exactly one of the two forms. `files` takes only `linux-arm64` and `linux-x64` as keys, and needs at least one.
- **Garage is unchanged.** Files are still stored once per content (`ingredients/sha256/<hex>`). The arm64 `.deb` keeps its sha256, so the object already stored stays valid, and nothing migrates.
- **The build's Containerfile names its target's file** (`PEDAGOG_INGREDIENTS` carries that file's sha256). Images built for different targets therefore have different Containerfiles, as they should.
- **A missing target fails before anything is built,** naming it: "platform/workspace: code-server.deb has no file for linux-x64 (it has linux-arm64)". jobs records it as the build's error. hammer gives the same message when it plans for that target, and `hammer upload`'s local check warns when a recipe the assignment uses lacks a target.
- **`hammer vend` fetches every target's file.**
- **A new `vend` rebuilds the OS base images:** the os layer installs `vend`, so their build hash covers it (found while implementing 4A; without it, clusters would keep the old `vend`).
- **Recipes:** `workspace.yaml` pins both `.deb`s (sha256 checked against the release's own digests). Its fallback `curl` downloads `$(dpkg --print-architecture)`'s file instead of a hard-coded arm64 one.

## Open questions (decided)

1. **How jobs knows the build's target.** Builds are Kaniko pods; Kaniko builds for the node it runs on.
   - **A. jobs' own architecture** (it's built per architecture), plus a `kubernetes.io/arch` nodeSelector on build pods so a build lands on a node of that architecture. This is the simplest option; a mixed cluster builds only for jobs' architecture. *Recommended.*
   - **B. A setting** (`PEDAGOG_BUILD_TARGET`, defaulting to jobs' own), and the same nodeSelector. Explicit, but one more knob.
   - **C. The build pod chooses:** `fetch-ingredients` gets every target's file and keeps its own node's. This needs no scheduling constraint, but the Containerfile can no longer name the file, and two builds of one upload could differ silently by node.
2. **Grading and session pods in a mixed cluster.** An image runs only on its own architecture, and today nothing pins those pods either. Should they get the same nodeSelector now, or wait for a mixed cluster? *Recommended: wait; every cluster today has one architecture (Pis, local kind, CI kind).*
3. **What jobs keeps in Garage.**
   - **Every target's file,** mirroring `hammer vend`. That's about 190 MB more on the Pis for code-server alone.
   - **Only its own target's** (plus `any` files). With 1A no build could use the others. A file for the other target is then unpinned, so the next pass deletes it. *Recommended.*
4. **Where per-target files live on disk, for local builds.** `hammer vend` writes `ingredients/<type>/<id>/<file>` today, and local builds mount `ingredients/` at `/pedagog/ingredients`.
   - **A. A target folder:** per-target files go to `ingredients/<type>/<id>/<target>/<file>`, locally and in build pods. The Containerfile sets `PEDAGOG_TARGET`, and `recipes/lib/vend` looks in `$PEDAGOG_TARGET/` first, then where it looks today. Existing recipes keep working; `vend` changes in `recipes`. *Recommended.*
   - **B. Leave `vend` alone:** build pods put the chosen file at today's path, and locally `hammer vend` puts the host's target there and the others in target folders. `vend` doesn't change, but the same command lays files out differently by host.
5. **Branch.** The work can go on `fix/e2e-drift` (#151), so #151 turns green by itself. Or it can go on a branch stacked on it, merged together, with the e2e run on the stacked PR. *Recommended: stacked (`feat/per-arch-ingredients`), so the test fixes and the feature are reviewed apart.*

## Alternatives considered

- **Run the e2e on an arm64 runner.** This matches the Pis, but Chrome for Testing has no linux-arm64 chromedriver, and amd64 deployments would still fail.
- **Skip the workspace lane on amd64.** This hides the gap.
- **A `{target}` placeholder in `asset` with a sha256 per target.** It's shorter, but it only works for GitHub sources whose names line up, and it departs from the packages plan's `files:`.

## Rollback

- Revert the pedagog PR and move the `recipes` pointer back. The single-file form is unchanged, so older recipes keep working throughout.
- Garage needs nothing undone. An amd64 file stored meanwhile is unpinned after the revert, so the next pass deletes it.

## Steps

1. **core:** add `Target` (`linux-arm64`, `linux-x64`, from Rust's architecture names), the two ingredient forms, `file_for(target)` with the missing-target error, and pins resolved for a target. Unit tests for parsing, refusals and selection.
2. **render/resolve:** resolve takes a target, `PEDAGOG_INGREDIENTS` names the target's file, and `Needed` paths follow open question 4.
3. **jobs:** pick the target (open question 1), keep the matching pins in Garage (open question 3), and fail a build whose recipe lacks the target with the message above. Tests for `pinned` and for the error.
4. **k8s:** the nodeSelector on build pods, if 1A or 1B.
5. **hammer:** `vend` fetches every target (and `--prune` knows the target folders); `plan` uses the host's target; the upload check warns about missing targets. Tests.
6. **recipes** (its own PR, merged with a merge commit or rebase, never squashed): `workspace.yaml` with both files and the architecture-aware fallback, plus `lib/vend` if 4A. Bump the pointer in pedagog.
7. **docs:** ARCHITECTURE's Ingredient Vendoring section.
8. **CI:** the kind e2e green on GitHub's amd64 runner; the local e2e still green on arm64.
