#!/usr/bin/env bash
# lane: binary
# deps: binary
# red-case: 台账读不到（指向一个目录）→ 开轮必须拒绝并报读不到，不能编一份空轮
# 定批不再调用 LedgerBatchPlanner / Plan.validate：默认一批，open 只做选择并写轮次。
# 判的是：open 直接把合格的未落条目钉进轮次，不再出现「计划成立」那层旧判词。
set -uo pipefail
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_COMMON_DIR
# 这一格只判临时 markdown 台账/临时 git 仓：把可能指向真任务图的地址也摘掉。
unset COGNEVA_DATABASE_URL COGNEVA_TEST_DATABASE_URL COGNEVA_TODO_SOURCE COGNEVA_TODO_TASK_GRAPH
root=$(git rev-parse --show-toplevel)
bin="${COGNEVA_BIN:-$root/target/debug/cogneva}"
[ -x "$bin" ] || { echo "没判：平台二进制不在：$bin（这一格需要构建产物，test 作业里判）"; exit 4; }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
tree="$tmp/tree"
mkdir -p "$tree"
ledger="$tree/ledger.md"
# 五格行：两条未落、一条已落。已落那条不进批次。
cat >"$ledger" <<'MD'
| N01 | 甲 | 现在 | 差距 ｜ touches: crates/a/src/x.rs | 未落 |
| N02 | 乙 | 现在 | 差距 ｜ touches: crates/a/src/y.rs | 未落 |
| N03 | 丙 | 现在 | — | 已落 |
MD
git -C "$tree" init -q
git -C "$tree" config user.email t@t
git -C "$tree" config user.name t
git -C "$tree" add -A >/dev/null
git -C "$tree" commit -qm base

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }

# 没有事件流连接时 open 拒绝：轮次只写在事件流上，不再写 git 旧记录。
out="$(cd "$tree" && COGNEVA_TODO_LEDGER="$ledger" "$bin" ledger open 2>&1)"; rc=$?
{ [ "$rc" -ne 0 ] && printf '%s' "$out" | grep -q "事件流" && ! printf '%s' "$out" | grep -q "计划成立"; } \
  && ok "open 在无事件流时拒绝，不写 git 旧轮书" \
  || bad "open 在没有事件流时的行为不对（rc=$rc）：$out"

# 旧 git 轮书没有写出来。
if git -C "$tree" rev-parse --verify --quiet refs/cogneva/round >/dev/null; then
  bad "open 仍写了 refs/cogneva/round"
else
  ok "refs/cogneva/round 不再被写"
fi

# 空台账：说得出来「没有未完成的待办」，仍然不编一份空计划。
: >"$ledger"
git -C "$tree" add -A >/dev/null; git -C "$tree" commit -qm empty
out="$(cd "$tree" && COGNEVA_TODO_LEDGER="$ledger" "$bin" ledger open 2>&1)"; rc=$?
{ [ "$rc" -eq 0 ] && printf '%s' "$out" | grep -q "没有未完成的待办"; } \
  && ok "空台账：明说没有待办" \
  || bad "空台账的行为不对（rc=$rc）：$out"

# 读不到台账：开轮必须拒绝。计划器没被问过时，一条「开不出轮」比一份编出来的空计划
# 诚实——后者会在读数上写成「计划成立」。
mkdir -p "$tmp/as-directory"
out="$(cd "$tree" && COGNEVA_TODO_LEDGER="$tmp/as-directory" "$bin" ledger open 2>&1)"; rc=$?
{ [ "$rc" -ne 0 ] && printf '%s' "$out" | grep -q "台账读不到"; } \
  && ok "台账读不到：拒绝开轮并点名" \
  || bad "台账读不到时的行为不对（rc=$rc）：$out"

printf '\nledger-open-asks-the-planner.test.sh: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
