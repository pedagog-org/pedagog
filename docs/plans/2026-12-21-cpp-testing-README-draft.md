# C and C++ tests (pedagog-pytest's native module)

> **Draft for review**, written as the README this module would ship with. Nothing here
> is built yet. Plan: [2026-12-21-cpp-testing.md](2026-12-21-cpp-testing.md).

Tests for C and C++ assignments, with everything the Python helper has: rubric items,
parts, extra credit, clamps, numbers, visibility, `solution_expect`, time limits and
feedback. Three ways to write them, from least code to most:

| Kind | You write | Good for |
| --- | --- | --- |
| **I/O tests** | `tests/io/NAME.in` and `NAME.out`, and optionally `cases.yaml` | programs that read stdin and print: contest problems, command interpreters |
| **Unit tests** | C++ in `tests/unit/*.cpp` | calling functions and classes directly, in C or C++ |
| **Special checks** | Python in `tests/test_*.py` | outputs with several right answers, custom judges |

Every test case runs in its own process as the unprivileged `runner` user, with limits on
time, memory and output. A crash fails only that case.

```yaml
# assignment.yml
environment:
  toolchains: [gcc:13, python:3.12]   # the helper rides with python
testing:
  framework: pytest:3
```

## Building: `tests/native.yaml`

The student's code is compiled once, with fixed flags, before any test runs. If it doesn't
compile, the run stops with one clear message (the compiler's errors in their files); no
test is run.

```yaml
language: c++17          # c11 | c17 | c++17 | c++20 | auto (by extension: .c, .cpp)
sources: ["*.cpp"]       # the student's files to compile
program: main.cpp        # has main(): used by I/O tests, left out of unit tests
flags: [-Wall]           # added to the fixed flags
link: [-lm]
defaults:                # per case; each test can override
  timeout: 10            # seconds
  memory_mb: 256
  output_kb: 1024        # stdout and stderr each
  stack_mb: 8
sanitizers: fail         # fail | report | off  (AddressSanitizer + UBSan)
leaks: report            # fail | report | off  (LeakSanitizer at exit)
```

Each case runs on the **sanitized build** (`-O1 -g -fsanitize=address,undefined`) unless it
asks for the **optimized build** (`-O2`; `build: optimized`), which timing tests always use.

## Unit tests

```cpp
// tests/unit/insert_test.cpp
#include <pedagog/test.hpp>
#include "avl.hpp"                       // the student's header

PEDAGOG_TEST("Insert keeps balance", points(10), id("insert"), number("1.1")) {
    AVL<int> t;
    score.check(4, "ascending inserts", [&] {
        for (int i = 0; i < 100; ++i) t.insert(i);
        REQUIRE_MESSAGE(is_avl(t), "the tree is out of balance after inserting 0..99");
    });
    score.check(6, "1000 random inserts", [&] { /* ... */ });
}

PEDAGOG_TEST("Empty tree has height 0") {    // no points: pass/fail only, 0 of 0
    CHECK(AVL<int>().height() == 0);
}
```

A test is one rubric item, scored through `score`, like `@rubric_item`. Asserts are
[doctest](#licences)'s: `CHECK` (record and go on), `REQUIRE` (stop the test),
`CHECK_EQ`, `CHECK_THROWS_AS`, `REQUIRE_MESSAGE` and the rest. A failed assert's message
becomes feedback; its values go to the error.

### Test options

Every option is a literal (the grader reads them from your source, so it knows each
test's points even when the student's code doesn't link).

| Option | Example | Default |
| --- | --- | --- |
| `points(n)` | `points(10)` | 0: pass/fail only |
| `id("x")` | `id("insert")` | none |
| `number("x")` | `number("1.1")` | unnumbered, after numbered ones |
| `visibility(level)` | `visibility(after_end)` | `visible`, but `error` `after_end` |
| `visibility(part(level), ...)` | `visibility(error(hidden), stdout(after_end), name(hidden))` | |
| `hidden()` / `hidden(level)` | `hidden(after_publish)`: score hidden until results are released | |
| `expect(fail)` | the reference solution should fail this one | `expect(pass)` |
| `timeout(s)` | `timeout(2)`; `0` disables (the run's deadline still applies) | `defaults.timeout` |
| `memory_mb(n)` | `memory_mb(64)` | `defaults.memory_mb` |
| `build(optimized)` / `build(valgrind)` | run on the `-O2` build, or under valgrind memcheck (20× the time limit) | sanitized |
| `clamp(lo, hi)` | `clamp(unbounded, 0)` for a penalty item | `clamp(0, full)` |
| `extra_credit(kind)` | `extra_credit(bonus)` or `extra_credit(attempted_work)` | none |

Levels: `visible`, `hidden`, `after_end`, `after_publish`. Parts: `score`, `feedback`,
`stdout`, `error`, `name`.

### Scoring calls

On `score`, or on any item or part of a rubric:

| Call | Example |
| --- | --- |
| `check(points, reason, fn)` | `score.check(3, "1000 values", [&] { REQUIRE(sorted(v)); });` adds 3 if `fn` finishes; a failed assert is recorded and the test goes on, ending as failed |
| `check(points, reason, step("id"), fn)` | `score.check(1, "empty", step("empty"), [&] { ... });` names the step |
| `award(points, reason)` | `score.award(full);` `score.award(-1, "one global");` |
| `set(points, reason)` | `score.set(fraction * 4);` replaces the total (shows in the trace) |
| `nil()` | `score.nil();` no points, no feedback, not attempted |
| `attempt()` | `scores.reverse.attempt();` marks attempted-work extra credit attempted |

Awards made before a crash or timeout stand.

### Rubrics and parts

```cpp
PEDAGOG_RUBRIC(Sorting,
    item(correct, "sorts correctly", points(4)),
    item(stable,  "keeps equal elements in order", points(1), extra_credit(bonus)),
    item(late,    "late-file penalty", clamp(unbounded, 0)));

PEDAGOG_RUBRIC_TEST(Sorting, "sort()", id("sort"), number("2")) {
    scores.correct.check(1, "empty list", [&] { REQUIRE(sort({}).empty()); });
    scores.correct.check(3, "1000 values", [&] { REQUIRE(is_sorted(sort(data))); });
}

PEDAGOG_RUBRIC(Bases, part(col, ColumnSpace, "Column space", feedback(after_end)));
PEDAGOG_RUBRIC(PartB,
    part(a2, Bases, "A2", worth(2)),              // Bases rescaled to 2 points
    part(a4, Bases, "A4 (given)", points(0.5)));  // 0.5 of its own, plus Bases
```

`item(...)` and `part(...)` take the options above plus `worth(n)` (parts), and
`score(level)` / `feedback(level)` to hide a part longer than its test. Parts nest up to 8
levels.

### One test per value

```cpp
PEDAGOG_TEST_EACH(int n, (10, 1000, 100000), "Insert {n} keys", points(2), id("insert-n")) {
    AVL<int> t;
    for (int k : shuffled(n, 7)) t.insert(k);
    REQUIRE(t.size() == n);
}
```

Three tests, each in its own process: ids `insert-n[10]`, `insert-n[1000]`, `insert-n[100000]`.

### Helpers

| Helper | Example |
| --- | --- |
| `Counted<T>` | `AVL<Counted<int>> t;` a key that counts its comparisons, copies and moves |
| `count_ops(fn)` | `auto ops = count_ops([&] { t.find(5); }); CHECK(ops.comparisons <= 40);` |
| `counting_less<T>` | `std::set<int, counting_less<int>> s;` the same, as a comparator |
| `expect_grows_like(model, sizes, fn)` | `expect_grows_like(log_n, sizes(1 << 10, 1 << 16), [&](size_t n) { return ops_per_find(n); });` |
| `check_no_leaks(fn)` | `check_no_leaks([&] { AVL<int> t; fill(t, 100); });` fails if anything `fn` allocated is still allocated |
| `memory_usage(fn)` | `auto m = memory_usage([&] { ... }); CHECK(m.peak_bytes < 1 << 20);` also `live_bytes`, `allocations`, `malloc_calls` |
| `live_bytes()` | inside a measurement: bytes allocated and not freed so far |
| `guarded_arena(bytes)` | `auto a = guarded_arena(1 << 20);` memory whose surroundings crash on touch (for allocators) |
| `shuffled(n, seed)` / `random_ints(n, seed)` | the same values on every run |

Models for `expect_grows_like`: `constant`, `log_n`, `n`, `n_log_n`, `n_squared`, with
`slack(x)` (default 2) for how far the measured growth may exceed the model's.

### Timing tests

Timed against the reference solution, built the same way and run on the same machine, at
doubling sizes. A test passes if the student's time stays within `slack` of the
reference's at each size and grows no faster.

```cpp
PEDAGOG_TIMING_TEST("Insert is O(log n)", sizes(1 << 14, 1 << 17), slack(4), points(4)) {
    AVL<int> t;                       // n is the size; timer measures CPU time
    auto keys = shuffled(n, 7);
    timer.measure([&] { for (int k : keys) t.insert(k); });
}
```

Counting operations (`count_ops`) is exact and noise-free; prefer it, and time only what
can't be counted.

### C code

Test C the same way, from C++: include the student's header in `extern "C" { }` if it
doesn't do so itself. Set `language: c17`; the tests still compile as C++.

## I/O tests

```text
tests/io/
  cases.yaml        # optional
  basic.in          # the program's stdin
  basic.out         # the stdout it must print
  hidden/big.in
  hidden/big.out
```

Every `.in` with a `.out` is a case, run once on its own. With no `cases.yaml`, each case
is a pass/fail test worth 0 points (like an undecorated Python test), compared line by line.

```yaml
# tests/io/cases.yaml
defaults:
  compare: lines          # exact | lines | tokens | float(1e-6) | check_routes.py::check
  timeout: 2
tests:
  - cases: "basic*"       # one test per case, named after it, ids io[basic1], ...
    points: 1
    number: "1"
  - name: Judge data      # one test for all its cases
    cases: "hidden/*"
    points: 10
    scoring: all          # all | each (points split evenly); default each
    visibility: { stdout: hidden, error: hidden }
    build: optimized
    memory_mb: 256
  - name: Contest problem # items and parts, as in a rubric
    items:
      - { name: samples, cases: "sample*", points: 0 }
      - { name: judge data, cases: "judge*", points: 10, scoring: all }
      - { name: large input, cases: "large*", points: 2, extra_credit: bonus }
```

| Key | Meaning |
| --- | --- |
| `cases` | glob over case names (paths below `io/`, without `.in`) |
| `name` | one test for all matched cases; without it, one test per case (`{case}` in a name is the case) |
| `id`, `number`, `points`, `visibility`, `expect`, `timeout`, `memory_mb`, `build`, `clamp`, `extra_credit` | as in unit tests |
| `scoring` | `each`: every case is worth its share; `all`: points only when every case passes |
| `items` / `parts` | a rubric: each with `name`, `cases`, `points`, and the keys above; parts nest |
| `compare` | `exact`; `lines` (ignores trailing spaces and blank lines at the end); `tokens` (any whitespace); `float(tol)`; or a Python check |
| `exit_code` | `0` (default: anything else fails) or `any` |
| `args` | command-line arguments |

Each case is a step of its test's feedback, named after the case; the difference goes to
the error.

## Special checks (Python)

For anything the folder can't say. A test here is an ordinary pedagog-pytest test, with
the student's program as a fixture:

```python
from pedagog_pytest import Score, rubric_item
from pedagog_pytest.native import io_case

@rubric_item("Prints any shortest route", points=10)
def test_routes(score: Score, program):
    for name in ("judge1", "judge2"):
        case = io_case(name)
        run = program.run(stdin=case.input, timeout=2)
        with score.check(points=5, reason=name):
            run.require_ok()                       # a crash, timeout or exit code fails here
            assert is_shortest_route(case.input, run.stdout), "not a shortest route"
```

Or, from `cases.yaml`, a check function (`compare: check_routes.py::check`):

```python
def check(case, run) -> bool | str:   # True, or a message saying what's wrong
    return is_shortest_route(case.input, run.stdout) or "not a shortest route"
```

| Python helper | Example |
| --- | --- |
| `program` fixture | `program.run(stdin=b"insert 5\n", args=["-v"], timeout=2, memory_mb=64, build="optimized")` |
| `Run` | `run.stdout`, `run.stderr`, `run.exit_code`, `run.signal`, `run.timed_out`, `run.sanitizer_report`, `run.cpu_seconds`, `run.require_ok()` |
| `io_case(name)` | `case.input`, `case.expected` (bytes) |
| `unit_case(file, name)` | `unit_case("insert_test.cpp", "Insert keeps balance").run()` reuses a C++ case's result in a Python rubric |

## What students see

The same five parts as Python tests (`score`, `feedback`, `stdout`, `error`, `name`).
Illustrative, as `hammer results show` would print them:

```text
1.1  Insert keeps balance                         10 / 10
     ✓ ascending inserts (4)   ✓ 1000 random inserts (6)

1.2  Rotations                                     4 / 8
     ✓ right rotation (4)
     ✗ left-right rotation (4): the root should be 20 after inserting 30, 10, 20
     Error: insert_test.cpp:41: CHECK( 10 == 20 ) failed

1.4  Delete rebalances                             2 / 6
     ✓ delete a leaf (2)
     Crashed: heap-use-after-free (AddressSanitizer)
       avl.cpp:88, in AVL<int>::remove_node(Node*, int)
       avl.cpp:121, in AVL<int>::remove(int)
     Printed before it crashed: removing 5

1.5  Insert 100000 keys                            0 / 4
     Timed out: still running after 2 seconds.

1.6  Destructor frees every node                   0 / 4
     ✗ nothing left allocated (4): 3 blocks (144 bytes) still allocated
       allocated at avl.cpp:42, in AVL<int>::insert(int)

io[basic2]                                         0 / 1
     Error: line 4 differs
       expected: 7 3 12
       printed:  7 12 3
```

If the code doesn't compile, nothing runs, and students see the compiler's messages for
their own files: `avl.cpp:57:12: error: 'heigth' was not declared in this scope`. A
link error names what's missing: "your code doesn't define `AVL<int>::remove(int)`,
which the tests call".

Students see only their own files in traces and diagnostics: never the tests' source,
the harness's frames, or addresses.

## Security

Unit tests are compiled into one program with the student's code, so that code can read
the test file it's linked with and could report results of its own. It can't read any
other test file, the I/O expected outputs, or the solution. Put tests whose details must
stay hidden in their own file (validation warns about a file that mixes them). I/O tests
and special checks are judged outside the student's process.

## Licences

The header (`pedagog/test.hpp`) builds on doctest (MIT), included with it.
