# Automatic backups, and upgrade and rollback commands (#193)

- **Status:** draft for review. Q1–Q25 were decided on 2026-12-22 (Decisions). New questions
  start at Q26. Nothing here is implemented yet.
- **Follows:** #187 / #190 (`docs/plans/2026-12-20-upgrade-procedure.md`): upgrades stop
  `api` and `jobs`, apply the new version, and start both. SETUP's step 3 has an admin take a
  `pg_dump` by hand, onto their own machine.
- **Related:**
  - #241: Postgres and the registry move to `strategy: Recreate` (was Q10);
  - #243: off-site backups (was Q1);
  - #244: Garage's volume and disk alert (was Q11);
  - #169: pushes go through a port-forward;
  - #166: the production cluster and its burn-in.
- **Recommended answers** to Q26 and later are written into the design. Each is marked with
  its number, e.g. (Q26).

## Rationale

- **An upgrade can lose data:** a migration with a bug, a rollback whose `.down.sql` drops
  columns or tables, or a new release that deletes objects by mistake. Today the only copy is
  a hand-made dump on the admin's machine, and only if they remember. That also puts student
  data on a laptop.
- **No other backups exist.** Grades, memberships and submission records live only in
  Postgres. Submission files, uploads and workspace copies live only in Garage. Longhorn's
  three replicas protect against a disk or node failing. They don't protect against a bad
  migration, a mistaken delete, or a bug.
- **Upgrading and rolling back production should each be one command,** with the same steps
  as on kind, so nothing is skipped or done out of order.
- **Wanted before the beta.**

## Decisions (2026-12-22)

- **Q1:** backups live in the cluster, in a new Garage bucket `pedagog-backups`. Off-site is
  #243, which starts with UF-approved storage and encryption.
- **Q2:** nightly backups at 04:00 `America/New_York`, on in production and suspended on kind.
  No WAL archiving or point-in-time recovery.
- **Q3:** retention by count, applied only after a new backup succeeds: the newest 14 nightly,
  10 upgrade and 5 manual.
- **Q4 (changed):** the database **and Garage's objects** (every object in `pedagog` and
  `pedagog-workspaces`). Objects are copied each night into `pedagog-backups` with server-side
  copies, only new or changed ones. This undoes bugs, bad deletes and bad upgrades, but not a
  lost disk. Registry images and Secrets stay documented as not covered.
