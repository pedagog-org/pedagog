"""Checks a rubric, says which level describes a score, and which files an item opens.

    python3 rubric.py m1/rubric.yml                         # the tree, its totals, errors and warnings
    python3 rubric.py m1/rubric.yml build.structure 6.5     # the level that score belongs to
    python3 rubric.py sorting/assignment.yml                # the rubric inside an assignment
"""

import fnmatch
import re
import sys
from pathlib import Path

import yaml

ROOT, GROUP = {"points", "guidance", "items", "show"}, {"id", "name", "points", "guidance", "items", "show"}
ITEM = {"id", "name", "points", "extra_credit", "levels", "guidance", "comments", "show"}
DEPTH = 8       # the same as parts in results.yaml
LEVEL = re.compile(r"(\d+(?:\.\d+)?)(\+-|\+|-)?")
number = lambda v: f"{v:g}"


def levels(item):
    """[(score, symbol, description)], lowest first. `5` is only 5. `5+` also covers the scores above it, `5-`
    those under it, and `5+-` both, up to the next level."""
    found = []
    for key, text in (item.get("levels") or {}).items():
        fits = LEVEL.fullmatch(str(key).strip())
        if not fits:
            raise ValueError(f"can't read the level `{key}`; write 5, 5+, 5- or 5+-")
        found.append((float(fits[1]), fits[2] or "", text))
    return sorted(found, key=lambda level: level[0])


def most(item):
    return item.get("points", 0) + item.get("extra_credit", 0)


def shortcuts(item):
    """The scores a grader gets without typing. Without levels: full or none."""
    return [score for score, _, _ in levels(item)][::-1] or [item.get("points") or item["extra_credit"], 0]


def describe(item, score):
    """The level a score belongs to, or None. Any score from 0 to the most it can earn is allowed."""
    if not 0 <= score <= most(item):
        raise ValueError(f"enter a score from 0 to {number(most(item))}")
    found = levels(item)
    for i, (at, symbol, text) in enumerate(found):
        under = found[i - 1][0] if i else -1
        over = found[i + 1][0] if i + 1 < len(found) else most(item) + 1
        if score == at or "+" in symbol and at < score < over or "-" in symbol and under < score < at:
            return text


