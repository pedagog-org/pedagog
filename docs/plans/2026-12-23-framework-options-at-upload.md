# Refuse unknown framework options at upload (#260)

- **Status:** draft, for review. Nothing here is implemented.
- **Issue:** #260. Found while releasing pedagog-pytest 3.2.0 (recipes#49).
- **Changes an earlier decision:** Q179 in `2026-12-21-cpp-testing.md` says the platform
  "doesn't interpret" options. Here the platform still writes them unread to
  `/pedagog/framework.yaml`, but it also checks their **names** (and listed values)
  against the helper's recipe before it builds.

## Rationale

- **Today a bad option fails late.** `testing.framework.options` is copied unread into the
  image. The framework is the only thing that checks it (pedagog-pytest 3.2.0 refuses any
  option; c-cpp:1 checks every key). That check runs only when the tests run:
  - with a solution, at validation, a few minutes after upload, in the validation log;
  - **without a solution, validation is skipped,** so the first failure is a student's
    grading run (exit 2).
- **Nothing at upload knows a framework's options.** `hammer plan`, `hammer upload`'s local
  check and jobs' intake all run `resolve`, which finds the helper's recipe
  (`pytest:3` → `toolchains/<os>/pedagog-pytest/3.yaml`) but has no list of its options.
- **The fix belongs where the other upload errors are:** `resolve` already refuses an
  unknown toolchain or a framework no toolchain offers, with `help:` lines (CLAUDE.md's
  friendly-error rule), in all three places at once.

## Recommendation (option A)

The helper's recipe declares its options' **names**, and the **allowed values** where an
option is a fixed choice. `resolve` checks `testing.framework.options` against them. Types,
ranges and rules between options stay with the framework's own check, which stays as the
backstop.

```yaml
# recipes: toolchains/ubuntu-22/pedagog-pytest/3.yaml
options: {}                     # takes none

# recipes: toolchains/ubuntu-22/pedagog-c-cpp/1.yaml (when that recipe lands)
options:
  language: { one-of: [auto, c11, c17, "c++17", "c++20"] }
  sources: {}                   # any value: the framework checks it
  program: {}
  interface: {}
  flags: {}
  link: {}
  defaults:
    options: { timeout: {}, memory_mb: {}, output_kb: {}, stack_mb: {} }
  sanitizers: { one-of: [fail, report, "off"] }
  leaks: { one-of: [fail, report, "off"] }
  warnings:
    options: { points: {} }
```

- **The vocabulary has two words:** `one-of:` (the value must be one of these) and
  `options:` (a map with these keys, checked the same way). `{}` accepts any value.
- **Recipe without `options:`:** not checked, as today (Q3).
- **What an author sees** (every problem at once, Q5):

  ```text
  error: testing.framework.options.langauge: c-cpp:1 has no option `langauge`
    help: did you mean `language`?

  error: testing.framework.options.language: `c++23` isn't one of c-cpp:1's languages
    help: write one of `auto`, `c11`, `c17`, `c++17`, `c++20`

  error: testing.framework.options: pytest:3 takes no options, but it sets `timeout`
    help: remove `options:`
  ```

- **Why it only refuses what's certainly wrong:** if the recipe and the framework ever
  disagree, pedagog being looser costs a late error (as today). Pedagog being stricter would
  refuse a valid assignment. So the recipe lists names and fixed choices. It doesn't copy the
  checker's rules (`timeout` > 0 or none, `sources` is `auto` or a list, `warnings` needs
  `points`).
- **Versions line up by construction:** a helper's recipe pins one release. A minor release
  that adds an option changes the same recipe file in the same recipes PR. Until that bump
  the option isn't installed, so refusing it is correct.

## Alternatives considered

