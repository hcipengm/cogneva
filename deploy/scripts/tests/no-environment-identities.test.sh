#!/usr/bin/env bash
# lane: local
# A tree may carry shapes and protocol constants, never an environment
# identity. A host name, a site label, a real address, a static PV or a
# discovery rung that reads a local file is an identity: it breaks when the
# scenario changes and it leaks the deployment. Derive identities from cluster
# state/readings, or persist them in the event-stream database.
set -u
cd "$(git rev-parse --show-toplevel)" || exit 2
# No naming scheme and no known address ranges here: those are the current
# environment, not the rule. Real names/IPs are caught by the measured gate
# (no-measured-environment-identities.test.sh, self-hosted), which derives the
# set from kubectl/easytier at run time. This local gate only rejects shapes.
static_pv_pat='kind:[[:space:]]*PersistentVolume$'
affinity_pat='kubernetes\.io/hostname,[[:space:]]*operator:[[:space:]]*In,[[:space:]]*values:'
sites_pat='^[[:space:]]+cacheSites:[[:space:]]*$'
conf_rung='rancher/k3s/config\.yaml'
fail=0
while IFS= read -r f; do
  hits=$(grep -nE "$static_pv_pat|$affinity_pat|$sites_pat" "$f" 2>/dev/null || true)
  if [ -n "$hits" ]; then printf '%s\n%s\n' "$f" "$hits"; fail=1; fi
done < <(git ls-files)
if grep -nE "$conf_rung" crates/bootstrap/src/discovery.rs >/dev/null 2>&1; then
  echo "crates/bootstrap/src/discovery.rs: discovery reads a local k3s config file"
  fail=1
fi
if [ "$fail" -ne 0 ]; then
  echo
  echo "环境身份必须推导或持久化，不能写进树里。" >&2
  exit 1
fi
echo "PASS: no environment identity in the tracked tree"
