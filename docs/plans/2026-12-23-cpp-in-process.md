# C and C++ unit tests in-process (insecure), first

An insecure mode for C and C++ unit tests: each test file is compiled into one program with
the student's code and run as `runner`, a process per case, with no runner/validator split.
It ships before the rewriter-based mode of the
[C/C++ testing plan](2026-12-21-cpp-testing.md) (the **isolated** mode below), and then
serves as that mode's **cross-check**: the same tests on the same code, run both ways, must
give the same results.

- **Status:** Q1–Q25 decided 2027-01-01 (under each question). Q1/Q2, Q11, Q12,
  Q13, Q15 and Q17 changed the design. **Q20 was decided by map ticket #289** (the starter is
  a validation sample; see `2027-01-01-validation-samples.md`), and P4 folds into that work.
  Q25 (c-cpp 1.0.0 without `process`) was overtaken: 1.0.0 was already released
  with `process`. **Q26 decided 2027-01-02:** c-cpp 1.1.0 is the rename only (`process` →
  `isolated`, no alias), in-process is 1.2 and the isolated runner 1.3. Versions throughout are
  renumbered to match, except in Q8's and Q26's own texts. Nothing here is built.
- **Renamed (Q1/Q2, Q17, Q18): a clean break.** The isolation values are `isolated` (the
  default) and `in-process`, everywhere: assignment.yml, pedagog, the wire to frameworks,
  the launchers and the docs. `process` is dropped with no alias or translation: nothing
  uses pedagog yet, so there's no back-compat (the user's standing rule, 2027-01-01).
- **How it was decided (2026-12-23):** "we should also have an insecure in process mode. if
  anything that would work first and is much easier", then "we can compare in process vs not
  to make sure tests act the same".
- **Builds on:** python-pytest #19–#23 (pedagog-c-cpp: options, the runner server, the build,
  I/O tests, 1.0.0; merged, and 1.0.0 released 2026-12-30 as tag `c-cpp-v1.0.0`), recipes
  #31 (the `pedagog-c-cpp:1` recipe at 1.0.0; merged 2027-01-01 and in pedagog main's
  recipes pin), and the `INSECURE_` / `insecure::` spellings (Q159).
- **Questions** are numbered Q1–Q26 here, under Open questions; each has a recommendation.
  Numbers above 100 (Q134, Q159, Q176, Q191) are the C/C++ plan's decisions.

## Rationale

- **Unit tests sooner.** The isolated mode needs the rewriter, stand-ins and the link (steps
  10–17 of the C/C++ plan, about 56 agent hours). In-process needs a header and an
  orchestrator path on top of #19–#23: about 30.5 hours to graded unit tests, with the
  platform's share (Steps).
- **Most of it isn't throwaway.** The checks, values, test options, scoring calls, the
  report and crash handling are what the isolated mode's validator runs too. Building them
  first, in a plain header, shrinks steps 10, 14, 15 and 16.
- **An oracle for the rewriter.** In-process runs the test exactly as the compiler reads it.
  The isolated mode must reproduce those results; any difference is a rewriter bug (or a
  student tampering). That's the cross-check, and it turns every example and corpus test
  into a test of the rewriter.