| Option | For | Against |
| --- | --- | --- |
| **A. Names and choices in the recipe, checked by `resolve`** (recommended) | Catches #260's case, typos and unsupported values in `hammer plan`, `hammer upload` and intake; ~6.5 h | A second list beside the framework's checker; Q6 guards it |
| A+. A plus types, ranges, `auto`-or-list, nullable | Catches nearly everything at upload | Copies the checker's rules into a pedagog vocabulary (+3–4 h); disagreements refuse valid uploads |
| B. Each release ships a JSON Schema, pinned in the recipe and checked by core | One source of truth | New dependency (a JSON Schema crate); generic messages that break the friendly-error rule; intake doesn't have release assets (they're fetched at build) |
| C. `hammer` runs the framework's checker locally | Exactly the framework's answer | Needs Python and the package, or a built image (slow); web uploads still unchecked |
| D. A build step runs the framework's checker (`run-tests --check-options`) after writing `framework.yaml` | Exactly the framework's answer; no list to keep in step; catches types too | After upload, in the build log; not in `hammer plan`; each framework adds the flag. A good follow-up (Q7) |
| E. Do nothing | No work | Assignments without a solution fail at a student's first grading |

## Open questions

Each is worded so that "yes" accepts the recommendation.

- **Q1:** Take option A: the helper's recipe declares its options, and `resolve` checks them,
  so `hammer plan`, `hammer upload` and jobs' intake refuse bad ones? The framework's own
  check stays. This amends Q179 (the platform reads names, still writes the options unread).
- **Q2:** Check names (nested too) and `one-of` choices only, and leave types, ranges and
  rules between options to the framework at validation?
- **Q3:** A helper recipe without `options:` isn't checked (as today), and `options: {}`
  means "takes none"?
- **Q4:** Declare `options: {}` on pedagog-pytest 1, 2 and 3? (1 and 2 ignore options; 3.2.0
  refuses them.)
- **Q5:** Report every problem in one go, as c-cpp's checker does, rather than stop at the
  first?
- **Q6:** Guard against drift with a test in python-pytest: a committed `c-cpp/options.yaml`
  (in the recipe's syntax) must match the checker's `NAMES`, `DEFAULT_NAMES` and choices. The
  recipe copies that file's block, and the recipes bump PR is where they're compared.
- **Q7:** Leave option D (a build step running the framework's checker) for a follow-up issue,
  not this one?
- **Q8:** Don't re-check assignments already uploaded (no sweep). They're checked again on
  their next upload.

## Risks

- **Two lists of names.** A c-cpp release that renames an option without updating the
  recipe would make pedagog refuse the new name. Q6's test and the bump PR catch it.
- **The decision log changes:** Q179 said the platform doesn't interpret options. This keeps
  the file unread but adds a check. Q1 asks for that change.

## Rollback

- **Revert the pedagog PR.** Recipes can keep their `options:` blocks: `ToolchainRecipe`
  doesn't deny unknown fields, so a pedagog without the check ignores them.
- **Either order deploys safely:** recipes first means unchecked (the key is ignored);
  pedagog first means unchecked (no recipe declares options yet).
- **No data changes,** so there's nothing to migrate back.

## Steps

| # | Where | What | Agent hours |
| --- | --- | --- | --- |
| 1 | pedagog `crates/core` | `options:` on `ToolchainRecipe` (`one-of`, nested `options`), with friendly load errors (unknown spec key, empty `one-of`); inline tests | 1.5 |
| 2 | pedagog `crates/core` resolve | Once the helper is found, check the options against it: `ResolveError::FrameworkOptions` with every problem, each with its path, `help:` and did-you-mean (`problem::closest`); tests for none, typo, nested, bad choice, undeclared | 2 |
| 3 | pedagog `crates/hammer`, `crates/jobs` | Render the new error in `hammer plan` and `upload` (miette `help:`) and intake (422); one test each | 1 |
| 4 | pedagog docs | ARCHITECTURE "Supported Test Frameworks": the platform checks names and choices from the helper's recipe; the recipe format's `options:` | 0.5 |
| 5 | recipes, then a pedagog bump | `options: {}` on pedagog-pytest 1–3 (Q4); bump the submodule with a test that an upload setting `options` on `pytest:3` is refused | 0.5 |
| 6 | python-pytest, then recipes | Q6: `c-cpp/options.yaml` and its test against the checker; the block goes into the pedagog-c-cpp:1 recipe when that recipe lands (after python-pytest #23) | 1 |

- **Total:** about 6.5 agent hours (A+ would add 3–4).
- **Order:** steps 1–4 are one pedagog PR (`feat/framework-options-at-upload`). Step 5 can
  land before or after it. Step 6 follows the c-cpp:1 release.
