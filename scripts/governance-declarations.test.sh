#!/usr/bin/env bash
# `governance-declarations.sh` 的判据：投影够宽才交出去，读不到就说读不到。
#
# 这里钉的是**形状**，不是内容：哪一行的 expr 对不对是面读面自己的事，这个解析器
# 只说「这份表能不能按这个 kind 的列宽读」。所以每条用例都只有一份表、一个断言。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/governance-declarations.sh"
pass=0
fail=0

ok() { pass=$((pass + 1)); }
bad() { fail=$((fail + 1)); printf 'FAIL: %s\n' "$*" >&2; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# 直接跑脚本那一支：它印路径，来源写 stderr。
run() { # <state-dir> <kind> [env...]
    COGNEVA_GOVERNANCE_STATE="$1" bash "$script" "$2"
}

# 1. 一份 4 列与 2 列混排的 criteria 表（投影里就是这个形状）：认。
mkdir -p "$work/good"
printf '# generated_at: x\n通信\tx > 0\n安全与凭证\ty > 0\ty > 0\t6\n' \
    >"$work/good/face-reading-criteria.tsv"
got="$(run "$work/good" face-reading-criteria 2>"$work/err")"
if [ "$got" = "$work/good/face-reading-criteria.tsv" ] && grep -q 'SOURCE=projection$' "$work/err"; then
    ok
else
    bad "a mixed-width criteria table is the shape the projection writes ($got; $(cat "$work/err"))"
fi

# 2. 三列的 criteria 行（判据带 probe、不带 hours）：也认。
mkdir -p "$work/three"
printf '通信\tx > 0\tx > 0\n' >"$work/three/face-reading-criteria.tsv"
got="$(run "$work/three" face-reading-criteria 2>"$work/err")"
if grep -q 'SOURCE=projection$' "$work/err"; then ok; else bad "a row that stops after probe is legal"; fi

# 3. 只有一列（缺 expr）：读不出，路径仍指向投影，不回落。
mkdir -p "$work/narrow"
printf '通信\n' >"$work/narrow/face-reading-criteria.tsv"
got="$(run "$work/narrow" face-reading-criteria 2>"$work/err")"
if [ "$got" = "$work/narrow/face-reading-criteria.tsv" ] &&
    grep -q 'SOURCE=projection_unusable$' "$work/err" &&
    grep -q '2..4' "$work/err"; then
    ok
else
    bad "a one-column table cannot carry an expr, and the reader must hear why"
fi

# 4. 投影不在：同样是 unusable，且不编一个路径之外的地方。
mkdir -p "$work/empty"
got="$(run "$work/empty" principle-face-map 2>"$work/err")"
if [ "$got" = "$work/empty/principle-face-map.tsv" ] &&
    grep -q 'SOURCE=projection_unusable$' "$work/err"; then
    ok
else
    bad "a missing projection reads unusable rather than falling back"
fi

# 5. face map 少一列（key 被吞）：读不出。
mkdir -p "$work/map3"
printf '原则管理\ttheme\n' >"$work/map3/principle-face-map.tsv"
if grep -q . < <(run "$work/map3" principle-face-map 2>"$work/err") &&
    grep -q 'SOURCE=projection_unusable$' "$work/err"; then
    ok
else
    bad "a two-column map row is not a face-to-key row"
fi

# 6. face map 四列：也读不出（多出来的列说明写方与读方不是同一份契约）。
mkdir -p "$work/map4"
printf '原则管理\ttheme\tgates\textra\n' >"$work/map4/principle-face-map.tsv"
if grep -q . < <(run "$work/map4" principle-face-map 2>"$work/err") &&
    grep -q 'SOURCE=projection_unusable$' "$work/err"; then
    ok
else
    bad "a four-column map row is outside the contract"
fi

# 7. 注释行不参与判宽：投影带着 generated_at 头，它不算一行。
mkdir -p "$work/comments"
printf '# generated_at: x\n# source_revision: 1\n原则管理\ttheme\tgates\n' \
    >"$work/comments/principle-face-map.tsv"
if grep -q . < <(run "$work/comments" principle-face-map 2>"$work/err") &&
    grep -q 'SOURCE=projection$' "$work/err"; then
    ok
else
    bad "a header comment is not a data row"
fi

# 8. 点名一份表：来源是 override，不推断投影。
mkdir -p "$work/override"
printf '通信\tx > 0\n' >"$work/override/mine.tsv"
got="$(COGNEVA_DECLARATION_TABLE="$work/override/mine.tsv" bash "$script" face-reading-criteria 2>"$work/err")"
if [ "$got" = "$work/override/mine.tsv" ] && grep -q 'SOURCE=override$' "$work/err"; then
    ok
else
    bad "COGNEVA_DECLARATION_TABLE names the file to read"
fi

# 9. 不认识的 kind：退出 2 并点名，不猜成某一份表。
if bash "$script" nonsense >"$work/out" 2>"$work/err"; then
    bad "an unknown kind must not resolve"
elif grep -q '不是声明表的一种' "$work/err"; then
    ok
else
    bad "an unknown kind names itself ($(cat "$work/err"))"
fi

# 10. 什么都不给：同样是 2，不是「读默认目录」。
if bash "$script" >/dev/null 2>&1; then bad "a missing kind must not resolve"; else ok; fi

printf 'governance-declarations: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
