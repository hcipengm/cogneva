#!/usr/bin/env bash
# lane: static
# deps: fake-kubectl
# The route publisher runs on a host, not against the chart. This gate feeds it
# a fake node list and a fake route table and judges the commands it issues.
#
# The properties it pins are the D2 ones: the next hop follows the node set,
# a repeat run writes nothing, a removed node's route is deleted, and a node
# whose pod CIDR is absent is reported instead of being read as zero.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/../ensure-pod-routes.sh"
fail() { echo "FAIL: $*"; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT
bin="${tmp}/bin"
mkdir -p "${bin}"

cat > "${bin}/kubectl" <<SH
#!/usr/bin/env bash
cat "${tmp}/nodes"
SH

cat > "${bin}/ip" <<SH
#!/usr/bin/env bash
set -euo pipefail
case "\$*" in
  "-o -4 addr show")
    echo "2: eth0    inet 192.0.2.10/24 brd 192.0.2.255 scope global eth0"
    ;;
  "-o link show")
    echo "2: eth0: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc fq_codel state UP mode DEFAULT group default qlen 1000"
    echo "3: tun0: <POINTOPOINT,NOARP,UP,LOWER_UP> mtu 1272 qdisc fq_codel state UNKNOWN mode DEFAULT group default qlen 1000"
    echo "4: tun9: <POINTOPOINT,NOARP,UP,LOWER_UP> mtu 1272 qdisc fq_codel state UNKNOWN mode DEFAULT group default qlen 1000"
    ;;
  "route get 192.0.2.20")
    echo "192.0.2.20 dev eth0 src 192.0.2.10 uid 0"
    ;;
  "route get 198.51.100.44")
    echo "198.51.100.44 dev tun9 src 10.0.0.1 uid 0"
    ;;
  "route get "*)
    echo "RTNETLINK answers: Network is unreachable" >&2
    exit 2
    ;;
  "route show "*)
    cidr="\${3}"
    grep "^\${cidr} " "${tmp}/routes" 2>/dev/null || true
    ;;
  "route replace "*)
    printf '%s\n' "\$*" >> "${tmp}/calls"
    shift 2
    cidr="\$1"; shift
    printf '%s %s\n' "\${cidr}" "\$*" >> "${tmp}/routes"
    ;;
  "route del "*)
    printf '%s\n' "\$*" >> "${tmp}/calls"
    cidr="\$3"
    grep -v "^\${cidr} " "${tmp}/routes" > "${tmp}/routes.new" || true
    mv "${tmp}/routes.new" "${tmp}/routes"
    ;;
  *)
    echo "fake ip: unhandled: \$*" >&2
    exit 1
    ;;
esac
SH
chmod +x "${bin}/kubectl" "${bin}/ip"

cat > "${tmp}/nodes" <<'OUT'
site-a|worker|worker|192.0.2.10|10.42.1.0/24
site-b|worker|worker|192.0.2.20|10.42.2.0/24
site-c||server|198.51.100.3|10.42.3.0/24
site-d|server|server|198.51.100.4|
OUT
: > "${tmp}/routes"
: > "${tmp}/calls"

env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state" \
    bash "${script}" > "${tmp}/out1"

grep -q '^10\.42\.2\.0/24 via 192\.0\.2\.20 dev eth0$' "${tmp}/routes" \
    || fail "same-site peer was not routed through its LAN address"
grep -q '^10\.42\.3\.0/24 via 198\.51\.100\.3 dev tun0 onlink$' "${tmp}/routes" \
    || fail "far-site peer was not routed via its InternalIP through the tunnel"
grep -q '10\.42\.4\.0/24' "${tmp}/routes" && fail "a node without a CIDR got a route"
grep -q 'site-d has no podCIDR' "${tmp}/out1" || fail "the missing CIDR was not reported"
want_one() { grep -q "$1" "${tmp}/calls" || fail "missing command: $1"; }
want_one 'route replace 10.42.2.0/24 via 192.0.2.20 dev eth0'
want_one 'route replace 10.42.3.0/24 via 198.51.100.3 dev tun0 onlink'
echo "OK: near via LAN, far via peer InternalIP on the tunnel, unmeasured node skipped"

# A second run over the same node set must not touch the table.
: > "${tmp}/calls"
env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state" \
    bash "${script}" > "${tmp}/out2"
[ ! -s "${tmp}/calls" ] || fail "a second run changed the route table: $(cat "${tmp}/calls")"
grep -q 'unchanged' "${tmp}/out2" || fail "a second run did not report the routes as unchanged"
echo "OK: a second run is a no-op"

