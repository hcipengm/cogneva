#!/usr/bin/env bash
# reading: producer=alert_mirror
# reading: series=cogneva_alert_mirror_applied_rules,cogneva_alert_mirror_configured,cogneva_alert_mirror_declared_rules,cogneva_alert_mirror_measured,cogneva_alert_mirror_missing=verdict,cogneva_alert_mirror_missing_rule=error,cogneva_alert_mirror_oldest_open_age_seconds,cogneva_alert_mirror_own_rules_firing,cogneva_alert_mirror_prometheus_firing,cogneva_alert_mirror_prometheus_rules,cogneva_alert_mirror_rows_open,cogneva_alert_mirror_rows_total,cogneva_alert_mirror_stale_rows=verdict,cogneva_alert_mirror_stale_rule=error,cogneva_alert_mirror_unapplied=verdict,cogneva_alert_mirror_unapplied_rule=error,cogneva_alert_mirror_unconfigured=verdict,cogneva_alert_mirror_unmirrored_firing=verdict,cogneva_alert_mirror_unmirrored_ignored_firing,cogneva_alert_mirror_unmirrored_measured=verdict,cogneva_alert_mirror_unmirrored_rule=error,cogneva_alert_mirror_unmirrored_unselected_firing,cogneva_alert_mirror_unmirrored_unselected_rule,cogneva_alert_mirror_views=verdict,cogneva_alert_mirror_views_disagree_rule=error,cogneva_alert_mirror_views_measured=verdict
# reading: note=资源管理面·告警的回写：Prometheus 自己求值的告警有没有进到那一张表——树上声明了几条、集群里 apply 了几条、跑着的配置里开没开镜像、正 firing 的有没有开着行、开着的行还在不在被看见（四种红各自一格）；以及「账本是不是全集」——Prometheus 里在响、却连镜像选择器都看不见的规则（`unmirrored` / `unmirrored_unselected`）：它们不是抄漏，是从没进过账本；这一批判不判红取决于 `mirror_alerts.include_unmarked`——开着时每条都是缺口（`unmirrored_firing` 判红），关着时是写下来的决定（`unmirrored_unselected_firing` 只印不判，2026-10-23 实测：不读这个键，默认配置下这条判词对着两个已过期的构建失败永远亮着）。判词：cogneva_alert_mirror_unapplied（清单没上集群）、cogneva_alert_mirror_unconfigured（配置没生效）、cogneva_alert_mirror_missing（抄漏了）、cogneva_alert_mirror_stale_rows（停下来不再看它）、cogneva_alert_mirror_unmirrored_firing（在响但从不进账本）、cogneva_alert_mirror_unmirrored_measured=0（全集这一面读不到，未知不是完整）、cogneva_alert_mirror_views（写者按 `/api/v1/alerts` 关行、这一面按 PromQL `ALERTS` 判缺口，两个视图对「谁在响」说的不是同一批：2026-10-26 实测 `CognevaAlertAccountNoisy` 在 `ALERTS` 里烧到 01:51，表里那行 21:48 就关掉了，而 `missing` 整段读 0——分歧不为 0 时「缺口为 0」不是证据；`views_disagree_rule{rule,only}` 点名并说出只在哪一面）、cogneva_alert_mirror_views_measured=0（写者那一面读不到，两个视图没比过，不是一致）
# 资源管理面·告警镜像的**回写**读数：Prometheus 自己求值出来的告警，有没有真的进到那一张表。
#
# 为什么需要这一格：本仓的 PrometheusRule 规则带 `cogneva_io_managed="true"`，进程每拍把它们
# 从 `/api/v1/alerts` 抄进 `alerts` 表，WebUI 的告警面读的正是这张表。这条链有三个可断的点，
# 而它们在读数面上**彼此不同形**，所以必须分开数：
#   1. **配置没生效**：活配置（ConfigMap `cogneva-json`）里没有 `mirror_alerts`，而树上的规则
#      库里有 N 条带标记的规则。此时每一枚标记都只是一行注释——规则响它的，表里什么都没有。
#      这是「落地≠生效」：代码与清单换了，跑着的那份配置还是旧的。
#   2. **抄漏了**：Prometheus 里正 firing 的带标记规则，表里没有开着的行。与 1 的区别是
#      配置对、进程也在抄，但某一拍/某一条没抄进去（读解析失败、写入失败、名字被判成自己
#      求值的那批而跳过）。
#   3. **停了**：表里开着、但 `last_seen_at` 不再走动。行还在，看的人以为它新鲜；实际没有
#      任何东西在看它。这一格与 1、2 都不同——它说明曾经通过、后来停了。
#   4. **从来没进过选择器**：Prometheus 里在响、但**不带标记**的规则。它们不是抄漏——第 1、
#      2、3 格问的都是带标记那一批的去向；这一批从选择器上就被排除了，账本里根本没有它的位置。
#      2026-10-23 实测：Prometheus 有 6 条在响，`KubeJobFailed` 与三条 `CPUThrottlingHigh`
#      完全不进表，而读数在四格上全绿——「账本是不是全集」这个问题当时没有判据。
#      上游规则怎么进账本（放宽选择器 / 引入 Alertmanager）是另一个决定。
#
#      这一格**判不判红取决于配置**，所以判据必须读配置：`mirror_alerts.include_unmarked`
#      开着时，全部 firing 都该进账本，选择器没盖到的每一条都是缺口（`unmirrored_firing`）；
#      关着时（默认），不带标记的那一批是**写下来的决定**，与 `exclude` 里的哨兵同一档——
#      印出来、点名，但不判红（`unmirrored_unselected_firing`）。不读这个键就会出两种错，
#      两种都实测过：默认配置下这条判词**永远亮着**（2026-10-23：`KubeJobFailed` 两个已过期的
#      构建失败挂了十几个小时，`CognevaAlertMirrorUnmirrored` 一路红），而永远亮的判词与没
#      判词同价；反过来，有人把 `include_unmarked` 打开后缺口若仍不判红，账本就悄悄不再全。
#
# 判据为什么按**规则名**比而不是按 dedup_key 比：dedup_key 是身份标签的序列化
# （`rule:k=v,k=v`），在宿主上重算它就是把写面的那条规则抄一遍——两份实现下的同一个键，
# 总有一份先漂。按规则名比够回答这一格要问的问题（「这件事进表了吗」），而且它对标签集
# 在两侧有任何不一致都不敏感。「同一规则多个实例、只抄了一部分」这一段按规则名比看不见，
# 它的守卫是计数面：`prometheus_firing` 与 `rows_open` 并排印出来，差得远时人看得见。
#
# 序列：
#   cogneva_alert_mirror_measured            这一拍有没有读到（1＝读到）
#   cogneva_alert_mirror_configured          活配置里有没有 `mirror_alerts`（0/1）
#   cogneva_alert_mirror_declared_rules      树上的规则库里带标记的规则名个数（分母）
#   cogneva_alert_mirror_prometheus_firing   Prometheus 里正 firing 的带标记序列条数
#   cogneva_alert_mirror_prometheus_rules    其中不同的规则名个数
#   cogneva_alert_mirror_own_rules_firing    其中名字属于本进程自己规则表的（镜像按设计跳过）
#   cogneva_alert_mirror_rows_open           表里开着的镜像行数（`source=prometheus_alerts`）
#   cogneva_alert_mirror_rows_total          表里镜像行总数（含已 resolve 的）
#   cogneva_alert_mirror_oldest_open_age_seconds  最老的一条开着的镜像行多久没见过了
#   cogneva_alert_mirror_unconfigured        声明了、活配置里却没有（判词）
#   cogneva_alert_mirror_unapplied           声明了、集群里没有的那几条（判词）
#   cogneva_alert_mirror_unapplied_rule{rule} 那几条点名（值恒为 1，名字在标签上；不是判词）
#   cogneva_alert_mirror_missing             firing 的规则在表里没有开着的行（判词）
#   cogneva_alert_mirror_missing_rule{rule}  缺口点名（值恒为 1，名字在标签上；不是判词）
#   cogneva_alert_mirror_stale_rows          开着但不再被看见的行数（判词）
#   cogneva_alert_mirror_stale_rule{rule}    停了的那几条点名（值恒为 1，名字在标签上；不是判词）
#   cogneva_alert_mirror_unmirrored_measured 这一拍读不读得到「全部 firing」那一面（1＝读到）
#   cogneva_alert_mirror_unmirrored_firing   在响、却不在镜像选择器里的规则名个数（判词；
#                                            只在 `include_unmarked` 开着时才会大于 0）
#   cogneva_alert_mirror_unmirrored_rule{rule} 那几条点名（值恒为 1；不是判词）
#   cogneva_alert_mirror_unmirrored_unselected_firing 同上，但配置声明了这一批不进账本
#                                            （`include_unmarked` 关着）：印出来、点名，不判红
#   cogneva_alert_mirror_unmirrored_unselected_rule{rule} 那几条点名（值恒为 1；不是判词）
#   cogneva_alert_mirror_unmirrored_ignored_firing 哨兵（Watchdog / InfoInhibitor）在响的个数：
#                                            按设计不计入缺口，但也不静默丢弃
#   cogneva_alert_mirror_views_measured      这一拍读不读得到写者自己的那个视图（1＝读到）
#   cogneva_alert_mirror_views               两个视图对「谁在响」的分歧条数（判词）
#   cogneva_alert_mirror_views_disagree_rule{rule,only} 分歧点名（only=promql 只在这一面、
#                                            only=alerts_api 只在写者那一面；值恒为 1；不是判词）
#
# 为什么要有 `views`：写者（进程里的镜像）判断「还在不在响」读的是 `/api/v1/alerts`，
# 而这份读数的 `missing` 用 PromQL `ALERTS{alertstate="firing"}` 量。同一台 Prometheus 的
# 两个视图并不总是同一批告警——2026-10-26 实测：`CognevaAlertAccountNoisy` 在
# `ALERTS` 里 21:25→01:51 一直在 firing，表里那一行却在 21:48 就关掉了，而这一格当时读 0。
# 读数的判据落在写者不看的那个视图上，缺口就能整段隐形。两把尺子量同一件事时，先把
# 尺子之间的差量出来，再谈缺口——差量不为 0 时 `missing` 的 0 没有意义。
#
# 读不到与不好是两件事：任何一路读不回来（Prometheus、PG、活配置）⇒ 一条序列都不印、退 3。
# 聚合器把 0 与 1 都算「跑成了」，所以红必须是一条序列——缺席必须长得像缺席。
#
# 用法：
#   bash scripts/host/cogneva-alert-mirror-reading.sh                # key=value 多行
#   bash scripts/host/cogneva-alert-mirror-reading.sh --prometheus   # 文本暴露格式
# 退出码：0 绿 / 1 红（配置没生效、有缺口、有停住的行、或账本不是全集）/ 2 用法不对 / 3 读不到。
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_ALERT_MIRROR_ALERTS_JSON  一份 Prometheus `/api/v1/query` 响应（离线复跑）
#   COGNEVA_ALERT_MIRROR_ALL_ALERTS_JSON  同上，但问的是**全部** firing（不加标记过滤）；
#                                     离线复跑不给这一路就记成 `unmirrored_measured=0`，不记成 0 条
#   COGNEVA_ALERT_MIRROR_API_ALERTS_JSON  一份 `/api/v1/alerts` 响应——**写者**读的就是这一路；
#                                     离线复跑不给它记成 `views_measured=0`，不记成「两个视图一致」
#   COGNEVA_ALERT_MIRROR_RULES_JSON   一份 `kubectl get prometheusrule -o json` 的响应
#   COGNEVA_ALERT_MIRROR_ROWS         表里的行，每行 `rule|age_seconds`
#   COGNEVA_ALERT_MIRROR_ROWS_TOTAL   镜像行总数
#   COGNEVA_ALERT_MIRROR_CONFIG       活配置的 `cogneva.json` 正文
#   COGNEVA_ALERT_MIRROR_REPO         规则库所在的公开仓（默认本仓隔壁的 cogneva）
#   COGNEVA_ALERT_MIRROR_STALE_SECONDS  多久不算「还在被看见」，默认 600（进程每 60 秒一拍）
set -uo pipefail
# Generated observability tree: regenerate at read time (never committed).
_obs_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
while [ "${_obs_root}" != "/" ] && [ ! -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; do
  _obs_root="$(dirname "${_obs_root}")"
done
if [ -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; then
  bash "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" --ensure "${_obs_root}" >/dev/null 2>&1 || true
fi


case "${1:-}" in
  ""|--key-value|--prometheus) ;;
  *)
    echo "usage: $0 [--key-value|--prometheus]" >&2
    exit 2
    ;;
