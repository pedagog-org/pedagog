"""Send JSON, return the JSON reply."""

import json
import os
import sys
import urllib.error
import urllib.request
from pathlib import Path

base = Path(os.environ.get("CONNECTOR_DIR", "/pedagog/connector"))
given = json.loads((base / "input.json").read_text())
if not given["url"].startswith(os.environ.get("CONNECTOR_HTTP", "https://")):
    sys.exit("url must start with https://")
headers = {"Content-Type": "application/json"}
if secret := os.environ.get("CONNECTOR_SECRET"):
    headers["Authorization"] = f"Bearer {secret}"
try:
    with urllib.request.urlopen(urllib.request.Request(given["url"], json.dumps({k: v for k, v in given.items() if k not in ("url", "get", "response_format")}).encode(), headers), timeout=120) as reply:
        (base / "output.json").write_text(json.dumps({"reply": json.load(reply)}))
except urllib.error.HTTPError as error:
    sys.exit(f"{given['url'].split('/')[2]} answered {error.code} {error.reason}")
