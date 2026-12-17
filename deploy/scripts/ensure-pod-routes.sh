#!/usr/bin/env bash
# Publish pod routes from the node set, for a cluster with no VXLAN.
#
# With `flannel-backend=none` nothing writes the route that carries a pod
# packet to another node. This rule is that writer: it reads every node's
# physical site (`cogneva.io/site`, falling back to the role label
# `cogneva.site` on single-site clusters), InternalIP and pod CIDR, and for
# each peer writes one route.
#
#   same site : <podCIDR> via <peer InternalIP> dev <the LAN device carrying it>
#   far site  : <podCIDR> via <peer InternalIP> dev <tunnel> onlink
#
# The far next hop is the peer's InternalIP, resolved recursively through
# EasyTier's proxied ranges. `onlink` is required because that address is not
# in a scope-link route on the tunnel; without it the kernel refuses the route
# (`Nexthop has invalid gateway`).
#
# Both inputs are readings, not a manifest: a new node, a changed site label or
# a removed node changes the next run's route table. The state file holds only
# the CIDRs this rule wrote, so removing a node deletes its route and never
# touches a route somebody else owns.
#
# A host whose route table already has the wanted entry is left alone; running
# this repeatedly is a no-op. A node without a pod CIDR, or with no site label,
# is reported and skipped rather than guessed at.
set -euo pipefail

read -r -a IP <<< "${IP:-ip}"
read -r -a KUBECTL <<< "${KUBECTL:-kubectl}"
read -r -a AWK <<< "${AWK:-awk}"

state_file="${STATE_FILE:-/run/cogneva-pod-routes.state}"
node_name="${NODE_NAME:-${COGNEVA_NODE_NAME:-$(hostname)}}"
forced_tunnel="${TUNNEL_DEV:-}"
dry_run="${DRY_RUN:-0}"

die() { printf 'pod-routes: %s\n' "$*" >&2; exit 3; }

# Every local address, so a node object can be matched by InternalIP. Node
# names and system hostnames are not always the same string (a host renamed
# after join keeps its k3s name), while the InternalIP is what the route uses.
local_ips="$("${IP[@]}" -o -4 addr show 2>/dev/null | "${AWK[@]}" '{ split($4, a, "/"); print a[1] }')" \
    || die "cannot read this host's addresses"

nodes="$("${KUBECTL[@]}" get nodes -o go-template='{{range .items}}{{.metadata.name}}{{"|"}}{{with index .metadata.labels "cogneva.io/site"}}{{.}}{{end}}{{"|"}}{{with index .metadata.labels "cogneva.site"}}{{.}}{{end}}{{"|"}}{{range .status.addresses}}{{if eq .type "InternalIP"}}{{.address}}{{end}}{{end}}{{"|"}}{{.spec.podCIDR}}{{"\n"}}{{end}}' 2>/dev/null)" \
    || die "cannot read nodes; leaving the route table as it is"
[ -n "$nodes" ] || die "the node list is empty; leaving the route table as it is"

site_of() { # <physical site label> <role label fallback>
    if [ -n "${1:-}" ]; then printf '%s' "$1"; else printf '%s' "${2:-}"; fi
}

is_local_ip() { # <ip>
    local ip="$1" candidate
    while read -r candidate; do
        [ -n "$candidate" ] || continue
        [ "$candidate" = "$ip" ] && return 0
    done <<< "$local_ips"
    return 1
}

local_name=""
local_site=""
local_ip=""
while IFS='|' read -r name site_primary site_fallback ip pod_cidr; do
    [ -n "${name:-}" ] || continue
    site="$(site_of "$site_primary" "$site_fallback")"
    if [ -z "$local_name" ] && { [ "$name" = "$node_name" ] || is_local_ip "${ip:-}"; }; then
        local_name="$name"
        local_site="$site"
        local_ip="$ip"
    fi
done <<< "$nodes"

[ -n "$local_name" ] || die "this host is not in the node list (looked for ${node_name} or one of its addresses)"
[ -n "$local_site" ] || die "node ${local_name} has no cogneva.io/site (or cogneva.site) label; cannot tell near peers from far peers"

lan_dev_for() { # <peer InternalIP> -> device, empty when the route is unreadable
    "${IP[@]}" route get "$1" 2>/dev/null \
        | sed -n 's/.* dev \([^ ]*\).*/\1/p' | head -1 || true
}

tunnel_dev="$forced_tunnel"
p2p_devs=""
while read -r line; do
    name="${line#*: }"
    name="${name%%:*}"
    name="${name%%@*}"
    flags="$(printf '%s\n' "$line" | sed -n 's/.*<\([^>]*\)>.*/\1/p')"
    case "$flags" in
        *POINTOPOINT*) ;;
        *) continue ;;
    esac
    case "$name" in
        lo) continue ;;
    esac
    p2p_devs="${p2p_devs:+$p2p_devs }$name"
    if [ -z "$tunnel_dev" ]; then
        tunnel_dev="$name"
    fi
done < <("${IP[@]}" -o link show 2>/dev/null || true)

is_p2p_dev() { # <dev>
    case " ${p2p_devs} " in
        *" $1 "*) return 0 ;;
        *) return 1 ;;
    esac
}

