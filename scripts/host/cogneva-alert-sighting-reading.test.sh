#!/usr/bin/env bash
# principle: feedback_an_open_row_does_not_mean_the_condition_still_holds
# 告警行「还在不在被看」读数（`scripts/host/cogneva-alert-sighting-reading.sh`）的定向测试。
#
# 这一格判的是「表里正 firing 的那一行，还有没有写者在看它」，判据是 `last_seen_at` 超过窗口
# 没有推进。它要抓的是另外两条读数都看不见的那种行：条件早已不成立，只是打开它的写者再也没
# 回来关它——这种行在 `alert_mirror`/`alert_attention` 上是一个完全正常的、进行中的告警。
#
# 测试钉住的几件事，每一条都是这份读数写错时的样子：
#   - 窗口边界差一秒 ⇒「刚冻」与「还在被看」同形；
#   - 按规则名去重 ⇒ 三条没人看的行读成「一件事」；
#   - 没有 `last_seen_at` 的行被当成「刚被看过」⇒ 最该点名的那一档沉默；
#   - 读不到当成 0 ⇒「没有孤儿」与「读不出来」同形。
# 夹具全部走注入：这份生产者只做「读一张表、判一次、印序列」，判它不需要真集群。
set -uo pipefail
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PRODUCER="$HERE/cogneva-alert-sighting-reading.sh"
pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
no() { printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; fail=$((fail + 1)); }
ck() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "expected [$3] got [$2]"; fi; }
ck_has() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then ok "$1"; else no "$1" "missing [$3] in [$2]"; fi; }
ck_not() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then no "$1" "unexpected [$3] in [$2]"; else ok "$1"; fi; }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "exit $2, expected $3"; fi; }

# 注入行的两列与生产者从 psql 取的一致：rule|age_seconds（负的 age＝这一行没有 last_seen_at）
run() { # $1=注入行 其余=环境
  local rows="$1"; shift
  env COGNEVA_ALERT_SIGHTING_ROWS="$rows" "$@" bash "$PRODUCER" 2>/dev/null
}

# 1. 安静的窗口：一条 firing，刚被写者看过。
out="$(run 'some_rule|30')"; rc=$?
ck_rc "刚被看过 ⇒ 绿" "$rc" 0
ck_has "表里有一条 firing" "$out" "firing=1"
ck_has "没人看的是 0" "$out" "unsighted=0"
ck_has "最老无人看年龄是 0" "$out" "oldest_unsighted_age_seconds=0"
ck_not "不点名任何规则" "$out" "unsighted_rules="
ck_has "判词用的窗口印出来" "$out" "window_seconds=900"

# 2. 真正的孤儿：一层写者都不在了。
out="$(run 'pod_restarting_repeatedly|7200')"; rc=$?
ck_rc "两小时没被看过 ⇒ 红" "$rc" 1
ck_has "点名这条规则" "$out" "unsighted_rules=pod_restarting_repeatedly(1)"
ck_has "年龄按行读出来" "$out" "oldest_unsighted_age_seconds=7200"

# 3. 窗口边界：正好等于窗口还算被看过，多一秒就是没人看了——两个方向都要对，
#    否则「把窗口从 900 改成 899」这种改法在测试里看不出来。
out="$(run 'edge_rule|900' COGNEVA_ALERT_SIGHTING_WINDOW_SECONDS=900)"
ck_rc "正好等于窗口 ⇒ 还绿" "$?" 0
out="$(run 'edge_rule|901' COGNEVA_ALERT_SIGHTING_WINDOW_SECONDS=900)"
ck_rc "比窗口多一秒 ⇒ 红" "$?" 1

# 4. 没有 `last_seen_at` 的行按**最老**算，不是按最新：它是从来没被谁看见过的那一档。
out="$(run 'never_seen|-1')"; rc=$?
ck_rc "没有 last_seen_at ⇒ 红" "$rc" 1
ck_has "点名" "$out" "unsighted_rules=never_seen(1)"
ck_has "年龄印成负数（没有时间戳，不是 0 秒）" "$out" "oldest_unsighted_age_seconds=-1"

# 5. 按**行**数，不是按规则名去重：同一条规则在两个标签集上各开一行，就是两件事没人看。
out="$(run 'same_rule|7200
same_rule|7200
same_rule|10')"; rc=$?
ck_rc "两行孤儿 ⇒ 红" "$rc" 1
ck_has "两行都算进 unsighted" "$out" "unsighted=2"
ck_has "点名按行数" "$out" "unsighted_rules=same_rule(2)"
ck_has "第三行刚被看过，不进点名" "$out" "firing=3"

# 6. 只数 firing 的行：注入面只给 firing，这里守的是「空表是合法答案」——
#    一条 firing 都没有不是读不到，也不该红。
out="$(run '')"; rc=$?
ck_rc "空表 ⇒ 绿" "$rc" 0
ck_has "firing 是 0" "$out" "firing=0"
ck_has "unsighted 是 0" "$out" "unsighted=0"

# 7. Prometheus 模式：序列名与告警规则里用的一致，标签是规则名、值是行数。
out="$(env COGNEVA_ALERT_SIGHTING_ROWS='stuck_rule|7200
stuck_rule|7200' bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_has "印出判词序列" "$out" "cogneva_alert_sighting_unsighted 2"
ck_has "点名标签的值是行数" "$out" 'cogneva_alert_sighting_unsighted_rule{rule="stuck_rule"} 2'
ck_has "窗口序列" "$out" "cogneva_alert_sighting_window_seconds 900"

# 8. 读不到必须长得像读不到：一行坏行 ⇒ 退 3，而不是当成「没有孤儿」。
out="$(env COGNEVA_ALERT_SIGHTING_ROWS='broken_row_without_pipe' bash "$PRODUCER" 2>/dev/null)"; rc=$?
ck_rc "坏行 ⇒ 读不到（3）" "$rc" 3
ck_not "读不到时不印任何序列（不印 0）" "$out" "unsighted="

# 9. 用法不对是 2，不是 1（1 的意思是「读到了，且判红」）。
bash "$PRODUCER" --nonsense >/dev/null 2>&1
ck_rc "未知参数 ⇒ 2" "$?" 2

printf '\ncogneva-alert-sighting-reading.test: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
