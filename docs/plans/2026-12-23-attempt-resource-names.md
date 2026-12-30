# Names a database reset or restore can't hand to someone else (#261)

- **Status:** approved; every question is answered (Q1–Q6 on 2026-12-25, Q7 and Q8 on
  2026-12-29). Implementation has started.
- **Issue:** #261. On kind, after `cargo xtask review` started the database over, a new
  attempt mounted an earlier attempt's volume `ws-attempt-{id}` and showed its file.
- **Related:**
  - #249 (open): backups and restores. A restore rewinds every id sequence.
  - #246: a sweep of Garage objects that no row uses.
- **Wanted before the beta:** this is a privacy (FERPA) bug.

## Rationale

- **Ids restart.** Postgres hands out ids from sequences, and they go back when:
  - `cargo xtask review` drops `pedagog` (`crates/xtask/src/review.rs:795`), keeping Garage
    and the session volumes;
  - #249's restore runs `pg_restore`, which sets each sequence to its value in the backup;
  - Postgres's volume is lost and a backup is restored onto a new one.
- **Every id handed out after that moment is handed out again.** Anything named after one
  of those ids and still in Kubernetes or Garage then belongs to two rows.
- **Several of those names are read back by name, not through a row.** The volume was the
  case we saw. The inventory below finds three more that can show one person's data to
  another.

## Inventory

**Can read another's data (leaks):**

| Resource | Name or key | Made / read / deleted | A stale one |
| --- | --- | --- | --- |
| Session volume (PVC, no owner) | `ws-attempt-{attempt}` (`k8s/src/sessions.rs:158`; fallback `jobs/src/sessions.rs:364`; stored in `attempts.volume`) | Made by `Sessions::create` only if absent (`k8s/src/sessions.rs:767`); deleted by retention once the final copy is stored (`jobs/src/finals.rs`) | **Mounted.** The daemon refills only an empty volume, so the student sees the other attempt's files. The bug in #261. |
| Grading results | `results/grading/{run}/results.yaml` (`store/src/objects.rs:237`) | The pod uploads by presigned PUT (`jobs/src/grading.rs:55`); read at settle (`grading.rs:105`); **never deleted** | **Read** when the new run's pod ends without uploading (crash, timeout, out of memory): it gets the old run's score, results and feedback, another student's. No time limit. |
| Grading Job | `grade-{course}-{slug}-{run}` (`k8s/src/build.rs:133`), pods labelled `pedagog.io/run-id={run}` | `ensure_grading` skips if a Job of that name exists (`k8s/src/grade.rs:89`); Jobs stay 1 h after finishing (`k8s/src/validate.rs:43`) | **Adopted** for up to an hour: the new run never gets a Job of its own, and the watcher (`k8s/src/runs.rs:112`, by id) and the sweep (`jobs/src/runs.rs:60`) settle it from the old pod. A restore right after an upgrade, the upgrade backup's main use, is inside that hour. |
| Build logs | `logs/builds/{build}/{build,validation}.log.gz` (`objects.rs:232`) | Written by `build_logs::keep`; deleted after 180 days | **Served** to staff: `serve` reads the stored log before the row (`jobs/src/build_logs.rs:134`), so a reused build id shows another course's log, even in place of the live log while the new build runs. |

**Wrong results, staff-facing (integrity):**

| Resource | Name or key | A stale one |
| --- | --- | --- |
| Validation results | `results/{build}/results.yaml` (`objects.rs:242`), never deleted | Read when the new validation uploads nothing: a build is judged by another build's results. |
| Validation Job | `assignment-validate-{course}-{slug}-{build}` | Adopted for up to an hour, like grading. |

**Delays or clutter, not read:**

