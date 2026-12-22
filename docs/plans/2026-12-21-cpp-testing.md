# Testing C and C++ assignments (pedagog-pytest's native module)

pytest drives C and C++ tests through a new native module in pedagog-pytest. It compiles the
student's code as `runner`, runs every test case in its own process with limits, and scores
it with the same rubric engine Python tests use. The authors' README draft is
[2026-12-21-cpp-testing-README-draft.md](2026-12-21-cpp-testing-README-draft.md); it is the
surface this plan builds and the first thing to review.

- **Status:** draft for review. The direction (Q63) is approved; everything under "Open
  questions" is not.
- **Consumers:** an original C++ AVL tree, UCF HSPT 2022 problems (one assignment each),
  and an original C memory allocator (see Worked examples).

## Rationale

- **Most of the course archive is C and C++.** The AVL tree, the contest problems, the
  allocator and the instruction-set interpreter all need it; today only Python is graded.
- **C fails differently.** A segfault, an infinite loop or a leak must fail one case, with
  what it printed and where it crashed, not the whole run.
- **Complexity and memory are part of the grade** in a data-structures or OS course, and
  pytest has nothing for either.
- **Parity, not a second framework.** The user asked that every feature Python authors have
  exists for C and C++, and that the next language can be just as complete. That argues for
  one scoring engine and one results writer, with thin per-language harnesses.
- **The docs are stale here.** ARCHITECTURE's "Supported Test Frameworks" lists Catch2 and
  cargo test as handled, and its YAML schema shows `type: catch2` with `build:`/`binary:`;
  `Testing` (`crates/core/src/recipe/assignment.rs`) refuses those keys, and only
  `pytest:N` exists. This PR corrects those sections.

## Decisions (approved in Q63)

- **pytest drives it,** through a native module in pedagog-pytest.
- **Compile as `runner`, with fixed flags.** Compiler errors are readable feedback; a student
  build that fails is one clear failure, not one per test.
- **One process per test case,** as `runner`, with limits on time, memory and output:
  - unit tests compile once into a binary per test file, and each case runs as its own
    process;
  - I/O tests run the program once per input file;
  - a crash fails only its case, with the signal, what it printed, and a sanitizer report.
- **Time complexity in three layers:** structure invariants; operation counting through a
  counting key or comparator; timing at doubling sizes against the reference solution on
  the same machine, with generous slack.
- **Memory:** an AddressSanitizer + LeakSanitizer build per case; counting wrappers around
  `new`/`delete` and `malloc`/`free`; valgrind as an option.
- **Easy to author:** unit tests in C++ only, with metadata macros; I/O tests as a folder
  convention; Python only for special checks.

## Decisions (answered on review, 2026-12-21)

- **The README draft stays as written;** it becomes the module's README in step 7.
- **The C++ header is MIT** (`pedagog_pytest/native/include/`), so authors can ship it in
  starters; the rest of pedagog-pytest stays AGPL-3.0.
- **Version 3.2.0:** additive, results format 3 unchanged.
- **Assignments list `python:3.12` next to `gcc:13`;** the helper rides with python, with no
  resolver change.
- **Build settings live in `tests/native.yaml`;** pedagog core doesn't change.
- **Leaks at exit are reported, not failed** (`leaks: report` by default); points for memory
  management come from `check_no_leaks`.
- **I/O cases with no `cases.yaml` are worth 0 points** (pass/fail only), like an
  undecorated Python test. Validation warns about I/O tests worth no points.
- **The timing reference build compiles on each grading run** for now; its cost on a Pi is
  measured in the spike, and baking it into the image can come later.
- **`pedagog-test` for students comes later,** after the first course run.
- **An optional "Compiles cleanly" test:** `warnings: { points: 2 }` in `native.yaml` adds a
  test that passes when the student's files compile without warnings.
- **A spike comes first** (step 0): ASan on the Pis' aarch64 kernels (39-bit address space)
  and LeakSanitizer under the grading pod's seccomp profile. If LSan can't run there,
  `leaks:` falls back to the counting wrappers.
- **HSPT problems:** the public packet and judge data are used, one assignment per problem,
  with the problem's pages from the packet as a PDF in the starter and credit in the
  assignment's and the starter's READMEs (Q66).

## Design

### Where it lives