esac

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
REPO="${COGNEVA_ALERT_MIRROR_REPO:-$(cd "$ROOT/.." && pwd)/cogneva}"
NS="${COGNEVA_NS:-cogneva}"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"
PROM="${COGNEVA_GOVERNANCE_PROM_URL:-}"
prom_ns="${COGNEVA_PROM_NAMESPACE:-monitoring}"
prom_svc="${COGNEVA_PROM_SERVICE:-cog-observability-prometheus}"
prom_svc_port="${COGNEVA_PROM_SERVICE_PORT:-9090}"
prom_proxy="/api/v1/namespaces/$prom_ns/services/$prom_svc:$prom_svc_port/proxy"
CM_NAME="${COGNEVA_ALERT_MIRROR_CONFIGMAP:-cogneva-json}"
CM_KEY="${COGNEVA_ALERT_MIRROR_CONFIGKEY:-cogneva.json}"

stale_seconds="${COGNEVA_ALERT_MIRROR_STALE_SECONDS:-600}"
# not-a-bound: 窗口是查询范围，不是等待的界；到点不改变任何行为
case "$stale_seconds" in ''|*[!0-9]*) stale_seconds=600 ;; esac

kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$PROM" ] && [ -z "$kubectl_sudo" ]; then
  if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi
kube() { # $1…= 子命令；stdout 给调用者，stderr 丢掉（失败的形状由调用者判）
  if [ "$kubectl_sudo" = 1 ]; then sudo -n "$kubectl_bin" "$@"; else "$kubectl_bin" "$@"; fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

unreadable() {
  printf 'alert-mirror reading: %s\n' "$*" >&2
  exit 3
}

# ── 1. 树上的声明面：规则库里带标记的规则**名字** ──────────────────────────
# 这是**分母**。没有它，「活配置里没开镜像」在读数上与「本来就没什么要抄的」同形。
#
# 数名字，不数带标记的行：2026-10-22 实测，规则库开头的注释里写着
# `每条规则都带 cogneva_io_managed: "true"`，第一条 `grep -c` 版本把它算成第 41 条规则，
# 而集群里老实数是 40——于是一条健康的树被读成「有一条没 apply」。裸子串匹配上了注释，
# 而注释里提一个标签名是最自然不过的写法。
#
# 归属靠缩进：标记行必须比它那条 `- alert:` 更深，才算这条规则的标签。这样注释（行首
# `#`）、组级标签、以及下一段说明都不会被算进上一条规则。
manifests="$REPO/deploy/observability/manifests"
[ -d "$manifests" ] || unreadable "the rule library is not at $manifests"
python3 -I - "$manifests" >"$work/declared.txt" <<'PY' ||
import os, re, sys

rule_re = re.compile(r'^(\s*)-\s+alert:\s*(\S+)')
mark_re = re.compile(r'^(\s*)cogneva_io_managed:\s*"?true"?\s*$')
names = []
for dirpath, _dirs, files in os.walk(sys.argv[1]):
    for fn in sorted(files):
        if not fn.endswith((".yaml", ".yml")):
            continue
        cur, cur_indent = None, -1
        with open(os.path.join(dirpath, fn), encoding="utf-8", errors="replace") as fh:
            for line in fh:
                m = rule_re.match(line)
                if m:
                    cur, cur_indent = m.group(2).strip("\"'"), len(m.group(1))
                    continue
                m = mark_re.match(line)
                if m and cur is not None and len(m.group(1)) > cur_indent:
                    names.append(cur)
                    cur = None
for name in sorted(set(names)):
    print(name)
PY
  unreadable "cannot parse the marked rules in $manifests"
declared="$(wc -l <"$work/declared.txt" | tr -d ' ')"
case "$declared" in ''|*[!0-9]*) unreadable "cannot count the marked rules in $manifests" ;; esac

