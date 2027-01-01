"""Plain facts worth asking a team about. Counts only, no judgment."""

import json
import os
from pathlib import Path

base = Path(os.environ.get("CONNECTOR_DIR", "/pedagog/connector"))
given = json.loads((base / "input.json").read_text())
real = [c for c in given["commits"] if not c["mark"]]
out = []
for member in given["members"]:
    every = [c for c in given["commits"] if member["id"] in c["members"]]
    mine = [c for c in real if member["id"] in c["members"]]
    days = {c["date"] for c in mine}
    if not every:
        out.append(f"{member['name']} has no commits.")
    elif not mine:
        out.append(f"{member['name']} has only marked commits, such as generated files.")
    elif len(mine) > 2 and len(days) == 1:
        out.append(f"All {len(mine)} of {member['name']}'s commits are from one day.")
loose = sum(not c["members"] for c in real)
if loose:
    out.append(f"{loose} commit{'s' if loose > 1 else ''} can't be matched to anyone.")
(base / "output.json").write_text(json.dumps({"questions": out}))
