# Examples move to their own repo, an opt-in submodule

- **Status:** draft for review, with the answers of 2026-12-23 folded in (Decisions). Nothing
  here is implemented: no repo is created and nothing in recipes has moved.
- **Decided:**
  - everything in `recipes/examples/` moves to a new repo, `pedagog-org/examples` (Q1);
  - pedagog reaches it through an **opt-in submodule** (`update = none`): normal and
    `--recursive` clones skip it, and CI and `cargo xtask` fetch it when a test needs it;
  - the rest is under Decisions; Q17 and Q18 are open.
- **Related:**
  - recipes #34–#46: the 13 UCF HSPT 2022 problems, drafts stacked on recipes #31;
  - `docs/plans/2026-12-21-cpp-testing.md` steps 9, 18 and 19 (HSPT, `avl-cpp`, `allocator-c`
    and their e2e).

## Rationale

- **Size.** recipes is a submodule every pedagog clone carries. The HSPT examples add about
  40 MB of judge data (about 15 MB packed), the biggest being astronomy at 13.7 MB, odds at
  12.4 MB and monkey at 5.0 MB. Once that's in recipes' history, it stays there for good.
- **The jobs image carries recipes whole.** `crates/jobs/Containerfile` has
  `COPY recipes /opt/pedagog/recipes`, and `.containerignore` leaves out only
  `recipes/ingredients/`. Every jobs image, and every pull of it onto a Pi, would carry the
  judge data, though jobs reads no example at run time (only tests do).
- **More examples will follow:** HSPT, an AVL tree, a C allocator, and ports from the course
  archive. They are content, not recipes, and they change on a different schedule.
- **Today:** 368 KB in `recipes/examples/`, made up of
  - 4 assignments: `linked-list-python`, `linked-list-python-upload`, `subspaces-python` and
    `isa-interpreter-python`;
  - 4 environment-only files: `compiler-comparison.yaml`, `pointers.yaml`,
    `python-versions.yaml` and `man-pages.yaml`.

## Consumers (all of them, from a grep of pedagog, recipes and python-pytest)

| Where | What it reads | After the move |
| --- | --- | --- |
| `crates/core/src/recipe/resolve/mod.rs`: `every_os_resolves_to_base_and_every_example_to_full` | `recipes/examples/*` | Split in two: the OS half stays on recipes; `every_example_resolves_to_full` reads `examples/` (see Corpus test) |
| same file: `example_containerfile`, used by `a_workspace_examples_session_stage_…` and `an_upload_example_has_no_session_stage` | `linked-list-python`, `-upload` | Read `examples/`, under the same gate as the corpus test |
| `crates/jobs/src/intake.rs` tests (about 15, e.g. `accepts_the_example_assignment`) | `recipes/examples/linked-list-python`, unconditionally (`unwrap`) | A frozen fixture in `crates/jobs/testdata/linked-list-python/` (16 KB), so they never depend on the opt-in checkout (Q8) |
| `crates/jobs/src/assignments.rs`: `judge` | a validation's `results.yaml` | Moves to core, so `cargo xtask validate` judges with the same rules (Examples CI) |
| `crates/e2e/tests/kind.rs`: `EXAMPLE`, `UPLOAD_EXAMPLE`, `NESTED_EXAMPLE` | three assignments, through hammer and `copy_dir` | `examples/…`; `cargo xtask e2e` fetches the submodule first (Q15) |
| `crates/xtask/src/main.rs:69` (`kind-as` doc comment) | `recipes/examples/linked-list-python` | `examples/linked-list-python` |
| `crates/xtask/src/main.rs` `images_are_named_after_their_file` | `recipes/examples/linked-list.yaml`, a stale string that names no file | `examples/pointers.yaml` |
| `crates/xtask/src/review.rs`: `--assignment`, routes, `submodule()` | the path given; `recipes` routes to the jobs image | An `examples` pointer change rebuilds no image. A relative `--assignment examples/…` resolves in the PR's worktree, with examples checked out there |
| `crates/core/src/results.rs:1075` | a comment naming `examples/linked-list-python` | Comment only: it names the examples repo |
| `.github/workflows/ci.yml`, `e2e.yml` | `submodules: true`, which should skip `update = none` as plain git does (step 2 checks) | One step that fetches `examples`, plus `PEDAGOG_REQUIRE_EXAMPLES=1` |
| `crates/{api,jobs}/Containerfile` `COPY . .` | the whole build context | `.containerignore` gets `examples/`, so a checkout neither bloats the context nor invalidates the build layer |
| README (Tests, the `xtask plan/dev/squash` lines), SETUP (§ assignments on kind), ARCHITECTURE (recipes tree, `hammer plan` example, Parts), BUILD-ORDER (§ toolchains) | `recipes/examples/…` paths | New paths, and how to fetch the examples |
| `.claude/skills/review/SKILL.md` | `--assignment <path>` | Add: `--assignment examples/<name>` (review fetches it), and the archive-port rule (Guard) |
| GLOSSARY | no entry for examples | No change |
| recipes | no README and no CI; AGPL-3.0 `LICENSE` | The `examples/` removal, and merge commits only (Q11) |
| python-pytest | no reference to examples | No change |
| `docs/plans/*` (historical) | old paths | Left as-is, as CLAUDE.md asks. The cpp-testing plan is still in progress, so it gets a one-line pointer to this plan (Q16) |
| `cargo xtask seed-target`, `touch_sources` | builds only (`test --no-run`), and skips mode-160000 entries | No change: seeds need no examples |