| Resource | Name or key | A stale one |
| --- | --- | --- |
| Final-copy Job and its token Secret | `ws-final-{attempt}`, labelled with the attempt id (`k8s/src/sessions.rs:432`) | `final_jobs()` returns its id, so the new attempt's final copy waits up to its 10 min TTL. Its token isn't in the restored database, so its copy is refused. |
| Terminal records | `terminal-records/{attempt}/{checkpoint,final}.json` (`objects.rs:226`), never deleted | Not read: the read goes through the `terminal_records` row (`api/src/records.rs:40`), and the first checkpoint overwrites it (as in #261's comment). It lingers, though, keyed to an id that now belongs to someone else. |
| Session pod, token Secret, Service, route | `ws-{session}`; the rest are owned by the pod | Not adopted: the controller deletes every session pod that isn't a live session's stored pod (`jobs/src/sessions.rs:191`). Creating over one gets a 409, which is retried (`k8s/src/lib.rs:27`). |

**Not affected (named by content, so the same name means the same bytes):** archives,
submissions, ingredients, workspace files and manifests (`objects.rs:197–221`), images
(`jobs/src/assignments.rs:80`), and build Jobs (`assignment-build-…-{image hash}`). The
daemon's `~/history/attempt-{n}` is an emptyDir, cleared when the daemon starts
(`daemon/src/history.rs:72`). Logins and daemon tokens are hashes in rows, so a restored
database just doesn't know the newer ones.

## What #249's restore does about it

- **Sequences:** rewound to the backup. Every id after the backup is reused.
- **Objects:** missing or changed objects in the backup's index are copied back. Objects
  newer than the backup are kept (the default, `--newer keep`) or deleted (`--newer delete`).
  - With `keep`: the newer `results/grading/*`, `logs/builds/*` and `terminal-records/*`
    stay at keys the next ids reuse.
  - With `delete`: they go, which helps, but nothing else is cleaned.
- **`--what database`:** objects aren't put back. The check only asks whether each key the
  database names exists (`referenced-keys.sql`). So `logs/builds/N/…`, overwritten after the
  backup by a later build N, passes the check, and build N then shows the other build's log.
- **Kubernetes:** untouched. Volumes of attempts made after the backup, and test-run Jobs
  (for up to an hour), stay.
- **A gap of its own:** `referenced-keys.sql` doesn't list `terminal_records.object`, so a
  restore doesn't check that terminal records are there.

So #249 doesn't make ids and objects consistent, and couldn't easily: it has no way to tell
an object made by row N before the backup from one made by row N after.

## Options

### A. A random uid on each row, in every name and key made from it (recommended)

- **What:** a `uid` column on `attempts`, `assignment_builds` and `grading_runs`: `u` plus 15
  random hex characters, a Postgres default (`gen_random_uuid()`), unique.
  - Volume `ws-{attempt uid}`. It's stored in `attempts.volume` as now; only the fallback
    changes.
  - Final-copy Job `ws-final-{attempt uid}`, labelled with the uid.
  - Grading and validation Jobs end in the run's or build's uid (the 12 characters the name
    has room for), with pods labelled `pedagog.io/run-uid`. The watcher and the sweep settle a
    run only when the label's uid is its row's.
  - Keys: `results/grading/{uid}/`, `results/{uid}/`, `logs/builds/{uid}/`,
    `terminal-records/{uid}/`.
  - Labels keep the numeric ids too, for `kubectl`.
- **Covers:** kind's reset, restores (all, database-only, objects-only), a lost Postgres
  volume, even two clusters sharing a bucket. Nothing to remember on any path.
- **Existing rows:** `uid = id::text`, so their names and keys don't change and no data
  moves. New uids start with `u`, so they never equal an old id.
- **Cost:** about 5–7 agent hours. One migration over three tables; store queries return the
  uid; names in `k8s`; the watcher's check; tests; the kind e2e's volume lookup
  (`e2e/tests/kind.rs:1219`); ARCHITECTURE.
- **Doesn't:** remove the orphans themselves (storage and retention, no longer leaks). See
  the cleanup below.
- **#249:** no change to the restore. `referenced-keys.sql` computes build-log keys from the
  uid. Whichever PR merges second updates it, and the store test (`the_backups_sql_names_…`)
  catches drift. `--newer keep` becomes safe as a default.
- **#246:** a sweep can only tell an orphan from its new owner's object if keys aren't
  reused. With id keys, the reused row names the orphan, so the sweep keeps it. A makes
  #246's sweep possible for these prefixes.

### B. A per-database instance id in every name

- **What:** a one-row table holding a random id made by the migration. Names become
  `ws-{instance}-attempt-{id}`, and keys are prefixed with it.
- **Covers:** kind's reset (a new database gets a new instance id).
- **Doesn't:** a restore brings back the backup's instance id. The restore would have to set
  a new one, and then every name computed from (instance, id) for the restored rows changes:
  build logs and results unless each row stores its key. That ends up as A with more steps.
- **Cost:** about 5 agent hours, plus a restore step in #249.

### C. Sequences set past every id used

- **What:** after a restore, set each sequence above the largest id the replaced database
  handed out. `restore.sh` reads `pedagog_replaced_*`'s sequences before the swap.
- **Covers:** #249's restore, cheaply (about 2 agent hours).
- **Doesn't:** kind's reset (the old database is dropped), or a lost Postgres volume, where
  the replaced database is gone but Garage and the volumes aren't. Those are the cases where
  a restore matters most. Every future way of starting the database over must remember it.

### D. Keep the names; detect and clean

- **What:**
  - Label each volume with its attempt's id and `created_at`. The controller refuses to mount
    one that doesn't match: the start fails, and an error is reported.
  - Delete a run's results key before presigning it.
  - Delete and recreate a Job whose labels don't match.
  - Serve a stored build log only if the row says one is stored.
  - Restore and review delete the volumes, Jobs and newer objects the restored database
    doesn't know.
- **Covers:** most cases, without a migration.
- **Doesn't:** objects can't carry labels, so each key's reader needs its own guard, and
  each new id-keyed resource needs one too. A refused volume leaves a student unable to start
  until an admin acts. Every reset path must clean up.
- **Cost:** about 6–8 agent hours, with more to keep in step later.

## Recommendation

- **A,** with three cheap pieces that are right anyway:
  - **Results objects go once their run is settled.** Their contents are in the row
    (`grading_runs.results`, `assignment_builds.results`), so nothing reads them after that.
    It also stops them piling up.
  - **A build's stored log is served only when its row says one is stored**
    (`build_log_lines` or `validation_log_lines`); otherwise the pod's log is served. This
    fixes the shadowing independently of names.
  - **Orphans are cleaned by #246's sweep,** not by restore. The sweep covers session
    volumes whose attempt uid no row has, and the uid-keyed prefixes, after a day's grace.
    Before a restore, #249 takes a backup, so a restore can still be undone.
- **Optional:** `cargo xtask review` deletes `ws-*` volumes and test-run Jobs when it starts
  the database over, so kind is tidy at once (about 0.5 agent hours).
- **Not changed:** session pods keep `ws-{session}`. The controller deletes any it doesn't
  know before reusing a name.

## Open questions

All answered. Each was worded so "yes" accepts.

1. Option A: a random uid on attempts, builds and grading runs, used in every volume, Job and
   object key made from them? **Yes** (2026-12-25).
2. Existing rows keep their names (uid = their id), and no data moves? **Yes** (2026-12-25).
3. Delete grading and validation results objects once their run is settled? **Yes**
   (2026-12-25).
4. Serve a build's stored log only when its row says one is stored? **Yes** (2026-12-25).
5. Clean orphaned session volumes and uid-keyed objects in #246's sweep (unknown to the
   database and over a day old), rather than in the restore? **Yes** (2026-12-25).
