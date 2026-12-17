#!/usr/bin/env bash
# Read the embedded-etcd membership and endpoint health, and publish one
# timestamped reading. A member set that does not equal the control-plane node
# set is reported as a disagreement rather than silently summarized.
set -euo pipefail

ns="${COGNEVA_ETCD_NAMESPACE:-kube-system}"
if [ -n "${COGNEVA_ETCD_MIGRATION_LOG:-}" ]; then
    mkdir -p "$(dirname "$COGNEVA_ETCD_MIGRATION_LOG")"
fi
NOW="$(date -u +%Y-%m-%dT%H:%M:%SZ)"
pod="${COGNEVA_ETCD_POD:-}"
if [ -z "$pod" ]; then
    pod="$(kubectl -n "$ns" get pods -l app=etcd -o jsonpath='{.items[0].metadata.name}' 2>/dev/null || true)"
fi
if [ -z "$pod" ]; then
    printf '{"observed_at":"%s","reason":"no etcd pod found","status":"unmeasured"}\n' "$NOW" \
        | tee "${COGNEVA_ETCD_MIGRATION_LOG:-/dev/null}"
    exit 0
fi
ca="${COGNEVA_ETCD_CA:-/var/lib/rancher/k3s/server/tls/etcd/server-ca.crt}"
cert="${COGNEVA_ETCD_CERT:-/var/lib/rancher/k3s/server/tls/etcd/server-client.crt}"
key="${COGNEVA_ETCD_KEY:-/var/lib/rancher/k3s/server/tls/etcd/server-client.key}"
endpoints="${COGNEVA_ETCD_ENDPOINTS:-https://127.0.0.1:2379}"
members="$(kubectl -n "$ns" exec "$pod" -- etcdctl --cacert "$ca" --cert "$cert" --key "$key" --endpoints "$endpoints" member list -w json 2>/dev/null || true)"
health="$(kubectl -n "$ns" exec "$pod" -- etcdctl --cacert "$ca" --cert "$cert" --key "$key" --endpoints "$endpoints" endpoint health --cluster -w json 2>/dev/null || true)"
control_planes="$(kubectl get nodes -l node-role.kubernetes.io/control-plane -o jsonpath='{range .items[*]}{.metadata.name}{"\n"}{end}' 2>/dev/null || true)"
NOW="$NOW" MEMBERS="$members" HEALTH="$health" CP="$control_planes" python3 -I -c '
import json, os, sys
members_raw = os.environ.get("MEMBERS", "")
health_raw = os.environ.get("HEALTH", "")
cp = sorted(x for x in os.environ.get("CP", "").splitlines() if x.strip())
try:
    members = json.loads(members_raw).get("members", [])
except Exception:
    print(json.dumps({"observed_at": os.environ.get("NOW"), "status": "unmeasured", "reason": "member list unread"}))
    raise SystemExit(0)
names = sorted(str(m.get("name", "")) for m in members)
try:
    health = json.loads(health_raw)
except Exception:
    health = []
healthy = all(bool(h.get("health")) for h in health) and bool(health)
print(json.dumps({
    "observed_at": os.environ.get("NOW"),
    "status": "ok" if len(names) == len(cp) and set(names) == set(cp) and healthy else "drift",
    "members": names,
    "control_planes": cp,
    "healthy": healthy,
}, sort_keys=True))
' | tee "${COGNEVA_ETCD_MIGRATION_LOG:-/dev/null}"
