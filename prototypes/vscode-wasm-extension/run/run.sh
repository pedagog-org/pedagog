#!/bin/sh
# Usage: [BASE=image] [EXT=out/extension] [POLICY=run/policy-….json] run/run.sh opt1|opt2|opt2b|opt3|none
# BASE defaults to the official codercom/code-server:4.127.0; pedagog's fork is
# localhost/pedagog-code-server-base (run/Containerfile.pedagog-base).
# A podman pod (one network namespace, like a Kubernetes pod) with the agent stub and
# code-server on http://127.0.0.1:18080 (localhost only, --auth none).
set -eu
cd "$(dirname "$0")/.."
opt=${1:?opt1|opt2|opt2b|opt3|none}
image=localhost/pedagog-spike-code-server
pod=pedagog-spike
ext=${EXT:-out/extension}
policy=""
[ -n "${POLICY:-}" ] && policy="-v $PWD/$POLICY:/etc/vscode/policy.json:ro"

case $opt in
  opt1|opt2|opt2b) dirs="--extensions-dir /var/lib/code-server/ext-$opt" ;;
  opt3) dirs="--extensions-dir /var/lib/code-server/ext-empty --builtin-extensions-dir /var/lib/code-server/builtin-opt3" ;;
  none) dirs="--extensions-dir /var/lib/code-server/ext-empty" ;;
  *) echo "unknown option $opt" >&2; exit 2 ;;
esac

podman build -q -t "$image" --build-arg "BASE=${BASE:-docker.io/codercom/code-server:4.127.0}" run >/dev/null
podman pod rm -f "$pod" >/dev/null 2>&1 || true
podman pod create --name "$pod" -p 127.0.0.1:18080:8080 >/dev/null
podman run -d --pod "$pod" --name "$pod-agent" -v "$PWD/run:/stub:ro" \
  --entrypoint /usr/lib/code-server/lib/node "$image" /stub/agent-stub.js >/dev/null
# shellcheck disable=SC2086
podman run -d --pod "$pod" --name "$pod-code" \
  -v "$PWD/$ext:/opt/pedagog/ext/pedagog:ro" $policy \
  --entrypoint /usr/bin/code-server "$image" \
  --bind-addr 0.0.0.0:8080 --auth none --disable-telemetry --disable-update-check \
  --disable-workspace-trust $dirs /home/coder >/dev/null
echo "pod $pod up with $opt; open http://127.0.0.1:18080/"