# ── 2. 活配置：跑着的那一份有没有 mirror_alerts ───────────────────────────
# 取整份 ConfigMap 再让 python 取那个键，不用 jsonpath 拼键名：键里有 `.`，jsonpath 要求把
# 它转义成 `\.`，而在双引号里做这层转义实测会把 `{.data.cogneva.json}` 拼坏（bash 先吃掉
# 一层反斜杠），读回来的是 `json` 两个字——于是「配置读不到」被读成「配置里没有这一节」。
if [ -n "${COGNEVA_ALERT_MIRROR_CONFIG+x}" ]; then
  printf '%s' "$COGNEVA_ALERT_MIRROR_CONFIG" >"$work/config.json"
else
  kube -n "$NS" get cm "$CM_NAME" -o json >"$work/cm.json" 2>"$work/err" ||
    unreadable "cannot read $NS/$CM_NAME: $(head -1 "$work/err" 2>/dev/null)"
  python3 -I - "$work/cm.json" "$CM_KEY" >"$work/config.json" <<'PY' ||
import json, sys

cm = json.load(open(sys.argv[1]))
key = sys.argv[2]
body = (cm.get("data") or {}).get(key)
if not body:
    raise SystemExit("%s has no data.%s" % (cm.get("metadata", {}).get("name", "?"), key))
