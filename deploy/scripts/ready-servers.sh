#!/usr/bin/env bash
# 打印**就绪且带 `cogneva.site=server` 标签**的节点数——全部有状态副本数的唯一
# 实测输入（chart 按 `min(HA, n)` 算 NATS/Qdrant 副本）。
#
# 为什么单独成脚本：渲染链（render-deploy.sh）与引导器（bootstrap 的 helm 投递）
# 都读这个数，两处各写一份解析就是两个答案，迟早在「哪个对」上分叉。脚本是唯一
# 实现，两边都调它。
#
# 生产路径**只读集群**。`--offline` 读 `COGNEVA_READY_SERVERS`，只给测试与没有
# 集群的渲染机用（`COGNEVA_RENDER_OFFLINE=1` 由那些调用点显式开），值是夹具，
# 不是生产开关；生产路径没有打开它的入口。
#
# 读失败打印 0 并正常退出：多站 chart 拒绝 0，所以一次读不到集群只会让本次渲染/
# 投递失败，不会把 NATS/Qdrant 悄悄缩成 1 副本——那是拓扑变更，不是渲染。
#
# 用法：
#   deploy/scripts/ready-servers.sh                     # 现场读集群
#   deploy/scripts/ready-servers.sh --offline           # 读 COGNEVA_READY_SERVERS（测试/离线）
#   deploy/scripts/ready-servers.sh --from-file NODES   # 解析给定的 `kubectl get nodes -o json` 输出（测试）
set -uo pipefail

mode=live
from_file=""
while [ $# -gt 0 ]; do
    case "$1" in
        --offline) mode=offline; shift ;;
        --from-file) from_file="${2:-}"; shift 2 ;;
        *) echo "usage: ready-servers.sh [--offline] [--from-file NODES_JSON]" >&2; exit 2 ;;
    esac
done

count_ready_servers() {
    python3 -c '
import json, sys
try:
    doc = json.load(sys.stdin)
except Exception:
    print(0)
    sys.exit(0)
items = doc.get("items") or []
ready = sum(
    1
    for node in items
    if (node.get("metadata") or {}).get("labels", {}).get("cogneva.site") == "server"
    and any(
        c.get("type") == "Ready" and c.get("status") == "True"
        for c in ((node.get("status") or {}).get("conditions") or [])
    )
)
print(ready)
'
}

case "$mode" in
    offline)
        [ -n "${COGNEVA_READY_SERVERS:-}" ] || {
            echo "ready-servers: --offline 需要 COGNEVA_READY_SERVERS（测试/离线夹具）" >&2
            exit 2
        }
        printf '%s\n' "$COGNEVA_READY_SERVERS"
        ;;
    live)
        # 读失败统一打印 0 并正常退出：0 是「没有读数」，由多站 chart 拒绝它。
        # 这里绝不能以非零退出——调用方会把一次读不到集群当成脚本自身坏了，
        # 而它该得到的是"这次没有读数"。
        if [ -n "$from_file" ]; then
            count_ready_servers < "$from_file" || echo 0
        else
            kubectl_cmd="${COGNEVA_KUBECTL:-kubectl}"
            if [ "$kubectl_cmd" = false ] || [ -z "$kubectl_cmd" ]; then
                echo 0
            elif ! command -v "${kubectl_cmd%% *}" >/dev/null 2>&1 || ! command -v python3 >/dev/null 2>&1; then
                echo 0
            else
                read -r -a kb <<<"$kubectl_cmd"
                nodes="$("${kb[@]}" get nodes -o json 2>/dev/null)" || { echo 0; exit 0; }
                printf '%s' "$nodes" | count_ready_servers || echo 0
            fi
        fi
        ;;
esac
