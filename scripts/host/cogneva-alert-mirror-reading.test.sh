#!/usr/bin/env bash
# principle: feedback_a_reader_must_know_which_gaps_its_writer_skips_by_design
# principle: feedback_a_ledger_that_only_selects_its_own_rows_is_not_an_account_of_everything
# principle: feedback_a_secondary_probe_that_fails_must_not_read_as_zero_nor_take_the_whole_reading_down
# principle: feedback_a_gap_reading_needs_the_declaration_side_as_its_denominator
# principle: feedback_a_gap_verdict_and_the_writer_that_closes_it_must_read_one_view
# 告警镜像读数（`scripts/host/cogneva-alert-mirror-reading.sh`）的定向测试。
#
# 这一格判的是**四种红彼此不同形**：配置没生效、清单没上集群、抄漏了、停住了。它们都对
# 应同一句话「规则在响、表里没有」，但修法完全不同（重新部署 / 重跑 apply / 查这一拍为
# 什么没写进去 / 查进程还看不看它）。合并成一个数，读数只能说「坏了」，说不出该动哪一头。
# 于是每一格只反一个方向，其余三格都保持绿——如果它红的不是自己那一格，测试会看出来。
#
# 夹具全部走注入：这份生产者只做「读四路、判一次、印序列」，判它不需要真集群。
set -uo pipefail
# Generated observability tree: regenerate at read time (never committed).
_obs_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
while [ "${_obs_root}" != "/" ] && [ ! -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; do
  _obs_root="$(dirname "${_obs_root}")"
done
if [ -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; then
  bash "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" --ensure "${_obs_root}" >/dev/null 2>&1 || true
fi

# 外层会话可能导出着它自己的私有索引；夹具不建仓，但这条规矩同族一律照抄。
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PRODUCER="$HERE/cogneva-alert-mirror-reading.sh"
pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
no() { printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; fail=$((fail + 1)); }
ck() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "expected [$3] got [$2]"; fi; }
# 「这段字节里有没有这句话」用 bash 自己的 `case` 判，不支一个 `printf | grep -qF` 出去。
# 为什么（2026-11-02 与更早一次实测）：那一支在宿主被压满时判出过与**自己的证据相反**的
# FAIL——日志里写着 `missing [unconfigured=0] in [... unconfigured=0 ...]`，待找的那句明明
# 在印出来的那一段里。一条用量尺去量的判词，量尺自己是第二个进程：它没跑起来（fork 不到、
# 被信号带走）时拿回来的是「没跑成」，而这里被当成「没匹配上」。两份日志里一共量到四次，
# 四次都把在的读成不在——那就不是偶发，是判据的形状错了。`case` 的 `*"$3"*` 是逐字子串，与
# `grep -F` 同一语义，而起的是 bash 自己，没有第二个进程可失败。
ck_has() { case "$2" in *"$3"*) ok "$1" ;; *) no "$1" "missing [$3] in [$2]" ;; esac; }
ck_not() { case "$2" in *"$3"*) no "$1" "unexpected [$3] in [$2]" ;; *) ok "$1" ;; esac; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# 树上的声明面：两条带标记的规则。开头那条注释是**有意的**——它原样抄了真实规则库的头几行
# （「每条规则都带 `cogneva_io_managed: "true"`」），用来钉住「数名字而不是数带标记的行」：
# 按行数的第一版把这条注释算成第三条规则，于是一条健康的树被读成「有一条没 apply」。
repo="$work/repo"
mkdir -p "$repo/deploy/observability/manifests"
cat >"$repo/deploy/observability/manifests/15.yaml" <<'EOF'
# 每条规则都带 `cogneva_io_managed: "true"`：这份文件里的告警归镜像管。
groups:
  - name: g
    rules:
      - alert: RuleA
        labels:
          cogneva_io_managed: "true"
      - alert: RuleB
        labels:
          cogneva_io_managed: "true"
EOF

config_on="$work/config-on.json"
cat >"$config_on" <<'EOF'
{"observability": {"infra_watch": {"mirror_alerts": {"label": "cogneva_io_managed", "value": "true"}}}}
EOF
config_off="$work/config-off.json"
cat >"$config_off" <<'EOF'
{"observability": {"infra_watch": {"enabled": true}}}
EOF