class Rubric:
    def __init__(self, rubric, folder=None):
        self.rubric, self.folder, self.errors, self.warnings, self.items, self.rows = rubric, folder, [], [], {}, []
        self.points, self.extra = self.group(rubric, "", 0, None)
        if "points" not in rubric and self.points == self.points:
            self.warnings.append(f"rubric: nothing checks its total. It adds up to {number(self.points)}; to keep it that way, add `points: {number(self.points)}`")

    def group(self, entry, path, depth, show):
        where, add = path or "rubric", self.errors.append
        if extra := set(entry) - (GROUP if path else ROOT):
            hint = "; levels, extra credit and comments go on its items" if extra & ITEM else ""
            add(f"{where}: a group can't have {', '.join(sorted(extra))}{hint}")
        if depth > DEPTH:
            add(f"{where}: groups can be at most {DEPTH} deep")
            return 0, 0
        self.text(entry, where)
        row = [depth, entry.get("name", "Rubric"), 0, 0]
        self.rows.append(row)
        ids, points, extra = [], 0, 0
        for child in entry["items"] or []:
            if missing := [field for field in ("id", "name") if not child.get(field)]:
                add(f"{where}: an entry needs {' and '.join(missing)}")
                continue
            if "." in str(child["id"]):
                add(f"{where}: the id {child['id']} can't have a dot, because dots make paths like build.structure")
            ids.append(child["id"])
            inside, files = f"{path}.{child['id']}".lstrip("."), child.get("show", show)
            p, x = self.group(child, inside, depth + 1, files) if "items" in child else self.item(child, inside, depth + 1, files)
            points, extra = points + p, extra + x       # nan when something inside isn't out of anything
        for name in dict.fromkeys(i for i in ids if ids.count(i) > 1):
            add(f"{where}: two entries have the id {name}")
        if not ids:
            add(f"{where}: has no items")
        if "points" in entry and points == points and entry["points"] != points:
            add(f"{where}: says {number(entry['points'])} points, but its items add up to {number(points)}")
        row[2:] = points, extra
        return points, extra

    def item(self, entry, path, depth, show):
        points, extra, top, add = entry.get("points", 0), entry.get("extra_credit", 0), most(entry), self.errors.append
        self.items[path] = {**entry, "show": show}
        self.rows.append([depth, entry["name"], points, extra])
        if unknown := set(entry) - ITEM:
            add(f"{path}: an item can't have {', '.join(sorted(unknown))}; it can have {', '.join(sorted(ITEM))}")
        self.text(entry, path)
        if top <= 0 or points < 0 or extra < 0:
            add(f"{path}: needs what it's out of: `points`, `extra_credit`, or both")
            return float("nan"), extra
        if "levels" in entry and not entry["levels"]:
            self.warnings.append(f"{path}: `levels` is empty, so graders get full, none, or a score they type")
        try:
            found = levels(entry)
        except ValueError as problem:
            add(f"{path}: {problem}")
            return points, extra
        gaps = []
        for score in dict.fromkeys(s for s, _, _ in found if [f[0] for f in found].count(s) > 1):
            add(f"{path}: two levels are at {number(score)}")
            return points, extra
        if found and found[-1][0] > top:
            add(f"{path}: the level {number(found[-1][0])} is over the most it can earn, {number(top)}")
        if found and found[0][0] > 0 and "-" not in found[0][1]:
            gaps.append(f"0 up to {number(found[0][0])}")
        for (low, above, _), (high, under, _) in zip(found, found[1:]):
            if low < high and "+" in above and "-" in under:
                add(f"{path}: `{number(low)}{above}` and `{number(high)}{under}` both cover the scores between them")
            elif any(symbol for _, symbol, _ in found) and "+" not in above and "-" not in under:
                gaps.append(f"between {number(low)} and {number(high)}")
        if found and found[-1][0] < top and "+" not in found[-1][1]:
            gaps.append(f"above {number(found[-1][0])}, up to {number(top)}")
        if gaps:
            self.warnings.append(f"{path}: no level describes the scores {'; '.join(gaps)}")
        return points, extra

    def text(self, entry, path):
        """Guidance can be a file."""
        text = entry.get("guidance")
        if text is not None and not str(text).strip():
            self.errors.append(f"{path}: `guidance` is empty")
        if self.folder and isinstance(text, str) and text.startswith("./") and not (self.folder / text).is_file():
            self.errors.append(f"{path}: {text} doesn't exist")

    def for_students(self):
        """Only these fields leave the server. Guidance and comments nobody has sent yet never do."""
        keep = lambda entry: {**{f: entry[f] for f in ("id", "name", "points", "extra_credit", "levels") if f in entry},
                              **({"items": [keep(child) for child in entry["items"]]} if "items" in entry else {})}
        return keep(self.rubric)


def opens(show, files):
    """What an item shows from a submission: [(what was asked for, file or None, function or None)]."""
    out = []
    for wanted in show or []:
        pattern, _, function = wanted.partition("::")
        out += [(wanted, file, function or None) for file in sorted(files) if fnmatch.fnmatch(file, pattern)] or [(wanted, None, None)]
    return out


def never_shown(rubric, submissions):
    """Files an item should open that no sample submission has, which is usually a typo."""
    return [f"{path}: no sample has {wanted}" for path, item in rubric.items.items() for wanted in item["show"] or []
            if not any(file for files in submissions for _, file, _ in opens([wanted], files))]


def read(path):
    path = Path(path)
    found = yaml.safe_load(path.read_text())
    if "scoring" in found:
        found = found["scoring"]["manual"]
        if isinstance(found, str):
            return read(path.parent / found)
    return Rubric(found, path.parent)


if __name__ == "__main__":
    rubric = read(sys.argv[1])
    if len(sys.argv) > 3:
        sys.exit(print(describe(rubric.items[sys.argv[2]], float(sys.argv[3])) or "No level describes this. Ask for a comment."))
    for depth, name, points, extra in rubric.rows:
        print(f"{'  ' * depth}{name:{46 - 2 * depth}}{'out of ' + number(points) if points else '':>10}{'  +' + number(extra) + ' extra' if extra else ''}")
    for kind, found in (("error", rubric.errors), ("warning", rubric.warnings)):
        for message in found:
            print(f"{kind}: {message}")
    sys.exit(1 if rubric.errors else 0)
