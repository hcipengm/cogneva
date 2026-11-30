#!/usr/bin/env bash
# `cogneva-table-census-gap-reading.sh` 的离线测试：两边名单注入，不连库。
# 判的是「登记与现网两个方向都数得出来」，以及读不到时不是 0 而是 3。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="$here/cogneva-table-census-gap-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }
pass=0; fail=0
ok(){ printf 'ok    - %s\n' "$1"; pass=$((pass+1)); }
bad(){ printf 'FAIL- %s\n' "$1" >&2; fail=$((fail+1)); }
run(){ COGNEVA_TABLE_CENSUS_DECLARED="$1" COGNEVA_TABLE_CENSUS_LIVE="$2" bash "$script" --prometheus 2>&1; }

out=$(run "$(printf 'a\nb')" "$(printf 'b\nc')")
grep -q '^table_census_undeclared 1$' <<<"$out" && ok "现网多出来的一张数得出来" || bad "undeclared 不对：$out"
grep -q '^table_census_declared_missing 1$' <<<"$out" && ok "登记里留守的一张数得出来" || bad "missing 不对：$out"
grep -q '^# undeclared table=c$' <<<"$out" && ok "多出来的那张点名" || bad "没有点名 c"
grep -q '^# declared-but-absent table=a$' <<<"$out" && ok "留守的那张点名" || bad "没有点名 a"

out=$(run "" ""); rc=$?
[ "$rc" = 3 ] && ok "两边都读不到 ⇒ 3（不是 0）" || bad "空输入应退 3，实得 $rc"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
