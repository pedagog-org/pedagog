# Testing C and C++ assignments (pedagog-c-cpp)

C and C++ tests run through **pedagog-c-cpp**, a package beside pedagog-pytest (same repo,
released together), installed by an addon of the C/C++ compilers. Authors write ordinary
tests; a rewriter built on libclang splits each test into a **runner**, which contains the
student's code and runs only the calls into it, and a **validator**, which never contains
student code and decides every check. Everything happens at run time, inside
`/pedagog/bin/run-tests`; pedagog itself doesn't change. The authors' README draft is
[2026-12-21-cpp-testing-README-draft.md](2026-12-21-cpp-testing-README-draft.md); it is the
surface this plan builds.

- **Status:** draft for review. The second revision (runner and validator) stands; this one
  renames the package, adds the `INSECURE_` spellings, and moves all work to run time
  (Q159–Q171).
- **Consumers:** an original C++ AVL tree, UCF HSPT 2022 problems (one assignment each),
  and an original C memory allocator (see Worked examples).

## Rationale

- **Most of the course archive is C and C++:** the AVL tree, the contest problems, the
  allocator, the instruction-set interpreter. Today only Python is graded.
- **C fails differently.** A segfault, an infinite loop or a leak must fail one case, with
  what it printed and where it crashed, not the whole run.
- **Complexity and memory are part of the grade** in data structures and OS courses.
- **In-process checks can't be trusted.** Linking tests with the student's code lets that
  code read the expected values and report "passed" itself. Python's process isolation
  doesn't allow that, and C and C++ shouldn't either.
- **Authors must not have to think about it.** The split has to come from ordinary test
  code, exactly, not from markers or guesses. Where something can't be verified, the
  spelling says so (`INSECURE_`), and a plain spelling there is an error.
- **pedagog stays framework-agnostic.** Its renderer, platforms and OS layers know nothing
  about C or C++; a test framework is an addon that runs at test time.
- **Only who needs it pays for it.** Python assignments get no libclang, no Rust module and
  no C headers.
- **Parity:** every pedagog-pytest feature exists for C and C++, through one scoring engine.

## Decisions

### Packaging and run time (Q159–Q171)

- **The name is `pedagog-c-cpp`,** never "native": other languages may follow, each its own
  package. Python module `pedagog_c_cpp`; headers `pedagog.hpp` (C++) and `pedagog.h` (C);
  config `tests/c-cpp.yaml`.
- **A separate package (Q171),** in `pedagog-org/python-pytest`, released with
  pedagog-pytest. It's installed only through an addon of the C/C++ compilers,
  `toolchains: [python:3.12, gcc:13+pedagog-c-cpp:1]`. If tests have a `c-cpp.yaml` and the
  addon isn't installed, `run-tests` stops: "these tests need the pedagog-c-cpp addon: add
  `+pedagog-c-cpp:1` to your gcc toolchain".
- **Everything at run time (Q166 no, Q167):** no build hook, no renderer stage, no pedagog
  core change. When `run-tests` finds `tests/c-cpp.yaml`, the C/C++ runner rewrites the
  tests, compiles the validators (as `grader`), compiles the student's files once (as
  `runner`), links each case, runs runner and validator, and scores. The same path serves
  validation (`run-tests --code /pedagog/solution`), grading pods, a student's workspace
  (visible tests) and hammer locally. Each grading pod redoes the rewrite and the validator
  compiles; caching comes later, only if the spike shows it's needed.
- **The rewriter (Q169)** is a Rust crate in the same repo, with two features: `python` (a
  PyO3 module the C/C++ runner imports in-process) and `cli` (`pedagog-rewrite tests/ out/`,
  which writes both programs of every test for authors to read). maturin builds the wheels
  per architecture (Linux x86_64 and aarch64, abi3 for Python 3.10+) in the release
  workflow. PyO3 and maturin are approved.
- **libclang is loaded at run time (Q170),** through clang-sys's `runtime` feature, never
  bundled. The addon's recipe installs the version we need from the OS's packages (Ubuntu
  22.04: libclang 15). The module checks the version at startup and fails clearly if it's
  wrong. libclang 15 has no `clang_getCursorBinaryOperatorKind` (17+), so operator kinds are
  read from tokens; the spike confirms 15 exposes every construct we need.
- **Insecure spellings (Q159):** whatever the validator can't verify is spelled `INSECURE_`
  (macros), `insecure::` (C++ functions) or `pedagog_insecure_` (C functions). A plain
  spelling on a risky pattern is an upload error naming the insecure form:
  - two student values compared → `INSECURE_EXPECT_EQ` (with their own `==`);
  - a student's yes/no → `INSECURE_EXPECT_TRUE`;
  - checks in flow driven by student values → `insecure::follow(…)`;
  - measurements in the student's process → `INSECURE_TIMING_TEST`,
    `insecure::memory_usage()`, `INSECURE_EXPECT_NO_LEAKS() { … }`.

  Sanitizers stay a safety net: a memory error they find fails the case.