# Device and next-hop tokens must match as whole fields: eth0.10 is not eth0,
# and 192.0.2.200 is not 192.0.2.20.
printf '10.42.2.0/24 via 192.0.2.200 dev eth0.10\n10.42.3.0/24 via 198.51.100.3 dev tun0 onlink\n' > "${tmp}/routes"
: > "${tmp}/calls"
env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state" \
    bash "${script}" > "${tmp}/out2b"
grep -q 'route replace 10.42.2.0/24 via 192.0.2.20 dev eth0' "${tmp}/calls" \
    || fail "a prefix-matching route was treated as the wanted route"
echo "OK: route matching compares whole tokens"

# A far peer's next hop is its InternalIP, not the tunnel device. Changing that
# address must replace the route, because the recursive next hop moved.
cat > "${tmp}/nodes" <<'OUT'
site-a|worker|worker|192.0.2.10|10.42.1.0/24
site-b|worker|worker|192.0.2.20|10.42.2.0/24
site-c||server|198.51.100.33|10.42.3.0/24
site-d|server|server|198.51.100.4|
OUT
: > "${tmp}/calls"
env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state" \
    bash "${script}" > "${tmp}/out3a"
grep -q '^10\.42\.3\.0/24 via 198\.51\.100\.33 dev tun0 onlink$' "${tmp}/routes" \
    || fail "the far route did not follow the peer's changed InternalIP"
grep -q 'route replace 10.42.3.0/24 via 198.51.100.33 dev tun0 onlink' "${tmp}/calls" \
    || fail "the far route was not replaced when the next hop changed"
echo "OK: a far next hop follows the peer InternalIP"

# A far peer without an InternalIP has no next hop: report and skip, never
# fall back to a bare tunnel device.
cat > "${tmp}/nodes" <<'OUT'
site-a|worker|worker|192.0.2.10|10.42.1.0/24
site-e|server|server||10.42.5.0/24
OUT
: > "${tmp}/calls"
env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state" \
    bash "${script}" > "${tmp}/out3b"
grep -q '10\.42\.5\.0/24' "${tmp}/routes" && fail "an addressless far peer got a route"
grep -q 'site-e has no InternalIP' "${tmp}/out3b" || fail "the missing InternalIP was not reported"
echo "OK: an addressless far peer is skipped"

# Changing a peer's site must move its next hop to the tunnel.
cat > "${tmp}/nodes" <<'OUT'
site-a|worker|worker|192.0.2.10|10.42.1.0/24
site-b|server|server|192.0.2.20|10.42.2.0/24
site-c||server|198.51.100.3|10.42.3.0/24
site-d|server|server|198.51.100.4|
OUT
: > "${tmp}/calls"
env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state" \
    bash "${script}" > "${tmp}/out3"
grep -q '^10\.42\.2\.0/24 via 192\.0\.2\.20 dev tun0 onlink$' "${tmp}/routes" \
    || fail "a peer that moved sites stayed on the LAN next hop"
grep -q 'route replace 10.42.2.0/24 via 192.0.2.20 dev tun0 onlink' "${tmp}/calls" \
    || fail "the moved peer's route was not replaced"
echo "OK: a site change moves the next hop"

# Removing a peer must delete only the route this rule wrote.
cat > "${tmp}/nodes" <<'OUT'
site-a|worker|worker|192.0.2.10|10.42.1.0/24
site-b|server|server|192.0.2.20|10.42.2.0/24
OUT
: > "${tmp}/calls"
env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state" \
    bash "${script}" > "${tmp}/out4"
grep -q 'route del 10.42.3.0/24' "${tmp}/calls" \
    || fail "the removed peer's route was not deleted"
grep -q '^10\.42\.3\.0/24' "${tmp}/routes" && fail "the removed peer's route is still there"
echo "OK: a removed peer's route is deleted"

# A peer whose reading is temporarily missing must not be treated as gone:
# its route and state entry stay until a later readable node set decides.
cat > "${tmp}/nodes" <<'OUT'
site-a|worker|worker|192.0.2.10|10.42.1.0/24
site-b|worker|worker|192.0.2.20|10.42.2.0/24
site-c||server|198.51.100.3|10.42.3.0/24
OUT
: > "${tmp}/routes"
: > "${tmp}/calls"
rm -f "${tmp}/state-skip"
env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state-skip" \
    bash "${script}" > "${tmp}/out-skip1"
cat > "${tmp}/nodes" <<'OUT'
site-a|worker|worker|192.0.2.10|10.42.1.0/24
site-c|||198.51.100.3|10.42.3.0/24
OUT
: > "${tmp}/calls"
env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state-skip" \
    bash "${script}" > "${tmp}/out-skip2"
