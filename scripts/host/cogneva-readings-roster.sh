#!/usr/bin/env bash
# 宿主读数名册的唯一读法：问正本，不问文件。
#
# 正本是任务图里 `task_type = "reading"` 的节点（Pod 里的 `cogneva governance readings`
# 印出来，四列）。从前这张名册是 `scripts/data/host-readings.tsv`：一份人写的表，没有正本、
# 没有导入、没有投影，于是「这条读数存在」与「写表的人当时记得的读数」是同一件事——
# 改一次要在脚本与表里各写一遍，两边分家时谁也说不清哪一份对。图里那条记录才是被评估的
# 那个，表只是它的一个副本。
#
# 为什么经 API server 代理在 Pod 里跑，而不是在宿主上连库：宿主上没有 user 单元能继承的
# `COGNEVA_DATABASE_URL`，把库口令搬到宿主上正是「零带外凭证」要防的形状。Pod 里的二进制
# 本来就带着连接配置，`kubectl exec` 借的是它的环境，不搬任何凭证——与面图投影的写者
# `cogneva-governance-projection-writer.sh` 同一条口径，连注入变量都同名。
#
# 为什么要有这一层而不是每个读者各自起 kubectl：名册的读法（超时、空名册怎么算、退几）
# 只该有一处，否则下一次换源又是十几处各改各的。
#
# 退出码：0 读到了（四列逐行印到 stdout）／3 读不到（Pod 跑不起来、超时、空名册）。
# **空名册不是 0**：图里一条读数都没有时，聚合器会「每个生产者都跑成了」地报绿——
# 「一个都没有」与「都很好」在读数面上逐字同形，而它们修法相反。
#
# 用法：bash scripts/host/cogneva-readings-roster.sh
#       bash scripts/host/cogneva-readings-roster.sh --import < 名册四列   # 把名册写回图
#   注入（离线测试用）：COGNEVA_KUBECTL 换掉 kubectl、COGNEVA_GOVERNANCE_POD 换 Pod、
#   COGNEVA_GOVERNANCE_BIN 换 Pod 里的二进制路径、COGNEVA_READINGS_ROSTER_TIMEOUT 换超时。
set -uo pipefail

NS="${COGNEVA_NS:-cogneva}"
KUBECTL="${COGNEVA_KUBECTL:-sudo -n kubectl}"
POD="${COGNEVA_GOVERNANCE_POD:-deploy/cogneva}"
BIN="${COGNEVA_GOVERNANCE_BIN:-/opt/cogneva/cogneva}"
TIMEOUT="${COGNEVA_READINGS_ROSTER_TIMEOUT:-20}"

# 写图的那一半：把 stdin 上的四列原样交给 Pod 里的导入。导入是幂等的、两个方向都认
# （文件不点名的行会被退休），所以调用方只要在「树上的声明」与「图上那本账」不同的时候
# 灌一次，不必判断该增还是该删。
if [ "${1:-}" = "--import" ]; then
    # shellcheck disable=SC2086
    out="$(timeout "$TIMEOUT" $KUBECTL -n "$NS" exec -i "$POD" -- "$BIN" governance import-readings --from - 2>&1)"
    rc=$?
    case "$rc" in
        0) printf '%s\n' "$out"; exit 0 ;;
        124) printf 'readings roster: 导入超过 %s 秒没答\n' "$TIMEOUT" >&2; exit 3 ;;
        *) printf 'readings roster: 导入退 %s：%s\n' "$rc" "$out" >&2; exit 3 ;;
    esac
fi

# shellcheck disable=SC2086  # KUBECTL 按设计可以带 `sudo -n` 两个词
out="$(timeout "$TIMEOUT" $KUBECTL -n "$NS" exec "$POD" -- "$BIN" governance readings 2>/dev/null)"
rc=$?
case "$rc" in
    0) ;;
    124) printf 'readings roster: %s exec 超过 %s 秒没答\n' "$POD" "$TIMEOUT" >&2; exit 3 ;;
    *) printf 'readings roster: kubectl exec %s 退 %s（读不到图，不是没有读数）\n' "$POD" "$rc" >&2; exit 3 ;;
esac

if [ -z "$out" ]; then
    printf 'readings roster: 图里一条读数节点都没有（空名册不是「都很好」）\n' >&2
    exit 3
fi

printf '%s\n' "$out"
