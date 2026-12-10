#!/usr/bin/env bash
# Keep every VXLAN payload inside what the cross-site path actually carries.
#
# A pod packet that crosses sites leaves through flannel.1, is wrapped in a
# VXLAN header (50 bytes), and then has to fit through the EasyTier tunnel.
# K3s derives flannel's MTU from the interface it was told to use, so the three
# LAN servers -- whose flannel interface rides the physical LAN -- come up at
# the LAN's size, far above what the tunnel can carry. The frame is dropped at
# the tunnel and the symptom is a connection that never answers, not a size
# error anybody sees.
#
# The bound is *measured, not configured*: the rule binary-searches the largest
# ICMP payload that comes back from each overlay peer, takes the smallest of
# those (the worst path any frame may have to cross), and derives every layer
# from it -- the tunnel device, flannel.1, the CNI subnet file new pods read,
# and the interfaces of pods already running. A path that shrinks shrinks the
# bound on the next run; one that grows raises it again, so no size is written
# down anywhere.
#
# Readings it prints name their source, so a path that is merely lossy and one
# that cannot carry the frame are told apart: a size "passes" only when an echo
# comes back, and silence at every size is reported as such instead of being
# mistaken for a small bound.
#
# Only live interfaces are touched: taking flannel.1 down flushes the node
# routes flannel installed, and `ip link set mtu` on a live device is atomic.
set -euo pipefail

read -r -a IP <<< "${IP:-ip}"
read -r -a PING <<< "${PING:-ping}"
read -r -a EASYTIER_CLI <<< "${EASYTIER_CLI:-easytier-cli}"
read -r -a CRICTL <<< "${CRICTL:-crictl}"
read -r -a NSENTER <<< "${NSENTER:-nsenter}"
read -r -a KUBECTL <<< "${KUBECTL:-kubectl}"

# VXLAN's own header: 8 bytes of VXLAN + 14 Ethernet + 20 IPv4 + 8 UDP.
# cap: fixed — VXLAN 封装头的字节数，协议规定，不是本部署选的余量。
VXLAN_OVERHEAD="${VXLAN_OVERHEAD:-50}"

# The IP packet size a `ping -s N` produces: 20-byte IPv4 + 8-byte ICMP.
# cap: fixed — RFC 791 / RFC 792 的头部长度。
IPV4_ICMP_HEADER="${IPV4_ICMP_HEADER:-28}"

# Probing starts at the IPv4 minimum reassembly buffer (RFC 791). The upper
# end is not a constant: it is the size the tunnel device had before this rule
# ever shrank it, remembered across runs so a path that recovers can raise the
# bound again without the daemon being restarted.
# cap: fixed — RFC 791 最小重组缓冲 576 字节。
PROBE_FLOOR="${PROBE_FLOOR:-576}"
ceiling_file="${FLANNEL_MTU_CEILING_FILE:-/run/cogneva-flannel-mtu.ceiling}"

# A size passes when one echo out of this many returns. A frame over the path's
# MTU is dropped whole, so a single reply proves the size got through; a lossy
# path may need more than one attempt before that proof arrives.
# cap: fixed — 「超界整包被丢」是判据本身决定的，不是采样偏好。
PROBE_ATTEMPTS="${PROBE_ATTEMPTS:-3}"

# The CLI that answers the peer table is not always on the service's PATH: on
# some hosts it lives next to the daemon that is already running. It is
# discovered from that process, not written down here.
if ! command -v "${EASYTIER_CLI[0]}" >/dev/null 2>&1; then
    for p in $(pgrep -f easytier-core 2>/dev/null || true); do
        exe="$(readlink "/proc/$p/exe" 2>/dev/null || true)"
        [ -n "$exe" ] || continue
        candidate="$(dirname "$exe")/easytier-cli"
        [ -x "$candidate" ] && { EASYTIER_CLI=("$candidate"); break; }
    done
fi

flannel_dev="${FLANNEL_DEV:-flannel.1}"
subnet_env="${FLANNEL_SUBNET_ENV:-/run/flannel/subnet.env}"

link_mtu() { # <dev>
    "${IP[@]}" -o link show "$1" 2>/dev/null | sed -n 's/.* mtu \([0-9][0-9]*\).*/\1/p'
}

set_mtu() { # <dev> <mtu> <what>
    local dev="$1" mtu="$2" what="$3"
    "${IP[@]}" link set dev "$dev" mtu "$mtu"
    echo "flannel-mtu: $what $dev -> $mtu"
}