grep -q '^10\.42\.3\.0/24 via 198\.51\.100\.3 dev tun0 onlink$' "${tmp}/routes" \
    || fail "a skipped unmeasured peer's route was removed"
grep -q 'route del 10.42.3.0/24' "${tmp}/calls" \
    && fail "a skipped unmeasured peer was deleted like a removed node"
grep -q 'route del 10.42.2.0/24' "${tmp}/calls" \
    || fail "a genuinely removed peer was not deleted"
grep -q '^10\.42\.3\.0/24' "${tmp}/state-skip" \
    || fail "the skipped peer's state entry was dropped"
echo "OK: an unmeasured peer is preserved, not deleted like a removed node"

# A host that cannot find itself in the node list must not guess a site.
cat > "${tmp}/nodes" <<'OUT'
site-b|worker|worker|192.0.2.20|10.42.2.0/24
OUT
if env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state" \
    bash "${script}" > "${tmp}/out5" 2>&1; then
    fail "a host absent from the node list must fail closed"
fi
grep -q 'not in the node list' "${tmp}/out5" || fail "the missing local node was not named"
echo "OK: an unreadable local node fails closed"

# The physical site label (cogneva.io/site) is what separates LAN peers from
# tunnel peers. The role label (cogneva.site) can put workers in different
# physical sites on the same role; routing must follow the physical site.
cat > "${tmp}/nodes" <<'OUT'
site-a|home|worker|192.0.2.10|10.42.1.0/24
site-b|home|worker|192.0.2.20|10.42.2.0/24
site-c|cloud|worker|198.51.100.3|10.42.3.0/24
OUT
: > "${tmp}/routes"
: > "${tmp}/calls"
rm -f "${tmp}/state-phys"
env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state-phys" \
    bash "${script}" > "${tmp}/out-phys"
grep -q '^10\.42\.2\.0/24 via 192\.0\.2\.20 dev eth0$' "${tmp}/routes" \
    || fail "a same-physical-site peer with the same role was not routed over the LAN"
grep -q '^10\.42\.3\.0/24 via 198\.51\.100\.3 dev tun0 onlink$' "${tmp}/routes" \
    || fail "a different-physical-site peer sharing the role was routed as a LAN peer"
echo "OK: the physical site label decides near vs far peers"

# A host can carry more than one point-to-point device. The tunnel for a far
# peer is the device the kernel reaches that peer's InternalIP through, not
# whichever point-to-point device happens to come first.
cat > "${tmp}/nodes" <<'OUT'
site-a|home|worker|192.0.2.10|10.42.1.0/24
site-c|cloud|worker|198.51.100.44|10.42.3.0/24
OUT
: > "${tmp}/routes"
: > "${tmp}/calls"
rm -f "${tmp}/state-tun"
env PATH="${bin}:${PATH}" STATE_FILE="${tmp}/state-tun" \
    bash "${script}" > "${tmp}/out-tun"
grep -q '^10\.42\.3\.0/24 via 198\.51\.100\.44 dev tun9 onlink$' "${tmp}/routes" \
    || fail "a far peer was not routed through the device carrying its InternalIP"
echo "OK: a far peer uses the device carrying its InternalIP"

# The installer must refuse a host still on VXLAN: flannel already owns that
# table, and a second writer would be a silent conflict.
printf 'flannel-backend: vxlan\n' > "${tmp}/k3s.yaml"
if COGNEVA_K3S_CONFIG="${tmp}/k3s.yaml" bash "${here}/../install-pod-routes.sh" \
    > "${tmp}/install.txt" 2>&1; then
    fail "the installer accepted a VXLAN host"
fi
grep -q 'flannel-backend: none' "${tmp}/install.txt" \
    || fail "the installer did not name the required backend"
echo "OK: the installer refuses a VXLAN host"

# A none-shaped host without a readable kubeconfig must not install a timer
# that would fail on every beat.
printf 'flannel-backend: none\n' > "${tmp}/k3s.yaml"
if COGNEVA_K3S_CONFIG="${tmp}/k3s.yaml" COGNEVA_KUBECONFIG="${tmp}/missing.yaml" \
    bash "${here}/../install-pod-routes.sh" > "${tmp}/install2.txt" 2>&1; then
    fail "the installer accepted a host with no kubeconfig"
fi
grep -q 'no readable kubeconfig' "${tmp}/install2.txt" \
    || fail "the installer did not name the missing kubeconfig"
echo "OK: the installer refuses a host with no kubeconfig"

echo "pod-routes: ok"
