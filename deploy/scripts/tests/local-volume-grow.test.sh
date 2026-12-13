#!/usr/bin/env bash
# lane: static
# deps: fake-kubectl
# The grower runs on a node, not against the chart: the test feeds it a PV/PVC
# table, a mount table and a volume group, and judges the commands it issues.
# A claim that already fits must not be grown, a shortfall larger than the free
# space must be clamped instead of partially applied, and a PV on another node
# must be ignored.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/../grow-local-volumes.sh"
fail() { echo "FAIL: $*"; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT
bin="${tmp}/bin"
mkdir -p "${bin}"

cat > "${bin}/kubectl" <<'SH'
#!/usr/bin/env bash
case "$1 $2" in
    "get pv")
        printf '%s\n' \
            $'pvc-small|/data/pvc-small||cogneva|small|host-a' \
            $'pvc-big|/data/pvc-big||cogneva|big|host-a' \
            $'pvc-clamped|/data-cold/pvc-clamped||cogneva|clamped|host-a' \
            $'pvc-elsewhere|/data/pvc-elsewhere||cogneva|other|host-b' \
            $'pvc-local||/data/pvc-local|cogneva|local-claim|host-a'
        ;;
    "get pvc")
        case "${5:-}" in
            local-claim) printf '4Gi' ;;
            small) printf '5Gi' ;;
            big) printf '20Gi' ;;
            clamped) printf '40Gi' ;;
            *) exit 1 ;;
        esac
        ;;
    *) exit 1 ;;
esac
SH

cat > "${bin}/findmnt" <<'SH'
#!/usr/bin/env bash
# The path follows -T.
path=""
while [ "$#" -gt 0 ]; do
    [ "$1" = "-T" ] && { path="$2"; shift; }
    shift
done
case "${path}" in
    /data/pvc-*) printf '/data /dev/mapper/hdd--vg-lv--work[/k3s-storage]\n' ;;
    /data-cold/pvc-*) printf '/data-cold /dev/mapper/hdd--vg-lv--cold[/k3s-storage]\n' ;;
    *) exit 1 ;;
esac
SH

cat > "${bin}/stat" <<'SH'
#!/usr/bin/env bash
# Only the `-f -c '%b %S'` shape is used; the fake mount sizes are per target.
target="${@: -1}"
case "${target}" in
    /data) printf '10737418240 1\n' ;;      # 10 GiB
    /data-cold) printf '10737418240 1\n' ;; # 10 GiB
    *) exit 1 ;;
esac
SH

cat > "${bin}/lvs" <<'SH'
#!/usr/bin/env bash
printf '  hdd-vg\n'
SH

cat > "${bin}/vgs" <<'SH'
#!/usr/bin/env bash
case "$*" in
    *hdd-vg*)
        # 例如 24 GiB free: enough for the fixture's 10 GiB shortfall, not for its 30 GiB.
        printf '25769803776\n'
        ;;
    *) printf '0\n' ;;
esac
SH

for tool in lvextend resize2fs; do
    cat > "${bin}/${tool}" <<SH
#!/usr/bin/env bash
printf '%s %s\n' "${tool}" "\$*" >> "\${FAKE_LOG:?}"
SH
done
chmod +x "${bin}"/*

export PATH="${bin}:${PATH}"
export NODE_NAME=host-a
export FAKE_LOG="${tmp}/issued.log"
: > "${FAKE_LOG}"

bash "${script}" > "${tmp}/out.txt"

grep -q '/small' "${tmp}/out.txt" && fail "a claim that already fits was grown"
grep -q '/other' "${tmp}/out.txt" && fail "a PV on another node was judged"
grep -q 'clamped' "${tmp}/out.txt" || fail "the shortfall larger than the free space was not clamped"
grep -q 'cogneva/big' "${tmp}/out.txt" || fail "the claim that outgrew its filesystem was not reported"

# 例如：20Gi request - 10Gi filesystem = 10Gi shortfall, rounded up to whole MiB.
grep -q '^lvextend -L +10240M /dev/mapper/hdd--vg-lv--work$' "${FAKE_LOG}" \
    || fail "the shortfall was not extended by its own size: $(cat "${FAKE_LOG}")"
grep -q '^resize2fs /dev/mapper/hdd--vg-lv--work$' "${FAKE_LOG}" \
    || fail "the filesystem was not resized after the extension"
[ "$(wc -l < "${FAKE_LOG}")" -eq 2 ] || fail "more commands were issued than the one shortfall needs"

# A dry run must decide the same thing and touch nothing.
: > "${FAKE_LOG}"
DRY_RUN=1 bash "${script}" > "${tmp}/dry.txt"
grep -q 'cogneva/big' "${tmp}/dry.txt" || fail "the dry run did not judge the shortfall"
[ ! -s "${FAKE_LOG}" ] || fail "the dry run issued commands"

echo "local-volume-grow: ok"
