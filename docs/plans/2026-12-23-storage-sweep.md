# Sweeping workspace storage nothing uses (#246)

- **Status:** decided, ready to implement. Q1–Q17 decided 2027-01-01 (under each question).
  Q2, Q5, Q9 and Q17 changed the design: the sweep runs in **jobs**, an admin delete takes
  the attempt's **terminal records** too, the **`pedagog` bucket** is swept as well, and jobs
  **shares the api's `garage-workspaces-key`**. Nothing here is implemented.
- **Follows:** #245 (sessions step 11: submissions, retention, admin delete), which leaves
  contents in Garage after their copies are deleted or replaced.
- **Related:**
  - #249 / `docs/plans/2026-12-22-database-backups.md`: nightly backups and restores of the
    database and Garage. The sweep must never make a kept backup unrestorable.
  - #261: attempt ids reused after a database reset or restore. That fix is planned
    elsewhere (branch `docs/attempt-resource-names`). This plan only says how the sweep fits
    each option (see #261).
  - #244: Garage's volume and disk alert.
- **Buckets (Q9, changed):** both. `pedagog-workspaces` (copies, manifests, terminal records)
  and `pedagog` (assignment archives, submissions, build logs, run results; ingredients stay
  with their own sync). See "The `pedagog` bucket".

## Rationale

- **Contents are shared by hash, so nothing deletes them today.** A copy's manifest lists
  each file's SHA-256. Each file's contents are stored once, at `files/sha256/<hash>`, and
  many copies can share them. Manifests are content-addressed too
  (`files/manifests/<hash>.json`), so identical copies share a manifest.
- **What #245 leaves behind:**
  - an **admin delete** marks the attempt's copies deleted (`deleted_at`) and refuses
    access, but their manifests and contents stay in Garage;
  - a **new checkpoint** replaces the attempt's last one (the row is deleted), and
    **retention** deletes an ended attempt's checkpoint row. Their manifests, and contents
    only they used, stay.
- **Why it matters:**
  - storage grows, on a 10 Gi Garage volume (#244);
  - contents an admin deleted for a reason (for example, a password in a file) still exist
    as objects. That's a privacy problem (FERPA), not only a disk one.
  - the `pedagog` bucket collects objects no row names too: archives and submissions stored
    before a refused or failed insert, run results whose delete failed, build logs whose
    expiry delete failed (Q9).
- **What's hard:** proving an object unused while uploads are in flight, while backups
  copy the bucket, and after a restore brings back an older database.

## What is garbage

| What | Key | Garbage when | Source today |
| --- | --- | --- | --- |
| A copy's file contents | `files/sha256/<hash>` | no kept manifest lists it | admin deletes, replaced checkpoints, retention |
| A copy's manifest | `files/manifests/<hash>.json` | no undeleted copy names it | the same |
| Contents of a failed copy | `files/sha256/<hash>` | uploaded, but its copy never recorded | a daemon dying mid-copy, a 413 after some uploads |
| A checkpoint's terminal record after the final one | `terminal-records/<attempt>/checkpoint.json` | the attempt's row names `final.json` | every ended attempt |
| Terminal records of deleted attempts | `terminal-records/<attempt>/…` | no `terminal_records` row names it | attempt rows deleted (the row cascades) |
| Objects no row names at all (orphans) | any of the above | no row, and old | a restore with `newer=keep`, a crash between writing an object and its row, #261's reused ids |
| Incomplete multipart uploads | (invisible to listings) | started, never finished or aborted | the api dying mid-upload of a file over 5 MB; jobs dying mid-download of an ingredient (`pedagog`) |
| **`pedagog`:** an assignment archive | `assignments/<course>/<slug>/<tree>.tgz` | no `assignment_uploads` row names it | a crash or database error between the put and `record_upload` (`jobs/src/intake.rs`) |
| **`pedagog`:** a submission | `submissions/<course>/<slug>/<tree>.tgz` | no `submissions` row names it | `record_submission` refusing after the put (out of attempts), or failing (`jobs/src/submissions.rs`) |
| **`pedagog`:** a build log | `logs/builds/<uid>/<phase>.log.gz` | its build's `*_log_lines` is NULL, or no build has the uid | `build_logs::expire` ignores a failed delete, then forgets the row; a crash between the put and `log_stored` |
| **`pedagog`:** a run's results | `results/<uid>/results.yaml`, `results/grading/<uid>/results.yaml` | its build or run is no longer in flight | `forget_results` is best effort ("a leftover is only clutter"); a crash between fetching and deleting |
| **`pedagog`:** objects no row names | any of the above | no row, and old | a restore with `newer=keep` |

- **Not garbage:**
  - **`pedagog`'s ingredients** (`ingredients/sha256/<hash>`): no row names them; the pinned
    recipes do. jobs' `ingredients::sync` already deletes unpinned ones not in flight, every
    10 minutes. The sweep skips the prefix (Q14).
  - **superseded uploads and old submissions:** their rows stay (builds and grades name
    them), so they're kept. Retention for them is a separate decision (Q13, #285).
  - an attempt's `final_manifest`: #245 keeps it after an admin delete only as the mark that
    the final copy was taken. It is **not** a reference, or admin-deleted contents would
    never go.
  - contents another live copy shares. An admin delete removes a file's contents only when
    no other copy has identical bytes. If another student's copy has the same file, it stays
    for that copy. That's inherent in sharing by hash.

## Design (recommended)

**Reference rows with states, a grace period, and a sweep in jobs.** This is the issue's
Option A, extended to manifests, with states that make concurrent uploads safe.

### Schema (one migration)

- **`workspace_blobs`** (exists) gains:
  - `id BIGINT GENERATED ALWAYS AS IDENTITY UNIQUE`, so references are 16 bytes, not two
    64-character hashes;
  - `state TEXT NOT NULL DEFAULT 'stored'`: `pending` (being written), `stored`, `deleting`;
  - `touched_at TIMESTAMPTZ NOT NULL DEFAULT now()`: last written or re-claimed;
  - `unused_since TIMESTAMPTZ`: when a sweep first found it unused (NULL while used).
- **`workspace_manifests`** (new): `id`, `sha256 UNIQUE`, `state`, `touched_at`,
  `unused_since`, `files`, `bytes`. One row per manifest object.
- **`workspace_manifest_files`** (new): `(manifest_id, blob_id)` primary key, with
  `manifest_id … ON DELETE CASCADE` and `blob_id … ON DELETE RESTRICT`, plus an index on
  `blob_id`.
  - One row per distinct file of a manifest, written once per **manifest**, not per copy.
    An unchanged workspace's checkpoints share one manifest, so they add no rows.
  - `RESTRICT` is a backstop: Postgres refuses to drop a blob row a manifest still lists.
- **`workspace_snapshots.manifest_id`** (new FK, `RESTRICT`), beside the existing
  `manifest` key.
- **`storage_sweeps`** (new): one row per run (started, finished, mode, counts and bytes per
  kind, error), for the report and for the staleness alert.
- **Size:** about 40 to 80 bytes per reference row with its indexes. A heavy semester (200
  students, 10 assignments, about 6 kept copies each, 50 files per manifest) is about 600,000
  rows, about 50 MB. That goes into the nightly dump too.

### What "used" means

- **A manifest is used** while an undeleted copy names it (`workspace_snapshots` with
  `deleted_at IS NULL`).
- **A file's contents are used** while any manifest row lists them. Manifest rows go only
  through the sweep, after their own grace, so contents wait for their manifest to go first.
- **A terminal record is used** while a `terminal_records` row names its key. An admin
  delete removes the attempt's rows (Q5), so its records go with its copies.
- **Present** (what `missing()` and recording a copy accept) means
  `state = 'stored' AND unused_since IS NULL`. Contents found unused are treated as absent,
  so a new copy that needs them sends them again (see Backups for why).

### The writers

- **`PUT /api/session/blobs/{sha256}`:**
  1. **Claim** in one statement: insert the row as `pending`, or, if it exists and isn't
     `deleting`, set `touched_at = now()` and `unused_since = NULL`. A row that was present
     stays `stored` (204, nothing to send). Any other row becomes `pending`.
  2. A `deleting` row: wait for the sweep's batch to finish (seconds), up to 30 s, then
     claim again. Otherwise, 503 with `Retry-After`.
  3. Stream the contents to `files/sha256/<hash>`, as today.
  4. Mark it `stored`. If the row is no longer `pending` or `stored`, answer 503 and let the
     daemon retry.
- **`POST /api/session/snapshots`, `POST /api/session/submissions`:**
  1. **Claim** the manifest's row the same way, then write the manifest object.
  2. **Record**, in one transaction:
     - lock every listed blob row `FOR SHARE`, where present;
     - if any is missing, answer with the missing list, as today (the daemon sends them);
     - for a new manifest, insert its reference rows and mark it `stored`;
     - insert the copy with its `manifest_id`.
- **`PUT /api/session/record`:** the object write and the row save happen under a
  per-attempt advisory lock (`db::lock`), which the sweep's terminal-record pass also takes.

### Admin delete takes the terminal records too (Q5)

- **`db::snapshots::delete_files`** also deletes the attempt's `terminal_records` rows, in
  the same transaction, under the attempt's record lock (`db::lock`, as `PUT
  /api/session/record` takes).
- **One History entry, one reason:** its details gain `records` (how many), beside `copies`.
  `FilesDeleted` gains `records`; the staff page and `hammer` say both:

  ```text
  Deleted attempt 2's files: 4 copies and its terminal record.
    Reason: "password typed in a terminal". It's in the student's History.
  ```

- **The sweep** then deletes the record objects no row names (step 4), like the copies.
- **Privacy (FERPA):** a password typed in a terminal goes with the files.
- **Tradeoff, accepted:** the terminal record is integrity evidence (what was typed and run
  during an exam). An admin delete loses it for good, once backups' `gone/` retention passes.
- **Submissions stay** (in `pedagog`), as #245 decided: they're graded work (Q16).

### The sweep

One run, in order. Every step works in batches of at most 100 rows or keys.

1. **Mark** (SQL only):
   - set `unused_since = NULL` on rows used again;
   - set `unused_since = now()` on unused rows with `touched_at < now() - grace`. Fresh
     uploads, whose copy is still being sent, are skipped.
2. **Doom:**
   1. `SELECT … FOR UPDATE` the rows with `unused_since < now() - grace` (stale `pending`
      rows included). This waits for any copy being recorded that holds them `FOR SHARE`.
   2. In a **new statement**, so it sees what those copies committed:
      `UPDATE … SET state = 'deleting' WHERE id = ANY(locked) AND NOT EXISTS (a use)`.
   3. Commit.
   - Manifests go first, then contents, so a manifest that goes this run frees its
     contents for a later one.
3. **Delete:** for each `deleting` row, delete the object, then the row. Rows left
   `deleting` by a crashed run are finished by the next one. Deleting a missing object is
   not an error.
4. **Terminal records:** list `terminal-records/`, one attempt at a time under its lock:
   delete objects no row names whose `last_modified` is older than the grace. This covers a
   finished attempt's `checkpoint.json` and deleted attempts' records.
5. **Orphans** (once a day, not hourly): list `files/sha256/` and `files/manifests/`.
   - An object with no row and `last_modified` older than the **orphan grace** is claimed by
     inserting a `deleting` row. If a writer's `pending` row is already there, the insert
     does nothing and the object is skipped.
   - Then it's deleted like the rest.
6. **The `pedagog` bucket** (once a day, after step 5): see "The `pedagog` bucket".

**Why nothing in use is removed** (each is a test):

- **A copy being recorded:**
  - the record holds its blob rows `FOR SHARE`, so the doom's `FOR UPDATE` waits;
  - the doom's second statement then sees the new references and skips those rows;
  - Postgres re-checks a waiting `UPDATE`'s row but not its subqueries, hence the two
    statements.
- **Contents sent but not yet in a copy:**
  - `touched_at` is fresh, so the mark skips them for the grace;
  - a daemon's copy takes minutes at most (requests time out at 10 minutes).
- **A re-upload racing a delete:**
  - writers never write an object whose row is `deleting`; they wait for it to go;
  - the sweep never deletes an object whose row is `pending` or `stored`;
  - the row is the lock.
- **A crash at any step:**
  - leaves `pending` rows (absent to readers, cleared after the grace);
  - or `deleting` rows (absent to readers, finished next run);
  - or objects no row names (orphans);
  - never a present row without its object.

### Where it runs

- **In jobs, as a periodic tick (Q2, changed),** beside its other loops: `runs::sweep`
  (test runs), `finals::run` (final copies and retention), `sessions::run` (the controller),
  `registry_interfaces::run`, and `registry::run` (the nightly cleanup and build-log expiry):
  - `storage::run(state)`, spawned in `jobs/src/main.rs` with the others;
  - **one replica per period:** `db::maintenance::claim(pool, "storage-sweep", <hour>)` and
    `"storage-orphans", <day>`, as the registry cleanup claims its day; a session-level
    `pg_try_advisory_lock` on a held connection keeps an admin's "run now" from overlapping
    a scheduled run;
  - restores and upgrades stop jobs as well as the api (`SERVICES` in #249's
    `xtask/src/upgrade.rs`), so the sweep stops with them (see Backups).
- **Why jobs, not the api:** periodic work lives in jobs; the api serves requests. Only
  backups use CronJobs, because they run `pg_dump` and `rclone` containers.
- **Credentials:**
  - `pedagog`: jobs already holds `garage-s3-key` (archives, submissions, logs, results,
    ingredients);
  - `pedagog-workspaces`: jobs **shares the api's `garage-workspaces-key`** (Q17, changed):
    its Deployment references the same Secret, so there's one key to rotate. A second key
    would have the same Garage permissions (read and write on that bucket only), so it
    would add a Secret without narrowing anything. No new `grant` and no new Secret;
    `deploy/base/garage/configmap.yaml`'s note "which only the api holds" becomes "which
    the api and jobs hold";
  - jobs reads it from `PEDAGOG_WORKSPACES_S3_BUCKET`, `PEDAGOG_WORKSPACES_S3_ACCESS_KEY_ID`
    and `PEDAGOG_WORKSPACES_S3_SECRET_ACCESS_KEY` (the endpoint is shared), through an
    `ObjectsConfig::from_env_prefixed` beside `from_env`.
- **Hourly:** steps 1–4, which are SQL plus a few deletes.
- **Daily:** steps 5 and 6, the orphan listings, at 05:00 `America/New_York`, after the
  04:00 backup.
- **`PEDAGOG_STORAGE_SWEEP`:**
  - `report` (Q4's default for the first release): marks and reports, deletes nothing;
  - `on`: deletes;
  - `off`: does nothing.
- **Admin commands** (the api's admin routes, as the registry routes are):
  - `GET /api/admin/storage`: **the api answers it** from the database: the last
    `storage_sweeps` rows, and what is waiting out its grace with the time it can go. It
    reads the same marks the sweep writes, so it needs no object store key and no jobs call;
  - `POST /api/admin/storage/sweep {dry_run}`: **the api passes it to jobs'**
    `POST /internal/storage/sweep`, as `registry_calls` passes registry work on and as
    `/internal/registry/cleanup` runs the cleanup now. jobs answers 202 and runs it in the
    background; its result is the next `storage_sweeps` row. Only jobs runs a sweep, so a
    dry run lists orphans with the same code and keys as a real one;
  - operators can call `/internal/storage/sweep` directly, as with the registry cleanup;
  - `hammer storage sweep [--dry-run]` and `hammer storage report` call the api;
  - a dry run never changes a row.

### The `pedagog` bucket (Q9)

- **No reference rows needed:** each object is named by one column (`object_key`), or by a
  build's or run's uid. So it's an orphan pass: list a prefix, and delete what no row names
  and is older than the orphan grace (7 days).
- **What names what** (one store function, `db::storage::named_pedagog_keys`, which #249's
  `referenced-keys.sql` mirrors; a store test checks they agree):
  - `assignments/`: `assignment_uploads.object_key`;
  - `submissions/`: `submissions.object_key`. Identical trees of one assignment share a key,
    so a key goes only when no row names it;
  - `logs/builds/`: `assignment_builds.uid` with `build_log_lines` or `validation_log_lines`
    set.
- **Run results** (`results/<uid>/…`, `results/grading/<uid>/…`) are never named by a row:
  what they say is copied into the row, then `forget_results` deletes them. The pass deletes
  those whose build or run isn't in flight (`validation_status = 'running'`, or
  `grading_in_flight`), and that are older than a day (Q11).
- **Skipped:** `ingredients/` (Q14), and any prefix the pass doesn't know (logged once, not
  deleted).
- **Keys that come back (Q12):** archive and submission keys are content hashes, so an
  orphan's key can be written again (the same tree re-uploaded after a week). Without care,
  the pass could delete it between that put and its row:
  - the sweep and the writers take a per-key lock (`pg_advisory_xact_lock` on the key's
    hash) around the check and the row;
  - **sweep:** lock; no row names it; `HEAD` still shows the old `last_modified`; delete;
  - **writers** (`intake`, both submission paths): put; then, in the transaction that
    inserts the row, lock and `HEAD`; if the object is gone, put it again;
  - uid keys (logs, results) never recur (#261), so the grace alone is enough.
- **Limits:** the same batches and pauses as the rest; listings in pages of 1,000.

### Report, logs and alerts

- There's no Prometheus in the project, so:
  - each run logs one `info` line with counts and bytes per kind (contents, manifests,
    terminal records, orphans, and `pedagog`'s archives, submissions, logs and results),
    whether doomed, deleted or waiting;
  - the run also writes a `storage_sweeps` row.
- **Failures:**
  - a failed run is a `warn` and goes to GlitchTip;
  - jobs' hourly checks add one more: no successful sweep for over 26 hours is a warning,
    over 50 hours an error. That's the pattern backups use.
- **Rows** under `deleting` for over a day are an error (deletes keep failing).

### Rate limits on Raspberry Pi nodes

- **Batches of 100**, deleting 4 at a time, with a 50 ms pause between batches. At most
  5,000 objects or 5 minutes per hourly run; the rest waits for the next run.
- **Listings:** pages of 1,000, only in the daily orphan pass.
- **The mark** is two indexed `UPDATE`s. On the heavy semester above, it should take well
  under a second. Measured in the burn-in (#166).
- **Garage frees disk later than the sweep deletes:**
  - backups' server-side copies share the same blocks (#249, Storage);
  - so a swept object's blocks stay until the backup that holds it leaves `gone/` (about 14
    nights);
  - after that, Garage's own block GC frees them.

### Incomplete multipart uploads

- The api aborts a failed upload, but a crash mid-upload leaves its parts in Garage, unseen
  by listings.
- **Recommended (Q6):** a bucket lifecycle rule on `pedagog-workspaces`,
  `AbortIncompleteMultipartUpload` after 1 day, set by the Garage bootstrap Job. The same
  rule on `pedagog` (Q15), where ingredients are multipart uploads.
  - Garage supports this rule from v0.9; the spike confirms it on v2.4.1.
  - It's enforced by Garage, so it runs even when our sweep is off.
  - Backups rejected lifecycle rules for retention, because they keep deleting while backups
    fail. Abandoned parts are never in a backup, so that reason doesn't apply.

### Backups and restores (#249)

- **During a backup:**
  - **The risk:**
    - a backup dumps the database at D, then copies objects at C, seconds to minutes later;
    - an object deleted between D and C is missing from that backup, while the dump still
      names it.
  - **The sweep avoids it:**
    - it deletes only rows that were unused for the grace (6 h, Q3) before the delete;
    - the grace is far longer than a backup's object copy takes (minutes; about 5 the first
      time), so such a row already had `unused_since` set at D;
    - so the dump records it as absent, and the backup doesn't need its object.
  - **#249's referenced-keys query** must name only present rows, not every
    `workspace_blobs` row (Q7):
    - `state = 'stored' AND unused_since IS NULL`, and the same for manifests;
    - otherwise a backup taken while contents wait to go fails verification.
    - It already names terminal records (#249 at a93296b), so only the narrowing remains.
      It lands with the sweep, after #249 merges.
  - **The `pedagog` bucket** is safe the same way: the pass deletes only what no row has
    named for 7 days, so no dump names it.
- **Restoring an older database:**
  - **The sweep is stopped,** because the restore stops jobs (and the api).
  - **Contents swept after the backup are put back** from `gone/`, which the restore already
    does for missing objects.
  - **The restored rows describe the backup's moment:**
    - rows `deleting` then are finished;
    - rows unused then wait out what's left of their grace;
    - nothing the restored database uses is touched.
  - **Objects newer than the backup, with `newer=keep`:**
    - no row names them, so the daily orphan passes (both buckets) remove them after the
      orphan grace (7 days, Q3);
    - that's a week for an admin to recover any of them by hand;
    - the safety backup still holds them after that.
  - **`--what database` alone:**
    - #249's verify step refuses a database whose present rows name missing objects;
    - so contents swept after the backup must be restored too.
- **Upgrades:** jobs and the api are stopped for the backup and migration, so no sweep runs
  during them.

### #261 (reused attempt ids)

- **Update:** #261 has landed with uids: terminal records, build logs and run results are
  keyed by a row's uid, not its id (`crates/store/src/objects.rs`). So the "unique keys"
  case below is the one that applies.

- **Contents and manifests aren't affected:**
  - they are keyed by hash, so a restored or reset database that names a hash gets exactly
    those bytes;
  - a reused id can't hand one student another's copy through them.
- **Terminal records are keyed by attempt id,** so the sweep's interaction depends on
  #261's choice:
  - **Unique keys** (for example, a random id stored on the attempt):
    - old records become objects no row names;
    - step 4 removes them after the grace, with no new code.
  - **Restore and reset paths delete what the database doesn't know:**
    - that's step 4 with no grace, run while jobs and the api are stopped;
    - the sweep can expose it as one function for those paths to call.
  - **Keys stay, with labels or checks on read:**
    - step 4 still removes old records unless the new attempt has overwritten them;
    - the per-attempt lock keeps a new record from being deleted as it's written.
- **Copies' and records' rows cascade** when an attempt row goes, so whatever #261 deletes
  in the database, the sweep cleans in Garage.

## Alternatives considered

- **B: no reference table; read every used manifest each run** (the issue's Option B):
  - no schema rows per file, and no write cost per copy;
  - **but:**
    - each run reads every kept manifest from Garage, about 360 MB on the heavy semester;
    - that's too slow for hourly on a Pi, and nightly misses "within a day" once grace is
      added;
    - its safety needs timestamps and generations between runs instead of row locks, which
      are harder to prove and to test.
- **C: reference counts on `workspace_blobs`:**
  - cheap to read;
  - **but:** they drift on any bug or partial failure, can't be checked without B's full
    scan, and a wrong count deletes data in use.
- **D: key contents by attempt** (`files/<attempt>/sha256/<hash>`):
  - deleting an attempt's prefix is trivially correct;
  - **but:**
    - it loses sharing across students: starter files and datasets are stored once per
      student (a 50 MB dataset × 200 students is 10 GB);
    - it breaks #261's immunity, because keys would carry reused ids.
- **E: Garage lifecycle `Expiration` with periodic touches:**
  - lets Garage delete objects nothing touched;
  - **but:** an S3 object's age can't be refreshed without rewriting it, and it would
    delete while our side is broken. That's the reason backups rejected it.
- **F: manifests in Postgres instead of Garage:**
  - manifests would cascade with their rows;
  - **but:**
    - up to 10 MB each go into every dump;
    - contents would still need A or B.
- **Where it runs:**
  - **a background task in the api** (the first recommendation): the api already holds the
    workspaces key. **But** periodic work lives in jobs, and the api is for requests (Q2,
    changed);
  - **a CronJob running `pedagog-jobs storage-sweep`:** its own resources and a Kubernetes
    schedule. **But** restores stop Deployments, not CronJobs, so it would need suspending
    around every restore, which is a step to forget;
  - **jobs with its own key, `garage-jobs-workspaces-key`** (the first recommendation for
    Q17): revocable alone. **But** two Secrets to rotate, with identical Garage permissions
    (Q17, changed);
  - **only an admin command:** "within a day" would depend on someone remembering.
- **Admin delete leaving terminal records** (the first recommendation for Q5): keeps the
  integrity evidence. **But** a password typed in a terminal would stay (Q5, changed).
- **The `pedagog` bucket left out** (the first recommendation for Q9). **But** its orphans
  grow the same disk (Q9, changed).
- **Unique keys for archives and submissions** (a uid, not the tree hash), so no key
  recurs and Q12's lock isn't needed: loses sharing identical trees, and existing keys stay
  as they are.
- **Deleting at once on admin delete** (no grace):
  - the bytes would leave the live bucket in seconds;
  - **but:**
    - a concurrent copy could still need them;
    - they stay in backups for about 14 nights anyway (#249);
    - with a 6 h grace, they still go within a day.

## Risks

- **Deleting contents in use is the failure that matters.**
  - **Mitigations:**
    - the row-lock protocol and its interleaving tests;
    - the FK backstop;
    - `report` mode for the first release, then a review of its reports before `on`;
    - backups keep every swept object for about 14 nights.
  - **Detection:** a missing object makes a restore or `~/history` fail with "reading a
    copy's file". The sweep's own check (step 11 below) samples present rows each run and
    `HEAD`s their objects. A miss is an error to GlitchTip.
- **The backfill** (existing manifests into reference rows):
  - until it's done, every blob looks unused;
  - the sweep refuses to run until the migration's backfill has finished (a flag in
    `storage_sweeps`).
  - The backfill reads each manifest named by an undeleted copy. Manifests of deleted or
    replaced copies get no rows and are cleaned by the orphan pass.
- **Write cost per copy:**
  - a new manifest's reference rows, at most 100,000 (`MOST_FILES`);
  - an unchanged checkpoint adds none.
- **The `pedagog` pass deleting a live archive or submission:** Q12's per-key lock and the
  writers' re-put after `HEAD`; an interleaving test for each writer. Backups keep anything
  swept for about 14 nights.
- **jobs holds the workspaces key:** jobs can now delete workspace copies. The key is the
  api's (Q17), so revoking it stops the api's copies too; rotating it is one Secret and a
  restart of both. jobs already holds `pedagog`'s.
- **Daemon retries:** a 503 during a delete batch fails that copy round. Checkpoints retry
  on the next interval. A final copy that fails falls back to jobs' final-copy Job, as today.

## Rollback

- **Stop deleting at once:** set `PEDAGOG_STORAGE_SWEEP=off` (or `report`) on jobs and
  restart it.
- **Undo a bad delete:** restore objects only (#249: `what=objects:pedagog-workspaces/files/`,
  or `objects:pedagog/<prefix>` for the `pedagog` bucket).
  - Swept objects are in `gone/<time>/` of the backups after the delete, for about 14 nights.
  - Nothing needs to stop.
- **Code rollback:**
  - the down migration deletes `pending` and `deleting` blob rows (their objects may be
    gone), so the old `missing()`, where a row means present, stays true;
  - it then drops the new tables and columns;
  - an older release then runs as before #246.
  - jobs' Deployment drops the workspaces env; the shared Secret and its grant are unchanged.
  - An admin delete's terminal records can't be brought back by a code rollback, only from a
    backup's `gone/`, like its copies.

## Steps

**Agent hours** (agents write the code and tests). One PR, `feat/storage-sweep`, after
this plan.

| # | What | Hours |
| --- | --- | --- |
| 1 | This plan | done |
| 2 | Spike on kind: Garage's lifecycle `AbortIncompleteMultipartUpload` on v2.4.1 (both buckets); `object_store`'s delete of a missing key; listing with `last_modified` | 1 |
| 3 | Migration (states, ids, manifests, references, `manifest_id`, `storage_sweeps`), down migration, `.sqlx` | 2 |
| 4 | Store: claim, record (`FOR SHARE`, references), mark, doom (two statements), delete, report; `named_pedagog_keys`; tests against Postgres, including interleavings on two connections | 4.5 |
| 5 | Api writers: `put_blob`, `upload`, `submit` and records claim and record through the store; the 503 and wait; existing tests kept green | 3 |
| 6 | Admin delete takes terminal records (Q5): `delete_files` under the record lock, History's `records`, `FilesDeleted.records`, the staff page's and `hammer`'s message; tests | 1 |
| 7 | jobs reads `garage-workspaces-key`: jobs' Deployment env from the existing Secret, `ObjectsConfig::from_env_prefixed`, the Garage configmap's note ("the api and jobs") | 0.75 |
| 8 | The sweep in jobs (`storage::run`): hourly and daily passes, the period claims and the advisory lock, batches and limits, `PEDAGOG_STORAGE_SWEEP`, the backfill and its flag; tests against the in-memory object store | 4 |
| 9 | The `pedagog` pass: archives, submissions, logs, results; skips `ingredients/`; Q12's per-key lock in the sweep and in `intake` and both submission paths, with interleaving tests | 4 |
| 10 | jobs' `/internal/storage/sweep`; the api's admin routes (report from the database, run-now passed to jobs); `hammer storage sweep`/`report`; friendly errors; tests | 3 |
| 11 | Checks: the sample `HEAD` check, jobs' staleness alert, `deleting` over a day | 1.5 |
| 12 | Garage bootstrap: the lifecycle rule on both buckets; #249's referenced-keys query narrowed to present rows (after #249 merges) | 1 |
| 13 | e2e on kind: delete an attempt's files as admin, sweep with a short grace, check its objects and record are gone and another student's shared file is not; an orphaned submission goes and a named one stays | 2.5 |
| 14 | ARCHITECTURE (Workspace Sessions: retention and the sweep; Disk; jobs' loops), SETUP (the setting, `report` → `on`, jobs sharing `garage-workspaces-key`) | 1.25 |
| 15 | `cargo xtask review` on kind, fixes | 1.5 |

- **About 31 agent hours** (was 23.5): +0.75 jobs reading the shared workspaces key, +1 admin delete's records, +4.5
  the `pedagog` bucket (4 the pass and its lock, 0.5 the store function), +0.5 the api-to-jobs
  admin route, +0.5 the e2e, +0.25 docs.

## Open questions

Each is worded so that "yes" accepts the recommendation.

- **Q1:** keep reference rows (`workspace_manifests` and `workspace_manifest_files`) rather
  than reading every used manifest on each run?
  - **Decided (2027-01-01):** yes, reference rows.
- **Q2:** run the sweep in the api (hourly, plus a daily orphan listing at 05:00 after the
  backup), with admin commands for a dry run and a report, rather than as a CronJob or in
  jobs?
  - **Decided (2027-01-01), changed:** in **jobs**, as a periodic tick like its other loops, with a
    Postgres claim and lock so replicas don't double-run, and its own Garage key for the
    workspaces bucket (Q17 later changed this: jobs shares the api's key). The admin report and dry run stay (the api's admin routes; a run is
    passed to jobs). See "Where it runs".
- **Q3:** a 6-hour grace for contents unused or freshly sent, and 7 days for objects no row
  names?
  - **Decided (2027-01-01):** yes, 6 h and 7 days.
- **Q4:** ship the first release in `report` mode (marks and logs, deletes nothing), and turn
  it `on` after a week of reports?
  - **Decided (2027-01-01):** yes, `report` first, `on` after a week.
- **Q5:** leave terminal records out of admin deletes for now, as #245 did, and file a
  separate issue on whether an admin delete should also remove the attempt's record (it may
  hold the same password, typed in a terminal)?
  - **Decided (2027-01-01), changed:** an admin delete of an attempt's files **always** deletes
    its terminal records too, under the same reason. The lost integrity evidence is
    accepted. No separate issue. See "Admin delete takes the terminal records too".
- **Q6:** abort incomplete multipart uploads with a Garage lifecycle rule (1 day), set by the
  bootstrap Job, rather than in our sweep?
  - **Decided (2027-01-01):** yes, the Garage lifecycle rule (1 day), set by the bootstrap Job.
- **Q7:** narrow #249's referenced-keys query to present rows (used, not `deleting`), and add
  terminal records to it?
  - **Decided (2027-01-01):** yes, narrow it to present rows. #249 already names terminal
    records (a93296b), so only the narrowing remains; it lands with the sweep, after #249
    merges.
- **Q8:** accept that a swept object's disk space comes back only after backups' `gone/`
  retention (about 14 nights), and track sizing in #244?
  - **Decided (2027-01-01):** yes; sizing in #244.
- **Q9:** keep the `pedagog` bucket (uploads, submissions, results) out of this sweep, as a
  separate issue if needed?
  - **Decided (2027-01-01), changed:** **include the `pedagog` bucket.** See "The `pedagog`
    bucket" and Q10–Q17.
- **Q10:** the same 7-day orphan grace for the `pedagog` bucket's archives, submissions and
  build logs?
  - **Decided (2027-01-01):** yes, 7 days.
- **Q11:** delete a run's `results.yaml` once its build or run isn't in flight and it's
  older than a day (no row ever names them)?
  - **Decided (2027-01-01):** yes, after a day.
- **Q12:** for archive and submission keys (content hashes, so they can recur), guard the
  delete with a per-key advisory lock: the sweep checks and deletes under it, and the
  writers `HEAD` under it in the transaction that records the row, putting the object again
  if it's gone? (One extra `HEAD` per upload and submission.)
  - **Decided (2027-01-01):** yes, the per-key lock; writers re-check and re-store.
- **Q13:** keep superseded uploads and old submissions (rows still name them), and leave any
  retention for them to a separate issue?
  - **Decided (2027-01-01):** yes, kept; retention is #285.
- **Q14:** leave `ingredients/` to jobs' existing `ingredients::sync` (unpinned and not in
  flight, every 10 minutes), and have the sweep skip the prefix?
  - **Decided (2027-01-01):** yes, skip `ingredients/`.
- **Q15:** put the same `AbortIncompleteMultipartUpload` rule (1 day) on the `pedagog`
  bucket, where ingredients are multipart uploads?
  - **Decided (2027-01-01):** yes, on both buckets.
- **Q16:** an admin delete still leaves the attempt's submissions (graded work, in
  `pedagog`), as #245 decided?
  - **Decided (2027-01-01):** yes, submissions stay.
- **Q17:** jobs' own workspaces key is a new Secret, `garage-jobs-workspaces-key`, read from
  `PEDAGOG_WORKSPACES_S3_*`, granted by the bootstrap like the other two?
  - **Decided (2027-01-01), changed:** **no separate key.** jobs' Deployment references the
    existing `garage-workspaces-key` Secret: one Secret to rotate, and Garage's permissions
    would be identical anyway. No fourth `grant`. See "Where it runs".

- **New dependencies:** none.
- **Reminder:** the FERPA notes are a summary, not legal advice. Check them with UF's
  information security office and the Registrar.