- **An escape hatch afterwards.** What the rewriter refuses (checks on other threads,
  pointers in checks, variadic or SFINAE helpers, control flow in authors' macros) still
  runs in-process, insecurely, by the author's choice.
- **Honest about what it is.** pedagog already has `isolation: in-process` for Python, with
  an upload warning that student code "can read the tests and alter its own results". The
  same words are true here.

## What it gives up, and what it keeps

| | In-process | Isolated |
| --- | --- | --- |
| Student code can read the running test file's expected values and messages | yes (same process) | no |
| Student code can report "passed" or change points earned | yes (it can write the report) | no |
| A crash fails only its case | yes (a process per case) | yes |
| Time, memory, output, process, file, stack limits | yes (the runner server, #20) | yes |
| Sanitizers on the student's code | yes (on the tests too: one binary) | yes |
| Runs as `runner`, can't read `/pedagog/tests`, `/pedagog/solution`, other test files or their binaries, I/O expected outputs | yes (Q15: private compile views, binaries grader-only) | yes |
| Lockstep control-flow checks, corruption detected as "went a different way" | no | yes |
| Static checks (the insecure rule, pointer rules, refused helpers) | no (no libclang) | yes |
| Test and student code in separate namespaces of symbols | no: a clash is a link error naming both | yes |
| I/O tests and Python checks | unchanged (always their own processes) | unchanged |

- **Weaker than Python's in-process in one way, stronger in another.** pedagog-pytest's
  in-process imports student modules into pytest's own process, as `grader`, so they can
  read every test and the solution. Here student code runs as `runner` and holds one test
  file, but it can read and forge that file's checks.
- **`INSECURE_` spellings are accepted and behave like the plain ones,** so tests port
  unchanged. Plain spellings where the isolated mode needs `INSECURE_` aren't caught
  (no libclang); switching to `isolation: isolated` reports them at upload.

## Design

### Selection and visibility

- **`testing.isolation: in-process` (Q1),** the field pedagog already passes every framework
  (`run-tests --isolation`), stored on each build and run. No new option.
- **The values are renamed (Q1/Q2), a clean break:** `isolated` (the default) and
  `in-process`, and nothing else.
  - No `process` alias (serde, strum or CLI), no translation layer, and no old spelling on
    the wire: pedagog passes `isolated` to frameworks (Q17), and `PEDAGOG_ISOLATION` is
    `isolated` or `in-process` (Q18).
  - The launchers take only the new values (`choices=("isolated", "in-process")`), and ship
    in the same release as pedagog's rename (P1 with P2's recipes bump, one PR). pedagog-c-cpp
    1.0.0 is already released with `process` (Q25), so its rename is 1.1.0, the rename only (Q26).
  - A build made before that release bakes a launcher that refuses `isolated`, so it must be
    rebuilt. Nothing uses pedagog yet, so that's accepted.
  - **Where the rename lands:**
    - core: `recipe::assignment::Isolation` (`Process` → `Isolated`, no alias), its doc
      comments and tests; `recipe::problem`'s "expected `isolated` or `in-process`";
      `render::describe`'s "isolation: isolated";
    - store: a migration rewrites stored `'process'` to `'isolated'` in
      `assignment_builds.isolation` and `grading_runs.isolation`, and the `CHECK`s (0004,
      0005) become `('isolated', 'in-process')`; `.sqlx`;
    - jobs: intake's in-process warning, `settings.rs`, tests and
      `testdata/linked-list-python/assignment.yml`'s comment; k8s `grade.rs` and
      `validate.rs` pass `Isolated` as `isolated`, and their tests;
    - api and web: tests that name `Isolation::Process` (mechanical), the staff badge text;
    - python-pytest: the pytest and c-cpp launchers take only `isolated`/`in-process` (the
      flag and `PEDAGOG_ISOLATION`); `plugin.py`'s `== "process"` checks; tests that set
      `PEDAGOG_ISOLATION=process`; the README's "Process isolation" section becomes
      "Isolated"; the corpus and failure-corpus reports' titles; the `isolation` package's
      docstrings;
    - recipes: the pedagog-pytest and pedagog-c-cpp entries at the new releases (Q24), the
      examples' `assignment.yml` comments ("isolation: process is the default"), and the
      comments in `os/ubuntu-22.yaml` and `pedagog-pytest/3.yaml`;
    - docs: ARCHITECTURE (`isolation: isolated  # isolated (default) | in-process`, the
      `runner` row, Grading), GLOSSARY (Q16), the examples repo's `assignment.yml` files.
- **Before the isolated mode ships (Q2, changed):** `tests/unit/` under `isolation: isolated`
  **runs in-process, with a warning to staff**, replacing #22's "doesn't run unit tests yet":
  ```text
  warning: unit tests in `tests/unit/` ran in-process, not isolated
    --> assignment.yml: testing.isolation (isolated, the default)
    = note: pedagog-c-cpp 1.2 can't run unit tests isolated yet, so the student's code could
      read these tests and change its own results
    = help: nothing to change: once the recipe moves to pedagog-c-cpp 1.3, a rebuild runs
      them isolated. To grade in-process on purpose, write `isolation: in-process`
  ```
  - **Where staff see it:** the framework reports the mode it actually ran in
    (`results.yaml`, Q21). pedagog records it on the run and the build, and shows the
    warning with the build's upload warnings (the staff build page, and `hammer upload`'s
    output once validation reports) and the badge below. Intake alone can't know what a
    framework can isolate.
- **Instructors see it (Q4):**
  - the upload warning pedagog already gives (`jobs` intake), kept with the build;
  - a staff-only line in each run's `run.output`: "unit tests ran in-process: results could
    have been changed by the student's code";
  - an "In-process (insecure)" badge on the staff build page and on a run's details, from
    the isolation each run **actually ran in** (Q21; a generic platform change).
- **Students see nothing (Q3):** no run note, no per-check mark. Telling them advertises
  that results are forgeable.
- **Per-check ◐ marks** (Q191) are for single forgeable checks in the isolated mode; here
  everything is, so there are none.

### Orchestrated by environment variables (Q11)

- **pedagog sets, on every test container** (validation and grading), what the framework
  should do; frameworks don't work out the purpose (no `/pedagog/solution` sniffing):
  - `PEDAGOG_ISOLATION`: `isolated` or `in-process`, the mode for this run (Q17, Q18).
    pedagog-pytest's launcher already reads it as its default. It wins over the
    assignment's setting and the framework's own options, so the same image can be run
    either way (the cross-check, or an author trying a mode locally);
  - `PEDAGOG_CROSS_CHECK`: `on` or `off` (Q18), winning the same way.
