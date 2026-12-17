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
#
# The one-overlay shape (`flannel-backend=none`, the pod-network-one-overlay
# spec) has no flannel.1. There the pod MTU is the tunnel MTU itself, with no
# VXLAN header; this rule keeps that single source in place.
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

# A size passes when *one* echo out of a single burst of this many returns. A
# frame over the path's MTU is dropped whole, so one reply proves the size got
# through; at a size that does not fit the reply count is still exactly zero.
# The burst only has to be long enough that random loss does not hide a reply:
# at 40% loss 8 probes miss with probability 0.4^8 = 0.07%, and at the 65% loss
# this fault report measured, 16 probes miss with probability 0.65^16 = 0.1%.
# The probes are sent in one `ping -c N` burst, not N serial one-second waits:
# a serial window over every peer and every binary-search step would exceed
# the timer's 300 s start budget on a lossy path.
# cap: fixed — 「超界整包被丢」是判据本身决定的；16 次只是把随机丢包从判据里排掉。
PROBE_ATTEMPTS="${PROBE_ATTEMPTS:-16}"

# A peer's published reading is only a reading of the path it saw. A host that
# stopped running this rule keeps yesterday's number on its Node object, and
# taking the cluster minimum over stale numbers would pin every host to a bound
# nobody measures any more. Three beats of the installer's 10-minute timer is
# the freshness window; a reading without a timestamp is treated as stale.
# cap: fixed — 3× 安装器的 10 分钟节拍。
CLUSTER_READING_MAX_AGE="${CLUSTER_READING_MAX_AGE:-1800}"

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

# With the one-overlay shape there is no flannel.1: the pod interface is sized
# directly from the tunnel, with no VXLAN header to subtract. Keep the same
# measured bound in both shapes, so the switch does not leave pods at the old
# size.
flannel_present=0
if "${IP[@]}" link show "$flannel_dev" >/dev/null 2>&1; then
    flannel_present=1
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

# The tunnel is the point-to-point device that carries the overlay. A host
# can carry other point-to-point devices (e.g. tailscale0); the overlay's
# tunnel is the one the kernel routes a peer's overlay IP through, not merely
# the first point-to-point device in link order.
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
        lo|flannel.*) continue ;;
    esac
    case " $p2p_devs " in
        *" $name "*) ;;
        *) p2p_devs="${p2p_devs:+$p2p_devs }$name" ;;
    esac
done < <("${IP[@]}" -o link show)
if [ -z "$p2p_devs" ]; then
    echo "flannel-mtu: no point-to-point tunnel on this host; the LAN size stands"
    exit 0
fi
tunnel="${TUNNEL_DEV:-}"
if [ -z "$tunnel" ]; then
    for peer in "${peers[@]}"; do
        dev="$("${IP[@]}" route get "$peer" 2>/dev/null | sed -n 's/.* dev \([^ ]*\).*/\1/p' | head -1 || true)"
        [ -n "$dev" ] || continue
        case " $p2p_devs " in
            *" $dev "*) tunnel="$dev"; break ;;
        esac
    done
fi
if [ -z "$tunnel" ]; then
    tunnel="${p2p_devs%% *}"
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
    local peer="$1" payload="$2"
    # One burst: at least one reply proves the size fits, and a whole-frame
    # drop yields zero replies. -W 1 bounds each probe; -i 0.2 is the smallest
    # interval an unprivileged run allows.
    "${PING[@]}" -M "do" -s "$payload" -c "$PROBE_ATTEMPTS" -i 0.2 -W 1 "$peer" >/dev/null 2>&1
}

largest_passing() { # <peer> <max payload> -> payload, empty when nothing passes
    local peer="$1" hi="$2" lo=$((PROBE_FLOOR - IPV4_ICMP_HEADER)) mid best=""
    # A converged or recovered path answers at its old ceiling immediately, so
    # the common case costs one burst instead of a full binary search. Only a
    # path that fails there needs the search below.
    passes "$peer" "$hi" && { printf '%s' "$hi"; return 0; }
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
node_name="${COGNEVA_NODE_NAME:-$(hostname)}"
now="$(date +%s)"
[ "${DRY_RUN:-0}" = "1" ] || \
    "${KUBECTL[@]}" annotate node "$node_name" "cogneva.io/tunnel-mtu=$inner" "cogneva.io/tunnel-mtu-at=$now" --overwrite >/dev/null 2>&1 || true
cluster_raw=""
if ! cluster_raw="$("${KUBECTL[@]}" get nodes -o jsonpath='{range .items[*]}{.metadata.annotations.cogneva\.io/tunnel-mtu}{"|"}{.metadata.annotations.cogneva\.io/tunnel-mtu-at}{"\n"}{end}' 2>/dev/null)"; then
    echo "flannel-mtu: cluster narrowest reading unreadable; the local reading stands" >&2
    cluster_raw=""
fi
cluster_inner="$(printf '%s\n' "$cluster_raw" | awk -F'|' -v now="$now" -v max_age="$CLUSTER_READING_MAX_AGE" '
    $1 ~ /^[0-9]+$/ && $2 ~ /^[0-9]+$/ && now - $2 <= max_age {
        if (min == "" || $1 < min) min = $1
    }
    END { print min }')"
case "${cluster_inner:-}" in
    ''|*[!0-9]*) ;;
    *) if [ "$cluster_inner" -lt "$inner" ]; then
           inner="$cluster_inner"
           narrowest="the cluster's narrowest reading"
       fi ;;
