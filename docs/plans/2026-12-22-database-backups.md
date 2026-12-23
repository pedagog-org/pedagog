# Automatic backups before an upgrade, and nightly (#193)

- **Status:** draft for review. Q1–Q13 were decided on 2026-12-22 (Decisions). New questions
  start at Q14. Nothing here is implemented yet.
- **Follows:** #187 / #190 (`docs/plans/2026-12-20-upgrade-procedure.md`): upgrades stop
  `api` and `jobs`, apply the new version, and start both. SETUP's step 3 has an admin take a
  `pg_dump` by hand, onto their own machine.
- **Related:**
  - #241: Postgres and the registry move to `strategy: Recreate` (was Q10);
  - #243: off-site backups (was Q1);
  - #244: Garage's volume and disk alert (was Q11);
  - #169: pushes go through a port-forward;
  - #166: the production cluster and its burn-in.
- **Recommended answers** to Q14 and later are written into the design. Each is marked with
  its number, e.g. (Q14).

## Rationale

- **An upgrade can lose data:** a migration with a bug, a rollback whose `.down.sql` drops
  columns or tables, or a new release that deletes objects by mistake. Today the only copy is
  a hand-made dump on the admin's machine, and only if they remember. That also puts student
  data on a laptop.
- **No other backups exist.** Grades, memberships and submission records live only in
  Postgres. Submission files, uploads and workspace copies live only in Garage. Longhorn's
  three replicas protect against a disk or node failing. They don't protect against a bad
  migration, a mistaken delete, or a bug.
- **Upgrades should be one command in production too** (Q12): the same steps as
  `kind-upgrade`, so nothing is skipped or done out of order.
- **Wanted before the beta.**

## Decisions (2026-12-22)

- **Q1:** backups live in the cluster, in a new Garage bucket `pedagog-backups`. Off-site is
  #243, which starts with UF-approved storage and encryption.
- **Q2:** nightly backups at 04:00 `America/New_York`, on in production and suspended on kind.
  No WAL archiving or point-in-time recovery.
- **Q3:** retention by count, applied only after a new backup succeeds: the newest 14 nightly,
  10 upgrade and 5 manual.
- **Q4 (changed):** the database **and Garage's objects** (every object in `pedagog` and
  `pedagog-workspaces`). Objects are copied each night into `pedagog-backups` with Garage's
  own S3 `CopyObject`, only new or changed ones. This undoes bugs, bad deletes and bad
  upgrades, but not a lost disk. Registry images and Secrets stay documented as not covered.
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
- **Q12 (changed):** production upgrades get a `cargo xtask` command (Production upgrade
  command). SETUP keeps the `kubectl` steps as the explanation and the fallback.
