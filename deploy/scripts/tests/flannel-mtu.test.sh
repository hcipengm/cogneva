#!/usr/bin/env bash
# lane: static
# deps: fake-kubectl
# The MTU rule runs on a host, not against the chart: the test feeds it an
# interface table, a peer table and a path with a known capacity, and judges
# the sizes it derives. The point of the rule is that no size is written in it:
# moving the path moves the bound, at every layer that has to agree with it.
# red-case: 把接口表、对端表或路径容量改一处 → 推导出的尺寸必须随之变（不变就说明尺寸被写死）
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/../ensure-flannel-mtu.sh"
fail() { echo "FAIL: $*"; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT
bin="${tmp}/bin"
mkdir -p "${bin}" "${tmp}/pods"

cat > "${bin}/ip" <<'SH'
#!/usr/bin/env bash
links="${FAKE_LINKS:?}"
log="${FAKE_LOG:?}"
mtu_of() { awk -v n="$1" '$1 == n { print $3 }' "$links"; }
flags_of() { awk -v n="$1" '$1 == n { print $2 }' "$links"; }
set_of() { awk -v n="$1" -v m="$2" -v f="$3" 'BEGIN{print n, f, m}' ; }
case "$1" in
    route)
        if [ "${2:-}" = "get" ] && [ -n "${3:-}" ]; then
            echo "$3 dev easytier0 src 10.0.0.10 uid 0"
            exit 0
        fi
        exit 1
        ;;
    -o)
        shift
        [ "$1" = link ] && shift
        [ "$1" = show ] && shift
        dev="${1:-}"
        if [ -n "$dev" ] && [ "$dev" = "eth0" ]; then
            f="${FAKE_POD_DIR:?}/pod-${FAKE_POD:?}"
            [ -f "$f" ] || { echo "no such device eth0" >&2; exit 1; }
            printf '2: eth0@if9: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu %s qdisc noqueue state UP\n' "$(cat "$f")"
            exit 0
        fi
        if [ -n "$dev" ]; then
            m="$(mtu_of "$dev")" || true
            [ -n "$m" ] || { echo "no such device $dev" >&2; exit 1; }
            printf '4: %s: <%s> mtu %s qdisc noqueue state UNKNOWN\n' "$dev" "$(flags_of "$dev")" "$m"
            exit 0
        fi
        awk '{ printf "%d: %s: <%s> mtu %s qdisc noqueue state UNKNOWN\n", NR, $1, $2, $3 }' "$links"
        ;;
    link)
        case "${2:-} ${3:-}" in
            "show "*)
                dev="${3#show }"
                if [ "$dev" = "eth0" ]; then
                    f="${FAKE_POD_DIR:?}/pod-${FAKE_POD:?}"
                    [ -f "$f" ] || exit 1
                    printf '2: eth0@if9: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu %s\n' "$(cat "$f")"
                    exit 0
                fi
                m="$(mtu_of "$dev")" || true
                [ -n "$m" ] || exit 1
                printf '4: %s: <%s> mtu %s\n' "$dev" "$(flags_of "$dev")" "$m"
                ;;
            "set dev"*)
                dev="$4"
                [ "$5" = "mtu" ] || exit 1
                new="$6"
                if [ "$dev" = "eth0" ]; then
                    printf '%s\n' "$new" > "${FAKE_POD_DIR:?}/pod-${FAKE_POD:?}"
                    printf 'pod %s eth0 mtu %s\n' "$FAKE_POD" "$new" >> "$log"
                    exit 0
                fi
                grep -q "^$dev " "$links" || exit 1
                awk -v n="$dev" -v m="$new" -v f="$(flags_of "$dev")" '$1 == n { $1=n; $2=f; $3=m } { print }' "$links" > "$links.next"
                mv "$links.next" "$links"
                printf 'link set dev %s mtu %s\n' "$dev" "$new" >> "$log"
                ;;
            *) exit 1 ;;
        esac
        ;;
    *) exit 1 ;;
esac
SH
chmod +x "${bin}/ip"