esac

if [ "$flannel_present" = 1 ]; then
    target_pod=$((inner - VXLAN_OVERHEAD))
else
    target_pod="$inner"
fi
[ "$target_pod" -ge "$PROBE_FLOOR" ] || {
    if [ "${DRY_RUN:-0}" != "1" ] && [ "$device_mtu" -lt "$ceiling" ]; then
        "${IP[@]}" link set dev "$tunnel" mtu "$device_mtu"
    fi
    echo "flannel-mtu: narrowest path ($narrowest) carries only $inner bytes; under the IPv4 minimum, leaving the bound as it is"
    exit 0
}

if [ "${DRY_RUN:-0}" = "1" ]; then
    if [ "$flannel_present" = 1 ]; then
        echo "flannel-mtu: would set $tunnel $device_mtu -> $inner, $flannel_dev -> $target_pod (narrowest path $narrowest carries $inner, minus VXLAN $VXLAN_OVERHEAD)"
    else
        echo "flannel-mtu: would set $tunnel $device_mtu -> $inner and pod eth0 -> $target_pod (narrowest path $narrowest carries $inner; no VXLAN)"
    fi
    exit 0
fi

[ "$device_mtu" -eq "$inner" ] || set_mtu "$tunnel" "$inner" "tunnel"

if [ "$flannel_present" = 1 ]; then
    current_flannel="$(link_mtu "$flannel_dev")"
    if [ -z "$current_flannel" ]; then
        echo "flannel-mtu: cannot read $flannel_dev MTU; leaving its MTU unchanged" >&2
    elif [ "$current_flannel" != "$target_pod" ]; then
        set_mtu "$flannel_dev" "$target_pod" "vxlan"
    fi
fi

# New pods take their interface size from the CNI subnet file, which k3s wrote
# at startup from the old bound; pods already running keep the size they were
# created with. Both are brought to the same measured bound so a frame crosses
# either way.
if [ "$flannel_present" = 1 ] && [ -f "$subnet_env" ]; then
    if ! grep -q "^FLANNEL_MTU=${target_pod}$" "$subnet_env"; then
        sed -i "/^FLANNEL_MTU=/d" "$subnet_env"
        printf 'FLANNEL_MTU=%s\n' "$target_pod" >> "$subnet_env"
        echo "flannel-mtu: $subnet_env FLANNEL_MTU -> $target_pod"
    fi
fi

# In the one-overlay shape new pods take their interface MTU from the bridge
# CNI config instead of a flannel subnet file. Keep that copy equal to the
# measured tunnel bound so a new pod does not start at the old size.
cni_conf="${POD_CNI_CONFLIST:-/etc/cni/net.d/10-cogneva-bridge.conflist}"
if [ "$flannel_present" = 0 ] && [ -f "$cni_conf" ]; then
    if ! grep -q "\"mtu\"[[:space:]]*:[[:space:]]*${target_pod}\([^0-9]\|$\)" "$cni_conf"; then
        sed -i -E "s/(\"mtu\"[[:space:]]*:[[:space:]]*)[0-9]+/\1${target_pod}/" "$cni_conf"
        echo "flannel-mtu: $cni_conf mtu -> $target_pod"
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
    [ "$current_pod" = "$target_pod" ] && continue
    "${NSENTER[@]}" -t "$pid" -n "${IP[@]}" link set dev eth0 mtu "$target_pod" 2>/dev/null \
        && echo "flannel-mtu: pod $id eth0 $current_pod -> $target_pod"
done <<< "$containers"

if [ "$flannel_present" = 1 ]; then
    echo "flannel-mtu: bound $target_pod (narrowest path $narrowest carries $inner, minus VXLAN $VXLAN_OVERHEAD)"
else
    echo "flannel-mtu: bound $target_pod (narrowest path $narrowest carries $inner; no VXLAN, pod MTU = tunnel MTU)"
fi
