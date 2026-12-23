# Examples move to their own repo, an opt-in submodule

- **Status:** draft for review. Nothing here is implemented: no repo is created and nothing in
  recipes has moved.
- **Decided (2026-12-22):**
  - everything in `recipes/examples/` moves to a new repo, working name `pedagog-org/examples` (Q1);
  - pedagog reaches it through an **opt-in submodule** (`update = none`): normal and
    `--recursive` clones skip it, and CI and `cargo xtask` fetch it when a test needs it.
- **Related:**
  - recipes #34–#46: the 13 UCF HSPT 2022 problems, drafts stacked on recipes #31;
  - recipes #28 / pedagog #239 (the toolchain map form) and recipes #32 (`c-man-pages`), which
    edit `examples/python-versions.yaml` and `examples/man-pages.yaml`;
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
    `python-versions.yaml`, and `man-pages.yaml`, which arrived with recipes #30 after the
    count of 3 was made.

## Consumers (all of them, from a grep of pedagog, recipes and python-pytest)

| Where | What it reads | After the move |
| --- | --- | --- |
| `crates/core/src/recipe/resolve/mod.rs`: `every_os_resolves_to_base_and_every_example_to_full` | `recipes/examples/*` | Split in two: the OS half stays on recipes; `every_example_resolves_to_full` reads `examples/` (see Corpus test) |
| same file: `example_containerfile`, used by `a_workspace_examples_session_stage_…` and `an_upload_example_has_no_session_stage` | `linked-list-python`, `-upload` | Read `examples/`, under the same gate as the corpus test |
| `crates/jobs/src/intake.rs` tests (about 15, e.g. `accepts_the_example_assignment`) | `recipes/examples/linked-list-python`, unconditionally (`unwrap`) | A frozen fixture in `crates/jobs/testdata/linked-list-python/` (16 KB), so they never depend on the opt-in checkout (Q8) |
| `crates/e2e/tests/kind.rs`: `EXAMPLE`, `UPLOAD_EXAMPLE`, `NESTED_EXAMPLE` | three assignments, through hammer and `copy_dir` | `examples/…`; `cargo xtask e2e` fetches the submodule first |
| `crates/xtask/src/main.rs:69` (`kind-as` doc comment) | `recipes/examples/linked-list-python` | `examples/linked-list-python` |
| `crates/xtask/src/main.rs` `images_are_named_after_their_file` | `recipes/examples/linked-list.yaml`, a stale string that names no file | `examples/pointers.yaml` |
| `crates/xtask/src/review.rs`: `--assignment`, routes, `submodule()` | the path given; `recipes` routes to the jobs image | An `examples` pointer change rebuilds no image. A relative `--assignment examples/…` resolves in the PR's worktree, with examples checked out there |
| `crates/core/src/results.rs:1075` | a comment naming `examples/linked-list-python` | Comment only: it names the examples repo |
| `.github/workflows/ci.yml`, `e2e.yml` | `submodules: true`, which should skip `update = none` as plain git does (step 2 checks) | One step that fetches `examples`, plus `PEDAGOG_REQUIRE_EXAMPLES=1` |
| `crates/{api,jobs}/Containerfile` `COPY . .` | the whole build context | `.containerignore` gets `examples/`, so a checkout neither bloats the context nor invalidates the build layer |
| README (Tests, the `xtask plan/dev/squash` lines), SETUP (§ assignments on kind), ARCHITECTURE (recipes tree, `hammer plan` example, Parts), BUILD-ORDER (§ toolchains) | `recipes/examples/…` paths | New paths, and how to fetch the examples |
| `.claude/skills/review/SKILL.md` | `--assignment <path>` | Add: `--assignment examples/<name>` (review fetches it) |
| GLOSSARY | no entry for examples | No change |
| recipes | no README and no CI; AGPL-3.0 `LICENSE` | Only the `examples/` removal |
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
  - the licence and its third-party exceptions (Licence and notices);
  - what may be published (Guard);
  - how to try an example (`cargo xtask examples`, then `kind-as … upload examples/<name>`).