sys.stdout.write(body)
PY
    unreadable "the live config $NS/$CM_NAME has no readable data.$CM_KEY"
fi

# ── 3. 集群里的规则对象：带标记的规则上了集群没有 ─────────────────────────
# 与第 1 步是两个方向：树上写了、集群里没有 ⇒ 清单没 apply（修法是重跑那一面）；
# 集群里有、活配置里没开 ⇒ 装了但进程不抄（修法是重新部署让配置生效）。两种红都叫
# 「没落地」，但坏在链路的不同段上，混成一个数就没人知道该去动哪一头。
rules_ns="${COGNEVA_PROM_NAMESPACE:-monitoring}"
if [ -n "${COGNEVA_ALERT_MIRROR_RULES_JSON+x}" ]; then
  cp "$COGNEVA_ALERT_MIRROR_RULES_JSON" "$work/rules.json" 2>/dev/null ||
    unreadable "the injected rule listing is not readable"
else
  kube -n "$rules_ns" get prometheusrule -o json >"$work/rules.json" 2>"$work/err" ||
    unreadable "cannot list PrometheusRule objects in $rules_ns: $(head -1 "$work/err" 2>/dev/null)"
fi

# ── 4. Prometheus：正 firing 的带标记序列 ─────────────────────────────────
if [ -n "${COGNEVA_ALERT_MIRROR_ALERTS_JSON+x}" ]; then
  cp "$COGNEVA_ALERT_MIRROR_ALERTS_JSON" "$work/alerts.json" 2>/dev/null ||
    unreadable "the injected alerts response is not readable"
else
  q='ALERTS%7Balertstate%3D%22firing%22%2Ccogneva_io_managed%3D%22true%22%7D'
  url="/api/v1/query?query=$q"
  if [ -n "$PROM" ]; then
    curl -sf "$PROM$url" -o "$work/alerts.json" 2>"$work/err" ||
      unreadable "cannot query $PROM$url: $(head -1 "$work/err" 2>/dev/null)"
  else
    kube get --raw "$prom_proxy$url" >"$work/alerts.json" 2>"$work/err" ||
      unreadable "cannot query $prom_ns/$prom_svc:9090: $(head -1 "$work/err" 2>/dev/null)"
  fi
  [ -s "$work/alerts.json" ] || unreadable "the Prometheus response is empty"