if ! "${IP[@]}" link show "$flannel_dev" >/dev/null 2>&1; then
    echo "flannel-mtu: no $flannel_dev on this host; nothing to bound"
    exit 0
fi

# The tunnel is the point-to-point device that carries the overlay. A host
# without one (a single-site cluster that never joined) has no cross-site path
# to protect and is left alone.
tunnel=""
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
        lo|flannel.*) continue ;;
    esac
    tunnel="$name"
    break
done < <("${IP[@]}" -o link show)

if [ -z "$tunnel" ]; then
    echo "flannel-mtu: no point-to-point tunnel on this host; the LAN size stands"
    exit 0
fi

# Every overlay peer is a path a frame may have to cross; the bound is the
# smallest one that answers. The peer table is the tunnel's own view, so a peer
# that is down is simply absent rather than probed and misread.
peers=()
while read -r ip host; do
    [ -n "${ip:-}" ] && [ -n "${host:-}" ] || continue
    [ "$host" = "$(hostname)" ] && continue
    peers+=("${ip%%/*}")
done < <("${EASYTIER_CLI[@]}" peer 2>/dev/null | awk -F'|' '
    NF >= 3 {
        ip = $2; host = $3
        gsub(/^[ \t]+|[ \t]+$/, "", ip)
        gsub(/^[ \t]+|[ \t]+$/, "", host)
        if (ip ~ /^[0-9]+\.[0-9]+\.[0-9]+\.[0-9]+\/[0-9]+$/ && host != "" && host != "hostname")
            print ip, host
    }')

if [ "${#peers[@]}" -eq 0 ]; then
    echo "flannel-mtu: no overlay peer answers the peer table; leaving the bound as it is"
    exit 0
fi

# The upper end of the search is what the tunnel device carried before this rule
# narrowed it. It is remembered in a run-time file, not configured: the first
# run on a host records whatever EasyTier created, so raising the bound again
# after the path recovers never exceeds what the daemon was started to carry.
device_mtu="$(link_mtu "$tunnel")"
[ -n "$device_mtu" ] || { echo "flannel-mtu: cannot read $tunnel's MTU; left alone"; exit 0; }
ceiling="$device_mtu"
if [ -r "$ceiling_file" ]; then
    read -r saved < "$ceiling_file" || saved=""
    case "${saved:-}" in ''|*[!0-9]*) ;; *) [ "$saved" -gt "$ceiling" ] && ceiling="$saved" ;; esac
fi
if [ "$device_mtu" -gt "$ceiling" ]; then
    ceiling="$device_mtu"
fi
if [ "${DRY_RUN:-0}" != "1" ]; then
    printf '%s\n' "$ceiling" > "$ceiling_file" 2>/dev/null || true
    [ "$device_mtu" -lt "$ceiling" ] && "${IP[@]}" link set dev "$tunnel" mtu "$ceiling"
fi

passes() { # <peer> <payload>
    local peer="$1" payload="$2" i
    for ((i = 0; i < PROBE_ATTEMPTS; i++)); do
        "${PING[@]}" -M "do" -s "$payload" -c 1 -W 1 "$peer" >/dev/null 2>&1 && return 0
    done
    return 1
}

largest_passing() { # <peer> <max payload> -> payload, empty when nothing passes
    local peer="$1" hi="$2" lo=$((PROBE_FLOOR - IPV4_ICMP_HEADER)) mid best=""
    passes "$peer" "$lo" || return 0
    best="$lo"
    while [ "$lo" -le "$hi" ]; do
        mid=$(((lo + hi) / 2))
        if passes "$peer" "$mid"; then
            best="$mid"
            lo=$((mid + 1))
        else
            hi=$((mid - 1))
        fi
    done
    printf '%s' "$best"
}

inner=""
for peer in "${peers[@]}"; do
    payload="$(largest_passing "$peer" $((ceiling - IPV4_ICMP_HEADER)))"
    if [ -z "$payload" ]; then
        echo "flannel-mtu: $peer did not answer at the smallest probed size; skipping it"
        continue
    fi
    size=$((payload + IPV4_ICMP_HEADER))
    if [ -z "$inner" ] || [ "$size" -lt "$inner" ]; then
        inner="$size"
        narrowest="$peer"
    fi
done

if [ -z "$inner" ]; then
    if [ "${DRY_RUN:-0}" != "1" ] && [ "$device_mtu" -lt "$ceiling" ]; then
        "${IP[@]}" link set dev "$tunnel" mtu "$device_mtu"
    fi
    echo "flannel-mtu: no peer carried a frame at any probed size; the path is unreadable, leaving the bound as it is"
    exit 0
