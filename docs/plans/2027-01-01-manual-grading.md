# Manual grading: a rubric that staff score, and the page they do it on

- **Status:** decided, except the parser for `show: file::function` (a dependency question, asked before
  step 5 starts). Q1 decided 2027-01-02 in #295, Q2–Q9 in #296, rubric paths in #290 (map #286); each
  is under its question. A rubric change is a normal upload, and there's no per-criterion visibility for
  now (#296 addenda, 2027-01-02). The rubric's lines are criteria (#302). Nothing here is implemented in
  Pedagog.
- **What exists:** a prototype (`prototype/grading/rubric.py`), two rubrics (`prototype/grading/m1/rubric.yml`
  and the one in `prototype/grading/sorting/assignment.yml`), cases in `tests/rubric-cases.yaml`, and a
  working mockup of the page (`screens/5-milestone-staff.png`, `screens/source/Grading.dc.html`). They stay
  as handed over, with the old spellings: rubric `items` (now `criteria`, #302) and dotted paths (now
  `/`, #290).
- **Checked against:** pedagog `13a11b7` (2027-01-01).
- **Rechecked against:** pedagog `c6f30a7` (2027-01-01) in #303. What main says otherwise is corrected in
  place and marked *(corrected in #303)* or *(added in #303)*; nothing else changed.
- **Handoff files:** `prototype/`, `tests/` and `screens/` are in
  [`2027-01-01-panels-handoff/`](2027-01-01-panels-handoff/).
- **Related:** `2027-01-01-validation-samples.md` (checks the tests' points, and moves `framework`),
  `2027-01-01-panels.md` (what sits beside the rubric), `2026-10-15-rubric-scoring-v2.md` (rubrics inside
  tests, which don't change).

## Summary

- An assignment can have a rubric that staff score. Its points are added to the tests'.
- Staff score each criterion by a level, or any number. They can write a comment, with saved ones to start from.

```yaml
scoring:
  manual:                   # or: manual: ./rubric.yml
    points: 30              # has to match the criteria below
    guidance: |             # staff only, Markdown; or: ./grading/overview.md
      Grade what the code does well **before** looking at the test results.
    criteria:
      - id: code
        name: Code quality
        points: 15          # optional on a group; checked if it's there
        show: [sorts.py]    # the files to open, for every criterion in the group
        criteria:
          - id: names
            name: Clear names
            points: 5
            levels:
              5: Every name says what it holds
              3+-: Some do
              0: Few or none do
            guidance: |
              Look for names that say what a value **is**, not `x1` or `tmp2`.
            comments:       # ready to insert, then edit. Students see what's sent
              - "`{name}` doesn't say what it holds. Try naming it after its contents."
      - id: header          # a criterion can sit beside groups
        name: Name and sources at the top of the file
        points: 3           # no levels: 3, 0 or a typed score
      - id: compare
        name: Compares two algorithms
        extra_credit: 5     # only extra credit
```

## The format

**Criteria** (#302). An entry with `criteria` is a group, and anything else is a single criterion. Groups
can hold groups and criteria, up to 8 deep, as parts of a test can.

| Field | On (a group, a single criterion, or both) | |
| --- | --- | --- |
| `id`, `name` | Both | Required. An id is unique in its group, and may have dots but not slashes (#290). The path `code/names` is what scores are saved under |
| `points` | Both | What it's out of. On a group and the whole rubric it's a check: the criteria in it have to add up to it |
| `extra_credit` | Single | Beyond `points`, or instead of it |
| `levels` | Single | Scores with a description |
| `guidance` | Both, and the rubric | For staff. Text, or a file that starts with `./` |
| `comments` | Single | Saved comments. `{name}` is a blank to fill in |
| `show` | Both, and the rubric | Files to open. A criterion's own replaces its group's |

**Levels.** A symbol says which scores around a level it also describes, up to the next level.

| Level | Describes |
| --- | --- |
| `5` | Only 5 |
| `5+` | 5 and the scores above it |
| `5-` | 5 and the scores under it |
| `5+-` | Both |

- **Levels are shortcuts, not limits.** A grader can always type any score, from 0 to `points` plus
  `extra_credit`. A level only decides which description goes with it.
- **With `10`, `5+-` and `0`,** a 0.5 and a 9.5 both read as the 5. With `5`, `3` and `0`, a 4 has no
  description, and the page suggests adding a comment. It's a suggestion, not a requirement.
- **No `levels`** gives two shortcuts, full and none. That covers yes-or-no criteria and plain scores.
- **Not graded isn't 0.** A criterion starts empty, and grading isn't finished until every criterion has a score.

**`show`**

- **Names and patterns:** `analysis.md`, `"*.py"`. A pattern that starts with `*` needs quotes.
- **`sorts.py::sort_by`** opens at that function. Lines differ between students, so there are no line
  numbers. Functions are found in Python, C, C++ and Rust (#296).
- **It's where to start, not a limit.** Graders can open any other file. Without `show`, they see them all.
- **Missing:** "Not submitted", or the top of the file with "`sort_by` not found". Files in other languages
  open at the top the same way.

**What's refused and what's a warning**

| Refused | Warning |
| --- | --- |
| A criterion with neither `points` nor `extra_credit` | The rubric has no `points`, so nothing checks its total |
| A group or total that doesn't add up | Scores that no level describes, at 0, at the top, or between levels that use symbols |
| A level above the most a criterion can earn | `levels` is there but empty |
| Two levels that claim the same scores | `show` names a file that no sample submission has |
| Levels, comments or extra credit on a group | |
| Guidance in a file that isn't there | |
| A rubric on an assignment whose `which_attempt_counts` isn't `latest`, at upload and when the policy is edited online (#296) | |

## What students see

- **The rubric's names, points and levels, always** (#296 Q4). Nothing hides them.
- **Their scores and the comments sent to them, on release** (#296). No per-criterion visibility for now
  (2027-01-02, addendum on #296).
- **"Staff grading: not graded yet"** until the submission's grading is finished (no longer a draft) and
  released.
- **Late work is shown as late,** with nothing taken off (#296 Q6).
- **Never `guidance`, `show`, or saved comments nobody sent.** The server leaves them out of every reply.
  Hiding them on the page isn't enough. `Rubric.for_students` in the prototype is the list of what goes.

## The page

It's the page with the panels: panels above or to the left, the rubric below or to the right.

**The rubric**

- **Folding:** everything is closed except the way to the criterion being graded. Opening another closes it.
  "Open all" and "Close all" are at the top left. After "Open all", each opens and closes by itself. Opening and closing slides, and the row that was
  clicked stays where it is.
- **Each row** shows its score, such as 16 / 34, and "2 to grade" or ✓.
- **The bar** has a circle for each level, with its score. Press anywhere, and a tick follows until you let
  go, with the score above it. It snaps to a level within 9 px, and to half points otherwise.
- **Between levels,** a short tick marks the level the score belongs to.
- **The box** beside it takes any score, and has a clear button. Out of range says "Enter a score from 0
  to 8."
- **Under it:** the level's description, "No description for this score", or "Not graded yet".

**Comments**

- `/` in an empty comment, or after a space, opens the saved ones. Typing searches, ↑ ↓ moves, Enter
  chooses, Esc or Backspace closes.
- A saved comment with blanks asks for each. Tab goes to the next one, and a blank used twice is filled
  once. Enter adds it on a new line after what's there. An empty blank is pointed out first.

**Keys**

| Keys | Do |
| --- | --- |
| `1` to `0` | Pick a section |
| `Q`…, `A`…, `Z`… | Go one step in, a keyboard row for each step. At a single criterion, the next row sets its level |
| The same key again | Fold it, or clear the level |
| `,` `.` | Previous and next criterion |
| `←` `→` | Half a point down and up |
| `/` | Saved comments |
| Ctrl or ⌘ and Enter | Leave the comment |
| `[` `]`, and with Shift | Previous and next, and the same among the ungraded |
| `Shift ?` | This list |

**Finishing**

- The bar at the bottom has the total and what's left. The button says "Save draft" until everything is
  graded, then "Save". Both go to the next one.
- **Adjust members** is for teams: a point up or down for one person, with a reset. Closed, it says who was
  changed and by how much.

**Not in the pictures yet:** `guidance`, and the files `show` opens.

## What exists today

- **Rubrics are only inside tests** (`@rubric_item`, parts). Staff can't score anything.
- **Graders "change nothing"** in ARCHITECTURE's roles table, but they already regrade a submission,
  submit for a student, and add time to, stop, resume, end and restart workspace sessions
  *(corrected in #303)*.
- **No way to look at a submission's files in the browser.** Staff download them.
- **No Markdown renderer.** Warnings are plain text with `` `code` `` spans (`components::Coded`).
- **Late is computed, never charged.** Nothing takes points off.
- **A change to the file is an upload,** which builds, and marks older results outdated. Dates, limits
  (`attempts`, `which_attempt_counts`, a workspace's keys), students' own policies and release are edited
  online, without a build *(corrected in #303)*.
- **`results release`** decides when students see `after_publish`.
- **`submission_history`** is the staff-only record of what was changed on a submission.
- **`export.csv`** has a row per member the toggles cover, with the four stage scores; `?tests` adds each
  test's points *(corrected in #303)*.
- **Migrations:** the latest on main is 0036 (`0036_resource_uids`) *(added in #303)*.

## Design

- **The rubric is part of the file, and a change to it is a normal upload** (#296; 2027-01-02, asked
  after #307). It builds like any change to `assignment.yml`. The range-change choices come before the
  build starts (see "Rubric changes after grading starts").
  Dates, limits and policies are already edited online, without an upload (see map #286).
- **What's saved:** a score and comment per submission and criterion path, with who and when, and a row per
  submission that says whether it's a draft. Changes go in `submission_history` (new kinds need the
  migration, since its `kind` has a CHECK list). In a migration; plans don't claim numbers, and each PR
  takes the next free one when it's rebased onto main just before merging (#309).
- **Checked by the server:** the path exists, and the score is from 0 to the most it can earn.
- **Who writes** (#295): instructors and graders write scores and comments, and every score and comment
  records who wrote it and when. Graders still don't change assignments, policies, release or members.
  Students see nothing until an instructor releases.
- **Draft state** (#296): per submission. A submission is a draft until every criterion is scored.
- **Two graders on one submission** (#296 Q7): the last save wins per criterion. The history keeps both, and
  the page shows who changed it last and what it was.
- **The submission that counts** (#296):
  - A rubric needs `which_attempt_counts: latest` (Q3). The combination is refused at upload and when
    the policy is edited online, with a friendly error ("a rubric needs `which_attempt_counts: latest`…
    help: use `latest`, or remove `scoring.manual`").
  - A later counting submission is graded from scratch, for now (Q2). The earlier submission keeps its
    scores.
- **Totals:** tests plus staff, shown apart as well: "Tests 30 / 32 · Staff 8 / 8". Until staff are done,
  students see "Staff grading: not graded yet". See "Export and results pages".
- **Late work** (#296 Q6): shown as late, with nothing taken off. Penalties get their own plan.
- **Files:** a viewer for text comes first, as plain text, read-only, from the stored submission.
  `show` picks the file. Images and PDFs can share what panels use.
- **hammer:** `hammer rubric check <file>`, and `hammer grade show|set` with the same permissions.

## Export and results pages (decided 2027-01-02, #308)

- **`export.csv`'s four stage columns stay test-only.** Staff scores get their own columns:

  ```
  …,everything (32),staff (18),staff_status,total (50),counted_at,…
  ```

  - `staff_status`: `not graded | draft | finished | released`.
  - `staff` is blank until staff grading is finished.
  - `total` = `everything` + `staff`, filled once staff grading is finished.
- **`?criteria`** adds a column per criterion (path and max, e.g. `code/names (5)`, `compare (+5)`), like
  `?tests`. Off by default.
- **Results pages:**
  - the staff list gets Staff (score with ✓, "draft (n to grade)", or —) and Total columns;
  - students see "Staff grading: not graded yet" until release, then Staff and Total.
- **An assignment with no environment** (#298) shows and exports staff columns only, with no test or
  stage columns.

## Rubric changes after grading starts (decided 2027-01-02, #296 Q5)

- **Wording and guidance edits change nothing.**
- **Removed criterion:** say so on each submission that had a score for it (`code/header` was removed; this
  submission had 3 / 3).
- **Added criterion:** say so; the submission has one more to grade.
- **Range change** (`points` or `extra_credit`): staff choose **per criterion**:
  - **Map:** a piecewise-linear map through three anchors (0, max and max + extra credit), each editable.
    A picture shows each old value → new value, extra credit included. Mapped scores stay exact, not
    rounded.
  - **Back to draft, flagged:** the submission reopens, with a marker on the criterion (`range changed 5 → 4:
    review`).
  - **Leave as is:** only when every score still fits the new range.
- **When:** a popup at upload, before the build starts (a rubric change is a normal upload, which
  builds; 2027-01-02, asked after #307). Cancelling it cancels the build.
  - **hammer:** a terminal prompt with the same choices and preview.
  - **A non-interactive run** is refused, with help to pass `--rubric-changes map|draft|leave`.

## Questions to answer first

All decided: Q1 on 2027-01-02 in #295, Q2–Q9 on 2027-01-02 in #296 (map #286).

- **Q1. May graders write?** Scoring is their job, but the roles table says they change nothing.
  They already regrade and submit for students (see What exists today, and map #286).
  **Default:** yes, scores and comments. The same question as Q5 in the panels plan.
  - **Decided (2027-01-02, #295):** yes, within grading. Graders write scores and comments. They still
    don't change assignments, policies, release or members, and students see no manual scores or
    comments until an instructor releases. Every score and comment records who wrote it and when.
    ARCHITECTURE's roles table lists only what graders already do; these join it when they ship.
    Rejected: a per-course switch; grader scores pending an instructor's approval.
- **Q2. What if another submission counts later?** The score was for the earlier one. **Default:** it stays
  there. The new one starts with those scores as a draft, and says where they came from.
  - **Decided (2027-01-02, #296), changed:** graded from scratch, for now. The earlier submission keeps
    its scores.
- **Q3. Does `which_attempt_counts: highest` look at staff scores?** **Default:** no, only the tests. Staff
  grade the one that counts.
  - **Decided (2027-01-02, #296), changed:** a rubric needs `which_attempt_counts: latest`. The
    combination is refused at upload and when the policy is edited online, with a friendly error.
- **Q4. When do students see the rubric, and their scores?** **Default:** names, points and levels from the
  start, with a setting to hide them. Scores and comments on release.
  - **Decided (2027-01-02, #296, revised by its addendum):** the rubric (names, points, levels) is always
    shown, with no option to hide it. Every manual score and comment appears on release. No per-criterion
    visibility for now. See "What students see".
- **Q5. The rubric changes after grading starts.** **Default:** a new description or guidance changes nothing.
  If a criterion is removed, or a score no longer fits, those submissions go back to draft and the page says
  why.
  - **Decided (2027-01-02, #296), changed:** see "Rubric changes after grading starts": removed and added
    criteria are reported; a range change is chosen per criterion (map, back to draft flagged, or leave as is),
    at upload, before the build starts.
- **Q6. Points off for late work.** The pictures show "1 day late: 10% off", and nothing in the format says
  so. **Default:** show that it's late and take nothing off. Its own plan.
  - **Decided (2027-01-02, #296):** yes. Penalties get their own plan.
- **Q7. Two graders on one submission.** **Default:** the last save wins for each criterion, and the history has
  both. Averages and a second opinion are for later.
  - **Decided (2027-01-02, #296):** yes. The page shows who changed it last and what it was.
- **Q8. Functions in other languages.** `::` needs a parser. The prototype only ever found Python's.
  **Default:** Python first, and other files open at the top.
  - **Decided (2027-01-02, #296), changed:** Python, C, C++ and Rust from the start. Other files open at
    the top with "`name` not found". The parser is a dependency question (for example tree-sitter and its
    grammars), to ask before the step starts.
- **Q9. Can graders save their own comments?** Only the rubric's are in the mockup. **Default:** later.
  - **Decided (2027-01-02, #296):** later.

Teams, and with them Adjust members, wait for the teams plan (Q3 in the panels plan). An assignment that's
only a rubric, like a presentation, is unblocked by #298: `environment` becomes optional, and with
`submission:` the files are stored and shown to staff, no tests run, and the score is the rubric's alone.

## Risks

- **Guidance can give away answers.** A test should fail if a student's reply has any of it.
- **Comments are people's text in other people's browsers.** No HTML and no remote images, whatever
  renders them.
- **Typed scores drift apart between graders.** If half the class got a 4 on a 5, 3, 0 criterion, the rubric
  needs a level. Showing that per criterion is a good later step.
- **Size.** The page is staff only, but students download the staff pages too. See the 1 MB budget.

## Alternatives considered

- **Ranges with numbers,** `3 (1-4)`. Two more numbers to keep from overlapping whenever a level changes.
- **`>=3`.** YAML reads a leading `>` as the start of a text block.
- **`step`,** and refusing scores between levels. Graders always meet work the rubric didn't expect.
- **`levels: any`, `0+` or a separate kind for yes-or-no.** One rule covers them: no levels means full, none
  or a typed score.
- **Groups as headings with no points.** A group that checks its total catches a changed criterion.
- **"Best 2 of 3", or a cap on extra credit.** Wait for an assignment that needs one.
- **Brackets at the ends of a level's range** on the bar. One short tick says it with less.
- **Per-criterion visibility, for later:** criteria and groups taking `visibility: { score, feedback }` as
  test parts do (`visible | hidden | after_end | after_publish`, tightening from group to single criterion, default
  `after_publish`), and `scoring.manual.visibility: { rubric: after_publish }` to hide the rubric. Not
  for now: the rubric is always shown and scores and comments appear on release (2027-01-02, addendum
  on #296).
- **Folding staff scores into `after_release` and `everything`; always including the criterion columns;
  a Staff column with no Total; empty test columns for assignments with no environment** (#308).
- **The rubric as its own version,** changed without a build, a regrade or outdated results. A rubric
  change is a normal upload instead (2027-01-02, asked after #307).

## Steps

One PR each, in order. Ask before starting one.

1. **Read and check a rubric** (`feat/rubric-core`), with `hammer rubric check`.
   - **Tests** (#310): inline Rust tests reading `crates/core/testdata/rubric/rubric-cases.yaml`, every
     case, switched to the new spellings (`criteria:`, `/` paths) as it's ported. The Python copies stay
     in the handoff as its record and never run in CI.
2. **Save scores, and the rubric in uploads** (`feat/staff-scores`): the migration, and the store test
   `migration_numbers_are_unique` if not already added (#309); endpoints, history, totals, the export's
   staff columns and `?criteria` (#308), the draft state, `scoring:` added to #278's known top-level keys (#294), and
   refusing a rubric without `which_attempt_counts: latest` (at upload and online). The rubric-change choices come with it (#296 Q5; 2027-01-02, asked after #307):
   the upload page's popup before the build starts (cancelling cancels the build), hammer's prompt, and
   the refusal of a non-interactive run with help for `--rubric-changes map|draft|leave`.
   - **Tests:** who can do what. Nothing staff-only in a student's reply. The migration down and up.
3. **The grading page** (`feat/web-grading`): the rubric, the bar, comments, keys, drafts.
   - **Tests:** each behavior under The page, by keyboard alone, and at phone width.
4. **What students see** (`feat/web-staff-scores`): the rubric, then scores and comments on release;
   the results pages' Staff and Total columns, staff only without an environment (#308).
5. **Files** (`feat/web-submission-files`): the viewer, then `show`, then functions in Python, C, C++ and
   Rust. Ask about the parser dependency before starting.
6. **Guidance as Markdown,** with the renderer that panels need (Q10 there). Plain text until then.
7. **Adjust members,** with teams.

Words for `GLOSSARY.md`, added with the step that ships each (#302):

- **Rubric:** the criteria course staff score by hand for an assignment, added to the tests' points.
- **Criterion:** one line of a rubric that staff score, or a group of them.
- Also level, guidance, saved comment and staff score. "Rubric item" stays pedagog-pytest's `@rubric_item`.

## Rollback

- **Step 1:** revert.
- **Step 2:** export first. The down migration drops staff scores. Test scores never depend on them.
- **Steps 3 to 6:** revert. Scores stay, and hammer still reads and sets them.