- **Versions:** pedagog-pytest 3.1.1 is released. The C/C++ release is pedagog-pytest
  **3.2.0** (it learns to find the C/C++ runner) together with **pedagog-c-cpp 1.0.0**
  (I/O tests and special checks; recipe `pedagog-c-cpp:1`, requiring pedagog-pytest ≥ 3.2).
  Unit tests follow as pedagog-c-cpp 1.1.0, the same recipe major.
- **Order (Q163):** spike → the steps for I/O grading → the HSPT problems → the rest.
- **Python parity the other way (Q160)** (default all-or-nothing scoring, `EXPECT_SAME`,
  the insecure rule) gets its own plan later.

### The split (Q126–Q150)

- **Three layers, one link.** The orchestrator (pedagog-c-cpp's pytest plugin, as `grader`)
  builds and launches cases, applies limits, runs I/O tests and Python checks, and scores.
  For each unit-test case it starts a runner (as `runner`, containing the student's code)
  and a validator (as `grader`, never containing student code), joined by one ordered,
  two-way link (a Unix socketpair).
- **Follow the test code.** Both programs run *all* of the test's code. The only
  difference: calls into the assignment's code run only in the runner, which sends their
  results; the validator gets them through generated stand-ins and evaluates every check
  itself. "The assignment's code" is exact: names declared in the interface files, by
  declaration location. No taint analysis or slicing.
- **Runner copy:** each check shrinks to its calls into student code, whose values are
  sent; expected sides never appear. **Validator copy:** full checks, evaluated on the
  received values.
- **Lockstep control flow:** every control decision (`if`, loops, range-for, `switch`,
  `?:`, `&&`, `||`, `catch`) is computed in both and compared; a mismatch fails the case,
  naming the line. This also catches tampering and memory corruption.
- **Validator-only values (Q146):** test values that never go directly to student code (not
  an argument, address never taken) exist only in the validator, as do values used only
  in checks. Any expression reading them is computed by the validator; when the runner
  needs one (say, `if (guess == secret)`), it asks over the link. No markers.
- **Escaped test data (Q145):** test data passed by address or non-const reference, and what
  is reachable through test-allocated blocks (test `malloc`/`new` tracked by size), is
  hashed in the runner after every student call, destructors included. Changed contents
  are sent, and the validator updates its copy. Blocks the test never reads again aren't
  tracked; `guarded_arena` memory is handed over and read remotely.
- **Stand-ins (Q148)** are generated from the starter's headers (or `interface:` in
  `c-cpp.yaml`, e.g. `tests/interface.hpp`), never from the submission, so the validator
  contains no student-written text. Same names and signatures; their bodies read the link:
  - value results → typed values; `void` → "returned";
  - objects and pointers → object ids or null, so `== nullptr` and `p == q` work;
  - exceptions → type and `what()`, rethrown so the test's `try`/`catch` follows;
  - callbacks (test lambdas passed to student code) → "called with …"; the validator calls
    its own copy, so checks inside callbacks work, and `Counted<T>`'s comparisons are
    counted on the validator's side (Q162);
  - `operator<<` → text; iterators, templates, free functions, statics and `extern` globals
    are stand-ins too;
  - field reads of assignment types (`n->key`) are rewritten in both copies at the same
    point (not converted lazily, which would break ordering);
  - C: the same, plus remote pointers, so each `r[i]` read is sent.
- **Plain data types (Q147)** in the interface (aggregates without member functions) are
  copied into the validator as data, not stand-ins.
- **Conversions:** a student value converts to the interface's declared type only when
  lossless; otherwise the case fails naming the function and both types (`double` 2.5 vs
  `int`). A removed or renamed member is the runner's compile error. A student macro that
  breaks the link fails safely (lockstep or framing error).
- **Deduced types (Q150):** `auto s = t.size()` is pinned to the interface's type in both
  copies; assignment types (handles, iterators) keep `auto`.
- **The student side is detected (Q133),** with no argument-order convention; a check that
  doesn't touch student code at all is an upload error.
- **Side effects in checks (Q139)** are hoisted into a variable before the check, run in
  both programs, left to right.
- **Static checks** (at upload, and locally through hammer): the insecure rule above;
  control flow inside authors' own macros is refused (Q127: "write it out, or use a
  function"); pointers in checks only as null, identity or `EXPECT_ALIGNED` (Q162), and
  check-only locals move to the validator automatically (Q128).
- **Exceptions (Q129):** `EXPECT_THROWS_AS`/`EXPECT_NOTHROW`; any other exception escaping
  a test fails the case, naming it.
- **Randomness (Q134):** `rand()`, `std::random_device` and `time()` in test code are
  redirected to pedagog's seeded sources, separate from the student's `rand()`.
- **Floats (Q135)** compare within a relative 1e-9 by default, overridable (`within`).
- **Threads (Q137):** checks and test control flow only on the test's main thread; student
  code may use threads. Documented; concurrency testing is a later ticket.
- **The reference (Q102):** the validator doesn't need `solution/`. It's used for
  `EXPECT_SAME`, for timing, and for validating the assignment as today. One reference;
  comparators (`same_items`, `within`) and predicates (`EXPECT_THAT`) cover several right
  answers. Named extra references (`solutions/brute/`) are deferred.
- **Builds (Q138/Q98):** each case compiles as its own small translation unit; the
  student's files compile once per submission, and cases link against them.
- **Timing (Q149)** counts only time inside student calls, in the runner; the link is
  buffered (flushed when full, at case end, or when the runner needs an answer).
- **Scoring blocks (Q162):** `POINTS(n, reason) { … }` and `…_ON(item, …)`, one spelling for
  C and C++. A test with `points` and no scoring calls earns all of them when every check
  passes (Q91).
- **C (Q132)** works the same way, with tests written in C: `EXPECT_EQ_N` for arrays whose
  length isn't in the type, `EXPECT_ABORTS`/`EXPECT_EXITS` instead of exceptions, `goto`
  labels emit lockstep events, `setjmp`/`longjmp` are refused, plain structs are serialized
  from their fields.
- **No seccomp (Q120):** the runner holds no secrets (Security model).
- **No doctest:** the validator evaluates checks with our own macros, and the rewriter knows
  each check's sides from the AST, so it prints both values itself; each process runs one
  test, so no registry or test runner is needed.

### Approved earlier (Q63, Q66, first review)

- Student code compiles once per submission, as `runner`, with fixed flags. A build that
  fails is one clear failure (`run.status: error`), not one per test.
- **One process per test case** (here, a runner and its validator), with limits on time,
  memory and output; a crash fails only its case, with the signal, what it printed and a
  sanitizer report.
- **Complexity:** structure invariants; operation counting (`Counted<T>`, `count_ops`,
  `expect_grows_like`); then timing at doubling sizes against the reference, on the same
  machine, with generous slack.
- **Memory:** AddressSanitizer + UBSan per case; LeakSanitizer at exit **reports** leaks
  (doesn't fail); counting wrappers behind the insecure memory helpers; valgrind opt-in.
- **I/O tests** as a folder with an optional `cases.yaml`; with no `cases.yaml` a case is
  pass/fail, **0 points**, like an undecorated Python test.
- **Special checks** in Python only. `pedagog.hpp`/`pedagog.h` are MIT.
- An optional **"Compiles cleanly"** test; **`pedagog-test`** for students later.
- **HSPT:** the public packet and judge data, one assignment per problem, the problem's
  pages as a PDF in the starter, credit in the assignment's and the starter's READMEs.

## Design

### Packages and recipe

| Piece | Where | Ships |
| --- | --- | --- |
| pedagog-pytest 3.2.0 | `python-pytest` repo, `src/pedagog_pytest` | `run-tests` finds `tests/c-cpp.yaml`, loads pedagog-c-cpp's plugin from its install path, or fails naming the addon |
| pedagog-c-cpp 1.0.0 | same repo, `c-cpp/` | the Python orchestrator and pytest plugin (`pedagog_c_cpp`), the headers (MIT), the link runtime's sources, the PyO3 rewriter module; wheels per architecture |
| `pedagog-rewrite` | same crate, `cli` feature | a release binary per architecture, for authors |
| recipe `toolchains/ubuntu-22/pedagog-c-cpp/1.yaml` | recipes | installs `libclang1-15` and `libclang-common-15-dev` (clang's builtin headers) and unpacks the wheel into `/opt/pedagog/c-cpp`; gcc 12 and 13 declare it as an addon |

- **No order constraint on python:** the addon unpacks its wheel (a zip) into
  `/opt/pedagog/c-cpp` rather than installing it with pip, so it doesn't need python or the
  pedagog-pytest venv to exist yet. pedagog-pytest adds that path when it loads the plugin.
- **One wheel per architecture:** the PyO3 module is built abi3 (Python 3.10+), so it
  works with whichever python the assignment picks.

### A run (validation, grading, workspace, hammer)

1. **Find the config.** `run-tests` (as root) sees `tests/c-cpp.yaml`, checks the addon is
   installed, and starts pytest as `grader` with the C/C++ plugin; the runner server
   starts as `runner`, as today.
2. **Rewrite** (as `grader`, in its private work dir): the plugin loads libclang (checking
   its version) and the rewriter module, parses each test file against the interface, runs
   the static checks, and writes per case the runner copy, the validator copy, the
   stand-ins, and a manifest (metadata, items, parts, visibility, limits). A static error
   fails the run (validation reports it; locally, hammer prints it).
3. **Compile the validators** (as `grader`); they stay in the grader's work dir (0700).
4. **Compile the student's code** once (`exec` as `runner`; sanitized and optimized
   objects). If it fails: `run.status: error` with the diagnostics, sanitized for students;
   no case runs.
5. **Each unit case:** the grader `put`s its runner copy into the runner's scratch dir; the
   runner compiles it and links it with the student's objects. A link error fails the cases
   that call the missing name ("your code doesn't define `AVL<int>::remove(int)`, which the
   tests call").
6. **Run it:** the orchestrator creates a socketpair, starts the validator (as `grader`)
   with one end, and passes the other to the runner server with the `exec` request
   (`SCM_RIGHTS`), which starts the runner with limits in a fresh scratch directory. The
   validator reports check outcomes and scoring calls to the orchestrator on its own pipe;
   the orchestrator replays them into `scoring.py`'s `Rubric`/`Score` tree.
7. **Ends:** the case ends when the validator finishes. A runner crash or timeout ends it
   early: points earned stand, later checks are unevaluated, and the error names the
   student call that was running.
8. **I/O cases and Python checks** don't use the link: the grader sends stdin and compares
   outputs itself.

The runner server gains `exec(argv, stdin, limits, link_fd)`, `put` and `remove`.

### The reference: `EXPECT_SAME` and timing

There's no build step to record into, so the reference runs where it's needed:

- **In the same pod, before the student's cases.** For each case with `EXPECT_SAME` or a
  timing test, the orchestrator compiles that case's runner copy against `/pedagog/solution`
  and runs it with its validator, **both as `grader`** (the solution is trusted, and the
  runner user must not read it). It keeps the values at each `EXPECT_SAME` occurrence, and
  the reference's times, in memory for the student's run.
- **Costs** one more compile and run per such case, which timing needed anyway. No storage
  and no platform change.
- **If the spike shows it's too slow:** keep the validation run's values with the build (a
  generic "files a validation leaves for grading" feature in jobs, fetched by grading pods'
  `fetch-context`). That is a platform change, so it waits until it's needed.

### The link protocol

Length-prefixed binary frames, in order, buffered both ways:

| From | Message |
| --- | --- |
| runner | `returned(value)`, `returned_void`, `object(id)`, `null`, `threw(type, what)` |
| runner | `called(callback, args)`: student code called a test lambda; the validator runs its own and sends back the result |
| runner | `field(value)`, `read(value)` (C remote pointers) |
| runner | `escaped(block, bytes)`: changed test data after a call |
| both | `decision(line, kind, value)`: compared in lockstep |
| runner | `ask(expr)`: needs a validator-only value; the validator answers |
| runner | `insecure(timing, memory, leaks)`: the insecure measurements |
| runner | `sanitizer(report)` |
| runner | `stdout_mark`: output so far belongs before this point, so the case's stdout interleaves student and test output at call boundaries |

Malformed frames, unknown ids, or a value of the wrong type fail the case ("your program
sent something the test didn't expect at insert_test.cpp:12").

### Parity table

| pedagog-pytest | C/C++ unit tests | I/O tests (`cases.yaml`) |
| --- | --- | --- |
| `@rubric_item(name, points, id, clamp, extra_credit)` | `PEDAGOG_TEST(name, points(n), id(..), clamp(..), extra_credit(..))` | an entry with `name`, `points` |
| `@rubric(R, id, name)`, `Rubric`, `item(...)` | `PEDAGOG_RUBRIC(R, item(...))`, `PEDAGOG_RUBRIC_TEST(R, name, ...)` | `items:` |
| `part(...)`, `worth=`, per-part `score`/`feedback` | `part(member, R, name, points(..), worth(..), score(..), feedback(..))` | `parts:` |
| undecorated: pass/fail, 0 of 0 | `PEDAGOG_TEST(name)` | `points: 0`, the default |
| `@number`, `@visibility` (all parts and levels), `@solution_expect` | `number(..)`, `visibility(..)`, `hidden(..)`, `expect(fail)` | `number`, `visibility`, `expect` |
| `@timeout`, `--pedagog-timeout` | `timeout(s)`, `defaults.timeout` | `timeout` |
| `award`, `set`, `nil`, `attempt`, `check` block, step ids | `AWARD`, `SET`, `NIL`, `ATTEMPT`, `POINTS(n, reason) { }`, `step("id")`, `…_ON(item, …)` | each case is a check step |
| `assert` with message → feedback | `EXPECT_*(…, "message")` | `message:` per case |
| parametrize ids `id[param]` | `PEDAGOG_TEST_EACH` | one test per case |
| stdout capture, 1 MiB | student and test output, interleaved at calls | the diff |
| `error`/`error-sanitized` | check values, crashes, sanitizer reports, sanitized | the diff |
| `run.status: error` | the student's code doesn't compile | same |
| fresh process per test | a runner and a validator per case | a process per case |
| `pytest.raises(T)` | `EXPECT_THROWS_AS(expr, T)` | n/a |
| fixtures, `conftest.py` | helper functions and types in `tests/unit/*.hpp` | n/a |

**Not clean, and what we do:**

- **`award`/`set`/`nil`/`attempt` in I/O tests:** no code to call them; use a Python check.
- **Computed metadata:** options must be constant expressions (libclang evaluates them);
  `PEDAGOG_TEST_EACH` covers loops.
- **`isolation: in-process`:** meaningless for C/C++ tests; `hammer upload` warns that it
  has no effect.
- **New conveniences** (default all-or-nothing scoring, `EXPECT_SAME`, the insecure rule)
  don't exist in Python yet (Q160, its own plan).

### Limits per case

| Limit | How | Default |
| --- | --- | --- |
| time | wall-clock kill of both processes, `RLIMIT_CPU` as a backstop | 10 s |
| memory | `RLIMIT_AS` on the optimized build; ASan's `hard_rss_limit_mb` on the sanitized one | 256 MiB |
| output | capped reads; over it fails the case | 1 MiB per stream |
| processes, files, stack, cores | `RLIMIT_NPROC` 64, `RLIMIT_FSIZE` 16 MiB, `RLIMIT_STACK` 8 MiB, no cores | |
| compile | 60 s and 1 GiB per compiler call | |

### Sanitizers and memory

- Fixed flags: sanitized `-g -O1 -fno-omit-frame-pointer -fsanitize=address,undefined
  -fno-sanitize-recover=all`; optimized `-O2 -g`; `-fdiagnostics-format=json` for
  diagnostics we sanitize.
- Crash reports name the signal in words, the student call that was running, what was
  printed, and the sanitizer's frames in the student's files only.
- Counting wrappers (`operator new`/`delete`; `--wrap=malloc,free,calloc,realloc` for C)
  record live blocks, peak and allocation sites in the runner, for the insecure helpers.

### Security model

- **What the runner contains:** the student's code, and its case's runner copy: the calls
  into the student's code with their arguments, control flow, and the values it needs. No
  expected values, no other case, no validator-only values (asked for one at a time, and
  only when the test's own flow needs them).
- **What it can't read:** `/pedagog/tests`, `/pedagog/solution`, the grader's work dir (the
  rewritten validators, the compiled validators, the reference's values), I/O expected
  outputs (they never leave the grader). It can't `ptrace` the validator (another uid).
- **How forging fails:** there's no "passed" message; the validator decides every check
  against values only it holds. Made-up values only help if they're right, and the runner
  never sees what right is. Diverging from the test's flow fails at the next decision.
  Malformed frames fail the case.
- **What's left is spelled `INSECURE_`:** measurements in the student's process, a student's
  own yes/no, student-to-student comparisons, student-driven loops. Plus the bits a test's
  own flow reveals by asking (a guessing game reveals what it's meant to). A student can
  always break their own grading.
- **The validator contains no student text:** stand-ins come from the starter, so a
  student header can't `#include "/pedagog/solution/…"` or `#embed` anything into a
  grader-run program. The runner copy compiles as `runner`, with only its own case present.
- **libclang parses only the tests and the starter's headers,** as `grader`; never the
  submission.
- **Why no seccomp:** it would protect secrets in the runner, and there are none. uid
  separation and file modes guard the files, the pod's limits guard the node, and its
  network policy denies egress. Seccomp would add a policy to maintain without protecting
  anything.

### Results mapping

- **Unit test:** one results test; `node` `unit/insert_test.cpp::Insert keeps keys in
  order`; `id`, `number`, `name`, `visibility`, `solution-expect` from the manifest (the
  grader's, not the runner's); `items` and steps from the validator's report; `stdout`
  interleaved; `error` holds the failed checks' values ("rotation_test.cpp:41:
  t.root()->key was 10, expected 20"), crashes and sanitizer reports; `error-sanitized`
  drops absolute paths, addresses and harness frames.
- **Status:** `pass`; `fail` for failed checks, crashes, timeouts, limits, lockstep
  mismatches and bad conversions; `error` when the case couldn't build (a name the student
  didn't define) or the harness broke.
- **I/O test:** one test per entry or case, each case a check step; the diff in `error`.
- **Run error:** student code that doesn't compile → `run.status: error`, recorded by
  pedagog as a `load` error with the diagnostics. A static error in the tests is also a run
  error, which fails validation with the file and line.
- **Nested feedback:** parts become format-3 `parts`, unchanged.

### Validation

Static (in every run's rewrite, so validation and `hammer` locally both report them):

- the static checks and the insecure rule (README, "Limits of unit tests");
- every name the tests call is declared in the interface; options are constant; test
  names unique per file;
- every `.in` has a `.out`; every `cases.yaml` glob matches; no case in two tests.

In the validation run:

- the solution compiles cleanly and passes everything not marked `expect(fail)`;
- warnings: timing tests whose reference time at the largest size is under 50 ms; I/O
  tests worth no points.

## Worked examples

### 1. AVL tree (original, C++)

Students implement `AVL<K>` and a command interpreter (`insert 5`, `delete 5`, `find 5`,
`inorder`, `preorder`, `height`) over several files.

```text
avl-cpp/
  assignment.yml       # upload; toolchains [python:3.12, gcc:13+pedagog-c-cpp:1]; framework pytest:3
  starter/  avl.hpp avl.tpp interpreter.hpp interpreter.cpp main.cpp Makefile samples/
  solution/ (the same files)
  tests/
    c-cpp.yaml         # language c++17, sources ["*.cpp"], program main.cpp
    unit/
      checks.hpp           # is_avl(), height_bound(): the author's own helpers
      insert_test.cpp  rotation_test.cpp  delete_test.cpp
      complexity_test.cpp  memory_test.cpp
    io/
      cases.yaml  basic.in basic.out  mixed.in mixed.out  hidden/random-1k.in .out
```

```cpp
// tests/unit/rotation_test.cpp
#include <pedagog.hpp>
#include "avl.hpp"
#include "checks.hpp"

PEDAGOG_TEST("Rotations", points(8), number("1.2")) {
    POINTS(4, "right rotation") {
        AVL<int> t;
        for (int k : {30, 20, 10}) t.insert(k);
        EXPECT_EQ(t.root()->key, 20, "the root should be 20 after inserting 30, 20, 10");
    }
    POINTS(4, "left-right rotation") {
        AVL<int> t;
        for (int k : {30, 10, 20}) t.insert(k);
        EXPECT_EQ(t.root()->key, 20, "the root should be 20 after inserting 30, 10, 20");
        EXPECT_TRUE(is_avl(t.root()));     // the author's helper walks the student's nodes
    }
}
```

How it splits (`pedagog-rewrite` shows both):

- **runner copy:** `t.insert(30)` … ; `send(t.root()->key)`; `is_avl`'s field reads
  (`n->left`, `n->key`) are sent as they happen; the loop decisions are sent.
- **validator copy:** the stand-in `insert` waits for "returned"; `t.root()` gets an object
  id; `->key` reads the sent value; `EXPECT_EQ(…, 20)` and `is_avl` run here. `20` and the
  message never exist in the runner.

```cpp
// tests/unit/complexity_test.cpp
PEDAGOG_TEST("Find is O(log n) comparisons", points(4), number("3.1")) {
    expect_grows_like(log_n, sizes(1 << 10, 1 << 16), [&](std::size_t n) {
        AVL<Counted<int>> t;
        for (int k : shuffled(n, 3)) t.insert(k);
        return count_ops([&] { for (int k = 0; k < 100; ++k) t.find(k); }).comparisons / 100.0;
    });
}

INSECURE_TIMING_TEST("Insert is fast", sizes(1 << 14, 1 << 17), slack(4), points(2), number("3.2")) {
    AVL<int> t;
    for (int k : shuffled(n, 7)) t.insert(k);
}

// tests/unit/memory_test.cpp
PEDAGOG_TEST("Destructor frees every node", points(4), number("4.1")) {
    INSECURE_EXPECT_NO_LEAKS() { AVL<int> t; for (int k : shuffled(500, 1)) t.insert(k); }
}
```

What students see for each outcome is in the README draft's "What students see".

### 2. UCF HSPT 2022 (contest problems, C or C++)

I/O only, so the rewriter and libclang aren't involved; these come right after the I/O
steps.

```text
hspt22-<problem>/
  assignment.yml       # upload; include ["*.c", "*.cpp"], exactly one file
  README.md            # credit: UCF High School Programming Tournament 2022
  starter/ README.md (credit)  <problem>.pdf  sample.in sample.out
  solution/<problem>.cpp
  tests/
    c-cpp.yaml         # language: auto; defaults.stack_mb: 64
    io/ cases.yaml  sample.in sample.out  judge.in judge.out
```

```yaml
# tests/io/cases.yaml
defaults: { compare: tokens, build: optimized, timeout: 1, memory_mb: 256 }
tests:
  - name: Contest problem
    id: problem
    items:
      - { name: sample, cases: sample, points: 0 }
      - { name: judge data, cases: judge, points: 10, scoring: all,
          visibility: { stdout: hidden, error: hidden } }
```

### 3. Memory allocator (original, C)

```c
/* mm.h: the interface (from the starter) */
typedef enum { MM_FIRST_FIT, MM_BEST_FIT } mm_policy;
int    mm_init(void *arena, size_t size, mm_policy policy);
void  *mm_alloc(size_t size);       /* 16-byte aligned, or NULL */
void   mm_free(void *ptr);
size_t mm_largest_free(void);
```

```c
// tests/unit/policy_test.c
#include <pedagog.h>
#include "mm.h"

PEDAGOG_TEST("Best fit takes the smallest hole that fits", points(4), number("2.2")) {
    struct arena a = guarded_arena(1 << 16);     /* handed over; touching outside crashes */
    REQUIRE_EQ(mm_init(a.data, a.size, MM_BEST_FIT), 0);
    void *big = mm_alloc(300), *x = mm_alloc(16), *small = mm_alloc(100), *y = mm_alloc(16);
    mm_free(big);
    mm_free(small);                               /* holes of 300, then 100 */
    EXPECT_EQ(mm_alloc(90), small, "best fit should reuse the 100-byte hole");
}

PEDAGOG_TEST("Blocks are aligned", points(2), number("1.1")) {
    struct arena a = guarded_arena(1 << 20);
    mm_init(a.data, a.size, MM_FIRST_FIT);
    static const size_t sizes[] = {1, 7, 16, 100, 4000};
    for (size_t i = 0; i < 5; i++)
        EXPECT_ALIGNED(mm_alloc(sizes[i]), 16);
}
```

- Pointer checks are null, identity (`== small`) or `EXPECT_ALIGNED`; `p < q` is refused.
- **No overlaps:** the test writes a pattern into each block (writes through student
  pointers are remote in C) and checks it after later calls.
- **Coalescing:** fill the arena with 64-byte blocks, free two neighbours, and expect
  `mm_alloc(128)` to return the first one's address (only a coalesced hole fits it).
- **Fragmentation:** traces with known peak live bytes; `mm_largest_free()` and the highest
  address handed out give utilization, against the author's thresholds, validated against
  the solution.
- **Timed stress:** `INSECURE_TIMING_TEST` over 2¹⁴ to 2¹⁷ random operations, slack 8.
- `pedagog_insecure_memory_usage(…).malloc_calls == 0` checks the arena is used instead of
  `malloc`.

## Alternatives considered

- **In-process checks reporting over fd 3** (the first revision). Simple, but the student's
  code shares the process: it can read expected values and write "passed" lines.
- **Observe and compare in-process:** the runner runs the whole test and records student
  values; a checker compares them afterwards. The test's flow would need the expected
  values in the runner, and flow that depends on student values can't be checked
  afterwards.
- **`RUN { }` / `VALIDATE { }` blocks written by authors.** Exact, but every test gets
  harder to write, and a mistake leaks or breaks silently.
- **Compiler coverage instrumentation** to compare control flow. Sees branches taken, but
  doesn't keep expected values out of the runner.
- **A validator that re-runs the test against `solution/`** and compares. Diverges whenever
  flow depends on student values, and needs a solution that's deterministic in the same
  way. The solution is used only for `EXPECT_SAME` and timing.
- **Taint-based slicing** to decide what goes where. Over- or under-approximates (guesses);
  declarations in the interface files are exact.
- **Seccomp on the runner.** Nothing secret to protect there.
- **Stand-ins from the student's headers.** The validator would contain student text (an
  `#include` of the solution, `#embed`).
- **A build-time rewrite stage in pedagog's renderer** (the second revision). Would make
  pedagog's renderer know about one test framework, and grading pods would depend on what
  the image build did. Run time keeps pedagog agnostic and gives every place (validation,
  grading, workspace, hammer) one code path.
- **A rewriter image (ghcr) or bundled libclang.** A second artifact to pin and keep
  multi-arch, and about 100 MB of libclang in every image. The OS's libclang package,
  loaded at run time, is maintained by the distribution.
- **C/C++ inside pedagog-pytest** (one package). Every Python assignment would carry
  libclang, the Rust module and the headers.
- **The rewriter in Python** (libclang's Python bindings). Untyped AST handling for this
  much code is fragile; Rust with clang-sys is typed and matches pedagog.
- **doctest** (approved in Q74): not needed once the validator evaluates checks itself.
- **GoogleTest (BSD-3-Clause), Criterion (MIT), Catch2 (BSL-1.0):** all check inside the
  student's process and none splits tests; their crash isolation is what our per-case
  processes already give.
- **A native runner instead of pytest:** a second results writer and scorer; parity would
  drift, and Python special checks would be impossible.
- **valgrind only:** 20–50× slower, which breaks timing and time limits on the Pis. Kept as
  an opt-in per test.

## Open questions

1. **The config's name.** `tests/c-cpp.yaml` (as above), or one generic file for every
   language, `tests/pedagog.yaml` with a `c-cpp:` section? The generic file keeps one
   place for a multi-language assignment; the per-language file makes it obvious which
   package an assignment needs. Recommended: `c-cpp.yaml`, since each language is its own
   addon.
2. **Run-time cost on a Pi:** the rewrite, the validator compiles and the per-case compiles
   happen in every grading pod. If the spike shows minutes rather than seconds, which first:
   precompiled headers, caching the rewrite and validators per build (a jobs change), or
   compiling cases in parallel?

## Rollback

- Opt-in: only tests with `c-cpp.yaml` use it, and only images with the addon carry it.
  Python assignments don't change, and pedagog itself has no C/C++ code to revert.
- Remove the `pedagog-c-cpp` recipe (and the gcc recipes' addon entry) and the examples;
  pedagog-pytest 3.2.0's only change is finding the plugin, so it can stay, or its recipe
  can go back to the 3.1.1 bundle.

## Steps (PRs)

Hours are **agent hours** (agents write the code and tests; for scale, three pedagog-pytest
bug fixes with tests took an agent about 20 minutes). They'll be re-estimated after the
spike (Q165).

| # | Repo, branch | What | Hours |
| --- | --- | --- | --- |
| 0 | spike (not merged) | libclang 15 via clang-sys `runtime` on aarch64 and x86_64 exposes every construct (operator kinds from tokens, `CXXOperatorCall`, lambdas, range-for, templates; what stays unexposed); PyO3 abi3 wheel on aarch64; ASan on the Pis' kernels; LSan in a grading pod; link throughput on a Pi; per-case compile time and the run-time cost of rewrite + validators | 5 |
| 1 | python-pytest `feat/c-cpp-package` | the `pedagog-c-cpp` package skeleton and plugin; pedagog-pytest 3.2.0's `run-tests` finding it, or failing with the addon's name | 3 |
| 2 | python-pytest `feat/c-cpp-exec` | runner `exec`/`put`/`remove`, limits, capped outputs, link fd passing | 3 |
| 3 | python-pytest `feat/c-cpp-build` | `c-cpp.yaml`, compiling the student's code, diagnostics and their sanitizer, "Compiles cleanly" | 3 |
| 4 | python-pytest `feat/c-cpp-io` | I/O folder, `cases.yaml` (items, parts, scoring), comparators, Python check functions and fixtures; release pedagog-pytest 3.2.0 and pedagog-c-cpp 1.0.0 (I/O only) | 4 |
| 5 | recipes | the `pedagog-c-cpp` addon recipe (libclang only once unit tests ship); `hspt22-<problem>`, one PR each | 2 + 1 per problem |
| 6 | python-pytest `feat/c-cpp-link` | `pedagog.hpp`/`pedagog.h`: macros, options, values, the link runtime for both sides, lockstep, framing | 6 |
| 7 | python-pytest `feat/c-cpp-rewrite` | the rewriter crate (`python` and `cli` features): parse, classify by interface, both copies, hoisting, lockstep events, validator-only values and `ask`, escaped data, static checks and the insecure rule, manifest; maturin wheels in the release workflow | 12 |
| 8 | python-pytest `feat/c-cpp-standins` | stand-ins from the interface: classes, templates, iterators, exceptions, callbacks, `operator<<`, plain data, lossless conversions, `auto` pinning | 8 |
| 9 | python-pytest `feat/c-cpp-orchestrate` | rewrite and validator compile at run time, per-case compile and launch, validator report → `scoring.py`, crashes, timeouts, stdout interleaving, results | 5 |
| 10 | python-pytest `feat/c-cpp-c` | C tests: `EXPECT_EQ_N`, aborts/exits, remote pointers, `goto` events, struct serialization | 5 |
| 11 | python-pytest `feat/c-cpp-measure` | `Counted<T>`, `count_ops`, `expect_grows_like`, the insecure helpers (memory, leaks, timing), `guarded_arena`, the in-pod reference run, `EXPECT_SAME`, valgrind | 5 |
| 12 | python-pytest `feat/c-cpp-release` | README from the reviewed draft; pedagog-c-cpp 1.1.0 with unit tests | 2 |
| 13 | recipes | the addon recipe with libclang 15; examples `avl-cpp` and `allocator-c` | 3 |
| 14 | pedagog `test/c-cpp-e2e` | submodule bumps (merge commits for recipes), ARCHITECTURE, an e2e grading `avl-cpp` in kind with a passing, a segfaulting, a forging and a non-compiling submission | 3 |

About 73 agent hours with four HSPT problems. Steps 1–5 give I/O grading and the contest
problems before any of the rewriter exists.
