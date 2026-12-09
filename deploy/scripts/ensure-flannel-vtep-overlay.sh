#!/usr/bin/env bash
# Point flannel's VXLAN FDB at each remote node's EasyTier overlay IP.
#
# A cluster joined across sites by EasyTier has nodes whose Kubernetes
# InternalIP is a LAN address of its own site. flannel builds its VXLAN FDB
# from those addresses, so a packet for a remote pod is encapsulated towards a
# LAN IP that is only reachable through EasyTier's subnet proxy: one host
# advertises the whole /24 and forwards for its LAN, through whichever relay it
# currently holds. While that relay flaps, every remote pod is unreachable at
# the flannel layer even though each EasyTier peer answers pings directly.
#
# Every node also has an overlay IP that EasyTier peers hold themselves. This
# script rewrites the FDB destination of every node whose InternalIP differs
# from its overlay IP, so the encapsulated packet is addressed to the peer
# rather than to a LAN address behind a proxy. Nodes already pointing at their
# overlay IP, nodes without an EasyTier peer, and hosts without a flannel
# device are left untouched; running it repeatedly is a no-op.
#
# Both inputs are read at run time: node name/InternalIP from the cluster and
# hostname/overlay IP from `easytier-cli peer`. Nothing about the topology is
# written down here.
set -euo pipefail

read -r -a KUBECTL <<< "${KUBECTL:-kubectl}"
read -r -a EASYTIER_CLI <<< "${EASYTIER_CLI:-easytier-cli}"
read -r -a BRIDGE <<< "${BRIDGE:-bridge}"
DEV="${FLANNEL_DEV:-flannel.1}"

if ! "${BRIDGE[@]}" link show "$DEV" >/dev/null 2>&1; then
    echo "no $DEV on this host; nothing to point at the overlay"
    exit 0
fi

nodes="$("${KUBECTL[@]}" get nodes -o jsonpath='{range .items[*]}{.metadata.name}{" "}{.status.addresses[?(@.type=="InternalIP")].address}{"\n"}{end}')" || {
    echo "cannot read nodes; leaving the FDB as it is" >&2
    exit 0
}

declare -A overlay=()
while read -r ip host; do
    [ -n "${ip:-}" ] && [ -n "${host:-}" ] || continue
    overlay["$host"]="${ip%%/*}"
done < <("${EASYTIER_CLI[@]}" peer 2>/dev/null | awk -F'|' '
    NF >= 3 {
        ip = $2; host = $3
        gsub(/^[ \t]+|[ \t]+$/, "", ip)
        gsub(/^[ \t]+|[ \t]+$/, "", host)
        if (ip ~ /^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+\/[0-9]+$/ && host != "" && host != "hostname")
            print ip, host
    }')

changed=0
while read -r name ip; do
    [ -n "${name:-}" ] && [ -n "${ip:-}" ] || continue
    ov="${overlay[$name]:-}"
    [ -n "$ov" ] && [ "$ov" != "$ip" ] || continue
    while read -r mac; do
        [ -n "${mac:-}" ] || continue
        "${BRIDGE[@]}" fdb replace "$mac" dst "$ov" dev "$DEV" self permanent
        echo "flannel vtep: $name $ip -> $ov ($mac)"
        changed=1
    done < <("${BRIDGE[@]}" fdb show dev "$DEV" | awk -v dst="$ip" '$2 == "dst" && $3 == dst { print $1 }')
done <<< "$nodes"

[ "$changed" -eq 1 ] || echo "flannel vtep: every remote node already points at its overlay IP"
