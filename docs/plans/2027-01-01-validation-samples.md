# Validation samples: submissions that check an assignment's tests

- **Status:** draft for review. Nothing here is implemented in Pedagog.
- **What exists:** a prototype (`prototype/grading/samples.py`) and a complete example
  (`prototype/grading/sorting/`). `tests/samples-cases.yaml` has the cases, judged on results that
  pedagog-pytest really gave (`tests/results/`).
- **Checked against:** pedagog `13a11b7` (2027-01-01).
- **Rechecked against:** pedagog `c6f30a7` (2027-01-01) in #303. What main says otherwise is corrected in
  place and marked *(corrected in #303)* or *(added in #303)*; nothing else changed.
- **Handoff files:** `prototype/`, `tests/` and `screens/` are in
  [`2027-01-01-panels-handoff/`](2027-01-01-panels-handoff/).
- **Related:** `2026-10-14-assignment-builds.md` (validation today), `2026-10-31-nested-feedback.md`
  (rubric parts), `2026-12-29-instructor-authoring.md` (local validation).

## Summary

An upload runs the tests on more than the reference solution. The author lists sample submissions,
and what each should get. If one doesn't, the build fails and the current version stays live.

```yaml
# Leave `validation` out to run ./solution/ and expect everything to pass.
validation:
  - path: ./solution/                     # no extra credit
    expect: pass
    score: 100/100

  - path: ./samples/with-counted-extra/   # extra credit that counts toward the total once tried
    expect: pass
    score: 110/110

  - path: ./samples/with-bonus/           # extra credit on top of the total
    expect: pass
    score: 105/100

  - path: ./samples/broken-extra/         # tries the counted extra credit and gets it wrong
    expect: pass
    except: [key]
    score: 100/110

  - path: ./starter/
    expect: { sort: fail }
    unlisted: ignore                      # default: error

  - path: ./samples/syntax-error/
    expect: cannot_run
```

## The format

| Field | Values | Default |
| --- | --- | --- |
| `path` | A folder in the assignment | Required |
| `expect` | `pass`, `fail`, `cannot_run`, or a result for each test | `pass` |
| `except` | Tests or parts that do the opposite. Only with `pass` or `fail` | None |
| `score` | `<score>/<total>`, tests only | Not checked |
| `unlisted` | `error` or `ignore`. Only with a result for each test | `error` |

**What results mean**

- **`pass`** on a test or part: everything inside it passes. Extra credit nobody tried isn't a failure,
  which is how pedagog-pytest already sets a test's status.
- **`fail`**: at least one thing inside it fails.
- **A skipped test** is neither, so it always fails validation. That's already the rule for the solution.
- **`cannot_run`**: the tests couldn't run, such as with a syntax error. It can't have a `score`.

**Naming tests and parts**

- **Dots go into parts:** `cramer.two.shape`. It stops at rubric parts, not single checks.
- **`*` is any one name:** `subspaces.bases.*.null` is that part of every matrix.
- **A path that matches nothing is an error.** It catches typos and renamed tests.
- **Ids can't have dots,** or paths become ambiguous. Nothing in pedagog-pytest stops that today.
- **A test needs an id to be listed.** Without one there's only its file and function name.

**`except`**

- **With `expect: pass`,** each exception has to fail. What it's inside of may fail too, since it has to.
  Everything else still has to pass.
- **With `expect: fail`,** every test has to fail, and each exception has to pass.
- **An exception that doesn't do the opposite is an error.**

**A result for each test**

- **Every test has to be covered,** so adding a test fails the build until it's listed.
- **Listing a test covers everything in it.** Listing one part doesn't cover the parts beside it.
- **`unlisted: ignore`** is for a sample that only tries one thing.

**Warnings**

- **No sample passes a test.** A test nobody has ever passed may be impossible.
- **No sample has a `score`.** The warning gives the line to add: "no sample checks the points.
  ./solution/ scored 100/100; to keep it that way, add `score: 100/100`". Existing assignments will all
  get this one on their next upload. It doesn't block anything.

## Also settled: where things sit in `assignment.yml`

With validation at the top level, `testing:` has nothing left that's its own.

```yaml
environment:
  os: ubuntu-22
  platform: upload          # or { kind: workspace, params: { … } }
  toolchains: [python:3.12]
  framework: pytest:3       # or { id: pytest:3, options: { isolation: in-process } }
submission: …
validation: …
scoring: …                  # 2027-01-01-manual-grading.md
policy: …
```

- **`framework` moves under `environment`.** It installs software into the image, like a toolchain.
- **`isolation` becomes one of pytest's options.** The C and C++ framework already ignores it.
- **`platform: upload`** is short for `{ kind: upload }`.
- **Unknown blocks become errors,** at the top level and under `environment`. `AssignmentYaml` and
  `Environment` don't refuse them today, so `validaton:` would quietly check nothing.

## What exists today

- **Validation** is one Job after the build:
  `/pedagog/bin/run-tests --code /pedagog/solution --isolation <testing.isolation>`
  *(corrected in #303)*. Without a solution it's `skipped`.
- **One validation per build** *(added in #303)*: `run_queue.build_id` is unique, and a build has one
  results key (`results/<build uid>/results.yaml`). Validation has no priority of its own: it shares
  new submissions' (`SUBMISSION_PRIORITY`, 0), ahead of regrades.
- **`core::results::judge`** decides, for jobs and for `cargo xtask validate`.
  `solution_mismatches` compares each test's status with `@solution_expect`, `PASS` by default.
- **`@solution_expect(Expect.FAIL)`** in a test says the solution should fail it. Samples can say the same
  from outside (Q1).
- **`Testing` refuses unknown keys.** The platform reads `isolation` to warn that student code can see
  the tests, and records it on every run. It never reads framework options.
- **The solution is in the grading image only,** not in the session image.
- **The build page** shows the reference solution's tests, and its results are kept on the build.

## Design

- **A sample is a submission.** It goes through the assignment's `submission:` rules, then
  `run-tests --code`, like a student's. So it also checks those rules.
- **Samples reach the run as submissions do,** through `fetch-context`. They aren't in the image, so
  student code can't read them, even with `in-process`.
- **One run each,** in the queue that exists, at validation's priority. Cap the count (10, say), since each
  takes up to `PEDAGOG_VALIDATION_DEADLINE`.
  The queue holds one validation per build, with no priority of its own (see What exists today, and
  map #286).
- **The first sample that passes everything is the reference.** What reads the solution's results today
  (the build page, the maxima in the export, which scores are visible) keeps reading those.
- **Judging is pure:** the samples and their results in, problems and warnings out. It goes in `core`
  beside `judge`, and hammer, xtask and jobs share it.
- **The build page** lists each sample with what it was expected to do and did. Only the deepest thing
  that's wrong is named: `subspaces.bases.d.null.count`, not the four levels above it.
- **hammer:** `hammer upload --wait` prints the samples, and local validation runs them too.

## Questions to answer first

- **Q1. What happens to `@solution_expect`?** It and a sample can disagree.
  - (a) Keep it as the default for `./solution/`, and refuse an assignment that has both.
  - (b) Retire it: still read in stored uploads, refused in new ones.
  - **Default:** (b), after one release of (a). One place should say what's expected.
- **Q2. A warning when no sample fails a test?** A test that never fails may check nothing. Ignore samples
  that fail everything, such as the starter, or it never comes up. **Default:** yes. Proposed, never
  answered.
- **Q3. A warning when no scored sample earns some extra credit?** With only the solution scored,
  100/100 passes and the extra credit is never checked. **Default:** yes. Proposed, never answered.
- **Q4. A sample that the `submission:` rules would refuse,** such as a starter without a required file.
  **Default:** run it anyway and warn. The starter is often incomplete on purpose.
- **Q5. Old files.** `testing:` is optional, so not every assignment has one *(corrected in #303; see map
  #286)*. **Default:** as with `assignment:` and `policy:`.
  Stored uploads keep working, and new ones are refused with the lines to change.

## Risks

- **Slower uploads.** Six samples are six runs. They run side by side when there's room, and the cap
  holds the rest.
- **Who tells the platform about isolation** once it's a framework option? It warns about `in-process` and
  records it on every run. Either the platform reads that one option, or results.yaml reports it.
  Decide before moving it.
- **Names with dots** may exist in assignments already. Check the examples, and say which id to change.

## Alternatives considered

- **`all_pass`, `all_pass_except`, `all_fail_except`.** One value and `except` say the same with fewer
  words.
- **`others: pass`** beside a list of results. `except` covers it.
- **Nesting expectations like the tests.** Long at five levels, with no place for a parent's own result.
- **One fixed total** (`scoring.points`). It can't describe 100/100, 110/110 and 105/100 at once. Putting
  the score on each sample caught `BONUS` used in place of `ATTEMPTED_WORK`.
- **Listing tests and their points in `assignment.yml`.** It repeats the code, and renaming a test breaks it.
- **`testing.validation`.** It was there until `framework` moved out.

## Steps

One PR each, in order. Ask before starting one.

1. **The judge** (`feat/validation-samples-core`): samples and results in, problems and warnings out.
   - **Tests:** every case in `tests/samples-cases.yaml`, on `tests/results/`.
2. **Unknown blocks are errors** (`fix/unknown-blocks`). Useful by itself, and needed before a new one.
3. **Running samples** (`feat/validation-samples`): the schema, intake, one run each, the build's status.
   - **Tests:** on kind, an assignment whose samples all do as they should, one that doesn't, and one
     that can't run.
4. **The build page, hammer and local validation.**
5. **Where things sit** (`feat/assignment-layout`): `environment.framework`, short `platform`, no `testing:`.
   Needs Q5 and the isolation question.
6. **Ids without dots,** in pedagog-pytest and its docs. Then the examples get samples.

Words for `GLOSSARY.md`: sample. Check "validation" still reads right.

## Rollback

- **Steps 1 and 4:** revert.
- **Step 3:** revert. An assignment with samples is then validated on its solution alone, as today.
- **Step 5:** keep reading both layouts until no current build uses the new one.
