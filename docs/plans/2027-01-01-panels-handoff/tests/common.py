"""Shared by the tests. Needs python3, pyyaml and jsonschema, and git for test_connectors.py."""

import datetime as dt
import json
import sys
from pathlib import Path

HERE = Path(__file__).parent
PROTOTYPE = HERE.parent / "prototype"
sys.path.insert(0, str(PROTOTYPE))
sys.dont_write_bytecode = True
import check  # noqa: E402

# Every assignment the two capstone courses and the example lab course have, as id: due.
ASSIGNMENTS = json.loads((HERE / "assignments.json").read_text())


def course(name, folder=PROTOTYPE):
    return check.checked(folder / name)


def on(name, due):
    return {"id": name, "due": dt.date.fromisoformat(due)}


def drawn(made, page):
    """What a page shows, as lines of text: with data and without, to staff and to students."""
    out = {}
    for made.state in ("filled", "empty"):
        for viewer in ("staff", "students"):
            out[f"{made.state}, {viewer}"] = made.draw(page, viewer)
    made.state = "filled"
    return out
