#!/usr/bin/env bash
# 到库方向的黑洞探针：每个 Pod 里「到 PostgreSQL 的连接还有没送达的字节」有几条、多少字节。
#
# 为什么需要这一面：2026-12-11 与 2026-12-12 两次台账写不进去，根因不是应用锁序——
# 客户端已经把下一条语句写进套接字，库那头永远收不到（`/proc/net/tcp` 的 Send-Q
# 非零），后端于是停在 `idle in transaction` 里继续持着 `task-ws:*` 咨询锁，
# 直到内核 `tcp_retries2` 放弃重传（实测与「18 分钟」同量级）。这个形状此前只在
# 有人手工 `kubectl exec … cat /proc/net/tcp` 时存在，读数面上一个字都没有；本
# 探针把它变成一行可数的读。
#
# 判据只读 Pod 自己的套接字表，不连库、不搬凭证：借 `kubectl exec` 的环境，
# 与宿主上别的读数同一条口径。
#
# 「量不到」与「量到 0」分开：Pod 列不出来 ⇒ measured=0、退 3；某个 Pod 的
# /proc 读不到 ⇒ 记进 pods_unread，不并进它的 0。
#
# 端口是 PostgreSQL 的协议约定，不是可调量：5432 在套接字表里写作十六进制 `1538`。
#
# 用法：bash scripts/host/cogneva-db-sendq-probe.sh
#   注入（离线测试用）：
#     COGNEVA_DB_SENDQ_KUBECTL   换掉 kubectl（可以带 `sudo -n` 两个词）
#     COGNEVA_DB_SENDQ_NAMESPACE 换命名空间（默认 cogneva）
set -uo pipefail

NS="${COGNEVA_DB_SENDQ_NAMESPACE:-cogneva}"
KUBECTL="${COGNEVA_DB_SENDQ_KUBECTL:-kubectl}"
PG_PORT_HEX="1538" # 5432, the PostgreSQL wire port; a protocol constant, not a tunable

total_unacked=0
total_bytes=0
pods_measured=0
pods_unread=0

# 一行套接字表：local_address rem_address st tx_queue:rx_queue …
# 只认 ESTABLISHED(01)、远程端口是库端口、tx_queue>0。端口那一段照原样读。
scan() { # scan <pod> <table-text>
    local pod="$1" text="$2"
    local _sl _local rem st txpair conns=0 bytes=0 tx
    while read -r _sl _local rem st txpair _; do
        [ "$st" = "01" ] || continue
        [ "${rem##*:}" = "$PG_PORT_HEX" ] || continue
        txpair="${txpair%%:*}"
        case "$txpair" in
            '' | *[!0-9A-Fa-f]*) continue ;;
        esac
        tx=$((16#$txpair))
        [ "$tx" -gt 0 ] || continue
        conns=$((conns + 1))
        bytes=$((bytes + tx))
    done <<<"$text"
    printf 'pod=%s unacked_conns=%s unacked_bytes=%s\n' "$pod" "$conns" "$bytes"
    total_unacked=$((total_unacked + conns))
    total_bytes=$((total_bytes + bytes))
}

if ! pods="$($KUBECTL -n "$NS" get pods --no-headers -o custom-columns=:.metadata.name 2>/dev/null)"; then
    printf 'db_sendq_measured=0 reason=list-failed\n'
    exit 3
fi
pods="$(printf '%s\n' "$pods" | sed '/^[[:space:]]*$/d')"
if [ -z "$pods" ]; then
    printf 'db_sendq_measured=0 reason=no-pods\n'
    exit 3
fi

while IFS= read -r pod; do
    [ -n "$pod" ] || continue
    out="$($KUBECTL -n "$NS" exec "$pod" -- cat /proc/net/tcp 2>/dev/null)"
    if [ -z "$out" ]; then
        pods_unread=$((pods_unread + 1))
        continue
    fi
    pods_measured=$((pods_measured + 1))
    scan "$pod" "$out"
done <<EOF
$pods
EOF

printf 'db_sendq_measured=1 pods_read=%s pods_unread=%s unacked_conns=%s unacked_bytes=%s\n' \
    "$pods_measured" "$pods_unread" "$total_unacked" "$total_bytes"