cat > "${bin}/ping" <<'SH'
#!/usr/bin/env bash
size=""
peer=""
count=1
while [ $# -gt 0 ]; do
    case "$1" in
        -s) size="$2"; shift 2 ;;
        -c) count="$2"; shift 2 ;;
        -W|-i) shift 2 ;;
        -M) shift 2 ;;
        *) peer="$1"; shift ;;
    esac
done
cap="$(cat "${FAKE_PATH:?}")"
n0="$(wc -l < "${FAKE_PING_LOG:?}")"
for ((k = 1; k <= count; k++)); do
    printf '%s %s\n' "$peer" "$size" >> "${FAKE_PING_LOG:?}"
done
if [ "${FAKE_FLAKY:-0}" = "1" ]; then
    for ((k = 1; k <= count; k++)); do
        if [ $(( (n0 + k - 1) % 16 )) -eq 5 ] && [ $((size + 28)) -le "$cap" ]; then
            exit 0
        fi
    done
    exit 1
fi
[ $((size + 28)) -le "$cap" ]
SH
chmod +x "${bin}/ping"

cat > "${bin}/easytier-cli" <<'SH'
#!/usr/bin/env bash
case "$1" in
    peer)
        [ "${FAKE_NO_PEERS:-0}" = "1" ] && exit 0
        cat <<'OUT'
| ipv4            | hostname    | cost  | lat(ms) |
|-----------------|-------------|-------|---------|
| 198.51.100.1/24 | cogneva     | Local | -       |
|                 | PublicSrv   | p2p   | 12.20   |
| 198.51.100.4/24 | host-a       | p2p   | 24.00   |
| 198.51.100.2/24 | host-c       | p2p   | 26.00   |
OUT
        ;;
    *) exit 1 ;;
esac
SH
chmod +x "${bin}/easytier-cli"

cat > "${bin}/kubectl" <<'SH'
#!/usr/bin/env bash
case "$1" in
    annotate)
        printf '%s\n' "$*" >> "${FAKE_KUBECTL_LOG:?}"
        ;;
    get)
        if [ -n "${FAKE_KUBECTL_GET_FAIL:-}" ]; then exit 1; fi
        cat "${FAKE_CLUSTER_READING:?}" 2>/dev/null || true
        ;;
    *) exit 1 ;;
esac
SH
chmod +x "${bin}/kubectl"

cat > "${bin}/crictl" <<'SH'
#!/usr/bin/env bash
case "$1" in
    ps) printf 'aaa\nbbb\n' ;;
    inspect)
        case "${@: -1}" in
            aaa) echo 4001 ;;
            bbb) echo 4002 ;;
            *) exit 1 ;;
        esac
        ;;
    *) exit 1 ;;
esac
SH
chmod +x "${bin}/crictl"

cat > "${bin}/nsenter" <<'SH'
#!/usr/bin/env bash
pid=""
while [ $# -gt 0 ]; do
    case "$1" in
        -t) pid="$2"; shift 2 ;;
        -n) shift; break ;;
        *) shift ;;
    esac
done
[ "${1:-}" = "ip" ] && shift
FAKE_POD="$pid" exec "${FAKE_IP:?}" "$@"
SH
chmod +x "${bin}/nsenter"

cat > "${tmp}/links" <<'OUT'
lo LOOPBACK,UP 65536
eno1np2 BROADCAST,MULTICAST,UP 1500
tailscale0 POINTOPOINT,UP 1280
easytier0 POINTOPOINT,UP 1272
flannel.1 BROADCAST,MULTICAST,UP 1302
OUT

