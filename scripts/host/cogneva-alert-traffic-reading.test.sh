#!/usr/bin/env bash
# principle: feedback_an_account_table_needs_a_reading_of_its_own_traffic
# 告警账流量读数（`scripts/host/cogneva-alert-traffic-reading.sh`）的定向测试。
#
# 这一格判的是「这张表被写得多快、写下的行活了多久」。两种坏法分开数、分开反：
#   - 行数多：一小时几十行，读表的人只剩「又来了」；
#   - 短命行多：写下去一分钟内就收回——抖动、生命周期、进程刚起来的那一拍。
# 一次 17 行的按对象爆发在「行数」上不算多（一小时 17 行），只有短命那一档抓得住；反过来
# 同一件事每十分钟重开一次，每行都活得挺久，只有行数抓得住。所以每一格只反一个方向，
# 其余保持绿——如果它红的不是自己那一格，测试会看出来。
#
# 夹具全部走注入：这份生产者只做「读一张表、判一次、印序列」，判它不需要真集群。
set -uo pipefail
# 外层会话可能导出着它自己的私有索引；夹具不建仓，但这条规矩同族一律照抄。
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PRODUCER="$HERE/cogneva-alert-traffic-reading.sh"
pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
no() { printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; fail=$((fail + 1)); }
ck() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "expected [$3] got [$2]"; fi; }
ck_has() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then ok "$1"; else no "$1" "missing [$3] in [$2]"; fi; }
ck_not() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then no "$1" "unexpected [$3] in [$2]"; else ok "$1"; fi; }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "exit $2, expected $3"; fi; }

run() { # $1=注入行 其余=环境；stdout 给调用者，退出码也传出去
  local rows="$1"
  shift
  env COGNEVA_ALERT_TRAFFIC_ROWS="$rows" "$@" bash "$PRODUCER" 2>/dev/null
}

# 1. 安静的窗口：一条规则一行、活了几百秒。
rows='ok_rule|ok_rule:key=1|600'
out="$(run "$rows")"; rc=$?
ck_rc "一行、活得久 ⇒ 绿" "$rc" 0
ck_has "印出这条规则的行数" "$out" "rule=ok_rule rows=1"
ck_has "没有短命行" "$out" "short_lived=0"
ck_not "不点名任何规则" "$out" "noisy_rules="

# 2. 按对象爆发：一拍里 17 个不同的键、每条一分钟内收回。
#    「行数 17」单独看不算多，短命那一档才是它真正说的话。
burst=""
for i in $(seq 1 17); do burst="${burst}face_rule|face_rule:face=f$i|30
"; done
out="$(run "$burst")"; rc=$?
ck_rc "按对象爆发 ⇒ 红" "$rc" 1
ck_has "17 行" "$out" "rule=face_rule rows=17 episodes=17"
ck_has "17 条都是短命" "$out" "short_lived=17"
ck_has "点名这条规则" "$out" "noisy_rules=face_rule"

# 3. 同一件事反复重开：13 行同一个键、每行活得挺久。
#    短命那一档是 0，只有行数抓得住。
same=""
for _ in $(seq 1 13); do same="${same}flap_rule|flap_rule:key=1|600
"; done
out="$(run "$same")"; rc=$?
ck_rc "同一个键反复重开 ⇒ 红" "$rc" 1
ck_has "行数点是同一条规则" "$out" "rule=flap_rule rows=13 episodes=1 busiest=13"
ck_has "短命余数还是 0" "$out" "short_lived=0"

# 4. 界上不越界：12 行、8 条短命都取「大于」才红。
at=""
for i in $(seq 1 12); do
  if [ "$i" -le 8 ]; then at="${at}edge_rule|edge_rule:k=$i|20
"; else at="${at}edge_rule|edge_rule:k=$i|600
"; fi
done
out="$(run "$at")"; rc=$?
ck_rc "正好在界上 ⇒ 绿" "$rc" 0
ck_has "12 行、8 条短命" "$out" "rule=edge_rule rows=12 episodes=12"
ck_has "短命计数对得上" "$out" "short_lived=8"

# 5. 未 resolve 的行不是短命：它还在响，是「一件事开着」，不是「写了又收回」。
open=""
for i in $(seq 1 5); do open="${open}open_rule|open_rule:k=$i|-1
"; done
out="$(run "$open")"; rc=$?
ck_rc "开着的行 ⇒ 绿" "$rc" 0
ck_has "行数照数" "$out" "rule=open_rule rows=5"
ck_has "一条都不算短命" "$out" "short_lived=0"

# 6. 空窗口是合法答案：窗口里一行都没写 ⇒ 仍然 measured=1、绿、没有逐规则序列。
out="$(run "")"; rc=$?
ck_rc "空窗口 ⇒ 绿" "$rc" 0
ck_has "仍然说这一拍读到了" "$out" "measured=1"
if grep -q '^rule=' < <(printf '%s\n' "$out"); then
  no "没有逐规则的行" "unexpected per-rule line in [$out]"
else
  ok "没有逐规则的行"
fi

# 7. 解析不了的行走 3，一条序列都不印——「读不到」必须长得像读不到。
out="$(run 'garbage-line-without-pipes')"; rc=$?
ck_rc "坏行 ⇒ 读不到" "$rc" 3
ck "坏行时不印任何序列" "$out" ""

# 8. Prometheus 暴露格式：逐规则标签带上规则名，判词单独一格。
out="$(COGNEVA_ALERT_TRAFFIC_ROWS="$burst" bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_has "暴露格式带 HELp" "$out" "# HELP cogneva_alert_traffic_rows"
ck_has "逐规则标签" "$out" 'cogneva_alert_traffic_rows{rule="face_rule"} 17'
ck_has "点名序列" "$out" 'cogneva_alert_traffic_noisy_rule{rule="face_rule"} 1'
ck_has "判词一格" "$out" "cogneva_alert_traffic_noisy 1"

# 9. 界是读数自己印出来的：改注入的界，判词跟着变，不需要改规则。
out="$(COGNEVA_ALERT_TRAFFIC_ROWS="$burst" COGNEVA_ALERT_TRAFFIC_MAX_ROWS=30 \
  COGNEVA_ALERT_TRAFFIC_MAX_SHORT_LIVED=30 bash "$PRODUCER" 2>/dev/null)"; rc=$?
ck_rc "把界抬到 30 ⇒ 同一份表转绿" "$rc" 0
ck_has "印出来的界跟着走" "$out" "bound_rows_per_rule=30"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
