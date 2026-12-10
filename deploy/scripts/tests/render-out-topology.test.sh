#!/usr/bin/env bash
# `render-deploy.sh --out` used to derive the quota's node count from the
# committed values header alone. That header is calibrated offline (1 node);
# a cluster-internal deployer rendering the same profile on a 4-node cluster
# therefore cut a DaemonSet's quota by three quarters, and the rollout failed
# in admission with a message about *another* dimension. This test pins the
# source: when a live cluster answers, its node count is what the projection
# uses; when none answers, the committed header is the fallback.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
render="${repo}/deploy/scripts/render-deploy.sh"
fail() { echo "FAIL: $*"; exit 1; }

command -v helm >/dev/null || { echo "missing dependency: helm" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing dependency: python3" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

fake_kubectl() { # $1 dir, $2 body
  mkdir -p "$1"
  printf '#!/bin/sh\n%s\n' "$2" > "$1/kubectl"
  chmod +x "$1/kubectl"
}
# A four-node cluster answering `get nodes --no-headers`.
fake_kubectl "${work}/live" 'printf "host-a\nnode2\nnode3\ncogneva\n"'
# No cluster: the command fails, so the shell pipeline still prints wc's zero.
fake_kubectl "${work}/down" 'exit 1'

quota_memory() {
  local dir="$1"
  awk '/^  hard:/{h=1} h && /limits.memory:/{gsub(/"/, "", $2); print $2; exit}' \
    "$dir/k3s-multi/01-resourcequota-cogneva-quota.yaml"
}

PATH="${work}/live:${PATH}" bash "$render" --out "${work}/live-out" >/dev/null
PATH="${work}/down:${PATH}" bash "$render" --out "${work}/down-out" >/dev/null

live_mem="$(quota_memory "${work}/live-out")"
down_mem="$(quota_memory "${work}/down-out")"
[ -n "${live_mem}" ] || fail "live render produced no limits.memory"
[ -n "${down_mem}" ] || fail "offline render produced no limits.memory"

# DaemonSets are projected per node, so four answering nodes must buy more
# memory than the offline header's one. Equality means the live count was
# ignored and the header won.
[ "${live_mem}" != "${down_mem}" ] ||
  fail "the live node count did not reach the projection (both ${live_mem})"
python3 - "${live_mem}" "${down_mem}" <<'PY' || fail "live quota ${live_mem} is not above offline ${down_mem}"
import sys
def gb(v):
    n, unit = v[:-2], v[-2:]
    assert unit == "Gi", v
    return int(n)
raise SystemExit(0 if gb(sys.argv[1]) > gb(sys.argv[2]) else 1)
PY

echo "OK: --out projects from the live cluster (${live_mem}) and falls back to the committed header (${down_mem})"
