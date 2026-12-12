# Web results: the staff results pages (web UI step 5)

Step 5 of `2026-10-20-web-ui-implementation.md`: the results table for an assignment, one student's results as staff see them, and the actions staff take there, in the web and in `hammer`.

- **How it was decided:** with the user on 2026-12-11 and 2026-12-12, through the wayfinder map [the staff results pages](https://github.com/pedagog-org/pedagog/issues/78).
- **Where the detail lives:** each decision below links the ticket that holds it.
- **Terms:** as defined in `GLOSSARY.md`.

## Rationale

- **Staff work through `hammer` today.** The api has the staff results list, one student's results, activate, submit-for and download, but most staff replies are untyped JSON, and the web app has no results pages.
- **Results disappear during a regrade.** The store shows a submission's newest run whatever its status, so results vanish while a regrade is queued. Nothing records whether results come from the current build.
- **Missing abilities:** staff can't regrade one submission, change a counted time, export results or download in bulk. There's no audit trail of what staff did to a student's submissions.
- **The bundle has no room:** the web bundle has 26 KB of headroom left, and these pages need about 90–135 KB.

## Decisions

### Results and builds
Detail: [Which results count when the build has changed](https://github.com/pedagog-org/pedagog/issues/82#issuecomment-7644127742) and [What a row shows while it regrades](https://github.com/pedagog-org/pedagog/issues/85).

- **Outdated results:**
  - results graded on any build other than the current one are **outdated**, even when that build's files are identical;
  - they keep counting until the submission is regraded;
  - only staff see the mark: table rows, the student page, `hammer`, and a count on the overview.
- **Forms that make a build current:**
  - the upload and make-current forms warn with a count when the regrade box is unticked;
  - "Regrade the N outdated" exists for all staff, with the Tell students choice;
  - it covers the same set as today's whole-assignment regrade.
- **A regrade that fails counts,** even when an older build gave a good score.
- **While a regrade is queued or running,** the submission has no score anywhere:
  - staff see "⟳ regrading (queued #n | grading)", and the student sees "Being regraded. Your results will be back shortly.";
  - averages skip those rows;
  - the export writes an empty score with status `grading`;
  - the staff student page keeps the earlier run readable below a banner.

  This narrows the outdated rule: outdated results count until a regrade is queued.

### Actions
- **Regrading one submission** ([ticket](https://github.com/pedagog-org/pedagog/issues/86)):
  - any staff, any submission, any time, on the current build;
  - Tell: never / if changed (default) / always;
  - it's queued at the priority of new submissions, ahead of batch regrades;
  - a queued run of the same submission in a batch is replaced, and the batch counts one fewer;
  - it's disabled while that submission is being graded.
- **Activation** ([ticket](https://github.com/pedagog-org/pedagog/issues/89)):
  - **on the current build:** one click with an Undo toast;
  - **outdated:** a popup first ("has to be regraded on build N", Tell choice); it counts at once and shows "regrading";
  - **Undo** restores what counted before, and drops the regrade if it hasn't started;
  - **a newer arrival ends any activation;**
  - **the student sees** "Staff chose this submission to count (…)", with no email;
  - **who:** all staff.
- **Submitting for a student** ([ticket](https://github.com/pedagog-org/pedagog/issues/83#issuecomment-7645222538)):
  - **what counts:** it always counts, through an activation when its counted time isn't the latest;
  - **Counts at:** now / their last time / a chosen past time;
  - **file rules:** the student's rules are checked in the browser, and a failed check offers "Send anyway", which skips required files and the assignment's size limit (the 50 MB platform cap stays);
  - **the student** sees only the history line;
  - **`hammer`:** `submit --skip-rules`.
- **Changing a counted time** ([ticket](https://github.com/pedagog-org/pedagog/issues/94)):
  - any staff, any past time;
  - the changed submission always counts;
  - Undo and "Back to when it arrived";
  - every change is kept in the History;
  - the student sees "Counted time changed by …";
  - no regrade.
- **History** ([ticket](https://github.com/pedagog-org/pedagog/issues/89)):
  - one staff-only audit log per student per assignment;
  - it covers arrivals (and who sent them), counted-time changes, activations (made, undone, ended by a newer arrival), and regrades (who, the Tell choice, the score before → after).

### Files
- **Downloads** ([ticket](https://github.com/pedagog-org/pedagog/issues/84)):
  - `.zip` for everyone, named `<assignment>-<email before @>-<counted time>.zip`;
  - the files as kept after the rules;
  - staff zips add `.pedagog/results.yaml` (none while grading or failed);
  - "Download all" streams one folder per email for the students the eye toggles include, with no index file, capped at about 2 GB.
- **CSV export** ([ticket](https://github.com/pedagog-org/pedagog/issues/90), with the `arrived_at` column from [Changing a submission's counted time](https://github.com/pedagog-org/pedagog/issues/94)):
  - **rows:** one per student the eye covers (search and filters are ignored);
  - **columns:**
    - `email, name, kind, status`;
    - the four stage scores with their maximum in the header;
    - `counted_at, arrived_at, late_minutes, submission, build, outdated, activated_by, sent_by, failure`;
  - **optional per-test points columns:** parts roll into their test, and the columns follow the current build;
  - **built by the api.**

### Pages
- **The Results tab** ([ticket](https://github.com/pedagog-org/pedagog/issues/87#issuecomment-7659979694); [prototype branch](https://github.com/pedagog-org/pedagog/tree/prototype/results-table/crates/web/prototypes/results-table)):
  - **Layout:**
    - grouped: Needs a look (Couldn't be graded / Outdated / Being graded), Graded, Not submitted, each collapsible and 50 at a time;
    - or one list;
    - a side peek on wide screens, or inline under the row on narrow ones.
  - **Toolbar:**
    - fuzzy search: words in any order, and one typo from four letters;
    - then borderless icons with hover boxes: view, sort (with reverse), score (default: everything), filter (late / activated / sent for them), the eye (dropped / staff), export, download.
  - **Rows:** name, email, badges on the right, and a plain bar with the chosen score.
  - **Peek:**
    - upload and download icons;
    - status;
    - the four stages;
    - what they missed;
    - "Open their results".
  - **Popups:** confirmations for regrading the outdated, Download all, and the export popup.
  - **States:** loading, nobody submitted, couldn't load.
  - **Getting there:** a Results tab beside Overview, and the overview's cards link to it with a filter applied.
  - **Paging:** each category shows 50 at a time; this replaces windowing.
- **One student's page** ([ticket](https://github.com/pedagog-org/pedagog/issues/88#issuecomment-7661555302); [prototype branch](https://github.com/pedagog-org/pedagog/tree/prototype/student-results/crates/web/prototypes/student-results)):
  - **Layout:** one column, up to 920 px.
  - **Header:**
    - a "Submission shown" dropdown;
    - icons for activate or go back, regrade…, change counted time…, download, and submit for them… (a popup);
    - the facts (counts at, arrived, sent by, late, files, build);
    - a collapsible score: the total, plus "★ Linh sees … now", opening to the four stages, with what was lost shown on hover.
  - **Tests:**
    - an open-all / close-all icon;
    - visibility labels with reasons;
    - a test opens only when it has parts, an error, printed output or a score trace;
    - the student's error, the raw error, the trace and the score trace (the last three staff only).
  - **Run details:** a collapsed card holding the test runner output and the grading log.
  - **History:** collapsed.
- **Live updates** ([ticket](https://github.com/pedagog-org/pedagog/issues/91)):
  - **new events:** "student changed" and "assignment changed";
  - **how pages update:** they collect events for about a second and refetch those students' rows (or the whole table past about 50 changed, or on `resync`);
  - **on screen:** rows update in place and move on a pause;
  - **students** get their own changes;
  - **`hammer`** gets no live view.
- **Bundle** ([ticket](https://github.com/pedagog-org/pedagog/issues/92)):
  - one app, with the first-load budget raised from 520 to **650 KB** gzipped;
  - `cargo xtask web-budget` warns instead of failing;
  - CI prints the size and its change from main on every run.

## Design

### Store (migrations 0019–0021)

- **0019 `submission_history`:**
  - columns: `id`, `assignment_id`, `user_id`, `submission_id` (null for assignment-wide entries), `at`, `actor_id` (null for the system), `kind`, `details` (JSONB);
  - `kind` is one of `arrived`, `retimed`, `activated`, `deactivated`, `activation_ended`, `regrade_requested`, `regraded`;
  - index on `(assignment_id, user_id, at DESC)`;
  - entries are written in the same transaction as the change they record. The one exception is `regraded`, which is written when the run finishes, with `before`, `after`, `build` and `tell`.
- **0020 `regrade_batches`** gains:
  - `scope`: `all`, `outdated` or `one`;
  - `requested_by`.
  - **A single regrade** is a batch of one at `SUBMISSION_PRIORITY`. Queuing it deletes any still-queued run of the same submission from another batch, in the same transaction, and decrements that batch's `runs`.
- **0021 triggers:**
  - `student` notices: on `submissions` insert and `counted_at` update, on `submission_activations` changes, and on `submission_history` insert;
  - `assignment` notices: on `assignments` changes to `current_build_id`, `released_at` or `date_overrides`;
  - both on the existing channel (`db::events::CHANNEL`). The existing `Current` change folds into `assignment`.
- **Rows shown:**
  - a submission's **shown run** is its newest run of any status, as today;
  - its **earlier run** is its newest finished run before that, so the staff page can show it below a regrading banner;
  - **outdated** means `shown_run.build_id != assignment.current_build_id` and the run isn't queued or grading.
- **Counted time changes:** `submissions.counted_at` is updated in place; the history entry keeps from → to. The arrival time is `created_at`, as today.
- **"Always counts"** for submit-for and counted-time changes goes through `db::activate`. Jobs activates in the intake transaction when the api passes `activate=<staff id>`.
- **No backfill:** existing submissions get no History rows. The page says "History starts on <migration date>."

### Jobs

- **Intake:**
  - `skip=required,size` skips those two checks; the platform cap and the other rules still apply;
  - the receipt lists what was skipped;
  - `activate=<id>` activates in the same transaction.
- **When a run finishes:**
  - it writes the `regraded` history entry for regrade runs, with the score before → after;
  - notices still go per the batch's `notify`.
- **Archives:** they become zip (the `zip` crate is already in jobs).
  - `GET /internal/submissions/{id}/archive?results=1` adds `.pedagog/results.yaml` when the shown run is graded.
  - `GET /internal/assignments/{id}/archive?users=…` streams the bulk zip.

### Typed api (core::api)

- **`GET …/assignments/{a}/results`:** returns `ResultsPage { rows, submitted, active, star: Stage, why, current_build, counts: { outdated, failed, busy, late, none } }`.
  - **Rows:**
    - `ResultRow { user, email, name, kind: Student | Dropped | Staff, submission: Option<i64>, counted_at, arrived_at, late_minutes: Option<i64>, state, build, outdated, stages: Option<[StageScore; 4]>, missed: Vec<Missed>, activated_by, sent_by }`;
    - `state` is `Graded`, `Failed { kind, reason }`, `Grading { queue }`, `Regrading { queue }` or `NotSubmitted`;
    - every roster member gets a row, including students with no submission; today's list returns only those with a counting submission.
  - **Filters:** `?users=1,2,3` (user ids, never emails in the URL) returns just those rows, and `?dropped&staff` adds those groups.
- **`GET …/results/{email}?submission=<id>`:** returns `StaffStudentPage`:
  - `{ student, kind, dates: StudentDates, submissions: Vec<SubmissionSummary>, counting, shown: SubmissionDetail }`;
  - `SubmissionDetail` carries the summary, files, size, last counted-time change, `run: Option<RunView>`, `earlier: Option<RunView>`, output and log tail;
  - `RunView` reuses the results component's types: staff get every part, with raw and student errors and traces.
- **`GET …/results/{email}/history`:** returns `Vec<HistoryEntry { at, actor, kind, submission, details }>`.
- **Actions:**
  - `POST /courses/{c}/submissions/{id}/regrade { tell }` → `Queued { run, position }`;
  - `POST …/assignments/{a}/regrade { scope: "outdated", tell }` → `{ runs }`;
  - `POST /courses/{c}/submissions/{id}/activate { tell }` → `Activated { previous: Option<i64>, regrade_run: Option<i64> }`;
  - `POST /courses/{c}/submissions/{id}/activate/undo { previous, regrade_run }`;
  - `PUT /courses/{c}/submissions/{id}/counted-at { at: <RFC 3339> | "arrived" }` → `Retimed { from, to, activated }`;
  - submit gains `?skip=required,size`.
- **Files:**
  - `GET /courses/{c}/submissions/{id}/download` returns the zip;
  - `GET …/assignments/{a}/download?dropped&staff` streams the bulk zip, and refuses up front past the cap;
  - `GET …/assignments/{a}/export.csv?dropped&staff&tests` streams the CSV.
- **Staff assignment reply:** it gains `submit_rules` (for the browser check), the outdated count, and `star`.

### hammer

- `regrade <assignment> (--for <email> [--submission <id>] | --outdated) [--tell never|changed|always] [--wait]`
- `retime <assignment> --for <email> [--submission <id>] --at <time|arrived>`
- `download <assignment> [--for <email>] [--submission <id>] [--all] [-o <dir>] [--extract]`
- `results export <assignment> [--dropped] [--staff] [--tests] [-o <file>|-]`
- `results history <assignment> --for <email>`
- `submit … --skip-rules`, and `submissions activate <id> [--clear] [--tell …]`
- `results list` and `results show` gain the outdated and regrading marks.

### Web

- **Results tab:** `staff/results.rs`, with the peek in `staff/peek.rs`.
  - It builds on shared pieces: the badge, the score bar, the icon button with hover box, the menu, the confirm popup and the fuzzy matcher, in `components/`.
  - **Fuzzy matching:** each typed word must be a substring of a name or email word, or one edit away (swapped letters count) from four letters on.
- **Student page:** `staff/student.rs`. It reuses `components/results.rs` (the nested parts) in a staff mode that shows every part, the visibility labels and the staff-only blocks.
- **Submit-for popup:** reuses the student form's file check (now public in `components/`) and the upload sender.
- **Live updates:**
  - extends `events.rs` with `student` and `assignment` events;
  - a one-second batch drives the row refetch;
  - a hover-aware "pending moves" set keeps rows in place until the pointer leaves the list.
- **Cache:** the table is a results-kind entry (the kept copy shows first, then refreshes); events keep it current.

### Room for steps 6 and 7

- **Names:**
  - rows carry `name` as one string today;
  - the table and the export take it through one `display_name` function and one sort key;
  - step 6 changes those two places and the export's name column (to family and given name).
- **Dates:**
  - lateness is computed by the api (`late_minutes`, `late`);
  - the student page's Due / Late until quick picks come from `StudentDates` in its reply;
  - step 7 changes only the api's dates.

## Alternatives considered

Each ticket holds its own rejected options. The ones that shaped the plan:

- **Outdated only when the files differ:** a second notion of "same build" to explain.
- **Keeping the last finished results during a regrade:** staff and students would see numbers about to change.
- **Activation that sticks after a newer submission:** it surprises a student who resubmits.
- **A results table with columns:**
  - variant A, the canvas's ledger: four stage columns and a page of 50;
  - variant B: one score column with a filter strip.

  Both lost to the grouped list with a peek.
- **A side column on the student page:** for submit-for and the submissions list. It lost to icons and a popup.
- **Exporting from the browser:** costs bundle and duplicates the work for `hammer`.
- **A separate staff web app, or lazy routes through cargo-leptos:** they keep staff code out of students' first load. Set aside; both are out of scope for this map.
- **Three big PRs,** or full vertical slices: rejected in favour of the split below.

## Open questions

- **The Undo endpoint's shape:** a dedicated `…/activate/undo` (above), or a generic "undo this History entry" for activations and counted-time changes.
- **History for whole-assignment regrades:** about 600 rows per batch. Fine for Postgres; the student page shows only that student's rows.
- **The bulk download cap:** 2 GB, and whether to count it before streaming (needs every submission's size) or stop mid-stream. The plan counts it first, from stored sizes.
- **The test helper's student errors show the test's file, line and calling line.** The user is fine with that for now. It belongs to the `python-pytest` repo, not this plan.

## Rollback

- **PR 1:**
  - migration 0020's down drops the new columns;
  - single regrades and regrading the outdated go away;
  - rows go back to showing the newest run as before.
- **PR 2:**
  - 0019's down drops `submission_history`;
  - `--skip-rules`, counted-time changes and activation's Tell go with the code;
  - activations already made stay valid rows.
- **PR 3:** reverting brings back `.tgz` for single downloads and removes bulk download and export. No data changes.
- **PR 4:** 0021's down drops the triggers; pages fall back to the run events and polling.
- **PRs 5–7:** web-only.
  - Reverting a page removes it; the api stays.
  - The budget change reverts with PR 5.

## Steps (PRs)

Stacked, each shippable on its own, in this order ([ticket](https://github.com/pedagog-org/pedagog/issues/93)). The web PRs can start once PRs 1 and 2 merge; PRs 3 and 4 can be built alongside them. Each updates `docs/ARCHITECTURE.md` for what it ships.

1. **Outdated and regrades** (`feat/outdated-and-regrades`):
   - **store:** 0020; shown run, earlier run and outdated in the results queries; single regrades replacing a queued batch run;
   - **jobs:** the priorities;
   - **api:** typed `ResultsPage` (every roster member, `?users=`, `?dropped&staff`), `StaffStudentPage` (with `earlier`), regrade one, regrade the outdated, and the outdated count in the staff assignment reply;
   - **forms:** the upload and make-current forms' outdated warning (api and `hammer`);
   - **`hammer`:** `regrade`, and the marks in `results list/show`;
   - **tests:**
     - store tests for outdated (identical rebuild, make-current without regrade), a batch run replaced by a single one, and the shown and earlier runs;
     - api tests for the typed replies and permissions (graders allowed);
     - kind e2e: upload a new build without regrade → the row is outdated → regrade one → a fresh score.
2. **Counted time, submit-for, History and activation** (`feat/history-and-counted-time`):
   - **store:** 0019, history writes in every action's transaction;
   - **jobs:** `skip=` and `activate=` in intake, and the `regraded` entry;
   - **api:** counted-at change, activate with Tell, Undo (dropping a queued regrade), history, `?skip=` on submit, submit-for always counting;
   - **student page:** "Staff chose this submission to count" and "Counted time changed by …";
   - **`hammer`:** `retime`, `results history`, `submit --skip-rules`, `submissions activate --tell`;
   - **tests:**
     - store tests: an earlier counted time still counts through activation; a newer arrival ends it and writes `activation_ended`;
     - api tests: Undo drops a queued regrade but not a running one;
     - jobs tests: skip rules (missing a required file, over size, the platform cap still refuses);
     - kind e2e: submit for a student at a past time → it counts on time → the History shows it.
3. **Downloads and the CSV export** (`feat/downloads-and-export`):
   - **jobs:** zip archives, `results.yaml` for staff, streamed bulk zip;
   - **api:** single and bulk download, the cap, `export.csv` with `?tests`;
   - **student page:** the student assignment page's download becomes `.zip`;
   - **`hammer`:** `download`, `results export`;
   - **tests:**
     - jobs tests: zip contents, no `results.yaml` while grading or failed or for students;
     - api tests: CSV columns and quoting, per-test columns follow the current build, eye toggles;
     - kind e2e: `hammer download --all --extract` and `results export --tests` match the class.
4. **Events** (`feat/student-events`):
   - **store:** 0021;
   - **api:** `student` and `assignment` events per viewer (staff all; a student only their own, never History);
   - **tests:**
     - api tests: event filtering per viewer;
     - store tests: every change kind notifies once;
     - kind e2e: an activation by one staff session reaches another's stream.
5. **Web: the Results tab** (`feat/web-results-table`):
   - **page:** the tab, table, peek, toolbar, menus, popups and states as prototyped, plus the overview cards' links;
   - **shared components:** badge, score bar, icon button, menu, confirm popup, fuzzy matcher;
   - **budget:** raised to 650 KB with CI warnings and size reporting (`cargo xtask web-budget`, the CI summary); `docs/SETUP.md` and `docs/ARCHITECTURE.md` budget lines;
   - **tests:**
     - wasm component tests: grouping, sort, score choice, filters, the eye, fuzzy search cases ("acosta farah", "acsota"), the narrow-width inline peek;
     - kind e2e: the browser opens Results, filters late, opens the peek.
6. **Web: one student's page** (`feat/web-student-results`):
   - **page:** as prototyped, with the staff mode of the results component, every popup (submit-for with the file check, change counted time, regrade, outdated activation) and History;
   - **tests:**
     - wasm component tests: tests open only with content, open-all / close-all, visibility labels, the submit-for popup's checks and quick picks;
     - kind e2e: activate an earlier submission from the browser → Undo → change a counted time → History lists both.
7. **Web: live updates** (`feat/web-results-live`):
   - **behaviour:** the one-second batch, row refetch, whole-table refetch past about 50 or on `resync`, hover-aware moves, peek and banner updates in place, and the student page's own updates;
   - **tests:**
     - wasm tests: batching and the threshold, pending moves held while hovered;
     - kind e2e: a regrade finishing flips a row from regrading to graded without a reload.

## Docs this PR changes

- **This plan.**
- **`GLOSSARY.md`** (new): build, current build, regrade, outdated, counting submission, activation, counted time, arrival time.
- **`docs/plans/2026-10-20-web-ui-implementation.md`:**
  - the results table line goes from windowing to paging 50 at a time per category;
  - the budget line notes 650 KB (both point here);
  - step 5 points at this plan.
