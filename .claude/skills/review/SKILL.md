---
name: review
description: Present a pull request or change to the user for review in pedagog: set kind up on its build with `cargo xtask review`, present the eight review sections with evidence, then follow the verdict through. Use whenever a PR, fix or feature is ready for the user to look at, try or approve.
---

# Review

## Set up

- Run `cargo xtask review <PR>` from the main checkout (add `--assignment <path>` when the check needs one; `--fresh` only if the cluster is broken or gone).
  - `--assignment examples/<name>` uploads the example the PR pins: review fetches `examples/` into the PR's worktree.
  - pedagog-org/examples is public, so a pushed branch is published. A port from the course archive is never pushed (no branch, no draft PR) until Claude has checked the whole port for student data and current-course material, listed what it checked, and the user has looked over the diff and said to push.
  - It leaves kind on the PR's build; it stays there until the next review.
  - Its last lines are the Where block: paste it into section 3.
- If the Where block says to start something, start it in the background before presenting:
  - `cargo xtask kind-api`, when :18082 or :18025 isn't reachable.
  - the `trunk serve` line, when the PR's web UI isn't the deployed one.
- Try every acceptance check yourself first; present only what you've seen work.

## Present: these eight sections, in this order

1. **The issue**: what problem the PR solves, 1–2 lines, in GLOSSARY.md terms. Link the ticket or plan.
2. **What changed**: 2–3 lines. User-visible behaviour first; code only if it matters to the review.
3. **Where**: the Where block. URL or command, account, course and assignment, and whether each is set up already. Copy-pasteable.
4. **Instructions**: numbered steps to reach the thing under review.
5. **Acceptance criteria**: numbered checks, each with its expected result ("Open X → you see Y"). Edge cases are checks of their own.
6. **Evidence**: per check, captured on the same steps (see below).
7. **Known gaps**: what's knowingly not done or deferred, with its ticket. "None" if none.
8. **How to answer**: "Reply by check number: ok / not ok + a note. A check you don't mention counts as unreviewed, not approved."

## Evidence, by kind of change

- **UI**: a screenshot per check, from Claude in Chrome, on the Where URL.
  - A GIF only for flows: drag and drop, live updates, anything a still can't show.
- **CLI**: the command and its output, verbatim.
- **Code only**: the test that covers each check (path and name), and that it passed.
- A PR can be several kinds: give each check the evidence its kind calls for.

## Follow through

- **All ok** → merge per the standing rules:
  - Stacked PRs: `gh pr edit <child> --base main` first, then `gh pr merge <base> --merge --delete-branch`.
  - recipes or python-pytest PRs that pedagog's submodule pointers reference: merge with a merge commit, never squash.
- **A check is not ok** → fix it on the PR branch, re-run `cargo xtask review <PR>`, and present again with only the failed checks (same sections, those checks only).
- **A note with no ok / not ok** → a question, not a verdict: answer it; don't count the check either way.
- **A check not mentioned** → unreviewed: don't merge until it's ok.

## Words

- Use GLOSSARY.md's terms: build, current build, submission, counting submission, sign-in (never "session" for signing in), session, attempt.
