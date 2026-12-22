# Automatic database backups (#193)

- **Status:** draft for review. Nothing here is implemented yet.
- **Follows:** #187 / #190 (`docs/plans/2026-12-20-upgrade-procedure.md`): upgrades stop
  `api` and `jobs`, apply the new version, and start both. SETUP's step 3 has an admin take a
  `pg_dump` by hand.
- **Recommended answers** to the open questions (end of this file) are written into the
  design. Each one is marked with its question number, e.g. (Q2).

## Rationale

- **An upgrade can lose data:** a migration with a bug, or a rollback whose `.down.sql`
  drops columns or tables. Today the only copy is a hand-made dump, and only if the admin
  remembers to take it.
- **No other backups exist.** Grades (`grading_runs.results`, JSONB), memberships and
  submission records live only in Postgres, on one Longhorn volume. Longhorn's three
  replicas protect against a disk or node failing. They don't protect against a bad
  migration, a mistaken `DELETE`, or losing the whole cluster.
- **Wanted before the beta.**

## What a database backup brings back, and what it doesn't

| Holds data | Where | Lost if only the database is restored? | In scope? |
| --- | --- | --- | --- |
| Platform state: users, courses, members, assignments, submissions' records, **grades**, sessions, login sessions | Postgres `pedagog` database | — (this is the backup) | **yes** |
| GlitchTip's events (90 days) | Postgres `glitchtip` database | no: an upgrade doesn't touch it | no (Q4) |
| Assignment uploads, **submission files**, build logs, ingredients | Garage `pedagog` bucket | no: an upgrade doesn't change objects | follow-up (Q1, Q4) |
| **Workspace copies** (checkpoints, submits, finals) | Garage `pedagog-workspaces` bucket | no: as above | follow-up (Q1, Q4) |
| Built images (OS, assignment, session, release) | the cluster registry | no; rebuildable from recipes, uploads in Garage and git | no |
| Secrets | the cluster's datastore, created from `.env` (Phase 1) | no | no: `.env` recreates them, so `.env` must be kept somewhere safe (SETUP will say so) |

- **For undoing an upgrade the database is enough:** no migration today moves or rewrites
  Garage objects or images. If one ever does, its plan needs its own backup step.
- **For losing the cluster it isn't enough:** submission files and workspace copies are as
  irreplaceable as grades. That needs Garage copied off the cluster too, which is the
  off-site follow-up (Q1).
- **Drift after restoring an older backup:** objects and images deleted after the dump are
  still gone. That includes build logs over 180 days old and the images the nightly
  registry cleanup removes. A restore taken just before an upgrade has no drift to speak of.
  For a nightly backup restored a day later, step 2 checks what happens to a build whose image
  is gone. The expectation is that it rebuilds, as after the registry cleanup.
- **A restore undoes access changes too:** a member dropped or a role removed after the dump
  comes back. The restore steps say to redo those changes.

## Design

### The backup: a CronJob that is also the template for upgrades

