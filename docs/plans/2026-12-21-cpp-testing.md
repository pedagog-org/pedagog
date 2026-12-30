# Testing C and C++ assignments (the `c-cpp` framework)

C and C++ tests are their own test framework, `c-cpp:1`, with pytest underneath. Its helper,
**pedagog-c-cpp**, is an addon of the C/C++ compilers that requires python and pedagog-pytest,
so authors list only `gcc:13`. Authors write ordinary tests; a rewriter built on libclang
splits each test into a **runner**, which contains the student's code and runs only the
calls into it, and a **validator**, which never contains student code and decides every
check. All of it happens at run time, in the framework's `run-tests`. The authors' README
draft is [2026-12-21-cpp-testing-README-draft.md](2026-12-21-cpp-testing-README-draft.md).

- **Status:** draft for review, revised with the spike's findings
  (`pedagog-org/python-pytest`, branch `spike/c-cpp-libclang`, `spike/FINDINGS.md`) and the
  decisions of 2026-12-21 (Q177–Q196).
- **Consumers:** an original C++ AVL tree, UCF HSPT 2022 problems (one assignment each),
  and an original C memory allocator (see Worked examples).
- **Examples moved:** they now go to `pedagog-org/examples`, not recipes; see
  [2026-12-22-examples-repo.md](2026-12-22-examples-repo.md).

## Rationale

- **Most of the course archive is C and C++:** the AVL tree, the contest problems, the
  allocator, the instruction-set interpreter. Today only Python is graded.
- **C fails differently.** A segfault, an infinite loop or a leak must fail one case, with
  what it printed and where it crashed, not the whole run.
- **Complexity and memory are part of the grade** in data structures and OS courses.
- **In-process checks can't be trusted.** Linking tests with the student's code lets that
  code read the expected values and report "passed" itself.
- **Authors must not have to think about it.** The split comes from ordinary test code,
  exactly; where something can't be verified, the spelling says so (`INSECURE_`).
- **pedagog stays framework-agnostic.** Its renderer, platforms and OS layers know nothing
  about C or C++; the two platform changes here (`requires:`, framework options) are generic.
- **Only who needs it pays for it.** Python assignments get no libclang, Rust module or C
  headers.
- **Parity:** every pedagog-pytest feature exists for C and C++, through one scoring engine.

## Decisions

### Platform (pedagog core)

- **`requires:` on toolchain recipes (Q177).** A recipe lists, per toolchain it needs, the
  versions it accepts, like `addons:`:
  ```yaml
  # toolchains/ubuntu-22/pedagog-c-cpp/1.yaml
  requires: { python: ["3.11", "3.12"], pedagog-pytest: ["3"] }
  ```
  - The author's pick is used if it's on the list, else the newest listed; a pick off the
    list is an upload error naming what's accepted.
  - Required toolchains install before the requirer.
  - `hammer plan` and `describe` show "required by …".
- **`c-cpp:1` is its own framework (Q178),** mapped as `pytest:N` is: `c-cpp:1` → helper
  `pedagog-c-cpp:1`, which gcc's (and later clang's) recipes offer in `addons:`, and which
  `requires` python and pedagog-pytest. Authors list only `gcc:13`.
- **Framework options (Q179, Q200):** `testing.framework` also takes `{ id: c-cpp:1, options:
  … }`, the version inside the id; the short form `c-cpp:1` stays valid. The platform writes `options` unchanged to `/pedagog/framework.yaml`
  in grading and session images and doesn't interpret them. The framework checks them during
  validation (a typo is an error, with a suggestion). This replaces `tests/c-cpp.yaml`.
