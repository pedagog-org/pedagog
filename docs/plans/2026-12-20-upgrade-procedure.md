# Upgrades are planned downtime (#187)

## Rationale

- Decided 2026-12-20 (#187): an upgrade stops `api` and `jobs`, migrates, and starts both on the new version. Old and new code never run against the same schema.
- Today `api` uses the default rolling update: a new api pod migrates while the old one still serves. `api` and `jobs` also roll out independently.
- sqlx refuses to start a binary against a database with migrations it doesn't know (`VersionMissing`): an old pod restarting mid-rollout, or a rollback onto older images, fails to start.
- There is no way to revert migrations from a deployed image: `pedagog-api` has only `add-admin`.
- A minute or two of downtime per upgrade is fine for a single course; upgrades are scheduled outside exams.
- Crashes stay as they are: Kubernetes restarts a failed pod on the same version.

## Alternatives considered (rejected by the user)

- **Rolling updates with expand/contract migrations**, and sqlx's `set_ignore_missing(true)` so an older binary starts on a newer schema.
  - No downtime, but every schema change is split over two or three releases and each one has to stay compatible with the release before.
  - `set_ignore_missing` silences the check that catches a rollback onto the wrong schema.
  - Too much discipline for one course's scale.
- **Migrations as a separate Kubernetes Job** before the deployments roll.
  - A clear migration step, but a third thing to deploy and order (Job, then api and jobs), and it still doesn't stop old pods serving on the new schema.
  - Migrations already run once on the first start, under sqlx's advisory lock.

## Design

- `deploy/base/api/deployment.yaml`: `strategy: Recreate` (`jobs` already is). A plain `kubectl apply` or `rollout restart` then stops the old pod before the new one starts.
- **Upgrade:** scale `api` and `jobs` to 0, wait until their pods are gone, apply the new version, wait until both are ready. Whichever starts first migrates, under sqlx's lock; the other finds nothing to do.
- **`pedagog-api migrate-down <version>`:** reverts every applied migration above `<version>` with its `.down.sql` (sqlx's `Migrator::undo`), newest first, each in a transaction. `<version>` must be 0 or a migration this binary knows, so a typo can't revert everything. It prints the versions it reverted.
  - In the store crate (`db::migrate_down`), a thin CLI in api, beside `add-admin`.
  - Run with the **newer** binary: only it has the newer migrations' `.down.sql`.
- **No `migrate` (up only) subcommand.** The procedure's start step already migrates, once, under the lock; a separate step would only matter with a migration Job, which was rejected.
- **`cargo xtask kind-upgrade`:** builds the api, jobs and jobs-init images (while the old ones still serve), stops both, loads the images into the node, applies the kind overlay (`kind-deploy`), restores each deployment's replicas and waits until both are ready.
- **Docs:** ARCHITECTURE.md (upgrades are stop → migrate → start; crashes restart on their own; migrations needn't stay compatible with the previous release, but each needs a working down) and SETUP.md (production upgrade and rollback).

## Rollback

- **Of an upgrade** (documented in SETUP.md): stop both; run `pedagog-api migrate-down <the older release's last migration>` with the newer image (a one-off pod, since both deployments are at 0); start both on the older images.
  - Lossy: a down that drops a column or table drops what was written into it since the upgrade. Take a `pg_dump` before each upgrade.
- **Of this change:** revert the PR. `strategy: Recreate` back to the default changes nothing stored; the subcommand and the xtask task are additive.

## Open questions

- **Production image tags:** the prod overlay deploys a fixed tag (`prod`). With the default `IfNotPresent` pull policy a node that already has `prod` keeps its old copy, and a rollback needs the older images to still exist. Proposal: a tag per release (e.g. the commit's short sha), set in the overlay's `images:`. Documented as the procedure; the overlay itself isn't changed here.
- **Guarding `migrate-down`:** nothing stops it running while api or jobs still serve; the procedure says to stop them first. A check (refuse while other connections are open, say) could come later if needed.
- **Backups:** there's no backup procedure yet; the upgrade steps take a `pg_dump` by hand.

## Steps

1. This plan.
2. `strategy: Recreate` on the api Deployment; check overlays don't override it.
3. `db::migrate_down` in the store crate, and a sqlx test that runs every migration up, down to 0, and up again. Fix any broken `.down.sql`.
4. `pedagog-api migrate-down <version>`, with tests of its argument handling.
5. `cargo xtask kind-upgrade`, reusing the review task's image builds and `kind-deploy`; tests for its pure helpers. Try it on the local kind cluster.
6. ARCHITECTURE.md and SETUP.md.
