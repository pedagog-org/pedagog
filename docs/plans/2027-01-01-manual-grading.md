# Manual grading: a rubric that staff score, and the page they do it on

- **Status:** draft for review. Nothing here is implemented in Pedagog.
- **What exists:** a prototype (`prototype/grading/rubric.py`), two rubrics (`prototype/grading/m1/rubric.yml`
  and the one in `prototype/grading/sorting/assignment.yml`), cases in `tests/rubric-cases.yaml`, and a
  working mockup of the page (`screens/5-milestone-staff.png`, `screens/source/Grading.dc.html`).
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
- Staff score each item by a level, or any number. They can write a comment, with saved ones to start from.

```yaml
scoring:
  manual:                   # or: manual: ./rubric.yml
    points: 30              # has to match the items below
    guidance: |             # staff only, Markdown; or: ./grading/overview.md
      Grade what the code does well **before** looking at the test results.
    items:
      - id: code
        name: Code quality
        points: 15          # optional on a group; checked if it's there
        show: [sorts.py]    # the files to open, for every item in the group
        items:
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
      - id: header          # an item can sit beside groups
        name: Name and sources at the top of the file
        points: 3           # no levels: 3, 0 or a typed score
      - id: compare
        name: Compares two algorithms
        extra_credit: 5     # only extra credit
```

## The format

**Entries.** An entry with `items` is a group, and anything else is an item. Groups can hold groups and
items, up to 8 deep, as parts of a test can.

| Field | On | |
| --- | --- | --- |
| `id`, `name` | Both | Required. An id is unique in its group and has no dots. The path `code.names` is what scores are saved under |
| `points` | Both | What it's out of. On a group and the whole rubric it's a check: the items have to add up to it |
| `extra_credit` | Item | Beyond `points`, or instead of it |
| `levels` | Item | Scores with a description |
| `guidance` | Both, and the rubric | For staff. Text, or a file that starts with `./` |
| `comments` | Item | Saved comments. `{name}` is a blank to fill in |
| `show` | Both, and the rubric | Files to open. An item's own replaces its group's |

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
- **No `levels`** gives two shortcuts, full and none. That covers yes-or-no items and plain scores.
- **Not graded isn't 0.** An item starts empty, and grading isn't finished until every item has a score.

**`show`**

- **Names and patterns:** `analysis.md`, `"*.py"`. A pattern that starts with `*` needs quotes.
- **`sorts.py::sort_by`** opens at that function. Lines differ between students, so there are no line
  numbers.
- **It's where to start, not a limit.** Graders can open any other file. Without `show`, they see them all.
- **Missing:** "Not submitted", or the top of the file with "`sort_by` not found".

**What's refused and what's a warning**

| Refused | Warning |
| --- | --- |
| An item with neither `points` nor `extra_credit` | The rubric has no `points`, so nothing checks its total |
| A group or total that doesn't add up | Scores that no level describes, at 0, at the top, or between levels that use symbols |
| A level above the most an item can earn | `levels` is there but empty |
| Two levels that claim the same scores | `show` names a file that no sample submission has |
| Levels, comments or extra credit on a group | |
| Guidance in a file that isn't there | |

## What students see

- **Names, points and levels,** and once graded, their scores and the comments sent to them.
- **Never `guidance`, `show`, or saved comments nobody sent.** The server leaves them out of every reply.
  Hiding them on the page isn't enough. `Rubric.for_students` in the prototype is the list of what goes.

## The page

It's the page with the panels: panels above or to the left, the rubric below or to the right.

**The rubric**

- **Folding:** everything is closed except the way to the item being graded. Opening another closes it.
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
| `Q`…, `A`…, `Z`… | Go one step in, a keyboard row for each step. At an item, the next row sets its level |
| The same key again | Fold it, or clear the level |
| `,` `.` | Previous and next item |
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

