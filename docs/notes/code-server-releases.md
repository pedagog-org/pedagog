# code-server Release Process

Pedagog maintains a fork of code-server at **pedagog-org/code-server**. Its `main` is
upstream (coder/code-server) plus the pedagog changes, kept by merge commits:

- `patches/server-policy.diff`: reads `/etc/vscode/policy.json` into the server and the web
  workbench (see `code-server.md`).
- `patches/hide-ai-command.diff`: hides "Use AI Features with Copilot" under
  `DisableAIFeatures`.
- `patches/series`: both of the above, before `app-name.diff`.
- `.github/workflows/release.yaml`: a `targets` input and VS Code build caches.
- `.github/workflows/publish.yaml` is deleted: the fork never publishes to npm, Docker Hub
  or the AUR. If an upstream merge changes it, resolve the modify/delete conflict by keeping
  the deletion.

Releases are cut from the fork's `main` by its own `release.yaml`. Debs are never built or
uploaded by hand.

---

## Version naming

```
v4.X.Y-pedagog.N
```

- `4.X.Y` — the upstream code-server release merged into the fork's `main`
- `N` — patch revision; increment when re-releasing against the same upstream version

The version string flows into the binary:
1. Workflow input `version` → `VERSION` env var (strips leading `v`)
2. `ci/build/build-vscode.sh` injects `VERSION` into `product.json` as `codeServerVersion`
3. `code-server --version` outputs: `4.131.0-pedagog.1 <commit> with Code 1.131.0`

A tag is never moved or reused. A new build is a new tag (`-pedagog.N+1`).

---

## Updating to a new upstream release

1. Merge the upstream tag into the fork's `main` with a merge commit:

   ```sh
   git remote add upstream https://github.com/coder/code-server.git
   git fetch upstream --tags
   git checkout main
   git merge --no-ff v4.X.Y
   ```

2. Check that every patch applies to the new `lib/vscode` (`quilt push -a`). The release
   workflow runs the same command and fails on a hunk that doesn't apply.
3. Push `main`.

Known limit (December 2026): `server-policy.diff` no longer applies from upstream
v4.132.0 (VS Code 1.132), and upstream's `release.yaml` was rewritten in v4.146.0 for coder's
own signing. Both need porting before the fork can go past v4.131.0. See issue #195.

---

## Releasing

**1. Trigger the release workflow on `main`**

```sh
gh workflow run release.yaml \
  --repo pedagog-org/code-server \
  --ref main \
  --field version=v4.131.0-pedagog.1
```

Omit `--field targets` to build all platforms (linux-x64, linux-arm64, darwin-x64,
darwin-arm64). For a test build of one platform, add `--field targets=linux-arm64`.

The workflow creates a **draft** release. A draft has no tag yet. Note the run's commit:

```sh
gh run list --repo pedagog-org/code-server --workflow=release.yaml --limit 1 \
  --json databaseId,headSha,status,conclusion
```

**2. Publish the draft at the commit it was built from**

Publishing creates the tag. Without `--target` the tag is made from `main`'s newest commit
at that moment, which may not be the commit the debs were built from. That is how
`v4.127.0-pedagog.1` ended up on a later commit (issue #195). Always pass the run's
`headSha`:

```sh
gh release edit v4.131.0-pedagog.1 \
  --repo pedagog-org/code-server \
  --target <headSha> \
  --draft=false
```

Then check that the tag's commit is the run's `headSha`:

```sh
gh api repos/pedagog-org/code-server/commits/v4.131.0-pedagog.1 --jq .sha
```

---

## Checking the debs

Before pinning a release in recipes, download both debs into a fresh directory, note their
sha256, and read the VS Code version from the deb (nothing from it is executed):

```sh
gh release download v4.131.0-pedagog.1 --repo pedagog-org/code-server \
  --pattern 'code-server_*_amd64.deb' --pattern 'code-server_*_arm64.deb' --dir debs
shasum -a 256 debs/*.deb
mkdir x && (cd x && ar x ../debs/code-server_4.131.0-pedagog.1_arm64.deb && tar -xf data.tar.*)
jq -r .version x/usr/lib/code-server/lib/vscode/product.json      # VS Code version
jq -r .codeServerVersion x/usr/lib/code-server/lib/vscode/product.json
jq -r .version x/usr/lib/code-server/package.json                 # code-server version
```

---

## Pinning it in pedagog

Update `platforms/ubuntu-22/workspace.yaml` in pedagog-org/recipes: each target's `asset`,
`tag` and `sha256`, and `provides.vscode` to the VS Code version read above. Merge the
recipes PR with a merge commit (never squash), then bump pedagog's `recipes` submodule.