## Design

### The new repo

- `pedagog-org/examples` (Q1), public, default branch `main`.
- Its layout is today's `recipes/examples/` at the root: `linked-list-python/`,
  `pointers.yaml`, and so on. Later: `hspt22-<problem>/`, `avl-cpp/`, `allocator-c/`.
- **README:**
  - what the repo is, and that pedagog pins it;
  - which pedagog and recipes it works with (the ones whose pointer names its commit);
  - its layout;
  - the licence and its third-party list (Licence and notices);
  - what may be published, and the two reviews before a course-archive port is pushed (Guard);
  - how to try an example (`cargo xtask examples`, then `kind-as … upload examples/<name>`,
    or `cargo xtask validate examples/<name>`);
  - what its CI checks, and what it doesn't (Examples CI).
- **LICENSE:** MIT, for original material (Q4).
- **Its own CI** (Q9): see Examples CI.
- **Settings:** merge commits only, with squash and rebase off (Q11); secret scanning and push
  protection on, GitHub's own and free for public repos (Q10). The exact call, for the user to
  approve once the repo exists:

  ```sh
  gh api -X PATCH repos/pedagog-org/examples \
    -F allow_merge_commit=true -F allow_squash_merge=false -F allow_rebase_merge=false \
    -f 'security_and_analysis[secret_scanning][status]=enabled' \
    -f 'security_and_analysis[secret_scanning_push_protection][status]=enabled'
  ```

- **Never delete it, and never force-push `main`.** Old pedagog commits point at its commits.
  To retire it, archive it.

### The submodule in pedagog

```ini
[submodule "examples"]
	path = examples
	url = https://github.com/pedagog-org/examples.git
	update = none
```

- **Full history, not shallow** (Q13). With a fresh start (Q3) that's about the same size as a
  shallow copy at first (about 15 MB packed once HSPT is in); it grows only with the repo's own
  history.
- **Checked locally with git 2.54:**
  - `clone --recursive`, `submodule update --init [--force] [--recursive]`, `checkout` with
    `submodule.recurse=true` and `worktree add` all skip it ("Skipping submodule 'examples'");
  - `git submodule update --init --checkout examples` fetches it.
- **Pitfall, also checked:** once it's checked out, a later plain `git submodule update`
  doesn't move it when pedagog bumps the pointer, so it falls behind. Every fetch therefore
  goes through `--checkout`, and the corpus test warns when the checkout is behind.