- **The rubric is part of the file, and its own version.** It's kept apart from the image, so changing only
  the rubric or its guidance doesn't rebuild, regrade, or mark results outdated.
  Dates, limits and policies are already edited online, without an upload (see map #286).
- **What's saved:** a score and comment per submission and item path, with who and when, and a row per
  submission that says whether it's a draft. Changes go in `submission_history`. Migration 0037, or 0038
  after panels.
  Panels claims 0037 too, and #263, the storage sweep and instructor authoring plan migrations as well
  (see map #286).
- **Checked by the server:** the path exists, and the score is from 0 to the most it can earn.
- **Totals:** tests plus staff, shown apart as well: "Tests 30 / 32 · Staff 8 / 8". Until staff are done,
  students see "Staff grading: not graded yet".
- **Files:** a viewer for text comes first, as plain text, read-only, from the stored submission.
  `show` picks the file. Images and PDFs can share what panels use.
- **hammer:** `hammer rubric check <file>`, and `hammer grade show|set` with the same permissions.
  `export.csv` gains the staff total, and each item with `?items`.

## Questions to answer first

- **Q1. May graders write?** Scoring is their job, but the roles table says they change nothing.
  They already regrade and submit for students (see What exists today, and map #286).
  **Default:** yes, scores and comments. The same question as Q5 in the panels plan.
- **Q2. What if another submission counts later?** The score was for the earlier one. **Default:** it stays
  there. The new one starts with those scores as a draft, and says where they came from.
- **Q3. Does `which_attempt_counts: highest` look at staff scores?** **Default:** no, only the tests. Staff
  grade the one that counts.
- **Q4. When do students see the rubric, and their scores?** **Default:** names, points and levels from the
  start, with a setting to hide them. Scores and comments on release. The first half was proposed and
  never answered.
- **Q5. The rubric changes after grading starts.** **Default:** a new description or guidance changes nothing.
  If an item is removed, or a score no longer fits, those submissions go back to draft and the page says
  why.
- **Q6. Points off for late work.** The pictures show "1 day late: 10% off", and nothing in the format says
  so. **Default:** show that it's late and take nothing off. Its own plan.
- **Q7. Two graders on one submission.** **Default:** the last save wins for each item, and the history has
  both. Averages and a second opinion are for later.
- **Q8. Functions in other languages.** `::` needs a parser. The prototype only ever found Python's.
  **Default:** Python first, and other files open at the top.
- **Q9. Can graders save their own comments?** Only the rubric's are in the mockup. **Default:** later.

Teams, and with them Adjust members, wait for the teams plan (Q3 in the panels plan). An assignment that's
only a rubric, like a presentation, waits for assignments with nothing to build (Q2 there).

## Risks

- **Guidance can give away answers.** A test should fail if a student's reply has any of it.
- **Comments are people's text in other people's browsers.** No HTML and no remote images, whatever
  renders them.
- **Typed scores drift apart between graders.** If half the class got a 4 on a 5, 3, 0 item, the rubric
  needs a level. Showing that per item is a good later step.
- **Size.** The page is staff only, but students download the staff pages too. See the 1 MB budget.

## Alternatives considered

- **Ranges with numbers,** `3 (1-4)`. Two more numbers to keep from overlapping whenever a level changes.
- **`>=3`.** YAML reads a leading `>` as the start of a text block.
- **`step`,** and refusing scores between levels. Graders always meet work the rubric didn't expect.
- **`levels: any`, `0+` or a separate kind for yes-or-no.** One rule covers them: no levels means full, none
  or a typed score.
- **Groups as headings with no points.** A group that checks its total catches a changed item.
- **"Best 2 of 3", or a cap on extra credit.** Wait for an assignment that needs one.
- **Brackets at the ends of a level's range** on the bar. One short tick says it with less.

## Steps

One PR each, in order. Ask before starting one.

1. **Read and check a rubric** (`feat/rubric-core`), with `hammer rubric check`.
   - **Tests:** every case in `tests/rubric-cases.yaml`.
2. **Save scores** (`feat/staff-scores`): the migration, endpoints, history, totals, the export. Needs Q1, Q2
   and Q5.
   - **Tests:** who can do what. Nothing staff-only in a student's reply. The migration down and up.
3. **The grading page** (`feat/web-grading`): the rubric, the bar, comments, keys, drafts.
   - **Tests:** each behavior under The page, by keyboard alone, and at phone width.
4. **What students see** (`feat/web-staff-scores`): the rubric, then scores and comments on release. Needs Q4.
5. **Files** (`feat/web-submission-files`): the viewer, then `show`, then functions in Python.
6. **Guidance as Markdown,** with the renderer that panels need (Q10 there). Plain text until then.
7. **Adjust members,** with teams.

Words for `GLOSSARY.md`: rubric, level, guidance, saved comment, staff score. "Rubric item" already means a
part of a test, so decide what to call each.

## Rollback

- **Step 1:** revert.
- **Step 2:** export first. The down migration drops staff scores. Test scores never depend on them.
- **Steps 3 to 6:** revert. Scores stay, and hammer still reads and sets them.
