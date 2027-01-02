"""The connector scripts, run for real: git on two small repositories made here, and the language
model against a stand-in that misbehaves. Then the whole chain, from repositories to the panel.

    python3 tests/test_connectors.py
"""

import json
import os
import subprocess
import sys
import tempfile
import threading
import unittest
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

from common import PROTOTYPE, check, course, on

RECIPES = PROTOTYPE / "recipes/connectors"
MEMBERS = [{"id": n.lower(), "name": n} for n in ("Priya", "Marcus", "Sam")]


def run(script, folder, given, **env):
    """A connector as Pedagog would run it: input.json in, output.json out. Gives its output or its last words."""
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "output.json").unlink(missing_ok=True)
    (folder / "input.json").write_text(json.dumps(given, default=str))
    env = {**os.environ, "CONNECTOR_DIR": str(folder), "CONNECTOR_WAIT": "0", "no_proxy": "127.0.0.1", "NO_PROXY": "127.0.0.1", **env}
    done = subprocess.run([sys.executable, str(script)], env=env, capture_output=True, text=True)
    if done.returncode:
        return None, done.stderr.strip().splitlines()[-1]
    return json.loads((folder / "output.json").read_text()), ""


def repository(folder, commits):
    git = lambda *a, **env: subprocess.run(["git", "-C", str(folder), *a], check=True, capture_output=True, env={**os.environ, **env})
    folder.mkdir()
    git("init", "-q", "-b", "main")
    for day, name, email, message, files in commits:
        for path, text in files.items():
            (folder / path).parent.mkdir(parents=True, exist_ok=True)
            (folder / path).write_text(text)
        git("add", "-A")
        when = f"{day}T12:00:00+00:00"
        git("commit", "-q", "-m", message, GIT_AUTHOR_NAME=name, GIT_AUTHOR_EMAIL=email, GIT_COMMITTER_NAME=name, GIT_COMMITTER_EMAIL=email, GIT_AUTHOR_DATE=when, GIT_COMMITTER_DATE=when)
    return f"file://{folder}"


def repositories(folder):
    firmware = repository(folder / "firmware", [
        ("2027-02-01", "Priya", "p@ufl.edu", "Before this period", {"a.c": "a\n"}),
        ("2027-03-08", "Priya", "P@ufl.edu", "Add CRC\n\nCo-authored-by: Marcus <m@ufl.edu>", {"a.c": "a\nb\n"}),
        ("2027-03-09", "mdiaz", "x@y.z", "Reformat", {"big.c": "x\n" * 3000}),
        ("2027-03-09", "mdiaz", "x@y.z", "Vendor lib", {"lib/vendor/v.c": "v\n" * 50}),
        ("2027-03-09", "renovate[bot]", "bot@x.y", "Bump things", {"deps.txt": "1\n"}),
        ("2027-03-10", "root", "root@pi", "update conf", {"conf": "1\n"})])
    web = repository(folder / "web", [("2027-03-09", "Priya", "p@ufl.edu", "Live view", {"index.html": "<p>\n"})])
    return [{"remote": firmware, "label": "firmware"}, {"remote": web, "label": "dashboard"}]