- **Recommended: a module of pedagog-pytest** (`pedagog_pytest.native`), released as
  **3.2.0**: additive, results format 3 unchanged, so `pytest:3` assignments pick it up on
  their next build and nothing else changes.
  - It reuses the launcher, the `grader`/`runner` split, the runner server, rubric scoring
    (`scoring.py`), visibility, `solution_expect`, error sanitizing and the results writer.
  - The C++ header ships inside the wheel as package data
    (`pedagog_pytest/native/include/pedagog/test.hpp`, plus doctest's single header), so no
    new recipe is needed for it. The wheel stays pure Python.
- **Not recommended: a separate framework** (`native:1`, its own repo and recipe). Separate
  versioning, but it would duplicate the launcher, isolation, scoring and results writer,
  and parity would drift. See Alternatives.
- **The assignment lists python beside gcc** (`toolchains: [gcc:13, python:3.12]`): the
  helper rides with the first toolchain that offers it (`resolve/mod.rs`), and only python
  does. No resolver change. (Decided.)

### One engine for every language (parity)

Parity comes from structure, not from re-implementing features per language:

1. **The manifest** (every test's name, id, number, points, items, parts, clamps, extra
   credit, visibility, `solution_expect`, limits) is built by the grader into the same
   `Rubric`/`Score` tree `scoring.py` already has. For C++ it comes from parsing the test
   source (metadata are literals; below); for I/O tests from `cases.yaml`.
2. **The step protocol:** the in-process harness of any language writes JSON lines to fd 3
   as the test runs: `check` (item path, points, reason, step id, pass/fail, message),
   `award`, `set`, `nil`, `attempt`, and `end`. The grader validates each line against the
   manifest (known item path, finite points, capped strings) and replays it into the
   `Score` objects.
3. **Everything after that is shared:** clamps, extra credit, `worth=` scaling, nested parts,
   the trace, totals, visibility, `solution_expect`, results.yaml.

A new language is then three pieces: a manifest reader, a harness that writes the protocol,
and a build recipe. C++ is the first; Python keeps its in-process path.

Lines written before a crash or timeout stand, so awards made before a segfault count, as
they do in Python.

### Parity table

| pedagog-pytest | C/C++ unit tests | I/O tests (`cases.yaml`) | Notes |
| --- | --- | --- | --- |
| `@rubric_item(name, points, id, clamp, extra_credit)` | `PEDAGOG_TEST(name, points(n), id(..), clamp(..), extra_credit(..))` | an entry with `name`, `points`, … | |
| `@rubric(R, id, name)` | `PEDAGOG_RUBRIC_TEST(R, name, id(..))` | `items:` | |
| `Rubric` + `item(...)` | `PEDAGOG_RUBRIC(R, item(...), ...)` | `items: [{name, points, cases}]` | |
| `part(name, points, worth, id, clamp, extra_credit, score, feedback, rubric)` | `part(member, R, name, points(..), worth(..), ...)` | `parts:` under an item | up to 8 levels |
| undecorated test: pass/fail, 0 of 0 | `PEDAGOG_TEST(name)` | `points: 0` | also the I/O default, with no `cases.yaml` |
| `@number` | `number("1.1")` | `number:` | same sort order |
| `@visibility(level)` / per part incl. `name=` | `visibility(after_end)`, `visibility(error(hidden), name(hidden))`, `hidden(..)` | `visibility:` | same defaults |
| `@solution_expect(Expect.FAIL)` | `expect(fail)` | `expect: fail` | |
| `@timeout(s)`, `--pedagog-timeout` | `timeout(s)`, `defaults.timeout` in `native.yaml` | `timeout:` | enforced by killing the process |
| `ExtraCredit.BONUS` / `ATTEMPTED_WORK` | `extra_credit(bonus)` / `extra_credit(attempted_work)` | `extra_credit:` | I/O: attempted once any case passes |
| clamp, `FULL`, `None` | `clamp(lo, hi)`, `full`, `unbounded`; `clamp(none)` | `clamp: [lo, hi]` | |
| `award`, `set`, `nil`, `attempt`, `check` (block), step `id=` | `score.award`, `.set`, `.nil`, `.attempt`, `.check(points, reason, [step("id"),] fn)` | each case is a check step | I/O has no code: see flag 1 |
| assert message → feedback | `REQUIRE_MESSAGE`/`CHECK_MESSAGE` message → feedback | per-case `message:` | values go to the error |
| first docstring line as name | the name argument | `name:` / case name | |
| parametrized ids `id[param]` | `PEDAGOG_TEST_EACH(int n, (10, 1000), ...)` → `id[10]` | one test per case → `io[basic1]` | literal values only |
| stdout capture (1 MiB per stream) | stdout of the case's process, same cap | the program's stdout goes to the error's diff | |
| `error` / `error-sanitized` | compiler, sanitizer and doctest output, sanitized for students | the diff, sanitized | new sanitizer (below) |
| `run.status: error` (code doesn't load) | the student's code doesn't compile | same | |
| fresh process per test | a process per case | a process per case | |
| `pytest.raises(T)` | `CHECK_THROWS_AS(expr, T)` | n/a | native types, no remote error |
| grading trace | the replayed steps | same | |
| fixtures, `conftest.py` | plain C++ helpers, `TEST_CASE_FIXTURE`, `SUBCASE` | n/a | |
| `isolation: in-process` | n/a | n/a | flag 4 |

**Features that don't map cleanly, and what to do:**

1. **`award`/`set`/`nil`/`attempt` in I/O tests:** there's no code to call them. Cases are
   checks; anything else is a special check in Python (which has all of them). Fine as is.
2. **Computed metadata** (Python can compute points or build tests in a loop at import): C++
   metadata must be literals, so the grader can read them without running student-linked
   code. `PEDAGOG_TEST_EACH` covers the common loop; validation refuses anything else with
   a clear message. Alternative: build a manifest from a solution-linked binary (see
   Alternatives).
3. **Proxies and their rules** (objects stay remote, `isinstance` doesn't work): not
   applicable; C++ tests call the student's code directly. The cost is security (below).
4. **`isolation: in-process`:** meaningless for compiled code. Recommended: native tests
   behave the same either way, and `hammer upload` warns that the setting has no effect.
5. **`error-sanitized`:** Python's sanitizer reads tracebacks. C++ needs its own for compiler
   diagnostics, sanitizer reports, signals and doctest's decomposed values (below).

### What an author writes

The README draft is the full reference; the shapes:

```text
tests/
  native.yaml          # how to build: language, sources, program, flags, defaults
  unit/*.cpp           # C++ unit tests (one binary per file)
  unit/*.hpp           # the author's own helpers
  io/cases.yaml        # optional
  io/**/NAME.in, NAME.out
  test_*.py            # optional special checks (ordinary pedagog-pytest tests)
```

- `native.yaml` lives in `tests/`, not `assignment.yml`: the test framework owns it, and
  pedagog core needs no change (decided).
- pytest collects `unit/*.cpp` and `io/` through `pytest_collect_file`, so all three kinds
  share one run, one numbering and one results file.

### Running: compile, then one process per case

The launcher is unchanged: root starts the runner server as `runner` and pytest as `grader`.
The runner server gains three methods:

- `put(dir, files)` / `remove(dir)`: write files the grader sends into a runner scratch
  directory, and delete them.
- `exec(argv, stdin, limits)`: fork, apply rlimits, exec as `runner` in a fresh scratch
  directory, feed stdin, read stdout, stderr and fd 3 (each capped), kill the process group
  at the deadline, and return the exit code or signal, CPU time, and the outputs.

A run:

1. **Build the student's code** (`exec` of gcc/g++ on `sources`, both builds), before any
   test source is in the runner's reach. If it fails, the run is `run.status: error` with
   the compiler's diagnostics as `output` and their sanitized form as `output-sanitized`,
   exactly like a Python module that doesn't import.
2. **For each unit test file, one at a time:** the grader `put`s that file and the author's
   headers, `exec`s the compile and link against the student objects, and `remove`s the
   sources. A file that doesn't compile or link fails each of its tests with one short
   message ("your code doesn't define `AVL<int>::remove(int)`, which these tests call"),
   with that file's error visibility. Then each case runs (`binary --case N`), and the
   binary is deleted before the next file.
3. **I/O cases:** the grader reads `NAME.in` and sends its bytes as stdin; the expected
   output never leaves the grader. Comparison happens in the grader.
4. **Special checks** call `program.run(...)`, the same `exec`.
5. Files with tests whose stdout and error are visible run first, more restricted ones
   last, and runner-writable places (`/tmp`, `/var/tmp`, `/dev/shm`, the runner's home) are
   swept between files, so nothing a restricted case writes reaches a visible one.

The harness's `main` comes from the header (`DOCTEST_CONFIG_IMPLEMENT`): `--case N` runs one
registered test; `--list` prints the registry, which validation compares with the parsed
manifest.

### Limits

| Limit | How | Default |
| --- | --- | --- |
| time | wall-clock kill of the process group, plus `RLIMIT_CPU` as a backstop | 10 s (Python's default) |
| memory | `RLIMIT_AS` on the optimized build; ASan's `hard_rss_limit_mb`/`malloc_limit_mb` on the sanitized one (ASan reserves terabytes of address space, so `RLIMIT_AS` can't be used) | 256 MiB |
| output | the reader stops at the cap and the case fails ("printed more than 1 MiB") | 1 MiB per stream |
| processes | `RLIMIT_NPROC` (the runner's 64 today) | 64 |
| files | `RLIMIT_FSIZE`; `RLIMIT_CORE` 0 | 16 MiB; no cores |
| stack | `RLIMIT_STACK` | 8 MiB; contests may raise it |
| compile | 60 s and 1 GiB per compiler call | |

The pod's own limits stay the backstop; a case that hits them makes the run an
`out_of_memory` or `timeout` error, which the per-case limits are there to prevent.

### Builds, crashes, sanitizers and memory

- **Fixed flags:** sanitized build `-g -O1 -fno-omit-frame-pointer
  -fsanitize=address,undefined -fno-sanitize-recover=all`; optimized build `-O2 -g`; both
  `-std=<language>`, `-fdiagnostics-format=json` (SARIF from gcc 15) for diagnostics we can
  sanitize, plus the author's `flags`. Correctness cases run sanitized by default; timing
  cases always run optimized.
- **Crash reports:** the case fails with the signal named in words ("segmentation fault",
  "stack overflow (infinite recursion?)", "aborted"), what it printed before, and the
  sanitizer report (`ASAN_OPTIONS=log_path=` into the scratch dir, so it isn't mixed with
  stderr).
- **Sanitizing for students:** frames in the student's files only, as `file:line, in
  function`; no addresses, harness or libstdc++ frames, or absolute paths; compiler
  diagnostics for their files only, capped at 20; doctest's decomposed values without the
  test's expression text.
- **Leaks:** LeakSanitizer at exit adds a report to the case (`leaks: report`, the default,
  decided) or fails it (`leaks: fail`). Points for memory management come from `check_no_leaks`,
  which uses the counting wrappers, so they don't depend on LSan.
- **Counting wrappers:** the header replaces global `operator new`/`delete`; for C,
  `-Wl,--wrap=malloc,--wrap=free,--wrap=calloc,--wrap=realloc` on the student's objects.
  Both record live blocks, bytes, peak and the allocating call site (`__builtin_return_address`,
  symbolized on failure). They layer over ASan's own interceptors.
- **valgrind:** `valgrind: true` on a test, or `build: valgrind`, runs that case under
  memcheck on the optimized build, with its time limit multiplied by 20; its log can be an
  artifact. Opt-in only.

### Time complexity

1. **Structure invariants:** author helpers in `unit/*.hpp` (`is_avl(t)`, height ≤
   1.4405·log₂(n+2) − 0.3277), checked with `REQUIRE`.
2. **Operation counting:** `Counted<T>` counts comparisons, copies and moves;
   `counting_less<T>` does the same as a comparator; `count_ops(fn)` reads the counters.
   `expect_grows_like(model, sizes, fn)` measures a quantity at doubling sizes and checks
   that its growth stays within `slack` of the model's. Exact and noise-free. It needs the
   assignment's API to take a key type or comparator (a template `AVL<K>`, say); an
   int-only API can only count what it exposes.
3. **Timing against the reference:** `PEDAGOG_TIMING_TEST` runs its body at doubling sizes
   (best of three, CPU time) in the student's optimized build, and the same test linked with
   the solution, compiled and run by the grader (trusted: no student input), interleaved
   on the same machine. It passes if, at every size, the student's time is within `slack`
   (default 4) of the reference's plus 5 ms, and its growth from the smallest to the
   largest size is within `slack` of the reference's. O(n log n) against O(n²) over 8× n is
   about 9× against 64×, so the default separates them. Feedback is one step per size:
   "n = 131072: 41 ms (reference 12 ms) ✓".

The reference build costs one more compile of the timing files per grading run (decided
for now; measured in the spike).

### Security model

Python's process isolation promises: student code can't read the hidden tests or the
solution, and can only break its own grading. For compiled code:

- **Kept:** the solution is never readable by `runner` (it's compiled only by the grader,
  for timing). I/O expected outputs and Python checks never leave the grader. Only the test
  file being compiled, and the author's headers, are ever in the runner's reach, and only
  while that file's binary exists.
- **Compiling tests as `grader` would be worse:** the compiler would read student headers
  with grader's rights, and `#include "/pedagog/solution/avl.cpp"` (or C23 `#embed`) in a
  header would put the solution into the build. So tests compile as `runner`, with only
  that file present.
- **Weaker than Python, and unavoidable while test and student code share a process:**
  - student code can read the test code it's linked with (`/proc/self/mem`, or just the
    binary), and print it into that case's stdout or error;
  - it can write step lines to fd 3 itself, claiming checks passed.
- **Mitigations:**
  - the manifest comes from the grader's parse of the source, not the binary, so a
    student can't change points, items, clamps or visibility, only claim checks;
  - group by disclosure: a file is one binary, and validation warns when a file mixes tests
    whose stdout or error are visible with ones where they aren't (open question 3);
    restricted files run last, with sweeps;
  - a compile error in a file shows with that file's error visibility, since a student
    header could `#embed` the file and print it through `static_assert`;
  - the submission's source is in staff's hands: a cheat that writes the protocol is in
    plain sight, and a scan could flag submissions mentioning the harness's names or fd 3
    (open question 2);
  - I/O tests and special checks are judged in the grader, as strong as Python's isolation.
- **Docs say it plainly:** the README's Security section, and ARCHITECTURE.

### Results mapping

- **Unit test:** one results test. `node` `unit/insert_test.cpp::Insert keeps balance`
  (names unique per file, checked), `id` if declared (`id[10]` for `PEDAGOG_TEST_EACH`),
  `number`, `name`, `visibility`, `solution-expect`; `items` with steps from the replayed
  protocol; `stdout` the case's stdout; `error` doctest's report, the crash, or the sanitizer
  report, with `error-sanitized`; `trace` from the replay.
- **Status:** `pass`; `fail` for failed checks, crashes, timeouts and limits; `error` when
  its file didn't compile against the student's code, or the harness broke.
- **I/O test:** one results test per entry (or per case); each case is a check step
  (`reason` the case name, `message` only if the author wrote one, since feedback is
  visible by default); the diff, crash or timeout goes to `error`.
- **Run errors:** student code that doesn't compile is `run.status: error` with the
  diagnostics. pedagog records the run as an `error` (`load`), so students see "the tests
  couldn't run with your code" with the compiler's messages, the same path as a Python
  syntax error. Not a 0 out of N.
- **Nested feedback:** parts from `PEDAGOG_RUBRIC` or `cases.yaml` become format-3 `parts`
  unchanged.
- **Artifacts:** valgrind logs and, if an author asks, sanitizer reports, through the
  existing `testing.artifacts`.

### Validation

- The reference solution must compile cleanly and pass every test unless it says
  `expect(fail)`; a mismatch fails validation, as today.
- The parsed manifest must equal each binary's `--list`; metadata must be literals.
- Every `.in` has a `.out`; every `cases.yaml` glob matches a case; no case is in two tests.
- Warnings in `hammer upload` and on the build page: a unit file mixing disclosure levels; a
  timing test whose reference time at its largest size is under 50 ms (too noisy); timing
  noise (the solution against itself) over half the slack; I/O tests worth no points.
- A helper for authors: `pedagog-native outputs` regenerates `.out` files from the solution
  locally, for new cases.

### Recipes and toolchains

- **gcc 13** already brings the sanitizers: `gcc-13` depends on `libgcc-13-dev`, which
  pulls in libasan, libubsan and liblsan. No new package.
- **clang:** not needed. gcc covers ASan, UBSan and LSan; clang's MemorySanitizer needs an
  instrumented libc++. A `clang` recipe can come later if an author wants `compiler: clang`.
- **valgrind:** already a gcc addon (`valgrind:3`).
- **The header library:** inside the pedagog-pytest wheel (above), with doctest's single
  header vendored and pinned by sha256 in that repo.
- **pedagog-pytest's recipe:** `toolchains/ubuntu-22/pedagog-pytest/3.yaml` pins the 3.2.0
  bundle.
- **Examples:** `recipes/examples/avl-cpp`, `allocator-c`, `hspt22-<problem>` (one per
  problem).

## Worked examples

### 1. AVL tree (original, C++)

Students implement `AVL<K>` and a command interpreter over several files: `insert 5`,
`delete 5`, `find 5`, `inorder`, `preorder`, `height`.

```text
avl-cpp/
  assignment.yml       # upload; toolchains [gcc:13, python:3.12]; framework pytest:3
  starter/  avl.hpp avl.tpp interpreter.hpp interpreter.cpp main.cpp Makefile samples/
  solution/ (the same files)
  tests/
    native.yaml        # language c++17, sources ["*.cpp"], program main.cpp
    unit/
      checks.hpp       # is_avl(), height_bound(), inorder()
      insert_test.cpp      # 1.x
      delete_test.cpp      # 2.x
      complexity_test.cpp  # 3.x: counting and timing
      memory_test.cpp      # 4.x: leaks and O(n) space
      release_test.cpp     # 5.x: hidden(after_publish), its own file
    io/
      cases.yaml
      basic.in basic.out  mixed.in mixed.out  empty.in empty.out
      hidden/random-1k.in hidden/random-1k.out
```

```cpp
// tests/unit/insert_test.cpp
#include <pedagog/test.hpp>
#include "avl.hpp"
#include "checks.hpp"

PEDAGOG_TEST("Insert keeps balance", points(10), id("insert"), number("1.1")) {
    AVL<int> t;
    score.check(4, "ascending inserts", [&] {
        for (int i = 0; i < 100; ++i) t.insert(i);
        REQUIRE_MESSAGE(is_avl(t.root()), "out of balance after inserting 0..99");
    });
    score.check(6, "1000 random inserts", [&] {
        AVL<int> r;
        for (int k : shuffled(1000, 7)) r.insert(k);
        REQUIRE(is_avl(r.root()));
        REQUIRE(inorder(r) == sorted_range(0, 1000));
    });
}

PEDAGOG_TEST("Left-right rotation", points(4), number("1.2")) {
    AVL<int> t;
    for (int k : {30, 10, 20}) t.insert(k);
    REQUIRE_MESSAGE(t.root()->key == 20, "the root should be 20 after inserting 30, 10, 20");
    score.award();
}
```

```cpp
// tests/unit/complexity_test.cpp
PEDAGOG_TEST("Find is O(log n) comparisons", points(4), number("3.1")) {
    expect_grows_like(log_n, sizes(1 << 10, 1 << 16), [&](std::size_t n) {
        AVL<Counted<int>> t;
        for (int k : shuffled(n, 3)) t.insert(k);
        return count_ops([&] { for (int k = 0; k < 100; ++k) t.find(k); }).comparisons / 100.0;
    });
    score.award();
}

PEDAGOG_TIMING_TEST("Insert is fast", sizes(1 << 14, 1 << 17), slack(4), points(2), number("3.2")) {
    AVL<int> t;
    auto keys = shuffled(n, 7);
    timer.measure([&] { for (int k : keys) t.insert(k); });
}
```

```cpp
// tests/unit/memory_test.cpp
PEDAGOG_TEST("Destructor frees every node", points(4), number("4.1")) {
    score.check(full, "nothing left allocated", [&] {
        check_no_leaks([&] { AVL<int> t; for (int k : shuffled(500, 1)) t.insert(k); });
    });
}

PEDAGOG_TEST("Space is O(n)", points(2), number("4.2")) {
    expect_grows_like(n, sizes(1 << 10, 1 << 14), [&](std::size_t n) {
        return memory_usage([&] { AVL<int> t; for (int k : shuffled(n, 2)) t.insert(k); }).peak_bytes;
    });
    score.award();
}
```

```yaml
# tests/io/cases.yaml
defaults: { compare: lines, timeout: 2 }
tests:
  - cases: "*"            # basic, mixed, empty: a test each, 1 point
    points: 1
    number: "6"
  - name: Large random session
    cases: "hidden/*"
    points: 4
    number: "7"
    visibility: { error: after_publish, stdout: after_publish }
```

What a student sees for a pass, a wrong answer, a segfault, a timeout and a leak is in the
README draft's "What students see". In short: passes list their checks; a wrong answer shows
the author's message as feedback and the values as the error (after the deadline by
default); a segfault shows the checks awarded before it, the sanitizer's first frames in
their files, and what was printed; a timeout says which limit; a leak says how many blocks
and where they were allocated.

### 2. UCF HSPT 2022 (contest problems, C or C++)

One assignment per problem, from UCF's public HSPT 2022 problem packet and judge data.
Which problems is decided in the examples PR.

```text
hspt22-<problem>/
  assignment.yml       # upload; submission include ["*.c", "*.cpp"], exactly one file
  README.md            # credit: UCF High School Programming Tournament 2022
  starter/
    README.md          # credit, and the statement's page
    <problem>.pdf      # this problem's pages from the packet
    sample.in sample.out
  solution/<problem>.cpp   # UCF's judge solution if published, else ours
  tests/
    native.yaml        # language: auto (.c → c17, .cpp → c++17); defaults.stack_mb: 64
    io/
      cases.yaml
      sample.in sample.out
      judge.in judge.out
```

```yaml
# tests/io/cases.yaml
defaults: { compare: tokens, build: optimized, timeout: 1, memory_mb: 256 }
tests:
  - name: Contest problem
    id: problem
    items:
      - { name: sample, cases: sample, points: 0 }
      - name: judge data
        cases: judge
        points: 10
        scoring: all
        visibility: { stdout: hidden, error: hidden }   # score and name visible
```

- The whole problem is one test with one point group, all or nothing on the judge data,
  as in a contest. The sample is shown and worth nothing.
- `tokens` comparison by default; a problem with several valid answers gets a Python check.
- Time limits are per run of the judge file; HSPT judge files hold many cases, so the limit
  is set per problem from the reference's time.
- Credit appears in the assignment's README and the starter's README (Q66).

### 3. Memory allocator (original, C, as a library)

Students implement, over an arena the tests give them:

```c
/* mm.h */
typedef enum { MM_FIRST_FIT, MM_BEST_FIT } mm_policy;
int    mm_init(void *arena, size_t size, mm_policy policy);
void  *mm_alloc(size_t size);       /* 16-byte aligned, or NULL */
void   mm_free(void *ptr);
size_t mm_largest_free(void);
```

```text
allocator-c/
  starter/ mm.h mm.c Makefile driver.c   # driver.c: a small trace runner for students
  solution/ mm.c
  tests/
    native.yaml          # language c17, sources ["mm.c"], no program
    unit/
      harness.hpp        # Live: an interval set of live blocks; fill/verify patterns
      basics_test.cpp    # 1.x alignment, no overlaps, data survives other calls
      policy_test.cpp    # 2.x first fit, best fit
      coalesce_test.cpp  # 3.x
      frag_test.cpp      # 4.x utilization on traces
      stress_test.cpp    # 5.x timed stress
```

```cpp
// tests/unit/basics_test.cpp
#include <pedagog/test.hpp>
extern "C" {
#include "mm.h"
}
#include "harness.hpp"

PEDAGOG_TEST("Blocks are aligned and never overlap", points(6), number("1.1")) {
    auto arena = guarded_arena(1 << 20);       // touching outside it crashes under ASan
    REQUIRE(mm_init(arena.data(), arena.size(), MM_FIRST_FIT) == 0);
    Live live;                                  // remembers each block and fills it
    score.check(2, "aligned", [&] {
        for (std::size_t s : {1, 7, 16, 100, 4000}) REQUIRE(live.alloc(s) % 16 == 0);
    });
    score.check(4, "500 random allocations and frees", [&] {
        for (auto op : random_trace(500, 11)) live.apply(op);   // checks overlap and patterns
    });
}

PEDAGOG_TEST("Never calls malloc", points(1), number("1.2")) {
    auto m = memory_usage([&] { run_trace(random_trace(200, 5)); });
    REQUIRE_MESSAGE(m.malloc_calls == 0, "mm_alloc must use the arena, not malloc");
    score.award();
}
```

```cpp
// tests/unit/policy_test.cpp
PEDAGOG_TEST("Best fit takes the smallest hole that fits", points(4), number("2.2")) {
    auto arena = guarded_arena(1 << 16);
    mm_init(arena.data(), arena.size(), MM_BEST_FIT);
    void *big = mm_alloc(300), *a = mm_alloc(16), *small = mm_alloc(100), *b = mm_alloc(16);
    mm_free(big); mm_free(small);               // holes of 300 then 100
    REQUIRE_MESSAGE(mm_alloc(90) == small, "best fit should reuse the 100-byte hole");
    score.award();
}

// tests/unit/coalesce_test.cpp
PEDAGOG_TEST("Freeing neighbours coalesces them", points(4), number("3.1")) {
    // Fill the arena with 64-byte blocks, free two neighbours, then ask for 128:
    // only a coalesced hole can hold it.
    ...
}
```

- **Fragmentation:** traces with known peak live bytes; utilization (peak live payload over
  the highest arena byte used) must reach a fixed threshold per trace, each a check worth
  its share. Validation confirms the solution meets them.
- **Timed stress:** `PEDAGOG_TIMING_TEST` with 2¹⁴ to 2¹⁷ random operations, against the
  reference, slack 8 (implicit lists are allowed; quadratic blow-ups aren't).
- **Sanitizer run:** every case runs on the ASan build; `guarded_arena` poisons the pages
  around the arena, so a write past either end is a crash report naming the student's
  line, not silent corruption.

## Alternatives considered

- **GoogleTest (BSD-3-Clause), with death tests.** Instructors know it. But death tests
  fork per assertion to check for an expected crash; they don't isolate an unexpected one.
  It's a compiled library (a recipe, slower builds on the Pis) and has no points or
  visibility, so we'd still write the metadata layer, the per-case runner and limits.
- **Criterion (MIT), which forks per test.** Good crash isolation for C. But its forks
  happen inside the student-linked process (same security as ours), it needs a compiled
  library and recipe, and we'd still need rlimits, the `runner` user, sanitizer handling,
  metadata and results. Our per-case `exec` already gives what its forks give.
- **A native runner instead of pytest** (Rust or C++, writing results.yaml itself). No Python
  in C images and faster startup, but a second results writer, scorer, sanitizer and
  launcher; parity would drift, and Python special checks would be impossible.
- **valgrind only.** No recompilation, and memcheck finds uninitialized reads ASan misses.
  But it's 20–50× slower (worse on the Pis), makes timing meaningless and needs time limits
  scaled. Kept as an opt-in per test.
- **Catch2** (BSL-1.0; what ARCHITECTURE names). v3 is a compiled library; v2's single
  header is no longer developed. Slower to compile than doctest.
- **Our own header, no dependency.** Exactly what we need, but expression decomposition
  (`CHECK(a == b)` showing both values) and a solid assert set are the hard part; doctest
  has them. utest.h (Unlicense, single header) is smaller but has no decomposition.
- **Out-of-process unit tests** (test code in the grader calls student code over RPC, like
  Python's proxies). The strongest isolation, but every student API would need generated
  stubs and serialization. Too costly for authors now.
- **Compiling tests as `grader`.** Simpler file handling, but leaks the solution through
  `#include`/`#embed` in student headers (Security model).
- **A manifest from a solution-linked binary** instead of parsing literals. Allows computed
  metadata, but costs a grader-side compile of every test file per run, or an image-build
  hook hammer doesn't have.
- **A separate framework repo** (`native:1`). Covered under "Where it lives".

## Open questions

Still being discussed with the user:

1. **doctest as a dependency:** MIT, one header, vendored in pedagog-pytest and pinned by
   sha256; slow-moving (2.4.x). It gives the assert set and expression decomposition
   (`CHECK(a == b)` showing both values). Approve it, or prefer our own header or utest.h?
2. **Self-reported unit-test results:** student code linked with the tests can read that
   test file and claim its own checks passed. Accept with the mitigations above and say so
   in the docs, or also add a scan that flags submissions mentioning the harness?
   Recommended: docs now; the scan later, flag only, never auto-fail.
3. **A unit file mixing disclosure levels:** warn (recommended: easier to author) or refuse?

## Rollback

- Everything is additive and opt-in: only assignments with `tests/native.yaml` or C++ tests
  use the module. Python assignments are untouched (their code path doesn't change).
- No pedagog core, database or API change (with 7 as recommended).
- To roll back: pin `pedagog-pytest/3.yaml` back to the 3.1.0 bundle and remove the C/C++
  examples; assignments built on 3.2.0 keep working until rebuilt.

## Steps (PRs)

0. **Spike (not merged):** on a Pi node and in kind, under the grading pod's security
   context: ASan, UBSan and LSan; rlimits with ASan; doctest compile time; per-case exec
   overhead; symbolized frames from gcc's libsanitizer.
1. **python-pytest `feat/native-exec`:** the runner's `put`, `remove`, `exec` with limits and
   capped outputs; tests.
2. **python-pytest `feat/native-build`:** `native.yaml`, compiling the student's code, JSON
   diagnostics and their sanitizer, `run.status: error` on failure.
3. **python-pytest `feat/native-io`:** the I/O folder, `cases.yaml` (items, parts, scoring),
   comparators, diffs.
4. **python-pytest `feat/native-unit`:** the header over doctest (macros, scoring calls,
   rubrics, parts, `PEDAGOG_TEST_EACH`), the fd-3 protocol and its replay into `scoring.py`,
   the manifest parser and `--list` check, crashes and sanitizer reports, disclosure
   grouping.
5. **python-pytest `feat/native-memory`:** counting wrappers, `check_no_leaks`,
   `memory_usage`, `guarded_arena`, valgrind.
6. **python-pytest `feat/native-complexity`:** `Counted<T>`, `count_ops`,
   `expect_grows_like`, `PEDAGOG_TIMING_TEST` and the reference build.
7. **python-pytest `feat/native-python`:** the `program` fixture, `io_case`, `unit_case`,
   check functions; the README (from the reviewed draft); release 3.2.0.
8. **recipes:** pin the 3.2.0 bundle; examples `avl-cpp`, `allocator-c`, then
   `hspt22-<problem>` one PR each.
9. **pedagog:** submodule bumps (merge commits, not squash, for recipes), ARCHITECTURE's
   native-module docs, and an e2e that grades `avl-cpp` in kind, including a
   segfaulting and a non-compiling submission.
