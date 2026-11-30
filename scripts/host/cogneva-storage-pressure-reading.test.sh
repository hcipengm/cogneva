#!/usr/bin/env bash
# `cogneva-storage-pressure-reading.sh` 的离线测试：只喂注入的行，不连集群。
#
# 判的是「这条事实有没有读面」这件事本身：
#   1. 没有提出、也没有处置 ⇒ 仍印 measured=1 与两个 0，不把「没有事实」印成「读不到」；
#   2. 提出过、还没处置 ⇒ raised_unanswered=1，并把触发的条件逐条印出来；
#   3. 处置晚于提出 ⇒ raised_unanswered=0，决定词跟着印；
#   4. 提出晚于处置 ⇒ 1（上一次的决定回答不了这一次）；
#   5. 提及时量不到的条件数单独成格（unread_total），不混进 triggered；
#   6. 行解不开 ⇒ 3，不冒充「没有事实」。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-storage-pressure-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" <<<"$3"; then ok "$1"; else
  printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -20 >&2; fail=$((fail + 1)); fi; }
ck_not() { if grep -qF -- "$2" <<<"$3"; then
  printf 'FAIL- %s\n        不该含：%s\n' "$1" "$2" >&2; fail=$((fail + 1)); else ok "$1"; fi; }

run() { # <行们> [模式]
    COGNEVA_STORAGE_PRESSURE_ROWS="$1" bash "$script" "${2:---key-value}" 2>&1
}

# ---- 1. 没有事实：读到了，且没有提出 --------------------------------
out=$(run ''); rc=$?
ck_rc "没有事实也算读到了 ⇒ 0" 0 "$rc"
ck_has "measured=1（不是读不到）" "measured=1" "$out"
ck_has "没人提出过 ⇒ unanswered 0" "raised_unanswered=0" "$out"
ck_not "没有提出就不印它的年龄" "raised_age_seconds" "$out"

# ---- 2. 提出过、还没处置 --------------------------------------------
out=$(run 'raised|2000|append_latency,stream_lag|growth|')
ck_has "提出还在等人回答 ⇒ 1" "raised_unanswered=1" "$out"
ck_has "触发的条件逐条印" "triggered=append_latency,stream_lag" "$out"
ck_has "量不到的条件单独数" "unread_total=1" "$out"
ck_has "提出有年龄" "raised_age_seconds" "$out"

# ---- 3. 处置晚于提出 ------------------------------------------------
out=$(run "$(printf 'decided|2000|||keep\nraised|1000|vacuum||')")
ck_has "处置晚于提出 ⇒ 不欠回答" "raised_unanswered=0" "$out"
ck_has "决定词印出来" "last_decision=keep" "$out"
ck_has "处置有年龄" "decided_age_seconds" "$out"

# ---- 4. 提出晚于处置：上一次的决定回答不了这一次 --------------------
out=$(run "$(printf 'raised|2000|growth||\ndecided|1000|||front')")
ck_has "新的提出在等回答 ⇒ 1" "raised_unanswered=1" "$out"

# ---- 5. prometheus 形态：判词缺省仍是值，不冒充判词 ----------------
out=$(run 'decided|1000|||front' --prometheus)
ck_has "决定词是带标签的序列" 'storage_pressure_last_decision{decision="front"} 1' "$out"
ck_has "读面自身也有 measured" "storage_pressure_measured 1" "$out"

# ---- 6. 行解不开 ⇒ 3 ------------------------------------------------
out=$(run 'raised|not-a-time|||'); rc=$?
ck_rc "时刻解不开 ⇒ 3" 3 "$rc"
ck_not "不冒充「没有事实」" "measured=1" "$out"
out=$(run 'raised|2000'); rc=$?
ck_rc "列数不对 ⇒ 3" 3 "$rc"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