fi

# A host only sees its own round trips, and two hosts can read the same path
# differently when it is lossy. The bound a frame must obey is the cluster's
# narrowest reading, so each host publishes what it measured and everyone takes
# the smallest. A cluster that cannot be read leaves the local reading standing.
node_name="$(hostname)"
[ "${DRY_RUN:-0}" = "1" ] || \
    "${KUBECTL[@]}" annotate node "$node_name" "cogneva.io/tunnel-mtu=$inner" --overwrite >/dev/null 2>&1 || true
cluster_inner="$("${KUBECTL[@]}" get nodes -o jsonpath='{range .items[*]}{.metadata.annotations.cogneva\.io/tunnel-mtu}{"\n"}{end}' 2>/dev/null \
    | awk 'NF && $1 ~ /^[0-9]+$/ { if (min == "" || $1 < min) min = $1 } END { print min }')"
case "${cluster_inner:-}" in
    ''|*[!0-9]*) ;;
    *) if [ "$cluster_inner" -lt "$inner" ]; then
           inner="$cluster_inner"
           narrowest="the cluster's narrowest reading"
       fi ;;
esac

target_flannel=$((inner - VXLAN_OVERHEAD))
[ "$target_flannel" -ge "$PROBE_FLOOR" ] || {
    if [ "${DRY_RUN:-0}" != "1" ] && [ "$device_mtu" -lt "$ceiling" ]; then
        "${IP[@]}" link set dev "$tunnel" mtu "$device_mtu"
    fi
    echo "flannel-mtu: narrowest path ($narrowest) carries only $inner bytes; under the IPv4 minimum, leaving the bound as it is"
    exit 0
}

if [ "${DRY_RUN:-0}" = "1" ]; then
    echo "flannel-mtu: would set $tunnel $device_mtu -> $inner, $flannel_dev -> $target_flannel (narrowest path $narrowest carries $inner)"
    exit 0
fi

[ "$device_mtu" -eq "$inner" ] || set_mtu "$tunnel" "$inner" "tunnel"

current_flannel="$(link_mtu "$flannel_dev")"
if [ -n "$current_flannel" ] && [ "$current_flannel" != "$target_flannel" ]; then
    set_mtu "$flannel_dev" "$target_flannel" "vxlan"
fi

# New pods take their interface size from the CNI subnet file, which k3s wrote
# at startup from the old bound; pods already running keep the size they were
# created with. Both are brought to the same measured bound so a frame crosses
# either way.
if [ -f "$subnet_env" ]; then
    if ! grep -q "^FLANNEL_MTU=${target_flannel}$" "$subnet_env"; then
        sed -i "/^FLANNEL_MTU=/d" "$subnet_env"
        printf 'FLANNEL_MTU=%s\n' "$target_flannel" >> "$subnet_env"
        echo "flannel-mtu: $subnet_env FLANNEL_MTU -> $target_flannel"
    fi
fi

containers="$("${CRICTL[@]}" ps -q 2>/dev/null || true)"
host_net="$(readlink /proc/1/ns/net 2>/dev/null || true)"
while read -r id; do
    [ -n "${id:-}" ] || continue
    pid="$("${CRICTL[@]}" inspect --output go-template --template '{{.info.pid}}' "$id" 2>/dev/null || true)"
    case "${pid:-0}" in ''|0|*[!0-9]*) continue ;; esac
    # A host-network container shares the node's own namespace: its "eth0" is
    # the physical NIC, and setting it here would shrink the LAN itself.
    pod_net="$(readlink "/proc/$pid/ns/net" 2>/dev/null || true)"
    [ -n "$host_net" ] && [ "$host_net" = "$pod_net" ] && continue
    current_pod="$("${NSENTER[@]}" -t "$pid" -n "${IP[@]}" -o link show eth0 2>/dev/null | sed -n 's/.* mtu \([0-9][0-9]*\).*/\1/p' || true)"
    [ -n "$current_pod" ] || continue
    [ "$current_pod" = "$target_flannel" ] && continue
    "${NSENTER[@]}" -t "$pid" -n "${IP[@]}" link set dev eth0 mtu "$target_flannel" 2>/dev/null \
        && echo "flannel-mtu: pod $id eth0 $current_pod -> $target_flannel"
done <<< "$containers"

echo "flannel-mtu: bound $target_flannel (narrowest path $narrowest carries $inner, minus VXLAN $VXLAN_OVERHEAD)"
