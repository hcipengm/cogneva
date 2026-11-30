#!/usr/bin/env bash
# 两写者判词分歧读数（`scripts/host/cogneva-alert-writer-divergence-reading.sh`）的定向测试。
#
# 这一格判的是「应用 Pod 与进化 Pod 各自评同一份规则、写同一张表，结论有没有相反」。它要抓的
# 是别的读数看不见的那一态：`alerts` 一行只留最后写入者的判词，两个人吵起来时表里只看得见
# 「谁最后写的」，一行刚被一方解决、下一拍又被另一方点亮，逐行读数把它读成一个正常的当前状态。
#
# 测试钉住的几件事，每一条都是这份读数写错时的样子：
#   - 同 role 的两具身体（一次滚动）被当成两个写者 ⇒ 每滚一次都报假分歧；
#   - 停了的写者被算成活写者 ⇒ 它碰过的每个键留一条永久假分歧；
#   - 分母 `shared_keys` 不印 ⇒ 「两个桥根本没在看同一批键」与「大家都同意」同形；
#   - 读不到当成 0 ⇒「没有分歧」与「读不出来」同形；
#   - 迁移前写下的行（role 空）被算成解析失败 ⇒ 几条残留把整格钉死在退 3，永远读不出来；
#   - `dedup_key` 里本来就有的 `|` 被当成列分隔 ⇒ 六行真实数据把整格读数关掉（现网实测过）。
# 夹具全部走注入：这份生产者只做「读一张表、判一次、印序列」，判它不需要真集群。
set -uo pipefail
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PRODUCER="$HERE/cogneva-alert-writer-divergence-reading.sh"
pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
no() { printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; fail=$((fail + 1)); }
ck() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "expected [$3] got [$2]"; fi; }
ck_has() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then ok "$1"; else no "$1" "missing [$3] in [$2]"; fi; }
ck_not() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then no "$1" "unexpected [$3] in [$2]"; else ok "$1"; fi; }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "exit $2, expected $3"; fi; }
# 取 key=value 那段里某个键的值（空格分隔的若干 key=value 中的一项）
val() {
  printf '%s\n' "$1" | tr ' ' '\n' | grep -F -- "$2=" | head -1 | cut -d= -f2-
}

# 注入行的五列与生产者从 psql 取的一致：dedup_key|writer|role|state|age_seconds
run() { # $1=注入行 其余=环境
  local rows="$1"; shift
  env COGNEVA_ALERT_WRITER_ASSERTIONS="$rows" "$@" bash "$PRODUCER" 2>/dev/null
}

# 1. 两个部署说反话：应用说还在响，进化说已经好了。这正是 `alerts` 上不留痕的那一态。
out="$(run 'rule_a:one|app-0|cogneva|firing|20
rule_a:one|evo-0|cogneva-evolution|resolved|15')"; rc=$?
ck_rc "两个部署判词相反 ⇒ 红" "$rc" 1
ck "分母说这个键两个部署都在看" "$(val "$out" shared_keys)" 1
ck "判词数 1" "$(val "$out" divergence)" 1
ck_has "点名那个键，并说出两边各是什么" "$out" "conflicts=rule_a:one(cogneva=firing,cogneva-evolution=resolved)"
ck "两个写者都算活" "$(val "$out" live)" 2
ck "两个部署都算活" "$(val "$out" roles)" 2

# 2. 两边说同一句话：同一个键上意见一致，不是分歧——红必须只由「相反」触发。
out="$(run 'rule_a:one|app-0|cogneva|firing|20
rule_a:one|evo-0|cogneva-evolution|firing|15')"; rc=$?
ck_rc "两个部署都说是 firing ⇒ 绿" "$rc" 0
ck "分母仍然是 1（两个部署都在看它）" "$(val "$out" shared_keys)" 1
ck "判词是 0" "$(val "$out" divergence)" 0
ck_not "不点名任何键" "$out" "conflicts="

# 3. 一次滚动：同 role 的两具身体同时活着、结论相反。那是交接的影子，不是两个写者。
out="$(run 'rule_a:one|app-old|cogneva|firing|40
rule_a:one|app-new|cogneva|resolved|10
rule_a:one|evo-0|cogneva-evolution|resolved|15')"; rc=$?
ck_rc "同 role 的两具身体不算两个写者 ⇒ 绿" "$rc" 0
ck "分母按 role 算（应用＋进化＝2）" "$(val "$out" shared_keys)" 1
ck "旧的那具被新的一具盖掉" "$(val "$out" divergence)" 0

# 4. 停了的写者：进化 Pod 一小时前就滚掉了，它最后那句旧判词不能算活着。
out="$(run 'rule_a:one|app-0|cogneva|firing|10
rule_a:one|evo-old|cogneva-evolution|resolved|3600')"; rc=$?
ck_rc "停了的写者不参与判 ⇒ 绿" "$rc" 0
ck "活写者只剩一个" "$(val "$out" live)" 1
ck "分母是 0：没人跟它吵" "$(val "$out" shared_keys)" 0

# 5. 两个桥根本没在看同一批键：分母 0，判词 0 什么也不说明——所以两个数都得印。
out="$(run 'rule_a:one|app-0|cogneva|firing|10
rule_b:two|evo-0|cogneva-evolution|resolved|10')"; rc=$?
ck_rc "各看各的键 ⇒ 绿" "$rc" 0
ck "分母 0" "$(val "$out" shared_keys)" 0
ck "判词 0" "$(val "$out" divergence)" 0
ck "两个写者都活着（沉默不是没人写）" "$(val "$out" live)" 2

