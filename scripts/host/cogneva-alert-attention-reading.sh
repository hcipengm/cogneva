#!/usr/bin/env bash
# reading: producer=alert_attention
# reading: series=cogneva_alert_attention_acknowledged,cogneva_alert_attention_filed,cogneva_alert_attention_firing,cogneva_alert_attention_measured,cogneva_alert_attention_meta_unacknowledged,cogneva_alert_attention_oldest_unacknowledged_age_seconds,cogneva_alert_attention_oldest_unattended_age_seconds,cogneva_alert_attention_unacknowledged,cogneva_alert_attention_unattended=verdict,cogneva_alert_attention_unattended_rule=conditional:cogneva_alert_attention_firing,cogneva_alert_attention_unnotified,cogneva_alert_attention_window_seconds
# reading: note=可观测与告警面·告警的读者腿：进了 `alerts` 表的告警，这一轮有没有人接过。表之后原本没有读者——2026-10-22 主线停摆 70 分钟，`mainline_ci_verdict_failed` 老老实实进表、铃铛也写过通知，而全程 `acknowledged_at` 一条都没有：不是没人抄，是没人看。「有人看过」有两个机器可读的写者：人的 `acknowledged_at`（`POST /api/v1/alerts/{id}/ack` 写，重新点火时清空）与机器的任务——`signal_watcher` 给每条 firing 告警按它的 `dedup_key` 开一个任务，任务入参原样带着这个键，所以 `cog_dag_tasks` 里查得到谁被接走过；只看人那一格，系统恢复自愈之后这条判词会在「每条告警都被机器接走」的健康态上永远亮着，而永远亮的判词与没有判词同价（2026-10-23 实测：`filed` 之前，现网 10 条 firing 里 1 条已有任务），`notified_at` 只说明铃铛写过通知，不能当注意力判据，单独印成 `unnotified`（铃铛那一腿断了，与「知道了没接」同形）。两个写作点分开印（`acknowledged` / `filed`），判词用的是并集。判词：cogneva_alert_attention_unattended（响了超过窗口、人与机器都没接；窗口默认 1800 秒，按窗口而不是按比例判——十件事接了九件，剩下那一件仍然是没人接的那一件）。判词不把判它自己那条规则算进输入（`CognevaAlertUnattended` 自己也是一条 firing、没人接、过了窗口的行）——算进去它就是为自己点火，一旦亮起回不到绿；它自己那几行单独数成 `meta_unacknowledged`
# 可观测与告警面·告警的**读者**腿：进了 `alerts` 表的东西，有没有人看过。
#
# 为什么需要这一格：投递链（Prometheus 求值 → 进程抄进表 → 站内铃铛写 `notified_at`）已经有
# 自己的读数（`cogneva-alert-mirror-reading.sh`），它判的是「该进表的进没进、进了的还活不活」。
# 那一格全绿时，链只说明到**表**为止。表之后原本没有读者：
#   2026-10-22 主线停摆 70 分钟，`mainline_ci_verdict_failed` 与 `mainline_not_progressing`
#   都老老实实进了表、都被铃铛写过通知，而全程 `acknowledged_at` 一条都没有——不是没人抄，
#   是没人看。红灯亮着，系统里没有任何一个数说「这件事还没人接管」。
#
# 「有人看过」有**两个**机器可读的写者，只看其中一个都会把健康的稳态判成红：
#
#   1. **人**：`acknowledged_at`。它由 `POST /api/v1/alerts/{id}/ack` 写（WebUI 告警浮层上
#      的确认按钮走的就是这条），并且在告警重新点火时被清空——所以它的语义是「**这一轮**
#      有人接了」，不是「这条规则曾经被人看过」。
#   2. **机器**：`signal_watcher` 给每条 firing 告警开的那个任务。任务 id 由告警自己的
#      `dedup_key` 推出，任务入参里原样带着它（`task->'input'->'signal'->>'dedup_key'`），
#      所以「这条告警有没有人接」在 `cog_dag_tasks` 里查得到。机器接过的告警**永远不会**
#      写 `acknowledged_at`——只看那一格，系统一旦恢复自愈，这条判词就会在「每条告警都被
#      机器接走」的健康态上永远亮着，而永远亮的判词与没有判词同价。
#
# 两个写作点分开印（`acknowledged` / `filed`），判词用的是**并集**：既没人确认、也没有任务
# 的行才叫没人接。这不是放宽——它把「谁接了」这件事说清楚：人接了、机器接了、还是谁都没接。
#
# 同族的 `notified_at` 只说明站内铃铛写过通知（没人点开也算），不能当注意力判据；它在这里
# 单独印出来，因为「铃铛没写」与「人没看」是两处不同的断点。
#
# 坏法只有一种，但它有三个几乎同形的岔口，必须分开数：
#   1. **没人接**：firing 行里 `acknowledged_at IS NULL` 且已经响了超过窗口。这是主判词。
#   2. **没通知出去**：firing 行里 `notified_at IS NULL`。铃铛那一条腿断了——人连「有个东西
#      在响」都不知道，与「知道了没接」在只看 ack 的读数上同形。
#   3. **接的比响的少**：`acknowledged` 与 `unacknowledged` 并排印出来，不看差值看两个数。
#
# 判据为什么按**窗口**而不是「一 firing 就红」：告警刚响 5 秒就要求有人确认，等于要求一个
# 值班员 24 小时盯着页面，读数会从「有人在看吗」退化成「这个人手够不够快」，于是被调宽到
# 不响——那一格就又回到没有。窗口默认 1800 秒：足够长到「不是手慢」，足够短到还没处理完
# 就能被看见。
#
# 序列：
#   cogneva_alert_attention_measured                            这一拍有没有读到（1＝读到）
#   cogneva_alert_attention_firing                              表里正 firing 的行数
#   cogneva_alert_attention_acknowledged                        其中已被确认过的行数
#   cogneva_alert_attention_filed                               其中已有机器接手任务的信号数
#   cogneva_alert_attention_unacknowledged                      其中没有任何人确认过的行数
#   cogneva_alert_attention_unnotified                          其中铃铛还没写过通知的行数
#   cogneva_alert_attention_oldest_unacknowledged_age_seconds   最老的一条未确认行响了多久
#   cogneva_alert_attention_oldest_unattended_age_seconds       最老的一条「谁都没接」响了多久
#   cogneva_alert_attention_window_seconds                      判词用的窗口（判据与读数同一份字节）
#   cogneva_alert_attention_unattended                          响了超过窗口、人与机器都没接（判词）
#   cogneva_alert_attention_unattended_rule{rule}               那几条点名（值恒为 1，名字在标签上）
#   cogneva_alert_attention_meta_unacknowledged                 判词自己那条规则没人接的行数
#                                                               （**不进判词**：一条「有没有人接」
#                                                                的告警不能把自己算成没人接）
#
# 读不到与不好是两件事：读不回来（PG 不通、行解析不了）⇒ 一条序列都不印、退 3。聚合器把
# 0 与 1 都算「跑成了」，所以红必须是一条序列——缺席必须长得像缺席。
#
# 用法：
#   bash scripts/host/cogneva-alert-attention-reading.sh                # key=value 多行
#   bash scripts/host/cogneva-alert-attention-reading.sh --prometheus   # 文本暴露格式
# 退出码：0 绿（窗口内没有人被晾着）/ 1 红 / 2 用法不对 / 3 读不到。
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_ALERT_ATTENTION_ROWS            表里的 firing 行，每行 `rule|age_seconds|acked|notified|filed`
#                                           （acked/notified/filed 取 t/f；age 负数＝这一行没有起火时刻。
#                                            少第五列时按「没有任务」读，旧夹具因此仍然有效）
#   COGNEVA_ALERT_ATTENTION_WINDOW_SECONDS  多久没人接算「被晾着」，默认 1800
#   COGNEVA_ALERT_ATTENTION_META_RULE       判词自己那条规则的名字（不进判词），
#                                           默认 `CognevaAlertUnattended`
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

