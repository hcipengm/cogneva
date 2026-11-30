#!/usr/bin/env bash
# reading: producer=alert_traffic
# reading: series=cogneva_alert_traffic_measured,cogneva_alert_traffic_window_seconds,cogneva_alert_traffic_bound_rows_per_rule,cogneva_alert_traffic_bound_short_lived_per_rule,cogneva_alert_traffic_noisy=verdict,cogneva_alert_traffic_rows,cogneva_alert_traffic_episodes,cogneva_alert_traffic_busiest_episode_rows,cogneva_alert_traffic_short_lived,cogneva_alert_traffic_noisy_rule=error
# reading: note=资源管理面·告警账的流量：每条规则一小时往 `alerts` 表里写多少行、这些行活多久。同族的 `alert_mirror` 判「该进表的进没进」、`alert_attention` 判「进了表有没有人看」，两条都是逐行的读数，没有一条在看这张表本身以什么速度长——于是两种坏法只能靠人去数表：2026-10-22 `stream_consumer_stalled` 六小时写 82 行、每行一分钟内 resolve（一个 Pod 一生的抖动被写成一条告警），同一天 `governance_face_not_on_target` 在一拍里写 17 行、一分钟后全消（一次注册表读不到按面报了 17 次）。两个数分开数，因为修法不同：行数多＝读表的人只剩「又来了」，该给保持时长或改判据的形状；短命行多＝写下去又立刻收回，该给 `for_seconds`。判词取或。界取现网 7 天「每规则每小时最高行数」：正常峰值 10/9/6/5，被抓的两条是 29（其中 20 条短命）与 17，所以界取 12 行、8 条短命
# 资源管理面·告警账的**流量**：每条规则一小时往 `alerts` 表里写多少行、这些行活多久。
#
# 为什么需要这一格：同族的 `alert_mirror` 判「该进表的进没进」，`alert_attention` 判「进了表
# 有没有人看」，两条都是**逐行**的读数——没有一条在看「这张表本身在以什么速度长」。于是
# 两种坏法是靠人去数表才发现的：
#   - 2026-10-22 `stream_consumer_stalled` 六小时写了 82 行，每行一分钟内 resolve，
#     `dedup_key` 逐行不同（每个 worker Pod 的每个 inbox 各一行）——一个 Pod 一生的抖动
#     被写成一条告警。**这一条的诊断当天写错过一次**：它一直有 `for_seconds: 300`，
#     再看是某一刻整个进程的读循环一起站在总线上不出声（同一秒从 4 秒跳到 69 秒），
#     而拒绝计数始终是 0——挂住的读不是被拒的读，没有任何东西数得到它，也没有任何东西
#     会让连接重来，最后是内核的 TCP 超时把它救回来的。修的是期限（见 cog_redis 的响应
#     超时与 cog-stream 的读期限），不是保持时长。
#   - 同一天 `governance_face_not_on_target` 在一拍里写了 17 行、一分钟后全消——
#     一次「注册表读不到」按面报了 17 次，而面上 17 行长得像 17 件事。
# 两件事的共同点不是界摆错了，而是**这张表被写得太快**，而告警预算这一面当时只有界
# （阈值），没有流量。
#
# 两个数分开数，因为它们指向两种不同的修法：
#   1. **行数**：一小时写了多少行。多到一定程度，读表的人只剩「又来了」这一种读法。
#   2. **短命行**：`resolved_at - fired_at < 60 秒` 的行有多少。这一档点名的是
#      「写下去又立刻收回」——抖动、生命周期、进程刚起来的那一拍。它该有保持时长
#      （Prometheus 的 `for`，本仓的 `for_seconds`），而不是让每一条都进账。
# 只看行数会漏掉一次 17 行的爆发（一小时里 17 不算多），只看短命会漏掉「稳定地每十分钟
# 重开一次」的那一类（每行都活得挺久）。所以两个数都在，判词取或。
#
# 界怎么来的（2026-10-22 实测，现网 7 天，按「每条规则每小时的最高行数」取）：
#   正常规则的峰值是 10（`background_loop_restarted`）、9（`decomposition_orphaned`）、
#   6、5、4……；要抓的两条是 29 行 / 其中 20 行短命，与 17 行。界取 12 行与 8 条短命行：
#   在正常峰值之上留一格余量，又远低于被抓到的那两条。这两个数写在这份脚本里而不是写进
#   Prometheus 规则，是因为它们判的是「这一小时的账本长成什么样」，不是某一条业务判据的界。
#
# 序列：
#   cogneva_alert_traffic_measured                  这一拍有没有读到（1＝读到）
#   cogneva_alert_traffic_window_seconds            窗口（判据与读数同一份字节）
#   cogneva_alert_traffic_bound_rows_per_rule       每小时每规则的行数界
#   cogneva_alert_traffic_bound_short_lived_per_rule 每小时每规则的短命行界
#   cogneva_alert_traffic_rows{rule}                窗口里这条规则写了几行
#   cogneva_alert_traffic_episodes{rule}            其中多少个不同的 dedup_key（几件事）
#   cogneva_alert_traffic_busiest_episode_rows{rule} 最忙的那个键上写了几行（同一件事反复写）
#   cogneva_alert_traffic_short_lived{rule}         其中活不过一分钟的行数
#   cogneva_alert_traffic_noisy                     有规则越界（判词）
#   cogneva_alert_traffic_noisy_rule{rule}          越界的那几条（值恒为 1，名字在标签上）
#
# 读不到与不好是两件事：读不回来 ⇒ 一条序列都不印、退 3（聚合器把 0 与 1 都算「跑成了」，
# 所以红必须是一条序列，缺席必须长得像缺席）。
#
# 用法：
#   bash scripts/host/cogneva-alert-traffic-reading.sh                # key=value 多行
#   bash scripts/host/cogneva-alert-traffic-reading.sh --prometheus   # 文本暴露格式
# 退出码：0 绿（没有规则越界）/ 1 红 / 2 用法不对 / 3 读不到。
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_ALERT_TRAFFIC_ROWS            窗口里的行，每行 `rule|dedup_key|lifetime_seconds`
#                                          （未 resolve 的行 lifetime 取 -1）
#   COGNEVA_ALERT_TRAFFIC_WINDOW_SECONDS  窗口，默认 3600
#   COGNEVA_ALERT_TRAFFIC_MAX_ROWS        每规则每窗口的行数界，默认 12
#   COGNEVA_ALERT_TRAFFIC_MAX_SHORT_LIVED 每规则每窗口的短命行界，默认 8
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