fi

# ── 4b. Prometheus：**全部**正 firing 的告警（不加标记过滤） ────────────────
# 第 4 步的选择器把不带标记的规则挡在外面，这一半在读数上从来不存在。多问一句，账本是不
# 是全集才有判据。这一路读不回来**不**让整份读数退 3：另外四格照样是有效读数，把它们一起
# 丢掉换一个未知，损失更大。代价是这一格的「读不到」必须自成一态（`unmirrored_measured=0`
# 并判红）——印成 0 就等于说「没有未镜像的告警」，那正是要防的那种绿。
all_ok=1
if [ -n "${COGNEVA_ALERT_MIRROR_ALL_ALERTS_JSON+x}" ]; then
  cp "$COGNEVA_ALERT_MIRROR_ALL_ALERTS_JSON" "$work/all-alerts.json" 2>/dev/null || all_ok=0
elif [ -n "${COGNEVA_ALERT_MIRROR_ALERTS_JSON+x}" ]; then
  # 离线复跑：主查询是注入的，这一路没注入就是没读到，不能悄悄去问真集群。
  all_ok=0
else
  q='ALERTS%7Balertstate%3D%22firing%22%7D'
  url="/api/v1/query?query=$q"
  if [ -n "$PROM" ]; then
    curl -sf "$PROM$url" -o "$work/all-alerts.json" 2>/dev/null || all_ok=0
  else
    kube get --raw "$prom_proxy$url" >"$work/all-alerts.json" 2>/dev/null || all_ok=0
  fi
  [ -s "$work/all-alerts.json" ] || all_ok=0
fi

# ── 4c. 写者自己的视图：`/api/v1/alerts` ──────────────────────────────────
# 上面几路问的都是 PromQL 的 `ALERTS` 序列，而镜像写行时读的是 `/api/v1/alerts`。两个视图
# 来自同一台 Prometheus，却不是同一份数据：前者是规则求值写下的样本（5 分钟陈旧窗），
# 后者是规则管理器当前持有的活动告警。写者按后者关行，读数按前者判缺口——两者不一致时，
# 关掉的行在这一格读起来就是「已恢复」，而列在 `ALERTS` 里的那条继续响。
#
# 这一路读不回来**不**让整份读数退 3，与 4b 同一处置：另外几格照样是有效读数。代价是
# `views_measured=0` 自成一态——读不到不等于两个视图一致。
views_ok=1
if [ -n "${COGNEVA_ALERT_MIRROR_API_ALERTS_JSON+x}" ]; then
  cp "$COGNEVA_ALERT_MIRROR_API_ALERTS_JSON" "$work/api-alerts.json" 2>/dev/null || views_ok=0
elif [ -n "${COGNEVA_ALERT_MIRROR_ALERTS_JSON+x}" ]; then
  # 离线复跑：主查询是注入的，这一路没注入就是没读到，不能悄悄去问真集群。
  views_ok=0
else
  url="/api/v1/alerts"
  if [ -n "$PROM" ]; then
    curl -sf "$PROM$url" -o "$work/api-alerts.json" 2>/dev/null || views_ok=0
  else
    kube get --raw "$prom_proxy$url" >"$work/api-alerts.json" 2>/dev/null || views_ok=0
  fi
  [ -s "$work/api-alerts.json" ] || views_ok=0
fi

# ── 5. 表：开着的镜像行，以及它们的活动时钟 ────────────────────────────────
if [ -n "${COGNEVA_ALERT_MIRROR_ROWS+x}" ]; then
  printf '%s\n' "$COGNEVA_ALERT_MIRROR_ROWS" >"$work/rows.txt"
else
  kube -n "$NS" exec postgres-0 -- psql -U cog_user -d cogneva -A -F'|' -t -c \
    "select rule, coalesce(extract(epoch from (now() - last_seen_at))::bigint, -1)
       from alerts
      where state = 'firing' and source = 'prometheus_alerts'
      order by rule;" >"$work/rows.txt" 2>"$work/err" ||
    unreadable "cannot read the alerts table: $(grep -v '^Defaulted container' "$work/err" | head -1)"
fi
if [ -n "${COGNEVA_ALERT_MIRROR_ROWS_TOTAL+x}" ]; then
  rows_total="$COGNEVA_ALERT_MIRROR_ROWS_TOTAL"
else
  rows_total="$(kube -n "$NS" exec postgres-0 -- psql -U cog_user -d cogneva -A -t -c \
    "select count(*) from alerts where source = 'prometheus_alerts';" \
    2>"$work/err" | tr -d ' \n')"
  [ -n "$rows_total" ] || unreadable "cannot count the mirrored rows: $(grep -v '^Defaulted container' "$work/err" | head -1)"
