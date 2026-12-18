#!/usr/bin/env bash
# lane: services
# deps: pyyaml
# `render-deploy.sh --out` used to derive the quota's node count from the
# committed values header alone. That header records whichever cluster last
# rendered it; a cluster-internal deployer rendering the same profile on a
# cluster with a different node count therefore cut a DaemonSet's quota by
# the ratio, and the rollout failed in admission with a message about
# *another* dimension. This test pins the source: when a live cluster answers,
# its node count is what the projection uses; when none answers, the
# committed header is the fallback.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
bash "${repo}/deploy/scripts/lib/rendered-cache.sh" --ensure "${repo}" >/dev/null 2>&1 || true
render="${repo}/deploy/scripts/render-deploy.sh"
fail() { echo "FAIL: $*"; exit 1; }

export COGNEVA_BIN="${COGNEVA_BIN:-$repo/target/debug/cogneva}"
export COGNEVA_IMAGE="${COGNEVA_IMAGE:-localhost:30500/cogneva:local}"
[ -x "$COGNEVA_BIN" ] || { echo "missing dependency: renderer binary $COGNEVA_BIN (cargo build --bin cogneva)" >&2; exit 2; }
command -v python3 >/dev/null || { echo "missing dependency: python3" >&2; exit 2; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

fake_kubectl() { # $1 dir, $2 body
  mkdir -p "$1"
  printf '#!/bin/sh\n%s\n' "$2" > "$1/kubectl"
  chmod +x "$1/kubectl"
}
# The offline header is itself a projection of whichever cluster last rendered
# it, so the live count this test fakes must be read relative to that header
# rather than pinned to a literal: a header that says 4 (after a render on a
# four-node cluster) and a fake live cluster saying 4 are the same input, and
# equality would then read as "the live count was ignored".
header_nodes="$(awk '/^# topology-nodes:/{print $3; exit}' \
  "$repo/deploy/observability/governance/values.resource-governance.k3s-multi.yaml")"
case "${header_nodes}" in
  ''|*[!0-9]*) fail "the committed governance header for k3s-multi has no node count" ;;
esac
live_nodes=$((header_nodes + 3))
# A cluster with three more nodes than the offline header answering `get nodes --no-headers`.
fake_kubectl "${work}/live" \
  "i=1; while [ \$i -le ${live_nodes} ]; do echo node\$i; i=\$((i+1)); done"
# No cluster: the command fails, so the shell pipeline still prints wc's zero.
fake_kubectl "${work}/down" 'exit 1'

quota_memory() {
  local dir="$1"
  awk '/^  hard:/{h=1} h && /limits.memory:/{gsub(/"/, "", $2); print $2; exit}' \
    "$dir/k3s-multi/01-resourcequota-cogneva-quota.yaml"
}

COGNEVA_READY_SERVERS=3 COGNEVA_KUBECTL="${work}/live/kubectl" PATH="${work}/live:${PATH}" \
  bash "$render" --out "${work}/live-out" >/dev/null
COGNEVA_READY_SERVERS=3 COGNEVA_KUBECTL="${work}/down/kubectl" PATH="${work}/down:${PATH}" \
  bash "$render" --out "${work}/down-out" >/dev/null

live_mem="$(quota_memory "${work}/live-out")"
down_mem="$(quota_memory "${work}/down-out")"
[ -n "${live_mem}" ] || fail "live render produced no limits.memory"
[ -n "${down_mem}" ] || fail "offline render produced no limits.memory"

# DaemonSets are projected per node, so ${live_nodes} answering nodes must buy
# more memory than the offline header's ${header_nodes}. Equality means the
# live count was ignored and the header won.
[ "${live_mem}" != "${down_mem}" ] ||
  fail "the live node count did not reach the projection (live=${live_nodes} header=${header_nodes}, both ${live_mem})"
python3 - "${live_mem}" "${down_mem}" <<'PY' || fail "live quota ${live_mem} is not above offline ${down_mem}"
import sys
def gb(v):
    n, unit = v[:-2], v[-2:]
    assert unit == "Gi", v
    return int(n)
raise SystemExit(0 if gb(sys.argv[1]) > gb(sys.argv[2]) else 1)
PY

echo "OK: --out projects from the live cluster (${live_mem}) and falls back to the committed header (${down_mem})"
