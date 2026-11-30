#!/usr/bin/env bash
# 面表选择器（`scripts/faces-table.sh`）的判据：这一读法读的是哪份字节。
#
# 为什么这值得一份测试：这一层决定**每一条读面表的判据读的是哪份字节**，而它自己的失败是
# 静默的——选错了不会报错，只会让下游读到一个宽度不对的文件，然后把 `first_reading` 读空。
# 2026-10-23 实测：部署中的 `governance project` 只写 9 列，而读者要 13 列；不判宽度就切过去，
# 判据读到的是少了四列的行，而且没有任何一条会红。
#
# 2026-11-14 起仓里不再有手写名册：声明搬进了图，读者只有平台投影这一份字节。于是判据从
# 「投影不行就回落名册」变成「投影不行就说读不出」——回落会静默，说读不出不会。
#
# 判据（每条都只判一格）：
#   1. 13 列的投影在，就用投影；
#   2. 投影宽度不对（9 列、只有注释行），仍指向它、来源是 `projection_unusable`，且**说出原因**；
#   3. 投影根本不在（新机器、写者没跑过），同样指向它，但不出声：缺席是常态；
#   4. 显式点名（COGNEVA_FACES_TABLE／COGNEVA_FACES_TSV）永远胜过推断。
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=scripts/faces-table.sh
source "$HERE/faces-table.sh"

pass=0; fail=0
report() { # 实际 期望 说明
    if [ "$1" = "$2" ]; then printf 'ok    %s\n' "$3"; pass=$((pass + 1))
    else printf 'FAIL  %s\n        want %s\n        got  %s\n' "$3" "$2" "$1"; fail=$((fail + 1)); fi
}

work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT

row13='任务管理\tface\toperator\t8b2\tc2\t-\t-\t-\t-\ttasks_rows_read\t-\t2026-10-19T14:55:00+08:00\toperator/8b2'
row9='任务管理\tface\toperator\t8b2\tc2\t-\t-\t-\t1'

# 列名行照写者印的样子（注释开头、`#` 粘在第一个列名上）：夹具里的投影要长得像真的那份，
# 否则它只证明「选择器读得懂自己造的文件」。
prod_header='# face\tkind\towner\tdeputy\twitness\ttime_share\tvacancy_until\tvacancy_assigner\tgap_task\tfirst_reading\tentry_path\tupdated_at\tsource_fronts'
printf '# generated_at: 2026-10-23T15:08:34Z\n# source_revision: 3\n%b\n%b\n' \
    "$prod_header" "$row13" > "$work/wide.tsv"
printf '# generated_at: 2026-10-23T15:08:34Z\n# source_revision: 3\n%b\n' "$row9" > "$work/narrow.tsv"
printf '# generated_at: 2026-10-23T15:08:34Z\n# source_revision: 0\n' > "$work/comments-only.tsv"

# 每一格都在干净的环境里跑：`COGNEVA_FACES_TSV` 这类变量在别的测试里被设过，串过来会让
# 「推断」这一支永远走不到。`COGNEVA_GOVERNANCE_STATE` 钉在空的临时目录上，免得读到这台
# 机器真实的投影——那会让同一份测试在不同机器上判出不同结论。
pick() { # <projection path|""> → 打印 "路径<TAB>来源"，stderr 由调用方收
    env -u COGNEVA_FACES_TABLE -u COGNEVA_FACES_TSV \
        COGNEVA_FACE_PROJECTION_TSV="${1:-$work/absent.tsv}" \
        bash -c 'source "$1"; faces_table_resolve; printf "%s\t%s" "$FACE_TABLE_PATH" "$FACE_TABLE_SOURCE"' \
        _ "$HERE/faces-table.sh"
}

out="$(pick "$work/wide.tsv" 2>"$work/err")"
report "$out" "$work/wide.tsv	projection" "13 列的投影在：读投影"
report "$(wc -c < "$work/err")" "0" "13 列的投影在：不出声"

out="$(pick "$work/narrow.tsv" 2>"$work/err")"
report "$out" "$work/narrow.tsv	projection_unusable" "投影只有 9 列：仍指向它，来源标读不出"
if grep -q 'faces-table' "$work/err" && grep -q '13' "$work/err"; then
    report ok ok "投影宽度不对：说出原因（点名列数）"
else
    report "$(cat "$work/err")" "点名原因" "投影宽度不对：说出原因（点名列数）"
fi

out="$(pick "$work/comments-only.tsv" 2>"$work/err")"
report "$out" "$work/comments-only.tsv	projection_unusable" "投影只有注释行（没有数据行）：判读不出"
report "$(grep -c 'faces-table' "$work/err")" 1 "投影只有注释行：说出原因（文件在、但不宽）"

out="$(pick "" 2>"$work/err")"
report "$out" "$work/absent.tsv	projection_unusable" "投影不在：仍指向它"
report "$(wc -c < "$work/err")" "0" "投影不在：不出声（缺席是常态）"

printf '%b\n' "$row13" > "$work/override.tsv"
out="$(env -u COGNEVA_FACES_TSV COGNEVA_FACES_TABLE="$work/override.tsv" \
    COGNEVA_FACE_PROJECTION_TSV="$work/wide.tsv" \
    bash -c 'source "$1"; faces_table_resolve; printf "%s\t%s" "$FACE_TABLE_PATH" "$FACE_TABLE_SOURCE"' \
    _ "$HERE/faces-table.sh")"
report "$out" "$work/override.tsv	override" "COGNEVA_FACES_TABLE 点名：胜过投影"

out="$(env -u COGNEVA_FACES_TABLE COGNEVA_FACES_TSV="$work/override.tsv" \
    COGNEVA_FACE_PROJECTION_TSV="$work/wide.tsv" \
    bash -c 'source "$1"; faces_table_resolve; printf "%s\t%s" "$FACE_TABLE_PATH" "$FACE_TABLE_SOURCE"' \
    _ "$HERE/faces-table.sh")"
report "$out" "$work/override.tsv	override" "COGNEVA_FACES_TSV 点名：胜过投影"

# 直接跑（不 source）时印的是路径，来源走 stderr：读者拿 stdout 当路径用。
out="$(env COGNEVA_GOVERNANCE_STATE="$work/none" bash "$HERE/faces-table.sh" 2>/dev/null)"
report "$out" "$work/none/faces.tsv" "直接跑：stdout 只有路径"

printf '%d 格通过，%d 格失败\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
