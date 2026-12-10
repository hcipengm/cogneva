#!/usr/bin/env bash
# Keep flannel's VXLAN payload inside the cross-site tunnel.
#
# A pod packet that crosses sites leaves through flannel.1, is wrapped in a
# VXLAN header (50 bytes), and then has to fit through the EasyTier tunnel. K3s
# derives flannel's MTU from the interface it was told to use, so the three LAN
# servers -- whose flannel interface rides the physical LAN -- come up at the
# LAN's size, 50 bytes above what the tunnel can carry. The frame is dropped at
# the tunnel and the symptom is a connection that never answers, not a size
# error anybody sees.
#
# The bound is measured: the tunnel's own MTU minus the VXLAN header. VXLAN's
# 50 bytes are the protocol's, not this deployment's. Every node runs the same
# rule, so both ends of a path agree; an interface already at the target is left
# alone, which makes the timer a no-op on a healthy node.
#
# Only the flannel device is touched, and while it is up: taking it down flushes
# the node routes flannel installed, and bringing it back up does not put them
# back. `ip link set mtu` on a live device is atomic and keeps the routes.
set -euo pipefail

read -r -a IP <<< "${IP:-ip}"

# VXLAN's own header: 8 bytes of VXLAN + 14 Ethernet + 20 IPv4 + 8 UDP.
# cap: fixed — VXLAN 封装头的字节数，协议规定，不是本部署选的余量。环境变量
# 只是本仓脚本判据要求的形式（顶层裸数值一律红），正常部署不会去改它。
VXLAN_OVERHEAD="${VXLAN_OVERHEAD:-50}"

flannel_dev="${FLANNEL_DEV:-flannel.1}"

"${IP[@]}" link show "$flannel_dev" >/dev/null 2>&1 || {
    echo "flannel-mtu: no $flannel_dev on this host; nothing to bound"
    exit 0
}

# The tunnel is the point-to-point device that carries the overlay. `ip -o link`
# names it and `-d` carries the MTU; a host without one (a single-site cluster
# that never joined) has no cross-site path to protect and is left alone.
tunnel=""
tunnel_mtu=""
while read -r line; do
    name="${line#*: }"
    name="${name%%:*}"
    name="${name%%@*}"
    mtu="$(printf '%s\n' "$line" | sed -n 's/.* mtu \([0-9][0-9]*\).*/\1/p')"
    flags="$(printf '%s\n' "$line" | sed -n 's/.*<\([^>]*\)>.*/\1/p')"
    case "$flags" in
        *POINTOPOINT*) ;;
        *) continue ;;
    esac
    case "$name" in
        lo|flannel.*) continue ;;
    esac
    [ -n "$mtu" ] || continue
    tunnel="$name"
    tunnel_mtu="$mtu"
    break
done < <("${IP[@]}" -o link show)

if [ -z "$tunnel" ]; then
    echo "flannel-mtu: no point-to-point tunnel on this host; the LAN size stands"
    exit 0
fi

target=$((tunnel_mtu - VXLAN_OVERHEAD))
current="$("${IP[@]}" -o link show "$flannel_dev" | sed -n 's/.* mtu \([0-9][0-9]*\).*/\1/p')"
[ -n "$current" ] || { echo "flannel-mtu: cannot read $flannel_dev's MTU; left alone"; exit 0; }

if [ "$current" = "$target" ]; then
    echo "flannel-mtu: $flannel_dev is $target (tunnel $tunnel $tunnel_mtu - $VXLAN_OVERHEAD)"
    exit 0
fi

if [ "${DRY_RUN:-0}" = "1" ]; then
    echo "flannel-mtu: would set $flannel_dev from $current to $target (tunnel $tunnel $tunnel_mtu)"
    exit 0
fi

"${IP[@]}" link set dev "$flannel_dev" mtu "$target"
echo "flannel-mtu: $flannel_dev $current -> $target (tunnel $tunnel $tunnel_mtu - $VXLAN_OVERHEAD)"