- **Q5:** no extra encryption inside the cluster; decided with off-site (#243).
- **Q6:** restore into a fresh database, verify, swap by rename, and keep the replaced one;
  plus a `check` mode.
- **Q7:** `cargo xtask kind-restore-check` runs in the nightly e2e workflow; production does a
  `check` drill at the start of each term.
- **Q8:** `jobs` alerts through GlitchTip when the last nightly success is over 26 h old
  (warning) or over 50 h (error). That covers the object copy too, since it's the same Job.
- **Q9:** a failed backup aborts the upgrade, and both start again on the old images.
- **Q10:** done separately in #241.
- **Q11:** Garage's volume and disk alert are a separate ticket, #244.
- **Q12 (changed):** production upgrades get a `cargo xtask` command. SETUP keeps the `kubectl`
  steps as the explanation and the fallback.
- **Q13:** no Pi measurement now; measure during the cluster burn-in (#166).
- **Q14 (changed):** object copies use **rclone** from the start: `rclone sync --backup-dir`,
  with the image pinned by digest. This is a new image, approved.
- **Q15:** two keys. The backups key reads the app buckets and writes `pedagog-backups`. A
  restore key, mounted only by restore pods, writes the app buckets.
- **Q16:** before an upgrade, copy objects while the old version serves, then only catch up
  after the stop.
- **Q17 (changed):** a restore offers both: leave objects newer than the backup (the default)
  or delete them. It first lists how many there are, by bucket and kind. The `check` mode
  reports that count too.
- **Q18 (changed):** a `cargo xtask rollback --context <ctx>` command as well (Rollback
  command).
- **Q19:** images are built on the admin's machine for the nodes' architecture; a cluster with
  mixed architectures is refused.
- **Q20:** pushes go through `kubectl port-forward`. On macOS, podman reaches it through
  `host.containers.internal`.
- **Q21:** the upgrade applies the new release's backup resources and re-runs Garage's
  bootstrap before stopping anything.
- **Q22:** wrong-cluster guards:
  - `--context` is required;
  - `kind-*` is refused;
  - the overlay's registry IP must match the cluster's;
  - the admin types the context name to confirm, or passes `--yes <ctx>`.
- **Q23:** site values stay edited in place in `deploy/overlays/prod/`, and the clean-tree check
  ignores that folder.
- **Q24:** `backup` and `restore` take `--context` too.
- **Q25:** two PRs: backups (`feat/backups`), then the upgrade, rollback and production
  commands (`feat/prod-commands`).

## What a backup brings back

| Data | Where | Backed up |
| --- | --- | --- |
| Platform state: users, courses, members, assignments, submission records, **grades**, sessions | Postgres `pedagog` | yes: a dump |
| Assignment uploads, **submission files**, results files, build logs, ingredients | Garage `pedagog` | yes: object copies |
| **Workspace copies** (files and manifests) | Garage `pedagog-workspaces` | yes: object copies |
| GlitchTip's events (90 days) | Postgres `glitchtip` | no: diagnostic, and it would multiply copies of error context |
| Built images (OS, assignment, session, release) | the cluster registry | no: rebuildable from recipes, uploads and git |
| Secrets | the cluster's datastore, from `.env` | no: `.env` recreates them, so SETUP says to keep `.env` and the kubeconfig safe |

- **Not covered by anything here:** losing the cluster, or Garage's disk. Object copies share
  the live objects' data blocks (Storage), and everything is on the same machines. That is
  #243.
- **A restore undoes access changes too:** a member dropped or a role removed after the backup
  comes back. The restore steps say to redo those changes.
- **Images deleted after the backup:** the nightly registry cleanup may have removed an image
  that a restored build still names. Step 2 checks that such a build rebuilds, as it does after
  the cleanup.

## Design

### The backup Job: one CronJob, also the template for upgrades

- **`deploy/base/backup/`** (new, in `pedagog-data`, every resource labelled
  `app.kubernetes.io/part-of: pedagog-backup`):
  - **CronJob `postgres-backup`:**
    - every night at 04:00 `America/New_York` (`timeZone`; k3s is 1.31);
    - `concurrencyPolicy: Forbid`, `backoffLimit: 1`, `activeDeadlineSeconds: 7200`;
    - the last 3 successful and 3 failed Jobs are kept;
    - suspended on kind (a patch in the kind overlay).
  - **Every backup is a Job from it:** an upgrade runs
    `kubectl create job --from=cronjob/postgres-backup upgrade-<time>`.
  - **The reason comes from the Job's name,** read through the downward API's `job-name`
    label: `upgrade-*` → `upgrade`, `postgres-backup-*` → `nightly`, anything else →
    `manual`.
- **The pod:**
  1. initContainer `dump` (`postgres:16-alpine`, the server's own image):
     - `pg_dump -Fc` (gzip, level 6) into an `emptyDir`;
     - `pg_restore --list` to check the archive;
     - a sidecar `.txt` with `migration=`, `taken=`, `reason=` and every table's exact row
       count.
  2. container `copy`
     (`rclone/rclone:1.76.1@sha256:62dae32d3bf7a5d665b6bdb184ae8a154f94a4ef3481de0172d9f25768166134`,
     the multi-arch index; Alpine with `sh`, `gzip`, `sort` and `comm`):
     - uploads the dump and its `.txt` with `rclone copyto`;
     - **then** copies the objects (Object copies);
     - then applies retention.
     - The Job succeeds only if all three steps do. A dump already uploaded stays even if the
       object copy fails.
  - rclone is configured from environment variables (`RCLONE_CONFIG_GARAGE_*`, the key from
    its Secret), so there is no config file.
- **One name pairs the two halves:** each backup is `<reason>/<time>`, for example
  `upgrade/2026-12-22T031500Z`. It has `….dump`, `….txt` and `objects/index/<time>.txt.gz`.
- **Scripts** (`backup.sh`, `restore.sh`) live in a ConfigMap, as Garage's `bootstrap.sh`
  does. They are short now, because rclone does the listing, comparing and moving.
- **Keys (Q15):**
  - `garage-backups-key` has read and write on `pedagog-backups` and **read only** on
    `pedagog` and `pedagog-workspaces`.
  - `garage-restore-key` has read on `pedagog-backups` and write on the two app buckets, and
    only restore pods mount it.
  - Both exist only in `pedagog-data`. The bootstrap's `grant` gains a read-only form.
  - Garage's NetworkPolicy lets pods labelled `app: postgres-backup` reach port 3900.
- **Checked on Garage v2.4.1 with rclone 1.76.1** (2026-12-22, throwaway containers):
  - `rclone sync` between two buckets, with a key that only **reads** the source, logs
    "Copied (server-side copy)". The block count stays the same: 49 blocks before and after,
    with references 54 → 146.
  - A second run with `--checksum` copies nothing.
  - An object deleted from the source is "Moved into backup dir" (`objects/gone/<time>/`),
    still server-side.
  - 1,000 small objects copy in 0.63 s with `--transfers 16 --checkers 16`, including the
    container's start. A run with nothing to do takes 0.17 s.

### Object copies

- **What:** every object in `pedagog` and `pedagog-workspaces`, with no prefixes left out.
  Copies cost almost no space (Storage).
- **A run, per bucket:**
  ```sh
  rclone sync garage:$B garage:pedagog-backups/objects/live/$B \
    --checksum --backup-dir garage:pedagog-backups/objects/gone/$TIME/$B \
    --transfers 16 --checkers 16 --s3-no-check-bucket
  rclone lsf -R --files-only --format pth --hash MD5 garage:$B | gzip > index   # → objects/index/$TIME.txt.gz
  ```
  - `objects/live/<bucket>/<key>`: the latest copy of each live object.
  - `objects/gone/<time>/<bucket>/<key>`: what that run found deleted or overwritten. rclone
    moves it there before replacing or dropping the live copy.
  - `objects/index/<time>.txt.gz`: the live buckets as that run saw them (bucket, key, size,
    MD5). This is what "the objects of backup `<time>`" means.
- **Comparing:** `--checksum` compares MD5s, which are ETags for single-part objects. Objects
  our app uploads in several parts have no MD5, so rclone falls back to size. Our keys are
  content or id addressed (an overwrite with the same size and new content would need the same
  key). The spike confirms that for every key kind.
- **Retention follows the backups:** `objects/gone/<time>/` is deleted (`rclone purge`) once
  **every kept backup was taken after `<time>`**. At that point no kept index lists its objects.
  - So every kept backup (14 nightly, 10 upgrade, 5 manual) can always be restored in full,
    and a deleted object stays recoverable as long as any kept backup could need it.
  - For data minimization, this window is also how long deleted student data outlives the
    app's delete.
- **Consistent with the dump:**
  - **Nightly, while serving:** the dump comes first, then the objects. Every object a row
    names is written to Garage before the row is committed, so everything the dump names was in
    Garage when the copy ran.
  - **The gap:** an object written before the dump and deleted before the copy, seconds later.
    Nothing deletes objects that soon today. The spike confirms the write order and the deletes
    for every key kind.
  - **Before an upgrade:** `api` and `jobs` are stopped, so the dump and the index describe the
    same moment. The exception is a grading pod still uploading its `results.yaml`, which
    becomes an orphan with no row. That is harmless.
- **Before an upgrade, without adding downtime (Q16):** the upgrade command runs an objects-only
  pass while the old version still serves. The backup Job's pass after the stop then only
  catches up the last few objects.
- **Time:** about 0.5 ms per copy on an M5 (measured, in parallel), so about 3 ms on a Pi 5
  (×5.5). The **first run** over 100,000 objects takes about 5 minutes, and a night takes
  seconds. Both are estimates until the burn-in (#166).

### Storage

- **A copy costs metadata, not data.** Measured on Garage v2.4.1: copies, whether by
  `CopyObject` or rclone's server-side copy, reference the same blocks. Deleting the source
  keeps the blocks for the copy. #244 records this; it corrects the expectation that copies
  double object storage.
- **What it does cost:**
  - one more object entry per object in Garage's metadata;
  - gzipped indexes, about 30–40 bytes per object per kept backup;
  - the data of deleted or overwritten objects, until no kept backup needs it.
  - With the dumps (about 1 GB of a heavy semester at 14 + 10 + 5 kept), that fits today's
    10 Gi. Sizing it properly is #244.
- **The flip side:** a copy shares its blocks with the live object. A corrupted block or a lost
  disk takes both, which is #243's job.

### Retention, applied by the backup Job

- **Only after a new backup has fully succeeded:** the newest 14 `nightly/`, 10 `upgrade/` and
  5 `manual/` dumps (with their `.txt` and index) are kept. Then the `objects/gone/` folders no
  kept backup needs are purged.
- **Counts are settings** in the ConfigMap.

### Restore

1. **Stop `api` and `jobs`** (the `restore` command does this).
2. **Safety backup (Q28):** a `manual` backup of the current state (database and objects) is
   taken first. If the restore turns out wrong, it can itself be undone.
3. **Choose:** the ConfigMap `postgres-restore` names the backup, the mode, and what to restore.
   - `backup`: a name, or `latest-upgrade` / `latest-nightly`.
   - `mode`: `swap` or `check`.
   - `what`: `all`, `database`, or `objects[:<bucket>/<prefix>]`.
   - `newer`: `keep` (default) or `delete` (Q17).
4. **Run** `kubectl create job --from=cronjob/postgres-restore restore-<time>`. The CronJob is
   always suspended and serves only as a template.
   - **Database:**
     - load into a fresh `pedagog_restore` with `pg_restore --exit-on-error`;
     - check that `migration=` and every table's row count match the `.txt`;
     - in `swap` mode, rename `pedagog` to `pedagog_replaced_<time>` and `pedagog_restore` to
       `pedagog`. Postgres refuses while anything is connected.
   - **Objects:** compare the backup's index with a fresh listing of the live buckets.
     - **Missing or changed** entries are copied back server-side with `rclone copy
       --files-from`, using `garage-restore-key`. Each comes from the earliest
       `objects/gone/<t>/` after the backup's time that holds it, or else from
       `objects/live/`.
     - **Newer than the backup** (live, but not in the index): first reported as a count per
       bucket and kind, for example
       `pedagog: 12 submissions/, 3 logs/; pedagog-workspaces: 840 files/`.
       - `keep` leaves them; the restored database doesn't name them.
       - `delete` removes them with `rclone delete --files-from`. The safety backup still holds
         them.
       - The commands show the count and ask which one to use before running (Q17).
5. **Verify**, before the swap and again after the objects are back:
   - every index entry is live with its size and hash, checked with one listing per bucket,
     not one request per object;
   - every key the restored database names is live. A query lists them: uploads, submissions,
     workspace manifests and files, build logs, results files, ingredients.
   - Any mismatch fails the Job, and nothing has been swapped.
6. **Start both** on the release whose migrations match `migration=`.
7. **Redo access changes** made after the backup. Drop `pedagog_replaced_<time>` once
   satisfied.

- **`check` mode:**
  - restores the database into `pedagog_restore_check` and drops it;
  - confirms every index entry exists in `objects/live/` or `objects/gone/`;
  - reports the count of newer objects;
  - copies, deletes and stops nothing, so it serves as the term drill.
- **Objects only** (a bad delete, with the database fine): `what=objects:<prefix>` restores only
  that prefix. Nothing needs to stop.

### Verification and alerting

- **`cargo xtask kind-restore-check`** (nightly e2e workflow, after `cargo xtask e2e`):
  1. create course A and upload an assignment;
  2. back up;
  3. create course B with an upload, and delete one of A's objects from Garage directly;
  4. restore `all` with `newer=keep`, then check that:
     - A and its object are back, and B's rows are gone;
     - B's object is still there, and the newer-objects count was 1;
     - migration, row counts and every referenced key match;
     - a logged-in request works;
  5. restore again with `newer=delete`, then check that B's object is gone and is in the
     safety backup;
  6. a `check` restore while serving;
  7. retention: 6 manual backups leave 5, and `gone/` folders are pruned to match.
- **Alert (Q8):** `jobs`' hourly checks read the CronJob's `status.lastSuccessfulTime` (RBAC:
  `get` on `cronjobs` in `pedagog-data`). They warn in GlitchTip when it is over 26 h old and
  raise an error over 50 h. `jobs` never holds a backups key.

### Production commands: `upgrade`, `rollback`, `backup`, `restore`

- **Shared by all four:**
  - **Credentials:** `kubectl --context <ctx>` with the admin's own kubeconfig. xtask never
    reads, copies or stores credentials. Backups never leave the cluster.
  - **Guards (Q22):**
    - `--context` is required, and `kind-*` contexts are refused (`kind-upgrade` and the others
      are the kind forms);
    - the overlay's registry IP must equal the cluster's registry LoadBalancer IP;
    - no `REPLACE-WITH-…` placeholders may remain;
    - the command prints the cluster's server URL and what will change, and the admin types the
      context name, or passes `--yes <ctx>`.
  - **`--dry-run`:** runs the guards and prints everything, but changes and builds nothing.
  - **The cluster context** is passed through the shared helpers. The e2e crate's `kubectl`
    takes it instead of the fixed `kind-pedagog`.
- **Release history (Q26):** a ConfigMap `pedagog-releases` in `pedagog-system`. `upgrade` and
  `rollback` append one entry each: from, to, time, the pre-upgrade backup's name, and the
  migrations before and after. `rollback` reads it to know where to go back to.

#### `cargo xtask upgrade --context <ctx>`

| Step | `kind-upgrade` | `upgrade --context` |
| --- | --- | --- |
| Preflight | the kind context exists | guards; tree clean outside `deploy/overlays/prod/` (Q23); the tag is `git rev-parse --short=12 HEAD` |
| Images | build, then `kind load` after the stop | build for the nodes' arch (one arch, Q19), push through a port-forward (Q20), **before** the stop |
| Backup machinery | `kind-deploy` already applied it | apply the release's `part-of: pedagog-backup` resources and re-run Garage's bootstrap (Q21) |
| Objects pre-pass | yes | yes (Q16) |
| Stop both, back up, wait, check | shared | shared |
| Apply | `kind-deploy` | render `deploy/overlays/prod` with the tag, then `kubectl apply -f -` |
| Start, wait for ready | shared | shared; record in `pedagog-releases`; print the rollback command |
| Failed backup | start both on the old images and stop with an error | same: nothing was applied |

- **Dry run** prints the release change, the new migration files, the images, and `kubectl
  diff` of the rendered overlay.

#### `cargo xtask rollback --context <ctx> [--to <tag>]`

- **Where to:** by default, the `from` of the latest `pedagog-releases` entry. `--to <tag>`
  picks an earlier entry, as long as its pre-upgrade backup is still kept (the newest 10
  upgrade backups are).
- **Always restores that upgrade's pre-upgrade backup.** It never uses `migrate-down`.
  - The older release can't run on the newer schema: sqlx refuses migrations it doesn't know
    (`VersionMissing`).
  - The pre-upgrade dump is exactly the schema and data the older release last ran on.
  - **What's lost:** everything written since that backup. The dry run says how long ago that
    was, the rows that differ per table, and the count of newer objects. It is still in
    `pedagog_replaced_<time>` and in the safety backup, for salvage by hand.
  - `migrate-down`, which keeps writes except in dropped columns, stays a documented manual
    path for exceptional cases.
- **Objects:** the backup's objects are put back, and newer objects are kept or deleted as in
  Q17. The command shows the count per bucket and kind and asks; `--newer keep|delete` answers
  ahead.
- **Steps:**
  1. Guards.
  2. The target's images must exist in the registry, checked through the port-forward.
  3. The backup's `migration=` must equal the target release's last migration (from git at
     that commit).
  4. **Manifests (Q27):** render the target commit's prod overlay. A `git worktree` at the
     release's commit gets the current site values applied as a patch: `git diff` of
     `deploy/overlays/prod/` against `HEAD`, applied there. It refuses if that patch doesn't
     apply.
  5. Stop both.
  6. Safety backup (Q28).
  7. Restore `all`, in `swap` mode, with the chosen `newer`.
  8. Apply the rendered manifests and start both.
  9. Record the rollback in `pedagog-releases`.
- **Failures:**
  - **Before the swap:** nothing changed, so both start again on the current release.
  - **After the swap but before the apply:** the database is at the older schema, and both stay
    stopped. Starting the newer release would migrate it up again (the same as upgrading
    again), so the command prints exactly that and the manual steps.
- **On kind:** `cargo xtask kind-rollback-check` in the nightly e2e (Q29):
  1. build the previous commit's images in a worktree, tagged by commit (kind also tags by
     commit, besides `dev`);
  2. deploy that commit, then upgrade to this checkout;
  3. write a course, then roll back;
  4. assert the course is gone, the older release is ready, and the backup and history entries
     are right.

#### `backup` and `restore --context`

- **`cargo xtask backup --context <ctx>`:** a `manual` backup.
- **`cargo xtask restore --context <ctx> <backup> [--check] [--what …] [--newer keep|delete]`:**
  stops both (except `--check` and objects-only restores), shows the newer-objects count, runs
  the restore Job, and starts both.
- **Kind forms:** `kind-backup` and `kind-restore` are the same commands with the kind context.
- **SETUP:** Upgrading, Rolling back and Restoring use the commands, with the `kubectl` steps
  kept below each as what the command does.

### Access and encryption

- **What a backup holds:** names, emails, memberships, submissions and their files, workspace
  copies, results, and grades. These are education records under FERPA, so backups get the
  same protection as the live data.
- **What that implies.** This is not a legal determination; verify with UF's offices:
  - **Who can read:** only `pedagog-data` holds the backup and restore keys, and no app role
    reaches them. Anyone with cluster-admin `kubectl` can read backups, as they can read the
    live database. SETUP says to guard the kubeconfig.
  - **Encryption:** in-cluster backups sit on the same disks as the live data, so they add no
    new exposure (Q5). Anything leaving the cluster is #243's question.
  - **Retention as minimization:** deleted data lives on in backups for the retention window,
    and in safety backups until those rotate out.
  - **No access log** for reads of backups or live data. Risks lists it.

### Size and time on a Raspberry Pi

- **Database:** a synthetic heavy semester (300 students, 60,000 grading runs) is a 173 MB
  database.

  | | M5 | Pi 5 (×5.5) |
  | --- | --- | --- |
  | `pg_dump -Fc` (gzip 6) → 38 MB | 4.3 s | ~25 s |
  | `pg_dump --compress=zstd:3` → 43 MB | 3.8 s | ~21 s |
  | `pg_restore`, one job | 6.4 s | ~35 s |
  | `pg_restore -j 4` | 12.0 s | — |

  kind's database today is 9.5 MB, which dumps to 98 KB.
- **Objects:** about 3 ms per server-side copy on a Pi 5: seconds a night, and about 5 minutes
  the first time for 100,000 objects.
- **Downtime added:**
  - an upgrade: the dump (about 25–60 s) plus the object catch-up (seconds);
  - a rollback: the safety backup, the restore (about 35–90 s), plus object copies back.
- **Measured on a Pi** during the burn-in (#166).

### Dev loop

- `kind-upgrade` gains the objects pre-pass and the backup Job: seconds on kind's data.
- `cargo xtask e2e` is unchanged. The restore and rollback checks are their own commands and
  nightly CI steps. The rollback check builds a second set of images, so it is the slow one,
  about 10 more minutes of CI.
- **New image:** rclone, pinned by digest (approved, Q14). No new crates.

## Alternatives considered

- **Physical backups with WAL archiving, CloudNativePG, pgBackRest, WAL-G:** they lose minutes
  instead of up to a day. They are version-bound or bring new dependencies. Not now (Q2).
- **Longhorn snapshots and backups:** whole-volume and platform-enforced, but they need an
  external target, don't exist on kind, and restore whole volumes only. A candidate for #243.
- **Object copies in `sh` with `curl`:** no new image, and measured at about 10 ms per copy
  (sequential), but our own listing, diffing and moving. Replaced by rclone (Q14).
- **A Rust subcommand in our image:** `object_store` can't copy across buckets.
- **Garage bucket versioning or object lock:** Garage has neither.
- **Copying objects by download and upload:** it doubles storage and moves every byte.
- **Garage lifecycle rules for retention:** they keep deleting while backups fail, and need
  `owner` on the bucket.
- **A dedicated PVC or node disk for dumps:** a fixed size, or no replication; rejected.
- **Dumping before stopping `api` and `jobs`:** it misses writes made before the stop.
- **Rollback by `migrate-down`:** keeps writes since the upgrade, except in dropped columns. But
  it is lossy in ways that are hard to predict and depends on every down being right. The
  command restores the dump instead (Q18), and `migrate-down` stays manual.

## Risks and related issues

- **No protection against losing the cluster or Garage's disk** until #243.
- **Garage capacity and no Garage disk alert:** #244.
- **Multipart objects compare by size only** (Object copies). The spike checks every key kind.
- **A rollback loses writes since the upgrade.** The dry run says how much, and the safety
  backup keeps them.
- **Disks aren't encrypted, and nothing logs reads:** both are cluster-wide questions.
- **Rendering an old release with today's site values** can fail if the overlay's layout
  changed between releases. The command refuses, and the manual steps remain.

## Rollback

- **Revert the PR(s):**
  - the CronJobs, the ConfigMap, the NetworkPolicy rule and the commands go with it;
  - `kind-upgrade` goes back to stop → apply → start;
  - SETUP goes back to the hand dump.
- **What stays:**
  - `pedagog-backups` and its keys stay in Garage until deleted by hand (SETUP says how, with
    the admin API). Delete them deliberately, since they hold student data.
  - `pedagog-releases` is a plain ConfigMap, safe to delete.
- **Nothing in the database changes:** no migration, no new role.

## Steps

**Agent hours** (agents write the code and tests).

| # | PR | What | Hours |
| --- | --- | --- | --- |
| 1 | — | This plan | done |
| 2 | `feat/backups` | Spike on kind: the dump and `rclone sync --backup-dir` by hand (multipart objects and `--checksum`, every key kind's write order and deletes), restore from `live/` and `gone/`, the newer-objects count, the referenced-keys query; a build whose image was deleted rebuilds | 2 |
| 3 | `feat/backups` | Manifests: `deploy/base/backup/` (ConfigMap, both CronJobs, rclone by digest), Garage's backups bucket and both keys in the bootstrap (read-only grants), NetworkPolicy, kind overlay (dev keys, `suspend`); an xtask unit test that kind suspends the schedule and the base doesn't | 3.5 |
| 4 | `feat/backups` | `backup.sh` (dump, sync, index, retention of dumps and `gone/`) and `restore.sh` (database swap and check, objects back, newer objects counted, kept or deleted, the safety backup) | 3.5 |
| 5 | `feat/backups` | xtask: the context through the shared helpers; `backup`/`restore` with `--context`, `kind-backup`/`kind-restore`; the backup step and objects pre-pass in `kind-upgrade` with abort onto the old images; unit tests for the pure helpers | 4 |
| 6 | `feat/backups` | `kind-restore-check` (database, objects, keep and delete), and its step in `.github/workflows/e2e.yml` | 3.5 |
| 7 | `feat/backups` | `jobs`: backup staleness in the hourly checks, RBAC, tests of the thresholds | 2 |
| 8 | `feat/backups` | Measure on kind with the synthetic semester; ARCHITECTURE (Backups beside Upgrades) and SETUP (keys, restore, the term drill, `.env` and kubeconfig safekeeping, removing backups) | 2.5 |
| 9 | `feat/backups` | `cargo xtask review` on kind, fixes | 1.5 |
| 10 | `feat/prod-commands` | Guards, the confirmation, `--dry-run`; clean-tree and placeholder checks; `pedagog-releases`; tests | 3 |
| 11 | `feat/prod-commands` | `upgrade`: build for the nodes' arch, push through the port-forward (from podman's VM on macOS), apply the backup resources first, render with the tag and apply; tests of rendering and tag handling | 3.5 |
| 12 | `feat/prod-commands` | `rollback`: history, target checks (images, migration), rendering the old commit with the site patch in a worktree, restore and apply, failure handling, dry run with what's lost; tests | 5 |
| 13 | `feat/prod-commands` | `kind-rollback-check` (previous commit's images by commit tag) and its CI step | 3 |
| 14 | `feat/prod-commands` | SETUP's Upgrading, Rolling back and Restoring around the commands; a dry run against kind; full runs are part of #166's burn-in | 1.5 |

- **`feat/backups` (steps 2–9): about 22.5 agent hours.** The same total as before:
  - rclone takes out about 2 hours of our own copy logic;
  - the newer-objects options, the safety backup, and `--context` for `backup`/`restore` (moved
    here from the second PR) put about 2 back.
- **`feat/prod-commands` (steps 10–14): about 16 agent hours,** against 9 before. The rollback
  command and its kind check add 8; the shared context moved to the first PR saves 1.
- **About 38.5 agent hours in all,** against 31.5 before.

## Open questions

26. **Release history in a ConfigMap `pedagog-releases`** in `pedagog-system`, written by
    `upgrade` and `rollback` (from, to, time, backup, migrations). Alternatives:
    - annotations on the api Deployment: lost on re-apply, and holds one step only;
    - a file on the admin's machine: lost with the machine, or with another admin.
    Yes?
27. **Rollback renders the old release's overlay from git,** at its commit, with today's site
    values applied as a patch (`git diff` of `deploy/overlays/prod/`), and refuses if the patch
    doesn't apply. Alternatives:
    - the upgrade stores the exact manifests it applied in the cluster: exact, but cert-manager's
      and Traefik's CRDs push a ConfigMap past 1 MiB, so it needs splitting or a Garage object;
    - keep them on the admin's machine: lost with it.
    Yes?
28. **Every restore and rollback first takes a `manual` safety backup** of the current state
    (database and objects), so the restore can itself be undone and deleted newer objects stay
    recoverable. It costs a dump (about 25–60 s on a Pi) and seconds of copies. Alternative:
    rely on `pedagog_replaced_<time>` alone, which keeps the database but not objects deleted
    with `newer=delete`. Yes?
29. **`kind-rollback-check` in the nightly e2e** builds the previous commit's images (about 10
    more minutes of CI), so the rollback path is exercised every night. Alternative: unit tests
    and a dry run only, with the first real rollback at the burn-in (#166). Yes?

- **New dependencies:** rclone (approved, Q14). Nothing else.
- **Reminder:** the FERPA and UF notes are a summary, not legal advice. Verify with UF's
  information security office and the Registrar.
