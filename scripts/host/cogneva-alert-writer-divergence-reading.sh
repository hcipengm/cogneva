#!/usr/bin/env bash
# reading: producer=alert_writer_divergence
# reading: series=cogneva_alert_writer_divergence_measured,cogneva_alert_writer_divergence_window_seconds,cogneva_alert_writer_assertions,cogneva_alert_writer_live,cogneva_alert_writer_roles,cogneva_alert_writer_shared_keys,cogneva_alert_writer_roleless,cogneva_alert_writer_divergence,cogneva_alert_writer_conflict=error
# reading: note=可观测与告警面·两个写者的判词分不分岔：应用 Pod 与进化 Pod 各跑一个告警桥、各评同一份规则、写同一张 `alerts` 表，而一行只留最后写入者的判词——两者结论相反时，表里只看得见「谁最后写的」，看不见「另一个人说的是反话」。这一格读 `alert_assertions`（每写者每键一行最新判词），判词＝**按 role 取最新一具**之后仍然互相矛盾的那些键：`role` 是部署（应用/进化），`writer` 是 Pod；同 role 的两具身体在一次滚动里同时活着、结论相反，那是滚动的影子不是分歧，所以按 role 折叠；超过窗口没再断言的写者（被滚掉的、崩掉的）不算活写者，否则每滚一次都会在它碰过的每个键上留一条永久假分歧。分母 `shared_keys`（被两个以上活 role 同时断言的键数）必须印出来：它是 0 时「没有分歧」什么也不说明——两个桥根本没在看同一批键。读不到另算：PG 不通或行解析不了 ⇒ 一条序列都不印、退 3，避免「没有分歧」与「读不出来」同形
# 可观测与告警面·多个写者的判词**分不分岔**。
#
# 为什么需要这一格：应用 Pod 与进化 Pod 各自跑一个 `infra_watch`，各自评同一份规则集，
# 写同一张 `alerts` 表，而且两边都没有租约、互相看不见。`alerts` 一行只留最后写入者的
# 判词，于是两者结论相反时，表里只看得见「谁最后写的」——一条刚被一个写者解决掉的告警
# 会被另一个写者下一拍重新点亮，反过来也一样，而任何逐行读数都把这一行读成一个正常的
# 当前状态。这不是「告警准不准」，是「两个人都还在断言、说的却相反」，只有把两边的
# 判词分开存才读得出来（写者身份与判词列由 `alert_store` 写，见它的 `alert_assertions`）。
#
# 写者的个数不是二：凡是跑着告警桥的进程都往这张表写。2026-10-30 现网实测三个——应用
# （`role=cogneva`）、进化（`role=cogneva-evolution`）、安全网关（它没声明部署名，于是
# 落成哨兵值 `unknown-role`）。哨兵由 `role` 列的兜底值产生，所有未声明部署名的进程都
# 塌进同一个 role；它照样参与判词（两个进程在同一个键上说反话仍然是分歧），但那一格
# 的身份是「这一组」，不是某一次部署。
#
# 判词的三条边：
#   1. **按 role 折叠**。`role` 是部署（应用 / 进化），`writer` 是 Pod 名。一次滚动里两具
#      同 role 的身体同时活着、结论相反——那是交接的影子，不是两个写者的分歧。所以每个键
#      每个 role 只取最新那一具，再拿 role 之间比。
#   2. **只算活写者**。超过窗口没再断言的写者算停了的（被滚掉、崩了）。不排掉它，每滚
#      一次都会在它碰过的每个键上留一条永久假分歧——那条读数几小时后就成了噪音，而噪音
#      与「真的两个人在吵」同形。
#   3. **分母一起印**。`shared_keys` 是被两个以上活 role 同时断言的键数；它是 0 时
#      「divergence=0」什么也不说明：两个桥根本没在看同一批键，或者其中一个没在写。
#   4. **没有 role 的行不是读坏了**。`role` 是后来补上的列，早于它写下的行被迁移回填成空串：
#      它们在说「这张表里有一行，但不知道是哪个部署写的」。把这种行算成解析失败，三条迁移
#      残留就能把整个读数永久钉在退 3 上，而一格永远读不出来的读数与「没有分歧」同形。
#      所以空 role 的行不进判词、另计一格 `roleless`：它非零说的是「表里有迁移前的残留」，
#      不是矛盾；字段数不对、年龄不是数这类真坏行照旧退 3。
#   5. **写不进去的写者在这里是「不见了」**。断言写失败只留一条 WARN 日志（它不许把告警
#      行与投递一起拖垮，见 `alert_store` 的 `record_assertion_best_effort`），所以它在这一格
#      的表现是那个 role 从 `roles` 里消失——读数不会自己喊「有人写不进去」。`roles` 要对着
#      实际在跑的部署数看。
#
# **第一次跑出来的数只当基线**，理由不是「分歧本来就该有」，而是先把人口量出来。口径覆盖
# 整张 `alerts` 表，表里两族性质不同：
#   - **infra 规则族**：chart 的 `observability.infra_watch.rules`（落地 308 条：2026-10-30
#     与现网启动日志 `infra alert watcher started, rules: 308` 同数；工作树可能多出未提交的
#     几条。全部是 PromQL，没有一条把查询限定到写者自己那只 Pod）。两个写者问的是同一个
#     Prometheus，规则普遍写成
#     `max without (pod, container, instance, job)(...)` 跨 Pod 聚合，而 `pod` 属于身份
#     标签——它被算进 `dedup_key`、不会被聚合掉，于是同一个键上两个写者说反话只可能来自
#     两处：两拍读的时刻不同、数值正好跨在阈值上；或一边这一次查询失败（失败那边一行都
#     不动）。两处都是要逐条看的信号，不是预期噪声。
#   - **每进程族只有一条** `agent_unhealthy`（`PER_PROCESS_RULES`）：它判各自进程的注册表，
#     两个 Pod 说反话是预期的，而这一族本来就有 `close_unrefreshed_rows` 按 `row_stale_after`
#     收行。
# 所以这一格只报数、不判「该为 0」：要把它变成门，先看分母、再看分歧落在哪一族哪几条规则。
#
# 序列：
#   cogneva_alert_writer_divergence_measured          这一拍有没有读到（1＝读到）
#   cogneva_alert_writer_divergence_window_seconds    判「还活着」用的窗口
#   cogneva_alert_writer_assertions                   表里的判词行数
#   cogneva_alert_writer_live                         窗口内还有断言的写者数（Pod 数）
#   cogneva_alert_writer_roles                        窗口内还有断言的部署数
#   cogneva_alert_writer_shared_keys                  被两个以上活 role 同时断言的键数（分母）
#   cogneva_alert_writer_roleless                     `role` 列补上之前的残留行数（不参与判词）
#   cogneva_alert_writer_divergence                   其中两个 role 最新判词相反的数量（判词）
#   cogneva_alert_writer_conflict{dedup_key}          那几件事点名，值恒为 1
#
# 读不到与不好是两件事：读不回来（PG 不通、表还没建、行解析不了）⇒ 一条序列都不印、退 3。
# 空 role 的行不算解析不了（见上面第 4 条），它只让 `roleless` 涨一格。
#
# 用法：
#   bash scripts/host/cogneva-alert-writer-divergence-reading.sh                # key=value 多行
#   bash scripts/host/cogneva-alert-writer-divergence-reading.sh --prometheus   # 文本暴露格式
# 退出码：0 绿（没有两个活部署在同一个键上说反话）/ 1 红 / 2 用法不对 / 3 读不到。
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_ALERT_WRITER_ASSERTIONS           表里的判词行，每行
#                                             `dedup_key|writer|role|state|age_seconds`
#                                             （`dedup_key` 自己可以带 `|`，按后四列拆）
#   COGNEVA_ALERT_WRITER_WINDOW_SECONDS       多久没断言算「停了的」，默认 300
set -uo pipefail