alerts() { # $@=规则名，每条一条 firing 序列
  {
    printf '{"status":"success","data":{"result":['
    local first=1 n
    for n in "$@"; do
      [ "$first" = 1 ] || printf ','
      first=0
      printf '{"metric":{"alertname":"%s","alertstate":"firing","cogneva_io_managed":"true"},"value":[0,"1"]}' "$n"
    done
    printf ']}}'
  }
}

# 集群里的规则对象。名字必须与树上的**同一批名字**——两侧是按名字比的，夹具里一边
# `RuleA/RuleB`、另一边 `Rule0/Rule1` 就等于在造一棵「名字全换了」的树，那是另一条红
# （`unapplied`），不是这一格想证的绿。
rules_json() { # $1=标记条数（按树上的名字顺序取前 n 条）
  local n="$1" i names=(RuleA RuleB RuleC)
  {
    printf '{"items":[{"spec":{"groups":[{"rules":['
    for ((i = 0; i < n; i++)); do
      [ "$i" = 0 ] || printf ','
      printf '{"alert":"%s","labels":{"cogneva_io_managed":"true"}}' "${names[i]}"
    done
    printf ']}]}}]}'
  }
}

# 「全部 firing」那一路：同一条规则在带标记的查询里有一份，在不过滤的查询里也有一份。
# 带标记的那批由前四格判，不该在「未镜像」里再数一遍——默认夹具就是这两条的交集。
all_alerts() { # $@=规则名，每条一条 firing 序列（不带 cogneva_io_managed）
  {
    printf '{"status":"success","data":{"result":['
    local first=1 n
    for n in "$@"; do
      [ "$first" = 1 ] || printf ','
      first=0
      printf '{"metric":{"alertname":"%s","alertstate":"firing"},"value":[0,"1"]}' "$n"
    done
    printf ']}}'
  }
}

printf '%s' "$(alerts RuleA RuleB)" >"$work/alerts-both.json"
printf '%s' "$(all_alerts RuleA RuleB)" >"$work/all-both.json"
printf '%s' "$(all_alerts RuleA RuleB KubeJobFailed)" >"$work/all-upstream.json"
printf '%s' "$(all_alerts RuleA RuleB Watchdog InfoInhibitor)" >"$work/all-sentinels.json"
printf '%s' "$(alerts RuleA RuleB RuleC)" >"$work/alerts-three.json"
printf '%s' "$(rules_json 2)" >"$work/rules-2.json"
printf '%s' "$(rules_json 1)" >"$work/rules-1.json"
printf '%s' "$(rules_json 0)" >"$work/rules-0.json"
printf 'not json at all' >"$work/alerts-bad.json"

# 默认全套绿：两棵树对齐、活配置开着、Prometheus 两条都在响、表里两条都开着且新鲜。
# 覆盖值走 `*_OVERRIDE` 这几个全局，不走 `VAR=… run`：`VAR=…` 前缀在**函数调用**上会留在
# 当前 shell 里（这是 bash 的规矩，与外部命令不同），于是上一格的注入会漏进下一格——实测
# 第一版就是这样让「停住」那一格同时红出缺口来的。
run() {
  local rc
  COGNEVA_ALERT_MIRROR_REPO="$repo" \
  COGNEVA_ALERT_MIRROR_CONFIG="$(cat "${CONFIG_OVERRIDE:-$config_on}")" \
  COGNEVA_ALERT_MIRROR_ALERTS_JSON="${ALERTS_OVERRIDE:-$work/alerts-both.json}" \
  COGNEVA_ALERT_MIRROR_ALL_ALERTS_JSON="${ALL_OVERRIDE-$work/all-both.json}" \
  COGNEVA_ALERT_MIRROR_API_ALERTS_JSON="${API_OVERRIDE-}" \
  COGNEVA_ALERT_MIRROR_RULES_JSON="${RULES_OVERRIDE:-$work/rules-2.json}" \
  COGNEVA_ALERT_MIRROR_ROWS="${ROWS_OVERRIDE-$'RuleA|5\nRuleB|7'}" \
  COGNEVA_ALERT_MIRROR_ROWS_TOTAL="${ROWS_TOTAL_OVERRIDE:-4}" \
    bash "$PRODUCER" "$@"
  rc=$?
  return "$rc"
}

