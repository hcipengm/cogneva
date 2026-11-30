#!/usr/bin/env bash
# principle: feedback_the_missing_hop_of_ownership_belongs_on_the_rule_not_in_a_join_table
# 告警归属读数的定向测试：三种无主必须各自成一种理由，名册读不了必须退 3。
#
# 为什么要有这份测试：这条读数只有两种判词（有人管 / 没人管），而「没人管」有三个修法
# 完全不同的岔口——给规则补标签、改拼错的面名、派人。把它们并成一个数，读数是对的，
# 而看的人会照着错的修法去修。所以每个岔口都断言**理由那一个词**，不只断言条数。
#
# 另外两条防的是「看不了冒充一致性」：名册读不到时如果印 0 条无主，那与「每家都有人管」
# 同形；一行都解析不了时同理。
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SCRIPT="$HERE/cogneva-alert-ownership-reading.sh"

pass=0
fail=0
report() { # 实际 期望 说明
    if [ "$1" = "$2" ]; then printf 'ok    %s\n' "$3"; pass=$((pass + 1))
    else printf 'FAIL  %s\n        want %s\n        got  %s\n' "$3" "$2" "$1"; fail=$((fail + 1)); fi
}
has() { # 输出 子串 说明
    if grep -qF "$2" <<<"$1"; then printf 'ok    %s\n' "$3"; pass=$((pass + 1))
    else printf 'FAIL  %s\n        没找到：%s\n        实际：%s\n' "$3" "$2" "$1"; fail=$((fail + 1)); fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
# 面主表是夹具：仓里 2026-11-14 起不再有手写明册，面名只有图里有；这条读数只认「面在
# 表上、面主是谁」两列，夹具给得出就够了。
ROSTER="$work/faces.tsv"
printf '任务管理\tface\toperator\t8b2\t-\n资源管理\tface\tworker\t-\t-\n可观测与告警\tface\tworker\t-\t-\n' >"$ROSTER"

run() { COGNEVA_ALERT_OWNERSHIP_ROWS="$1" COGNEVA_ALERT_OWNERSHIP_ROSTER="${2:-$ROSTER}" \
        bash "$SCRIPT" "${3:-}"; }

# 1. 每一行都答得出该谁动 -> 绿，且分母是行数而不是规则数。
out="$(run 'CognevaAlertUnattended|可观测与告警
CognevaHostNvmeWearHigh|资源管理
CognevaAlertUnattended|可观测与告警')"
rc=$?
report "$rc" "0" "全部有主 -> 退 0"
has "$out" "firing=3" "分母按行数（同一条规则两行算两行）"
has "$out" "unowned=0" "无主为零"

# 2. 没有面标签 -> 红，理由是 no_face（修法是给规则加标签）。
out="$(run 'llm_calls_all_failing|')"
rc=$?
report "$rc" "1" "缺面标签 -> 退 1"
has "$out" "unowned_rule=llm_calls_all_failing:no_face" "缺面标签的理由是 no_face"

# 3. 面名不在名册上 -> face_unknown（修法是改拼错的名字，不是派人）。
out="$(run 'mystery_rule|这个面不存在')"
rc=$?
report "$rc" "1" "面名不在名册 -> 退 1"
has "$out" "unowned_rule=mystery_rule:face_unknown" "面名不在名册的理由是 face_unknown"

# 4. 面在名册上、面主一格是空的 -> owner_vacant（修法是派人，不是改标签）。
printf '# fixture\n任务管理\tface\toperator\t8b2\n资源管理\tface\t\t-\n' >"$work/roster.tsv"
out="$(run 'host_pressure_cpu_high|资源管理' "$work/roster.tsv")"
rc=$?
report "$rc" "1" "面主缺位 -> 退 1"
has "$out" "unowned_rule=host_pressure_cpu_high:owner_vacant" "面主缺位的理由是 owner_vacant"

# 4b. 同一个面有人管时是绿的——上面那一格不能是因为标签写错了才红的。
out="$(run 'task_router_claim_stall|任务管理' "$work/roster.tsv")"
rc=$?
report "$rc" "0" "同一份名册里有人管的面 -> 绿"

# 5. 名册读不到 -> 退 3（看不了不是一致）。
out="$(run 'x|' "$work/does-not-exist.tsv" 2>&1)"
rc=$?
report "$rc" "3" "名册读不到 -> 退 3"
has "$out" "cannot read the face roster" "名册读不到时说明是哪一份"

# 6. 名册空 -> 退 3（空名册会让每一行都读成 face_unknown，那是错的判词）。
printf '# 只有注释\n' >"$work/empty.tsv"
out="$(run 'x|' "$work/empty.tsv" 2>&1)"
rc=$?
report "$rc" "3" "空名册 -> 退 3"

# 7. --prometheus 模式下，理由作为标签出现（点名要能被 PromQL 选出来）。
out="$(run 'a_rule|
b_rule|不存在的面' "$ROSTER" --prometheus)"
has "$out" 'cogneva_alert_ownership_unowned_rule{rule="a_rule",reason="no_face"} 1' \
    "prometheus 模式把理由印成标签"
has "$out" 'reason="face_unknown"' "prometheus 模式区分第二种理由"
has "$out" "cogneva_alert_ownership_measured 1" "measured 序列在"

# 8. 表里一条 firing 都没有 -> 绿、分母为 0（空的表是合法的答案，不是读不到）。
out="$(run '')"
rc=$?
report "$rc" "0" "没有 firing 行 -> 退 0"
has "$out" "firing=0 unowned=0" "空表读成 0 而不是读不到"

# 9. 用法不对 -> 退 2。
bash "$SCRIPT" --bogus >/dev/null 2>&1
rc=$?
report "$rc" "2" "未知参数 -> 退 2"

printf '\n%s passed, %s failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