- **Who decides what:** jobs, per run:
  - validation: **every sample run**, the solution and the starter included (#289): `on`,
    unless `testing.cross_check.validation: false` (Q19);
  - grading: `on` by default (Q12), unless `testing.cross_check.grading: false`;
  - the framework cross-checks only what it can (unit tests with both modes available); for
    anything else `on` does nothing.
- **`--isolation` (Q23, decided):** today pedagog passes only the flag (k8s `grade.rs` and
  `validate.rs` run `run-tests --code … --isolation process`; no `PEDAGOG_ISOLATION` is set).
  From P3 pedagog sets only the two variables and stops passing the flag; the launchers keep
  the flag for authors running `run-tests` by hand, where it wins over the variable.
- **Platform change:** k8s `grade.rs` and `validate.rs` add the two variables; jobs picks
  them per run; core gains `testing.cross_check` (Q19), stored with the build's settings;
  tests. About 3 h (step P3).

### A run

1. **Start:** the launcher passes the isolation (`PEDAGOG_ISOLATION`, or `--isolation` by
   hand) to the plugin (today it prints a note and drops it). Options, the build and I/O tests are #19–#22's.
2. **Compile the test files in parallel, each in a private view (Q15, changed):**
   - **Why private:** a student header is compiled into every test's translation unit, so
     it could `#include` or `#embed` another, hidden test file if the compiler could read
     it.
   - **How (Q22):** the root launcher starts a small pool of **compile servers** (4 on a
     Pi), each the runner server (#20) as **its own uid**, with its own 0700 folder. Test
     pods already have `SETUID`/`SETGID`; mount namespaces would need `CAP_SYS_ADMIN`,
     which they don't.
   - Each compile gets a slot: the grader `put`s only that test file, the shipped header,
     and the student's headers and objects into the slot's folder; the slot compiles it
     (the student's language rules and flags, the sanitized or optimized variant) and links
     it with the student's objects, minus the object that defines `main` (the header
     provides `main`).
   - **The binary goes to the grader:** a new `take` request hands it back by file
     descriptor (`SCM_RIGHTS`, as stdin already is); the grader keeps it in a grader-only
     folder (0700), and the slot's folder is emptied.
   - **Handed to the runner only while its cases run:** `put` into the runner's folder
     before the file's first case, `remove` after its last.
   - The student's own objects are compiled once, as `runner`, before the pool starts.
   - A missing student function is #21's friendly link error.
   - A name both define is a link error naming both ("your code defines `is_avl`, which the
     tests also define").
3. **List (Q5):** `binary --list` prints the registered tests, their options and rubric
   shape as JSON; the plugin makes one pytest item per test (and per `PEDAGOG_TEST_EACH`
   value).
4. **Each case (Q7):** the runner server execs `binary --case N` with the case's limits in a
   fresh scratch folder, and fd 3 for the report. A crash, timeout or limit fails only that
   case; points earned before it stand.
5. **The report:** JSON lines on fd 3: `start`, one `check` per check (file, line,
   occurrence, expression text, pass/fail, the values as text, message), scoring calls
   (`points`, `award`, `set`, `nil`, `attempt`, with item or part), `end`. The plugin
   replays them into pedagog-pytest's `scoring.py`. A case without `end` fails ("the test
   ended early, during …"). The isolated mode's validator writes the same report.
6. **Crashes:** #22's `execute.py` words; a sanitizer report whose top frames are in the
   tests is "a problem in the tests" (staff), not the student's.

### The test API: `pedagog.hpp` and `pedagog.h` (Q6)

- **Our own header,** the README draft's surface exactly: `PEDAGOG_TEST`, `_RUBRIC`,
  `_RUBRIC_TEST`, `_TEST_EACH`, `item`/`part`, every option, `EXPECT_*`/`REQUIRE_*`
  (variadic, optional message), `EXPECT_THAT` predicates, `within`, floats within a relative
  1e-9, `EXPECT_THROWS_AS`/`EXPECT_NOTHROW`, `POINTS`/`AWARD`/`SET`/`NIL`/`ATTEMPT`/`…_ON`,
  `shuffled`, `random_ints`, and every `INSECURE_`/`insecure::` spelling.
- **Self-registration** through static objects (C++) or `__attribute__((constructor))` (C).
- **`REQUIRE_`** throws a harness-private type caught at the `POINTS` block or test (C++),
  or `longjmp`s (C; authors' own `setjmp` stays refused in the isolated mode only).
- **Randomness (Q134):** in the test's translation unit, `rand`, `srand` and `time` are
  macros for seeded versions; the student's files compile separately, so theirs are
  untouched. `std::random_device` in a test isn't redirected (no libclang); the cross-check
  catches it.
- **C:** `pedagog.h` with `_Generic` value printing, `EXPECT_EQ_N`, and
  `EXPECT_ABORTS`/`EXPECT_EXITS` by forking inside the case.
- **One header, two uses:** compiled as-is, it is the in-process runtime; the isolated mode's
  validator copy includes the same checks, values and report code plus the link.

### Measurement helpers (Q9)

- `insecure::Counted<T>`, `counting_less`, `count_ops`, `memory_usage`,
  `INSECURE_EXPECT_NO_LEAKS`, `INSECURE_TIMING_TEST`, `expect_grows_like`, `guarded_arena`
  and `EXPECT_SAME` work in-process: counting is in the student's process in both modes.
- The reference run (`EXPECT_SAME`, timing) compiles the test file against
  `/pedagog/solution` as `grader` first, as in the C/C++ plan; its values reach the student's
  case in a file in its scratch folder (readable: insecure).

### The cross-check (Q10–Q13)

- **What:** run the same unit tests on the same code in-process and isolated, and require
  the same results.
- **The same means,** per case: status; score and max; each item's and part's steps (id,
  result, points, worth, reason, message); each check paired by file, line and occurrence
  (pass/fail and its values' text); stdout; and the kind of failure (signal, sanitizer
  finding, timeout, limit, exception type).
- **Allowed to differ:**
  - times, and `INSECURE_TIMING_TEST` outcomes (noise);
  - ◐ marks (isolated only);
  - addresses, pids and paths in reports; a crash's wording and frames (its kind is
    compared);
  - stdout after a crash or timeout (buffers are cut at different points);
  - harness allocations (both modes count only the student's).
- **Nondeterminism:** on a difference, the in-process run repeats once; if it disagrees
  with itself, the case is reported as nondeterministic and not compared.
- **A difference is reported** like every other error (what, where, why, help):
  ```text
  error: the two modes disagree on `Rotations`, case 1
    --> tests/unit/rotation_test.cpp:41: EXPECT_EQ(t.root()->key, 20)
    = isolated:   fail: t.root()->key was 10, expected 20
    = in-process: pass
    = note: in-process runs the test exactly as written; the isolated mode must agree with it
    = help: this is a bug in pedagog-c-cpp's rewriter: run `pedagog-rewrite tests/ out/`
      to see both programs, and report it with this test. To grade meanwhile, set
      `isolation: in-process` (insecure)
  ```
- **Where it runs:**

  | Where | When | A difference |
  | --- | --- | --- |
  | python-pytest CI: a corpus of test files × submissions (correct, wrong, crashing, throwing, timing out, forging) | every PR touching `c-cpp/` | fails CI; forging submissions are marked `differs` and must differ (the isolated mode catches them) |
  | validation, on every sample, the solution and the starter included (Q10, #289) | every build whose unit tests run isolated; pedagog sets `PEDAGOG_CROSS_CHECK=on` (Q11) | a run error: the build isn't usable |
  | hammer and `run-tests --cross-check` locally | when an author asks, e.g. over last term's submissions | printed |
  | examples repo CI (plan #259) | changed examples, and weekly | through validation, whose samples include the starter (#289) |
  | grading (Q12) | **every graded run, by default**; opt out with `testing.cross_check: { grading: false }` (Q19) | staff-only `run.output`; the student's result is the isolated one |

- **Grading's cross-check runs after the graded run,** in a swept runner folder, and its
  results never reach the student: in-process puts the whole test file in the runner's
  reach, so it must not run before a run that counts.
- **Its cost (Q12):** each graded unit-test run also runs in-process, so grading takes about
  twice as long on the Pis, from 1.3. The opt-out is the escape hatch (see Risks).
- **The starter at validation (Q13, changed; Q20 decided by #289):** the starter is just
  another validation sample (`2027-01-01-validation-samples.md`). The separate starter run,
  its `results/<build uid>/starter.yaml` key and the `starter_results` column are replaced
  by samples; where sample results are kept is #292's and #293's.
  - **Every sample run cross-checks** when `testing.cross_check.validation` is on. A
    difference between in-process and isolated results fails the build.
  - **Implied when it isn't listed:** if the image has a starter and `validation:` doesn't
    list `./starter/`, pedagog adds it with no expectation on its results. It must run (a
    starter that can't run, exit 2, is a staff warning, not a failure); under cross-check,
    its two runs must agree; and a warning if it passes every test.
  - **A listed starter** gets the expectations its entry gives, like any sample.
  - **Step P4 folds into the samples work** (#289).

### Interaction with pedagog and its docs

- **pedagog stays framework-agnostic:** isolation is already a generic field; the two
  environment variables (Q11), cross-checking every validation sample (#289) and the reported mode
  (Q21) are generic too. Nothing in the renderer, platforms or OS layers changes.
- **ARCHITECTURE:** the frameworks table says what `in-process` means per framework (Python:
  student modules in pytest's process, as `grader`; C/C++: tests compiled into the student's
  program, as `runner`); `c-cpp:1`'s row lists unit tests in-process from 1.2 and isolated
  from 1.3; the badge goes under results. The upload warning's text stays true.
- **GLOSSARY (Q16):** add **Isolated**, **In-process** and **Cross-check** (done on this
  branch).
- **The C/C++ plan stays as written** (plans are a record); a pointer at its top names this
  plan, and its steps' new estimates live here.

## Alternatives considered

- **A c-cpp option (`unit: in-process`) instead of `isolation`:** a second knob meaning what
  the platform's field already means, and the platform's warning and records would miss it.
- **Per test file (an `insecure/` folder, or an option listing files):** finer, but a mix
  makes "is this assignment's grading trustworthy" harder to answer. Later, if asked.
- **Run in-process silently under `isolation: isolated` until the isolated mode exists:**
  an instructor who asked for isolation would get none without knowing. Q2 runs it with a
  warning instead.
- **Refuse unit tests under `isolated` until 1.3** (the first recommendation for Q2): honest,
  but every unit-test assignment needs `in-process` written, then removed at 1.3.
- **Keep the names `process` / `in-process`** (the first recommendation for Q1):
  `process` reads as "a process" rather than "kept apart"; renamed to `isolated`.
- **Keep `process` as an accepted old spelling, and on the wire to frameworks** (the first
  answers to Q1 and Q17): stored builds and released launchers keep working. Rejected:
  nothing uses pedagog yet, so the rename is a clean break (2027-01-01).
- **The framework works out the purpose** (`/pedagog/solution` as the code under test, the
  first recommendation for Q11), or a `--purpose` flag: the framework would have to know
  pedagog's stages. Environment variables let pedagog decide (Q11).
- **Compile one test file at a time in the runner's folder** (the first recommendation for
  Q15): simple, but slow on a Pi, and a student header still sees whatever the runner can.
- **Mount namespaces per compile:** need `CAP_SYS_ADMIN`, which test pods don't have.
- **One process for all cases:** a crash ends the run. **Fork per case inside one
  process:** saves an exec per case, but static state is shared and limits are per fork,
  not the runner server's.
- **doctest underneath:** registration and printing for free, but a 7,000-line third-party
  header (a new dependency), C++ only, and the validator couldn't share it (the C/C++ plan
  already chose our own macros). **GoogleTest / Catch2:** libraries, C++ only, no scoring
  surface.
- **Ship the isolated mode only (the plan as written):** unit tests wait for the rewriter,
  and the rewriter has no oracle.
- **Ship both together:** no earlier unit tests; same total work.
- **Cross-check graded runs only by opt-in sampling** (the first recommendation for Q12):
  half the cost, but a rewriter bug reaches students unseen. The user chose on by default;
  undefined behaviour in students' code can still make false alarms, which only staff see.
- **A nonce on the report to make forging harder:** student code can read it from memory.
  It would look like security without being any.

## Open questions

Recommendations are worded so "yes" accepts.

- **Q1. Selection:** select it with `testing.isolation: in-process`, the existing field?
  (Alternatives: a c-cpp option; per test file.) Recommended: yes.
  - **Decided (2027-01-01), changed:** yes, `testing.isolation`, with the values renamed:
    `isolated` (default) / `in-process`. `process` is dropped everywhere, with no alias
    (revised the same day: nothing uses pedagog yet, so no old spelling). See "Selection and
    visibility".
- **Q2. `isolation: process` with unit tests, before the isolated mode ships:** a run error
  whose help says to write `isolation: in-process`? (Alternative: run in-process anyway, with
  a warning.) Recommended: yes, the error.
  - **Decided (2027-01-01), changed:** warn and run in-process, not refuse. Staff are warned
    at upload (with the upload's validation) and on the staff build page.
- **Q3. Students:** students see nothing about in-process (no run note, no marks)?
  Tradeoff: honesty to students against advertising that results can be forged; Python's
  in-process tells them nothing either. Recommended: yes.
  - **Decided (2027-01-01):** yes, students see nothing.
- **Q4. Staff:** the existing upload warning, a staff-only `run.output` line, and an
  "In-process (insecure)" badge on the staff build page and run details? (Alternative: the
  warning only; the badge is about 1.5 h of web work.) Recommended: yes.
  - **Decided (2027-01-01):** yes: the upload warning, the staff-only `run.output` line, and
    the "In-process (insecure)" badge.
- **Q5. Test names, points and visibility:** read them from the student's own binary
  (`--list`)? Its student code could change them, like everything else here. (Alternative:
  list from a build against the solution, as `grader`, so max points and visibility can't
  be forged; costs a compile of the solution and one more per test file, every run.)
  Recommended: yes, from the student's binary.
  - **Decided (2027-01-01):** yes, from the student's binary. The user's reason a comparison
    against a solution build isn't worth it: fields are dynamic anyway (`EACH` cases from
    data, a max decided at run time, `AWARD`/`SET`), so the list can't be pinned before the
    run; the test run itself produces it.
- **Q6. The test API:** our own `pedagog.hpp`/`pedagog.h`, shared later with the validator?
  (Alternatives: doctest underneath; GoogleTest.) Recommended: yes.
  - **Decided (2027-01-01):** yes, our own `pedagog.hpp`/`pedagog.h`, the surface already
    decided in the C/C++ testing plan, shared with the isolated mode's validator.
- **Q7. Crashes:** a process per case (`binary --case N`, run by the runner server with its
  limits), as the isolated mode does? (Alternatives: fork per case; one process.)
  Recommended: yes.
  - **Decided (2027-01-01):** yes, a process per case.
- **Q8. Releases:** keep #23's 1.0.0 as I/O only, release in-process as 1.1.0 and the
  isolated mode as 1.2.0? (Alternatives: fold in-process into 1.0.0, delaying the HSPT
  problems' release; both modes together in 1.1.0.) Recommended: yes.
  - **Decided (2027-01-01):** yes: 1.0 I/O, 1.1 in-process, 1.2 isolated.
  - **Renumbered by Q26 (2027-01-02):** 1.0 I/O, 1.1 the rename only, 1.2 in-process, 1.3
    isolated.
- **Q9. Measurement helpers in 1.2** (was 1.1, renumbered by Q26) (counting, memory, leaks, timing, `EXPECT_SAME`,
  `expect_grows_like`, `guarded_arena`), in-process, so the AVL and allocator examples work
  then? (Alternative: wait for 1.3.) Recommended: yes.
  - **Decided (2027-01-01):** yes, in the in-process release (1.2).
- **Q10. Validation:** cross-check every build whose unit tests run isolated, and fail
  validation on a difference? (Alternatives: a warning only, so a rewriter bug grades
  students wrongly but quietly; off.) Recommended: yes, fail.
  - **Decided (2027-01-01):** yes, fail validation on any difference.
- **Q11. Knowing it's validation:** the framework cross-checks when the code under test is
  `/pedagog/solution`? (Alternative: a generic `--purpose validation` flag from pedagog, a
  platform change of about 1 h.) Recommended: yes.
  - **Decided (2027-01-01), changed:** pedagog orchestrates through **environment variables**
    it sets per run (the isolation mode, as an override, and whether to cross-check);
    frameworks don't detect purpose. See "Orchestrated by environment variables"; names in
    Q18.
- **Q12. Grading:** an opt-in option, `cross_check: { grading: <fraction> }`, default 0,
  run after the graded run and never shown to students? (Alternatives: always on during the
  beta; never.) Recommended: yes.
  - **Decided (2027-01-01), changed:** **on by default**, with an opt-out. The cost (about 2×
    grading time on the Pis, from 1.3) is a risk; the opt-out is the escape hatch. Where the
    opt-out lives: Q19.
- **Q13. The starter:** cross-check the starter only in hammer and the examples repo's CI,
  not in validation (which runs only the solution)? (Alternative: validation also runs the
  starter, a platform change.) Recommended: yes.
  - **Decided (2027-01-01), changed:** validation **also runs the starter** and cross-checks
    it (a platform change). See "The starter at validation" and Q20.
- **Q14. After 1.3:** keep in-process as a supported mode for tests the rewriter refuses?
  (Alternative: deprecate it once the isolated mode covers enough.) Recommended: yes.
  - **Decided (2027-01-01):** yes, keep in-process supported.
- **Q15. Exposure:** compile and run one test file at a time in the runner's folder,
  removing its source and binary afterwards, so a case can read only its own file?
  (Alternative: compile all in parallel first, faster on a Pi, but any case can read every
  test file's binary, hidden tests included.) Recommended: yes; parallel compiles only if a
  Pi measurement says it's too slow (Q176).
  - **Decided (2027-01-01), changed:** compile **in parallel**, each in a private folder that
    sees only its own test file, the header and the student's headers; binaries go to a
    grader-only folder and reach the runner only while their cases run. How: Q22.
- **Q16. Glossary:** add **In-process** ("tests that run in the student's own process, so its
  code could read them and change its results; staff are warned") and **Cross-check**
  ("running the same tests on the same code in-process and isolated, and requiring the same
  results")? Recommended: yes.
  - **Decided (2027-01-01):** yes, all three (**Isolated** too, for the rename); added to
    GLOSSARY.md on this branch.
- **Q17. The wire spelling:** keep passing `process` to frameworks (`--isolation` and
  `PEDAGOG_ISOLATION`) while `isolated` is what authors write and staff see? Released
  pedagog-pytest launchers take only `process`/`in-process`, and stored builds bake them
  in; frameworks accept `isolated` too from their next releases. (Alternative: pass
  `isolated` only to framework releases whose recipe says they take it.) Recommended: yes.
  - **Decided (2027-01-01), changed:** send `isolated`. No translation to `process`; the
    launchers take the new values from the same release (see "Selection and visibility").
- **Q18. The variables' names:** `PEDAGOG_ISOLATION` (`process` or `in-process`; pedagog-pytest
  already reads it) and `PEDAGOG_CROSS_CHECK` (`on` or `off`), set on every test container,
  winning over the framework's own options? Recommended: yes.
  - **Decided (2027-01-01), revised:** yes, with the new values: `PEDAGOG_ISOLATION` is
    `isolated` or `in-process`, and `PEDAGOG_CROSS_CHECK` is `on` or `off`, set by pedagog
    on every test container and winning over the framework's own options. `process` is
    dropped everywhere (no alias; launchers updated in the same release).
- **Q19. Where the opt-outs live:** in pedagog, as `testing.cross_check: { grading: false }`
  (and `validation: false`, for a misfiring rewriter), beside `isolation` and stored with the
  build, since pedagog now decides and the framework only reads the variable? (Alternative:
  a framework option, which pedagog can't read.) Recommended: yes.
  - **Decided (2027-01-01):** yes, `testing.cross_check: { grading: false }` and
    `validation: false`, stored with the build.
- **Q20. The starter's validation run:** for every build with a starter, whatever the
  framework; its results are kept and shown to staff but never expected to pass; only a
  cross-check difference fails validation, and a starter run that can't run at all (exit 2)
  is a staff warning? Recommended: yes.
  - **Decided (2027-01-01, #289), changed:** the starter is just another validation sample.
    The separate starter run, its `starter.yaml` key and the `starter_results` column are
    replaced by samples; P4 folds into the samples work. Every sample run cross-checks when
    `testing.cross_check.validation` is on. An unlisted starter is implied, with no
    expectation on its results: it must run (exit 2 is a staff warning), its two runs must
    agree under cross-check, and it warns if it passes every test. Rejected: keeping this
    fixed starter run alongside samples; checking the starter only when listed; an implied
    `expect: fail` or `score: 0`.
- **Q21. The mode a run actually used:** the framework reports it in `results.yaml`
  (`run.isolation`, with a reason when it isn't what was asked), and pedagog records it per
  run and build and warns and badges from it, since intake can't know what a framework can
  isolate? Recommended: yes.
  - **Decided (2027-01-01):** yes. The framework reports `run.isolation` (with a reason when
    it differs from what was asked); pedagog records it per run and build, and warns and
    badges from it.
- **Q22. Private compile views:** a pool of compile servers (4 on a Pi), each the runner server
  as its own uid in its own 0700 folder, started by the root launcher, with a new `take`
  request returning the binary by file descriptor? (Alternative: mount namespaces, which
  need `CAP_SYS_ADMIN`; test pods have only `SETUID`, `SETGID`, `CHOWN`, `FOWNER`,
  `DAC_OVERRIDE` and `KILL`.) Recommended: yes.
  - **Decided (2027-01-01):** yes, a per-uid pool: 4 compile servers on a Pi, each the runner
    server as its own uid in its own 0700 folder, started by the root launcher; `take`
    returns the binary by file descriptor.
- **Q23. `--isolation` on pedagog's command line** (new, from the clean break): pedagog sets
  only `PEDAGOG_ISOLATION` and `PEDAGOG_CROSS_CHECK`, and stops passing `run-tests
  --isolation`, which exists today only for frameworks that predate the variables? The
  launchers keep the flag for authors running `run-tests` by hand, where the flag wins over
  the variable. (Alternative: keep passing both, always equal: harmless, but two channels
  for one value.) Recommended: yes; it's part of P3's k8s change, no extra hours.
  - **Decided (2027-01-01):** yes. pedagog sets only `PEDAGOG_ISOLATION` and
    `PEDAGOG_CROSS_CHECK` and stops passing `run-tests --isolation`; the launchers keep the
    flag for hand runs, where it wins.
- **Q24. The launchers' releases** (new, from the clean break): the launchers that refuse
  `process` ship as the next minor releases on the existing recipe lines (pedagog-pytest
  3.x, pedagog-c-cpp 1.x; both recipes' entries bumped), not as new majors, since nothing
  uses them yet? (Alternative: new majors, `pedagog-pytest:4` and `pedagog-c-cpp:2`, which
  is semver-correct for a refused value but adds recipe files and makes every example and
  assignment change its toolchain line.) Recommended: yes, minors on the existing lines.
  - **Decided (2027-01-01):** yes. The renamed launchers ship as minors on the existing
    lines, pedagog-pytest 3.x and pedagog-c-cpp 1.x.
- **Q25. pedagog-c-cpp 1.0.0's launcher** (new): switch its `choices=("process",
  "in-process")` to `isolated`/`in-process` before 1.0.0 is released, so it never ships the
  old term? Recommended: yes.
  - **Decided (2027-01-01):** yes, but **overtaken**: 1.0.0 was already released on
    2026-12-30 (python-pytest #23, tag `c-cpp-v1.0.0`, launcher `choices=("process",
    "in-process")`, default `process`), and recipes #31 pins it. A release can't be changed,
    so 1.0.0 ships `process`, and c-cpp's rename is a later 1.x (Q26). Nothing breaks today:
    1.0.0 accepts the `--isolation process` pedagog sends.
- **Q26. When c-cpp's rename ships, and in which release** (new, from Q25): a c-cpp that
  refuses `process` fails every C/C++ run (argparse exits 2) under a pedagog that still sends
  `--isolation process`, and a pedagog that sends `isolated` fails every run of c-cpp 1.0.0
  the same way. So c-cpp's renamed release must reach pedagog's recipes pin in the same PR as
  P1. Options:
  - **(a) P1 first, with a rename-only c-cpp minor (recommended):** P2 releases pedagog-pytest
    3.3.0 and pedagog-c-cpp 1.1.0 (the rename only), and P1 bumps recipes to both. P1 and P2
    land before A1, so A1–A8 and P5 are written against the final spelling and P1 waits on
    nothing. Cost: one more c-cpp release, and Q8's numbers shift by one (in-process becomes
    1.2.0, isolated 1.3.0; the plan's "1.1"/"1.2" are renumbered when this is decided).
  - **(b) Together with the in-process release:** c-cpp's rename rides in A5's 1.1.0, and P1
    lands in the same PR as A6's recipe bump. No extra release and no renumbering, but P1
    (and pedagog-pytest's rename with it) waits for A1–A5, about 20 hours.
  - **(c) P1 first, with a c-cpp 1.0.1:** as (a), but a patch keeps Q8's numbers. A refused
    value in a patch goes against Q24's minors.
  - Recommended: (a). The rename is small (P1 + P2, 4 hours), independent of the in-process
    work, and doing it first means nothing after it is written with `process`.
  - **Decided (2027-01-02):** (a). c-cpp ships the rename alone as 1.1.0 (`process` →
    `isolated`, no alias, since nothing uses pedagog). In-process follows as 1.2 and the
    isolated runner as 1.3. The plan's versions are renumbered.

## Risks

- **Grading takes about twice as long** from 1.3, with the cross-check on by default (Q12):
  every graded unit-test run also runs in-process. On the Pis that doubles the queue at a
  deadline. The opt-out (`testing.cross_check: { grading: false }`) is the escape hatch;
  measure in the burn-in (#166).
- **False alarms in grading:** undefined behaviour in a student's code can make the modes
  differ. Only staff see it; the student's result is the isolated one.
- **The starter's validation run** adds a run per build (Q13): it's a validation sample,
  implied when unlisted (#289).
- **In-process under `isolated` (Q2):** until 1.3, an author who leaves the default gets
  in-process grading. The warning and the badge say so.
- **The rename is a clean break:** stored rows change (a migration), and pedagog passes
  `isolated` to frameworks (Q17). A build made before the release bakes a launcher that
  refuses `isolated`, so it must be rebuilt; P1 and P2's recipes bump land in one PR so no
  new build gets a mismatched launcher. Accepted: nothing uses pedagog yet.
- **Ordering (Q25, Q26):** pedagog-c-cpp 1.0.0 is released with `process` and is in pedagog's
  recipes pin, and today's k8s passes `--isolation process` (no `PEDAGOG_ISOLATION`). A c-cpp
  that refuses `process` must not reach the recipes pin before P1, and P1 must not land
  without it: either side alone fails every C/C++ run with exit 2. Q26 (decided): P1 and P2
  first, with a rename-only pedagog-c-cpp 1.1.0 in P1's recipes bump.

## Rollback

- **In-process:** assignments that write `isolation: in-process`, or (until 1.3) leave the
  default and have `tests/unit/` (Q2), use it. Reverting the in-process PRs brings back
  #22's refusal.
- **Releases:** 1.2.0 can't be unpublished; the recipe goes back to 1.1.0 (the rename only),
  and assignments using unit tests get the refusal at their next build.
- **The cross-check:** `testing.cross_check: { validation: false, grading: false }` turns it
  off for one assignment if it misfires (pedagog then sets `PEDAGOG_CROSS_CHECK=off`); a
  revert removes it without touching either mode.
- **The rename:** reverting P1 (with its recipes bump) and the down migration, which writes
  `'process'` back and restores the old `CHECK`s, go together: there's no alias, so pedagog,
  the stored rows and the launchers' spelling must match. Builds made in between are
  rebuilt.
- **The starter's run:** part of the validation-samples work (#289); its rollback is that
  plan's.
- **The badge:** a web-only revert.

## Steps (PRs)

**Agent hours.** Steps 1–3 of the C/C++ plan are merged (#236, #237, #239); 4–7 are
python-pytest #19–#23 and 8 is recipes #31, all merged (pedagog-c-cpp 1.0.0 released
2026-12-30, with `process`; Q25), and unchanged here. **Order (Q26, decided):** P2 and P1
first, then A1–A8 and P5.

### The rename (pedagog-c-cpp 1.1.0), then in-process (pedagog-c-cpp 1.2.0)

| # | Repo, branch | What | Hours |
| --- | --- | --- | --- |
| A1 | python-pytest `feat/c-cpp-unit-header` | `pedagog.hpp`: registration, test, rubric, part and `EACH` macros, options, checks and values, floats, predicates, exceptions, scoring calls, `INSECURE_` spellings, seeded `rand`/`time`, the report, `--list`, `--case N`; tests of the header itself | 5 |
| A2 | python-pytest `feat/c-cpp-in-process` | isolation to the plugin (from `PEDAGOG_ISOLATION` too); Q2's warn-and-run-in-process; the mode it ran in, in `results.yaml` (Q21); compile slots as their own uids, `take`, parallel compiles, grader-only binaries handed over per file (Q15, Q22), with a test that one slot can't read another's folder and that a student header's `#embed` of another test fails; link (no `main` object), list, items; a process per case; report → `scoring.py`; missing `end`; crashes in tests vs student code; name clashes; staff `run.output` line | 7 |
| A3 | python-pytest `feat/c-cpp-in-process-c` | `pedagog.h`: `_Generic` values, constructor registration, `EXPECT_EQ_N`, `EXPECT_ABORTS`/`EXITS` by fork, `REQUIRE_` by `longjmp` | 3 |
| A4 | python-pytest `feat/c-cpp-measure` | the C/C++ plan's step 16, in-process: counting, memory, leaks, timing, `expect_grows_like`, `guarded_arena`, the reference run and `EXPECT_SAME`, valgrind | 4 |
| A5 | python-pytest `chore/c-cpp-1.2.0` | README's unit-test sections from the draft, with "In-process (insecure)"; release 1.2.0 | 1 |
| A6 | recipes | `pedagog-c-cpp:1` at 1.2.0 | 0.5 |
| A7 | examples (plan #259) | `avl-cpp` and `allocator-c`, with `isolation: in-process` | 2 |
| A8 | pedagog `test/in-process-e2e` | ARCHITECTURE; a pointer atop the C/C++ plan; submodule bumps; the kind e2e grades `avl-cpp` in-process (passing, crashing, non-compiling, and a forging submission that passes, as documented), and the same assignment under the default `isolated` with the warning | 1.5 |
| P2 | python-pytest `feat/isolated-spelling`, then recipes | both launchers take only `isolated`/`in-process` (flag and `PEDAGOG_ISOLATION`), c-cpp's included, since 1.0.0 shipped `process` (Q25); `plugin.py`; tests; README "Isolated"; corpus titles; the next minor release of each (Q24; c-cpp's is 1.1.0, the rename only, Q26); recipes: both entries bumped and the comments that say `process` (merge commit) | 1.5 |
| P1 | pedagog `refactor/isolated` | the rename (Q1/Q2), a clean break: core's `Isolation` (no alias), problem messages, describe, the store migration (values and `CHECK`s; no claimed number, #309: the next free one at merge) and `.sqlx`, the store test `migration_numbers_are_unique` if not already added (#309); it lands before the validation samples' cross-check (#309); jobs' texts and testdata, k8s passing `isolated` (Q17), api and web tests, tests; ARCHITECTURE, GLOSSARY; P2's recipes bump in the same PR | 2.5 |
| P5 | pedagog `feat/ran-in-process` | `run.isolation` read from `results.yaml` (Q21), recorded per run and build (migration), the warning with the build's upload warnings and in `hammer upload`, and the "In-process (insecure)" badge on the staff build page and run details | 2.5 |

About **30.5 hours** to graded unit tests, after the (now merged) stack (was 22.5: +3 A2's
parallel private compiles, the fallback and the reported mode; +6.5 the platform's P1, P2
and P5; −1.5 A8, whose badge moved to P5). The clean break moves half an hour from P1 (no
aliases or wire mapping) to P2 (the recipes bump that lands with P1).

### Isolated mode and the cross-check (pedagog-c-cpp 1.3.0)

The C/C++ plan's steps, re-estimated:

| # | Was | What changes | Hours (was) |
| --- | --- | --- | --- |
| 10 | `feat/c-cpp-link` | the macros, options and values exist (A1); left: the link runtime, `hello`, lockstep, framing, the validator's build of the header | 3 (6) |
| 11 | `feat/c-cpp-rewrite` | unchanged; developed against the cross-check corpus | 14 |
| 12 | `feat/c-cpp-template-helpers` | unchanged | 5 |
| 13 | `feat/c-cpp-standins` | unchanged | 8 |
| 14 | `feat/c-cpp-orchestrate` | report → `scoring.py`, crashes and stdout exist (A2); left: per-case pairs, CPU pinning, validator compiles | 3 (5) |
| 15 | `feat/c-cpp-c` | the C header exists (A3); left: remote pointers, `goto` events, structs | 3 (5) |
| 16 | `feat/c-cpp-measure` | done in A4; left: the runner side's `insecure` message and `EXPECT_SAME` through the validator | 1.5 (4) |
| B1 | new: `feat/c-cpp-cross-check` | both modes, pairing, the allowed differences, the repeat for nondeterminism, the error, `PEDAGOG_CROSS_CHECK` (Q11), grading's run after the graded one | 4 |
| P3 | pedagog `feat/test-env` | `PEDAGOG_ISOLATION` and `PEDAGOG_CROSS_CHECK` on every test container (k8s `grade.rs`, `validate.rs`), chosen by jobs per run; `--isolation` dropped from the command (Q23); `testing.cross_check` in core with friendly errors, stored with the build's settings (Q19); tests | 3 |
| P4 | ~~pedagog `feat/validate-starter`~~ | **folded into the validation-samples work** (#289): the starter is a sample, with no separate run, key or `starter_results` column | 0 (5) |
| B2 | new: `test/c-cpp-corpus` | the corpus and its CI job, with `differs` for forging submissions; steps 11–16 add their cases within their own hours | 3 |
| 17 | `feat/c-cpp-release` | 1.3.0 | 3 |
| 18 | recipes | libclang 18; the examples exist (A7): drop their `isolation: in-process` | 1.5 (3) |
| 19 | pedagog `test/c-cpp-e2e` | the e2e exists (A8); add the isolated mode, with the forging submission failing | 2.5 (3) |

About **54.5 hours** for the isolated mode and the cross-check (was 51.5: +3 P3; B1 trades
the grading option, now P3's, for reading the variable). P4's 5 hours moved to the
validation-samples work (#289).

### Totals

- **About 85 agent hours** after the merged stack (was 74): 30.5 to graded unit tests (A1–A8,
  P1, P2, P5) and 54.5 for the isolated mode and the cross-check (steps 10–19, B1, B2, P3),
  against 56 for steps 10–19 as planned. The platform's changes (P1–P3, P5) are 9.5 of it.
  P4 moved to the validation-samples work (#289).
- **Graded unit tests after about 30.5 hours** instead of about 56.
- The HSPT problems (I/O only) are unaffected.