# 每格开头清一次覆盖值。清理必须发生在**父 shell**里：`out="$(run)"` 的 `run` 在子 shell
# 里跑，在里面 `unset` 只清掉那个子 shell 的副本，下一格照样看得见上一格的注入。
reset() { unset CONFIG_OVERRIDE ALERTS_OVERRIDE ALL_OVERRIDE API_OVERRIDE RULES_OVERRIDE ROWS_OVERRIDE ROWS_TOTAL_OVERRIDE; }

out="$(run)"
rc=$?
ck "全对齐：退出码" "$rc" 0
ck_has "全对齐：分母来自树上" "$out" "declared_rules=2"
ck_has "全对齐：集群规则对象数对上了" "$out" "applied_rules=2"
ck_has "全对齐：两条都在响" "$out" "prometheus_rules=2"
ck_has "全对齐：表里两条都开着" "$out" "rows_open=2"
ck_has "全对齐：没有缺口" "$out" "missing=0"
ck_has "全对齐：没有停住的行" "$out" "stale_rows=0"
ck_has "全对齐：全集那一路读到了" "$out" "unmirrored_measured=1"
ck_has "全对齐：带标记的那批不算未镜像" "$out" "unmirrored_firing=0"

# 1. 抄漏：Prometheus 里多出一条，表里没有 ⇒ 只红 missing，并点名是谁。
reset; ALERTS_OVERRIDE="$work/alerts-three.json"; out="$(run)"
rc=$?
ck "抄漏：退出码" "$rc" 1
ck_has "抄漏：缺口记 1" "$out" "missing=1"
ck_has "抄漏：点名那条规则" "$out" "missing_rules=RuleC"
prom="$(run --prometheus)"
ck_has "抄漏：prometheus 格式也点名" "$prom" 'cogneva_alert_mirror_missing_rule{rule="RuleC"} 1'
ck_has "抄漏：其余三格不红" "$out" "unconfigured=0"
ck_has "抄漏：没有停住的行" "$out" "stale_rows=0"
ck_has "抄漏：清单也没问题" "$out" "unapplied=0"

# 2. 停住：行还在、`last_seen_at` 不再走动（超过 600 秒）⇒ 只红 stale。
reset; ROWS_OVERRIDE=$'RuleA|5\nRuleB|900'; out="$(run)"
rc=$?
ck "停住：退出码" "$rc" 1
ck_has "停住：只有一条停" "$out" "stale_rows=1"
ck_has "停住：点名那条规则" "$out" "stale_rules=RuleB"
ck_has "停住：没有缺口（两边都开着）" "$out" "missing=0"
ck_has "停住：最老的年龄读出来" "$out" "oldest_open_age_seconds=900"

# 3. `last_seen_at IS NULL`（负年龄）按最老算：这一行从没被看见过，与「刚刚见过」相反。
reset; ROWS_OVERRIDE=$'RuleA|-1\nRuleB|5'; out="$(run)"
ck "从没被看见：退出码" "$?" 1
ck_has "从没被看见：算停住" "$out" "stale_rows=1"
ck_has "从没被看见：点名它" "$out" "stale_rules=RuleA"

# 4. 配置没生效：树上标了两条、活配置里没有 mirror_alerts ⇒ 只红 unconfigured。
reset; CONFIG_OVERRIDE="$config_off"; out="$(run)"
rc=$?
ck "配置没生效：退出码" "$rc" 1
ck_has "配置没生效：configured=0" "$out" "configured=0"
ck_has "配置没生效：判词记 1" "$out" "unconfigured=1"
ck_has "配置没生效：清单那一格不红" "$out" "unapplied=0"
ck_has "配置没生效：缺口那一格不红" "$out" "missing=0"

# 5. 清单没 apply：集群里一条带标记的规则都没有 ⇒ 只红 unapplied。
reset; RULES_OVERRIDE="$work/rules-0.json"; out="$(run)"
rc=$?
ck "清单没上集群：退出码" "$rc" 1
ck_has "清单没上集群：applied=0" "$out" "applied_rules=0"
ck_has "清单没上集群：判词记 1" "$out" "unapplied=1"
ck_has "清单没上集群：配置那一格不红" "$out" "unconfigured=0"