- **Options default automatically (Q210),** so most assignments write only `framework:
  c-cpp:1`; each stays settable:
  - **`sources: auto`:** every `.c`/`.cpp` file in the code under test, which is what
    `submission.include` kept (the solution's files in validation).
  - **`program: auto`:** the one source that defines `main`, found from the compiled objects'
    symbols (`nm`, run as `runner`), not with libclang, which never parses the submission.
    Two definitions are an error naming both files (an upload error when it's the
    solution); none means no program, and I/O tests are then refused.
  - **`language: auto`:** C17 for `.c`, C++17 for `.cpp`; set it for another standard
    (`c++20`). A mix of `.c` and `.cpp` compiles each file by its extension (`gcc -std=c17`,
    `g++ -std=c++17`) and links with `g++`: the usual way to mix them, and sound as long as
    the C side's headers say `extern "C"`, which is the starter's job. Test files follow the
    same rule (`.c` tests in C, `.cpp` in C++).
- **Toolchains' map form matches (Q200):** the version moves into the id there too,
  `{ id: gcc:13, allow_coexist: true, addons: [gdb:12] }` instead of today's `{ id: gcc,
  version: "13", … }` (`ToolchainSelection` in `crates/core/src/recipe/assignment.rs`).
  - `id: name:version` is parsed like the short form; a trailing `!` stays the short form's
    spelling of `allow_coexist`.
  - The old `version:` key is an upload error saying how to write it ("write `id:
    python:3.12`").
  - The only use in recipes is `recipes/examples/python-versions.yaml`; it and
    ARCHITECTURE's schema example change in the same step.
  - **No transition period:** pedagog is pre-beta with no installs, so no stored upload needs
    the old form to rebuild. (Were there any, the `assignment:` → `policy:` rename's pattern
    would apply: stored uploads still read, new ones refused.)

### Packaging and run time

- **Names:** framework `c-cpp`; package `pedagog-c-cpp`; Python module `pedagog_c_cpp`;
  headers `pedagog.hpp` and `pedagog.h` (MIT); never "native".
- **Same repo as pedagog-pytest** (`pedagog-org/python-pytest`), released together.
- **Everything at run time** (Q166, Q167): no build hook and no renderer stage. The
  framework's `run-tests` rewrites the tests, compiles the validators (as `grader`), compiles
  the student's files once (as `runner`), compiles each test file's runner, runs each case,
  and scores. The same path serves validation, grading pods, a student's workspace (visible
  tests) and hammer locally. Each grading pod redoes the rewrite and validator compiles.
- **If it's too slow, compile in parallel (Q176):** test files' compiles run concurrently,
  up to the pod's CPUs. No precompiled headers and no caching of rewrites or validators.
- **The rewriter (Q169)** is a Rust crate with features `python` (a PyO3 module the framework
  imports in-process) and `cli` (`pedagog-rewrite tests/ out/`, writing both programs of
  every test for authors to read). maturin builds abi3 wheels (Python 3.10+) per
  architecture: aarch64 natively, x86_64 cross-compiled (rustc crashes under qemu).
- **libclang 18, loaded at run time** (Q170, Q190): clang-sys's `runtime` feature, never
  bundled. Ubuntu 22.04's libclang 15 can't parse C++20 range pipelines (`v |
  views::filter(…)`) with any of its libstdc++ versions; 18 parses them, with output
  identical to 15's otherwise. The recipe installs it from LLVM's apt repository for jammy.
- **Only what the rewriter needs (Q195):** `libclang1-18` and the `libllvm18` it links
  (about 147 MB), plus only the `include/` directory of `libclang-common-18-dev` (13 MB),
  extracted from the package; its sanitizer and runtime libraries are left out. About
  160 MB per C/C++ image; `libllvm18` is the floor, since libclang links it.
- **Versions:** pedagog-c-cpp 1.0.0 (I/O tests and special checks), then 1.1.0 (unit
  tests), both recipe `pedagog-c-cpp:1`, requiring pedagog-pytest 3 (3.1.1 is released;
  anything the framework needs from it goes in 3.2.0).
- **Order (Q163):** spike (done) → platform changes and I/O grading → the HSPT problems →
  the rest.

### Security spellings (Q159, Q191)

- Whatever the validator can't verify is spelled `INSECURE_` (macros), `insecure::` (C++)
  or `pedagog_insecure_` (C). A plain spelling on a risky pattern is an upload error naming
  the insecure form.
- Two student values compared → `INSECURE_EXPECT_EQ`; a student's yes/no →
  `INSECURE_EXPECT_TRUE`; checks in flow driven by student values → `insecure::follow(…)`.
- Measurements in the student's process: `INSECURE_TIMING_TEST`, `insecure::memory_usage`,
  `INSECURE_EXPECT_NO_LEAKS() { … }`, and now **`insecure::Counted<T>`,
  `insecure::counting_less<T>` and `insecure::count_ops`** (Q191): comparisons are counted in
  the runner, because a round trip per comparison was measured at about 17 s for a 2¹⁶-key
  tree on a Pi 5.
- Sanitizers stay a safety net: a memory error they find fails the case.

### The split

- **Three layers, one link.** The orchestrator (the framework's pytest plugin, as `grader`)
  launches cases, applies limits, runs I/O tests and Python checks, and scores. Each unit
  case runs a runner (as `runner`, with the student's code) and a validator (as `grader`,
  without), joined by one ordered, two-way Unix socketpair.
- **Follow the test code.** Both programs run all of the test's code; calls into the
  assignment's code run only in the runner, which sends their results; the validator gets
  them through generated stand-ins and evaluates every check. "The assignment's code" is
  exact: names declared in the interface files, by declaration location.
- **Runner copy:** checks shrink to their calls into student code; expected sides never
  appear. **Validator copy:** full checks on received values.
- **Lockstep control flow:** every decision (`if`, loops, range-for, `switch`, `?:`, `&&`,
  `||`, `catch`, C `goto` labels) is computed in both and compared; a mismatch fails the case
  naming the line.
- **Validator-only values (Q146)** never exist in the runner; it asks for an expression's
  value when its own flow needs one.
- **Escaped test data (Q145)** is hashed after every student call, destructors included,
  and changes are sent.
- **Stand-ins (Q148)** come from the starter's headers (or the `interface` option), never
  the submission: values, `void`, object ids and null, exceptions rethrown, callbacks run on
  the validator's side, `operator<<` as text, iterators, templates, statics, `extern`
  globals; field reads rewritten in both copies; C remote pointers.
- **Plain data types (Q147)** are copied as data. **Conversions** must be lossless.
  **Deduced types (Q150)** are pinned to the interface's types.
- **The student side is detected (Q133);** a check that touches no student code is an
  upload error. **Side effects in checks (Q139)** are hoisted.
- **Static checks:** the insecure rule; no control flow inside authors' own macros (Q127);
  pointers in checks only as null, identity or `EXPECT_ALIGNED` (Q128, Q162).
- **Exceptions (Q129)**, **randomness (Q134)**, **floats within a relative 1e-9 (Q135)**,
  **threads: checks on the test's main thread only (Q137)**: as in the README draft.
- **The reference (Q102)** is for `EXPECT_SAME`, timing and validation only.
- **Scoring blocks (Q162):** `POINTS(n, reason) { … }`, `…_ON(item, …)`; a test with
  `points` and no scoring calls earns all of them when every check passes (Q91).
- **C (Q132):** tests in C; `EXPECT_EQ_N`, `EXPECT_ABORTS`/`EXPECT_EXITS`; `setjmp`/`longjmp`
  refused; plain structs serialized from fields.
- **No seccomp (Q120),** and **no doctest**: our own macros, evaluated by the validator.

### From the spike (Q192–Q196)

- **One compile per test file (Q192b),** replacing one per case (Q138): a test file's cases
  share one runner binary and one validator binary, and each case still runs as its own
  fresh runner/validator pair. The validator takes the case from its own arguments, and its
  first exchange checks that the runner is running that case. Measured: 6.3 s against
  22.2 s per submission (5 files, 30 cases) on the M5.
- **Validators at `-O2` without sanitizers (Q193b);** sanitizers stay on student code.
- **Template helpers in tests (Q194b):** for each set of template arguments seen at calls,
  the rewriter writes a concrete copy (the parameters' name tokens substituted, the calls
  renamed, recursion calling the copy itself), reparses, then rewrites as usual. Refused
  with a clear upload error: variadic templates, template-template parameters, partial
  specializations, class templates defined in tests, and `if constexpr` or SFINAE type
  dispatch.
- **Check macros are fully variadic** (`#define EXPECT_EQ(...)`), so braces with commas work
  (`EXPECT_EQ(v, std::vector<int>{3, 5, 8})`); the rewriter takes the sides from the AST.