- **Q13:** no Pi measurement now; measure during the cluster burn-in (#166).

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
  the live objects' data blocks (Object copies), and everything is on the same machines. That
  is #243.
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
- **The pod uses two images we already run, nothing new:**
  1. initContainer `dump` (`postgres:16-alpine`, the server's own image):
     - `pg_dump -Fc` (gzip, level 6) into an `emptyDir`;
     - `pg_restore --list` to check the archive;
     - a sidecar `.txt` with `migration=`, `taken=`, `reason=` and every table's exact row
       count.
  2. container `copy` (`curlimages/curl:8.11.1`, as Garage's bootstrap uses):
     - uploads the dump and its `.txt` with `curl --aws-sigv4`;
     - **then** copies the objects (Object copies);
     - then applies retention.
     - The Job succeeds only if all three steps do. A dump already uploaded stays even if the
       object copy fails.
- **One name pairs the two halves:** each backup is `<reason>/<time>`, for example
  `upgrade/2026-12-22T031500Z`. It has `….dump`, `….txt` and `objects/index/<time>.txt.gz`.
- **Scripts** (`backup.sh`, `restore.sh`) live in a ConfigMap, as Garage's `bootstrap.sh`
  does, in POSIX `sh` run by busybox (Q14).
- **Keys (Q15):**
  - `garage-backups-key` has read and write on `pedagog-backups` and **read only** on
    `pedagog` and `pedagog-workspaces`, so a bug in the backup script can't change live data.
  - `garage-restore-key` has read on `pedagog-backups` and write on the two app buckets, and
    only restore pods mount it.
  - Both exist only in `pedagog-data`. The bootstrap's `grant` gains a read-only form.
  - Garage's NetworkPolicy lets pods labelled `app: postgres-backup` reach port 3900.
- **Checked on Garage v2.4.1** (2026-12-22, a throwaway container and kind):
  - `curl` SigV4 `PUT`, `GET`, `ListObjectsV2` and `DELETE` work;
  - a `CopyObject` across buckets keeps the ETag and survives deleting the source.

### Object copies

- **What:** every object in `pedagog` and `pedagog-workspaces`, with no prefixes left out.
  Copies cost almost no space (Storage), so leaving out ingredients or logs wouldn't save
  anything.
- **Layout in `pedagog-backups`:**
  - `objects/live/<bucket>/<key>`: the latest copy of each live object.
  - `objects/gone/<time>/<bucket>/<key>`: an object that was deleted or overwritten in its
    live bucket, moved here by the run at `<time>`.
  - `objects/index/<time>.txt.gz`: the live buckets as that run listed them (bucket, key,
    ETag, size). This is what "the objects of backup `<time>`" means, and what a restore puts
    back.
- **A run:**
  1. Lists both live buckets and `objects/live/`, 1,000 keys per request, sorted.
  2. **New key:** `CopyObject` into `objects/live/`.
  3. **ETag changed** (overwritten): the old copy moves to `objects/gone/<time>/`, then the
     new one is copied.
  4. **Gone from the live bucket:** its copy moves to `objects/gone/<time>/`. A "move" is a
     `CopyObject` and a `DELETE`, both metadata only.
  5. Writes the index.
- **Retention follows the backups:** `objects/gone/<time>/` is deleted once **every kept
  backup was taken after `<time>`**. At that point no kept index lists its objects.
  - So every kept backup (14 nightly, 10 upgrade, 5 manual) can always be restored in full,
    and a deleted object stays recoverable as long as any kept backup could need it.
  - Index files go with their backups.
  - For data minimization, this window is also how long deleted student data outlives the
    app's delete.
- **Consistent with the dump:**
  - **Nightly, while serving:** the dump comes first, then the objects. Every object a row
    names is written to Garage before the row is committed: uploads and submissions are stored
    and then recorded, and a workspace copy is recorded only once Garage has all its files.
    So everything the dump names was already in Garage when the copy ran.
  - **The gap:** an object written before the dump and deleted again before the copy, minutes
    later. Today nothing deletes objects that soon (deletes are build logs at 180 days and
    unused ingredients). Step 2 confirms there are no others.
  - **Before an upgrade:** `api` and `jobs` are stopped, so the dump and the index describe the
    same moment. The exception is a grading pod still uploading its `results.yaml`, which
    becomes an orphan without a row. That is harmless.
  - **Objects newer than a restored backup** (not in its index) are left in place. Their keys
    are content or id addressed, and the restored database doesn't name them (Q17).
- **Before an upgrade, without adding downtime (Q16):**
  - The upgrade command runs an object-only pass **while the old version still serves**. That
    copies the day's new objects, minutes on a Pi.
  - It then stops both, and the backup Job's own pass only catches up the last few seconds.
  - The upgrade's downtime grows by the dump plus a short catch-up, not by the day's objects.
- **Time:** about 10 ms per copy on an M5 including `curl`'s start (300 copies in 3.0 s), so
  about 55 ms on a Pi 5 (×5.5).
  - A night with 3,000 new objects takes about 3 minutes.
  - The **first run** copies everything: 100,000 workspace files would take about 1.5 hours, so
    it is started by hand outside the night window when this is first deployed.
  - Listing 1,000 keys takes milliseconds.

### Storage

- **A copy costs metadata, not data.** Measured on Garage v2.4.1: a 50 MB object is 48 blocks.
  After a `CopyObject` into another bucket there are still 48 blocks, with 96 references.
  Deleting the source keeps the blocks for the copy. This corrects the earlier expectation that
  copies roughly double object storage; #244 has the correction.
- **What it does cost:**
  - one more object entry per object in Garage's metadata;
  - gzipped indexes, about 30–40 bytes per object per kept backup;
  - the data of deleted or overwritten objects, until no kept backup needs it.
  - With the dumps (about 1 GB of a heavy semester at 14 + 10 + 5 kept), that fits in today's
    10 Gi, but sizing it properly is #244.
- **The flip side:** a copy shares its blocks with the live object. A corrupted block or a lost
  disk takes both, which is #243's job.

### Retention, applied by the backup Job

- **Only after a new backup has fully succeeded:** the newest 14 `nightly/`, 10 `upgrade/` and
  5 `manual/` dumps (with their `.txt` and index) are kept. Then the `objects/gone/` folders no
  kept backup needs are deleted.
- **Counts are settings** in the ConfigMap.

### Restore

1. **Stop `api` and `jobs`.**
2. **Choose:** a ConfigMap `postgres-restore` with `backup` (a name, or `latest-upgrade` /
   `latest-nightly`), `mode` (`swap` or `check`) and `what` (`all`, `database`, or
   `objects[:<bucket>/<prefix>]`).
3. **Run** `kubectl create job --from=cronjob/postgres-restore restore-<time>`. The CronJob is
   always suspended and serves only as a template.
   - **Database:**
     - load into a fresh `pedagog_restore` with `pg_restore --exit-on-error`;
     - check that `migration=` and every table's row count match the `.txt`;
     - in `swap` mode, rename `pedagog` to `pedagog_replaced_<time>` and `pedagog_restore` to
       `pedagog`. Postgres refuses while anything is connected.
   - **Objects:** for every index entry missing from its live bucket or with a different
     ETag, `CopyObject` it back from `objects/live/` or `objects/gone/`, using
     `garage-restore-key`.
4. **Verify**, before the swap and again after the objects are back:
   - every index entry is live with its ETag, checked with one listing per bucket against the
     index, not one request per object;
   - every key the restored database names is live. A query lists them: uploads, submissions,
     workspace manifests and files, build logs, results files, ingredients.
   - Any mismatch fails the Job.
5. **Start both** on the release whose migrations match `migration=`. The upgrade command
   does this (Q18).
6. **Redo access changes** made after the backup. Drop `pedagog_replaced_<time>` once
   satisfied.

- **`check` mode** restores the database into `pedagog_restore_check` and drops it. For objects
  it confirms every index entry exists in `objects/live/` or `objects/gone/` with its ETag,
  without copying anything back. It needs no stop, so it is the term drill.
- **Objects only** (for example a bad delete, with the database fine): `what=objects:<prefix>`
  copies back only that prefix's index entries. Nothing needs to stop.

### Verification and alerting

- **`cargo xtask kind-restore-check`** (nightly e2e workflow, after `cargo xtask e2e`):
  1. create course A and upload an assignment;
  2. back up;
  3. create course B, then delete one of A's objects from Garage directly;
  4. stop both, restore `all` in `swap` mode, start both;
  5. assert:
     - A and its object are back, and B is gone;
     - migration, row counts and every referenced key match;
     - a logged-in request works;
  6. a `check` restore while serving;
  7. retention: 6 manual backups leave 5, and `gone/` folders are pruned to match.
- **Alert (Q8):** `jobs`' hourly checks read the CronJob's `status.lastSuccessfulTime` (RBAC:
  `get` on `cronjobs` in `pedagog-data`). They warn in GlitchTip when it is over 26 h old and
  raise an error over 50 h. `jobs` never holds a backups key.

### Production upgrade command (Q12)

- **`cargo xtask upgrade --context <kube-context>`**, with `--dry-run` and
  `--yes <kube-context>`. Same steps as `kind-upgrade`, sharing its code. Only the image and
  apply steps differ.

  | Step | `kind-upgrade` | `upgrade --context` |
  | --- | --- | --- |
  | Preflight | the kind context exists | Guards below |
  | Images | build, then `kind load` after the stop | build for the nodes' arch, push through a port-forward (Q19, Q20), **before** the stop |
  | Backup machinery | `kind-deploy` already applied it | apply the new release's `part-of: pedagog-backup` resources and re-run Garage's bootstrap, before the stop (Q21) |
  | Objects pre-pass | yes | yes (Q16) |
  | Note release and migration | yes | yes |
  | Stop both, back up, wait, check | shared | shared |
  | Apply | `kind-deploy` | render `deploy/overlays/prod` with the tag set to the commit, then `kubectl apply -f -` |
  | Start, wait for ready, summary | shared | shared; the summary also prints the rollback command |
  | Failed backup | start both on the old images and stop with an error | same: nothing was applied, so the old Deployments still name the old tag |

- **Credentials:** `kubectl --context <ctx>` with the admin's own kubeconfig (`KUBECONFIG` or
  the default). xtask never reads, copies or stores credentials. The registry has no auth.
  Backups never leave the cluster, unlike today's hand dump.
- **Guards against the wrong cluster (Q22):**
  - `--context` is required; there is no "current context" default.
  - `kind-*` contexts are refused (use `kind-upgrade`).
  - The overlay's registry IP must equal the registry Service's LoadBalancer IP in that
    cluster, so a prod overlay pointed at the wrong cluster fails.
  - Placeholders (`REPLACE-WITH-…`) still in the overlay are refused.
  - It prints the cluster's server URL, the running and the new release, and the migrations
    about to run. The admin then types the context name, or passes `--yes <ctx>` to skip the
    prompt.
- **The checkout:** the tag is `git rev-parse --short=12 HEAD`. The tree must be clean outside
  `deploy/overlays/prod/`, which holds the site's values (Q23), so the images match the commit
  they're named after.
- **`--dry-run`** changes nothing and builds nothing. It runs the guards and prints the release
  change, the new migration files, the images it would push, and `kubectl diff` of the rendered
  overlay.
- **Backup and restore take `--context` too (Q24):** `cargo xtask backup|restore --context …`.
  `kind-backup` and `kind-restore` are those commands with the kind context.
- **SETUP:** "Upgrading" becomes `cargo xtask upgrade --context <ctx> --dry-run`, then without
  `--dry-run`. The `kubectl` steps stay below it as what the command does, for when it can't
  run.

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
  - **Retention as minimization:** deleted data lives on in backups for the retention window
    (Object copies, Retention).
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
- **Objects:** about 55 ms per copy on a Pi 5, so minutes a night and about 1.5 hours the first
  time for 100,000 objects (Object copies).
- **Downtime added to an upgrade:** the dump (about 25–60 s) plus the object catch-up (seconds).
- **Measured on a Pi** during the burn-in (#166).

### Dev loop

- `kind-upgrade` gains the objects pre-pass and the backup Job: seconds on kind's data.
- `cargo xtask e2e` is unchanged. The restore check is its own command and a nightly CI step.
- No new crates or images.

## Alternatives considered

- **Physical backups with WAL archiving, CloudNativePG, pgBackRest, WAL-G:** they lose minutes
  instead of up to a day. They are version-bound or bring new dependencies. Not now (Q2).
- **Longhorn snapshots and backups:** whole-volume and platform-enforced, but they need an
  external target, don't exist on kind, and restore whole volumes only. A candidate for #243.
- **`rclone sync --backup-dir` for the object copies:** the established tool for exactly the
  live/gone layout, also server-side `CopyObject`, but a new image (Q14).
- **A Rust subcommand in our image:** `object_store` can't `CopyObject` across buckets, so it
  would need SigV4 signing of our own or a new crate.
- **Garage bucket versioning or object lock:** Garage has neither.
- **Copying objects by download and upload:** it doubles storage and moves every byte. A
  server-side copy is metadata only.
- **Garage lifecycle rules for retention:** they keep deleting while backups fail, and need
  `owner` on the bucket.
- **A dedicated PVC or node disk for dumps:** a fixed size, or no replication; rejected.
- **Dumping before stopping `api` and `jobs`:** it misses writes made before the stop.
- **Upgrades as documented `kubectl` only:** replaced by Q12.

## Risks and related issues

- **No protection against losing the cluster or Garage's disk** until #243.
- **Garage capacity and no Garage disk alert:** #244.
- **The first object copy is long** on a Pi with many workspace files (about 1.5 h per
  100,000).
- **Shell parsing of S3 listings** (Q14): our keys are hex, ids and course slugs, so XML
  escaping is limited to `&amp;`. The spike checks this against real keys.
- **Disks aren't encrypted, and nothing logs reads:** both are cluster-wide questions.
- **Building on the admin's machine** must match the nodes' architecture (Q19). The candidate
  hardware in #166 includes both arm64 and x86.

## Rollback

- **Revert the PR(s):**
  - the CronJobs, the ConfigMap and the NetworkPolicy rule go with it;
  - `kind-upgrade` goes back to stop → apply → start;
  - SETUP goes back to the hand dump;
  - the `upgrade` command goes away.
- **What stays:** `pedagog-backups` and its keys stay in Garage until deleted by hand (SETUP
  says how, with the admin API). Delete them deliberately, since they hold student data.
- **Nothing in the database changes:** no migration, no new role.

## Steps

**Agent hours** (agents write the code and tests). Two PRs (Q25): backups, then the upgrade
command.

| # | PR | What | Hours |
| --- | --- | --- | --- |
| 1 | — | This plan | done |
| 2 | `feat/backups` | Spike on kind: `backup.sh`/`restore.sh` by hand (dump, listing and pagination with real keys, copy/move/index, retention, restore, the referenced-keys query); confirm the order of object writes and row commits for every key kind, and that a build whose image was deleted rebuilds | 2.5 |
| 3 | `feat/backups` | Manifests: `deploy/base/backup/` (ConfigMap, both CronJobs), Garage's backups bucket and both keys in the bootstrap (read-only grants), NetworkPolicy, kind overlay (dev keys, `suspend`); an xtask unit test that kind suspends the schedule and the base doesn't | 3 |
| 4 | `feat/backups` | Object copies in `backup.sh`: live/gone/index, retention of `gone/`; object restore and its checks in `restore.sh` | 4.5 |
| 5 | `feat/backups` | xtask: `backup`/`restore` with `--context`, `kind-backup`/`kind-restore`, the backup step and objects pre-pass in `kind-upgrade` with abort onto the old images; unit tests for the pure helpers | 3.5 |
| 6 | `feat/backups` | `kind-restore-check` (database and objects), and its step in `.github/workflows/e2e.yml` | 3 |
| 7 | `feat/backups` | `jobs`: backup staleness in the hourly checks, RBAC, tests of the thresholds | 2 |
| 8 | `feat/backups` | Measure on kind with the synthetic semester; ARCHITECTURE (Backups beside Upgrades) and SETUP (keys, restore, the term drill, first object copy, `.env` and kubeconfig safekeeping, removing backups) | 2.5 |
| 9 | `feat/backups` | `cargo xtask review` on kind, fixes | 1.5 |
| 10 | `feat/prod-upgrade` | xtask: one cluster context through the shared helpers (the e2e crate's `kubectl` takes it instead of the fixed `kind-pedagog`); `upgrade` steps shared with `kind-upgrade` | 2 |
| 11 | `feat/prod-upgrade` | Guards, the confirmation, `--dry-run` (diff, migrations, images); clean-tree and placeholder checks; tests | 2.5 |
| 12 | `feat/prod-upgrade` | Images: build for the nodes' arch, push through the port-forward (podman on macOS reaches it from its VM); render the overlay with the tag and apply; apply the backup resources first; tests of rendering and tag handling | 3 |
| 13 | `feat/prod-upgrade` | SETUP's Upgrading and Rolling back around the command; a dry-run against kind; the full run is part of #166's burn-in | 1.5 |

About **31.5 agent hours**: 22.5 for backups (steps 2–9) and 9 for the upgrade command (steps
10–13). Against the previous 15.5:

- object copies, their restore and their checks: +5.5 (step 4, and parts of steps 5 and 6);
- the spike and the docs, which grow with objects: +1.5;
- the upgrade command: +9;
- step 3 is unchanged: the keys add what Recreate (now #241) removed.

## Open questions

14. **Object copies in `sh` with `curl`** (no new image), in the backup pod. Alternative:
    `rclone sync --backup-dir` (a new image that does exactly this) if the spike shows the
    shell is fragile. Yes?
15. **Two keys:** `garage-backups-key` reads the app buckets and writes only `pedagog-backups`;
    a separate `garage-restore-key`, mounted only by restore pods, writes the app buckets.
    Alternative: one key that does both, which is simpler but lets a backup-script bug write
    live data. Yes?
16. **Before an upgrade:** an objects-only pass while the old version still serves, then the
    backup Job's catch-up after the stop, so downtime grows by seconds and not by the day's
    objects. Alternatives:
    - copy everything after the stop: simplest, but minutes of extra downtime on a Pi;
    - dump only before upgrades: objects since last night are unprotected against a buggy
      release.
    Yes?
17. **A restore leaves objects newer than the backup in place** (orphans the restored database
    doesn't name). Alternative: delete them for an exact state, which matters only if an
    unwanted object must go and risks deleting something needed. Yes?
18. **The upgrade command doesn't do rollbacks or restores of a release yet:** rolling back stays
    the documented steps plus `cargo xtask restore --context`. A `cargo xtask rollback` is a
    later ticket. Yes?
19. **Images are built on the admin's machine for the nodes' architecture** (read from the
    nodes' `kubernetes.io/arch`; a cluster with mixed architectures is refused for now).
    Alternatives:
    - multi-arch images: one build per arch, emulated on a Mac, much slower;
    - building in the cluster with Kaniko: no local podman, but slow on a Pi and more
      machinery.
    Yes?
20. **Pushes go through `kubectl port-forward` to the registry Service** (#169's option A,
    verified there). On macOS the push reaches it from podman's VM through
    `host.containers.internal`. Yes?
21. **The upgrade command applies the new release's backup resources and re-runs Garage's
    bootstrap before stopping anything.** The first upgrade onto this release then backs up
    without a hand dump, and the backup always runs the release's own script. Yes?
22. **Wrong-cluster guards:**
    - `--context` is required;
    - `kind-*` is refused;
    - the overlay's registry IP must match the cluster's registry LoadBalancer IP;
    - the admin types the context name to confirm (or passes `--yes <ctx>`).

    Alternative: a marker ConfigMap that the prod overlay puts in the cluster, compared with a
    `--cluster` flag. Yes?
23. **Site values stay edited in place in `deploy/overlays/prod/`** (as SETUP says today), and
    the clean-tree check ignores that folder. Alternative: a git-ignored
    `deploy/overlays/site/` over `prod`, so the tree can be fully clean, at the cost of a
    SETUP change for existing installs (none yet). Yes?
24. **`backup` and `restore` also get `--context`,** with `kind-backup` and `kind-restore` as
    their kind forms, so production restores are a command too. Yes?
25. **Two PRs:** backups (`feat/backups`), then the upgrade command (`feat/prod-upgrade`).
    Alternative: one PR of about 31.5 hours. Yes?

- **New dependencies:** none as recommended. `rclone` only if Q14's spike says so, asked
  about then.
- **Reminder:** the FERPA and UF notes are a summary, not legal advice. Verify with UF's
  information security office and the Registrar.
