#!/usr/bin/env bash
# `cogneva-file-axis-census-reading.sh` 的定向测试：读数只报「问了没有、回答了几处」，
# 「没量到」与「问了没答」分两格印，退出码把后者带出来。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
producer="$here/cogneva-file-axis-census-reading.sh"
[ -f "$producer" ] || { echo "FAIL: 读数脚本不在：$producer" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  - %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL  - %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL  - %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -20 >&2; fail=$((fail + 1)); fi; }

# 一个只会印 --report 一行的假校验器：读数判的是自己的解析与分格，不是普查器本身。
fake() { # $1 = 未回答数；$2 = 校验器自己的退出码
    mkdir -p "$work/repo/deploy/scripts"
    cat >"$work/repo/deploy/scripts/check-file-axis-census.py" <<SH
import sys
print("file-axis multi_root_files=3 one_axis=2 multi_axis=0 unanswered=$1")
sys.exit($2)
SH
}

run() { COGNEVA_FILE_AXIS_REPO="$work/repo" bash "$producer" "$@"; }

fake 0 0
out=$(run); rc=$?
ck_rc "都回答了 ⇒ 0" 0 "$rc"
ck_has "人口照印" "multi_root=3" "$out"
ck_has "数出一轴" "one_axis=2" "$out"

fake 1 1
out=$(run); rc=$?
ck_rc "问了没答 ⇒ 1（判词带出来）" 1 "$rc"
ck_has "未答数照印" "unanswered=1" "$out"

# 校验器不在：没量到，两格分开（不是「未答 0」）。
COGNEVA_FILE_AXIS_REPO="$work/nothing" bash "$producer" >/tmp/fakeout 2>&1; rc=$?
ck_rc "校验器不在 ⇒ 3（没量到）" 3 "$rc"
ck_has "说清是没量到" "file_axis_unread=checker-missing" "$(cat /tmp/fakeout)"

# 报告形状不认识：同样是没量到，不冒充零。
mkdir -p "$work/repo2/deploy/scripts"
cat >"$work/repo2/deploy/scripts/check-file-axis-census.py" <<'SH'
print("something else entirely")
SH
COGNEVA_FILE_AXIS_REPO="$work/repo2" bash "$producer" >/tmp/fakeout2 2>&1; rc=$?
ck_rc "报告读不出 ⇒ 3" 3 "$rc"
ck_has "说清是读不出报告" "file_axis_unread=census-unreadable" "$(cat /tmp/fakeout2)"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