- **Rewriter mechanics** the spike verified:
  - extents inside macro arguments through `clang_getFileLocation` (the cursor extent
    collapses onto the macro name);
  - the interface decision: `clang_getCursorReferenced`, then
    `clang_getSpecializedCursorTemplate` (free function templates), then
    `clang_getCanonicalCursor`, then the location's file;
  - operator kinds from tokens on any libclang version;
  - range-for over a student container is rewritten as an explicit iterator loop in both
    copies (`begin`/`end`/`!=`/`++` aren't exposed);
  - lambda captures computed from the body's references (`[&]` and `[=]` aren't listed);
  - implicit destructor calls derived from scopes and locals' types (not in the AST);
  - `UnexposedExpr` treated as transparent (every one wraps at most one exposed child);
  - `-nostdinc++` plus the assignment compiler's own C++ include paths (libclang otherwise
    picks the newest gcc installed);
  - all libclang calls on one thread (clang-sys keeps the loaded library per thread).
- **Startup check:** parse `clang_getClangVersion()` (clang-sys's own `version()` can't
  tell versions apart), require 18, and parse a one-line `#include <stddef.h>` file, which
  catches missing builtin headers. About 19 ms.
- **Sanitizers in the grading pod's security context:** ASan, UBSan and LSan report every
  planted bug on arm64, in kind, as uid 901 with no capabilities, no-new-privileges and
  RuntimeDefault seccomp. LSan needs no `SYS_PTRACE`.