fi
case "$rows_total" in ''|*[!0-9]*) unreadable "the mirrored-row count is not a number: $rows_total" ;; esac

# ── 判词 ─────────────────────────────────────────────────────────────────
# 一次读完四路、只判一次：判词分两次算，两次的结论就可能不是同一份字节上的结论。
python3 -I - "$work/alerts.json" "$work/rows.txt" "$work/config.json" "$work/rules.json" \
  "$work/declared.txt" "$rows_total" "$stale_seconds" "${1:-}" \
  "$work/all-alerts.json" "$all_ok" "$work/api-alerts.json" "$views_ok" <<'PY'
import json, sys

alerts_path, rows_path, config_path, rules_path, declared_path = sys.argv[1:6]
rows_total, stale_seconds = (int(x) for x in sys.argv[6:8])
mode = sys.argv[8]
all_alerts_path, all_ok = sys.argv[9], sys.argv[10] == "1"
api_alerts_path, views_ok = sys.argv[11], sys.argv[12] == "1"

def unread(what):
    print("alert-mirror reading: " + what, file=sys.stderr)
    sys.exit(3)

try:
    config = json.load(open(config_path))
    mirror_cfg = config["observability"]["infra_watch"].get("mirror_alerts")
except (OSError, ValueError, KeyError, TypeError):
    unread("the live config has no observability.infra_watch")

try:
    results = json.load(open(alerts_path))["data"]["result"]
except (OSError, ValueError, KeyError, TypeError) as e:
    unread("the Prometheus response is not a query result (%s)" % type(e).__name__)

try:
    declared_names = {line.strip() for line in open(declared_path) if line.strip()}
except OSError as e:
    unread("the tree-side rule listing is not readable (%s)" % type(e).__name__)
declared = len(declared_names)

# 集群里的规则对象里，带标记的告警是谁。数的是**对象**，不是「Prometheus 装没装」：
# 装没装由 firing 面回答，这里只看清单上了集群没有。名字也要留下——两个数并排印出来
# 只能看见「少了」，看不见「少了哪一条」。
applied_names = set()
try:
    for item in json.load(open(rules_path)).get("items", []):
        for group in (item.get("spec") or {}).get("groups", []):
            for rule in group.get("rules", []):
                if "alert" in rule and (rule.get("labels") or {}).get("cogneva_io_managed") == "true":
                    applied_names.add(rule["alert"])
except (OSError, ValueError, KeyError, TypeError) as e:
    unread("the PrometheusRule listing is not readable (%s)" % type(e).__name__)
applied = len(applied_names)

firing = {}          # rule -> 序列条数
for row in results:
    name = (row.get("metric") or {}).get("alertname")
    if name:
        firing[name] = firing.get(name, 0) + 1

open_rows, unparsable = {}, 0
for line in open(rows_path):
    line = line.strip()
    if not line:
        continue
    try:
        rule, age = line.rsplit("|", 1)
        age = int(age)
    except ValueError:
        unparsable += 1
        continue
    open_rows.setdefault(rule, []).append(age)
if unparsable:
    unread("%d unparsable row(s) from the alerts table" % unparsable)

# 名字已经在**本进程自己的规则表**里的，镜像不抄：那条由进程内求值记账，两个写者会给同一件
# 事开两行。读数要跟着这条约定走，否则给一条带标记的进程内规则打上标记，就得到一格永远红的
# 「抄漏了」——而写者按设计永远不会补上它。不抄的不算透明：单独印成 `own_rules_firing`。
own = {r.get("name") for r in (config["observability"]["infra_watch"].get("rules") or [])
       if isinstance(r, dict) and r.get("name")}
own_firing = sorted(set(firing) & own)
missing = sorted(set(firing) - own - set(open_rows))

# 未镜像：在响、但连镜像选择器都没看见的规则。减掉的四批各有归属，不是丢弃：
#   - 带标记且在响的，归前四格判（缺口头一号），不在这里重数；
#   - 本进程自己的规则表里的，由进程内求值记账，镜像按设计不抄；
#   - `mirror_alerts.exclude` 点名的：写者跳过它们，读的人必须减**同一份名单**，否则一条
#     按设计不抄的规则会被读成永远红的缺口。名单从活配置读，不在读数里抄第二份——两份
#     名单总有一份先漂。键缺席时才用缺省（两个哨兵），显式的空表是「一个都不排除」；
#     镜像整个没配时也用缺省：哨兵不是事件这件事与配没配镜像无关。
#   - 已经有开着行的：选择器以后放宽了（上游规则进账本），这一格就自己变绿，不需要有人
#     记得回来改判据。
# 被排除却在响的单独数出来：只剔不印，读的人会把「哨兵在响」误当成「没东西在响」。
if mirror_cfg is not None and "exclude" in mirror_cfg:
    excluded = set(mirror_cfg["exclude"])
else:
    excluded = {"Watchdog", "InfoInhibitor"}
