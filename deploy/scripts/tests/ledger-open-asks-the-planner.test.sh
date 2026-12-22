#!/usr/bin/env bash
# lane: binary
# deps: binary
# red-case: 台账读不到（缺任务图工作区声明，或缺库连接）→ 开轮必须拒绝并点名，不能编一份空轮
# 五格只住在任务图里：open 读不到任务图就拒绝，不回落文件账、也不写 git 旧轮书。
set -uo pipefail
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_COMMON_DIR
# 这一格只判临时 git 仓：把可能指向真任务图的地址与库连接都摘掉。
unset COGNEVA_DATABASE_URL COGNEVA_TEST_DATABASE_URL COGNEVA_TODO_SOURCE COGNEVA_TODO_TASK_GRAPH
root=$(git rev-parse --show-toplevel)
bin="${COGNEVA_BIN:-$root/target/debug/cogneva}"
[ -x "$bin" ] || { echo "没判：平台二进制不在：$bin（这一格需要构建产物，test 作业里判）"; exit 4; }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
tree="$tmp/tree"
mkdir -p "$tree" "$tmp/home"
git -C "$tree" init -q
git -C "$tree" config user.email t@t
git -C "$tree" config user.name t
printf 'base\n' >"$tree/base"
git -C "$tree" add -A >/dev/null
git -C "$tree" commit -qm base

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }

# 没有任何任务图工作区声明：open 必须拒绝并点名缺的工作区变量。
out="$(cd "$tree" && HOME="$tmp/home" "$bin" ledger open 2>&1)"; rc=$?
{ [ "$rc" -ne 0 ] && printf '%s' "$out" | grep -q "台账读不到" \
  && printf '%s' "$out" | grep -q "COGNEVA_TODO_TASK_GRAPH" \
  && ! printf '%s' "$out" | grep -q "计划成立"; } \
  && ok "没有任务图工作区声明：拒绝开轮并点名" \
  || bad "无工作区声明时的行为不对（rc=$rc）：$out"

# 旧 git 轮书没有被写出来。
if git -C "$tree" rev-parse --verify --quiet refs/cogneva/round >/dev/null; then
  bad "open 仍写了 refs/cogneva/round"
else
  ok "refs/cogneva/round 不再被写"
fi

# 本机声明的 task-graph 行给出工作区，但没有库连接：拒绝并点名缺少的库变量。
mkdir -p "$tmp/home/.config/cogneva"
printf 'task-graph: smoke\n' >"$tmp/home/.config/cogneva/todo-ledger"
out="$(cd "$tree" && HOME="$tmp/home" "$bin" ledger open 2>&1)"; rc=$?
{ [ "$rc" -ne 0 ] && printf '%s' "$out" | grep -q "工作区 smoke" \
  && printf '%s' "$out" | grep -q "COGNEVA_DATABASE_URL" \
  && printf '%s' "$out" | grep -q "读不到" \
  && ! printf '%s' "$out" | grep -q "计划成立"; } \
  && ok "有工作区但无库连接：拒绝开轮并点名" \
  || bad "无库连接时的行为不对（rc=$rc）：$out"

# 环境变量优先于本机声明：判词里的工作区跟着环境变量变。
out="$(cd "$tree" && HOME="$tmp/home" COGNEVA_TODO_TASK_GRAPH=envws "$bin" ledger open 2>&1)"; rc=$?
{ [ "$rc" -ne 0 ] && printf '%s' "$out" | grep -q "工作区 envws" \
  && printf '%s' "$out" | grep -q "COGNEVA_DATABASE_URL"; } \
  && ok "环境变量的工作区优先于本机声明" \
  || bad "工作区优先级的行为不对（rc=$rc）：$out"

printf '\nledger-open-asks-the-planner.test.sh: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