case "${1:-}" in
  ""|--key-value|--prometheus) ;;
  *)
    echo "usage: $0 [--key-value|--prometheus]" >&2
    exit 2
    ;;
esac

NS="${COGNEVA_NS:-cogneva}"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"

window_seconds="${COGNEVA_ALERT_WRITER_WINDOW_SECONDS:-300}"
# not-a-bound: 窗口是查询范围，不是等待的界；到点不改变任何行为
case "$window_seconds" in ''|*[!0-9]*) window_seconds=300 ;; esac

kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$kubectl_sudo" ]; then
  if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi
kube() {
  if [ "$kubectl_sudo" = 1 ]; then sudo -n "$kubectl_bin" "$@"; else "$kubectl_bin" "$@"; fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

unreadable() {
  printf 'alert-writer-divergence reading: %s\n' "$*" >&2
  exit 3
}

if [ -n "${COGNEVA_ALERT_WRITER_ASSERTIONS+x}" ]; then
  printf '%s\n' "$COGNEVA_ALERT_WRITER_ASSERTIONS" >"$work/rows.txt"
else
  # 一行一个 (键, 写者)。按 role 折叠在判词那一步做，查询只把事实取回来：
  # 把折叠写进 SQL 就等于把判据放进一个没有测试的地方。
  # 分隔符 `|` 在 `dedup_key` 里**本来就会出现**（上游名与模型名就是这么拼的：
  # `llm_calls_all_failing:upstream=https://api.kimi.com/coding/v1|k3`），所以下面按
  # 后四列从右往左拆，见那段注释——2026-10-30 第一跑实测六行被拆成六列。
  kube -n "$NS" exec postgres-0 -- psql -U cog_user -d cogneva -A -F'|' -t -c \
    "select a.dedup_key, a.writer, a.role, a.state,
            extract(epoch from (now() - a.observed_at))::bigint
       from alert_assertions a
      order by a.dedup_key, a.role, a.writer;" >"$work/rows.txt" 2>"$work/err" ||
    unreadable "cannot read the alert_assertions table: $(head -1 "$work/err" 2>/dev/null)"
fi
# 空文件是合法答案（表建好了、还没有写者写过），与读失败不同形。

python3 -I - "$work/rows.txt" "$window_seconds" "${1:-}" <<'PY'
import sys

# not-a-bound: 参数解包，不是界
rows_path, window_seconds = sys.argv[1], int(sys.argv[2])
mode = sys.argv[3]

def unread(what):
    print("alert-writer-divergence reading: " + what, file=sys.stderr)
    sys.exit(3)

rows, unparsable = [], 0
for line in open(rows_path, encoding="utf-8", errors="replace"):
    line = line.rstrip("\n")
    if not line.strip():
        continue
    # 从右往左拆四刀：`dedup_key` 里可以有 `|`（上游名|模型名就是这么拼的），
    # 而 `writer` / `role` / `state` / 年龄都不会带它，所以左边剩下的一段整个是键。
    # 从左往右拆会把这种键读成六列，而六列的形状在这里等于「解析不了」，退 3——一个
    # 数据里本来就有的字符不该把整格读数关掉。
    fields = line.rsplit("|", 4)
    if len(fields) != 5:
        unparsable += 1
        continue
    dedup_key, writer, role, state, age = fields
    if not dedup_key or not writer or not state:
        unparsable += 1
        continue
    try:
        age = int(age)
    except ValueError:
        unparsable += 1
        continue
    rows.append((dedup_key, writer, role, state, age))
if unparsable:
    unread("%d unparsable row(s) from the alert_assertions table" % unparsable)

# 空 role 是迁移回填出来的残留：它说的是「有一行，但不知道是哪个部署」，不是矛盾，
# 也不能算成解析失败——那会让几条残留把整格钉死在退 3。
roleless = [r for r in rows if not r[2]]
judged = [r for r in rows if r[2]]

# 负的年龄是写者与库的钟差（刚写、库慢一点），按「新鲜的」算，不按停了的算：
# 把钟差读成「写者死了」会让每条刚写的判词都缺席一拍。
live = [r for r in judged if r[4] <= window_seconds]

live_writers = {writer for _k, writer, _role, _state, _age in live}
live_roles = {role for _k, _writer, role, _state, _age in live}

# 每个键、每个 role 只留最新的一具身体。滚动里的两具身体同 role，折叠之后只剩一句话。
newest = {}
for dedup_key, writer, role, state, age in live:
    slot = newest.setdefault(dedup_key, {})
    held = slot.get(role)
    if held is None or age < held[2]:
        slot[role] = (writer, state, age)

shared = {k: v for k, v in newest.items() if len(v) >= 2}
divergent = {
    k: v for k, v in shared.items() if len({state for _writer, state, _age in v.values()}) > 1
}

values = [
    ("divergence_measured", 1,
     "Whether this beat could read the per-writer verdicts of the alerts table."),
    ("divergence_window_seconds", window_seconds,
     "How long a writer may go without asserting before it reads as stopped."),
    ("assertions", len(rows),
     "Verdict rows in the alerts table, one per (key, writer)."),
    ("live", len(live_writers),
     "Writers that asserted something inside the window."),
    ("roles", len(live_roles),
     "Deployments that asserted something inside the window."),
    ("shared_keys", len(shared),
     "Keys two or more live deployments both have an opinion about."),
    ("roleless", len(roleless),
     "Verdict rows written before the role column existed; they name no deployment."),
    ("divergence", len(divergent),
     "Keys where those deployments' newest verdicts are opposite."),
]

if mode == "--prometheus":
    for name, value, help_text in values:
        print("# HELP cogneva_alert_writer_%s %s" % (name, help_text))
        print("# TYPE cogneva_alert_writer_%s gauge" % name)
        print("cogneva_alert_writer_%s %s" % (name, value))
    if divergent:
        def esc(text):
            return text.replace("\\", "\\\\").replace('"', '\\"')
        print("# HELP cogneva_alert_writer_conflict Keys two live deployments read differently.")
        print("# TYPE cogneva_alert_writer_conflict gauge")
        for dedup_key in sorted(divergent):
            print('cogneva_alert_writer_conflict{dedup_key="%s"} 1' % esc(dedup_key))
else:
    print(" ".join("%s=%s" % (name, value) for name, value, _ in values))
    if divergent:
        def spell(dedup_key):
            sides = ",".join(
                "%s=%s" % (role, state)
                for role, (_writer, state, _age) in sorted(divergent[dedup_key].items()))
            return "%s(%s)" % (dedup_key, sides)
        print("conflicts=" + ",".join(spell(k) for k in sorted(divergent)))

sys.exit(1 if divergent else 0)
PY
rc=$?
case "$rc" in
  0) exit 0 ;;
  1) exit 1 ;;
  *) unreadable "the verdict step exited $rc" ;;
esac
