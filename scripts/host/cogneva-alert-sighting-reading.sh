#!/usr/bin/env bash
# reading: producer=alert_sighting
# reading: series=cogneva_alert_sighting_firing,cogneva_alert_sighting_measured,cogneva_alert_sighting_oldest_unsighted_age_seconds,cogneva_alert_sighting_unsighted=verdict,cogneva_alert_sighting_unsighted_rule=error,cogneva_alert_sighting_window_seconds
# reading: note=可观测与告警面·告警行自己还在不在被看：表里正 firing 的行，写者最后一次报告「条件仍然成立」是什么时候。`alert_mirror` 判「该进表的进没进」、`alert_attention` 判「进了表有没有人接」，两条都以「这一行说的是真的」为前提，而一行可以是假的——条件早就没了，只是打开它的写者再也没回来关它；这种行在别处每一个读数上都是一个正常的、进行中的告警（计入 firing、计入 unacknowledged、成为最老的那一条）。它有一个很便宜的机器可读特征：写者每次看见条件仍然成立都会推进 `last_seen_at`，所以「开着的行 + `last_seen_at` 很久没动 = 没有写者在看它」。2026-10-23 实测就是靠它找到的：`pod_restarting_repeatedly`（Pod 早被删）与 `dag_task_stalled_after_ready` 两行的 `last_seen_at` 冻在 22:59:48——同一次数据库慢语句窗口里两次关行写失败、键照删，于是再没有东西会来关它们；这两行实际是靠人逐条对 Prometheus 才发现的。判据按窗口而不是「一冻就红」：写者有自己的节拍（30~60 秒一拍），部署一次会让它们停几分钟；窗口默认 900 秒（长过任何一次正常滚动、短到一行孤儿半小时内出现）。没有 `last_seen_at` 的行按最老算（它是从来没被看见过的那一档）。判词：cogneva_alert_sighting_unsighted（正 firing、超过窗口没人再报告过条件的行数，> 0 即红并点名）。读不到另算：PG 不通或行解析不了 ⇒ 一条序列都不印、退 3，避免「没有孤儿」与「读不出来」同形
# 可观测与告警面·告警行自己**还在不在被看**：表里正 firing 的行，最后一拍「条件仍然成立」
# 是什么时候记下的。
#
# 为什么需要这一格：前面两条读数问的是「该进表的进没进」（`alert_mirror`）与「进了有没有人接」
# （`alert_attention`），两条都以「这一行说的是真的」为前提。而一行可以是假的：它的条件早就
# 不成立了，只是**打开它的那个人再也没回来关它**。这种行在别处每一个读数上都是一个正常
# 的、正在进行中的告警——它计入 `firing`、计入 `unacknowledged`、成为「最老的那一条」。
#
# 它有一个很便宜的机器可读特征。写者每次看见条件仍然成立都会推进 `last_seen_at`（这一列存在的
# 全部意义就是这个），所以：
#
#   开着的行 + `last_seen_at` 很久没动 = 没有写者在看这一行了
#
# 2026-10-23 实测就是靠它找到的：`pod_restarting_repeatedly` 的 Pod 早被删掉、
# `dag_task_stalled_after_ready` 的条件早已不成立，两行的 `last_seen_at` 都冻在 22:59:48
# ——同一秒，正是数据库慢语句的那一秒，两次关行写失败、键照删，于是再没有东西会来关它们。
# 这一格在那一秒之后的半小时里就能把它们点出来；实际是靠人逐条对 Prometheus 才发现的。
#
# 判据为什么按**窗口**而不是「一冻就红」：写者有自己的节拍（30~60 秒一拍），部署一次会让它
# 们停几分钟（实测部署器滚动 54~185 秒没有可用的 Pod）。窗口默认 900 秒：长过任何一次正常
# 滚动，短到一行孤儿在半小时内出现。
#
# 序列：
#   cogneva_alert_sighting_measured                    这一拍有没有读到（1＝读到）
#   cogneva_alert_sighting_firing                      表里正 firing 的行数
#   cogneva_alert_sighting_unsighted                   其中超过窗口没人再看过的行数
#   cogneva_alert_sighting_oldest_unsighted_age_seconds 最老的那一行多久没被看过
#   cogneva_alert_sighting_window_seconds              判词用的窗口（判据与读数同一份字节）
#   cogneva_alert_sighting_unsighted_rule{rule}        点名的规则与各有几行（值＝行数）
#
# 读不到与不好是两件事：读不回来（PG 不通、行解析不了）⇒ 一条序列都不印、退 3。
#
# 用法：
#   bash scripts/host/cogneva-alert-sighting-reading.sh                # key=value 多行
#   bash scripts/host/cogneva-alert-sighting-reading.sh --prometheus   # 文本暴露格式
# 退出码：0 绿 / 1 红 / 2 用法不对 / 3 读不到。
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_ALERT_SIGHTING_ROWS            表里正 firing 的行，每行 `rule|age_seconds`
#                                          （age 负数＝这一行没有 `last_seen_at`）
#   COGNEVA_ALERT_SIGHTING_WINDOW_SECONDS  多久没被看过算「没人看了」，默认 900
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