export PATH="${bin}:${PATH}"
export FAKE_LINKS="${tmp}/links"
export FAKE_LOG="${tmp}/issued.log"
export FAKE_PING_LOG="${tmp}/ping.log"
export FAKE_PATH="${tmp}/path"
export FAKE_POD_DIR="${tmp}/pods"
export FAKE_IP="${bin}/ip"
export FAKE_KUBECTL_LOG="${tmp}/kubectl.log"
export FAKE_CLUSTER_READING="${tmp}/cluster-reading"
: > "${FAKE_KUBECTL_LOG}"
: > "${FAKE_CLUSTER_READING}"
export FLANNEL_MTU_CEILING_FILE="${tmp}/ceiling"
export FLANNEL_SUBNET_ENV="${tmp}/subnet.env"
export POD_CNI_CONFLIST="${tmp}/no-bridge.conflist"
printf 'FLANNEL_NETWORK=10.42.0.0/16\nFLANNEL_SUBNET=10.42.3.1/24\nFLANNEL_MTU=1302\nFLANNEL_IPMASQ=true\n' > "${FLANNEL_SUBNET_ENV}"

flannel_mtu() { awk '$1 == "flannel.1" { print $3 }' "${FAKE_LINKS}"; }
tunnel_mtu() { awk '$1 == "easytier0" { print $3 }' "${FAKE_LINKS}"; }
other_tunnel_mtu() { awk '$1 == "tailscale0" { print $3 }' "${FAKE_LINKS}"; }
issues() { grep -c "^link set dev $1" "${FAKE_LOG}" 2>/dev/null || true; }

# The path carries 1240-byte IP packets. The rule must find that, not a number
# of its own: tunnel to 1240, flannel 50 under it, CNI file and running pods
# the same as flannel.
echo 1240 > "${FAKE_PATH}"
: > "${FAKE_LOG}"
printf '1302\n' > "${FAKE_POD_DIR}/pod-4001"
printf '1302\n' > "${FAKE_POD_DIR}/pod-4002"
bash "${script}" > "${tmp}/out1.txt"
[ "$(tunnel_mtu)" = "1240" ] || fail "tunnel not set from the measured path: $(cat "${tmp}/out1.txt")"
[ "$(other_tunnel_mtu)" = "1280" ] || fail "a different point-to-point device was resized instead of the overlay tunnel: $(cat "${tmp}/out1.txt")"
[ "$(flannel_mtu)" = "1190" ] || fail "flannel not 50 under the measured path: $(cat "${tmp}/out1.txt")"
grep -q '^FLANNEL_MTU=1190$' "${FLANNEL_SUBNET_ENV}" || fail "the CNI subnet file kept the old bound"
[ "$(cat "${FAKE_POD_DIR}/pod-4001")" = "1190" ] || fail "a running pod's interface kept the old bound"
[ "$(cat "${FAKE_POD_DIR}/pod-4002")" = "1190" ] || fail "a running pod's interface kept the old bound"
grep -q "annotate node .*cogneva.io/tunnel-mtu=1240" "${FAKE_KUBECTL_LOG}" || fail "the measured value was not published for the other hosts"
echo "OK: the bound is measured from the narrowest path"

# The same host, a narrower path: every layer follows it. This is the derived
# value test -- change the input, the published numbers move with it.
echo 1200 > "${FAKE_PATH}"
: > "${FAKE_LOG}"
bash "${script}" > "${tmp}/out2.txt"
[ "$(tunnel_mtu)" = "1200" ] || fail "tunnel did not follow the narrower path: $(cat "${tmp}/out2.txt")"
[ "$(flannel_mtu)" = "1150" ] || fail "flannel did not follow the narrower path: $(cat "${tmp}/out2.txt")"
grep -q '^FLANNEL_MTU=1150$' "${FLANNEL_SUBNET_ENV}" || fail "the CNI file did not follow the narrower path"
[ "$(cat "${FAKE_POD_DIR}/pod-4001")" = "1150" ] || fail "a pod did not follow the narrower path"
echo "OK: a narrower path moves every layer that has to agree with it"

# A wider path again: the remembered ceiling lets the bound grow back, but
# never past what the tunnel device was created with.
echo 1450 > "${FAKE_PATH}"
: > "${FAKE_LOG}"
bash "${script}" > "${tmp}/out3.txt"
[ "$(tunnel_mtu)" = "1272" ] || fail "the bound grew past the tunnel's own size: $(cat "${tmp}/out3.txt")"
[ "$(flannel_mtu)" = "1222" ] || fail "flannel is not 50 under the tunnel ceiling: $(cat "${tmp}/out3.txt")"
echo "OK: a recovered path raises the bound only up to the tunnel's own size"