declare -A desired=()
declare -A skipped_cidrs=()
order=()
skipped=0
while IFS='|' read -r name site_primary site_fallback ip pod_cidr; do
    [ -n "${name:-}" ] || continue
    [ "$name" = "$local_name" ] && continue
    site="$(site_of "$site_primary" "$site_fallback")"
    if [ -z "$site" ]; then
        echo "pod-routes: $name has no site label; skipped"
        skipped=$((skipped + 1))
        [ -n "${pod_cidr:-}" ] && skipped_cidrs["$pod_cidr"]=1
        continue
    fi
    if [ -z "${pod_cidr:-}" ]; then
        echo "pod-routes: $name has no podCIDR; skipped (not measured, not empty)"
        skipped=$((skipped + 1))
        continue
    fi
    if [ "$site" = "$local_site" ]; then
        dev="$(lan_dev_for "$ip")"
        if [ -z "$dev" ]; then
            echo "pod-routes: $name ($ip) has no readable LAN route; skipped"
            skipped=$((skipped + 1))
            skipped_cidrs["$pod_cidr"]=1
            continue
        fi
        desired["$pod_cidr"]="via|$ip|$dev"
    else
        if [ -z "${ip:-}" ]; then
            echo "pod-routes: $name has no InternalIP; skipped (far site needs a next hop)"
            skipped=$((skipped + 1))
            skipped_cidrs["$pod_cidr"]=1
            continue
        fi
        # The tunnel carrying this peer is the point-to-point device the
        # kernel routes its InternalIP through; a host may have other
        # point-to-point devices (e.g. tailscale0), so do not pick the first
        # one in link order, and do not mistake a LAN route for a tunnel.
        dev="$(lan_dev_for "$ip")"
        if [ -z "$dev" ] || ! is_p2p_dev "$dev"; then
            dev="$tunnel_dev"
        fi
        if [ -z "$dev" ]; then
            die "no point-to-point tunnel device; cannot route $pod_cidr to $name"
        fi
        desired["$pod_cidr"]="via-onlink|$ip|$dev"
    fi
    order+=("$pod_cidr")
done <<< "$nodes"

route_matches() { # <cidr> <kind> <via> <dev>
    local cidr="$1" kind="$2" via="$3" dev="$4" current
    current="$("${IP[@]}" route show "$cidr" 2>/dev/null || true)"
    [ -n "$current" ] || return 1
    current=" $current "
    grep -Fq " dev $dev " <<< "$current" || return 1
    case "$kind" in
        via|via-onlink)
            grep -Fq " via $via " <<< "$current" || return 1
            ;;
        *)
            grep -Fq " via " <<< "$current" && return 1
            ;;
    esac
    if [ "$kind" = "via-onlink" ]; then
        grep -Fq " onlink " <<< "$current" || return 1
    fi
    return 0
}

changed=0
declare -A applied=()
for cidr in "${order[@]}"; do
    [ -n "${applied[$cidr]+x}" ] && continue
    applied["$cidr"]=1
    IFS='|' read -r kind via dev <<< "${desired[$cidr]}"
    if route_matches "$cidr" "$kind" "$via" "$dev"; then
        echo "pod-routes: $cidr unchanged ($kind $via $dev)"
        continue
    fi
    if [ "$kind" = "via" ] || [ "$kind" = "via-onlink" ]; then
        onlink=""
        [ "$kind" = "via-onlink" ] && onlink=" onlink"
        if [ "$dry_run" = "1" ]; then
            echo "pod-routes: would replace $cidr via $via dev $dev$onlink"
        else
            "${IP[@]}" route replace "$cidr" via "$via" dev "$dev" $onlink
            echo "pod-routes: $cidr via $via dev $dev$onlink"
        fi
    else
        if [ "$dry_run" = "1" ]; then
            echo "pod-routes: would replace $cidr dev $dev"
        else
            "${IP[@]}" route replace "$cidr" dev "$dev"
            echo "pod-routes: $cidr dev $dev"
        fi
    fi
    changed=$((changed + 1))
done

# Drop routes this rule wrote for peers that are gone or now live elsewhere.
removed=0
preserved_state=()
if [ -f "$state_file" ]; then
    while IFS='|' read -r cidr kind via dev; do
        [ -n "${cidr:-}" ] || continue
        [ -n "${desired[$cidr]+x}" ] && continue
        if [ -n "${skipped_cidrs[$cidr]+x}" ]; then
            echo "pod-routes: $cidr kept (peer unmeasured; not treated as gone)"
            preserved_state+=("$cidr|$kind|$via|$dev")
            continue
        fi
        if route_matches "$cidr" "$kind" "$via" "$dev"; then
            if [ "$dry_run" = "1" ]; then
                echo "pod-routes: would delete $cidr (peer gone)"
            else
                "${IP[@]}" route del "$cidr"
                echo "pod-routes: deleted $cidr (peer gone)"
            fi
            removed=$((removed + 1))
        else
            echo "pod-routes: $cidr is no longer ours; left alone"
        fi
    done < "$state_file"
fi

if [ "$dry_run" != "1" ]; then
    tmp="${state_file}.$$"
    declare -A written=()
    {
        for cidr in "${order[@]}"; do
            [ -n "${written[$cidr]+x}" ] && continue
            written["$cidr"]=1
            printf '%s|%s\n' "$cidr" "${desired[$cidr]}"
        done
        for line in "${preserved_state[@]}"; do
            printf '%s\n' "$line"
        done
    } > "$tmp"
    mv "$tmp" "$state_file"
fi

echo "pod-routes: local $local_name site $local_site ($local_ip); $(( ${#desired[@]} )) peers, $changed changed, $removed removed, $skipped skipped"
