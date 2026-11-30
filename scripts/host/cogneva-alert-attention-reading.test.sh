#!/usr/bin/env bash
# principle: feedback_a_verdict_must_not_count_its_own_output
# 告警读者腿读数（`scripts/host/cogneva-alert-attention-reading.sh`）的定向测试。
#
# 这一格判的是「进了 `alerts` 表的东西有没有人看过」，判据是 `acknowledged_at` 为空且响了
# 超过窗口的行。它此前**一份测试都没有**，于是它自己的两种坏法都只能靠人去读脚本发现：
#   - 判词把「判它自己」的那一条算进输入 ⇒ 永远为真，永远回不到绿；
#   - 窗口边界差一秒 ⇒ 「刚过窗口」与「还没过窗口」同形。
# 夹具全部走注入：这份生产者只做「读一张表、判一次、印序列」，判它不需要真集群。
set -uo pipefail
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PRODUCER="$HERE/cogneva-alert-attention-reading.sh"
pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
no() { printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; fail=$((fail + 1)); }
ck() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "expected [$3] got [$2]"; fi; }
ck_has() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then ok "$1"; else no "$1" "missing [$3] in [$2]"; fi; }
ck_not() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then no "$1" "unexpected [$3] in [$2]"; else ok "$1"; fi; }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "exit $2, expected $3"; fi; }

# 注入行的四列与生产者从 psql 取的一致：rule|age|acked|notified
run() { # $1=注入行 其余=环境
  local rows="$1"; shift
  env COGNEVA_ALERT_ATTENTION_ROWS="$rows" "$@" bash "$PRODUCER" 2>/dev/null
}

# 1. 安静的窗口：一条 firing、已确认、响了很久。
out="$(run 'some_rule|9999|t|t')"; rc=$?
ck_rc "已确认 ⇒ 绿" "$rc" 0
ck_has "表里有一条 firing" "$out" "firing=1"
ck_has "未确认是 0" "$out" "unacknowledged=0"
ck_not "不点名任何规则" "$out" "unattended_rules="

# 2. 真的没人接：一条没确认、超过窗口。
out="$(run 'some_rule|9999|f|t')"; rc=$?
ck_rc "超窗未确认 ⇒ 红" "$rc" 1
ck_has "点名这条规则" "$out" "unattended_rules=some_rule"

# 3. 窗口边界：刚过与还没过各判一次，两个方向都要对。
out="$(run 'edge_rule|1801|f|t' COGNEVA_ALERT_ATTENTION_WINDOW_SECONDS=1800)"
ck_rc "比窗口多一秒 ⇒ 红" "$?" 1
out="$(run 'edge_rule|1800|f|t' COGNEVA_ALERT_ATTENTION_WINDOW_SECONDS=1800)"
ck_rc "正好等于窗口 ⇒ 还绿" "$?" 0

# 4. **判词不能把自己算进去**。只剩 `CognevaAlertUnattended` 一条没人接时，
#    判词必须绿——它的输入应当是「别处有没有人没接」，不是「它自己还在响」。
#    这一格若红，那条规则一旦点着就永远点着，而一条永远红的判词与没有判词同价。
out="$(run 'CognevaAlertUnattended|99999|f|t')"; rc=$?
ck_rc "只剩判词自己那条 ⇒ 绿" "$rc" 0
ck_has "它自己那几行单独数出来" "$out" "meta_unacknowledged=1"
ck_not "不把自己点成 unattended" "$out" "unattended_rules="

# 5. 反向对照：判词自己 + 另一条都不确认 ⇒ 仍要红，且点名的是**另一条**。
out="$(run 'CognevaAlertUnattended|99999|f|t
other_rule|99999|f|t')"; rc=$?
ck_rc "自己 + 别人 ⇒ 红" "$rc" 1
ck_has "点名另一条" "$out" "unattended_rules=other_rule"
ck_not "判词里没有它自己" "$out" "unattended_rules=CognevaAlertUnattended"

# 6. 名字可覆盖：规则改名后判词跟着改，而不是悄悄回到自指。
out="$(run 'RenamedMeta|99999|f|t' COGNEVA_ALERT_ATTENTION_META_RULE=RenamedMeta)"; rc=$?
ck_rc "覆盖后的名字也剔除" "$rc" 0
ck_has "按新名字数进 meta" "$out" "meta_unacknowledged=1"

# 7. Prometheus 模式：序列名对得上租约，且 `unattended_rule` 里没有判词自己。
out="$(env COGNEVA_ALERT_ATTENTION_ROWS='CognevaAlertUnattended|99999|f|t' \
        bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_has "印出 meta 序列" "$out" "cogneva_alert_attention_meta_unacknowledged 1"
ck_not "不印自己的 unattended_rule 标签" "$out" 'unattended_rule{rule="CognevaAlertUnattended"}'

# 8. 读不到必须长得像读不到：一行坏行 ⇒ 退 3，而不是当成「没人接」或「没人」。
out="$(env COGNEVA_ALERT_ATTENTION_ROWS='broken_row_without_pipes' bash "$PRODUCER" 2>/dev/null)"; rc=$?
ck_rc "坏行 ⇒ 读不到（3）" "$rc" 3

# 9. **机器接过的也算有人接**。`signal_watcher` 给每条 firing 告警开任务，而它**永远不写**
#    `acknowledged_at`——只看人那一格，系统一旦恢复自愈，这条判词就会在「每条告警都被机器
#    接走」的健康态上永远亮着。永远亮的判词与没有判词同价，所以第五列 `filed` 必须把
#    「机器接了」和「谁都没接」分开，且判词用的是两者的并集。
out="$(run 'machine_took_it|99999|f|t|t')"; rc=$?
ck_rc "机器接了 ⇒ 绿（不是无人接）" "$rc" 0
ck_has "机器接手的行数单独印" "$out" "filed=1"
ck_has "人没接仍然是 1（两个问题分开数）" "$out" "unacknowledged=1"
ck_not "不点名它" "$out" "unattended_rules="

# 10. 两格都缺才是无人接；窗口边界仍然按「最老的那条无人接」算。
out="$(run 'nobody_took_it|99999|f|t|f')"; rc=$?
ck_rc "人机都没接 ⇒ 红" "$rc" 1
ck_has "点名" "$out" "unattended_rules=nobody_took_it"
ck_has "最老的无人接年龄跟着判词走" "$out" "oldest_unattended_age_seconds=99999"
out="$(run 'both_took_it|99999|t|t|t')"; rc=$?
ck_rc "两边都接了 ⇒ 绿" "$rc" 0
ck_has "两种接手各印一格" "$out" "acknowledged=1 filed=1"

# 11. 旧的四列形状仍然按「没有任务」读：缺第五列是一种读法，不是坏行。
out="$(run 'legacy_four_cols|99999|f|t')"; rc=$?
ck_rc "四列旧形状 ⇒ 仍红（按没人接读）" "$rc" 1
ck_has "四列时 filed 是 0" "$out" "filed=0"

printf '\ncogneva-alert-attention-reading.test: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