window_seconds="${COGNEVA_ALERT_SIGHTING_WINDOW_SECONDS:-900}"
# not-a-bound: 窗口是查询范围，不是等待的界；到点不改变任何行为
case "$window_seconds" in ''|*[!0-9]*) window_seconds=900 ;; esac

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
  printf 'alert-sighting reading: %s\n' "$*" >&2
  exit 3
}

if [ -n "${COGNEVA_ALERT_SIGHTING_ROWS+x}" ]; then
  printf '%s\n' "$COGNEVA_ALERT_SIGHTING_ROWS" >"$work/rows.txt"
else
  # 一行一个实例：同一条规则可以在两个标签集上各开一行，按规则名聚合会把「三件事没人看」
  # 读成「一件事」。`rule` 只用来点名，判词数的是行。
  kube -n "$NS" exec postgres-0 -- psql -U cog_user -d cogneva -A -F'|' -t -c \
    "select a.rule,
            case when a.last_seen_at is null then -1
                 else extract(epoch from (now() - a.last_seen_at))::bigint end
       from alerts a
      where a.state = 'firing'
      order by a.rule;" >"$work/rows.txt" 2>"$work/err" ||
    unreadable "cannot read the alerts table: $(head -1 "$work/err" 2>/dev/null)"
fi
# 空文件是合法答案（一条 firing 都没有），与读失败不同形：读失败由上面那条 `||` 兜住。

python3 -I - "$work/rows.txt" "$window_seconds" "${1:-}" <<'PY'
import sys

# not-a-bound: 参数解包，不是界
rows_path, window_seconds = sys.argv[1], int(sys.argv[2])
mode = sys.argv[3]

def unread(what):
    print("alert-sighting reading: " + what, file=sys.stderr)
    sys.exit(3)

rows, unparsable = [], 0
for line in open(rows_path, encoding="utf-8", errors="replace"):
    line = line.strip()
    if not line:
        continue
    fields = line.rsplit("|", 1)
    if len(fields) != 2:
        unparsable += 1
        continue
    rule, age = fields
    try:
        age = int(age)
    except ValueError:
        unparsable += 1
        continue
    rows.append((rule, age))
if unparsable:
    unread("%d unparsable row(s) from the alerts table" % unparsable)

firing = len(rows)
# 负的 age 是没有 `last_seen_at` 的行，按最老算：它是**从来没有**被谁看见过的那一档，
# 恰恰是最该被点名的，而不是最新的。
unsighted_rows = [(rule, age) for rule, age in rows if age < 0 or age > window_seconds]
oldest = max((a for _r, a in unsighted_rows), key=lambda a: (a < 0, a)) if unsighted_rows else 0
by_rule = {}
for rule, _age in unsighted_rows:
    by_rule[rule] = by_rule.get(rule, 0) + 1

values = [
    ("measured", 1,
     "Whether this beat could read the firing rows of the alerts table."),
    ("firing", firing,
     "Rows in the alerts table that are firing right now."),
    ("unsighted", len(unsighted_rows),
     "Firing rows no writer has reported still true for longer than the window."),
    ("oldest_unsighted_age_seconds", oldest,
     "How long the oldest unsighted firing row has gone unreported; negative means it carries no sighting time."),
    ("window_seconds", window_seconds,
     "How long a firing row may go unreported before it reads as unsighted."),
]

if mode == "--prometheus":
    for name, value, help_text in values:
        print("# HELP cogneva_alert_sighting_%s %s" % (name, help_text))
        print("# TYPE cogneva_alert_sighting_%s gauge" % name)
        print("cogneva_alert_sighting_%s %s" % (name, value))
    if by_rule:
        def esc(text):
            return text.replace("\\", "\\\\").replace('"', '\\"')
        print("# HELP cogneva_alert_sighting_unsighted_rule Firing rows nobody has reported still true, by rule.")
        print("# TYPE cogneva_alert_sighting_unsighted_rule gauge")
        for rule in sorted(by_rule):
            print('cogneva_alert_sighting_unsighted_rule{rule="%s"} %d'
                  % (esc(rule), by_rule[rule]))
else:
    print(" ".join("%s=%s" % (name, value) for name, value, _ in values))
    if by_rule:
        print("unsighted_rules=" + ",".join(
            "%s(%d)" % (rule, n) for rule, n in sorted(by_rule.items())))

sys.exit(1 if unsighted_rows else 0)
PY
rc=$?
case "$rc" in
  0) exit 0 ;;
  1) exit 1 ;;
  *) unreadable "the verdict step exited $rc" ;;
esac