all_firing = {}
if all_ok:
    try:
        all_results = json.load(open(all_alerts_path))["data"]["result"]
        for row in all_results:
            name = (row.get("metric") or {}).get("alertname")
            if name:
                all_firing[name] = all_firing.get(name, 0) + 1
    except (OSError, ValueError, KeyError, TypeError):
        all_ok = False
# 选择器之外的那一批：是不是缺口，由配置说了算。
#
# `include_unmarked` 关着时（默认），不带标记的规则从设计上就不进账本，把它们算成缺口等于
# 让这条判词对着写下来的决定永远亮着；开着时，账本该是全集，这一批每一条都是缺口。
# 两种情形都要点名，区别只在判不判红——不印出来的话，「按设计不进账本」与「没有任何告警」
# 在读数上同形。
gap = sorted(set(all_firing) - set(firing) - own - excluded - set(open_rows)) if all_ok else []
include_unmarked = bool((mirror_cfg or {}).get("include_unmarked"))
if include_unmarked:
    unmirrored, unselected = gap, []
else:
    unmirrored, unselected = [], gap
excluded_firing = sorted(set(all_firing) & excluded) if all_ok else []

# 写者那一面：`/api/v1/alerts` 里正 firing、且过得了镜像选择器的规则名。选择器从活配置读
# 同一个 `label`/`value`，两把尺子才对得上；配置缺这两个键时用写者的缺省，不是另立一份。
api_firing = set()
views_measured = 0
if views_ok and mirror_cfg is not None:
    sel_label = mirror_cfg.get("label") or "cogneva_io_managed"
    sel_value = mirror_cfg.get("value") or "true"
    try:
        for a in json.load(open(api_alerts_path))["data"]["alerts"]:
            if a.get("state") != "firing":
                continue
            labels = a.get("labels") or {}
            name = labels.get("alertname")
            if name and labels.get(sel_label) == sel_value:
                api_firing.add(name)
        views_measured = 1
    except (OSError, ValueError, KeyError, TypeError):
        views_measured = 0
views_disagree = []
if views_measured:
    left = set(firing) - own - set(excluded)
    right = api_firing - own - set(excluded)
    views_disagree = [(r, "promql") for r in sorted(left - right)]
    views_disagree += [(r, "alerts_api") for r in sorted(right - left)]
# 负的 age 是 `last_seen_at IS NULL`（这一行从没被看见过），按最老算：它恰恰是最该被点名的
# 那一档，而不是最年轻。
stale = sorted({r for r, ages in open_rows.items()
                if all(a < 0 or a > stale_seconds for a in ages)})
all_ages = [a for ages in open_rows.values() for a in ages]
oldest = max(all_ages) if all_ages else 0

configured = 1 if mirror_cfg else 0
# 树上声明了、集群里没有的那几条：清单还没 apply 到那几条上。按**名字**比而不是按条数比：
# 条数只要不等就红会误报「集群里还留着一条树已经删掉的」（那是收敛面的事，不是没落地）；
# 而条数相等、名字换了时，条数比法恰好判绿——两个数一样，东西不是那一个。
# 反方向（集群里多出来的）不在这里点名：它在 `declared_rules` 与 `applied_rules` 两个数
# 的差上看得见，而修法在收敛循环，与本读数的四种红都不同。
not_applied = sorted(declared_names - applied_names)
unapplied = 1 if not_applied else 0
# 声明了、跑着的配置里却没有：这是「落地≠生效」，与「抄漏了」的修法完全不同——一个是重新
# 部署/重启让配置生效，一个是查这一拍为什么没写进去。
unconfigured = 1 if declared > 0 and not configured else 0

