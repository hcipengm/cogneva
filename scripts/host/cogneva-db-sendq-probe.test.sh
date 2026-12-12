#!/usr/bin/env bash
# `cogneva-db-sendq-probe.sh` 的离线测试：只喂假的 kubectl 与固定的套接字表。
#
# 判的是三件读数面的事：
#   1. 只数「ESTABLISHED + 远程端口是 5432 + tx_queue>0」的连接；LISTEN、别的端口、
#      tx_queue=0 都不数（否则这个读数会在每个 Pod 上都红）。
#   2. 某个 Pod 读不到 ⇒ 记 `pods_unread`，不并进它的 0。
#   3. kubectl 列不出 Pod ⇒ measured=0 且退 3——「量不到」不是「量到 0」。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
probe="${here}/cogneva-db-sendq-probe.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

fail=0
ok() { printf 'ok   - %s\n' "$1"; }
bad() {
    printf 'FAIL - %s\n' "$1"
    fail=1
}

cat >"${work}/kubectl" <<'SH'
#!/usr/bin/env bash
# Fake kubectl: `-n NS get pods …` and `-n NS exec POD -- cat /proc/net/tcp`.
case "${3:-}" in
get)
    printf 'pod-a\npod-b\npod-c\n'
    ;;
exec)
    case "${4:-}" in
    pod-a)
        cat <<'TBL'
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: A9002A0A:D8EA 8FBD2B0A:1538 01 000012D9:00000000 00:00000000 00000000  1000        0 1
   1: A9002A0A:8604 8FBD2B0A:1538 01 00000000:00000000 00:00000000 00000000  1000        0 2
   2: A9002A0A:9000 8FBD2B0A:18EB 01 00000999:00000000 00:00000000 00000000  1000        0 3
   3: A9002A0A:9001 00000000:1538 0A 00000010:00000000 00:00000000 00000000  1000        0 4
TBL
        ;;
    pod-b)
        cat <<'TBL'
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: A9002A0A:9010 8FBD2B0A:1538 01 00000000:00000000 00:00000000 00000000  1000        0 5
TBL
        ;;
    *)
        exit 1
        ;;
    esac
    ;;
*)
    exit 1
    ;;
esac
SH
chmod +x "${work}/kubectl"

out="$(COGNEVA_DB_SENDQ_KUBECTL="${work}/kubectl" bash "$probe")"
rc=$?

grep -q '^pod=pod-a unacked_conns=1 unacked_bytes=4825$' <<<"$out" &&
    ok "pod-a 只数到那条 01/5432/0x12D9 的连接（LISTEN 与 6379 不算）" ||
    bad "pod-a 的判据不对：${out}"
grep -q '^pod=pod-b unacked_conns=0 unacked_bytes=0$' <<<"$out" &&
    ok "pod-b 的 tx_queue=0 读成 0，不是未读" ||
    bad "pod-b 的判据不对：${out}"
[ "$rc" = 0 ] && ok "至少读到一个 Pod 时退 0" || bad "读到 Pod 却退 $rc"
grep -q '^db_sendq_measured=1 pods_read=2 pods_unread=1 unacked_conns=1 unacked_bytes=4825$' <<<"$out" &&
    ok "汇总把读不到的 Pod 记成 pods_unread，不并进合计" ||
    bad "汇总不对：${out}"

out="$(COGNEVA_DB_SENDQ_KUBECTL="${work}/missing-kubectl" bash "$probe")"
rc=$?
[ "$rc" = 3 ] && grep -q 'db_sendq_measured=0' <<<"$out" &&
    ok "kubectl 不在 ⇒ measured=0 且退 3" ||
    bad "kubectl 不在时的判词不对（rc=$rc）：${out}"

cat >"${work}/kubectl-empty" <<'SH'
#!/usr/bin/env bash
exit 0
SH
chmod +x "${work}/kubectl-empty"
out="$(COGNEVA_DB_SENDQ_KUBECTL="${work}/kubectl-empty" bash "$probe")"
rc=$?
[ "$rc" = 3 ] && grep -q 'reason=no-pods' <<<"$out" &&
    ok "一个 Pod 都没有 ⇒ measured=0 reason=no-pods，不是「都干净」" ||
    bad "空 Pod 列表的判词不对（rc=$rc）：${out}"

[ "$fail" = 0 ] || exit 1
echo "db-sendq-probe.test: all checks passed"