- **`deploy/base/backup/`** (new, in `pedagog-data`):
  - **CronJob `postgres-backup`** (Q2): every night at 04:00 `America/New_York`
    (`timeZone`, GA since Kubernetes 1.27; k3s is 1.31). `concurrencyPolicy: Forbid`,
    `backoffLimit: 1`, `activeDeadlineSeconds: 1800`, and the last 3 successful and 3 failed
    Jobs are kept. On kind it is `suspend: true` (a patch in the kind overlay). Upgrades
    still use it there, as below.
  - **One Job template for every backup:** an upgrade runs
    `kubectl create job --from=cronjob/postgres-backup upgrade-<time>`. This is plain
    `kubectl`, with no script of our own to install.
  - **Pod:** two existing images, nothing new.
    - initContainer `dump` (`postgres:16-alpine`, the server's own image, so `pg_dump`
      matches the server's major version):
      - `pg_dump -Fc` (gzip, level 6) of the `pedagog` database into an `emptyDir`
        (`sizeLimit` 5Gi);
      - `pg_restore --list` on the result, which fails if the archive can't be read;
      - a sidecar file `<name>.txt` holding `migration=<max(version)>`, `taken=<UTC>`,
        `reason=<upgrade|nightly|manual>`, and the exact row count of every table.
    - container `upload` (`curlimages/curl:8.11.1`, already used by Garage's bootstrap): `PUT`s
      both files to Garage with `curl --aws-sigv4`, then applies retention. On kind, a
      `PUT`/`GET`/`ListObjectsV2`/`DELETE` round trip against Garage v2.4.1 with this
      `curl` signing worked (2026-12-22).
  - **Reason, from the Job's name:** the pod reads its `job-name` label through the downward
    API. `upgrade-*` → `upgrade/`, `postgres-backup-*` (the schedule) → `nightly/`, anything
    else → `manual/`.
  - **Object keys** sort by time: `upgrade/2026-12-22T031500Z-m33.dump` and `.txt`.
  - **Credentials:** `postgres-credentials` (the `pedagog` role, as today's hand dump uses)
    and the new `garage-backups-key`. Only this pod and the restore pod mount it.
- **Scripts** (`backup.sh`, `restore.sh`) live in a ConfigMap `postgres-backup`, as Garage's
  `bootstrap.sh` does. Plain POSIX `sh`, run by busybox in both images.

### Where backups are kept (Q1)

- **A third Garage bucket, `pedagog-backups`,** with its own key `garage-backups-key` (read
  and write on that bucket only, no `createBucket`). It follows the pattern of
  `garage-workspaces-key`. The bootstrap Job's `grant` makes both, as for the other two
  buckets.
- **Only `pedagog-data` holds the key.** `api`, `jobs` and session pods can't read
  backups, and the backup pod can't read uploads or workspace copies.
- **Garage's NetworkPolicy** gets one more `from:` rule: pods labelled
  `app: postgres-backup` in `pedagog-data` may use port 3900.
- **Same on kind and in production:** the kind overlay generates a dev-only
  `garage-backups-key`, and SETUP's Phase 1 creates the real one. `kind-deploy` already
  recreates finished setup Jobs (#231), so the bootstrap makes the bucket there. In
  production the upgrade notes for this release say to delete and re-apply
  `garage-bootstrap`.
- **What this survives:** a bad migration, a mistaken delete, or a lost disk or node
  (Longhorn keeps 3 replicas of Garage's volume). **What it doesn't:** losing the cluster
  (fire, theft, or a mistake that destroys the cluster or Garage), because the copies are on
  the same machines. That is the off-site follow-up.

### Retention (Q3)

- **By count, applied by the backup Job, only after a new backup has been uploaded and
  checked:** the newest **14** `nightly/`, the newest **10** `upgrade/` and the newest **5**
  `manual/` are kept. The Job lists the prefix (`ListObjectsV2`), sorts it, and deletes the
  rest as `.dump`/`.txt` pairs. Counts are settings in the ConfigMap.
- **Why not Garage's lifecycle rules (expiry by age):** they keep deleting while backups are
  failing. After two silent weeks, every nightly backup would be gone. They also need
  `owner` permission on the bucket.
- **Footprint:** with the measured sizes below, 14 + 10 dumps of a heavy semester take about
  1 GB, inside Garage's 10 Gi volume. The volume is shared with uploads and workspace copies,
  though, and Garage has no disk alert (Risks; Q11).

### The upgrade step

- **`cargo xtask kind-upgrade`:** build the images (the old version still serves), note the
  migration, stop `api` and `jobs`, then **back up**: create `upgrade-<time>` from the
  CronJob and wait up to 10 minutes for it to complete or fail. After that: load the images,
  `kind-deploy`, start both. It prints the backup's key with the summary.
  - **A failed backup aborts the upgrade (Q9):** both start again on the **old** images. The
    new ones aren't loaded into the node yet, which is already the order today. It prints the
    Job's logs and exits with an error. Nothing has migrated.
  - **Upgrading from a release without the CronJob** (once, on kind): it says so and falls
    back to `kubectl exec deploy/postgres -- pg_dump -Fc` into
    `target/kind/backups/<time>.dump`.
- **Production (SETUP, Upgrading), still documented `kubectl` steps (Q12):**
  - step 3 keeps "note the release and the migration". The hand `pg_dump` moves after the
    stop, and becomes:
    ```sh
    JOB=upgrade-$(date -u +%Y%m%dt%H%M%S)
    kubectl -n pedagog-data create job --from=cronjob/postgres-backup $JOB
    kubectl -n pedagog-data wait --for=condition=complete job/$JOB --timeout=600s
    kubectl -n pedagog-data logs job/$JOB -c upload    # backup: upgrade/…-m33.dump
    ```
  - If the wait fails, **don't apply**: scale both back up on the release that is running.
  - The first upgrade onto this release keeps the hand dump once, because the CronJob arrives
    with it.
- **Added downtime:** the dump runs while both are stopped (the ticket's order), so nothing
  written before the stop is missed. That costs about 30–60 s on a Pi with a heavy
  semester's data (Size and time).

### Restore (Q6)

- **Into a fresh database, then swap.** The current database is never touched until the
  restored one is known to be good:
  1. **Stop `api` and `jobs`** (Upgrading, step 4).
  2. **Choose the backup and the mode:** a ConfigMap `postgres-restore` with `backup`
     (an object key, or `latest-upgrade` / `latest-nightly`) and `mode` (`swap` or `check`).
     `kubectl create configmap … --dry-run=client -o yaml | kubectl apply -f -`.
  3. **Run it:** `kubectl create job --from=cronjob/postgres-restore restore-<time>`. This is
     a second CronJob, always suspended, that is only a template (the same pattern as the
     backup).
     - initContainer `download` (curl): fetches the `.dump` and `.txt`.
     - container `restore` (`postgres:16-alpine`):
       - `createdb pedagog_restore` (fails if it exists);
       - `pg_restore --exit-on-error --no-owner --role=pedagog -d pedagog_restore`;
       - **verify** (below);
       - then, in `swap` mode:
         `ALTER DATABASE pedagog RENAME TO pedagog_replaced_<time>` and
         `ALTER DATABASE pedagog_restore RENAME TO pedagog`.
       - Postgres refuses the rename while anything is connected, so a running `api` or
         `jobs` stops it. The platform enforces this; we don't check for it ourselves.
  4. **Start both** on the release that matches the backup's `migration=` (SETUP shows how
     to find a release's last migration, as Rolling back does). If that is an older release,
     this replaces `migrate-down`. It is lossless back to the dump and loses everything
     written after it.
  5. **Redo access changes** made after the dump, then drop `pedagog_replaced_<time>` once
     satisfied. Until then it takes as much space again on Postgres's volume.
- **`check` mode** restores into `pedagog_restore_check`, verifies, and drops it. It needs no
  stop, so it serves as a drill while the platform runs.
- **Losing the cluster:** SETUP from scratch, `api` and `jobs` scaled to 0 before they first
  start, then the same restore (the empty `pedagog` gets swapped out). This needs the dump
  and Garage's data from off-site, which is the follow-up.
- **`pg_restore -j 4` isn't used:** it was slower on this data (one large table dominates;
  see Size and time). A restore into a fresh database needn't be atomic either: a failed one
  leaves `pedagog_restore` behind, and the Job drops it.

### Verifying a restore

- **Inside the restore Job,** before any swap:
  - `pg_restore` exits 0 under `--exit-on-error`;
  - `max(version)` in `_sqlx_migrations` equals the `.txt`'s `migration=`;
  - every table's exact row count equals the `.txt`'s.
  - Any mismatch fails the Job, and `pedagog` is left as it was.
- **Starting on it:** the services' own checks. sqlx refuses a database whose migrations the
  binary doesn't know (`VersionMissing`), so the wrong release fails to start. Then both must
  turn ready (`rollout status`).
- **Tested end to end on kind, `cargo xtask kind-restore-check` (Q7):**
  1. log in and create course A;
  2. back up (`manual-…`);
  3. create course B;
  4. stop both and restore `swap`;
  5. start both;
  6. assert that A exists, B doesn't, migration and row counts match, and a logged-in request
     works;
  7. run a `check`-mode restore while serving;
  8. retention: 6 backups with `manual` kept at 5 leave 5.
  - Its own command, so `cargo xtask e2e` stays as fast as it is. The nightly e2e workflow
    runs it after `cargo xtask e2e` (about 1–2 minutes).
- **Production drill:** a `check`-mode restore of the newest nightly at the start of each
  term (SETUP, Verification).
- **A failing schedule is visible (Q8):** `jobs`' hourly checks, where the database-size check
  already runs, read the CronJob's `status.lastSuccessfulTime` (RBAC: `get` on `cronjobs` in
  `pedagog-data`). Over 26 h old while not suspended is a warning; over 50 h is an error.
  Both go to GlitchTip, which emails, like the disk alerts. `jobs` never gets the backups key.

### Access and encryption

- **What's in a dump:** student names and emails, memberships, submission records, results
  and feedback, grades, and login session rows. These are education records under FERPA, so
  a dump needs the same protection as the live database.
- **What that implies.** This is not a legal determination; verify against UF's policies and
  offices:
  - **Access limited to those who need it:** the backups key exists only in `pedagog-data`.
    No app role can reach backups. Anyone with cluster-admin `kubectl` can read them, as they
    can read the live database. So the kubeconfig is the thing to guard, and SETUP will say
    so.
  - **Reasonable protection at rest and in transit:** in the cluster, a backup sits on the
    same disks as the live database, and Postgres and Garage traffic is already unencrypted
    pod-to-pod. An in-cluster copy therefore adds no new exposure (Q5).
    - Encrypting the Pis' disks covers both, with Longhorn's encrypted volumes or full-disk
      encryption. That is a cluster-wide decision; Risks lists it.
  - **Leaving the cluster changes this:** any copy off the cluster should be encrypted before
    it leaves, with a key the cluster doesn't hold. For example `age` with only the public
    key in the cluster and the private key kept offline; `age` would be a new dependency. It
    should go only to storage UF approves for this kind of data. UF's data classification and
    its security standards decide which storage and which controls. Confirm with UF's
    information security office (and the Registrar, for records) before choosing a
    destination. The follow-up ticket starts there.
  - **Retention is also data minimization:** a student's data deleted in the app lives on in
    backups until they rotate out (about 2 weeks for nightly, 10 upgrades for pre-upgrade).
    Backups aren't the system of record for grades, which is UF's. So they needn't be kept
    for records-retention periods.
  - **Access logging:** neither Garage nor k3s's default setup logs who read an object. Risks
    lists it.

### Size and time on a Raspberry Pi

- **Measured** on an Apple M5 (podman machine, `postgres:16-alpine`) with a synthetic heavy
  semester: 300 students, 60,000 grading runs with 25 test results each. That is a **173 MB**
  database:

  | | M5 | Pi 5 (×5.5, as #219 scales) | Pi 4 (×10–15, estimate) |
  | --- | --- | --- | --- |
  | `pg_dump -Fc` (gzip 6), **38 MB** | 4.3 s | ~25 s | ~45–65 s |
  | `pg_dump --compress=zstd:3`, 43 MB | 3.8 s | ~21 s | — |
  | `pg_restore`, one job | 6.4 s | ~35 s | ~65–95 s |
  | `pg_restore -j 4` | 12.0 s | — | — |

- **So:** gzip (the default) gives the smaller file for the same time, and the restore is
  single-threaded.
- **One course today is far smaller:** kind's database is 9.5 MB, and its dump is 98 KB in
  under a second.
- **Upload and download** within the cluster take a few seconds for 40 MB. Pod scheduling adds
  ~5 s.
- **Memory:** `pg_dump` and `curl` need little. Limits are 1 CPU and 512 Mi per container, and
  the `emptyDir` is the dump's size on the node's disk, which the disk DaemonSet already
  watches.
- **Not measured on a Pi now (Q13):** step 7 re-measures on kind with the same synthetic data
  and records the numbers in ARCHITECTURE. A Pi run is a later check.

### Dev loop

- `kind-upgrade` gains one Job, about 5–10 s on kind's small database. No other command
  changes. `cargo xtask e2e` is untouched, and the restore check is its own command plus a
  nightly CI step.
- No new crates and no new images: `postgres:16-alpine` and `curlimages/curl:8.11.1` are
  already pinned and in use.
- `kind-backup` and `kind-restore [<key>] [--check]` are thin wrappers over the same
  `kubectl` commands, for trying things locally.

## Alternatives considered

- **Physical backups with WAL archiving (`pg_basebackup` + `archive_command`,
  point-in-time recovery):** they lose minutes at most, not up to a day. But they are tied to
  the major version, need WAL storage and its own retention, and restore by replacing the
  data directory. Worth it only if losing up to a day of nightly data is too much (Q2's
  option C).
- **CloudNativePG** (operator; Barman Cloud to S3, scheduled backups, PITR, declarative
  restore): the established operator route, platform-enforced. It replaces our Postgres
  Deployment with an operator and CRDs (a new dependency), and it would take a live migration
  of the database. It makes sense if Postgres becomes highly available; not for this ticket.
- **pgBackRest / WAL-G:** both are new dependencies and the same physical-backup tradeoffs.
- **Longhorn snapshots and backups:** whole-volume, crash-consistent, platform-enforced, and
  they cover Garage and the registry too. They need an external backup target (NFS or S3),
  don't exist on kind (so the dev loop can't exercise them), and restore whole volumes only.
  A strong candidate for the off-site/disaster follow-up, alongside a second Garage zone at
  another site (Garage's own replication).
- **A dedicated Longhorn PVC for dumps:** no S3 client needed. But it is a fixed size to
  plan, ties the backup and restore pods to one volume, and is harder to ship off-site later.
- **Node disk (`hostPath`):** one Pi's SD card, with no replication. Rejected.
- **Backing up before stopping `api` and `jobs`:** no added downtime, but writes between the
  dump and the stop are missed. The ticket orders it after the stop.
- **Garage lifecycle rules for retention:** see Retention.
- **A `backup` subcommand in our own image (the `object_store` crate):** our own code where
  `curl`'s SigV4 already works against Garage.
- **`rclone` or `mc` for uploads:** new images where `curl` suffices.
- **`pg_restore --clean` into `pedagog` itself:** it destroys the current database before the
  restore is known to work.
- **A `cargo xtask` for production upgrades:** see Q12.

## Risks and related issues found

- **Postgres's Deployment uses the default `RollingUpdate` (Q10).** Any change to its pod spec
  (an image bump, resources) starts a second Postgres before the first stops.
  - On another node, Longhorn's RWO volume can't attach, so the rollout hangs.
  - On the same node, both mount it. Postgres's lock-file check can be fooled across PID
    namespaces, and two servers on one data directory corrupt it.
  - `strategy: Recreate`, as `api` and `jobs` have, closes this. The same holds for the
    registry's Deployment.
- **Garage's capacity (Q11):** backups share Garage's 10 Gi volume (and its 10 GB layout
  capacity) with uploads, submissions and workspace copies (up to 200 MB per student
  snapshot). There is no disk alert for Garage, unlike Postgres and the registry.
- **In-cluster backups don't survive losing the cluster.** Until the off-site follow-up lands,
  a lost cluster loses grades and submissions.
- **Disks aren't encrypted** (Longhorn volumes and the Pis' SD cards or SSDs). That matters for
  the live data as much as for backups. It's a cluster-wide decision, not this ticket's.
- **No access log** for reads of backups or the live database.
- **`postgres:16-alpine` is a floating tag.** The backup pod uses the same tag, so the major
  version always matches. A future major upgrade would itself go through
  `pg_dump`/`pg_restore`, which this work makes routine.

## Rollback

- **Of this change:** revert the PR.
  - The CronJobs, the ConfigMap, and the NetworkPolicy rule go with it.
  - `kind-upgrade` returns to stop → apply → start, and SETUP to the hand dump.
  - The `pedagog-backups` bucket and its key stay in Garage until deleted by hand (SETUP will
    say how, with the admin API). The dumps in it contain student data, so delete them
    deliberately and don't just leave them.
- **Nothing in the database changes:** no migration, no new role.

## Steps

One PR, `feat/database-backups`, one commit per step. Step 6 only if Q8 is yes.

| # | What | Agent hours |
| --- | --- | --- |
| 1 | This plan | done |
| 2 | Spike on kind: `backup.sh`/`restore.sh` by hand against the dev Garage (dump, sidecar counts, `PUT`, list, retention, download, restore, swap); the stale-image drift check | 1.5 |
| 3 | Manifests: `deploy/base/backup/` (ConfigMap, both CronJobs), Garage bucket and key in the bootstrap and NetworkPolicy, kind overlay (dev key, `suspend`), Postgres (and registry) `strategy: Recreate` (Q10); a unit test in xtask that the kind overlay suspends the schedule and the base doesn't | 3 |
| 4 | xtask: the backup step in `kind-upgrade` (abort on failure onto the old images, fallback without the CronJob), `kind-backup`, `kind-restore`; unit tests for the pure helpers (Job names, reasons, key parsing, the Job's outcome from its status) | 3 |
| 5 | `cargo xtask kind-restore-check`, and a step in `.github/workflows/e2e.yml` after `cargo xtask e2e` | 2.5 |
| 6 | `jobs`: backup staleness in the hourly checks, RBAC to read the CronJob, tests of the thresholds | 2 |
| 7 | Measure on kind with the synthetic semester; ARCHITECTURE (Backups beside Upgrades: what, where, retention, restore, what it doesn't cover, access) and SETUP (Phase 1 key, Upgrading step 3, Restoring, the term drill, `.env` and kubeconfig safekeeping, removing backups) | 2 |
| 8 | `cargo xtask review` on kind, fixes | 1.5 |

About **15.5 agent hours** (13.5 without step 6).

## Open questions

1. **Where production backups live:** in a new Garage bucket `pedagog-backups` in the cluster,
   with its own key that only the backup and restore pods hold. Copies off the cluster (and
   Garage's own data) become a follow-up ticket that starts by choosing a destination UF
   approves for student records. Yes?
2. **Scheduled backups in this work:** a nightly backup at 04:00 `America/New_York` from the
   same CronJob, on in production and suspended on kind. Continuous WAL archiving / PITR is not
   included. Yes?
3. **Retention:** by count, applied by the backup Job only after a new backup succeeds: the
   newest 14 nightly, 10 pre-upgrade, and 5 manual. Not by age with Garage's lifecycle rules.
   Yes?
4. **Scope:** only the `pedagog` database. GlitchTip's database, Garage objects, registry images
   and Secrets are documented as what a restore doesn't bring back. Garage goes into the
   off-site follow-up, and the `.env` and kubeconfig get "keep these safe" notes. Yes?
5. **Encryption:** no extra encryption for the in-cluster copies (same disks and exposure as
   the live database). Encryption before anything leaves the cluster, e.g. `age` (a new
   dependency, asked about then), is decided in the off-site ticket, and disk encryption as a
   cluster-wide question. Yes?
6. **Restore:** restore into a fresh `pedagog_restore`, verify migration and row counts, swap by
   renaming, and keep the replaced database as `pedagog_replaced_<time>` until an admin drops
   it. A `check` mode restores and drops without stopping anything. Yes?
7. **Restore testing:** `cargo xtask kind-restore-check` as its own command, run by the nightly
   e2e workflow, not inside `cargo xtask e2e`. In production, a `check`-mode drill at the start
   of each term. Yes?
8. **Alert on missed backups:** `jobs` warns through GlitchTip when the nightly CronJob's last
   success is over 26 h old (an error over 50 h), reading the CronJob's status, never the
   backups. Yes?
9. **A failed backup aborts the upgrade:** `kind-upgrade` starts both again on the old images
   and stops with the Job's logs. SETUP says not to apply and to scale back up. Yes?
10. **Postgres `strategy: Recreate`** (and the registry's) goes in this PR as a one-line fix for
    the corruption risk above, rather than as its own ticket. Yes?
11. **Garage capacity:** a separate ticket raises Garage's production volume and adds Garage to
    the disk alerts. This work only documents the backups' footprint (about 1 GB at a heavy
    semester's size). Yes?
12. **Production upgrades stay documented `kubectl` steps,** with the backup as one more step
    (create the Job, wait, read its key), and no new `cargo xtask` command for production.
    Yes?
13. **No Pi measurement now:** the plan uses the M5 numbers scaled ×5.5 for a Pi 5, as #219
    did. A run on a Pi is a later check. Yes?

- **New dependencies:** none for Q1–Q13 as recommended. `age` (Q5) or Longhorn's backup target
  would be asked about in the off-site ticket.
- **Reminder:** the FERPA and UF policy notes here are a summary, not legal advice. Verify them
  with UF's information security office and the Registrar before choosing any off-site
  storage.