class Git(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.folder = Path(self.temp.name)
        self.addCleanup(self.temp.cleanup)
        self.given = {
            "get": ["commits", "changes"], "remotes": repositories(self.folder), "since": "2027-03-05", "lines": 400, "marked": False, "branches": "all",
            "emails": {"priya": ["p@ufl.edu"], "marcus": ["x@y.z", "m@ufl.edu"], "sam": []},
            "rules": [{"where": {"author": "*[bot]*"}, "then": "skip"}, {"where": {"paths": ["**/vendor/**", "*.lock"]}, "then": "mark generated"}, {"where": {"lines_over": 2000}, "then": "mark bulk"}]}

    def read(self, **also):
        return run(RECIPES / "git/1/read.py", self.folder / "run", {**self.given, **also}, CONNECTOR_SCHEMES="file")

    def test_who_did_what(self):
        out, why = self.read()
        self.assertEqual("", why)
        by = {c["subject"]: c for c in out["commits"]}
        self.assertEqual({"Add CRC", "Reformat", "Vendor lib", "update conf", "Live view"}, set(by), "older commits and bots are left out")
        self.assertEqual(["priya", "marcus"], by["Add CRC"]["members"], "co-authors count, and case doesn't matter")
        self.assertEqual([], by["update conf"]["members"], "nobody it knows")
        self.assertEqual("root <root@pi>", by["update conf"]["author"], "so someone can tell whose it is")
        self.assertEqual(("bulk", "generated", ""), (by["Reformat"]["mark"], by["Vendor lib"]["mark"], by["Add CRC"]["mark"]))
        self.assertEqual("dashboard", by["Live view"]["repo"])

    def test_changes_leave_out_marked_commits(self):
        out, _ = self.read()
        self.assertEqual({"a.c", "conf", "index.html"}, {c["path"] for c in out["changes"]})
        out, _ = self.read(marked=True, lines=10)
        self.assertTrue(next(c for c in out["changes"] if c["path"] == "big.c")["cut"])

    def test_only_allowed_protocols(self):
        given = {**self.given, "remotes": [{"remote": "ext::sh -c 'touch pwned'", "label": "x"}]}
        out, why = run(RECIPES / "git/1/read.py", self.folder / "other", given)
        self.assertIsNone(out)
        self.assertIn("git clone failed", why)


class Model:
    """A stand-in chat service. It gives the next of `replies`: text, a choice, or (status, body)."""

    def __init__(self, replies):
        self.replies, self.seen = list(replies), []
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                outer.seen.append({"path": self.path, "key": self.headers.get("Authorization"), **body})
                reply = outer.replies.pop(0) if len(outer.replies) > 1 else outer.replies[0]
                reply = reply(body) if callable(reply) else reply
                status, answer = reply if isinstance(reply, tuple) else (200, {"choices": [reply if isinstance(reply, dict) else {"message": {"content": reply}, "finish_reason": "stop"}]})
                self.send_response(status)
                self.end_headers()
                self.wfile.write(json.dumps(answer).encode())

            def log_message(self, *_):
                pass

        self.server = HTTPServer(("127.0.0.1", 0), Handler)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_port}/v1"

    def close(self):
        self.server.shutdown()
        self.server.server_close()


ROW = {"type": "object", "properties": {"focus": {"type": "string"}, "level": {"type": "integer", "minimum": 0, "maximum": 3}}, "required": ["focus", "level"], "additionalProperties": False}
FORMAT = {"type": "object", "properties": {"ana": ROW}, "required": ["ana"], "additionalProperties": False}
GOOD = json.dumps({"ana": {"focus": "Radio", "level": 2}})


class Chat(unittest.TestCase):
    def ask(self, *replies, **also):
        model = Model(replies)
        self.addCleanup(model.close)
        given = {"get": ["reply"], "response_format": FORMAT, "url": model.url, "model": "m", "system": "Be fair.", "settings": {"temperature": 0}, "limit": 200000, "tries": 3,
                 "format_by": "api", "messages": [{"user": "what?"}, {"user": "now summarize"}], **also}
        with tempfile.TemporaryDirectory() as temp:
            out, why = run(RECIPES / "llm/1/chat.py", Path(temp), given, CONNECTOR_HTTP="http://", CONNECTOR_SECRET="key")
        return out and out["reply"], why, model.seen

    def test_turns(self):
        reply, _, seen = self.ask("They did radio.", GOOD)
        self.assertEqual({"ana": {"focus": "Radio", "level": 2}}, reply)
        self.assertEqual(["system", "user", "assistant", "user"], [m["role"] for m in seen[1]["messages"]])
        self.assertEqual(("/v1/chat/completions", "Bearer key", 0), (seen[0]["path"], seen[0]["key"], seen[0]["temperature"]))

    def test_format_is_its_own_field_and_only_on_the_last_message(self):
        _, _, seen = self.ask("ok", GOOD)
        self.assertNotIn("response_format", seen[0])
        self.assertEqual(FORMAT, seen[1]["response_format"]["json_schema"]["schema"])
        self.assertTrue(seen[1]["response_format"]["json_schema"]["strict"])
        self.assertEqual("now summarize", seen[1]["messages"][-1]["content"])

    def test_format_in_words_for_models_without_the_field(self):
        _, _, seen = self.ask("ok", GOOD, format_by="message")
        self.assertNotIn("response_format", seen[1])
        self.assertIn(json.dumps(FORMAT), seen[1]["messages"][-1]["content"])

    def test_a_list_goes_inside_an_object(self):
        reply, _, seen = self.ask('{"items": ["a", "b"]}', response_format={"type": "array", "items": {"type": "string"}}, messages=[{"user": "hi"}])
        self.assertEqual(["a", "b"], reply)
        self.assertEqual("object", seen[0]["response_format"]["json_schema"]["schema"]["type"])

    def test_wrong_replies_are_sent_back_with_why(self):
        for bad, why in (("Ana did radio.", "That isn't valid JSON."), (GOOD.replace("2", "9"), "ana.level should be from 0 to 3, not 9."), ("{}", "The outside is missing ana."),
                         (GOOD[:-1] + ', "bob": {}}', "The outside shouldn't have bob."), (GOOD.replace("2", "2.5"), "ana.level should be integer."), ('{"ana": {"focus": "x"}}', "ana is missing level.")):
            with self.subTest(bad):
                reply, _, seen = self.ask("ok", bad, GOOD)
                self.assertEqual({"ana": {"focus": "Radio", "level": 2}}, reply)
                self.assertTrue(seen[-1]["messages"][-1]["content"].startswith(why), seen[-1]["messages"][-1]["content"][:80])

    def test_gives_up_after_the_tries(self):
        reply, why, seen = self.ask("ok", "no")
        self.assertEqual((None, 4), (reply, len(seen)))
        self.assertIn("wrong form 3 times", why)

    def test_an_example_reply_isnt_asked(self):
        _, _, seen = self.ask(GOOD, messages=[{"user": "example"}, {"assistant": "like this"}, {"user": "now"}])
        self.assertEqual(1, len(seen))

    def test_services_that_fail(self):
        for replies, calls, said in (([(429, {}), (503, {}), "ok", GOOD], 4, ""), ([(401, {})], 1, "answered 401"), ([(500, {})], 3, "answered 500"), ([(200, {"hello": 1})], 1, "isn't a chat reply"),
                                     ([{"message": {"content": None}}], 3, "empty reply"), ([{"message": {"content": "abc"}, "finish_reason": "length"}], 1, "cut off")):
            with self.subTest(said or "busy, then fine"):
                _, why, seen = self.ask(*replies)
                self.assertEqual(calls, len(seen))
                self.assertIn(said, why)

    def test_too_much_to_send_fails_and_sends_nothing(self):
        reply, why, seen = self.ask("x", limit=10)
        self.assertEqual((None, 0), (reply, len(seen)))
        self.assertIn("over the limit of 10", why)


