"""Rubrics and sample submissions. Needs python3 and pyyaml.

    python3 tests/test_grading.py
"""

import copy
import sys
import unittest
from pathlib import Path

import yaml

HERE = Path(__file__).parent
GRADING = HERE.parent / "prototype/grading"
sys.path.insert(0, str(GRADING))
sys.dont_write_bytecode = True
import rubric  # noqa: E402
import samples  # noqa: E402

CASES = yaml.safe_load((HERE / "rubric-cases.yaml").read_text())
GOOD = yaml.safe_load((GRADING / "m1/rubric.yml").read_text())


def at(entry, path):
    for name in path.split(".") if path else []:
        entry = next(child for child in entry["items"] if child["id"] == name)
    return entry


class Rubrics(unittest.TestCase):
    def test_which_level_a_score_belongs_to(self):
        for case in CASES["levels"]:
            for score, text in case["scores"].items():
                with self.subTest(case["name"], score=score):
                    self.assertEqual(None if text == "-" else text, rubric.describe(case["item"], score))

    def test_only_scores_it_can_earn(self):
        for score in (-1, 10.5):
            with self.assertRaisesRegex(ValueError, "from 0 to 10"):
                rubric.describe({"points": 8, "extra_credit": 2}, score)

    def test_shortcuts(self):
        for case in CASES["shortcuts"]:
            self.assertEqual(case["scores"], rubric.shortcuts(case["item"]))

    def test_mistakes(self):
        for case in CASES["changes"]:
            with self.subTest(case["name"]):
                changed = copy.deepcopy(GOOD)
                entry = at(changed, case.get("at", ""))
                for field, value in case["set"].items():
                    entry[field] = value
                    if value is None and not case.get("keep_null"):
                        del entry[field]
                made = rubric.Rubric(changed, GRADING / "m1")
                for kind, found in (("error", made.errors), ("warning", made.warnings)):
                    self.assertEqual(1 if kind in case else 0, len(found), found)
                    if kind in case:
                        self.assertIn(case[kind], found[0])

    def test_students_never_get_guidance_or_saved_comments(self):
        for name in ("m1/rubric.yml", "sorting/assignment.yml"):
            sent = str(rubric.read(GRADING / name).for_students())
            for field in ("guidance", "comments", "'show'", "Follow **one**", "after its contents"):
                self.assertNotIn(field, sent)
            self.assertIn("levels", sent)

    def test_files_an_item_opens(self):
        made = rubric.read(GRADING / "sorting/assignment.yml")
        show = lambda path: made.items[path]["show"]
        files = ["analysis.md", "sorts.py", "notes/extra.py"]
        self.assertEqual(["sorts.py"], show("code.structure.functions"), "from its group's group")
        self.assertEqual([("analysis.md", "analysis.md", None), ("sorts.py::sort_by", "sorts.py", "sort_by")], rubric.opens(show("compare"), files))
        self.assertEqual([("analysis.md", None, None)], rubric.opens(show("analysis.memory"), ["sorts.py"]), "not submitted")
        self.assertIsNone(rubric.Rubric(GOOD).items["integrity"]["show"], "so graders see every file")
        self.assertEqual([], rubric.never_shown(made, [files]))
        made.items["compare"]["show"] = ["sort.py"]
        self.assertEqual(["compare: no sample has sort.py"], rubric.never_shown(made, [files]))


def results(suite, path):
    return yaml.safe_load((HERE / "results" / suite / samples.file_of(path)).read_text())


class Samples(unittest.TestCase):
    def test_each(self):
        for case in yaml.safe_load((HERE / "samples-cases.yaml").read_text()):
            with self.subTest(case["sample"]):
                found = list(samples.wrong(case["sample"])) or samples.judge(case["sample"], results(case["suite"], case["sample"]["path"]))
                for said, want in zip(found, case["says"]):
                    self.assertIn(want, said)
                self.assertEqual(len(case["says"]), len(found), found)

    def check(self, suite, listed):
        return samples.check(listed, {s["path"]: results(suite, s["path"]) for s in listed or [{"path": "./solution/"}]})

    def test_the_whole_example(self):
        listed = yaml.safe_load((GRADING / "sorting/assignment.yml").read_text())["validation"]
        self.assertEqual(([], []), self.check("sorting", listed))

    def test_without_any_samples_the_solution_has_to_pass(self):
        errors, warnings = self.check("sorting", None)
        self.assertEqual(([], 1), (errors, len(warnings)))
        self.assertIn("add `score: 100/100`", warnings[0])

    def test_a_test_nobody_passes(self):
        _, warnings = self.check("subspaces", [{"path": "./samples/wrong-det-sign/", "expect": "fail", "except": ["subspaces", "cramer.singular"], "score": "27/32"}])
        self.assertEqual(["no sample passes det, cramer"], warnings)

    def test_a_new_test_has_to_be_listed(self):
        found = results("subspaces", "./samples/rref-changes-input/")
        found["tests"].append({**copy.deepcopy(found["tests"][0]), "id": "det-fractions", "items": [{**found["tests"][0]["items"][0], "id": "det-fractions"}]})
        sample = {"path": "x", "expect": {"det": "pass", "cramer": "pass", "subspaces": "fail"}}
        self.assertEqual(["det-fractions isn't listed"], samples.judge(sample, found))

    def test_a_skipped_test_is_neither(self):
        found = results("sorting", "./solution/")
        found["tests"][0]["status"] = "skip"
        for expect in ("pass", "fail"):
            self.assertIn(f"sort: expected {expect}, got skip", samples.judge({"path": "x", "expect": expect}, found))


if __name__ == "__main__":
    unittest.main()