- **`cargo xtask examples`:** a new subcommand and helper that runs
  `git submodule update --init --checkout -q examples`.
  - If it fails, the error says what, where, why and what helps (offline, or the pinned commit
    isn't on GitHub).
  - `cargo xtask e2e` calls it first.
  - `cargo xtask review` calls it in the PR's worktree when the PR changes `examples`, or when
    `--assignment` starts with `examples/`.
- **Worktrees and agents:**
  - a new worktree has no examples, the same as a new clone;
  - an agent that needs them runs `cargo xtask examples`, which fetches them into that
    worktree's own modules directory;
  - `seed-target` is unaffected: seeds only compile.

### Corpus test: finding the examples

- `examples_dir()` sits beside `recipes_dir()` in `resolve/mod.rs`. Its path is
  `CARGO_MANIFEST_DIR/../../examples`, and it counts as checked out when it holds `.git`.
- **Not checked out** (Q6):
  - the test returns early, with a note on stderr;
  - with `PEDAGOG_REQUIRE_EXAMPLES` set, it fails instead, with a friendly message:
    "examples/ isn't checked out: run `cargo xtask examples`";
  - CI sets it, so coverage can't silently vanish there.
- **Behind the pinned commit** (Q7): when `git submodule status examples` starts with `+`, the
  test prints a warning that names both commits and `cargo xtask examples`. It doesn't fail,
  because an author may be testing an examples branch on purpose.
- `every_os_resolves_to_base_and_every_example_to_full` is split so that skipping the examples
  never skips the OS half:
  - `every_os_resolves_to_base` reads recipes and keeps `PEDAGOG_SKIP_RECIPE_CORPUS`;
  - `every_example_resolves_to_full` reads examples. Its loop is today's: flat `*.yaml`, and
    directories with `assignment.yml`.
- `example_containerfile` and its two tests read `examples_dir()`.
- **Store:** examples resolve against the pinned `recipes/`. An example that needs a newer
  recipe fails until pedagog bumps recipes (Merge mechanics).

### CI in pedagog

- **`ci.yml`:**
  - after checkout, `git submodule update --init --checkout examples`;
  - `PEDAGOG_REQUIRE_EXAMPLES: "1"` in `env`;
  - `submodules: true` stays, for recipes and python-pytest.
- **`e2e.yml`:** the same step. `cargo xtask e2e` fetches it too, and fetching twice is
  harmless.
- **Public repo:** no token is needed.

### Examples CI (Q9)

Each examples PR builds and validates the examples it changes; a weekly run covers all of them
(base images drift as their upstream packages change). How it builds is open (Q17); the design
below is option (a), which fits a standard GitHub runner.

- **What the runner has:** docker (pedagog's CI sets `PEDAGOG_ENGINE=docker`), and room for
  kind, which pedagog's `e2e.yml` already runs there in 30–60 min.
- **What validation is today:** jobs builds the image with Kaniko, then a Job runs
  `/pedagog/bin/run-tests --code /pedagog/solution --isolation <mode>` in it. The launcher
  writes `/pedagog/results/results.yaml` and uploads it only when `PEDAGOG_RESULTS_URL` is set.
  jobs' `judge` turns it into passed, failed or invalid. `framework.yaml`, the tests and the
  solution are baked into the image, so nothing else is needed at run time.
- **`cargo xtask validate [--since REF | --all | DIR…]`**, a new pedagog subcommand:
  - **which examples:** the DIRs given; `--since REF`, those whose first path segment changed
    since REF (a directory with `assignment.yml`, or a root `*.yaml`; deleted ones skipped; a
    change under `.github/` means all); `--all`, every one;
  - **checks:** the ones `hammer upload` runs before sending (files, every target resolves,
    packages), factored so both share them;
  - **build:** `build-base` once per OS in the run, then `build`, through `PEDAGOG_ENGINE`;
    ingredients are fetched where none are vendored, as `cargo xtask build` does now;
  - **validation:** `<engine> run --rm --network none` (the network only for `mode: allow`),
    `--cap-drop ALL` plus the launcher's six capabilities, the results directory mounted from a
    temporary directory, then `run-tests` as the Job runs it;
  - **verdict:** jobs' `judge` moves to core and both use it. An example with no reference
    solution, or an environment-only `*.yaml`, is built and its validation skipped, as jobs
    does;
  - **output:** a line per example (passed, failed, invalid, skipped) with its problems, in the
    friendly-error form; it exits non-zero if any failed. In CI it also writes the table to
    `$GITHUB_STEP_SUMMARY`;
  - xtask gains `pedagog-core` as a dependency (in-workspace, not a new crate).
- **Workflow** `.github/workflows/check.yml` in examples:
  - on `pull_request`, weekly `schedule`, and `workflow_dispatch` (with `pedagog-ref`, Q18);
  - checks out `pedagog-org/pedagog` at `main` with `submodules: true`, then the examples
    commit under test at `pedagog/examples`;
  - `Swatinem/rust-cache` for hammer and xtask, as pedagog's CI does;
  - PRs: `cargo xtask validate --since origin/main`; weekly and dispatch: `--all`;
  - GitHub notifies on a failed scheduled run.
- **Time, to be measured in step 2:** about 10–20 min a PR (the base image dominates), and
  30–60 min a week for all.
- **What it doesn't check:** Kaniko, network policies, pod limits, arm64 (the Pis). pedagog's
  bump PR (corpus test), its labelled e2e and `cargo xtask review --assignment examples/<name>`
  stay the full check.

### Licence and notices

- **The repo's own licence (MIT)** covers original material only (Q4).
- **The top-level README has a "Third-party material" list,** and each such example's README
  credits its source:
  - `hspt22-*/`: © University of Central Florida, all rights reserved, from the tournament
    archive; HSPT use is approved (Q5);
  - they are **not under this repo's licence**.

### HSPT statements in Markdown (new)

- Each problem's statement is rewritten as Markdown, `starter/<problem>.md`, in place of
  `starter/<problem>.pdf`. The PDFs are never committed to examples.
- **Credit** at the top of each statement: "© University of Central Florida, HSPT 2022", with
  the archive's URL. The example's README says the statement is rewritten from the problem
  set's pages, under Changes.
- **Content:** the statement's text, input and output specs, sample input and output as code
  blocks, maths as `$…$` (VS Code's built-in Markdown preview renders it), and any figure as an
  image file beside it.
- **No PDF viewer needed:** each `assignment.yml` drops `mathematic.vscode-pdf` from
  `extensions.install` and keeps clangd's extension. recipes #48 stays as a general package.
- `starter/README.md` points at the Markdown statement and "Open Preview".
- **Checks:** Claude compares each rewrite with the PDF (numbers, bounds, sample); the user
  reviews them in the HSPT PR.

### Guard: no student data, no current-course material

The repo is public, and **a pushed branch or draft PR is already published**. So the guard
works before the push.

- **Never in the repo:**
  - student names, emails, UF IDs, usernames, grades, submissions, rosters, LMS exports or
    feedback on student work;
  - TA material;
  - anything from a course that is running now. The user keeps that list outside the repo.
- **Provenance:** each example's README has a Source line: original, third-party (with its
  licence or permission), or adapted from the author's own past course (no student data).
- **Course-archive ports: two reviews before anything is pushed** (Q10):
  1. Claude checks the whole port for the above and lists what it checked and what it found;
  2. the user looks over the whole diff;
  3. nothing is pushed (no branch, no draft PR) until the user says to push.
- The examples README states this, and so does a line in the review skill.
- **GitHub push protection** catches secrets, though not names (repo setting above).

### Merge mechanics and pointer order

- **Merges:** recipes, python-pytest and **examples** PRs that a pedagog pointer references
  are merged with a merge commit, never squashed. examples and recipes allow nothing else
  (Q11). Bump pedagog's pointer only after the PR has merged, to the commit on that repo's
  `main`.
- **Retarget stacked children** to `main` before merging their base with `--delete-branch`.
- **Order for the move** (recipes #28 / pedagog #239 and #32 are merged, Q14):
  1. The examples repo is filled from recipes `main` at a named commit `S` (History).
  2. Recipes PR `chore/move-examples` removes `examples/`. It's opened, not merged.
  3. Pedagog PR `chore/examples-repo` adds the submodule (pinned to examples `main`) and the
     changes above. Its recipes pointer goes to step 2's head, so CI runs.
  4. Step 2 merges (merge commit). Step 3's recipes pointer moves to that merge on recipes
     `main`. CI is green, and then step 3 merges.
- **Conflicts:** an open pedagog PR that also bumps recipes takes recipes `main` when it
  rebases. Before step 4, no recipes PR may add to `examples/`.
- **Afterwards:**
  - a change that needs both a new recipe and a new example: recipes merges, pedagog bumps
    recipes, examples merges, pedagog bumps examples. The bumps can share a PR, as long as
    recipes is bumped first;
  - a breaking schema change in pedagog (like #239): the examples PR merges first, then one
    pedagog PR carries both the code and the examples bump. In between, examples `main` is
    ahead of the pinned pedagog, as recipes already is. Examples CI on that PR runs against
    the pedagog branch (Q18).

### History (Q3)

- **Fresh start.** One commit, "examples from pedagog-org/recipes@S".
- The full history stays in recipes for good, linked from the README.
- No tool, no rewritten SHAs, and old `#NN` references don't point at the wrong repo.

### Moving the HSPT problems (#34–#46): one PR (Q12)

- **Why they're draft:** each adds only `examples/hspt22-<problem>/` and is stacked on
  recipes #31 (`pedagog-c-cpp`), which waits for `c-cpp-v1.0.0` (python-pytest #23).
- **One branch, `feat/hspt22`, in examples, one commit per problem:**
  - `git archive feat/hspt22-<p> examples/hspt22-<p>` from recipes, unpacked at the root with
    the PDF left out;
  - the Markdown statement and the `assignment.yml` / README changes in the same commit, so
    the PDF never enters examples' history;
  - one draft PR whose body carries the 13 problems' write-ups (summary, evidence), their
    paths updated.
- **Close the recipes PRs** with "moved to pedagog-org/examples#N", unmerged, and delete their
  branches. Their data never enters recipes' history: GitHub keeps `refs/pull/*`, but clones
  don't fetch them.
- **It merges (merge commit)** only after recipes #31 merges and pedagog bumps recipes. Until
  then its examples CI fails (pedagog `main` has no `c-cpp:1`). A pedagog PR then bumps
  examples, which runs the corpus test on all 13.
- **The same path for later work:** `avl-cpp` and `allocator-c` (cpp-testing step 18) and
  archive ports go straight to examples. Cpp-testing step 19's e2e reads `examples/avl-cpp`.

## Alternatives considered

- **Keep examples in recipes** (status quo):
  - 40 MB more in every pedagog clone, for good;
  - the jobs image carries it to every node;
  - rejected for size.
- **Git LFS in recipes:**
  - a new tool for every contributor, with `lfs: true` in CI;
  - Kaniko and the jobs image get pointer files unless LFS is pulled;
  - GitHub meters LFS storage and bandwidth, and LFS objects are hard to remove;
  - the jobs image still carries the data;
  - rejected.
- **A normal (not opt-in) submodule:** every `--recursive` clone fetches the data. The user
  chose opt-in.
- **No submodule, xtask fetches by URL at a SHA from a lock file:** this reimplements
  submodules, which goes against "existing, reliable infra". Rejected.
- **Only HSPT moves; small examples stay in recipes:** examples would live in two places. The
  user chose to move everything.
- **Partial clones (`--filter=blob:none`) of recipes:** every user would have to know to do it,
  and the jobs image still carries the data. Rejected.
- **Jobs tests read the opt-in examples** instead of a fixture: about 15 intake tests would
  skip in everyday runs. Rejected (Q8).
- **History by `git subtree split` or `git filter-repo`:** rewritten SHAs, and old `#NN`
  links point at the wrong repo; filter-repo is a new tool. Rejected (Q3).
- **Shallow submodule** (`shallow = true`, `--depth 1`): `git log` there shows one commit until
  unshallowed, for little saving with a fresh start. Rejected (Q13).
- **No examples CI, pedagog's bump PR as the check:** a broken example is found only when
  pedagog bumps, and base-image drift only then. Rejected (Q9).
- **Examples CI that only resolves (`hammer plan` per example, a few minutes):** never builds
  or runs the solution. Rejected: the user asked for builds and validation (Q9).
- **`cargo xtask examples-check`, a scan for names, emails and IDs:** a heuristic that misses
  names; two human reviews before the push instead. Rejected (Q10). So were gitleaks (a new
  tool) and a private staging repo.
- **One examples PR per HSPT problem:** 13 PRs to review and merge for one batch. Rejected
  (Q12).
- **Keep the HSPT PDFs:** a PDF viewer in every HSPT workspace, and binary statements that
  diff badly. Rejected for Markdown (new decision).

## Risks

- **Checkout behind the pin:** a plain `git submodule update` leaves examples behind.
  Mitigated by the `--checkout` helper and the warning.
- **A course-archive push leaks data:** irreversible on a public repo. The two reviews happen
  before the push. If it happens anyway: make the repo private at once, rewrite the history,
  and ask GitHub support to purge cached views.
- **A Markdown statement differs from the original** (a bound, a sample, a sign): students
  solve a different problem than the judge data tests. Mitigated by Claude's comparison with
  the PDF, the user's review, and the reference solution passing the sample in the statement.
- **Examples CI differs from the real path:** docker, not Kaniko; no network policies; x86-64
  only. An example can pass there and fail on the Pis. pedagog's e2e and `review` remain the
  full check (Q17).
- **Examples CI and pedagog `main` drift:** an examples PR that needs unmerged pedagog work
  fails until it runs against that branch (Q18).
- **Examples ahead of pedagog:** examples `main` may need a newer schema or recipe than pedagog
  `main` pins. The README says the pinned commit is the one that works.
- **Fetch cost per worktree:** about 15 MB once HSPT is in, growing with history, and only when
  needed.

## Rollback

- **Before recipes `chore/move-examples` merges:** close the pedagog and recipes PRs and
  archive the examples repo. Nothing else has changed.
- **After:**
  - revert the pedagog PR's merge commit, which puts recipes back at its pre-removal pointer
    and removes the submodule;
  - in recipes, `git revert -m 1` the removal merge and bump pedagog to it;
  - archive the examples repo rather than delete it, since old pedagog commits point at it.
- **`cargo xtask validate` and the `judge` move:** revert their pedagog PR; jobs keeps working
  either way. Examples CI then has nothing to run: remove `check.yml`.
- **Merge settings:** `gh api -X PATCH repos/pedagog-org/recipes -F allow_squash_merge=true
  -F allow_rebase_merge=true` restores recipes (the same for examples).
- **HSPT statements:** the PDFs are still in the recipes PR branches (`refs/pull/*`), so the
  Markdown can be redone or the PDFs brought back.
- **HSPT data in examples can't be taken out of its history** without a rewrite. That's the
  same one-way door as in recipes, but confined to an opt-in repo.

## Steps

| # | Where (branch) | What | Agent h |
| --- | --- | --- | --- |
| 1 | pedagog `docs/examples-repo-plan` | This plan | done |
| 2 | scratch | Spike on a GitHub runner: `submodules: true` skips `update = none`; one Python example built and its solution run with docker, timed (for Q17) | 0.5 |
| 3 | examples `main` | The user creates the repo (or approves `gh repo create pedagog-org/examples --public`) and approves the settings call (The new repo); README (purpose, compatibility, layout, licence, third-party list, publishing rules, the two reviews, CI), LICENSE (MIT), content from recipes `S` | 1.5 |
| 4 | recipes | The user approves `gh api -X PATCH repos/pedagog-org/recipes -F allow_squash_merge=false -F allow_rebase_merge=false` (Q11) | 0.25 |
| 5 | recipes `chore/move-examples` | Remove `examples/`; body: merge commit only | 0.5 |
| 6 | pedagog `chore/examples-repo` | `.gitmodules` (not shallow); `cargo xtask examples` with a friendly error; `e2e` and `review` call it; review's routes and `--assignment` resolution; `.containerignore`; tests for the helper's arguments and the routes | 2 |
| 7 | pedagog `chore/examples-repo` | `examples_dir()`, the corpus test split, `PEDAGOG_REQUIRE_EXAMPLES`, the behind-the-pin warning; `example_containerfile`; the jobs fixture and intake tests; e2e consts; xtask strings; `results.rs` comment | 2 |
| 8 | pedagog `chore/examples-repo` | CI steps and env; README, SETUP, ARCHITECTURE (an Examples section), BUILD-ORDER; review skill (`--assignment examples/…`, the archive-port rule); the pointer in the cpp-testing plan (Q16) | 1.5 |
| 9 | recipes, then pedagog | Merge step 5 (merge commit); repoint step 6's recipes to recipes `main`; `cargo xtask review` on kind with `--assignment examples/linked-list-python`; e2e labelled run; fixes | 1.5 |
| 10 | pedagog `feat/xtask-validate` | `cargo xtask validate` (selection, shared upload checks, build, run, verdict, summary); `judge` to core; tests for the selection, the run's arguments and the verdicts | 3 |
| 11 | examples `ci/check` | `check.yml`: PRs `--since`, weekly and dispatch `--all`, `pedagog-ref`; run on the four Python examples | 1.5 |
| 12 | examples `feat/hspt22` | The 13 problems from #34–#46, PDFs left out, one commit each; one draft PR; close the recipes PRs; reference solutions re-run with `cargo xtask validate` on top of recipes #31 | 1.5 |
| 13 | examples `feat/hspt22` | 13 Markdown statements with the credit line, checked against the PDFs; `assignment.yml` without the PDF viewer; starter README and README updates | 5 |

- **About 21 agent hours** with Q17 (a), up from 14:
  - −2.5: no `examples-check` (Q10);
  - +4.5: `cargo xtask validate` and examples CI (Q9);
  - +5: the Markdown statements (new), about 0.4 h a problem, not counting the user's review;
  - −0.5: one HSPT PR, copied rather than replayed (Q12);
  - +0.25: the recipes setting (Q11).
- With Q17 (b) about 19; with (c) about 22.
- **Steps 3–9 are one effort.** Steps 10–11 follow; 11 needs 10 on pedagog `main`. Steps 12–13
  can start right after step 3. Their merge waits for recipes #31 and pedagog's bump.

## Decisions (2026-12-23, from the user)

- **Q1** Repo: `pedagog-org/examples`.
- **Q2** Path: `examples/` at pedagog's root, beside `recipes/`.
- **Q3** History: fresh start, one import commit.
- **Q4** Licence: MIT for original material; third-party material keeps its own terms.
- **Q5** HSPT use is approved.
- **Q6** Not checked out: skip; fail when `PEDAGOG_REQUIRE_EXAMPLES` is set, which CI sets.
- **Q7** Checkout behind the pin: warn.
- **Q8** Jobs intake tests: a frozen in-tree fixture.
- **Q9** Examples CI builds and validates the examples each PR changes, plus a weekly run over all.
- **Q10** Archive ports: Claude checks for student data, then the user looks; nothing pushed until the user says so; no `examples-check`; push protection on.
- **Q11** Merge commits only, in examples and recipes.
- **Q12** The 13 HSPT problems move as one PR.
- **Q13** Full history, not shallow.
- **Q14** Settled: recipes #28 (with pedagog #239) and #32 are merged.
- **Q15** The kind e2e grades real examples; `cargo xtask e2e` fetches the submodule first.
- **Q16** A one-line pointer in the cpp-testing plan.
- **New** HSPT statements become Markdown with "© University of Central Florida, HSPT 2022"; no PDFs, no PDF viewer; recipes #48 stays a general package.
- **Earlier (PR comment)** HSPT workspaces install clangd's extension through `extensions.install` until build-from-lock; `starter/.clangd` stays.

## Open questions

- **Q17. How examples CI builds and validates:**
  - (a) docker on a standard runner, through `cargo xtask validate` (recommended): about
    10–20 min a PR, 4.5 agent hours; misses Kaniko, network policies and arm64;
  - (b) kind on the runner, as pedagog's e2e: `kind-up`, `kind-load all`, `kind-deploy`,
    `kind-rebuild --wait`, then `hammer upload --wait` per example. The real path, about
    2.5 agent hours, but 30–60 min a PR and as flaky as the e2e;
  - (c) (a) on PRs and (b) weekly: about 5.5 agent hours;
  - any of them can add a weekly arm64 run on GitHub's free arm64 runners for public repos
    (step 2 checks they're offered to the org), about 0.5 h more.
  - Answered 2026-12-23 (PR comment): (a), docker on a standard runner through
    `cargo xtask validate`, with a weekly arm64 run.
  - Changed 2026-12-30 (the user): podman, not docker. `docker build` can't mount
    `/pedagog/recipes` and `/pedagog/ingredients` during the build, as Kaniko and
    `podman build --volume` do. The step 2 spike found podman on the x86-64 (5.7.0) and arm64
    (4.9.3) runners, and both built and validated an example. The rest of (a) stands.
- **Q18. Which pedagog examples CI builds against:**
  - pedagog `main` by default, and a `pedagog-ref` dispatch input for a PR that needs an
    unmerged pedagog branch, such as a breaking schema change (recommended);
  - or a `pedagog.ref` file in the examples repo, edited by such a PR and set back to `main`
    afterwards: visible in review, but one more thing to remember.
- **New dependencies:** none. xtask uses `pedagog-core`, which is in the workspace.