# 5b. 只上了一部分：集群里有 RuleA、没有 RuleB ⇒ 红 unapplied **并且点名**。条数比法在这里
#     会怎么读：1 ≠ 2 也会红，但读不出「少了哪一条」；而「集群里多了一条已删的规则」同样
#     是 1 ≠ 2——那一件事的修法在收敛循环，不在这一格。
reset; RULES_OVERRIDE="$work/rules-1.json"; out="$(run)"
rc=$?
ck "只上一部分：退出码" "$rc" 1
ck_has "只上一部分：少了一条" "$out" "unapplied=1"
ck_has "只上一部分：点名那条" "$out" "unapplied_rules=RuleB"
ck "只上一部分：没把已上的那条算成没上" "$(printf '%s' "$out" | grep -o 'unapplied_rules=[^ ]*')" "unapplied_rules=RuleB"
ck_has "只上一部分：其余三格不红" "$out" "missing=0"
prom="$(run --prometheus)"
ck_has "只上一部分：prometheus 格式也点名" "$prom" 'cogneva_alert_mirror_unapplied_rule{rule="RuleB"} 1'
ck_not "只上一部分：不点名已上的那条" "$prom" 'unapplied_rule{rule="RuleA"}'

# 5d. 条数相等、名字换了：集群里是 RuleA+RuleC，树上是 RuleA+RuleB。两个数一样（2 = 2），
#     条数比法在这里**恰好判绿**——而实际上树上的 RuleB 没上、集群上那条 RuleC 是树上
#     没有的。这一格是「按名字比」的正面证据：判词与点名都对着名字，不对着条数。
reset
cat >"$work/rules-renamed.json" <<'EOF'
{"items":[{"spec":{"groups":[{"rules":[
  {"alert":"RuleA","labels":{"cogneva_io_managed":"true"}},
  {"alert":"RuleC","labels":{"cogneva_io_managed":"true"}}
]}]}}]}
EOF
RULES_OVERRIDE="$work/rules-renamed.json"; out="$(run)"
rc=$?
ck "名字换了：退出码（条数相等也要红）" "$rc" 1
ck_has "名字换了：两个数确实相等（条数比法正是在这里判绿）" "$out" "declared_rules=2"
ck_has "名字换了：applied 也是 2" "$out" "applied_rules=2"
ck_has "名字换了：判词仍记一条" "$out" "unapplied=1"
ck "名字换了：点名的正是树上没上的那条" \
    "$(printf '%s' "$out" | grep -o 'unapplied_rules=[^ ]*')" "unapplied_rules=RuleB"

# 5c. 进程自己的规则表里也有这个名字：镜像按设计不抄它（两个写者会给同一件事开两行），
#     所以它不能被读成「抄漏了」——那一格会永远红，而修法不存在。但它也不许透明：
#     `own_rules_firing` 把它单独数出来。
cat >"$work/config-own.json" <<'EOF'
{"observability": {"infra_watch": {"mirror_alerts": {"label": "cogneva_io_managed", "value": "true"},
  "rules": [{"name": "RuleC", "promql": "up == 0", "summary": "x"}]}}}
EOF
reset; CONFIG_OVERRIDE="$work/config-own.json"; ALERTS_OVERRIDE="$work/alerts-three.json"; out="$(run)"
rc=$?
ck "自己的规则：退出码（不因它变红）" "$rc" 0
ck_has "自己的规则：不读成缺口" "$out" "missing=0"
ck_has "自己的规则：单独数出来" "$out" "own_rules_firing=1"
ck_has "自己的规则：仍算在总的 firing 里" "$out" "prometheus_rules=3"