- **`RLIMIT_AS` only on the optimized build:** ASan aborts at start under `ulimit -v`;
  `hard_rss_limit_mb` limits the sanitized build (checked periodically, so it overshoots a
  little).
- **`UBSAN_OPTIONS=print_stacktrace=1`:** UBSan reports some memory bugs before ASan, and
  without a stack unless asked. The report parser handles both formats.
- **Pin runner and validator to one CPU:** round trips were 6.4× faster pinned (352 k/s
  against 55 k/s); buffered one-way traffic is never the bottleneck (100 M+ frames/s).
- **No Pi measurement now (Q196):** estimates scale the M5 by 5.5 for a Pi 5. The spike's
  scripts (`sanitize/run-sanitize.sh`, `link/run-link.sh`, `compile/run-compile.sh`, plus
  `ptrace_scope` and page size) are a later check on a Pi: Yama `ptrace_scope` 2 or 3 would
  break LSan, and 16 KiB-page kernels are untested.

### Approved earlier

- Student code compiles once per submission, as `runner`, with fixed flags; a failed build is
  one `run.status: error`.
- Each case: its own processes, with limits on time, memory and output; a crash fails only
  its case.
- Complexity: invariants, operation counting, `expect_grows_like`, then timing against the
  reference on the same machine. Memory: ASan + UBSan per case; LSan reports leaks; valgrind
  opt-in.
- I/O tests with an optional `cases.yaml` (default 0 points); special checks in Python; an
  optional "Compiles cleanly" test; `pedagog-test` for students later.
- HSPT: the public packet and judge data, one assignment per problem, PDF and credit.
- Python parity the other way (Q160) gets its own plan.

## Design

### Pieces

