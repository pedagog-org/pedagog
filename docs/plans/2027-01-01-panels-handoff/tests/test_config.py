"""The config language: good configs draw what they should, and bad ones say why.

    python3 tests/test_config.py            run
    python3 tests/test_config.py --write    write tests/expected again, after a change you meant
"""

import json
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

import yaml

from common import ASSIGNMENTS, HERE, PROTOTYPE, check, course, drawn, on


def everything(name):
    made = course(name)
    assert not made.errors, made.errors
    out = {}
    for page_id, due in ASSIGNMENTS[name].items():
        page = on(page_id, due)
        env = made.env(page)
        shown = {k: check.words(v) if not isinstance(v, dict) else v for k, v in ((k, env[k]()) for k in made.variables)}
        out[page_id] = {"due": due, "variables": json.loads(json.dumps(shown, default=str)), **drawn(made, page)}
    return out


class Good(unittest.TestCase):
    maxDiff = None

    def test_every_page_draws_as_expected(self):
        for name in ASSIGNMENTS:
            with self.subTest(name):
                want = json.loads((HERE / "expected" / f"{Path(name).stem}.json").read_text())
                got = everything(name)
                self.assertEqual(list(want), list(got))
                for page in want:
                    with self.subTest(f"{name} {page}"):
                        self.assertEqual(want[page], got[page])

    def test_works_on_any_assignment(self):
        """Without being told which one it's on, it's tried around every date in the constants."""
        for name in ASSIGNMENTS:
            made = course(name)
            self.assertEqual([], made.errors)
            self.assertGreater(len(made.pages), 30)

    def test_response_format(self):
        made = course("design1.yml")
        want = json.loads((HERE / "expected" / "response_format.json").read_text())
        self.assertEqual(want, made.given("summary", on("m1", "2027-03-12"), None)["response_format"])

    def test_staff_data_given_to_a_template_stays_hidden(self):
        with tempfile.TemporaryDirectory() as temp:
            folder = copy(temp)
            file = folder / "design1.yml"
            text = file.read_text()
            at = text.index("  other-dates:  ")
            file.write_text(text[:at] + text[at:].replace("read: [staff, students]", "read: [staff]", 1))
            made = course("design1.yml", folder)
            self.assertEqual([], made.errors)
            page = on("check-in-2027-02-05", "2027-02-05")
            self.assertIn("Peer evaluation", "\n".join(made.draw(page, "staff")))
            self.assertNotIn("Peer evaluation", "\n".join(made.draw(page, "students")))

    def test_a_template_left_out_fetches_nothing(self):
        with tempfile.TemporaryDirectory() as temp:
            folder = copy(temp)
            file = folder / "design1.yml"
            text = file.read_text().replace("    - [contributions]\n", "")
            at = text.index("  contributions:\n    use:")
            file.write_text(text[:at] + text[text.index("  # Not in the layout"):])
            made = course("design1.yml", folder)
            self.assertEqual(([], []), (made.errors, made.runs))


class Broken(unittest.TestCase):
    def test_each_is_refused_and_says_why(self):
        for case in yaml.safe_load((HERE / "broken.yaml").read_text()):
            with self.subTest(case["name"]), tempfile.TemporaryDirectory() as temp:
                folder = copy(temp)
                for change in case["change"]:
                    file = folder / change["file"]
                    text = file.read_text()
                    self.assertIn(change["old"], text, "the good config changed, so this case needs updating")
                    file.write_text(text.replace(change["old"], change["new"], 1))
                errors = course("design1.yml", folder).errors
                self.assertTrue(any(case["error"] in error for error in errors), f"wanted {case['error']!r}, got {errors[:3]}")


def copy(temp):
    return Path(shutil.copytree(PROTOTYPE, Path(temp) / "config"))


if __name__ == "__main__":
    if "--write" in sys.argv:
        for name in ASSIGNMENTS:
            (HERE / "expected" / f"{Path(name).stem}.json").write_text(json.dumps(everything(name), indent=1, ensure_ascii=False) + "\n")
        made = course("design1.yml")
        (HERE / "expected" / "response_format.json").write_text(json.dumps(made.given("summary", on("m1", "2027-03-12"), None)["response_format"], indent=1) + "\n")
        sys.exit()
    unittest.main()
