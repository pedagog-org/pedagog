"""Checks an assignment's tests against its sample submissions, as an upload would.

    python3 samples.py sorting ../../tests/results/sorting     # from results saved earlier
    python3 samples.py sorting                                 # runs the tests. Needs pytest and pedagog-pytest

Results are Pedagog's results.yaml, format 3.
"""

import os
import subprocess
import sys
import tempfile
from pathlib import Path

import yaml

FIELDS = {"path", "expect", "except", "score", "unlisted"}
FLIP = {"pass": "fail", "fail": "pass"}
number = lambda v: f"{v:g}"
inside = lambda path, parent: path == parent or path.startswith(parent + ".")


def outcomes(results):
    """{path: pass | fail | skip} for every test and every rubric part inside it, such as cramer.two.shape.

    Something passes when its own checks and everything inside it pass, and fails when anything doesn't. Extra
    credit nobody tried isn't a failure, which is how the helper already decides a test's status."""
    out = {}

    def part(path, item):
        own = all(step.get("result", "pass") == "pass" for step in item.get("steps") or [])
        below = [part(f"{path}.{p['id']}", p) for p in item.get("parts") or []]
        full = item.get("extra-credit", "none") != "none" or bool(item.get("steps") or below) and item["score"] >= item["max"] - 1e-9
        out[path] = "pass" if own and full and all(below) else "fail"
        return out[path] == "pass"

    for test in results["tests"]:
        name, items = test.get("id") or test["node"], test.get("items") or []
        if test["status"] == "skip":
            out[name] = "skip"
        elif len(items) == 1 and items[0]["id"] == name:    # one item named after its test is the test
            part(name, items[0])
        else:
            out[name] = "pass" if all([part(f"{name}.{i['id']}", i) for i in items]) and test["status"] == "pass" else "fail"
    return out


def matches(pattern, path):
    """`*` is any one name, so subspaces.bases.*.null is that part of every matrix."""
    a, b = pattern.split("."), path.split(".")
    return len(a) == len(b) and all(x in ("*", y) for x, y in zip(a, b))


def wrong(sample):
    """Mistakes in how a sample is written."""
    expect, where = sample.get("expect", "pass"), sample.get("path", "a sample")
    if "path" not in sample:
        yield "a sample needs a path"
    if extra := set(sample) - FIELDS:
        yield f"{where}: has no field {', '.join(sorted(extra))}; it can have {', '.join(sorted(FIELDS))}"
    if isinstance(expect, dict):
        for name, want in expect.items():
            if want not in FLIP:
                yield f"{where}: {name} can be pass or fail, not {want}"
        if "except" in sample:
            yield f"{where}: `except` goes with `expect: pass` or `expect: fail`, not with a list of results"
    elif expect not in (*FLIP, "cannot_run"):
        yield f"{where}: expect can be pass, fail, cannot_run or a list of results, not {expect}"
    if "unlisted" in sample and (not isinstance(expect, dict) or sample["unlisted"] not in ("error", "ignore")):
        yield f"{where}: `unlisted` can be error or ignore, and goes with a list of results"
    if expect == "cannot_run" and {"score", "except"} & set(sample):
        yield f"{where}: a sample that can't run has no score and no exceptions"