6. Have `cargo xtask review` also delete session volumes and test-run Jobs when it starts the
   database over? **Yes** (2026-12-25).
7. Leave session pods named `ws-{session}`? **Yes** (2026-12-29): they don't outlive their
   session, so only the storage needs ids that are never reused.
8. Add `terminal_records.object` to #249's `referenced-keys.sql` now? **Yes** (2026-12-29).

## Rollback

- **Revert the PR.** The down migration drops the `uid` columns.
- **Volumes keep working:** their names are stored in `attempts.volume`.
- **Terminal records keep working:** their keys are stored in `terminal_records.object`.
- **Build logs of builds made while it was in:** looked up by id again, so they aren't found
  (a 404 on the build page). Pre-beta, kind only.
- **Results objects:** read only at settle, so nothing is lost.
- **Collisions come back** with the revert.

## Steps

1. **Migration `0036_resource_uids`:** add `uid` to `attempts`, `assignment_builds` and
   `grading_runs`. Backfill `id::text`, then set the default, `NOT NULL` and `UNIQUE`.
   Regenerate `.sqlx` against a fresh migrated database.
2. **Store:** return the uid wherever the id feeds a name: sessions' `Context`/`Admitted`,
   `FinalDue`/`DoneVolume`, builds and runs. Add a test: rewind a sequence with `setval`,
   insert again, and the new row's uid differs.
3. **`k8s`:**
   - `volume_name(uid)` and `final_job_name(uid)`; final-copy labels carry the uid, and
     `final_jobs()` returns uids.
   - `JobKey::grading` and `JobKey::validation` take the uid.
   - A `pedagog.io/run-uid` label on test-run pods. `RunEnded` carries it.
   - Unit tests for each name.
4. **`jobs`:**
   - The session-pod fallback and `finals` use the uid.
   - The watcher and the sweep settle only on a matching uid. Test: a stale pod's ended event
     with another uid doesn't settle the run.
   - Results keys by uid, deleted after settle.
   - The build log is served stored-first only when the row says so.
5. **`store::objects` keys and `api/src/records.rs`:** by uid. Update the key tests.
6. **#249's `referenced-keys.sql`:** build logs by uid, plus `terminal_records.object`.
   Whichever PR merges second does it, and the store test guards it.
7. **e2e:** `kind.rs` reads the volume from the pod's spec, not `ws-attempt-{id}`. Add a check
   that a second attempt after a database reset gets an empty workspace (on a run of the
   kind e2e, not each PR).
8. **Docs:** ARCHITECTURE gets a short "names are never reused" rule (uid in names; content
   hashes; ids only in labels).
9. **If Q6:** review's database reset deletes `ws-*` PVCs and Jobs in the run namespace.
10. **If Q5:** add session volumes and the uid-keyed prefixes to #246's scope (a comment on
    #246).