# Nothing changed is nothing rewritten at the layers below the tunnel device;
# the device itself is re-probed by raising and re-applying, which is bounded.
: > "${FAKE_LOG}"
bash "${script}" > /dev/null
[ "$(issues flannel.1)" = "0" ] || fail "flannel was rewritten though the bound did not move"
echo "OK: a converged host is a no-op below the tunnel device"

# No peer in the peer table: the rule cannot read a path and says so.
echo 1240 > "${FAKE_PATH}"
: > "${FAKE_LOG}"
FAKE_NO_PEERS=1 bash "${script}" > "${tmp}/nopeers.txt"
grep -q 'no overlay peer' "${tmp}/nopeers.txt" || fail "an unreadable peer table was not named"
[ "$(issues flannel.1)" = "0" ] || fail "an unreadable peer table still rewrote the bound"
echo "OK: no peers means no measurement and no change"

# A path that cannot carry even the IPv4 minimum: leave the bound alone, and
# say that the path -- not the bound -- is the thing that is wrong.
echo 400 > "${FAKE_PATH}"
: > "${FAKE_LOG}"
bash "${script}" > "${tmp}/narrow.txt"
grep -q 'did not answer at the smallest probed size\|no peer carried a frame' "${tmp}/narrow.txt" || fail "an unusable path was not named"
[ "$(issues flannel.1)" = "0" ] || fail "an unusable path still rewrote the bound"
echo "OK: an unusable path changes nothing"

# No flannel device (the one-overlay shape): the tunnel MTU is the pod MTU,
# with no VXLAN subtraction, and no flannel device is invented.
echo 1240 > "${FAKE_PATH}"
printf '1302\n' > "${FAKE_POD_DIR}/pod-4001"
printf '1302\n' > "${FAKE_POD_DIR}/pod-4002"
: > "${FAKE_LOG}"
FLANNEL_DEV=flannel.9 bash "${script}" > "${tmp}/none.txt"
grep -q 'no VXLAN' "${tmp}/none.txt" || fail "the one-overlay branch was not named"
[ "$(tunnel_mtu)" = "1240" ] || fail "the one-overlay tunnel did not take the measured path"
[ "$(cat "${FAKE_POD_DIR}/pod-4001")" = "1240" ] || fail "a pod did not take the tunnel MTU directly"
if grep -q 'flannel.9' "${FAKE_LOG}"; then
    fail "a host without flannel still had a flannel command issued"
fi
echo "OK: without flannel the pod MTU is the tunnel MTU"

# The bridge CNI config is the copy new pods read; in the one-overlay shape it
# must follow the measured bound too, or a new pod starts at the old size.
echo 1240 > "${FAKE_PATH}"
printf '{\n  "name": "cbr0",\n  "mtu": 1302\n}\n' > "${tmp}/cni.conflist"
: > "${FAKE_LOG}"
FLANNEL_DEV=flannel.9 POD_CNI_CONFLIST="${tmp}/cni.conflist" \
    bash "${script}" > "${tmp}/cni.txt"
grep -q '"mtu": 1240' "${tmp}/cni.conflist" \
    || fail "the bridge CNI config did not follow the measured bound: $(cat "${tmp}/cni.txt")"
echo "OK: the bridge CNI config follows the measured bound"

# Dry run decides the same thing and touches nothing.
echo 1240 > "${FAKE_PATH}"
: > "${FAKE_LOG}"
DRY_RUN=1 bash "${script}" > "${tmp}/dry.txt"
grep -q 'would set' "${tmp}/dry.txt" || fail "the dry run did not judge the change"
[ ! -s "${FAKE_LOG}" ] || fail "the dry run issued a command"