# 6. 树上没有标记：分母为 0 ⇒ 两格「落地」判词都不该亮（否则删掉标记这件事本身会把读数
#    永远摁在红上，而那种红不是新闻）。
repo_empty="$work/repo-empty"
mkdir -p "$repo_empty/deploy/observability/manifests"
printf 'groups: []\n' >"$repo_empty/deploy/observability/manifests/15.yaml"
COGNEVA_ALERT_MIRROR_REPO="$repo_empty" COGNEVA_ALERT_MIRROR_CONFIG="$(cat "$config_off")" \
COGNEVA_ALERT_MIRROR_ALERTS_JSON="$work/alerts-both.json" \
COGNEVA_ALERT_MIRROR_ALL_ALERTS_JSON="$work/alerts-both.json" \
COGNEVA_ALERT_MIRROR_RULES_JSON="$work/rules-0.json" \
COGNEVA_ALERT_MIRROR_ROWS="" COGNEVA_ALERT_MIRROR_ROWS_TOTAL=0 \
    bash "$PRODUCER" >"$work/o6" 2>&1
ck "树上没标记：退出码" "$?" 1
ck_has "树上没标记：分母 0" "$(cat "$work/o6")" "declared_rules=0"
ck_has "树上没标记：不报未配置" "$(cat "$work/o6")" "unconfigured=0"
ck_has "树上没标记：不报未 apply" "$(cat "$work/o6")" "unapplied=0"
# 但 Prometheus 里还有两条带标记的序列（树与集群这会儿不一致）⇒ 缺口仍然要红。
ck_has "树上没标记：缺口照旧点名" "$(cat "$work/o6")" "missing=2"

# 7. 读不到：一份不是查询结果的响应 ⇒ 退 3，且**一条序列都不印**（缺席要长得像缺席）。
reset; ALERTS_OVERRIDE="$work/alerts-bad.json"; out="$(run --prometheus 2>"$work/e7")"
rc=$?
ck "读不到：退出码" "$rc" 3
ck "读不到：prometheus 格式一条都不印" "$out" ""
ck_has "读不到：理由进 stderr" "$(cat "$work/e7")" "alert-mirror reading"

# 8. 表里的行解析不了 ⇒ 同样是「读不到」，不是「没有行」。
reset; ROWS_OVERRIDE='garbage-without-a-pipe'; out="$(run 2>/dev/null)"
ck "行解析不了：退出码" "$?" 3

# 9. 选择器之外的那一批：判不判红由 `include_unmarked` 决定，而两种情形都必须点名。
#
#    默认（`include_unmarked` 关着）：不带标记的规则**按设计**不进账本 ⇒ 不判红，
#    但整批要印出来。这是实测出来的形状：2026-10-23 默认配置下 `KubeJobFailed` 两点
#    已过期的构建失败挂着，这条判词一路红——永远亮的判词与没有判词同价。
reset; ALL_OVERRIDE="$work/all-upstream.json"; out="$(run)"
rc=$?
ck "选择器之外（默认）：退出码" "$rc" 0
ck_has "选择器之外（默认）：不判红" "$out" "unmirrored_firing=0"
ck_has "选择器之外（默认）：单独数出来" "$out" "unmirrored_unselected_firing=1"
ck_has "选择器之外（默认）：点名那条规则" "$out" "unmirrored_unselected_rules=KubeJobFailed"
ck_has "选择器之外（默认）：前四格仍然绿" "$out" "missing=0"
ck_has "选择器之外（默认）：全集那一路读到了" "$out" "unmirrored_measured=1"
prom="$(run --prometheus)"
ck_has "选择器之外（默认）：prometheus 格式也点名" "$prom" 'cogneva_alert_mirror_unmirrored_unselected_rule{rule="KubeJobFailed"} 1'
ck_not "选择器之外（默认）：不印成缺口" "$prom" 'cogneva_alert_mirror_unmirrored_rule{rule="KubeJobFailed"} 1'

# 9a. 把选择器放开（`include_unmarked: true`）之后，同一条上游规则就是缺口：账本承诺是
#     全集，而它在外面 ⇒ 判红并点名。判据读配置，不是读一个写死的假设。
cat >"$work/config-unmarked.json" <<'EOF'
{"observability": {"infra_watch": {"mirror_alerts": {"label": "cogneva_io_managed", "value": "true",
  "include_unmarked": true}}}}