class Chain(unittest.TestCase):
    """What Pedagog would do when a team submits: run each fetch in order, feed each into the next, draw."""

    def go(self, key):
        team, was = check.TEAM, dict(check.TEAM)
        team.update(members=MEMBERS)
        self.addCleanup(lambda: team.update(was))

        def answer(body):
            wanted = body.get("response_format")
            return "Notes." if not wanted else json.dumps({m: {"focus": "Radio" if m == "priya" else "Firmware", "text": "Did things in a.c.", "level": 3 if m == "priya" else 0} for m in wanted["json_schema"]["schema"]["required"]})

        model = Model([lambda body: answer(body) if model.seen[-1]["key"] == "Bearer key" else (401, {})])
        self.addCleanup(model.close)
        made = course("design1.yml")
        self.assertEqual([], made.errors)
        made.connectors["summarizer"]["options"]["url"] = model.url
        with tempfile.TemporaryDirectory() as temp:
            values = {"repos": repositories(Path(temp)), "git-emails": {"priya": ["p@ufl.edu"], "marcus": ["x@y.z", "m@ufl.edu"], "sam": []}}
            page, failed = on("check-in-2027-03-12", "2027-03-12"), {}
            for name in made.runs:
                part = next(x for x in made.order if made.data[x]["fetch"]["run"] == name)
                fetch = made.data[part]["fetch"]
                recipe = made.recipes[fetch["from"]]
                out, why = run(recipe["folder"] / recipe["gets"][fetch["get"]]["run"], Path(temp) / "runs" / name, made.given(part, page, values), CONNECTOR_SCHEMES="file", CONNECTOR_HTTP="http://", CONNECTOR_SECRET=key)
                for get in made.gets(name):
                    values[f"{name}.{get}" if name in made.parts else name] = out[get] if out else {}
                if why:
                    failed[name] = why
            made.state, made.real = "filled", values
            return made, model, failed, {v: "\n".join(made.draw(page, v)) for v in ("staff", "students")}

    def test_from_repositories_to_the_panel(self):
        made, model, failed, page = self.go("key")
        self.assertEqual((["work", "summary", "questions"], {}), (made.runs, failed), "git is read once, for both commits and changes")
        for line in ("Priya [Major]", "Sam [None found]", "Sam has no commits.", "1 commit can't be matched to anyone.", "Add CRC", "Reformat  bulk"):
            self.assertIn(line, page["staff"])
        self.assertNotIn("Contributions", page["students"])
        sent = model.seen[0]["messages"]
        self.assertIn("labels:", sent[0]["content"], "the model sees the panel")
        self.assertNotIn("big.c", sent[1]["content"], "and no diffs of marked commits")

    def test_a_failed_step_leaves_the_rest(self):
        _, _, failed, page = self.go("wrong")
        self.assertEqual(["summary"], list(failed))
        self.assertIn("401", failed["summary"])
        self.assertIn("Add CRC", page["staff"])
        self.assertIn("Priya [Unknown]", page["staff"])


if __name__ == "__main__":
    unittest.main()