| Piece | Where | What |
| --- | --- | --- |
| `requires:` in the resolver | pedagog `crates/core/src/recipe` | version lists, defaults, ordering, errors, "required by" |
| `testing.framework {id, options}` | pedagog `crates/core` | the long form, and `/pedagog/framework.yaml` in grading and session images |
| pedagog-c-cpp | `python-pytest` repo, `c-cpp/` | `run-tests` (pedagog-pytest's launcher with the c-cpp plugin), the orchestrator, the headers, the link runtime, the PyO3 rewriter; wheels per architecture |
| `pedagog-rewrite` | the same crate, `cli` | a release binary per architecture, for authors |
| recipes | `toolchains/ubuntu-22/pedagog-c-cpp/1.yaml` | `requires:` python and pedagog-pytest; libclang 18 (above); the wheel into pedagog-pytest's venv; `/pedagog/bin/run-tests` pointing at the c-cpp launcher. gcc 12 and 13 offer it in `addons:`; pedagog-pytest's recipe gets `requires: { python: … }` |

- Required toolchains install first, so pedagog-pytest's venv exists when pedagog-c-cpp
  installs into it, and the c-cpp `run-tests` link replaces pytest's.

### A run (validation, grading, workspace, hammer)

1. **Start:** the c-cpp `run-tests` (root) reads `/pedagog/framework.yaml`, checks the options
   (validation fails on a typo, with a suggestion), and starts pytest as `grader` with the
   plugin; the runner server starts as `runner`.
2. **Rewrite** (as `grader`, in its private work dir): load libclang (the startup check),
   parse each test file against the interface with the assignment compiler's include paths,
   instantiate template helpers, run the static checks, and write per test file a runner
   copy, a validator copy, the stand-ins, and a manifest. A static error fails the run.
3. **Compile the validators** (`-O2`, as `grader`), one per test file, in the work dir (0700).
4. **Compile the student's code** once (as `runner`; sanitized and optimized objects), each
   file by its language. If it fails: `run.status: error` with sanitized diagnostics; no
   case runs. Then find `program` if it's `auto` (`nm` on the objects, as `runner`).
5. **Each test file:** `put` its runner copy into the runner's scratch dir; compile and link
   it with the student's objects (as `runner`). A link error fails the cases that call the
   missing name.
6. **Each case:** a socketpair; the validator (as `grader`, `--case N`) gets one end; the
   runner server gets the other with the `exec` request (`SCM_RIGHTS`) and starts the runner
   (`--case N`) with limits in a fresh scratch dir. Both are pinned to one CPU. The first
   exchange checks the case number. The validator reports outcomes and scoring calls to the
   orchestrator, which replays them into `scoring.py`.
7. **Ends:** when the validator finishes; a crash or timeout ends it early, points earned
   stand, and the error names the student call that was running.
8. **I/O cases and Python checks** don't use the link.

### The reference: `EXPECT_SAME` and timing

- **In the same pod, first:** for files with `EXPECT_SAME` or timing tests, the orchestrator
  compiles the runner copy against `/pedagog/solution` and runs those cases with their
  validators, both as `grader`, keeping the values and times in memory for the student's run.
- **Costs** one more compile per such file (timing needed it anyway). No storage, no further
  platform change.
- **If that's too slow:** keep the validation run's values with the build (a generic jobs
  feature fetched by grading pods). Later, only if needed.

### The link protocol

Frames `[u32 length][u8 type][payload]`, 64 KiB buffers, flushed when full, at the end, or
before waiting for an answer (the spike's format).

| From | Message |
| --- | --- |
| both | `hello(case)`: the first exchange; a mismatch fails the case |
| runner | `returned(value)`, `returned_void`, `object(id)`, `null`, `threw(type, what)` |
| runner | `called(callback, args)`: the validator runs its own and answers |
| runner | `field(value)`, `read(value)` (C remote pointers) |
| runner | `escaped(block, bytes)` |
| both | `decision(line, kind, value)` |
| runner | `ask(expr)`: needs a validator-only value |
| runner | `insecure(timing, memory, leaks, ops)` |
| runner | `sanitizer(report)`, `stdout_mark` |

Malformed frames, unknown ids or wrong types fail the case.

### Parity table

| pedagog-pytest | C/C++ unit tests | I/O tests (`cases.yaml`) |
| --- | --- | --- |
| `@rubric_item(name, points, id, clamp, extra_credit)` | `PEDAGOG_TEST(name, points(n), id(..), clamp(..), extra_credit(..))` | an entry with `name`, `points` |
| `@rubric(R, id, name)`, `Rubric`, `item(...)` | `PEDAGOG_RUBRIC(R, item(...))`, `PEDAGOG_RUBRIC_TEST(R, name, ...)` | `items:` |
| `part(...)`, `worth=`, per-part `score`/`feedback` | `part(member, R, name, points(..), worth(..), score(..), feedback(..))` | `parts:` |
| undecorated: pass/fail, 0 of 0 | `PEDAGOG_TEST(name)` | `points: 0`, the default |
| `@number`, `@visibility`, `@solution_expect` | `number(..)`, `visibility(..)`, `hidden(..)`, `expect(fail)` | `number`, `visibility`, `expect` |
| `@timeout`, `--pedagog-timeout` | `timeout(s)`, the `defaults` option | `timeout` |
| `award`, `set`, `nil`, `attempt`, `check` block, step ids | `AWARD`, `SET`, `NIL`, `ATTEMPT`, `POINTS(n, reason) { }`, `step("id")`, `…_ON(item, …)` | each case is a check step |
| `assert` with message → feedback | `EXPECT_*(…, "message")` | `message:` per case |
| parametrize ids `id[param]` | `PEDAGOG_TEST_EACH` | one test per case |
| stdout, `error`/`error-sanitized`, `run.status: error` | the same parts | the same parts |
| fresh process per test | a runner/validator pair per case | a process per case |
| `pytest.raises(T)` | `EXPECT_THROWS_AS(expr, T)` | n/a |
| fixtures, `conftest.py` | helpers in `tests/unit/*.hpp` (template helpers within the limits) | n/a |

Not clean: `award`/`set`/`nil`/`attempt` in I/O tests (use a Python check); computed metadata
(options are constant expressions; `PEDAGOG_TEST_EACH` covers loops); `isolation:
in-process` (no effect, warned); the new conveniences aren't in Python yet (Q160).

### Limits per case

| Limit | How | Default |
| --- | --- | --- |
| time | wall-clock kill of both processes, `RLIMIT_CPU` as a backstop | 10 s |
| memory | `RLIMIT_AS` on the optimized build; ASan's `hard_rss_limit_mb` on the sanitized one | 256 MiB |
| output | capped reads; over it fails the case | 1 MiB per stream |
| processes, files, stack, cores | `RLIMIT_NPROC` 64, `RLIMIT_FSIZE` 16 MiB, `RLIMIT_STACK` 8 MiB, no cores | |
| compile | 60 s and 1 GiB per compiler call | |

### Sanitizers and memory

- Student code: sanitized `-g -O1 -fno-omit-frame-pointer -fsanitize=address,undefined
  -fno-sanitize-recover=all`; optimized `-O2 -g`; `-fdiagnostics-format=json`.
- `ASAN_OPTIONS=detect_leaks=1`, `LSAN_OPTIONS=exitcode=0` under `leaks: report`,
  `UBSAN_OPTIONS=print_stacktrace=1`.
- Crash reports: the signal in words, the student call that was running, what was printed,
  and the student's own frames from either sanitizer's report.
- Counting wrappers (`operator new`/`delete`; `--wrap=malloc,free,calloc,realloc` in C)
  record live blocks, peak and allocation sites in the runner, for the insecure helpers.

### Security model

- **The runner contains** the student's code and its test file's runner copy (calls into
  the student's code, their arguments, control flow, values the flow needs). No expected
  values and no validator-only values.
- **It can't read** `/pedagog/tests`, `/pedagog/solution`, the grader's work dir (rewritten
  and compiled validators, the reference's values) or I/O expected outputs, and can't
  `ptrace` the validator (another uid).
- **Forging fails:** there's no "passed" message; the validator decides every check against
  values only it holds. Made-up values only help if they're right, and the runner never sees
  what right is. Diverging fails at the next decision; malformed frames fail the case.
- **What's left is spelled `INSECURE_`,** plus what a test's own flow reveals by asking.
- **The validator contains no student text,** and libclang parses only the tests and the
  starter's headers, as `grader`.
- **No seccomp:** no secrets in the runner; uid separation, file modes, the pod's limits and
  its network policy cover the rest. The spike ran the sanitizers under RuntimeDefault
  seccomp, so nothing here needs it relaxed either.

### Results mapping

- **Unit test:** one results test; `node` `unit/insert_test.cpp::Insert keeps keys in
  order`; metadata from the manifest (the grader's); items and steps from the validator's
  report; `stdout` interleaved at call boundaries; `error` holds the failed checks' values
  ("rotation_test.cpp:41: t.root()->key was 10, expected 20"), crashes and sanitizer
  reports; `error-sanitized` drops paths, addresses and harness frames.
- **Status:** `pass`; `fail` for failed checks, crashes, timeouts, limits, lockstep
  mismatches and bad conversions; `error` when the case couldn't build or the harness broke.
- **I/O test:** one test per entry or case, each case a check step; the diff in `error`.
- **Run error:** code that doesn't compile, or a static error in the tests.
- **Nested feedback:** parts become format-3 `parts`.

### Validation

- **Static, in every run** (so validation and hammer report them): option typos (with
  suggestions), the static checks and the insecure rule, refused template helpers, names
  missing from the interface, constant options, unique names, I/O files and globs.
- **The validation run:** the solution compiles cleanly and passes everything not marked
  `expect(fail)`; warnings for timing tests under 50 ms at their largest size and for I/O
  tests worth no points.

## Worked examples

### 1. AVL tree (original, C++)

```yaml
# avl-cpp/assignment.yml (excerpt)
environment:
  toolchains: [gcc:13]
testing:
  framework: c-cpp:1
```

No options: the sources are every submitted `.cpp`, `main.cpp` defines `main` so it's the
program, and the language is C++17.

```text
avl-cpp/
  starter/  avl.hpp avl.tpp interpreter.hpp interpreter.cpp main.cpp Makefile samples/
  solution/ (the same files)
  tests/
    unit/  checks.hpp  insert_test.cpp  rotation_test.cpp  delete_test.cpp
           complexity_test.cpp  memory_test.cpp
    io/    cases.yaml  basic.in basic.out  mixed.in mixed.out  hidden/random-1k.in .out
```

```cpp
// tests/unit/checks.hpp: a template helper; pedagog writes is_avl<int> for the calls below
template <class K>
bool is_avl(const Node<K>* n) { /* heights and balance, from n->left, n->right, n->key */ }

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
        EXPECT_TRUE(is_avl(t.root()));
    }
}
```

- **Runner copy:** the inserts; `send(t.root()->key)`; `is_avl<int>`'s field reads, sent as
  they happen; the loop decisions.
- **Validator copy:** stand-ins wait for "returned"; `->key` reads the sent value;
  `EXPECT_EQ(…, 20)` and `is_avl<int>` run here. `20` and the message never reach the
  runner.

```cpp
// tests/unit/complexity_test.cpp
PEDAGOG_TEST("Find is O(log n) comparisons", points(4), number("3.1")) {
    expect_grows_like(log_n, sizes(1 << 10, 1 << 16), [&](std::size_t n) {
        AVL<insecure::Counted<int>> t;
        for (int k : shuffled(n, 3)) t.insert(k);
        return insecure::count_ops([&] { for (int k = 0; k < 100; ++k) t.find(k); }).comparisons / 100.0;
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

What students see is in the README draft's "What students see".

### 2. UCF HSPT 2022 (contest problems, C or C++)

I/O only; no libclang work. These come right after the I/O steps.

```yaml
# hspt22-<problem>/assignment.yml (excerpt)
environment:
  toolchains: [gcc:13]
submission: { include: ["*.c", "*.cpp"] }      # exactly one file
testing:
  framework:
    id: c-cpp:1
    options: { defaults: { stack_mb: 64 } }     # the one submitted file is the program, C or C++
```

```text
hspt22-<problem>/
  README.md            # credit: UCF High School Programming Tournament 2022
  starter/ README.md (credit)  <problem>.pdf  sample.in sample.out
  solution/<problem>.cpp
  tests/io/ cases.yaml  sample.in sample.out  judge.in judge.out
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
// tests/unit/policy_test.c   (no options: mm.c is the only source, and there's no main)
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

- **No overlaps:** patterns written into each block (remote writes in C), checked after
  later calls.
- **Coalescing:** fill the arena with 64-byte blocks, free two neighbours, expect
  `mm_alloc(128)` at the first one's address.
- **Fragmentation:** `mm_largest_free()` and the highest address handed out, against the
  author's thresholds, validated against the solution.
- **Timed stress:** `INSECURE_TIMING_TEST`, 2¹⁴ to 2¹⁷ random operations, slack 8.
- `pedagog_insecure_memory_usage(…).malloc_calls == 0`: the arena is used, not `malloc`.

## Alternatives considered

- **In-process checks over fd 3** (first revision): the student's code can read expected
  values and write "passed".
- **Observe and compare in-process:** the flow would need expected values in the runner.
- **`RUN { }` / `VALIDATE { }` blocks by authors:** harder tests, silent mistakes.
- **Coverage instrumentation:** sees branches, doesn't keep expected values out.
- **A validator re-running against `solution/`:** diverges on student-dependent flow.
- **Taint-based slicing:** guesses; interface declarations are exact.
- **Seccomp on the runner:** nothing secret there.
- **Stand-ins from the student's headers:** student text in a grader-run program.
- **A build-time rewrite stage in pedagog's renderer** (second revision): ties the renderer
  to one framework.
- **A rewriter image, or libclang bundled in the wheel:** another artifact to pin per
  architecture; the OS's package, loaded at run time, is maintained by the distribution.
- **libclang 15 from Ubuntu 22.04:** no C++20 range pipelines.
- **The full libclang packages:** about 40 MB more per image of sanitizer and runtime
  libraries the rewriter never uses.
- **C/C++ inside pedagog-pytest** (one package): every Python image would carry libclang.
- **C/C++ as a `pytest:N` addon** listed by hand (`gcc:13+pedagog-c-cpp:1` with python):
  authors would have to know the plumbing; `requires:` and the `c-cpp` framework hide it.
- **A TU per case** (Q138): 3.5× the compile time (about 2 min against 35 s per submission
  on a Pi 5).
- **`Counted<T>` counted in the validator:** a round trip per comparison (about 17 s for a
  2¹⁶-key tree on a Pi 5).
- **Template helpers: non-templates only, or our own dependent-name lookup:** the first
  burdens authors; the second is our own lookup. Concrete copies keep libclang resolving.
- **The rewriter in Python:** untyped AST handling; Rust with clang-sys matches pedagog.
- **doctest, GoogleTest, Criterion, Catch2:** all check inside the student's process.
- **A native runner instead of pytest:** a second results writer and scorer.
- **valgrind only:** 20–50× slower; kept opt-in.

## Open questions

None open: the long form's shape (Q200) and the run-time fallback (Q176, parallel compiles
only) are decided.

## Rollback

- Opt-in: only `c-cpp` assignments use the framework, and only their images carry it.
- Platform: `requires:` and the framework's long form are additive; existing recipes and
  assignments don't use them. Reverting them reverts the c-cpp recipe with them.
- The toolchain map form: revert the step, and `python-versions.yaml` with it.
- Remove the `pedagog-c-cpp` recipe, gcc's addon entry and the examples.

## Steps (PRs)

**Agent hours** (agents write the code and tests), re-estimated with the spike's findings;
they'll be revised again as steps land.

| # | Repo, branch | What | Hours |
| --- | --- | --- | --- |
| 0 | python-pytest `spike/c-cpp-libclang` | done: libclang, sanitizers, link, compile times | — |
| 1 | pedagog `feat/toolchain-requires` | `requires:` in the resolver; ordering, defaults, errors; "required by" in `hammer plan`/`describe` | 4 |
| 2 | pedagog `feat/framework-options` | `testing.framework { id: c-cpp:1, options }`; `/pedagog/framework.yaml` in grading and session images | 2 |
| 3 | pedagog `feat/toolchain-id-form` | the toolchain map form takes `id: name:version`; the old `version:` key is an upload error saying how to write it; `python-versions.yaml` and ARCHITECTURE's example updated | 1 |
| 4 | python-pytest `feat/c-cpp-package` | pedagog-c-cpp skeleton, its `run-tests`, option checking with suggestions | 3 |
| 5 | python-pytest `feat/c-cpp-exec` | runner `exec`/`put`/`remove`, limits, capped outputs, link fd passing, CPU pinning | 3 |
| 6 | python-pytest `feat/c-cpp-build` | compiling the student's code (each file by its language), the `auto` defaults (`program` from `nm`), diagnostics and their sanitizer, "Compiles cleanly" | 3 |
| 7 | python-pytest `feat/c-cpp-io` | I/O folder, `cases.yaml`, comparators, Python checks and fixtures; release pedagog-c-cpp 1.0.0 | 4 |
| 8 | recipes | pedagog-pytest `requires: python`; the `pedagog-c-cpp:1` recipe (no libclang yet); gcc addons | 2 |
| 9 | recipes | `hspt22-<problem>`, one PR each | 1 per problem |
| 10 | python-pytest `feat/c-cpp-link` | `pedagog.hpp`/`pedagog.h`: variadic macros, options, values, link runtime, `hello`, lockstep, framing | 6 |
| 11 | python-pytest `feat/c-cpp-rewrite` | the rewriter (`python`, `cli`): classify by interface, both copies, hoisting, lockstep, `ask`, escaped data, the spike's mechanics (file locations, iterator loops, captures, destructors, include paths, one thread), static checks, manifest, startup check | 14 |
| 12 | python-pytest `feat/c-cpp-template-helpers` | concrete copies of template helpers, reparse, refusals | 5 |
| 13 | python-pytest `feat/c-cpp-standins` | stand-ins: classes, templates, iterators, exceptions, callbacks, `operator<<`, plain data, conversions, `auto` pinning | 8 |
| 14 | python-pytest `feat/c-cpp-orchestrate` | per-file compiles, per-case pairs, report → `scoring.py`, crashes, timeouts, stdout, results | 5 |
| 15 | python-pytest `feat/c-cpp-c` | C tests: `EXPECT_EQ_N`, aborts/exits, remote pointers, `goto`, structs | 5 |
| 16 | python-pytest `feat/c-cpp-measure` | `insecure::` counting, memory, leaks, timing; `expect_grows_like`; `guarded_arena`; the reference run; `EXPECT_SAME`; valgrind | 4 |
| 17 | python-pytest `feat/c-cpp-release` | maturin wheels (aarch64 native, x86_64 cross); README from the draft; pedagog-c-cpp 1.1.0 | 3 |
| 18 | recipes | libclang 18 from LLVM's apt repository, partial install; examples `avl-cpp`, `allocator-c` | 3 |
| 19 | pedagog `test/c-cpp-e2e` | submodule bumps (merge commits for recipes), ARCHITECTURE, an e2e grading `avl-cpp` in kind: passing, segfaulting, forging and non-compiling submissions | 3 |

About **78 agent hours** for steps 1–19 with no HSPT problems, plus 1 per problem (about
82 with four). Against the previous 73: the platform's `requires:`, framework options and
the toolchain id form (+7), template helpers (+5) and the spike's rewriter mechanics (+2) add; `Counted<T>` in the
runner and per-file compiles save a little. Steps 1–9 give I/O grading and the contest
problems before any rewriter work.
