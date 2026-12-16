#!/usr/bin/env bash
# lane: cluster
# lane-status: pending-executor
# deps: cluster
# The identity rule is measured, not a naming-scheme deny list: read the real
# node names, addresses and site labels from the cluster, read the overlay peer
# names/addresses, then fail if any of them appears in the tracked tree. If the
# cluster cannot be read, this is "not judged on this host" (exit 4), never green.
set -u
cd "$(git rev-parse --show-toplevel)" || exit 2
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
nodes="${COGNEVA_NODES_JSON:-}"
if [ -z "$nodes" ]; then
    command -v kubectl >/dev/null 2>&1 || { echo "measured identities: no kubectl; not judged here (exit 4)" >&2; exit 4; }
    kubectl get nodes -o json >"$tmp/nodes.json" 2>/dev/null || { echo "measured identities: kubectl get nodes failed; not judged here (exit 4)" >&2; exit 4; }
    nodes="$tmp/nodes.json"
fi
peers=""
if [ -n "${COGNEVA_EASYTIER_PEERS:-}" ]; then
    printf '%s' "$COGNEVA_EASYTIER_PEERS" >"$tmp/peers.txt"; peers="$tmp/peers.txt"
elif command -v easytier-cli >/dev/null 2>&1; then
    easytier-cli peer >"$tmp/peers.txt" 2>/dev/null || true
    [ -s "$tmp/peers.txt" ] && peers="$tmp/peers.txt"
fi
hostnames="$tmp/host.txt"
{ hostname -f 2>/dev/null; hostname -s 2>/dev/null; } | sed '/^$/d' | sort -u >"$hostnames" || true
ips="$tmp/ips.txt"
if command -v ip >/dev/null 2>&1; then
    ip -o -4 addr show scope global 2>/dev/null | awk '$2 !~ /^(cni|flannel|veth|docker|kube-ipvs|lo)/ {print $4}' | cut -d/ -f1 | grep -vE '^(127\.|169\.254\.)' | sort -u >"$ips" || true
elif command -v kubectl >/dev/null 2>&1; then
    # In a host-network Pod the container image has no iproute2; the node's
    # InternalIP is the same host identity the ip filter above would keep.
    kubectl get node "$(hostname -s)" -o jsonpath='{.status.addresses[?(@.type=="InternalIP")].address}' 2>/dev/null \
        | tr ' ' '\n' | grep -E '^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$' | grep -vE '^(127\.|169\.254\.)' | sort -u >"$ips" || true
else
    hostname -I 2>/dev/null | tr ' ' '\n' | grep -E '^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+$' | grep -vE '^(127\.|169\.254\.)' | sort -u >"$ips" || true
fi
hosts="$tmp/hosts.txt"
awk '$1 !~ /^#/ {for (i=2;i<=NF;i++){if (\$i ~ /^#/) break; print \$i}}' /etc/hosts 2>/dev/null | grep -vE '^$|^localhost' | sort -u >"$hosts" || true
for f in "$hostnames" "$ips"; do
    [ -s "$f" ] || { echo "measured identities: required source empty ($f); not judged here (exit 4)" >&2; exit 4; }
done
python3 - "$nodes" "${peers:-}" "$hostnames" "$ips" "$hosts" "$tmp/ids" <<'PY'
import json, re, sys
nodes, peers, hostnames, ips, hosts, out = sys.argv[1:7]
ids = set()
try:
    doc = json.load(open(nodes, encoding='utf-8'))
except Exception:
    sys.exit(2)
for node in doc.get('items') or []:
    meta = node.get('metadata') or {}
    name = meta.get('name')
    if name: ids.add(name)
    # `cogneva.site` is the class (server|worker), not an identity;
    # the per-site key and the node name are identities.
    for key in ('cogneva.io/site', 'kubernetes.io/hostname'):
        v = (meta.get('labels') or {}).get(key)
        if v: ids.add(v)
    for addr in ((node.get('status') or {}).get('addresses') or []):
        a = addr.get('address')
        if a and a not in ('0.0.0.0',): ids.add(a)
if peers:
    for line in open(peers, encoding='utf-8', errors='replace'):
        if not line.startswith('|'): continue
        cells = [c.strip() for c in line.split('|')]
        if len(cells) < 4: continue
        addr, host = cells[1], cells[2]
        if host and host != 'hostname': ids.add(host)
        if '/' in addr: ids.add(addr.split('/')[0])
for path in (hostnames, ips, hosts):
    if path:
        for line in open(path, encoding='utf-8', errors='replace'):
            v = line.strip()
            if v: ids.add(v)
# Drop generic protocol/product values that are not host identities. This runs
# after every source: the worker host's own name is the product name, so a
# discard applied only to the cluster list would re-enter through hostnames
# and red every file that mentions the product (measured on the cogneva node).
for generic in ('127.0.0.1', 'localhost', 'worker', 'server', 'cogneva'):
    ids.discard(generic)
open(out, 'w', encoding='utf-8').write('\n'.join(sorted(ids)) + '\n')
PY
if [ ! -s "$tmp/ids" ]; then
    echo "measured identities: no ids read; not judged here (exit 4)" >&2
    exit 4
fi
files="${COGNEVA_SCAN_FILES:-}"
if [ -n "$files" ]; then
    mapfile -t list < "$files"
else
    mapfile -t list < <(git ls-files)
fi
fail=0
while IFS= read -r id; do
    [ -n "$id" ] || continue
    pat="\\b${id//./\\.}\\b"
    # Do not echo the identity or the matched line: this gate runs where the
    # measured set is live, and its log must not become a copy of that set.
    hits=$(grep -HnE "$pat" "${list[@]}" 2>/dev/null | head -5 | sed -E 's/^([^:]+:[0-9]+):.*/\1/' || true)
    if [ -n "$hits" ]; then
        ref=$(printf '%s' "$id" | sha256sum | cut -c1-12)
        if [ "${COGNEVA_SHOW_IDENTITY:-0}" = 1 ]; then
            printf 'measured identity %s (#%s) appears at:\n%s\n' "$id" "$ref" "$hits" >&2
        else
            printf 'measured identity #%s appears at:\n%s\n' "$ref" "$hits" >&2
        fi
        fail=1
    fi
done <"$tmp/ids"
if [ "$fail" -ne 0 ]; then
    echo "environment identities must be derived or persisted, never written in the tree" >&2
    exit 1
fi
echo "PASS: no measured environment identity in the tracked tree"