EOF
reset; CONFIG_OVERRIDE="$work/config-unmarked.json"; ALL_OVERRIDE="$work/all-upstream.json"; out="$(run)"
rc=$?
ck "放开选择器：退出码" "$rc" 1
ck_has "放开选择器：判成缺口" "$out" "unmirrored_firing=1"
ck_has "放开选择器：点名那条规则" "$out" "unmirrored_rules=KubeJobFailed"
ck_has "放开选择器：不再记成「按设计不进」" "$out" "unmirrored_unselected_firing=0"
prom="$(run --prometheus)"
ck_has "放开选择器：prometheus 格式也点名" "$prom" 'cogneva_alert_mirror_unmirrored_rule{rule="KubeJobFailed"} 1'

# 9b. 放开了选择器之后，同一条上游规则**有开着的行**就不再是缺口：判据自己会变绿，
#     不需要有人记得回来改这一格。
reset; ALL_OVERRIDE="$work/all-upstream.json"; ROWS_OVERRIDE=$'RuleA|5\nRuleB|7\nKubeJobFailed|5'; out="$(run)"
rc=$?
ck "已进账本的上游规则：退出码" "$rc" 0
ck_has "已进账本的上游规则：不算未镜像" "$out" "unmirrored_firing=0"
ck_has "已进账本的上游规则：行也在" "$out" "rows_open=3"

# 10. 哨兵在响不算缺口，但不许静默：只剔不印，读的人会把「哨兵在响」读成「什么都没有」。
reset; ALL_OVERRIDE="$work/all-sentinels.json"; out="$(run)"
rc=$?
ck "哨兵：退出码（不因它变红）" "$rc" 0
ck_has "哨兵：不算未镜像" "$out" "unmirrored_firing=0"
ck_has "哨兵：单独数出来" "$out" "unmirrored_ignored_firing=2"
ck_has "哨兵：点名给读的人" "$out" "unmirrored_ignored_rules=InfoInhibitor,Watchdog"

# 10b. 排除名单从活配置里读，不在读数里抄第二份：写者跳过的名字，读的人必须减同一份。
#      配了 `exclude: [KubeJobFailed]` ⇒ 它不算缺口（写者按设计不抄它，判红就永远绿不了）。
cat >"$work/config-exclude.json" <<'EOF'
{"observability": {"infra_watch": {"mirror_alerts": {"label": "cogneva_io_managed", "value": "true",
  "exclude": ["KubeJobFailed"]}}}}
EOF
reset; CONFIG_OVERRIDE="$work/config-exclude.json"; ALL_OVERRIDE="$work/all-upstream.json"; out="$(run)"
rc=$?
ck "配了排除：退出码" "$rc" 0
ck_has "配了排除：不算未镜像" "$out" "unmirrored_firing=0"
ck_has "配了排除：仍单独数出来" "$out" "unmirrored_ignored_firing=1"

# 10c. 显式 `exclude: []` 是「一个都不排除」，不是「没配」：默认的哨兵只有在键**缺席**时
#      才兜底。把它读成缺席，写者抄了哨兵、读的人还当它被排除，两边就又对不上了。
cat >"$work/config-noexclude.json" <<'EOF'
{"observability": {"infra_watch": {"mirror_alerts": {"label": "cogneva_io_managed", "value": "true",
  "exclude": []}}}}
EOF
reset; CONFIG_OVERRIDE="$work/config-noexclude.json"; ALL_OVERRIDE="$work/all-sentinels.json"; out="$(run)"
rc=$?
ck "空排除表：退出码" "$rc" 0
ck_has "空排除表：哨兵落在「按设计不进账本」那一档" "$out" "unmirrored_unselected_firing=2"
ck_has "空排除表：不报被排除" "$out" "unmirrored_ignored_firing=0"
# 同一份夹具把选择器放开：这时它们就都是缺口了——排除表与 include_unmarked 是两件事。
cat >"$work/config-noexclude-unmarked.json" <<'EOF'
{"observability": {"infra_watch": {"mirror_alerts": {"label": "cogneva_io_managed", "value": "true",
  "include_unmarked": true, "exclude": []}}}}
EOF
reset; CONFIG_OVERRIDE="$work/config-noexclude-unmarked.json"; ALL_OVERRIDE="$work/all-sentinels.json"; out="$(run)"
ck "空排除表＋放开选择器：退出码" "$?" 1
ck_has "空排除表＋放开选择器：哨兵算缺口" "$out" "unmirrored_firing=2"

