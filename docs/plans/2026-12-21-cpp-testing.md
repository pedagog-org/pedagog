# Testing C and C++ assignments (pedagog-pytest's native module)

C and C++ tests run through a native module in pedagog-pytest. Authors write ordinary
tests; a rewriter built on Clang splits each test into a **runner**, which contains the
student's code and runs only the calls into it, and a **validator**, which never contains
student code and decides every check. The authors' README draft is
[2026-12-21-cpp-testing-README-draft.md](2026-12-21-cpp-testing-README-draft.md); it is
the surface this plan builds.

- **Status:** draft for review. This revision replaces the first design (checks run inside
  the student's process and reported over fd 3), after the review questions Q90–Q150.
- **Consumers:** an original C++ AVL tree, UCF HSPT 2022 problems (one assignment each),
  and an original C memory allocator (see Worked examples).

## Rationale

- **Most of the course archive is C and C++:** the AVL tree, the contest problems, the
  allocator, the instruction-set interpreter. Today only Python is graded.
- **C fails differently.** A segfault, an infinite loop or a leak must fail one case, with
  what it printed and where it crashed, not the whole run.
- **Complexity and memory are part of the grade** in data structures and OS courses.
- **In-process checks can't be trusted.** The first design linked tests with the student's
  code: the student's code could read the expected values out of its own process and write
  "passed" lines itself. Python's process isolation doesn't allow that, and C and C++
  shouldn't either.
- **Authors must not have to think about it.** Asking them to split tests into "run" and
  "validate" halves, or mark secrets, would make every test harder to write and easy to get
  wrong. The split has to come from the test code itself, exactly, not from guesses.
- **Parity:** every pedagog-pytest feature exists for C and C++, through one scoring engine.

## Decisions

### Approved earlier (Q63, Q66, first review)

- pytest drives it, through a native module in pedagog-pytest, released as **3.2.0**
  (additive; results format 3 unchanged).
- Student code compiles once per submission, as `runner`, with fixed flags. A build that
  fails is one clear failure (`run.status: error`), not one per test.
- **One process per test case,** as `runner`, with limits on time, memory and output; a
  crash fails only its case, with the signal, what it printed and a sanitizer report.
- **Complexity:** structure invariants; operation counting (`Counted<T>`, `count_ops`,
  `expect_grows_like`); then timing at doubling sizes against the reference solution, on
  the same machine, with generous slack. The reference build compiles on each grading run
  for now.
- **Memory:** AddressSanitizer + UBSan per case; LeakSanitizer at exit **reports** leaks
  (doesn't fail); counting wrappers for `check_no_leaks` and `memory_usage`; valgrind
  opt-in.
- **I/O tests** as a folder convention with an optional `cases.yaml`; a case with no
  `cases.yaml` is pass/fail, **0 points**, like an undecorated Python test.
- **Special checks** in Python only.
- Build settings in **`tests/native.yaml`**; assignments list **`python:3.12` next to
  `gcc:13`** (the helper rides with python).
- **`pedagog.hpp` is MIT** so authors can ship it in starters.
- An optional **"Compiles cleanly"** test (`warnings: { points: n }`).
- **`pedagog-test`** for students comes later.
- **HSPT:** the public packet and judge data, one assignment per problem, the problem's
  pages as a PDF in the starter, and credit in the assignment's and the starter's READMEs.
- **A spike comes first** (step 0).

### The split (Q126–Q150)

- **Three layers, one link.** The orchestrator (pedagog-pytest, as `grader`) builds and
  launches cases, applies limits, runs I/O tests and Python checks, and scores. For each
  unit-test case it starts a runner (as `runner`, containing the student's code) and a
  validator (as `grader`, never containing student code), joined by one ordered, two-way
  link (a Unix socketpair).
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
  needs it (say, `if (guess == secret)`), it asks over the link. No markers.
- **Escaped test data (Q145):** test data passed by address or non-const reference, and what
  is reachable through test-allocated blocks (test `malloc`/`new` tracked by size), is
  hashed in the runner after every student call, destructors included. Changed contents
  are sent, and the validator updates its copy. Blocks the test never reads again aren't
  tracked; `guarded_arena` memory is handed over and read remotely.
- **Stand-ins (Q148)** are generated at build time from the starter's headers (or
  `interface:` in `native.yaml`, e.g. `tests/interface.hpp`), never from the submission,
  so the validator contains no student-written text and builds once per build. Same names
  and signatures; their bodies read the link:
  - value results → typed values; `void` → "returned";
  - objects and pointers → object ids or null, so `== nullptr` and `p == q` work;
  - exceptions → type and `what()`, rethrown so the test's `try`/`catch` follows;
  - callbacks (test lambdas passed to student code) → "called with …"; the validator calls
    its own copy, so checks inside callbacks work;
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
- **Risk spellings (Q143):** anything that could weaken a check warns, unless the author
  uses the spelling that accepts the risk:
  - comparing two student values → `EXPECT_AGREE` (also how two student objects are
    compared: with their own `==`);
  - a student's yes/no worth points (`t.is_balanced()`) → `EXPECT_CLAIM`;
  - checks inside flow driven by student values, which could run zero times →
    `follow(…)`.
- **Static checks** (at upload, and locally through hammer): control flow inside authors'
  own macros is refused (Q127: "write it out, or use a function"); pointers in checks only
  as null, identity or `EXPECT_ALIGNED`, and check-only locals move to the validator automatically (Q128).
- **Exceptions (Q129):** `EXPECT_THROWS_AS`/`EXPECT_NOTHROW`; any other exception escaping
  a test fails the case, naming it.
- **Randomness (Q134):** `rand()`, `std::random_device` and `time()` in test code are
  redirected to pedagog's seeded sources, separate from the student's `rand()`.
- **Floats (Q135)** compare within a relative 1e-9 by default, overridable (`within`).
- **Threads (Q137):** checks and test control flow only on the test's main thread; student
  code may use threads. Documented; concurrency testing is a later ticket.
- **The reference (Q102):** the validator doesn't need `solution/`. It's used for
  `EXPECT_SAME` (compared with the solution's value at the same check and occurrence,
  recorded from a run of the solution at build time), for timing, and for validating the
  assignment as today. One reference; comparators (`same_items`, `within`) and predicates
  (`EXPECT_THAT`) cover several right answers. Named extra references (`solutions/brute/`)
  are deferred.
- **Builds (Q138/Q98):** each case compiles as its own small translation unit; the
  student's files compile once per submission, and cases link against them.
- **Timing (Q149)** counts only time inside student calls, in the runner; the link is
  buffered (flushed when full, at case end, or when the runner needs an answer).
- **The rewriter (Q126/Q130/Q131)** is Rust, using clang-sys (libclang; dependency
  approved), in the test framework's repo, released with `pedagog.hpp` and the
  orchestrator. It runs in a separate build stage, not in grading or session images; hammer
  runs the same parse and checks locally, in the same container image.
- **C (Q132)** works the same way, with tests written in C: `EXPECT_EQ_N` for arrays whose
  length isn't in the type, `EXPECT_ABORTS`/`EXPECT_EXITS` instead of exceptions, `goto`
  labels emit lockstep events, `setjmp`/`longjmp` are refused, plain structs are serialized
  from their fields.
- **No seccomp (Q120):** the runner holds no secrets. uid separation, file modes, the
  pod's limits and its network policy are enough (Security model).
- **Default scoring (Q91):** a test with `points` and no scoring calls earns all of them
  when every check passes.
- **doctest is dropped** (Q74 revisited): see "Our own macros" below.

## Design

### Where it lives

- **pedagog-pytest** (`pedagog-org/python-pytest`, the `test-frameworks/python-pytest`
  submodule) gains:
  - `pedagog_pytest.native`: the orchestrator (Python);
  - `native/include/pedagog.hpp` (MIT) and the link runtime both programs link;
  - `native/rewrite/`: the rewriter, a Rust crate with clang-sys;
  - its release: the wheel (with `pedagog.hpp`) plus a multi-arch **rewriter image**
    (`ghcr.io/pedagog-org/pedagog-native-rewrite`, Ubuntu 24.04 with libclang 18, the
    rewriter binary), pushed by the repo's CI like the registry interfaces' images.
- **recipes:** `toolchains/ubuntu-22/pedagog-pytest/3.yaml` pins the 3.2.0 bundle and the
  rewriter image's digest.
- **pedagog core:** the Containerfile renderer adds the rewrite stage when the upload's
  tests have a `native.yaml` (below); `hammer` runs the rewriter image for local checks.

### The build (once per assignment build)

1. **Rewrite stage** (`FROM` the pinned rewriter image): `COPY` the tests and the interface
   headers (the starter's, or `interface:`); the rewriter parses each test file with
   libclang, runs the static checks, and writes per case: the runner copy (C or C++ source
   with no expected values), the validator copy, the stand-ins, and a manifest (every
   test's metadata, items, parts, visibility, limits). Errors fail the build with the file
   and line.
2. **The assignment image** `COPY --from` the stage's outputs (sources only, so nothing
   built on another distro reaches the image), then a `RUN` step compiles each validator
   with the assignment's own compiler, as root, into grader-only files (0700, owner
   `grader`), and deletes the validator sources. Runner copies stay readable: they contain
   nothing secret.
3. **Recording for `EXPECT_SAME`:** in the same `RUN` step, each case's runner copy is
   linked against the solution and run with its validator, recording the values at each
   `EXPECT_SAME`; the recording is grader-only.
4. **Validation** is unchanged: `run-tests --code /pedagog/solution`.

### A grading run

1. **Compile the student's code** once (`exec` as `runner`; sanitized and optimized
   objects). If it fails: `run.status: error` with the diagnostics, sanitized for
   students; no case runs.
2. **Each unit case:** compile its runner copy and link it with the student's objects (as
   `runner`); a link error fails the cases that call the missing name ("your code doesn't
   define `AVL<int>::remove(int)`, which the tests call").
3. **Run it:** the orchestrator creates a socketpair, starts the validator (as `grader`)
   with one end, and passes the other end to the runner server with the `exec` request
   (`SCM_RIGHTS`), which starts the runner with limits in a fresh scratch directory. The
   validator reports check outcomes and scoring calls to the orchestrator on its own pipe
   (trusted); the orchestrator replays them into `scoring.py`'s `Rubric`/`Score` tree.
4. **Ends:** the case ends when the validator finishes. A runner crash or a timeout ends
   it early: points earned stand, later checks are unevaluated, and the error says which
   student call was running.
5. **I/O cases and Python checks** don't use the link: the grader sends stdin and
   compares outputs itself.

The runner server gains `exec(argv, stdin, limits, link_fd)`, `put` and `remove`
(writing a case's runner copy into its scratch directory).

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
| runner | `timing(ns)`, `memory(stats)`, `sanitizer(report)` (◐, below) |
| runner | `stdout_mark`: output so far belongs before this point, so the case's stdout interleaves student and test output at call boundaries |

Malformed frames, unknown ids, or a value of the wrong type fail the case ("your program
sent something the test didn't expect at insert_test.cpp:12").

### Our own macros, not doctest

The validator evaluates checks with `pedagog.hpp`'s macros, and the rewriter already knows
each check's sides from Clang's AST, so it prints both values itself. Each process runs one
test, so no test registry or runner is needed. What doctest would add (assert set,
expression decomposition, test runner) is covered, and its macros would have to be
rewritten anyway. Dropping it removes a dependency.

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
| stdout capture, 1 MiB | student output plus test output, interleaved at calls | the diff |
| `error`/`error-sanitized` | check values, crashes, sanitizer reports, sanitized | the diff |
| `run.status: error` | the student's code doesn't compile | same |
| fresh process per test | a runner and a validator per case | a process per case |
| `pytest.raises(T)` | `EXPECT_THROWS_AS(expr, T)` | n/a |
| fixtures, `conftest.py` | helper functions and types in `tests/unit/*.hpp` | n/a |

**Not clean, and what we do:**

- **`award`/`set`/`nil`/`attempt` in I/O tests:** no code to call them; use a Python check.
- **Computed metadata:** options must be constant expressions (Clang evaluates them);
  `PEDAGOG_TEST_EACH` covers loops.
- **`isolation: in-process`:** meaningless for native tests; `hammer upload` warns that it
  has no effect.
- **New conveniences** (default all-or-nothing scoring, `EXPECT_SAME`, `EXPECT_AGREE`,
  `EXPECT_CLAIM`, risk warnings) don't exist in Python yet (open question 2).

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
  record live blocks, peak and allocation sites in the runner.

### Measurements in the runner (◐)

Timing, `memory_usage`, `check_no_leaks`, `live_bytes` and sanitizer reports are measured
in the student's process and sent, so a student could forge them. Using those helpers is the
author choosing that risk (README marks them ◐). `Counted<T>` is not one of them: its
comparisons are test code called back from student code, so they run in the validator and
are counted there.

### Security model

- **What the runner contains:** the student's code, and its case's runner copy: the calls
  into the student's code with their arguments, control flow, and the values it needs. No
  expected values, no other case, no validator-only values (they're asked for one at a
  time, and only when the test's own flow needs them).
- **What it can't read:** `/pedagog/tests`, `/pedagog/solution`, the validators and the
  `EXPECT_SAME` recording (grader-only files), I/O expected outputs (never leave the
  grader). It can't `ptrace` the validator (another uid).
- **How forging fails:** there's no "passed" message; the validator decides every check
  against values only it holds. Sending made-up values only helps if they're right, and
  the runner never sees what right is. Diverging from the test's flow fails at the next
  decision. Malformed frames fail the case.
- **What's left:** the ◐ measurements, and the bits a test's own flow reveals by asking
  (a guessing game reveals what it's meant to). A student can always break their own
  grading.
- **The validator contains no student text:** stand-ins come from the starter, so a
  student header can't `#include "/pedagog/solution/…"` or `#embed` anything into a
  grader-run program. The runner copy compiles as `runner`, with only its own case present.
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
  pedagog as a `load` error with the diagnostics.
- **Nested feedback:** parts become format-3 `parts`, unchanged.

### Validation

At upload (the rewrite stage, and `hammer` locally):

- the static checks (errors) and risk warnings (Limits of unit tests, in the README);
- every name the tests call is declared in the interface; options are constant; test
  names unique per file;
- every `.in` has a `.out`; every `cases.yaml` glob matches; no case in two tests.

At build validation:

- the solution compiles cleanly and passes everything not marked `expect(fail)`;
- `EXPECT_SAME` recorded a value at every occurrence;
- warnings: timing tests whose reference time at the largest size is under 50 ms; I/O
  tests worth no points.

### Toolchains

- gcc 13 brings ASan, UBSan and LSan (`libgcc-13-dev`); clang isn't needed in the image.
  libclang lives only in the rewriter image.
- valgrind is already a gcc addon.

## Worked examples

### 1. AVL tree (original, C++)

Students implement `AVL<K>` and a command interpreter (`insert 5`, `delete 5`, `find 5`,
`inorder`, `preorder`, `height`) over several files.

```text
avl-cpp/
  assignment.yml       # upload; toolchains [gcc:13, python:3.12]; framework pytest:3
  starter/  avl.hpp avl.tpp interpreter.hpp interpreter.cpp main.cpp Makefile samples/
  solution/ (the same files)
  tests/
    native.yaml        # language c++17, sources ["*.cpp"], program main.cpp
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

How it splits:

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

PEDAGOG_TIMING_TEST("Insert is fast", sizes(1 << 14, 1 << 17), slack(4), points(2), number("3.2")) {
    AVL<int> t;
    for (int k : shuffled(n, 7)) t.insert(k);
}

// tests/unit/memory_test.cpp
PEDAGOG_TEST("Destructor frees every node", points(4), number("4.1")) {
    check_no_leaks([&] { AVL<int> t; for (int k : shuffled(500, 1)) t.insert(k); });
}
```

What students see for each outcome is in the README draft's "What students see".

### 2. UCF HSPT 2022 (contest problems, C or C++)

Unchanged from the first revision: I/O only, so the rewriter isn't involved.

```text
hspt22-<problem>/
  assignment.yml       # upload; include ["*.c", "*.cpp"], exactly one file
  README.md            # credit: UCF High School Programming Tournament 2022
  starter/ README.md (credit)  <problem>.pdf  sample.in sample.out
  solution/<problem>.cpp
  tests/
    native.yaml        # language: auto; defaults.stack_mb: 64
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
#include <pedagog.h>      /* the C header */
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

- Pointer checks are null, identity (`== small`) or `EXPECT_ALIGNED`; a check like
  `p < q` is refused.
- **No overlaps:** the test writes a pattern into each block (escaped writes through
  student pointers are remote writes in C) and checks it after later calls.
- **Coalescing:** fill the arena with 64-byte blocks, free two neighbours, and expect
  `mm_alloc(128)` to return the first one's address (only a coalesced hole fits it).
- **Fragmentation:** traces with known peak live bytes; `mm_largest_free()` and the
  highest address handed out give utilization, against the author's thresholds,
  validated against the solution.
- **Timed stress:** `PEDAGOG_TIMING_TEST` over 2¹⁴ to 2¹⁷ random operations, slack 8.
- `memory_usage(...).malloc_calls == 0` (◐) checks the arena is used instead of `malloc`.

## Alternatives considered

- **In-process checks reporting over fd 3** (the first revision). Simple, but the student's
  code shares the process: it can read expected values and write "passed" lines. Rejected
  for that.
- **Observe and compare in-process:** the runner runs the whole test and records student
  values; a checker compares them afterwards. The test's flow would need the expected
  values in the runner (an `if` on a check result), and flow that depends on student values
  can't be checked afterwards. Rejected.
- **`RUN { }` / `VALIDATE { }` blocks written by authors.** Exact, but every test gets
  harder to write, and a mistake leaks or breaks silently. The rewriter derives the same
  split from ordinary code.
- **Compiler coverage instrumentation** to compare control flow. Sees branches taken, but
  doesn't separate expected values from the runner. Rejected.
- **A validator that re-runs the test against `solution/`** and compares. Diverges whenever
  flow depends on student values, and every assignment would need a solution that's
  deterministic in the same way. Rejected; the solution is used only for `EXPECT_SAME`.
- **Taint-based slicing** to decide what goes where. Over- or under-approximates (guesses);
  the user asked for exact. Declarations in the interface files are exact.
- **Seccomp on the runner.** Nothing secret to protect there (Security model).
- **Stand-ins from the student's headers.** The validator would contain student text (an
  `#include` of the solution, `#embed`), and would rebuild per submission.
- **The rewriter in Python** (libclang's Python bindings). Possible, but untyped AST
  handling for this much code is fragile; Rust with clang-sys is typed and matches pedagog.
  It's a separate image either way, so Python buys no packaging.
- **doctest** (MIT; approved in Q74): no longer needed (Our own macros).
- **GoogleTest (BSD-3-Clause, death tests), Criterion (MIT, forks per test), Catch2
  (BSL-1.0):** all check inside the student's process, none splits tests, and each is a
  compiled library to package for the Pis; death tests and Criterion's forks isolate
  crashes, which our per-case processes already do.
- **A native runner instead of pytest:** a second results writer and scorer; parity would
  drift, and Python special checks would be impossible.
- **valgrind only:** no recompilation, but 20–50× slower, which breaks timing and time
  limits on the Pis. Kept as an opt-in per test.

## Open questions

1. **◐ measurements:** treat using `check_no_leaks`, `memory_usage` or timing as accepting
   the risk (recommended: the helper's name is the choice, documented), or require a
   `_TRUSTING` spelling as for `EXPECT_AGREE`?
2. **Python parity the other way:** port the new conveniences (default all-or-nothing
   scoring, `EXPECT_SAME`, agree/claim warnings) to Python in 3.2.0, or in a later release?
   Recommended: later, as its own plan.
3. **The rewriter image's home:** a ghcr image pinned by digest in the pedagog-pytest
   recipe (recommended, like registry interfaces), or a tarball ingredient that a stage
   unpacks onto an Ubuntu 24.04 base?

## Rollback

- Opt-in: only uploads whose tests have `native.yaml` get the rewrite stage or use the
  module. Python assignments don't change.
- The renderer's stage is behind that check; reverting the core PR removes it.
- Pin `pedagog-pytest/3.yaml` back to 3.1.0 and remove the C/C++ examples. Assignments
  built with 3.2.0 keep their images until rebuilt.

## Steps (PRs)

Hours are rough estimates for one person, including tests.

| # | Repo, branch | What | Hours |
| --- | --- | --- | --- |
| 0 | spike (not merged) | libclang 18 via clang-sys on aarch64 and x64 exposes every construct we need (binary operator kinds, `CXXOperatorCall`, lambdas, range-for, templates; what stays "unexposed" and the fallback); ASan on the Pis' kernels; LSan in a grading pod; link throughput on a Pi (messages/s, buffered); per-case compile time with sanitizers | 24 |
| 1 | python-pytest `feat/native-exec` | runner `exec`/`put`/`remove`, limits, capped outputs, link fd passing | 12 |
| 2 | python-pytest `feat/native-build` | `native.yaml`, compiling the student's code, diagnostics and their sanitizer, "Compiles cleanly" | 12 |
| 3 | python-pytest `feat/native-io` | I/O folder, `cases.yaml` (items, parts, scoring), comparators, Python check functions | 12 |
| 4 | python-pytest `feat/native-link` | `pedagog.hpp`/`pedagog.h`: macros, options, values, the link runtime for both sides, lockstep, framing | 32 |
| 5 | python-pytest `feat/native-rewrite` | the rewriter: parse, classify by interface, both copies, hoisting, lockstep events, validator-only values and `ask`, escaped data, static checks and risk warnings, manifest | 70 |
| 6 | python-pytest `feat/native-standins` | stand-ins from the interface: classes, templates, iterators, exceptions, callbacks, `operator<<`, plain data, lossless conversions, `auto` pinning | 45 |
| 7 | python-pytest `feat/native-orchestrate` | per-case compile and launch, validator report → `scoring.py`, crashes, timeouts, stdout interleaving, results | 24 |
| 8 | python-pytest `feat/native-c` | C tests: `EXPECT_EQ_N`, aborts/exits, remote pointers, `goto` events, struct serialization | 24 |
| 9 | python-pytest `feat/native-measure` | `Counted<T>`, `count_ops`, `expect_grows_like`, memory wrappers, `guarded_arena`, timing and the reference build, valgrind | 24 |
| 10 | python-pytest `feat/native-same` | `EXPECT_SAME` recording at build; `program`/`io_case`/`unit_case` fixtures; README from the reviewed draft; release 3.2.0 and the rewriter image (multi-arch CI) | 20 |
| 11 | pedagog `feat/native-build-stage` | the renderer's rewrite stage and validator `RUN` step; `hammer upload`'s local checks through the rewriter image | 16 |
| 12 | recipes | pin 3.2.0 and the image; examples `avl-cpp`, `allocator-c`; `hspt22-<problem>` one PR each (4 h each) | 24 + 4/problem |
| 13 | pedagog `test/native-e2e` | submodule bumps (merge commits for recipes), ARCHITECTURE, an e2e grading `avl-cpp` in kind with a passing, a segfaulting, a forging and a non-compiling submission | 12 |

About 350 hours before the HSPT problems. Steps 1–3 don't depend on the rewriter and give
I/O grading (all the contest problems) early.
