#!/usr/bin/env bash
# lane: static
# deps: fake-kubectl
# The script runs on a host, not against the chart: the gate feeds it fake
# kubectl/easytier-cli/bridge binaries and judges the commands it issues. A
# node whose InternalIP is already the overlay IP, one without a peer, and a
# host with no flannel device must all stay untouched.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/../ensure-flannel-vtep-overlay.sh"
fail() { echo "FAIL: $*"; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT
bin="${tmp}/bin"
mkdir -p "${bin}"

cat > "${bin}/kubectl" <<'SH'
#!/usr/bin/env bash
cat <<'OUT'
host-a 192.0.2.34 {"VNI":1,"VtepMAC":"1a:c0:bb:71:b1:2e"}
host-b 192.0.2.78 {"VNI":1,"VtepMAC":"02:35:64:e3:bf:ae"}
host-c 198.51.100.3 {"VNI":1,"VtepMAC":"62:64:ee:5b:6d:08"}
host-d 192.0.2.99 {"VNI":1,"VtepMAC":"aa:bb:cc:dd:ee:ff"}
OUT
SH

cat > "${bin}/easytier-cli" <<'SH'
#!/usr/bin/env bash
cat <<'OUT'
| ipv4            | hostname                  | cost     | lat(ms) |
|-----------------|---------------------------|----------|---------|
| 198.51.100.1/24 | cogneva                   | Local    | -       |
| 198.51.100.6/24 | host-b                     | p2p      | 29.50   |
| 198.51.100.3/24 | host-c                     | p2p      | 19.00   |
| 198.51.100.4/24 | host-a                     | relay(2) | 26.00   |
OUT
SH

# host-c is already at its overlay IP; host-d has no EasyTier peer. Only host-a
# and host-b must be rewritten.
cat > "${bin}/bridge" <<SH
#!/usr/bin/env bash
case "\$1" in
  link) exit 0 ;;
  fdb)
    if [ "\${2:-}" = show ]; then
      cat "${tmp}/fdb"
    else
      printf '%s\n' "\$*" >> "${tmp}/calls"
    fi
    ;;
  *) exit 1 ;;
esac
SH
chmod +x "${bin}/kubectl" "${bin}/easytier-cli" "${bin}/bridge"

cat > "${tmp}/fdb" <<'OUT'
02:35:64:e3:bf:ae dst 192.0.2.78 self permanent
62:64:ee:5b:6d:08 dst 198.51.100.3 self permanent
1a:c0:bb:71:b1:2e dst 192.0.2.34 self permanent
aa:bb:cc:dd:ee:ff dst 192.0.2.99 self permanent
OUT
: > "${tmp}/calls"

PATH="${bin}:${PATH}" bash "${script}" >/dev/null

want_one() {
  grep -q "$1" "${tmp}/calls" || fail "missing fdb replace: $1"
}
want_one 'fdb replace 02:35:64:e3:bf:ae dst 198.51.100.6 dev flannel.1 self permanent'
want_one 'fdb replace 1a:c0:bb:71:b1:2e dst 198.51.100.4 dev flannel.1 self permanent'
if grep -q '62:64:ee:5b:6d:08' "${tmp}/calls"; then
  fail "a node already at its overlay IP must not be rewritten"
fi
if grep -q 'aa:bb:cc:dd:ee:ff' "${tmp}/calls"; then
  fail "a node without an EasyTier peer must not be rewritten"
fi
echo "OK: remote nodes point at their overlay IPs, others are left alone"

# Running it again over the rewritten table is a no-op.
cat > "${tmp}/fdb" <<'OUT'
02:35:64:e3:bf:ae dst 198.51.100.6 self permanent
62:64:ee:5b:6d:08 dst 198.51.100.3 self permanent
1a:c0:bb:71:b1:2e dst 198.51.100.4 self permanent
aa:bb:cc:dd:ee:ff dst 192.0.2.99 self permanent
OUT
: > "${tmp}/calls"
PATH="${bin}:${PATH}" bash "${script}" >/dev/null
[ ! -s "${tmp}/calls" ] || fail "a second run must not rewrite anything"
echo "OK: a second run is a no-op"

# No flannel device on this host: the script says so and succeeds.
cat > "${bin}/bridge" <<'SH'
#!/usr/bin/env bash
[ "$1" = link ] && exit 1
exit 1
SH
chmod +x "${bin}/bridge"
out="$(PATH="${bin}:${PATH}" bash "${script}")"
case "${out}" in
  *"no flannel.1"*) echo "OK: a host without flannel is a named no-op" ;;
  *) fail "a host without flannel must say so, got: ${out}" ;;
esac
