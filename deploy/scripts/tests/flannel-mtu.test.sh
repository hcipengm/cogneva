#!/usr/bin/env bash
# The MTU rule runs on a host, not against the chart: the test feeds it an
# interface table and judges the command it issues. A node whose flannel device
# already sits 50 bytes under the tunnel must be left alone, and a host with no
# tunnel must not invent a size.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/../ensure-flannel-mtu.sh"
fail() { echo "FAIL: $*"; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT
bin="${tmp}/bin"
mkdir -p "${bin}"

cat > "${bin}/ip" <<'SH'
#!/usr/bin/env bash
case "$*" in
    "-o link show")
        cat <<'OUT'
1: lo: <LOOPBACK,UP,LOWER_UP> mtu 65536 qdisc noqueue state UNKNOWN mode DEFAULT group default qlen 1000
2: eno1np2: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1500 qdisc mq state UP mode DEFAULT group default qlen 1000
3: easytier0: <POINTOPOINT,UP,LOWER_UP> mtu 1352 qdisc fq_codel state UNKNOWN mode DEFAULT group default qlen 500
4: flannel.1: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu 1450 qdisc noqueue state UNKNOWN mode DEFAULT group default
OUT
        ;;
    "-o link show flannel.1")
        printf '4: flannel.1: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu %s qdisc noqueue state UNKNOWN mode DEFAULT group default\n' "${FAKE_FLANNEL_MTU:-1450}"
        ;;
    "link show flannel.1")
        case "${FAKE_NO_FLANNEL:-0}" in
            1) exit 1 ;;
            *) printf '4: flannel.1: <BROADCAST,MULTICAST,UP,LOWER_UP> mtu %s\n' "${FAKE_FLANNEL_MTU:-1450}" ;;
        esac
        ;;
    "link set dev flannel.1 mtu"*)
        printf '%s\n' "$*" >>"${FAKE_LOG:?}"
        ;;
    *) exit 1 ;;
esac
SH
chmod +x "${bin}/ip"

export PATH="${bin}:${PATH}"
export FAKE_LOG="${tmp}/issued.log"
: >"${FAKE_LOG}"

bash "${script}" >"${tmp}/out.txt"
grep -q '1450 -> 1302' "${tmp}/out.txt" || fail "the tunnel bound was not applied: $(cat "${tmp}/out.txt")"
grep -q '^link set dev flannel.1 mtu 1302$' "${FAKE_LOG}" || fail "the MTU command was not issued"

# Already at the bound: no command, and the line says why.
: >"${FAKE_LOG}"
FAKE_FLANNEL_MTU=1302 bash "${script}" >"${tmp}/again.txt"
[ ! -s "${FAKE_LOG}" ] || fail "an interface already at the bound was written again"

# No flannel device: nothing to bound, and nothing invented.
: >"${FAKE_LOG}"
FAKE_NO_FLANNEL=1 FAKE_FLANNEL_MTU=1450 bash "${script}" >"${tmp}/none.txt"
grep -q 'no flannel.1' "${tmp}/none.txt" || fail "a host without flannel was not named"
[ ! -s "${FAKE_LOG}" ] || fail "a host without flannel had a command issued"

# Dry run decides the same thing and touches nothing.
: >"${FAKE_LOG}"
DRY_RUN=1 bash "${script}" >"${tmp}/dry.txt"
grep -q 'would set' "${tmp}/dry.txt" || fail "the dry run did not judge the change"
[ ! -s "${FAKE_LOG}" ] || fail "the dry run issued a command"

echo "flannel-mtu: ok"
