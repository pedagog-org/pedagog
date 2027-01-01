# Panels, manual grading and validation samples for Pedagog: start here

This folder hands three finished designs to Claude Code, to build into
[pedagog](https://github.com/pedagog-org/pedagog). Nothing in it has been built into Pedagog yet.

| Plan | What it adds | Size |
| --- | --- | --- |
| [`2027-01-01-validation-samples.md`](../2027-01-01-validation-samples.md) | Sample submissions that check an assignment's tests before students see them | Small. Needs nothing else |
| [`2027-01-01-manual-grading.md`](../2027-01-01-manual-grading.md) | A rubric that staff score, and the page they do it on | Medium |
| [`2027-01-01-panels.md`](../2027-01-01-panels.md) | What a course shows around a submission: meetings, checklists, git, summaries | Large |

That's also a good order. Each can ship without the others.

## What to paste into Claude Code

Done in #303: the plans are in `docs/plans/`, this file is their folder's `README.md`, and each plan's
"What exists today" was corrected against main (see map #286). The prompt is kept as it was handed over.

Unzip this folder next to your `pedagog` checkout, open Claude Code in `pedagog`, and paste:

```text
Read ../pedagog-panels-handoff/START-HERE.md, then the three plans in its docs/plans, and
prototype/REFERENCE.md. Look at the pictures in screens/, and run the tests.

Then copy the plans to docs/plans/ on a new branch. Check each one's "What exists today" section
against the code as it is now, and tell me what's out of date or wrong.

Don't implement anything yet. Go through "Questions to answer first" with me, one plan at a time,
starting with validation samples. After that, propose step 1 of that plan on its own.
```

## What's in here, in reading order

| | |
| --- | --- |
| [`docs/plans/`](../) | **The plans.** What each is for, the rules it follows, open questions, risks, and the steps |
| `prototype/REFERENCE.md` | **The panels format.** Every term, type and field. The other two formats are in their plans |
| `prototype/shared.yml`, `design1.yml`, `design2.yml` | Two real capstone courses, and the panels they share |
| `prototype/example-labs.yml` | A lab course with nothing in common with them |
| `prototype/grading/sorting/` | A whole assignment in the new layout, with samples and a rubric |
| `prototype/grading/m1/rubric.yml` | The rubric in the pictures. Its points are made up |
| `screens/` | What the pages look like. The plans say how they behave |
| `prototype/check.py`, `prototype/grading/rubric.py`, `samples.py` | Working checkers. They settle how the formats behave |
| `prototype/recipes/connectors/`, `prototype/connectors/` | Working connectors: git, language models, http, and a course's own |
| `tests/` | What an implementation has to do |

## Running it

Needs Python 3.11 or newer, `pyyaml`, `jsonschema` and git. No network.

```sh
cd prototype
python3 check.py design1.yml                                     # check a config
python3 check.py design1.yml --id m1 --due 2027-03-12            # see a page, as text
python3 check.py design1.yml --id m1 --due 2027-03-12 --as students
python3 check.py design1.yml --id m1 --due 2027-03-12 --input summary   # what the model is sent

cd grading
python3 rubric.py m1/rubric.yml                                  # a rubric, its totals and warnings
python3 rubric.py m1/rubric.yml build.structure 6.5              # the level a score belongs to
python3 samples.py sorting ../../tests/results/sorting           # an assignment's samples

cd ../..
python3 tests/test_grading.py       # a second
python3 tests/test_config.py        # about a minute
python3 tests/test_connectors.py    # about 20 seconds
```

`check.py` prints one or two warnings on the real courses. Those are expected.

## Using the tests from Rust

They're data first, so they can be reused as they are:

- **`tests/broken.yaml`**: configs that must be refused, each as a change to a good one, and what the
  error has to say.
- **`tests/rubric-cases.yaml`**: which level a score belongs to, and rubrics that must be refused or warned
  about.
- **`tests/samples-cases.yaml`**: samples, and what has to be said about each, on real results from
  pedagog-pytest in `tests/results/`.
- **`tests/expected/*.json`**: for every assignment, each variable's value and the page as text, for
  staff and students, with and without data.
- **`tests/expected/response_format.json`**: the type a language model is asked for.
- **`tests/assignments.json`**: the ids and due dates those use. Only the tests need this. A config never
  has a list like it.

Made-up data is the same everywhere: the team is Ana and Ben, text is "Sample", numbers are 1, dates are
March 1, 2027. "Filled" has one of everything and every check ticked. "Empty" has nothing saved.

## Good to know

- **The Python here is reference material, not product code.** Pedagog is Rust only: the prototype and
  its tests are to be ported, and stay here as the handoff's record. Nothing in the repo runs them.
- **The checkers are prototypes.** Copy what they do, not how they're written.
- **Pedagog's `CLAUDE.md` still applies:** plan first, ask before each step, Rust only, tests with
  everything, and errors that say what's wrong, where, and how to fix it.
- **The `# yaml-language-server` lines** are for editing the prototype. Pedagog decided against them.
- **Not tested anywhere yet:** a real language model, a real git host, or anything inside Pedagog.
- **Dates and checklists** in `design1.yml` and `design2.yml` were condensed from the Spring 2027 handouts.
  Check them with the instructor before a class uses them.
