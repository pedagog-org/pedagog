# pedagog-c-cpp

> **Draft for review**, written as the README this package would ship with. Nothing here
> is built yet. Plan: [2026-12-21-cpp-testing.md](2026-12-21-cpp-testing.md).

Tests for C and C++ assignments, with everything pedagog-pytest has for Python: rubric
items, parts, extra credit, clamps, numbers, visibility, `solution_expect`, time limits and
feedback. Three kinds, from least code to most:

| Kind | You write | Good for |
| --- | --- | --- |
| **I/O tests** | `tests/io/NAME.in` and `NAME.out`, optionally `cases.yaml` | programs that read stdin and print: contest problems, interpreters |
| **Unit tests** | ordinary C or C++ tests in `tests/unit/` | calling the student's functions and classes directly |
| **Special checks** | Python in `tests/test_*.py` | outputs with several right answers, custom judges |

Write unit tests as you normally would. pedagog splits each one into two programs: a
**runner**, which holds the student's code and runs only the calls into it, and a
**validator**, which holds your expected values and decides every check. The student's
code never sees what you expect, and can't claim a check passed. You don't mark anything
for this; the few things it changes for you are under [Limits](#limits-of-unit-tests).

## Setting up: `assignment.yml`

```yaml
environment:
  toolchains: [gcc:13]           # python and pytest come with the framework
testing:
  framework: c-cpp:1             # usually all you need
```

Every option has a default that works out what it can; set one only to change it:

```yaml
testing:
  framework:
    id: c-cpp:1
    options:
      language: auto             # C17 for .c, C++17 for .cpp; or c11 | c17 | c++17 | c++20
      sources: auto              # every submitted .c and .cpp file; or a list of globs
      program: auto              # the one file that defines main(); or a file name
      interface: ~               # default: the starter's headers. Else e.g. tests/interface.hpp
      flags: [-Wall]
      link: [-lm]
      defaults: { timeout: 10, memory_mb: 256, output_kb: 1024, stack_mb: 8 }
      sanitizers: fail           # fail | report | off  (AddressSanitizer + UBSan)
      leaks: report              # fail | report | off  (LeakSanitizer at exit)
      warnings: ~                # { points: 2 } adds a "Compiles cleanly" test
```

- **`sources`:** the files the submission kept (after `submission.include`) that end in `.c`
  or `.cpp`; headers are included, not compiled.
- **`program`:** the source that defines `main` is the program, used by I/O tests and left
  out of unit tests. Two that define it are an error naming both; with none, there's no
  program, and I/O tests are refused.
- **`language`:** a mix of `.c` and `.cpp` works: each file compiles as its own language
  and the program links as C++ (the C side's headers need `extern "C"`).
- A misspelled option fails validation, suggesting the one you meant.

- If the student's code doesn't compile, nothing runs, and they see the compiler's errors
  for their own files.
- **The interface** is what students implement: every name declared in it is "the
  student's code" to the tests. It's read from the starter, never from the submission.
- Cases run on the **sanitized build** (`-O1 -g -fsanitize=address,undefined`) unless they
  say `build(optimized)` (`-O2`); timing tests always use the optimized build.
- `pedagog-rewrite tests/ out/` writes both programs of every test, to see what runs where.

## Unit tests

```cpp
// tests/unit/insert_test.cpp
#include <pedagog.hpp>
#include "avl.hpp"

PEDAGOG_TEST("Insert keeps keys in order", points(5), number("1.1")) {
    AVL<int> t;
    for (int k : {5, 3, 8}) t.insert(k);
    EXPECT_EQ(t.size(), 3);
    EXPECT_EQ(t.inorder(), std::vector<int>{3, 5, 8}, "inorder() should list keys sorted");
}
```

A test with `points` and no scoring calls earns all of them when every check passes. A
test without `points` is pass/fail, worth 0.

### Checks

Every `EXPECT_` records a failure and goes on; its `REQUIRE_` form stops the test (or the
`POINTS` block it's in). An optional last argument is a message, shown as feedback.

| Check | Example |
| --- | --- |
| `EXPECT_EQ`, `_NE`, `_LT`, `_LE`, `_GT`, `_GE` | `EXPECT_EQ(t.height(), 3);` floats compare within a relative 1e-9 |
| `EXPECT_EQ(a, b, within(tol))` | `EXPECT_EQ(mean(v), 2.5, within(1e-6));` |
| `EXPECT_THAT(value, predicate)` | `EXPECT_THAT(t.keys(), same_items({1, 2, 3}));` `is_sorted()`, `within(x, tol)`, `contains(x)`, `all_of(pred)` |
| `EXPECT_SAME(expr)` | `EXPECT_SAME(t.preorder());` equal to what the reference solution gives at this check |
| `EXPECT_TRUE` / `EXPECT_FALSE` | `EXPECT_TRUE(is_avl(t.root()));` a yes/no your code computes |
| `EXPECT_THROWS_AS(expr, T)` / `EXPECT_NOTHROW(expr)` | `EXPECT_THROWS_AS(t.min(), std::out_of_range);` |
| `EXPECT_ALIGNED(p, n)` | `EXPECT_ALIGNED(mm_alloc(7), 16);` |
| `EXPECT_EQ_N(p, expected, n)` | C: `EXPECT_EQ_N(sorted, (int[]){1, 2, 3}, 3);` arrays whose length isn't in the type |
| `EXPECT_ABORTS(expr)` / `EXPECT_EXITS(expr, code)` | C: `EXPECT_ABORTS(stack_pop(&s));` |

Any other exception that escapes a test fails it, naming the exception.

### Scoring

| Call | Example |
| --- | --- |
| `POINTS(n, reason) { … }` | `POINTS(3, "1000 random inserts") { … }` earns 3 if every check inside passes; a failure ends only the block |
| `POINTS(n, reason, step("id"))` | names the step, to follow it across runs |
| `AWARD(n, reason)` | `AWARD(FULL);` `AWARD(-1, "one global");` |
| `SET(n, reason)` | `SET(0.5 * FULL);` replaces the total (shows in the trace) |
| `NIL()` | no points, no feedback, not attempted |
| `ATTEMPT()` | marks attempted-work extra credit attempted |
| `…_ON(item, …)` | `POINTS_ON(stable, 1, "equal keys") { … }`, `AWARD_ON(a4.col, 0.5)`: on a rubric item or part |

Points earned before a crash or timeout stand.

### Test options

Options are constant expressions.

| Option | Example | Default |
| --- | --- | --- |
| `points(n)` | `points(10)` | 0: pass/fail only |
| `id("x")` / `number("x")` | `id("insert")`, `number("1.1")` | none; unnumbered tests come last |
| `visibility(level)` | `visibility(after_end)` | `visible`, but `error` `after_end` |
| `visibility(part(level), …)` | `visibility(error(hidden), stdout(after_end), name(hidden))` | |
| `hidden()` / `hidden(level)` | `hidden(after_publish)`: score hidden until results are released | |
| `expect(fail)` | the reference solution should fail this one | `expect(pass)` |
| `timeout(s)`, `memory_mb(n)` | `timeout(2)`; `0` disables (the run's deadline still applies) | `defaults` |
| `build(kind)` | `build(optimized)`, `build(valgrind)` (memcheck, 20× the time limit) | sanitized |
| `clamp(lo, hi)` | `clamp(unbounded, 0)` for a penalty | `clamp(0, FULL)` |
| `extra_credit(kind)` | `extra_credit(bonus)`, `extra_credit(attempted_work)` | none |

Levels: `visible`, `hidden`, `after_end`, `after_publish`. Parts: `score`, `feedback`,
`stdout`, `error`, `name`.

### Rubrics, parts, and one test per value

```cpp
PEDAGOG_RUBRIC(Sorting,
    item(correct, "sorts correctly", points(4)),
    item(stable,  "keeps equal elements in order", points(1), extra_credit(bonus)),
    item(late,    "late-file penalty", clamp(unbounded, 0)));

PEDAGOG_RUBRIC_TEST(Sorting, "sort()", id("sort")) {
    POINTS_ON(correct, 4, "1000 values") { EXPECT_THAT(sort(data), is_sorted()); }
}

PEDAGOG_RUBRIC(PartB,
    part(a2, Bases, "A2", worth(2)),              // Bases rescaled to 2 points
    part(a4, Bases, "A4 (given)", points(0.5)));  // 0.5 of its own, plus Bases

PEDAGOG_TEST_EACH(int n, (10, 1000, 100000), "Insert {n} keys", points(2), id("insert-n")) {
    AVL<int> t;
    for (int k : shuffled(n, 7)) t.insert(k);
    EXPECT_EQ(t.size(), n);
}
```

`item` and `part` take the options above, plus `worth(n)` (parts) and `score(level)` /
`feedback(level)` to hide a part longer than its test. Parts nest 8 levels.
`PEDAGOG_TEST_EACH` makes one test per value, each in its own process (`insert-n[10]`, …).

### Helpers

| Helper | Example |
| --- | --- |
| `shuffled(n, seed)`, `random_ints(n, seed)` | the same values every run (`rand()`, `time()` and `std::random_device` in tests are seeded too, apart from the student's) |
| `expect_grows_like(model, sizes, fn)` | `expect_grows_like(log_n, sizes(1 << 10, 1 << 16), [&](size_t n) { return finds_cost(n); });` models `constant`, `log_n`, `n`, `n_log_n`, `n_squared`; `slack(x)`, default 2 |
| `guarded_arena(bytes)` | `auto a = guarded_arena(1 << 20);` memory handed to the student whose surroundings crash on touch |

### Insecure checks

Some things can only be measured or answered inside the student's process, so the
student's code could fake them. Those spellings start with `INSECURE_` (macros),
`insecure::` (C++) or `pedagog_insecure_` (C), so choosing one is choosing that risk.
Using a plain spelling where only an insecure one fits is an upload error that names it.

| Insecure form | Example | Because |
| --- | --- | --- |
| `INSECURE_EXPECT_EQ(a, b)` | `INSECURE_EXPECT_EQ(copy, t);` | both sides are the student's (compared with their own `==`) |
| `INSECURE_EXPECT_TRUE(expr)` | `INSECURE_EXPECT_TRUE(t.is_balanced());` | a yes/no the student's code answers |
| `insecure::follow(range)` | `for (int k : insecure::follow(t.keys())) EXPECT_GT(k, 0);` | the student's values drive the loop; it could run zero times |
| `insecure::Counted<T>` | `AVL<insecure::Counted<int>> t;` a key that counts its comparisons, copies and moves | they're counted in the student's process (asking for each would be far too slow) |
| `insecure::counting_less<T>` | `std::set<int, insecure::counting_less<int>> s;` the same, as a comparator | the same |
| `insecure::count_ops(fn)` | `auto ops = insecure::count_ops([&] { t.find(5); }); EXPECT_LE(ops.comparisons, 40);` | the same |
| `INSECURE_EXPECT_NO_LEAKS() { … }` | `INSECURE_EXPECT_NO_LEAKS() { AVL<int> t; fill(t, 100); }` | allocations are counted in the student's process |
| `insecure::memory_usage(fn)` | `EXPECT_LT(insecure::memory_usage([&] { … }).peak_bytes, 1 << 20);` also `live_bytes`, `allocations`, `malloc_calls` | the same |
| `INSECURE_TIMING_TEST` | below | the clock runs in the student's process |

C spells the functions `pedagog_insecure_memory_usage(…)` and so on.

Sanitizers aren't checks: a memory error found by one always fails the case.

### Timing tests

```cpp
INSECURE_TIMING_TEST("Insert is O(log n)", sizes(1 << 14, 1 << 17), slack(4), points(4)) {
    AVL<int> t;
    for (int k : shuffled(n, 7)) t.insert(k);    // only time inside the student's calls counts
}
```

Run at doubling sizes against the reference solution, built the same way and on the same
machine. Passes if the student's time stays within `slack` of the reference's at each size
and grows no faster. Prefer counting operations (`insecure::Counted<T>`) where you can:
counts are exact; times are noisy.

### C

Tests for C assignments are written in C, the same way, with `#include <pedagog.h>`.
Differences: `EXPECT_EQ_N` for arrays, `EXPECT_ABORTS`/`EXPECT_EXITS` instead of
exceptions, and `setjmp`/`longjmp` are refused.

## Limits of unit tests

pedagog follows your code exactly; these are the few things it can't follow. Each is an
upload error (also from `hammer` locally), never a guess.

| Refused | Do instead |
| --- | --- |
| A check that doesn't touch the student's code | check the student's results; asserts about your own data belong in your helpers |
| `EXPECT_EQ` between two student values | `INSECURE_EXPECT_EQ` |
| A student's yes/no worth points, like `EXPECT_TRUE(t.is_balanced())` | check it yourself (`is_avl(t.root())`), or `INSECURE_EXPECT_TRUE` |
| Checks in a loop the student's values drive | loop over your own data, or `insecure::follow(…)` |
| Pointers in checks other than null, identity and `EXPECT_ALIGNED` | compare what they point to |
| `if`, loops or `return` inside your own macros | write it out, or use a function |
| Checks or test logic on threads other than the test's own | student code may use threads; testing concurrency comes later |
| In your own template helpers: variadic templates, template-template parameters, partial specializations, class templates, `if constexpr` or SFINAE on types | plain function templates work (pedagog writes a copy per type used); otherwise write the helper for the types you need |

At run time, a student value that doesn't fit the interface's type (`2.5` where it says
`int`) fails the case, naming the function and both types.

## I/O tests

```text
tests/io/
  cases.yaml        # optional
  basic.in          # the program's stdin
  basic.out         # the stdout it must print
  hidden/big.in     hidden/big.out
```

Every `.in` with a `.out` is a case, run on its own. With no `cases.yaml`, each case is a
pass/fail test worth 0 points (like an undecorated Python test), compared line by line.

```yaml
# tests/io/cases.yaml
defaults: { compare: lines, timeout: 2 }
tests:
  - cases: "basic*"       # one test per case, named after it: io[basic1], ...
    points: 1
  - name: Judge data      # one test for all its cases
    cases: "hidden/*"
    points: 10
    scoring: all          # all | each (points split evenly; default)
    visibility: { stdout: hidden, error: hidden }
    build: optimized
  - name: Contest problem # items and parts, as in a rubric
    items:
      - { name: samples, cases: "sample*", points: 0 }
      - { name: judge data, cases: "judge*", points: 10, scoring: all }
```

| Key | Meaning |
| --- | --- |
| `cases` | glob over case names (paths below `io/`, without `.in`) |
| `name` | one test for all matched cases; without it, one test per case (`{case}` in a name is the case) |
| `id`, `number`, `points`, `visibility`, `expect`, `timeout`, `memory_mb`, `build`, `clamp`, `extra_credit` | as in unit tests |
| `scoring` | `each`: every case is worth its share; `all`: points only when every case passes |
| `items` / `parts` | a rubric: each with `name`, `cases`, `points` and the keys above; parts nest |
| `compare` | `exact`; `lines` (ignores trailing spaces and blank lines at the end); `tokens`; `float(tol)`; or a Python check, `check_routes.py::check` |
| `exit_code` | `0` (default: anything else fails) or `any` |
| `args` | command-line arguments |

Each case is a step of its test's feedback; the difference goes to the error.

## Special checks (Python)

Ordinary pedagog-pytest tests, with the student's program as a fixture:

```python
from pedagog_pytest import Score, rubric_item
from pedagog_c_cpp import io_case

@rubric_item("Prints any shortest route", points=10)
def test_routes(score: Score, program):
    for name in ("judge1", "judge2"):
        case = io_case(name)
        run = program.run(stdin=case.input, timeout=2)
        with score.check(points=5, reason=name):
            run.require_ok()                       # a crash, timeout or exit code fails here
            assert is_shortest_route(case.input, run.stdout), "not a shortest route"

# or, from cases.yaml (compare: check_routes.py::check):
def check(case, run) -> bool | str:                # True, or what's wrong
    return is_shortest_route(case.input, run.stdout) or "not a shortest route"
```

| Python helper | Example |
| --- | --- |
| `program` fixture | `program.run(stdin=b"insert 5\n", args=["-v"], timeout=2, memory_mb=64, build="optimized")` |
| `Run` | `.stdout`, `.stderr`, `.exit_code`, `.signal`, `.timed_out`, `.sanitizer_report`, `.cpu_seconds`, `.require_ok()` |
| `io_case(name)` | `.input`, `.expected` (bytes) |
| `unit_case(file, name)` | `unit_case("insert_test.cpp", "Insert keeps keys in order").run()`: a unit test's result, inside a Python rubric |

## Writing effective tests

- **Check whole values.** `EXPECT_EQ(t.inorder(), want)` catches more than checking the
  size and the first key.
- **Check properties yourself, not the student's report of them.** Walk the tree with
  your own `is_avl(t.root())` rather than asking `t.is_balanced()`.
- **Compare collections whole,** with `same_items` when order doesn't matter.
- **Loop over your own data.** `for (int k : keys) EXPECT_TRUE(t.contains(k));` can't run
  zero times; a loop over the student's `t.keys()` can.
- **Use `EXPECT_SAME` for long outputs** instead of pasting the reference's answer.
- **Check structure, then count, then time.** Your own invariant checks (`is_avl`) are
  secure; counts are exact but measured in the student's process; times are neither.
- **One idea per test, numbered,** with a message on each check that says what's wrong in
  the student's terms.
- **Keep secrets in your own variables.** Values that never reach the student's code stay
  on your side automatically, even in an `if`.

## What students see

The same five parts as Python tests (`score`, `feedback`, `stdout`, `error`, `name`).
Illustrative:

```text
1.1  Insert keeps keys in order                    5 / 5

1.2  Rotations                                     4 / 8
     ✓ right rotation (4)
     ✗ left-right rotation (4): the root should be 20 after inserting 30, 10, 20
     Error: rotation_test.cpp:41: t.root()->key was 10, expected 20

1.4  Delete rebalances                             2 / 6
     ✓ delete a leaf (2)
     Crashed in your code during t.remove(5) (delete_test.cpp:30): heap-use-after-free
       avl.cpp:88, in AVL<int>::remove_node(Node*, int)
       avl.cpp:121, in AVL<int>::remove(int)
     Printed before it crashed: removing 5

1.5  Insert 100000 keys                            0 / 4
     Timed out: still running after 2 seconds.

1.6  Destructor frees every node                   0 / 4
     ✗ nothing left allocated (4): 3 blocks (144 bytes) still allocated
       allocated at avl.cpp:42, in AVL<int>::insert(int)

2.1  Height after deletes                          0 / 2
     Your program went a different way than the test at delete_test.cpp:57 (while):
     its memory may be corrupted.

io[basic2]                                         0 / 1
     Error: line 4 differs
       expected: 7 3 12
       printed:  7 12 3
```

Code that doesn't compile: "The tests couldn't run with your code", then their compiler
errors (`avl.cpp:57:12: error: 'heigth' was not declared in this scope`). A missing
function is named: "your code doesn't define `AVL<int>::remove(int)`, which the tests
call". Students see only their own files in traces: never the tests' source or addresses.

## Licences

`pedagog.hpp` and `pedagog.h` are MIT, so you can ship them in starters; the rest of
pedagog-c-cpp is AGPL-3.0, like pedagog-pytest.