# 11. 全集那一路读不到：不许印成 0 条（那正是「没有缺口」的形状），要自成一态并判红；
#     同时另外四格必须照印——为了一个未知丢掉四格有效读数是更大的损失，所以它不是退 3。
reset; ALL_OVERRIDE=""; out="$(run)"
rc=$?
ck "全集读不到：退出码" "$rc" 1
ck_has "全集读不到：自成一态" "$out" "unmirrored_measured=0"
ck_has "全集读不到：四格照印" "$out" "prometheus_rules=2"
ck_has "全集读不到：其余判词不误红" "$out" "missing=0"

# 12. 两个视图对不上：写者按 `/api/v1/alerts` 关行，读数按 PromQL `ALERTS` 量缺口。
#     2026-10-26 实证：`CognevaAlertAccountNoisy` 在 `ALERTS` 里 21:25→01:51 一直 firing，
#     表里那一行 21:48 就关掉了，而 `missing` 整段读 0——判据落在写者不看的那个视图上。
#     这一族要证三件事：一致时绿、不一致时点名（并说出只在哪一面）、读不到时自成一态。
api_alerts() { # $@=规则名，每条一条 firing（`/api/v1/alerts` 的形状）
  {
    printf '{"status":"success","data":{"alerts":['
    local first=1 n
    for n in "$@"; do
      [ "$first" = 1 ] || printf ','
      first=0
      printf '{"labels":{"alertname":"%s","cogneva_io_managed":"true"},"state":"firing"}' "$n"
    done
    printf ']}}'
  }
}
printf '%s' "$(api_alerts RuleA RuleB)" >"$work/api-both.json"
printf '%s' "$(api_alerts RuleA)" >"$work/api-one.json"
printf '%s' "$(api_alerts RuleA RuleB RuleD)" >"$work/api-extra.json"
printf 'not json at all' >"$work/api-bad.json"

# 一致：两个视图说同一件事，`views` 是 0 而不是「没量过」。
reset; API_OVERRIDE="$work/api-both.json"; out="$(run)"
rc=$?
ck "视图一致：退出码" "$rc" 0
ck_has "视图一致：量过了" "$out" "views_measured=1"
ck_has "视图一致：没有分歧" "$out" "views=0"

# 写者比读数少一条：读数说有、写者说没有 ⇒ 表里可能正是它关掉的，缺口被藏起来了。
reset; API_OVERRIDE="$work/api-one.json"; out="$(run)"
rc=$?
ck "写者少一条：退出码" "$rc" 1
ck_has "写者少一条：分歧记 1" "$out" "views=1"
ck_has "写者少一条：点名并说出只在哪一面" "$out" "views_disagree_rules=RuleB@promql"
prom="$(run --prometheus)"
ck_has "写者少一条：序列带 only 标签" "$prom" 'cogneva_alert_mirror_views_disagree_rule{rule="RuleB",only="promql"} 1'

# 写者比读数多一条：写者看得见、读数看不见 ⇒ 读数连它会响都不知道。
reset; API_OVERRIDE="$work/api-extra.json"; out="$(run)"
rc=$?
ck "写者多一条：退出码" "$rc" 1
ck_has "写者多一条：点名那一面" "$out" "views_disagree_rules=RuleD@alerts_api"

# 写者那一面读不到：不许印成「两个视图一致」（那正是今天的形状），要自成一态；
# 同时其余几格必须照印——为一路未知丢掉四格有效读数是更大的损失。
reset; API_OVERRIDE="$work/api-bad.json"; out="$(run)"
rc=$?
ck "写者视图读不到：退出码" "$rc" 0
ck_has "写者视图读不到：自成一态" "$out" "views_measured=0"
ck_has "写者视图读不到：不冒充一致" "$out" "views=0"
ck_has "写者视图读不到：四格照印" "$out" "prometheus_rules=2"

# 镜像没配时没有写者那一面可比：`unconfigured` 已经是那一格的判词，这里不另立一个红。
reset; CONFIG_OVERRIDE="$work/config-off.json"; API_OVERRIDE="$work/api-both.json"; out="$(run)"
ck_has "没配镜像：不量视图" "$out" "views_measured=0"

printf '\ncogneva-alert-mirror-reading: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