- **LICENSE:** see Q4.
- **No CI at first,** as with recipes. Pedagog's corpus test, run on the bump PR, is the check
  (Q9). The privacy check runs before pushing (Guard).
- **Settings:** merge commits only, with squash and rebase off (Q11). Secret scanning and push
  protection on: GitHub's own, and free for public repos.
- **Never delete it, and never force-push `main`.** Old pedagog commits point at its commits.
  To retire it, archive it.

### The submodule in pedagog

```ini
[submodule "examples"]
	path = examples
	url = https://github.com/pedagog-org/examples.git
	update = none
	shallow = true
```

- **Checked locally with git 2.54:**
  - `clone --recursive`, `submodule update --init [--force] [--recursive]`, `checkout` with
    `submodule.recurse=true` and `worktree add` all skip it ("Skipping submodule 'examples'");
  - `git submodule update --init --checkout examples` fetches it.
- **Pitfall, also checked:** once it's checked out, a later plain `git submodule update`
  doesn't move it when pedagog bumps the pointer. It goes stale. Every fetch therefore goes
  through `--checkout`, and the corpus test warns when the checkout is stale.
- **`cargo xtask examples`:** a new subcommand and helper that runs
  `git submodule update --init --checkout --depth 1 -q examples`.
  - If it fails, the error says what, where, why and what helps (offline, or the pinned commit
    isn't on GitHub).
  - `cargo xtask e2e` calls it first.
  - `cargo xtask review` calls it in the PR's worktree when the PR changes `examples`, or when
    `--assignment` starts with `examples/`.
- **Worktrees and agents:**
  - a new worktree has no examples, the same as a new clone;
  - an agent that needs them runs `cargo xtask examples`, which fetches a shallow copy (about
    15 MB at most, once there's HSPT) into that worktree's own modules directory;
  - `seed-target` is unaffected: seeds only compile.

### Corpus test: finding the examples

- `examples_dir()` sits beside `recipes_dir()` in `resolve/mod.rs`. Its path is
  `CARGO_MANIFEST_DIR/../../examples`, and it counts as checked out when it holds `.git`.
- **Not checked out:**
  - the test returns early, with a note on stderr;
  - with `PEDAGOG_REQUIRE_EXAMPLES` set, it fails instead, with a friendly message:
    "examples/ isn't checked out: run `cargo xtask examples`";
  - CI sets it, so coverage can't silently vanish there (Q6).
- **Stale:** when `git submodule status examples` starts with `+`, the test prints a warning
  that names both commits and `cargo xtask examples`. It doesn't fail, because an author may
  be testing an examples branch on purpose (Q7).
- `every_os_resolves_to_base_and_every_example_to_full` is split so that skipping the examples
  never skips the OS half:
  - `every_os_resolves_to_base` reads recipes and keeps `PEDAGOG_SKIP_RECIPE_CORPUS`;
  - `every_example_resolves_to_full` reads examples. Its loop is today's: flat `*.yaml`, and
    directories with `assignment.yml`.
- `example_containerfile` and its two tests read `examples_dir()`.
- **Store:** examples resolve against the pinned `recipes/`. An example that needs a newer
  recipe fails until pedagog bumps recipes (Merge mechanics).

### CI

- **`ci.yml`:**
  - after checkout, `git submodule update --init --checkout --depth 1 examples`;
  - `PEDAGOG_REQUIRE_EXAMPLES: "1"` in `env`;
  - `submodules: true` stays, for recipes and python-pytest.
- **`e2e.yml`:** the same step. `cargo xtask e2e` fetches it too, and fetching twice is
  harmless.
- **Shallow fetch:** GitHub serves any reachable commit by SHA, so `--depth 1` works for a
  pinned commit. Step 2 checks this on a real runner.
- **Public repo:** no token is needed.

### Licence and notices

- **The repo's own licence** covers original material only (Q4).
- **The top-level README has a "Third-party material" list,** and each such example's README
  credits its source:
  - `hspt22-*/`: © University of Central Florida, all rights reserved, from the tournament
    archive;
  - they are **not under this repo's licence**;
  - the HSPT PRs' READMEs already say this.
- **Risk (Q5):** the UCF archive carries no licence. Publishing it in a public repo is
  redistribution without explicit permission.
  - Using it anyway was decided on 2026-12-21. Asking UCF's programming team for written
    permission is cheap.
  - Check the University of Florida acceptable use policy and copyright rules too.
  - This is not legal advice: verify with UF's Office of the General Counsel or the copyright
    office.

### Guard: no student data, no current-course material

The repo is public, and **a pushed branch or draft PR is already published**. So the guard has
to work before the push.

- **Never in the repo:**
  - student names, emails, UF IDs, usernames, grades, submissions, rosters, LMS exports or
    feedback on student work;
  - TA material;
  - anything from a course that is running now. The user keeps that list outside the repo.
- **Provenance:** each example's README has a Source line: original, third-party (with its
  licence or permission), or adapted from the author's own past course (no student data).
- **Course-archive ports:**
  - they are written locally and never pushed (no branch, no draft PR) until the user has seen
    the whole diff and said to push;
  - the examples README states this, and so does a line in the review skill (Q10).
- **`cargo xtask examples-check [DIR]`** (Q10), in Rust with no new dependency. It flags:
  - email addresses;
  - 8-digit, UF-ID-like numbers outside `tests/**` data files;
  - spreadsheets (`.xlsx`, `.xls`, `.ods`) and CSVs with gradebook headers (`SIS User ID`,
    `Grade`, …);
  - file names like `roster`, `grades`, `submission*`;
  - files over 1 MB that aren't listed in their example's README;
  - an allowlist file, `.examples-check-allow`, for reviewed exceptions.
- **It runs** before every push to examples (agents must), and in pedagog CI on the checked-out
  examples, as a second line.
- **GitHub push protection** catches secrets, though not names.

### Merge mechanics and pointer order

- **Merges:** recipes, python-pytest and **examples** PRs that a pedagog pointer references
  are merged with a merge commit, never squashed. Bump pedagog's pointer only after the PR has
  merged, to the commit on that repo's `main`.
- **Retarget stacked children** to `main` before merging their base with `--delete-branch`.
- **Order for the move:**
  1. Recipes #28 (with pedagog #239) and #32 land first, so the split starts from a
     recipes `main` that has their example edits (Q14). If either is still open by then, its
     example hunk is re-made in the examples repo.
  2. The examples repo is filled from recipes `main` at a named commit `S` (History).
  3. Recipes PR `chore/move-examples` removes `examples/`. It's opened, not merged.
  4. Pedagog PR `chore/examples-repo` adds the submodule (pinned to examples `main`) and the
     changes above. Its recipes pointer goes to step 3's head, so CI runs.
  5. Step 3 merges (merge commit). Step 4's recipes pointer moves to that merge on recipes
     `main`. CI is green, and then step 4 merges.
- **Conflicts:** an open pedagog PR that also bumps recipes takes recipes `main` when it
  rebases. Before step 5, no recipes PR may add to `examples/`.
- **Afterwards:**
  - a change that needs both a new recipe and a new example: recipes merges, pedagog bumps
    recipes, examples merges, pedagog bumps examples. The bumps can share a PR, as long as
    recipes is bumped first;
  - a breaking schema change in pedagog (like #239): the examples PR merges first, then one
    pedagog PR carries both the code and the examples bump. In between, examples `main` is
    ahead of the pinned pedagog, as recipes already is.

### History (Q3)

- **(a) Fresh start (recommended).** One commit, "examples from pedagog-org/recipes@S".
  - The full history stays in recipes for good, linked from the README.
  - No tool, no rewritten SHAs, and old `#NN` references don't point at the wrong repo.
- **(b) `git subtree split --prefix=examples S`.** It ships with git, so it isn't a new tool.
  - It keeps the 16 commits on `main` that touch examples, with new SHAs.
  - "Merge pull request #27" messages then link to examples #27.
- **(c) `git filter-repo --path examples/ --path-rename examples/:`.** The cleanest rewrite, but
  **a new tool that needs approval**. It gives the same result as (b) for this repo.

### Re-homing the HSPT PRs (#34–#46)

- **Why they're draft:** each adds only `examples/hspt22-<problem>/` and is stacked on
  recipes #31 (`pedagog-c-cpp`), which waits for `c-cpp-v1.0.0` (python-pytest #23).
- **Per problem:**
  - `git format-patch feat/pedagog-c-cpp..feat/hspt22-<p>`, then `git am -p2` in the examples
    repo. `-p2` strips `examples/`, keeps authorship, and carries the PDFs as binary patches;
  - push `feat/hspt22-<p>` there and open a draft PR with the same body, its paths updated
    (Q12);
  - close the recipes PR with "moved to pedagog-org/examples#N", unmerged, and delete its
    branch.
- **Their data never enters recipes' history.** GitHub keeps `refs/pull/*`, but clones don't
  fetch them.
- **They merge (merge commits)** only after recipes #31 merges and pedagog bumps recipes. A
  pedagog PR then bumps examples, which runs the corpus test on all 13.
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

## Risks

- **Stale checkout:** a plain `git submodule update` leaves examples behind. Mitigated by the
  `--checkout` helper and the warning.
- **A course-archive push leaks data:** irreversible on a public repo. The guard works before
  the push. If it happens anyway: make the repo private at once, rewrite the history, and ask
  GitHub support to purge cached views.
- **Third-party copyright (HSPT):** Q5.
- **Examples ahead of pedagog:** examples `main` may need a newer schema or recipe than pedagog
  `main` pins. The README says the pinned commit is the one that works.
- **Fetch cost per worktree:** up to about 15 MB shallow, and only when needed.

## Rollback

- **Before recipes `chore/move-examples` merges:** close the pedagog and recipes PRs and
  archive the examples repo. Nothing else has changed.
- **After:**
  - revert the pedagog PR's merge commit, which puts recipes back at its pre-removal pointer
    and removes the submodule;
  - in recipes, `git revert -m 1` the removal merge and bump pedagog to it;
  - archive the examples repo rather than delete it, since old pedagog commits point at it.
- **HSPT data in examples can't be taken out of its history** without a rewrite. That's the
  same one-way door as in recipes, but confined to an opt-in repo.

## Steps

| # | Where (branch) | What | Agent h |
| --- | --- | --- | --- |
| 1 | pedagog `docs/examples-repo-plan` | This plan | done |
| 2 | scratch | Spike: on a GitHub runner, `submodules: true` skips `update = none`, and a shallow fetch of a pinned SHA works; the history option from Q3 tried on a copy | 0.5 |
| 3 | examples `main` | The user creates the repo (or approves `gh repo create`); README (purpose, compatibility, layout, licence, third-party list, publishing rules, before-you-push), LICENSE, content from recipes `S`; settings (merge commits only, push protection) | 1.5 |
| 4 | recipes `chore/move-examples` | Remove `examples/`; body: merge commit, never squash | 0.5 |
| 5 | pedagog `chore/examples-repo` | `.gitmodules`; `cargo xtask examples` with a friendly error; `e2e` and `review` call it; review's routes and `--assignment` resolution; `.containerignore`; tests for the helper's arguments and the routes | 2 |
| 6 | pedagog `chore/examples-repo` | `examples_dir()`, the corpus test split, `PEDAGOG_REQUIRE_EXAMPLES`, the stale warning; `example_containerfile`; the jobs fixture and intake tests; e2e consts; xtask strings; `results.rs` comment | 2 |
| 7 | pedagog `chore/examples-repo` | CI steps and env; README, SETUP, ARCHITECTURE (an Examples section), BUILD-ORDER, review skill; a pointer in the cpp-testing plan | 1.5 |
| 8 | pedagog `chore/examples-repo` | `cargo xtask examples-check` with tests, and its CI step (if Q10 is agreed) | 2.5 |
| 9 | recipes, then pedagog | Merge step 4 (merge commit); repoint step 5's recipes to recipes `main`; `cargo xtask review` on kind with `--assignment examples/linked-list-python`; e2e labelled run; fixes | 1.5 |
| 10 | examples `feat/hspt22-*` ×13 | Re-home #34–#46 (`format-patch` / `am -p2`), close the recipes PRs; re-run the reference solutions | 2 |

- **About 14 agent hours,** or 11.5 without `examples-check` (step 8).
- **Steps 3–9 are one effort.** Step 10 can start right after step 3. Its merges wait for
  recipes #31.
- **Starts after recipes #28 / pedagog #239 and recipes #32 land (Q14).**

## Open questions

- **Q1. Repo name:**
  - `pedagog-org/examples` (recommended: it matches `recipes` and `python-pytest`);
  - or `pedagog-examples`, or `example-assignments`.
- **Q2. Submodule path in pedagog:**
  - `examples/` at the root (recommended, beside `recipes/`);
  - or nested, such as `corpus/examples`.
- **Q3. History:**
  - (a) fresh start (recommended);
  - (b) `git subtree split`;
  - (c) `git filter-repo`, which is new and needs approval.
- **Q4. Licence for original material:**
  - MIT (recommended): instructors copy starters and solutions into their own courses, and
    AGPL's terms fit assignment code poorly. The user is the only author of today's examples,
    so relicensing is their call;
  - AGPL-3.0, like recipes;
  - CC BY 4.0 for text with MIT for code.
- **Q5. HSPT copyright:**
  - ask UCF's programming team for written permission, and publish as decided meanwhile
    (recommended);
  - wait for permission before merging;
  - keep HSPT in a private repo.
- **Q6. Examples not checked out:**
  - skip, but fail when `PEDAGOG_REQUIRE_EXAMPLES` is set, which CI sets (recommended);
  - or fail unless an opt-out variable is set, like recipes. That clashes with opt-in.
- **Q7. Stale checkout:**
  - warn (recommended);
  - or fail.
- **Q8. Jobs intake tests:**
  - a frozen in-tree fixture (recommended);
  - or read the opt-in examples and skip without them.
- **Q9. CI in the examples repo:**
  - none, and the pedagog bump PR is the check (recommended, like recipes);
  - or a workflow that builds pedagog and runs the corpus test on each PR, about 10 min each.
- **Q10. Privacy guard:**
  - "local until approved" for archive ports, `cargo xtask examples-check`, and push protection
    (recommended);
  - add gitleaks, a new tool that needs approval;
  - a private staging repo for ports.
- **Q11. Repo settings:**
  - turn off squash and rebase merges in examples (recommended);
  - and in recipes too, where squashing caused trouble twice.
- **Q12. HSPT PRs in the new repo:**
  - one per problem, as reviewed (recommended);
  - or one PR for all 13.
- **Q13. Shallow fetch** (`shallow = true`, `--depth 1`):
  - yes (recommended);
  - or full history.
- **Q14. Pending example edits in recipes #28 and #32:**
  - land them before the split (recommended);
  - or re-make their hunks in examples.
- **Q15. kind e2e:**
  - keep reading `examples/` through `cargo xtask e2e` (recommended: it grades real examples);
  - or in-tree fixtures like the jobs tests.
- **Q16. The cpp-testing plan:**
  - add a one-line pointer saying its examples go to the examples repo (recommended);
  - or leave it untouched.
- **New dependencies:** none. `git filter-repo` (Q3c) and gitleaks (Q10) only if chosen.