window_seconds="${COGNEVA_ALERT_TRAFFIC_WINDOW_SECONDS:-3600}"
# not-a-bound: 窗口是查询范围，不是等待的界；到点不改变任何行为
case "$window_seconds" in ''|*[!0-9]*) window_seconds=3600 ;; esac
max_rows="${COGNEVA_ALERT_TRAFFIC_MAX_ROWS:-12}"
case "$max_rows" in ''|*[!0-9]*) max_rows=12 ;; esac
max_short_lived="${COGNEVA_ALERT_TRAFFIC_MAX_SHORT_LIVED:-8}"
case "$max_short_lived" in ''|*[!0-9]*) max_short_lived=8 ;; esac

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
  printf 'alert-traffic reading: %s\n' "$*" >&2
  exit 3
}

# ── 表：窗口里写下的行，连同它们活了多久 ───────────────────────────────────
# 一行一个**实例**（rule + dedup_key）而不是一条规则：同一件事反复重开与许多件事各写一行
# 是两种坏法，只有把键留在行里才分得出来。
if [ -n "${COGNEVA_ALERT_TRAFFIC_ROWS+x}" ]; then
  printf '%s\n' "$COGNEVA_ALERT_TRAFFIC_ROWS" >"$work/rows.txt"
else
  kube -n "$NS" exec postgres-0 -- psql -U cog_user -d cogneva -A -F'|' -t -c \
    "select rule,
            dedup_key,
            case when resolved_at is null then -1
                 else extract(epoch from (resolved_at - fired_at))::bigint end
       from alerts
      where fired_at > now() - interval '${window_seconds} seconds'
      order by rule;" >"$work/rows.txt" 2>"$work/err" ||
    unreadable "cannot read the alerts table: $(head -1 "$work/err" 2>/dev/null)"
fi
# 空文件是合法答案（窗口里一行都没写），与读失败不同形：读失败由上面那条 `||` 兜住。

# ── 判词 ─────────────────────────────────────────────────────────────────
python3 -I - "$work/rows.txt" "$window_seconds" "$max_rows" "$max_short_lived" "${1:-}" <<'PY'
import sys

