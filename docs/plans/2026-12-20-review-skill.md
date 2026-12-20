# Review skill and `cargo xtask review`

## Rationale

- Reviews are where the user spends their time, and each one is set up by hand today: pick the build to load, find an account, find the course, remember the URL, write instructions.
- The setup is slow (a fresh `kind-up` plus image builds) and inconsistent (the saved `prof` session is really `e2e-prof@kind.local`; `grad@kind.local` was dropped from the course).
- The presentation varies between reviews, so the user has to ask what they're looking at and what "good" means.
- One command brings the cluster to the PR's state with known accounts; one skill says what to present and how to follow the verdict through.

## Scope (decided)

- **B + C:** the skill sets up, presents, collects the verdict and follows through. UI changes also get screenshots or a GIF from Chrome.
- **Both:** a skill (`.claude/skills/review/SKILL.md`, checked in) and a command (`cargo xtask review <PR>`).
- **One skill** for UI, CLI and code-only reviews; a section per kind.
- **Reuse the running cluster** by default; `--fresh` starts over.
- **Accounts:** `reviewer@kind.local` (instructor) and `student@kind.local` in a course `review`.

## What a review presents

The skill requires these sections, in this order:

1. **The issue** — what problem the PR solves, in 1–2 lines, in glossary terms. Links the ticket or plan.
2. **What changed** — 2–3 lines; the user-visible behaviour first, then code only if it matters to the review.
3. **Where** — URL (or command), which account, which course/assignment, and whether it's set up already. Copy-pasteable.
4. **Instructions** — numbered steps to reach the thing under review.
5. **Acceptance criteria** — numbered checks, each with the expected result: "Open X → you see Y". Edge cases as their own checks.
6. **Evidence** — UI: screenshots or a GIF, captured on the same steps. CLI: the command and its output. Code-only: the test that covers it.
7. **Known gaps** — what is knowingly not done or deferred, with the ticket.
8. **How to answer** — "reply by check number: ok / not ok + note"; anything not mentioned counts as unreviewed, not approved.

Follow-through after the verdict:

- All ok → merge per the standing rules (stacked: retarget the child first; recipes/python-pytest pointers: merge commit).
- A check failed → fix on the PR branch, re-run only the failed checks, present again with just those.
- A note without ok/not ok → treat as a question, not a verdict.

## `cargo xtask review <PR>`

1. `gh pr view <PR>` for the head sha and changed paths.
2. Check out the head into `target/review/<PR>` (a worktree), unless it is already there at that sha.
3. Decide what to rebuild from the changed paths: `crates/web` only → no images, use `web-dev`; `crates/api`/`store`/`core` → api; `crates/jobs`/`k8s`/`core` → jobs; `deploy/` → `kind-deploy`; `migrations` → see open question 2.
4. Reuse the cluster if it's up; `--fresh` runs `kind-up` + `kind-deploy` first.
5. Ensure the review accounts and course: add `reviewer@kind.local` as admin, create course `review`, enrol `student@kind.local`, log both in (`target/kind/reviewer`, `target/kind/student`). Idempotent.
6. Optionally `--assignment <path>` uploads an example assignment into `review`.
7. Print the Where block (URLs, accounts, login hint via Mailpit) for the skill to paste.

## Bringing it up faster

Measure first: time each step on a warm and a cold run, then pick. Candidates:

- **Parallel image builds** — api and jobs build one after the other today; build both, then load. Likely the biggest win when both change.
- **Skip unchanged images** — tag images with a hash of their inputs; skip the build and load when the tag is already in kind.
- **web-dev for web changes** — no api image rebuild; trunk serves the branch's web against the cluster's api.
- **Skip the web bundle in the api image** when reviewing via web-dev (a build arg).
- **Pull CI images** — CI's kind job already builds images; push them to ghcr by sha and pull instead of building. Biggest win, but needs CI changes and public/private packages decided.
- **Reset the DB instead of `kind-up`** — drop and recreate the app database; migrations run on api start. Seconds instead of minutes.

## Alternatives considered

- **Skill only** — no command; the skill strings together existing xtask steps. Less code, but slower and less repeatable; every review re-derives what to rebuild.
- **Command only** — no presentation rules; reviews stay inconsistent.
- **Fresh cluster per review** — clean state, but several minutes each time. Kept as `--fresh`.
- **Use the e2e accounts** — already exist, but e2e runs reset and reuse them; reviews would collide.

## Open questions

1. Which speedups to build in the first PR — recommend parallel builds + skip-unchanged + web-dev routing; ghcr pull later.
2. A PR with a new migration on a reused cluster: reset the DB (lose review data) or leave it (migrations only go forward)? Recommend: reset when the PR adds a migration; otherwise keep.
3. Should the command switch the cluster back to main after the review, or leave it on the PR? Recommend: leave it; the next review moves it.
4. GIF vs screenshots for UI: recommend screenshots per check, a GIF only for flows (drag, live updates).

## Rollback

- The command and the skill are additive; delete `crates/xtask` review code and `.claude/skills/review/`.
- Review accounts and the `review` course live only in the local kind DB; `kind-up` clears them.

## Steps

1. `.gitignore`: add `.claude/worktrees/` and `.claude/settings.local.json` so `.claude/skills/` can be checked in.
2. `cargo xtask review`: PR lookup, worktree, rebuild decision (pure function from paths, tested), account and course setup, Where block.
3. Speedups chosen in open question 1, each in its own commit, with before/after timings in the PR.
4. `.claude/skills/review/SKILL.md`: the presentation sections, per-kind notes (UI/CLI/code-only), follow-through rules.
5. Dry run: use it on the next real review and adjust.