def judge(sample, results):
    """What a sample did that it shouldn't have."""
    expect, problems = sample.get("expect", "pass"), []
    ran = results["run"]["status"] == "complete"
    if expect == "cannot_run":
        return ["the tests ran"] if ran else []
    if not ran:
        return ["the tests couldn't run"]
    found = outcomes(results)
    tests = [t.get("id") or t["node"] for t in results["tests"]]

    def hits(pattern):
        hit = [path for path in found if matches(pattern, path)]
        if not hit:
            problems.append(f"no test or part is called {pattern}")
        return hit

    def want(path, result):
        if found[path] != result:
            problems.append(f"{path}: expected {result}, got {found[path]}")

    if isinstance(expect, dict):
        for pattern, result in expect.items():
            for path in hits(pattern):
                want(path, result)
        if sample.get("unlisted", "error") == "error":
            ends = [p for p in found if not any(q.startswith(p + ".") for q in found)]
            listed = lambda p: any(matches(pattern, ".".join(p.split(".")[:len(pattern.split("."))])) for pattern in expect)
            for test in tests:
                mine = [p for p in ends if inside(p, test)]
                if left := [p for p in mine if not listed(p)]:
                    problems.append(f"{test} isn't listed" if left == mine else f"not listed: {', '.join(left)}")
    else:
        excepted = [path for pattern in sample.get("except", []) for path in hits(pattern)]
        for path in excepted:
            want(path, FLIP[expect])
        # Everything has to pass, down to each part. But a failure only needs one thing wrong in a test.
        rest = [path for path in (found if expect == "pass" else tests) if not any(inside(path, e) for e in excepted)]
        if expect == "pass":    # what an exception is inside of fails with it
            rest = [path for path in rest if not any(inside(e, path) for e in excepted)]
        odd = [path for path in rest if found[path] != expect]
        for path in odd:        # only the deepest, because what it's inside of fails with it
            if not any(other != path and inside(other, path) for other in odd):
                want(path, expect)
    if "score" in sample:
        got = f"{number(results['summary']['score'])}/{number(results['summary']['total'])}"
        if got != str(sample["score"]):
            problems.append(f"expected {sample['score']}, got {got}")
    return problems


def look(samples, results):
    """Things that aren't wrong, but are worth a look."""
    ran = [(s, results[s["path"]]) for s in samples if results[s["path"]]["run"]["status"] == "complete"]
    tests = list(dict.fromkeys(t.get("id") or t["node"] for _, r in ran for t in r["tests"]))
    if never := [t for t in tests if not any(outcomes(r).get(t) == "pass" for _, r in ran)]:
        yield f"no sample passes {', '.join(never)}"
    if ran and not any("score" in s for s in samples):
        sample, result = ran[0]
        got = f"{number(result['summary']['score'])}/{number(result['summary']['total'])}"
        yield f"no sample checks the points. {sample['path']} scored {got}; to keep it that way, add `score: {got}`"


def check(samples, results):
    """(errors, warnings) for an assignment. `results` has each sample's results, by its path."""
    samples = samples or [{"path": "./solution/"}]
    if errors := [problem for sample in samples for problem in wrong(sample)]:
        return errors, []
    return [f"{s['path']}: {p}" for s in samples for p in judge(s, results[s["path"]])], list(look(samples, results))


def file_of(path):
    return path.strip("./").replace("/", "-") + ".yaml"


def run(folder, path):
    with tempfile.TemporaryDirectory() as temp:
        out = Path(temp) / "results.yaml"
        subprocess.run([sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider", "tests", f"--pedagog-results={out}"], cwd=folder, capture_output=True, env={**os.environ, "PYTHONPATH": path, "PYTHONDONTWRITEBYTECODE": "1"})
        return yaml.safe_load(out.read_text())


if __name__ == "__main__":
    folder, saved = Path(sys.argv[1]), Path(sys.argv[2]) if len(sys.argv) > 2 else None
    samples = yaml.safe_load((folder / "assignment.yml").read_text()).get("validation") or [{"path": "./solution/"}]
    results = {s["path"]: yaml.safe_load((saved / file_of(s["path"])).read_text()) if saved else run(folder, s["path"]) for s in samples}
    errors, warnings = check(samples, results)
    for sample in samples:
        print(f"{'FAIL' if any(e.startswith(sample['path'] + ':') for e in errors) else 'ok  '}  {sample['path']:34}{sample.get('score', '')}")
    for kind, found in (("error", errors), ("warning", warnings)):
        for message in found:
            print(f"{kind}: {message}")
    sys.exit(1 if errors else 0)