rows_path = sys.argv[1]
window_seconds = int(sys.argv[2])
max_rows = int(sys.argv[3])
max_short_lived = int(sys.argv[4])
mode = sys.argv[5]

def unread(what):
    print("alert-traffic reading: " + what, file=sys.stderr)
    sys.exit(3)

by_rule = {}
unparsable = 0
for line in open(rows_path, encoding="utf-8", errors="replace"):
    line = line.rstrip("\n")
    if not line.strip():
        continue
    try:
        rule, dedup_key, lifetime = line.rsplit("|", 2)
        lifetime = int(lifetime)
    except ValueError:
        unparsable += 1
        continue
    by_rule.setdefault(rule, []).append((dedup_key, lifetime))
if unparsable:
    unread("%d unparsable row(s) from the alerts table" % unparsable)

# 短命：真的起过火（lifetime >= 0）且活不过一分钟。未 resolve 的行（-1）不算短命——
# 它还在响，那是「一件事开着」，不是「写了又收回」。
SHORT_LIVED_SECONDS = 60  # tunable: fixed — 规则求值间隔 1 分钟（所有告警清单的 evaluation_interval）

stats = []
for rule, rows in by_rule.items():
    per_key = {}
    for key, lifetime in rows:
        per_key[key] = per_key.get(key, 0) + 1
    short = sum(1 for _k, lifetime in rows if 0 <= lifetime < SHORT_LIVED_SECONDS)
    stats.append({
        "rule": rule,
        "rows": len(rows),
        "episodes": len(per_key),
        "busiest": max(per_key.values()) if per_key else 0,
        "short_lived": short,
    })
stats.sort(key=lambda s: (-s["rows"], s["rule"]))

noisy = sorted(
    s["rule"] for s in stats
    if s["rows"] > max_rows or s["short_lived"] > max_short_lived
)
verdict = 1 if noisy else 0

values = [
    ("measured", 1,
     "Whether this beat could read the alerts table."),
    ("window_seconds", window_seconds,
     "The window the traffic is counted over."),
    ("bound_rows_per_rule", max_rows,
     "Rows one rule may write per window before it reads as noisy."),
    ("bound_short_lived_per_rule", max_short_lived,
     "Rows one rule may write that resolve within a minute before it reads as flapping."),
    ("noisy", verdict,
     "At least one rule wrote more rows, or more short-lived rows, than the bound allows."),
]

def esc(text):
    return text.replace("\\", "\\\\").replace('"', '\\"')

if mode == "--prometheus":
    for name, value, help_text in values:
        print("# HELP cogneva_alert_traffic_%s %s" % (name, help_text))
        print("# TYPE cogneva_alert_traffic_%s gauge" % name)
        print("cogneva_alert_traffic_%s %s" % (name, value))
    per_rule = [
        ("rows", "rows", "Rows this rule wrote into the alerts table inside the window."),
        ("episodes", "episodes", "Distinct dedup_keys this rule wrote inside the window."),
        ("busiest_episode_rows", "busiest",
         "Rows the busiest single dedup_key of this rule wrote inside the window."),
        ("short_lived", "short_lived",
         "Rows of this rule that resolved within a minute of firing."),
    ]
    for name, key, help_text in per_rule:
        print("# HELP cogneva_alert_traffic_%s %s" % (name, help_text))
        print("# TYPE cogneva_alert_traffic_%s gauge" % name)
        for s in stats:
            print('cogneva_alert_traffic_%s{rule="%s"} %s' % (name, esc(s["rule"]), s[key]))
    print("# HELP cogneva_alert_traffic_noisy_rule A rule that wrote more rows, or more "
          "short-lived rows, than the bound allows.")
    print("# TYPE cogneva_alert_traffic_noisy_rule gauge")
    for rule in noisy:
        print('cogneva_alert_traffic_noisy_rule{rule="%s"} 1' % esc(rule))
else:
    print(" ".join("%s=%s" % (name, value) for name, value, _ in values))
    for s in stats:
        print("rule=%s rows=%s episodes=%s busiest=%s short_lived=%s"
              % (s["rule"], s["rows"], s["episodes"], s["busiest"], s["short_lived"]))
    if noisy:
        print("noisy_rules=" + ",".join(noisy))

sys.exit(1 if verdict else 0)
PY
rc=$?
case "$rc" in
  0) exit 0 ;;
  1) exit 1 ;;
  *) unreadable "the verdict step exited $rc" ;;
esac
