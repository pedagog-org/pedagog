# What the Results artboards show

Research for issue #79 (part of the map #78, the staff results pages, web UI step 5).
Read on 2026-12-11 at commit `b6c31a2`.

## Answer in short

- **The artboards could not be read.** The Claude Design canvas "Pedagog Web UI"
  (https://claude.ai/artifact/JmS1XRZtxER6hEfNSN6mXH) belongs to a different claude.ai
  organization than the one this session is signed in to. Both the read and the file
  listing were refused; nothing was read. The listing of this session's own artifacts
  is empty, so no copy was found there.
- So **every artboard asked about is "not found (canvas unreadable)"**: the staff
  results table, one student's results for staff, the activate dialog, submit for a
  student, and their empty, loading, error, couldn't-be-graded, regrading, dropped and
  staff-submission states. No artboard name, column header, badge wording or dialog
  wording from the canvas is recorded here, because none was seen.
- **Differences between the artboards and the brief: not determined.**
- What this file does give, each from a source that was read:
  - what the brief asks for on these pages (§6.11, §6.12, §7, §10.4, and the parts of
    §8, §11, §12 and the appendices they lean on);
  - where later plans already changed the brief for these pages;
  - the traces of the canvas kept in the repo (`pedagog.css`, artboard names in the
    step 3 and step 4 plans);
  - what the api supplies today and what it lacks, measured against the **brief**
    (not the artboards).
- To finish this ticket someone signed in to the canvas's organization has to read the
  artboards (or export them into the repo). A checklist is at the end.

## Sources

| Source | Read? |
| --- | --- |
| The canvas (the artifact above) | **No**: "this Artifact is in another of the user's organizations, or one they are no longer part of, not the one this session is signed in to" |
| `docs/design/web-ui-brief.md` | Yes |
| `docs/plans/2026-10-20-web-ui-implementation.md` | Yes |
| `docs/plans/2026-10-20-web-student-pages.md`, `docs/plans/2026-10-22-web-staff-assignment.md` (first lines: artboard names) | Yes |
| `crates/web/style/pedagog.css` (the canvas's stylesheet, as delivered) | Yes |
| `crates/api/src/results.rs`, `crates/api/src/submissions.rs`, `crates/api/src/http.rs`, `crates/api/src/events.rs` | Yes |
| `crates/core/src/api.rs`, `crates/core/src/view.rs`, `crates/core/src/recipe/policy.rs` | Yes |
| `crates/store/src/db/submissions.rs` (`counting`, `activate`, `deactivate`) | Yes |

## The artboards

| Asked for | Artboard name | What it shows |
| --- | --- | --- |
| Staff results table | not found (canvas unreadable) | not seen |
| One student's results for staff | not found (canvas unreadable) | not seen |
| Activate dialog or control ("make this submission count" / "go back to the latest") | not found (canvas unreadable) | not seen |
| Submit for a student | not found (canvas unreadable) | not seen |
| Empty, loading, error states | not found (canvas unreadable) | not seen |
| Couldn't be graded, regrading | not found (canvas unreadable) | not seen |
| Dropped students, staff submissions | not found (canvas unreadable) | not seen |

- The repo names no artboard for these pages. The names it does record are for other
  steps:
  - step 3 (`2026-10-20-web-student-pages.md`): Home (student), Assignments (student),
    AssignmentStudent (graded, selected, refused, grading, error), StudentResults, the
    phone variants, Flow 1;
  - step 4 (`2026-10-22-web-staff-assignment.md`): AssignmentStaff, Assignments
    (instructor, grader), Upload (form, refused, progress), Build (validation-failed,
    passed, build-failed), Home (staff), Flow 2 (upload, build).
- The brief's third key flow (§10.4) is "grader finds a student → activates an earlier
  submission". By the pattern above its artboards may be called "Flow 3"; that name is
  a guess and was not seen.
- `StudentResults` is listed among the step 3 (student pages) artboards. Whether it
  shows a student's own results or the staff view of a student is not known from the
  repo.

## What the brief asks for

### Results table (§6.11)

- **Rows:** one per student who submitted; "600+ rows; must sort, search and scan
  fast".
- **Count:** `submitted` of `students` active.
- **Sort:** by name (the only order named).
- **Search:** by name or email.
- **Toggles:** include dropped students; include staff submissions.
- **Columns:**
  - name;
  - email;
  - the submission that counts, and "chosen by …" if activated;
  - late (a duration);
  - status: queued / grading / graded / couldn't be graded + kind;
  - four cumulative score columns: **visible now**, **after the deadline**, **after
    release**, **everything (incl. hidden)**, each as score/total and tests passed.
- **Star:** a ★ on the column students see right now (`student_stage`); the header
  says why ("results aren't released; the deadline has passed").
- **Row action:** the row opens the student's results (§6.12).
- **Toolbar:** room for a CSV export ("planned").
- **Empty, loading, error:** nothing specific to this page; §7 applies (below).

### A student's results for staff (§6.12)

- **Header:** student; the submission shown (default: the one that counts); counted
  at; arrived at; submitted by; late; a picker of their other submissions.
- **Everything, including what students can't see:**
  - score per stage (the same four columns);
  - the run's own output (`run_output`) and, if it errored, its kind, error and log
    tail;
  - per test: status, points, rubric items with steps, feedback, stdout, error and the
    **trace** (staff-only), each part labelled with whether the student sees it now
    and why;
  - "the student is told: some tests are hidden until …".
- **Actions:**
  - **Make this submission count** ("it counts until the student submits something
    newer") / **Go back to the latest**;
  - **Submit for this student:** files as in §6.4, plus **counts at**: now / their
    last submission's time / a chosen time; "the student sees who submitted it".
- **Submissions list:** each with time, late, status, score, counts, submitted by.
- The brief gives no dialog wording for activating. Its list of actions that confirm
  (§3) does not include activating or submitting for a student.

### States (§7)

- **Loading:** skeletons for tables; no layout jump.
- **Empty:** with the next step. The brief's examples are for assignments; it gives no
  empty text for the results table or for a student with no submissions.
- **Waiting:** queued with position, building, validating, grading; live.
- **Couldn't be graded:** a plain sentence first; details (staff only) expandable.
- **Refused:** the api's sentence inline next to the action.
- **Permission denied:** the api's sentence, with a way back.
- **Not found / renamed:** "no course X (renamed to Y on …)" with a link.
- **Session expired:** log in again, then return.
- **Offline:** "the grading service is unreachable" and retry.
- **Long content:** scrollable, copyable monospace blocks with a size cap and "show
  all".

### Deliverables and components (§10.4, §8)

- §10.4: the flow "grader finds a student → activates an earlier submission", end to
  end.
- §8 components these pages use: data table (sticky header, sort, search, filters,
  paging, row actions, 600+ rows); status badges (run, late, counts, staff, dropped);
  score display (s/t, per stage, star for "students see"); test result row with
  expandable parts; confirm dialog; toast; empty states; code/log block.
- §11 lists the CSV export as "assumed here, not in the api yet"; §12 puts "grade
  export and download" out of scope "(leave toolbar room)".

## Where later plans already changed the brief for these pages

From `2026-10-20-web-ui-implementation.md`:

- **No paging:** every student who submitted comes in one request; sort, search and
  toggles run in the browser; only visible rows are rendered (windowing). §8 lists
  paging.
- **Routes:** `/courses/{c}/assignments/{a}/results` and `…/results/{email}`; filters,
  search and the selected submission in the query string. No course-level "Results"
  nav item (§5 lists one for graders).
- **Names:** staff tables sort by family then given name (step 6; the map leaves it
  out of step 5).
- **Per-student dates:** the table's columns and ★ use each row's own dates, with rows
  marked "own dates" (step 7; out of step 5).
- **No Visibility page** (step 8's note): visibility comes only from the tests. The
  per-part "shown now and why" labels of §6.12 remain.
- The plan calls the design "done" and says it has "a few features beyond" the brief;
  the ones it lists that touch these pages are the two above (names, own dates).

## Traces of the canvas in the repo

These show which components the design system has. They do not show what any artboard
contains.

- `crates/web/style/pedagog.css` ("From the Claude Design canvas"; delivered minus
  canvas-only rules):
  - **Table:** `.toolbar` with `.search`; `.table-wrap` (`.tall`: max height 980px);
    `.dt` with sticky `th`; `.sortbtn` with an arrow (`.sa`, `.sa.on`) and `aria-sort`;
    `.num` right-aligned tabular numbers; `a.rowlink`; `tr.is-selected`; `.pager`.
  - **Star column:** `.dt th.star` (accent background and text) and `.dt td.star`
    (a tinted column); `.dt .grp th` (a grouped header row).
  - **Dropped:** `.dt tr.is-dropped td` (muted text).
  - **Score cell:** `.tally` (a right-aligned two-line cell) with `.sub` (a smaller
    second line).
  - **Stage cards:** `.stages` (a row of cards) of `.stage`, `.stage.is-star`, `.sv`
    (the value).
  - **Badges and chips:** `.badge` with `.b-pass`, `.b-fail`, `.b-warn`, `.b-info`,
    `.b-staff`, `.b-accent`, `.b-outline`; `.chip-staff` and role chips; `.live-dot`.
  - **Per-part visibility:** `.vcell`, `.vval`, `.vnow.yes` / `.vnow.no`, `.vlayer`.
  - **Overlays:** `.backdrop`, `.dialog` (`.dialog-h`, `.dialog-b`, `.dialog-f`),
    `.bullets`, `.toast`, `.tooltip`, `.menu`.
  - **States:** `.empty` with `.empty-ic`; `.sk` (skeleton bar).
- The stylesheet holds no wording (no header text, badge text or dialog text).

## What the api supplies today

### The table: `GET /api/courses/{c}/assignments/{slug}/results`

- Query: `search` (part of a name or email), `dropped`, `staff`.
- Reply (untyped `json!`): `rows`, `submitted`, `students`, `student_stage`
  (`visible`, `after_deadline` or `after_release`).
- Each row: `email`, `name`, `role`, `dropped`, `submission` (its id), `activated_by`,
  `late` (a spoken duration; never for a staff submission), `status` (`queued`,
  `grading`, `graded`, `error`; null without a run), `error_kind`, and `stages` (null
  until results exist): four of `{stage, score, total, passed, tests, student_sees}`.
- Sorted by name then email, unnamed rows last.
- For instructors and graders (`Need::See`).

### One student: `GET …/results/{email-or-name}` (`?submission=`)

- Several matches: `{matches: [{email, name, role}], more}`. None: 404 "no member of
  {course} matches …". No submissions: 404 "no submissions yet".
- Reply (untyped): `email`, `name`, `submission`, `counts`, `activated_by`,
  `counted_at`, `created_at`, `submitted_by`, `late`, `run` (`id`, `status`,
  `error_kind`, `error`, `problems`, `log_tail`), `run_output`,
  `run_output_sanitized`, `warnings`, `stages`, `student_is_told`, and `tests`: each
  with `name`, `node`, `id`, `status`, `score`, `max`, `visibility` (per part: `value`,
  `shown`, `why`), `items`, `feedback`, `stdout`, `error`, `trace`,
  `error_sanitized`, `students_get` (`raw` or `sanitized`).
- The `why` sentences: "always shown", "never shown to students", "shown: results are
  released", "shown: the assignment ended at …", "not yet: until the end (…) or
  release", "not yet: no end date, so only on release", "not yet: until results are
  released".

### Around them

- **A student's submissions:** `GET …/submissions?for=email` → typed `SubmissionRow`:
  `id`, `counted_at`, `late`, `submitted_by`, `staff`, `status`, `counts`,
  `activated_by`, `shown`, `files`, `size_bytes`, and for staff `created_at`, `score`,
  `total`.
- **One submission:** `GET /api/courses/{c}/submissions/{id}` → receipt and every run
  (`reason`, `status`, `queue_position`; staff also `build_id`, `score`, `total`,
  `problems`, `error`, `log_tail`, `changes`, `results`).
- **Activate:** `POST …/submissions/{id}/activate` → `{submission, for}`; `DELETE` →
  `{cleared, for}`. Course staff only ("only course staff can do that"). An activation
  lapses when a newer submission arrives.
- **Submit for a student:** `POST …/submissions?for=email&at=now|last|<RFC 3339>` →
  typed `SubmitReply`. Refusals: "only course staff can submit for someone else",
  "{email} isn't a student of {course}", "{email} has no earlier submission to take
  the time from", "{t} is in the future", "{slug} has no usable build yet", "the
  grading service is unreachable". The dates window is not checked for a submission
  sent for a student.
- **Download:** `GET …/submissions/{id}/download` → a `.tgz` named
  `{slug}-{date}-{time}.tgz`.
- **Live:** the assignment's event stream gives staff every run's `submission`,
  `student` (email), `status`, `score`, `total`.

## What the brief asks for that the api cannot supply today

Measured against the brief, since the artboards were not seen. An artboard may ask for
more.

- **Typed replies.** The table, the student's results, activate and deactivate are
  untyped `json!`; `core::api` has no struct for them. The web UI plan requires typed
  views.
- **The star's reason.** The table reply has `student_stage` but no sentence ("results
  aren't released; the deadline has passed") and no `released_at`, end date or
  "ended" flag to build one from. The staff assignment page has `released_at` and the
  dates.
- **The submission that counts, as more than an id.** A row has `submission` only: no
  `counted_at`, no arrival time, no `submitted_by`, no count of the student's
  submissions.
- **Queue position** for a queued row, and in the student's results reply (it is in
  `GET …/submissions/{id}` and in `my-results` only).
- **A student's page in one request.** The header's picker and the Submissions list
  need a second request (`…/submissions?for=`). The results reply also lacks the
  student's `role`, whether they are dropped, and whether the submission is a staff
  submission.
- **The run's build.** Neither results reply names the run's `build_id`, its `reason`
  (first run or regrade) or whether it is from the current build; the map's starting
  facts say nothing records the last one.
- **Regrading.** Both replies show a submission's newest run whatever its status, so a
  queued regrade replaces the earlier results; there is no "regrading" marker with
  the earlier score beside it.
- **Students who haven't submitted.** They are counted (`students` minus `submitted`)
  but not listed. The brief asks only for those who submitted.
- **CSV export:** no endpoint (the brief's §11 says so).
- **Regrade one submission:** no endpoint. The brief does not ask for it; the map
  does.
- **The event stream** carries one overall score per run, not the four stage tallies,
  so a live row has to be refetched to fill its columns.

## To finish this ticket

Someone signed in to the canvas's organization should record, per artboard and by its
name in the canvas:

- the table's column headers in order, and what each score cell's two lines are;
- which columns sort, and the default order;
- the toolbar: search placeholder, the two toggles' labels, any other filter, the
  export button;
- how the ★ column is marked and the header's "why" wording;
- every badge and its wording (status, late, counts, "chosen by …", staff, dropped,
  "own dates");
- the student page's header fields, the submission picker, the stage cards, the
  per-part "student sees" labels, the Submissions list's columns;
- the activate and "go back to the latest" dialogs' full wording and buttons, and
  whether they confirm;
- the submit-for-a-student form: the "counts at" choices and wording;
- the empty, loading, error, couldn't-be-graded and regrading states;
- anything shown that the lists above say the api cannot supply.
