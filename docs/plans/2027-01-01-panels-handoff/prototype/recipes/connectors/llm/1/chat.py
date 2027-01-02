"""Have a conversation with a language model. Keep its last reply, in the form the data declared."""

import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

base = Path(os.environ.get("CONNECTOR_DIR", "/pedagog/connector"))
given = json.loads((base / "input.json").read_text())
schema = given.get("response_format") or {"type": "string"}
plain = schema == {"type": "string"}
as_text = json.dumps(schema)
# The API only takes an object on the outside, so a list goes in one.
wrapped = schema["type"] != "object"
sent = {"type": "object", "properties": {"items": schema}, "required": ["items"], "additionalProperties": False} if wrapped else schema
host = given["url"].split("/")[2] if "//" in given["url"] else given["url"]
KINDS = {"object": dict, "array": list, "string": str, "integer": int, "number": (int, float), "boolean": bool}


def form():
    """What to add to the last message, unless the API is told the type or a message already has it."""
    if plain or given["format_by"] == "api" or any(as_text in next(iter(m.values())) for m in given["messages"]) or as_text in given["system"]:
        return ""
    return f"\n\nReply with only JSON that fits this schema:\n{as_text}"


def read(reply):
    """The reply as data. Raises ValueError, in words the model can act on."""
    if plain:
        return reply.strip()
    fenced = re.search(r"```(?:json)?\s*\n(.*?)```", reply, re.S)
    try:
        found = json.loads(fenced[1] if fenced else reply)
    except ValueError:
        raise ValueError("That isn't valid JSON.") from None
    if wrapped and isinstance(found, dict) and set(found) == {"items"}:
        found = found["items"]
    fits(found, schema, "")
    return found


def fits(value, want, at):
    here = at or "The outside"
    if not isinstance(value, KINDS[want["type"]]) or (isinstance(value, bool) and want["type"] != "boolean"):
        raise ValueError(f"{here} should be {want['type']}.")
    if "minimum" in want and not want["minimum"] <= value <= want["maximum"]:
        raise ValueError(f"{here} should be from {want['minimum']} to {want['maximum']}, not {value}.")
    if want.get("format") == "date" and not re.fullmatch(r"\d{4}-\d{2}-\d{2}", value):
        raise ValueError(f"{here} should be a date, like 2027-03-12.")
    if want["type"] == "array":
        for number, inner in enumerate(value):
            fits(inner, want["items"], f"{at}[{number}]")
    if want["type"] == "object":
        known, rest = want.get("properties", {}), want.get("additionalProperties")
        if missing := [k for k in want.get("required", []) if k not in value]:
            raise ValueError(f"{here} is missing {', '.join(missing)}.")
        for key, inner in value.items():
            if key not in known and not rest:
                raise ValueError(f"{here} shouldn't have {key}.")
            fits(inner, known.get(key, rest), f"{at}.{key}" if at else key)


def ask(said, final=False):
    size = sum(len(m["content"]) for m in said)
    if size > given["limit"]:
        sys.exit(f"the conversation is {size:,} characters, over the limit of {given['limit']:,}; send less, or raise `limit`")
    headers = {"Content-Type": "application/json"}
    if secret := os.environ.get("CONNECTOR_SECRET"):
        headers["Authorization"] = f"Bearer {secret}"
    extra = {}
    if final and not plain and given["format_by"] == "api":
        extra = {"response_format": {"type": "json_schema", "json_schema": {"name": "reply", "strict": "additionalProperties" not in schema or not schema["additionalProperties"], "schema": sent}}}
    body = json.dumps({**given["settings"], **extra, "model": given["model"], "messages": said}).encode()
    for attempt in range(1, given["tries"] + 1):
        try:
            with urllib.request.urlopen(urllib.request.Request(given["url"].rstrip("/") + "/chat/completions", body, headers), timeout=300) as reply:
                choice = json.load(reply)["choices"][0]
        except urllib.error.HTTPError as error:
            why, again = f"answered {error.code} {error.reason}", error.code == 429 or error.code >= 500
            if error.code in (400, 422) and extra:
                why += "; this model may not take a type, so try `format_by: message`"
        except OSError as error:
            why, again = f"didn't answer: {getattr(error, 'reason', error)}", True
        except (ValueError, KeyError, IndexError, TypeError):
            why, again = "answered with something that isn't a chat reply", False
        else:
            if choice.get("finish_reason") == "length":
                sys.exit("the reply was cut off; raise max_tokens in `settings`")
            if text := choice["message"].get("content"):
                return text
            why, again = "sent an empty reply", True
        if not again or attempt == given["tries"]:
            sys.exit(f"{host} {why}")
        time.sleep(float(os.environ.get("CONNECTOR_WAIT", 2)) * attempt)


if given["format_by"] not in ("api", "message"):
    sys.exit("format_by should be api or message")
if not given["url"].startswith(os.environ.get("CONNECTOR_HTTP", "https://")):
    sys.exit("url must start with https://")
turns = [next(iter(m.items())) for m in given["messages"]]
if not turns or turns[-1][0] != "user":
    sys.exit("the last message should be from user")
said = [{"role": "system", "content": given["system"]}] if given["system"].strip() else []
for at, (who, text) in enumerate(turns):
    last = at == len(turns) - 1
    said.append({"role": who, "content": text + form() if last else text})
    if who == "user" and not last and turns[at + 1][0] == "user":
        said.append({"role": "assistant", "content": ask(said)})

for attempt in range(1, given["tries"] + 1):
    text = ask(said, final=True)
    said.append({"role": "assistant", "content": text})
    try:
        answer = read(text)
        break
    except ValueError as problem:
        if attempt == given["tries"]:
            sys.exit(f"the reply had the wrong form {attempt} times: {problem}")
        said.append({"role": "user", "content": f"{problem} Send the whole thing again, corrected. It should be only JSON that fits this schema:\n{as_text}"})
(base / "output.json").write_text(json.dumps({"reply": answer, "conversation": [{"who": m["role"], "text": m["content"]} for m in said]}))