window_seconds="${COGNEVA_ALERT_ATTENTION_WINDOW_SECONDS:-1800}"
# not-a-bound: 窗口是查询范围，不是等待的界；到点不改变任何行为
case "$window_seconds" in ''|*[!0-9]*) window_seconds=1800 ;; esac

# 判词自己那一条不进它的输入。`CognevaAlertUnattended` 是一条「有没有人接」的告警，它
# 一旦响起，本身就是一条 firing、没人接、且早就过了窗口的行。把它算进 `unattended_rules`，
# 这条判词就**永远为真**：它之所以红，是因为它红着；自指的那一格不提供任何关于别的事实的
# 信息，只让它再也回不到绿，而一条永远红的判词与没有判词同价——读表的人只会学会忽略它。
# 名字可覆盖，是因为它写在另一侧（cogneva 仓的 PrometheusRule 清单）里，改名时这里没有
# 编译期能发现的办法，只有一个能改的口。
meta_rule="${COGNEVA_ALERT_ATTENTION_META_RULE:-CognevaAlertUnattended}"

kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$kubectl_sudo" ]; then
  if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi
kube() { # $1…= 子命令；stdout 给调用者，stderr 丢掉（失败的形状由调用者判）
  if [ "$kubectl_sudo" = 1 ]; then sudo -n "$kubectl_bin" "$@"; else "$kubectl_bin" "$@"; fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

unreadable() {
  printf 'alert-attention reading: %s\n' "$*" >&2
  exit 3
}

# ── 表：正 firing 的行，连同它们的三个时刻 ─────────────────────────────────
# 一行一个**实例**而不是一个规则：同一条规则可以在两个标签集上各开一行（实测
# `stream_pending_measure_failing` 同时开着三行），按规则名聚合会把「三件事没人接」
# 读成「一件事」。
if [ -n "${COGNEVA_ALERT_ATTENTION_ROWS+x}" ]; then
  printf '%s\n' "$COGNEVA_ALERT_ATTENTION_ROWS" >"$work/rows.txt"
else
  # 第五列是「机器接没接」：`signal_watcher` 给每条 firing 告警开的任务把目标写成
  # `event_id = 'signal:persisted_alert/<规则>'`，所以这条 join 落在**真列**上，不解析
  # 输入文本。按规则判与任务本身同粒度：那条任务就是「这条规则有人接了」。
  # 不按任务 id 反推：id 是 `dedup_key` 的哈希，SQL 里算不出来，而按哈希的字面量去猜
  # 等于把生产者的实现细节抄进读者。
  kube -n "$NS" exec postgres-0 -- psql -U cog_user -d cogneva -A -F'|' -t -c \
    "select a.rule,
            coalesce(extract(epoch from (now() - a.fired_at))::bigint, -1),
            case when a.acknowledged_at is null then 'f' else 't' end,
            case when a.notified_at is null then 'f' else 't' end,
            case when exists (
                   select 1 from task_definition_read t
                    where t.event_id = 'signal:persisted_alert/' || a.rule
                 ) then 't' else 'f' end
       from alerts a
      where a.state = 'firing'
      order by a.rule;" >"$work/rows.txt" 2>"$work/err" ||
    unreadable "cannot read the alerts table: $(grep -v '^Defaulted container' "$work/err" | head -1)"
fi
# 空文件是合法答案（表里一条 firing 都没有），与读失败不同形：读失败由上面那条 `||` 兜住，
# 走到这里就说明 psql 自己说成功了——那么没有行就是没有行，不该印成「读不到」。

# ── 判词 ─────────────────────────────────────────────────────────────────
python3 -I - "$work/rows.txt" "$window_seconds" "$meta_rule" "${1:-}" <<'PY'
import sys

# not-a-bound: 参数解包，不是界
rows_path, window_seconds = sys.argv[1], int(sys.argv[2])
meta_rule = sys.argv[3]
mode = sys.argv[4]

def unread(what):
    print("alert-attention reading: " + what, file=sys.stderr)
    sys.exit(3)

rows, unparsable = [], 0
for line in open(rows_path, encoding="utf-8", errors="replace"):
    line = line.strip()
    if not line:
        continue
    fields = line.rsplit("|", 4)
    if len(fields) == 4:
        # 旧夹具/旧调用方的四列形状：没有第五列就是「没有任务」。
        fields.append("f")
    if len(fields) != 5:
        unparsable += 1
        continue
    rule, age, acked, notified, filed = fields
    try:
        age = int(age)
    except ValueError:
        unparsable += 1
        continue
    if any(v not in ("t", "f") for v in (acked, notified, filed)):
        unparsable += 1
        continue
    rows.append((rule, age, acked == "t", notified == "t", filed == "t"))
if unparsable:
    unread("%d unparsable row(s) from the alerts table" % unparsable)

firing = len(rows)
acknowledged = sum(1 for r in rows if r[2])
filed = sum(1 for r in rows if r[4])
unacknowledged = firing - acknowledged
unnotified = sum(1 for r in rows if not r[3])

# 负的 age 是这一行没有 `fired_at`（从没起过火），按最老算：恰恰是最该被点名的那一档，
# 而不是最年轻。两格分开算：`unacknowledged` 问的是人，判词问的是人**与**机器的并集。
unacked = [(rule, age) for rule, age, acked, _n, _f in rows if not acked]
oldest = max((a for _r, a in unacked), key=lambda a: (a < 0, a)) if unacked else 0

# 谁都没接：人没确认，机器也没给它开过任务。
unattended_rows = [(rule, age) for rule, age, acked, _n, filed in rows
                   if not acked and not filed]
oldest_unattended = (max((a for _r, a in unattended_rows), key=lambda a: (a < 0, a))
                     if unattended_rows else 0)

# 「响了超过窗口还没人接」：一条就够。按窗口而不是按比例判——十件事里接了九件，剩下那一件
# 仍然是没人接的那一件，比例会把它稀释掉。
unattended_rules = sorted({rule for rule, age in unattended_rows
                           if rule != meta_rule and (age < 0 or age > window_seconds)})
unattended = 1 if unattended_rules else 0
# 判词把自己那一条剔掉之后还剩几条行没人接——单独印出来，因为「没人接」与「有人没接」是
# 两个问题：counts（firing/unacknowledged）数的是表，判词数的是除自己以外的表。
meta_unacked = sum(1 for rule, _age in unattended_rows if rule == meta_rule)

values = [
    ("measured", 1,
     "Whether this beat could read the firing rows of the alerts table."),
    ("firing", firing,
     "Rows in the alerts table that are firing right now."),
    ("acknowledged", acknowledged,
     "Firing rows whose current episode carries a human acknowledgement."),
    ("filed", filed,
     "Firing rows the platform has already opened work for (a task keyed on the row's dedup key)."),
    ("unacknowledged", unacknowledged,
     "Firing rows whose current episode nobody has acknowledged."),
    ("unnotified", unnotified,
     "Firing rows the in-site bell has not written a notification for yet."),
    ("oldest_unacknowledged_age_seconds", oldest,
     "How long the oldest unacknowledged firing row has been firing; negative means it carries no firing time."),
    ("oldest_unattended_age_seconds", oldest_unattended,
     "How long the oldest firing row nobody attended (no acknowledgement, no work opened) has been firing."),
    ("window_seconds", window_seconds,
     "How long an unattended firing row may stand before it reads as unattended."),
    ("unattended", unattended,
     "Firing rows have stood with neither a human acknowledgement nor work opened for longer than the window."),
    ("meta_unacknowledged", meta_unacked,
     "Unacknowledged firing rows belonging to the verdict's own rule, which the verdict does not count."),
]

if mode == "--prometheus":
    for name, value, help_text in values:
        print("# HELP cogneva_alert_attention_%s %s" % (name, help_text))
        print("# TYPE cogneva_alert_attention_%s gauge" % name)
        print("cogneva_alert_attention_%s %s" % (name, value))
    if unattended_rules:
        def esc(text):
            return text.replace("\\", "\\\\").replace('"', '\\"')
        print("# HELP cogneva_alert_attention_unattended_rule A rule firing longer than the window with neither an acknowledgement nor work opened for it.")
        print("# TYPE cogneva_alert_attention_unattended_rule gauge")
        for rule in unattended_rules:
            print('cogneva_alert_attention_unattended_rule{rule="%s"} 1' % esc(rule))
else:
    print(" ".join("%s=%s" % (name, value) for name, value, _ in values))
    if unattended_rules:
        print("unattended_rules=" + ",".join(unattended_rules))

sys.exit(1 if unattended else 0)
PY
rc=$?
case "$rc" in
  0) exit 0 ;;
  1) exit 1 ;;
  *) unreadable "the verdict step exited $rc" ;;
esac
