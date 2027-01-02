# Validation samples: submissions that check an assignment's tests

- **Status:** decided. Q1–Q5 decided 2027-01-02 in #294 (under each question). Layout, isolation, the
  starter, part paths, how samples reach a run, the data model and storage decided 2027-01-01 on map
  #286 (#287–#293; see "Decisions from the map"). Nothing here is implemented in Pedagog.
- **What exists:** a prototype (`prototype/grading/samples.py`) and a complete example
  (`prototype/grading/sorting/`). `tests/samples-cases.yaml` has the cases, judged on results that
  pedagog-pytest really gave (`tests/results/`). They stay as handed over: the prototype and cases still
  write part paths with dots (the decided separator is `/`, #290), and the Python tests are the
  handoff's record, never run in CI (#310).
- **Checked against:** pedagog `13a11b7` (2027-01-01).
- **Rechecked against:** pedagog `c6f30a7` (2027-01-01) in #303. What main says otherwise is corrected in
  place and marked *(corrected in #303)* or *(added in #303)*; nothing else changed.
- **Handoff files:** `prototype/`, `tests/` and `screens/` are in
  [`2027-01-01-panels-handoff/`](2027-01-01-panels-handoff/).
- **Related:** `2026-10-14-assignment-builds.md` (validation today), `2026-10-31-nested-feedback.md`
  (rubric parts), `2026-12-29-instructor-authoring.md` (local validation; #278 owns refusing unknown
  keys), `2026-12-23-cpp-in-process.md` (#263: `testing.isolation` and `testing.cross_check`),
  `2026-12-23-storage-sweep.md` (the sweep learns `samples/`).

## Summary

An upload runs the tests on more than the reference solution. The author lists sample submissions,
and what each should get. If one doesn't, the build fails and the current version stays live.

```yaml
# Leave `validation` out to run ./solution/ and expect everything to pass.
# The starter runs too when it isn't listed (see "The starter").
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
| `expect` | `pass`, `fail`, `cannot_run`, `cannot_submit`, or a result for each test | `pass` |
| `except` | Tests or parts that do the opposite. Only with `pass` or `fail` | None |
| `score` | `<score>/<total>`, tests only. Not with `cannot_run` or `cannot_submit` | Not checked |
| `unlisted` | `error` or `ignore`. Only with a result for each test | `error` |
| `submission_rules` | `check` or `ignore` | `check` |

**What results mean**

- **`pass`** on a test or part: everything inside it passes. Extra credit nobody tried isn't a failure,
  which is how pedagog-pytest already sets a test's status.
- **`fail`**: at least one thing inside it fails.
- **A skipped test** is neither, so it always fails validation. That's already the rule for the solution.
- **`cannot_run`**: the tests couldn't run, such as with a syntax error. It can't have a `score`.
- **`cannot_submit`** *(decided 2027-01-02, #294)*: passes only if the assignment's `submission:` rules
  refuse the sample. No tests run, and it can't have a `score`. It lets authors test their rules.

**Naming tests and parts** *(decided 2027-01-01, #290)*

- **Slashes go into parts:** `cramer/two/shape`. It stops at rubric parts, not single checks. This is the
  separator today's messages (`crates/core/src/results.rs:566,572`) and `2026-10-31-nested-feedback.md`
  already use.
- **`*` is any one id:** `subspaces/bases/*/null` is that part of every matrix.
- **A path that matches nothing is an error.** It catches typos and renamed tests.
- **Ids may have dots (`q2.1`) but not slashes,** or paths become ambiguous. pedagog-pytest refuses `/`
  in ids with a friendly error. Nothing stops it today.
- **A test needs an id to be listed.** Without one there's only its file and function name.

```yaml
    except: [cramer/two/shape, subspaces/bases/*/null]
```

**`except`**

- **With `expect: pass`,** each exception has to fail. What it's inside of may fail too, since it has to.
  Everything else still has to pass.
- **With `expect: fail`,** every test has to fail, and each exception has to pass.
- **An exception that doesn't do the opposite is an error.**

**A result for each test**

- **Every test has to be covered,** so adding a test fails the build until it's listed.
- **Listing a test covers everything in it.** Listing one part doesn't cover the parts beside it.
- **`unlisted: ignore`** is for a sample that only tries one thing.

**The submission rules** *(decided 2027-01-02, #294)*

- **Samples follow the `submission:` rules by default,** the solution and the starter included (#291). A
  refused sample fails the build, with help naming the rule.
- **`submission_rules: ignore`** opts one sample out. It's then run anyway.
- **`expect: cannot_submit`** asserts the rules refuse it (above).

**The starter** *(decided 2027-01-01, #289)*

- **The starter is just another sample.** A listed `./starter/` gets the expectations its entry gives.
- **Implied when it isn't listed:** if the image has a starter and `validation:` doesn't list
  `./starter/`, pedagog adds it with **no expectation on its results**:
  - it must run; a starter that can't run (exit 2) is a staff warning, not a failure;
  - under cross-check, its two runs must agree;
  - it follows the `submission:` rules (#294). If they refuse it, the build fails, with help to list
    `./starter/` with `submission_rules: ignore`.

**Cross-check** *(decided 2027-01-01, #289)*

- **Every sample run cross-checks** when `testing.cross_check.validation` is on (#263). A difference
  between in-process and isolated results fails the build.

**Warnings**

- **No sample passes a test.** A test nobody has ever passed may be impossible.
- **No sample fails a test** *(Q2; revised 2027-01-02)*. A test that never fails may check nothing. Every
  sample counts, the starter and samples that earn no points included.
- **No scored sample earns some extra credit** *(Q3)*. With only the solution scored, 100/100 passes and
  the extra credit is never checked.
- **No sample passes everything at full marks, extra credit included** *(added 2027-01-02, #294)*. It
  names the closest sample and what it missed.
- **The implied starter passes every test** *(#289)*: students would get full marks without changing
  anything. The help line says to list it with `expect: pass` if that's intended.
- **The implied starter can't run** *(#289)*: a staff warning.
- **No sample has a `score`.** The warning gives the line to add: "no sample checks the points.
  ./solution/ scored 100/100; to keep it that way, add `score: 100/100`". Existing assignments will all
  get this one on their next upload. It doesn't block anything.

## Where things sit in `assignment.yml` (decided 2027-01-01, #288)

The split: `framework` moves under `environment`; `testing:` stays, holding only how tests run.

```yaml
environment:
  os: ubuntu-22
  platform: upload          # short form; or { kind: workspace, params: { … } }
  toolchains: [python:3.12]
  framework: pytest:3       # or { id: pytest:3, options: { … } }
testing:
  isolation: in-process
  cross_check: { grading: true, validation: true }
submission: …
validation: …
scoring: …                  # 2027-01-01-manual-grading.md
policy: …
```

- **`framework` moves under `environment`.** It installs software into the image, like a toolchain.
- **`testing:` keeps `isolation` and `cross_check`** (#263 Q19).
- **Isolation stays a platform field** (#287), not a framework option. Pedagog reads it, warns at upload
  about `in-process`, records it on every run, and sets `PEDAGOG_ISOLATION` (and `PEDAGOG_CROSS_CHECK`)
  on every test container, overriding framework options.
- **`platform: upload`** is short for `{ kind: upload }`. The map form stays for params.
- **No alias for `testing.framework`** (Q5). An upload using it is refused with the line to change.
- **Unknown keys:** #278 owns the refusal (its step 2, with did-you-mean), at the top level and under
  `environment`. `validation:` joins its known top-level keys when step 3 ships, and `scoring:` with
  manual grading (#294; clarified 2027-01-02, asked after #307).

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

- **A sample is a submission.** It goes through the assignment's `submission:` rules (unless
  `submission_rules: ignore`), then `run-tests --code`, like a student's. So it also checks those rules.
- **Every sample reaches its run through `fetch-context`,** as a submission does, `./solution/` and
  `./starter/` included (#291). One sample per run.

  ```
  validate Job:  fetch-context → the sample's files   (one sample per run)
                 run-tests --code <them>
  grading image: /pedagog/tests only; no /pedagog/solution
  ```

  - **The solution leaves the grading image.** In-process student code (#263) runs in the grader's
    process and could read `/pedagog/solution`. This reverses `2026-10-14-assignment-builds.md:283`
    ("solution supplied only to the validation run", rejected), whose reason no longer holds.
  - **The session image is unchanged:** the starter, no solution.
- **Storage** (#293):
  - **Each sample gets its own archive,** `samples/<course>/<slug>/<tree>.tgz`, cut from the upload at
    intake and content-hashed, so identical samples share one key. `validation_runs.sample_key` names it.
    Each run fetches only its own sample, shaped like a submission.
  - **The storage sweep learns the prefix:** `samples/` → `validation_runs.sample_key`, in
    `db::storage::named_pedagog_keys` and #249's `referenced-keys.sql` (the store test keeps them in
    agreement). Keys come back the way submission keys do, so they take the same per-key lock (sweep
    Q12).
  - **Sample results** go to `results/validation/<run uid>/results.yaml`, with the cross-check's
    in-process results beside them. They're copied into `validation_runs.verdict` and then forgotten, as
    grading results are. The sweep deletes leftovers whose run isn't in flight and that are over a day
    old.
- **A `validation_runs` table** (#292), shaped like `grading_runs`: one row per sample (`build_id`,
  `sample`, `status`, `results_key`, `verdict`, `UNIQUE (build_id, sample)`).
  - Each row gets its own Job and queue row, and they run side by side when there's room.
    `run_queue.build_id` becomes `validation_run_id`.
  - **The build's `validation_status` rolls up** from the rows: it passes when every sample's verdict
    passes.
  - **Priority 0,** first-in-first-out with students' submissions, as today. Regrades stay at 1.
  - **No cap on the number of samples.** The queue alone bounds them (see Risks).
- **The reference** (#292): what the build page, export maxima and visible scores read, as the solution's
  results do today, is the `./solution/` run. Without a solution it's the first sample that passes
  everything, and otherwise there's no reference, as with today's `skipped`.
- **Judging is pure:** the samples and their results in, problems and warnings out. It goes in `core`
  beside `judge`, and hammer, xtask and jobs share it.
- **The build page** lists each sample with what it was expected to do and did. Only the deepest thing
  that's wrong is named: `subspaces/bases/d/null/count`, not the four levels above it.
- **hammer:** `hammer upload --wait` prints the samples, and local validation runs them too.

## Decisions from the map (#286)

- **#287:** isolation stays a platform field (`testing.isolation`), not a framework option.
- **#288:** the split layout above: `environment.framework`; `testing:` keeps `isolation` and
  `cross_check`; `platform: upload` short form; no alias for the old spelling.
- **#289:** the starter is a sample, implied when unlisted; every sample cross-checks when it's on.
  Answers #263's Q20.
- **#290:** part paths use `/`; ids may have dots but not slashes.
- **#291:** every sample reaches its run through `fetch-context`; the solution leaves the grading image.
- **#292:** the `validation_runs` table, priority 0, no cap, the `./solution/` run as reference.
- **#293:** `samples/` archives and `results/validation/` keys, and what the sweep does with them.
- **#294:** Q1–Q5 (below), the new warning, `cannot_submit`, `submission_rules`, and #278 owning unknown
  keys.

## Questions to answer first

All decided 2027-01-02 in #294.

- **Q1. What happens to `@solution_expect`?** It and a sample can disagree.
  - (a) Keep it as the default for `./solution/`, and refuse an assignment that has both.
  - (b) Retire it: still read in stored uploads, refused in new ones.
  - **Default:** (b), after one release of (a). One place should say what's expected.
  - **Decided (2027-01-02, #294):** retired now. pedagog-pytest refuses it with a friendly error that
    gives the `except:` line to write under `./solution/`. No interim release with both, since nothing
    uses pedagog.
- **Q2. A warning when no sample fails a test?** A test that never fails may check nothing. Ignore samples
  that fail everything, such as the starter, or it never comes up. **Default:** yes.
  - **Decided (2027-01-02, #294):** yes. Samples that fail everything don't count.
  - **Revised (2027-01-02, asked in #313):** every sample counts, the starter and samples that earn no
    points included.
- **Q3. A warning when no scored sample earns some extra credit?** With only the solution scored,
  100/100 passes and the extra credit is never checked. **Default:** yes.
  - **Decided (2027-01-02, #294):** yes. Also new: a warning when no sample passes everything at full
    marks, extra credit included, naming the closest sample and what it missed. A warning, never a
    failure.
- **Q4. A sample that the `submission:` rules would refuse,** such as a starter without a required file.
  **Default:** run it anyway and warn. The starter is often incomplete on purpose.
  - **Decided (2027-01-02, #294), changed:** samples follow the rules by default; a refused sample fails
    the build, with help naming the rule. `expect: cannot_submit` asserts a refusal (no tests run, no
    `score`). `submission_rules: ignore` (default `check`) opts one sample out and runs it anyway. The
    implied starter follows the rules too; if refused, the build fails, with help to list `./starter/`
    with `submission_rules: ignore`.
- **Q5. Old files.** `testing:` is optional, so not every assignment has one *(corrected in #303; see map
  #286)*. **Default:** as with `assignment:` and `policy:`.
  Stored uploads keep working, and new ones are refused with the lines to change.
  - **Decided (2027-01-02, #294):** no compat. `testing.framework` gets no alias. An upload using it is
    refused with the line to change (`environment.framework`, #288).

## Risks

- **Slower uploads, and a crowded queue.** Six samples are six runs. They run side by side when there's
  room. With no cap, a large upload can hold many queue slots ahead of later submissions, for up to
  `PEDAGOG_VALIDATION_DEADLINE` each (#292).
- **Ids with slashes** may exist in assignments already. Check the examples, and say which id to change.

## Alternatives considered

- **`all_pass`, `all_pass_except`, `all_fail_except`.** One value and `except` say the same with fewer
  words.
- **`others: pass`** beside a list of results. `except` covers it.
- **Nesting expectations like the tests.** Long at five levels, with no place for a parent's own result.
- **One fixed total** (`scoring.points`). It can't describe 100/100, 110/110 and 105/100 at once. Putting
  the score on each sample caught `BONUS` used in place of `ATTEMPTED_WORK`.
- **Listing tests and their points in `assignment.yml`.** It repeats the code, and renaming a test breaks it.
- **`testing.validation`.** `testing:` holds only how tests run (#288).
- **Isolation as a framework option** (#287), whether the platform special-cases one framework's key or
  it's reported only in results.yaml (no warning at upload).
- **Keeping `testing.framework`, or dropping `testing:`** and putting isolation and cross_check under
  `environment` (#288).
- **#263's separate starter run** beside samples; checking the starter only when listed; an implied
  `expect: fail` or `score: 0`, which would break partly-working starters (#289).
- **Dots in part paths** (#290), which would make dotted ids like `q2.1` illegal.
- **Fetching samples but baking the solution,** or baking everything (#291): the in-process leak stays.
- **One Job running every sample in sequence; sample runs ahead of submissions; a cap of 10; "the first
  sample that passes everything" alone as the reference** (#292).
- **Extracting each sample from the assignment's archive** (every run would download it all); **keeping
  results files for the build's lifetime** (#293).
- **Running a refused sample anyway and warning** (Q4's default, #294).

## Steps

One PR each, in order. Ask before starting one.

1. **The judge** (`feat/validation-samples-core`): samples and results in, problems and warnings out, with
   `/` paths, `cannot_submit` and the warnings above.
   - **Tests** (#310): inline Rust tests beside `results::judge`, reading `crates/core/testdata/samples/`
     (`samples-cases.yaml` and `results/sorting|subspaces/*.yaml`): every case, its paths switched to `/`
     as it's ported.
2. **Unknown blocks are errors:** dropped. #278's step 2 owns it (#294).
3. **Running samples** (`feat/validation-samples`): the schema, with `validation:` added to #278's
   known top-level keys, intake cutting each sample's archive
   into `samples/`, the `validation_runs` table and one Job per sample through `fetch-context`, the
   submission rules, the implied starter, cross-check on every sample when it's on, the build's rolled-up
   status and the reference.
   - **A migration** (`validation_runs`, `run_queue.validation_run_id`), and the store test
     `migration_numbers_are_unique` if not already added. Plans don't claim numbers; each PR takes the
     next free one when it's rebased onto main just before merging (#309).
   - **Depends on #263's isolation rename** (CHECK `process` → `isolated`), which lands before the
     samples' cross-check (#309).
   - **The solution leaves the grading image** (#291).
   - **The storage sweep** learns the `samples/` prefix and deletes `results/validation/` leftovers
     (#293).
   - **Tests:** on kind, an assignment whose samples all do as they should, one that doesn't, and one
     that can't run.
4. **The build page, hammer and local validation.**
5. **Where things sit** (`feat/assignment-layout`): `environment.framework`, short `platform`, `testing:`
   keeping `isolation` and `cross_check`, and `testing.framework` refused with the line to change (Q5).
6. **pedagog-pytest:** ids without slashes, refused with a friendly error (#290), and `@solution_expect`
   retired with a friendly error giving the `except:` line (Q1), in pedagog-pytest and its docs. Then
   the examples get samples.

Words for `GLOSSARY.md`, added with step 3, which ships samples (#302):

- **Sample:** a submission the author includes with an assignment, with what it should get. Validation
  grades every sample and fails the build if one doesn't get it. The solution and the starter are
  samples. _Avoid_: test case, fixture.
- **Build:** "…validated against its samples" (was "against the reference solution").
- #263's Isolated, In-process and Cross-check stay as they are.

## Rollback

- **Steps 1 and 4:** revert.
- **Step 3:** revert. An assignment with samples is then validated on its solution alone, as today, and
  the solution goes back into the grading image.
- **Step 5:** keep reading both layouts until no current build uses the new one.
