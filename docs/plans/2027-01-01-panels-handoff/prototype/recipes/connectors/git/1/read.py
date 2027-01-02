"""Commits from one or more git remotes, and what they changed. See recipe.yaml."""

import json
import os
import re
import subprocess
import sys
from hashlib import sha256
from pathlib import Path

FORMAT = "%x1e%H%x1f%an%x1f%ae%x1f%cI%x1f%s%x1f%(trailers:key=Co-authored-by,valueonly,separator=%x1d)%x1f"
SCHEMES = os.environ.get("CONNECTOR_SCHEMES", "https ssh").split()


def git(*args, folder=None):
    allow = [part for scheme in SCHEMES for part in ("-c", f"protocol.{scheme}.allow=always")]
    env = {**os.environ, "GIT_TERMINAL_PROMPT": "0", "GIT_CONFIG_NOSYSTEM": "1"}
    command = ["git", "-c", "protocol.allow=never", *allow, *(["-C", str(folder)] if folder else []), *args]
    done = subprocess.run(command, capture_output=True, text=True, errors="replace", env=env)
    if done.returncode:
        sys.exit(f"git {args[0]} failed: {done.stderr.strip().splitlines()[-1] if done.stderr.strip() else 'no reason given'}")
    return done.stdout


def copy(remote, cache):
    """Our own copy, kept between runs, so only what's new is downloaded."""
    folder = cache / sha256(remote.encode()).hexdigest()[:20]
    if folder.exists():
        git("remote", "update", "--prune", folder=folder)
    else:
        git("clone", "--mirror", "--", remote, str(folder))
    return folder


def like(text, pattern):
    """`*` is the only special character, and matches anything. A leading `**/` can match nothing."""
    made = lambda p: "".join(".*" if part.startswith("*") else re.escape(part) for part in re.split(r"(\*+)", p))
    return any(re.fullmatch(made(p), text) for p in (pattern, pattern.removeprefix("**/")))


def decide(commit, paths, rules):
    for rule in rules:
        where = rule["where"]
        fits = [like(commit["author"], where["author"])] if "author" in where else []
        if "paths" in where:
            fits.append(bool(paths) and all(any(like(p, g) for g in where["paths"]) for p in paths))
        if "lines_over" in where:
            fits.append(commit["lines"] > where["lines_over"])
        if fits and all(fits):
            return rule["then"]
    return ""


def commits(given, folders):
    owners = {email.lower(): member for member, emails in given.get("emails", {}).items() for email in emails}
    found = {}
    for remote in given["remotes"]:
        folder = folders[remote["remote"]]
        which = ["--branches"] if given.get("branches", "all") == "all" else ["HEAD"]
        since = [f"--since={given['since']}T23:59:59"] if given.get("since") else []
        for record in git("log", *which, "--no-merges", "--no-renames", "--numstat", *since, f"--format={FORMAT}", folder=folder).split("\x1e")[1:]:
            hash_, name, email, date, subject, others, changes = record.split("\x1f", 6)
            if hash_ in found:
                continue
            counts = [line.split("\t", 2) for line in changes.strip().splitlines()]
            # By email, because names like "user" can belong to anyone.
            by = [email, *re.findall(r"<(.*?)>", others)]
            commit = {
                "hash": hash_, "repo": remote.get("label", ""), "date": date[:10], "subject": subject, "author": f"{name} <{email}>",
                "members": list(dict.fromkeys(owners[e.lower()] for e in by if e.lower() in owners)),
                "files": len(counts), "lines": sum(int(n) for c in counts for n in c[:2] if n.isdigit()),
            }
            then = decide(commit, [c[2] for c in counts], given.get("rules", []))
            if then != "skip":
                found[hash_] = {**commit, "mark": then.removeprefix("mark ")}
    return sorted(found.values(), key=lambda c: c["date"])


def changes(given, folders, found):
    """Each file a commit changed, as a diff. Long files are cut short."""
    labels = {r.get("label", ""): folders[r["remote"]] for r in given["remotes"]}
    limit, rows = given.get("lines", 400), []
    for commit in found:
        if commit["mark"] and not given.get("marked", False):
            continue
        shown = git("show", "--format=", "--no-renames", "--unified=3", commit["hash"], folder=labels[commit["repo"]])
        for part in shown.split("diff --git ")[1:]:
            lines = part.splitlines()
            body = next((n for n, line in enumerate(lines) if line.startswith("@@")), None)
            name = next((line[6:] for line in lines if line.startswith(("+++ b/", "--- a/"))), lines[0].split(" b/")[-1])
            patch = lines[body:] if body is not None else []
            rows.append({"hash": commit["hash"], "path": name, "patch": "\n".join(patch[:limit]), "cut": len(patch) > limit})
    return rows


if __name__ == "__main__":
    base = Path(os.environ.get("CONNECTOR_DIR", "/pedagog/connector"))
    asked = json.loads((base / "input.json").read_text())
    copies = {r["remote"]: copy(r["remote"], base / "cache") for r in asked["remotes"]}
    out = {"commits": commits(asked, copies)}
    if "changes" in asked["get"]:
        out["changes"] = changes(asked, copies, out["commits"])
    (base / "output.json").write_text(json.dumps({name: out[name] for name in asked["get"]}))