# 6. 窗口边界两个方向都要对：正好等于窗口还算活着，多一秒就是停了。
out="$(run 'rule_a:one|app-0|cogneva|firing|300
rule_a:one|evo-0|cogneva-evolution|resolved|300' COGNEVA_ALERT_WRITER_WINDOW_SECONDS=300)"; rc=$?
ck_rc "正好等于窗口 ⇒ 两个都还活着、判红" "$rc" 1
out="$(run 'rule_a:one|app-0|cogneva|firing|301
rule_a:one|evo-0|cogneva-evolution|resolved|300' COGNEVA_ALERT_WRITER_WINDOW_SECONDS=300)"; rc=$?
ck_rc "多一秒的那个已经停了 ⇒ 只剩一个写者、判绿" "$rc" 0
ck "窗口默认值是 300" "$(val "$(run 'rule_a:one|app-0|cogneva|firing|10')" divergence_window_seconds)" 300

# 7. 空表是合法绿（表建好了、还没有写者写过），不是读不到。
out="$(run '')"; rc=$?
ck_rc "空表 ⇒ 绿" "$rc" 0
ck "仍然印 measured" "$(val "$out" divergence_measured)" 1
ck "判词行 0" "$(val "$out" assertions)" 0

# 8. 解析不了的行 ⇒ 退 3、一条序列都不印：读不出来与没有分歧不同形。
out="$(run 'garbage-without-separators')"; rc=$?
ck_rc "坏行 ⇒ 退 3" "$rc" 3
ck "一条序列都不印" "$out" ""

# 9. prometheus 模式：判词与点名都带前缀，且 help/type 各一行。
out="$(COGNEVA_ALERT_WRITER_ASSERTIONS='rule_a:one|app-0|cogneva|firing|20
rule_a:one|evo-0|cogneva-evolution|resolved|15' bash "$PRODUCER" --prometheus 2>/dev/null)"
ck_has "判词序列带前缀" "$out" "cogneva_alert_writer_divergence 1"
ck_has "点名序列带键" "$out" 'cogneva_alert_writer_conflict{dedup_key="rule_a:one"} 1'
ck_has "分母也有序列" "$out" "cogneva_alert_writer_shared_keys 1"
ck_has "type 行" "$out" "# TYPE cogneva_alert_writer_divergence gauge"

# 10. 迁移前写下的行（`role` 空）不是坏行：它们说「有一行，但不知道是哪个部署写的」。
# 当成解析失败就等于让几条残留把整格永久钉在退 3 上，而退 3 与「没有分歧」在面板上同形——
# 现网真有过这样的三条：表在 `role` 列存在之前就被建出来，迁移把它们回填成空串。
out="$(run 'agent_unhealthy:test-stale-abc|unknown-writer||firing|30
agent_unhealthy:test-fresh-abc|unknown-writer||firing|30
some_other_rule:test-stale-abc|unknown-writer||firing|30')"; rc=$?
ck_rc "只有空 role 的行 ⇒ 绿，不是退 3" "$rc" 0
ck "它们照样算进表里的行数" "$(val "$out" assertions)" 3
ck "但不进判词" "$(val "$out" live)" 0
ck "分母 0：它们不知道自己是哪个部署" "$(val "$out" shared_keys)" 0
ck "单独印一格点名这些残留" "$(val "$out" roleless)" 3

# 11. 残留混在两个部署的判词里：不让分母变大、不改判词，只自己涨。
out="$(run 'rule_a:one|app-0|cogneva|firing|20
rule_a:one|evo-0|cogneva-evolution|resolved|15
rule_a:one|unknown-writer||firing|10')"; rc=$?
ck_rc "残留不改变「两个部署说反话」这个判词" "$rc" 1
ck "分母仍按 role 算" "$(val "$out" shared_keys)" 1
ck "判词仍是 1" "$(val "$out" divergence)" 1
ck "残留自己计数" "$(val "$out" roleless)" 1

# 12. 键里本来就带 `|`：`llm_calls_all_failing:upstream=…|k3` 这种形状是上游名与模型名
# 拼出来的，现网表里真有六行。从左往右拆会把它们读成六列、判成解析不了，整格退 3。
out="$(run 'llm_calls_all_failing:upstream=https://api.kimi.com/coding/v1|k3|app-0|cogneva|firing|20
llm_calls_all_failing:upstream=https://api.kimi.com/coding/v1|k3|evo-0|cogneva-evolution|resolved|15')"; rc=$?
ck_rc "带 | 的键照常判红，不是退 3" "$rc" 1
ck "一个键仍是一个键（分母 1）" "$(val "$out" shared_keys)" 1
ck "判词 1" "$(val "$out" divergence)" 1
ck_has "点名时键是完整的" "$out" \
  "llm_calls_all_failing:upstream=https://api.kimi.com/coding/v1|k3(cogneva=firing,cogneva-evolution=resolved)"

# 13. 字段数不对仍然退 3：空 role 是已知形状，不是「解析不了」的兜底。
out="$(run 'rule_a:one|app-0|cogneva|firing')"; rc=$?
ck_rc "少一列的真坏行仍退 3" "$rc" 3
ck "且一条序列都不印" "$out" ""

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