values = [
    ("measured", 1,
     "Whether this beat could read the rule library, the live config, Prometheus and the alerts table."),
    ("configured", configured,
     "Whether the running config carries observability.infra_watch.mirror_alerts."),
    ("declared_rules", declared,
     "Marked rules in the tree's rule library: how many alerts are declared for the mirror."),
    ("applied_rules", applied,
     "Marked alerts in the PrometheusRule objects the cluster actually carries."),
    ("prometheus_firing", sum(firing.values()),
     "Marked alert series Prometheus reports as firing right now."),
    ("prometheus_rules", len(firing),
     "Distinct marked rule names among those firing series."),
    ("own_rules_firing", len(own_firing),
     "Marked rules firing whose name belongs to this process's own rule table: the mirror skips those by design, so they are read apart from the gap."),
    ("rows_open", sum(len(v) for v in open_rows.values()),
     "Open rows in the alerts table that the mirror wrote."),
    ("rows_total", rows_total,
     "Every row the mirror has ever written, resolved ones included."),
    ("oldest_open_age_seconds", oldest,
     "How long ago the mirror last saw the oldest open row; negative means it never did."),
    ("unapplied", unapplied,
     "Marked rules the tree declares that the cluster's PrometheusRule objects do not carry."),
    ("unconfigured", unconfigured,
     "Marked rules exist but the running config has no mirror: the declaration never reached the process."),
    ("missing", len(missing),
     "Rules firing in Prometheus with no open row in the table."),
    ("stale_rows", sum(len(open_rows[r]) for r in stale),
     "Open rows the mirror has not looked at for longer than the stale window."),
    ("unmirrored_measured", 1 if all_ok else 0,
     "Whether this beat could read the unfiltered firing set. Zero means the ledger's completeness is unknown, not that it is complete."),
    ("unmirrored_firing", len(unmirrored),
     "Rules firing in Prometheus that the mirror's selector never sees while include_unmarked asks it to carry everything: the ledger is missing them."),
    ("unmirrored_unselected_firing", len(unselected),
     "Rules firing that the mirror's selector never sees because include_unmarked is off: declared out of the ledger, counted so the population stays visible."),
    ("views_measured", views_measured,
     "Whether this beat could read the very view the writer reads (/api/v1/alerts) with a mirror configured. Zero means the two rulers were never compared, not that they agree."),
    ("views", len(views_disagree),
     "Marked rules the writer's view and this reading's view disagree about. While this is non-zero, `missing` reading zero is not evidence that no row is absent: the writer closes rows on one view and this reading looks for gaps on the other."),
    ("unmirrored_ignored_firing", len(excluded_firing),
     "Rules firing that mirror_alerts.exclude names: skipped by the writer, so not a gap -- counted so the exclusion stays visible."),
]
if mode == "--prometheus":
    for name, value, help_text in values:
        print("# HELP cogneva_alert_mirror_%s %s" % (name, help_text))
        print("# TYPE cogneva_alert_mirror_%s gauge" % name)
        print("cogneva_alert_mirror_%s %s" % (name, value))
    # 目录型序列只在真有那一条时才印（没有缺口就没有这一族），与「值是 0」不同形。
    def esc(text):
        return text.replace("\\", "\\\\").replace('"', '\\"')
    if missing:
        print("# HELP cogneva_alert_mirror_missing_rule A marked rule firing in Prometheus that no open row names.")
        print("# TYPE cogneva_alert_mirror_missing_rule gauge")
        for rule in missing:
            print('cogneva_alert_mirror_missing_rule{rule="%s"} 1' % esc(rule))
    if stale:
        print("# HELP cogneva_alert_mirror_stale_rule An open row the mirror has stopped looking at.")
        print("# TYPE cogneva_alert_mirror_stale_rule gauge")
        for rule in stale:
            print('cogneva_alert_mirror_stale_rule{rule="%s"} 1' % esc(rule))
    if not_applied:
        print("# HELP cogneva_alert_mirror_unapplied_rule A marked rule the tree declares that the cluster does not carry.")
        print("# TYPE cogneva_alert_mirror_unapplied_rule gauge")
        for rule in not_applied:
            print('cogneva_alert_mirror_unapplied_rule{rule="%s"} 1' % esc(rule))
    if unmirrored:
        print("# HELP cogneva_alert_mirror_unmirrored_rule A rule firing in Prometheus that the mirror's selector never sees.")
        print("# TYPE cogneva_alert_mirror_unmirrored_rule gauge")
        for rule in unmirrored:
            print('cogneva_alert_mirror_unmirrored_rule{rule="%s"} 1' % esc(rule))
    if unselected:
        print("# HELP cogneva_alert_mirror_unmirrored_unselected_rule A rule firing that the configuration leaves outside the ledger.")
        print("# TYPE cogneva_alert_mirror_unmirrored_unselected_rule gauge")
        for rule in unselected:
            print('cogneva_alert_mirror_unmirrored_unselected_rule{rule="%s"} 1' % esc(rule))
    if views_disagree:
        print("# HELP cogneva_alert_mirror_views_disagree_rule A marked rule the writer's view and the reader's view disagree about.")
        print("# TYPE cogneva_alert_mirror_views_disagree_rule gauge")
        for rule, only in views_disagree:
            print('cogneva_alert_mirror_views_disagree_rule{rule="%s",only="%s"} 1' % (esc(rule), only))
else:
    print(" ".join("%s=%s" % (name, value) for name, value, _ in values))
    if missing:
        print("missing_rules=" + ",".join(missing))
    if stale:
        print("stale_rules=" + ",".join(stale))
    if not_applied:
        print("unapplied_rules=" + ",".join(not_applied))
    if unmirrored:
        print("unmirrored_rules=" + ",".join(unmirrored))
    if unselected:
        print("unmirrored_unselected_rules=" + ",".join(unselected))
    if excluded_firing:
        print("unmirrored_ignored_rules=" + ",".join(excluded_firing))
    if views_disagree:
        print("views_disagree_rules=" + ",".join("%s@%s" % (r, o) for r, o in views_disagree))

if missing or stale or unconfigured or unapplied or unmirrored or views_disagree or not all_ok:
    sys.exit(1)
PY
rc=$?
case "$rc" in
  0) exit 0 ;;
  1) exit 1 ;;
  *) unreadable "the verdict step exited $rc" ;;
esac
