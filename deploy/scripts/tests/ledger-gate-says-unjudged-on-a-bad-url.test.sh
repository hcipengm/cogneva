#!/usr/bin/env bash
# lane: platform
# deps: binary
# `ledger gate` 的「读不到」永远不是绿：库连不上时退 2（未判），判词点名缺的
# 那一个变量与「读不到」，不给放行判词，也不写任何 stamp。
#
# 判的是门在坏库地址下的**结局**，不是那三种结局的分类本身（后者有单元用例）：
# 一条门的「读不到」若退 0 或被记成一次已验证，下一次真正红的时候读的人先看到
# 的是一枚已经写好的戳——那是 2026-12-12 现场（本机到库的黑洞）里最贵的一格。
# red-case: 库地址不可达 / 门把未判记成一次放行或写下 stamp → 退 2（未判）且目录不动
set -uo pipefail

root="$(git rev-parse --show-toplevel)"
bin="${COGNEVA_BIN:-$root/target/debug/cogneva}"
[ -x "$bin" ] || {
    echo "没判：平台二进制不在：$bin（platform 格在 Test 作业里判）"
    exit 4
}

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT
mkdir -p "${tmp}/home"

# stamp 目录：与 check-before-push 同一处算法（git-common-dir），只是为了断言
# 「未判的一跑不记账」，不读它的内容。
stamp_dir="$(git rev-parse --git-common-dir)/check-before-push"
case "${stamp_dir}" in
/*) ;;
*) stamp_dir="${root}/${stamp_dir}" ;;
esac
before=0
[ -d "${stamp_dir}" ] && before="$(find "${stamp_dir}" -type f 2>/dev/null | wc -l)"

# 台帐走任务图（文件侧三个变量指向不存在的路径），库地址是必然拒绝的端口。
# 120 秒上界是这一格自己的护栏：库连不上时门会等两轮池的超时（任务图与事件流
# 各一轮），量到约 60 秒后答 2；若它连答案都不给（挂住），那本身就是「不是绿」。
out="$(HOME="${tmp}/home" \
    COGNEVA_TODO_TASK_GRAPH=default \
    COGNEVA_TODO_SOURCE="${tmp}/missing-source" \
    COGNEVA_TODO_LEDGER="${tmp}/missing-ledger" \
    COGNEVA_DATABASE_URL="postgres://nobody:nothing@127.0.0.1:1/cogneva" \
    timeout 120 "${bin}" ledger gate 2>&1)"
rc=$?

fail=0
[ "${rc}" -eq 2 ] || {
    echo "FAIL: 坏库地址下退 ${rc}，不是 2（未判）：${out}" >&2
    fail=1
}
grep -q "读不到" <<<"${out}" || {
    echo "FAIL: 判词没说「读不到」：${out}" >&2
    fail=1
}
if grep -q "条到了终态" <<<"${out}"; then
    echo "FAIL: 读不到却给出了放行判词：${out}" >&2
    fail=1
fi
after=0
[ -d "${stamp_dir}" ] && after="$(find "${stamp_dir}" -type f 2>/dev/null | wc -l)"
[ "${after}" = "${before}" ] || {
    echo "FAIL: 未判的一跑写下了 stamp（${before} → ${after}）" >&2
    fail=1
}

[ "${fail}" = 0 ] || exit 1
echo "ok   a ledger gate with an unreachable database answers unjudged and writes nothing"