# Another host read the same path narrower. The cluster's smallest reading wins
# over this host's own: frames leave here and land there, so the bound they must
# obey is the one the landing side measured.
echo 1240 > "${FAKE_PATH}"
printf '1150|%s\n1240|%s\n' "$(date +%s)" "$(date +%s)" > "${FAKE_CLUSTER_READING}"
: > "${FAKE_LOG}"
bash "${script}" > "${tmp}/cluster.txt"
[ "$(flannel_mtu)" = "1100" ] || fail "a narrower reading elsewhere did not bound this host: $(cat "${tmp}/cluster.txt")"
echo "OK: the cluster's narrowest reading bounds every host"

# A stale reading from a host that stopped running the rule must not pin the
# cluster: only fresh readings bound this host.
echo 1240 > "${FAKE_PATH}"
old="$(( $(date +%s) - 7200 ))"
printf '900|%s\n' "$old" > "${FAKE_CLUSTER_READING}"
: > "${FAKE_LOG}"
bash "${script}" > "${tmp}/stale.txt"
[ "$(flannel_mtu)" = "1190" ] || fail "a stale cluster reading still bounded this host: $(cat "${tmp}/stale.txt")"
echo "OK: a stale cluster reading is ignored"

# An unreadable cluster annotation set leaves the local bound standing and says
# so, rather than silently looking like a cluster with no fresh readings.
echo 1240 > "${FAKE_PATH}"
: > "${FAKE_CLUSTER_READING}"
: > "${FAKE_LOG}"
FAKE_KUBECTL_GET_FAIL=1 bash "${script}" > "${tmp}/cluster-fail.txt" 2> "${tmp}/cluster-fail.err"
grep -q 'cluster narrowest reading unreadable' "${tmp}/cluster-fail.err" \
    || fail "an unreadable cluster reading left no trace"
[ "$(flannel_mtu)" = "1190" ] \
    || fail "the local bound did not stand when the cluster reading failed: $(cat "${tmp}/cluster-fail.txt")"
echo "OK: an unreadable cluster reading is named and the local bound stands"

# A lossy path that still carries the frame must not be read as a small MTU.
# The fake path loses 15 of every 16 probes regardless of size; a size that
# fits still proves itself within the attempt window, while a size that does not
# fit never returns. The old 3-attempt rule shrank this path on loss alone.
echo 900 > "${FAKE_PATH}"
: > "${FAKE_CLUSTER_READING}"
: > "${FAKE_LOG}"
FAKE_FLAKY=1 bash "${script}" > "${tmp}/flaky.txt"
[ "$(tunnel_mtu)" = "900" ] || fail "a lossy path was misread as a smaller MTU: $(cat "${tmp}/flaky.txt")"
[ "$(flannel_mtu)" = "850" ] || fail "flannel did not follow the lossy path's true size: $(cat "${tmp}/flaky.txt")"
echo "OK: packet loss alone does not shrink the bound"

# The installed timer must be able to publish and read the cluster-wide
# narrowest bound. The installer passes the kubeconfig when it is readable and
# says so when it is not, instead of silently relying on a default path.
: > "${tmp}/kube.yaml"
XDG_CONFIG_HOME="${tmp}/xdg" HOME="${tmp}" COGNEVA_KUBECONFIG="${tmp}/kube.yaml" \
    COGNEVA_INSTALL_RENDER_ONLY=1 bash "${here}/../install-flannel-mtu.sh" >/dev/null
grep -q "Environment=KUBECONFIG=${tmp}/kube.yaml" \
    "${tmp}/xdg/systemd/user/cogneva-flannel-mtu.service" \
    || fail "the installed timer did not receive the readable kubeconfig"
XDG_CONFIG_HOME="${tmp}/xdg2" HOME="${tmp}" COGNEVA_KUBECONFIG="${tmp}/missing-kube.yaml" \
    COGNEVA_INSTALL_RENDER_ONLY=1 bash "${here}/../install-flannel-mtu.sh" >/dev/null
grep -q "no readable kubeconfig" \
    "${tmp}/xdg2/systemd/user/cogneva-flannel-mtu.service" \
    || fail "an unreadable kubeconfig was not named in the service unit"
echo "OK: the installed timer receives the readable kubeconfig"

echo "flannel-mtu: ok"
