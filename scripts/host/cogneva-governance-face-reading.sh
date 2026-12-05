#!/usr/bin/env bash
# 面上漂移判词的主机读面：从活 Prometheus 读 `cogneva_governance_face_state`。
#
# 为什么读指标而不是连库：宿主上没有 `COGNEVA_DATABASE_URL`（user 单元不继承交互
# shell 的环境，单元里也没有 Environment= 指向一个真的能连上的来源），而
# `cogneva governance drift` 要的就是库连接。判词本身已经在集群里按拍算过并发布成
# scrape-only 指标；读它只需要一条 API server 代理，不需要任何凭证搬运——与
# `cogneva-alert-rule-witness-reading.sh` 同一处口径。
#
# 判据（四条，缺一条就会把「没量到」读成绿）：
#   1. **一条序列都没有 ⇒ unread**。没在测量不是零漂移。
#   2. **同名面有两个发布者 ⇒ 按面去重，取最新那次评估**：`cogneva` 与
#      `cogneva-evolution` 跑同一个二进制、读同一张图，各发一份，各在自己的
#      scrape 时刻现算，所以两条序列的时刻就是两次评估的时刻、天然分得出先后。
#      判词取最新一刻；早的那次只印在 `lag_s` 与 `why` 里当背景，不当成反对票。
#      **同一秒评估出两个判词 ⇒ publisher_conflict（红）**——同一刻没有先后，
#      只能是一个活着、一个算错。
#   3. **样本年龄 > 上限（默认 300 秒）⇒ 该面 unread**。循环停了以后盘上留下的
#      最后一行与刚写的一行长得一样；判活要看样本自己的时刻，不看文件名。
#   4. **判词不在闭集 ⇒ unrecognized_state（红）**：读面与写面已经各说一套，
#      这比「读到红」更需要有人看见。
#
# 原因（`cause`）单独一列，只说明是哪一种，不改变颜色：`owner_idle` 一个词压着三件事
# （没人认领 / 心跳过期 / 这个名字不是单元），三件的修法不同。原因跟着判词取自同一次
# 评估：早的那次的原因只是一张旧照片，把它并列进来等于让上一拍给自己作证。只有同一秒
# 两次评估**判词相同而原因不同**时才印 `disagree:…` 并列——那一刻没有先后，挑哪条都是
# 替另一次下结论。
#
# 红档闭集与写面一致：drifted_binding / no_owner / vacancy_expired /
# unsigned_handover。黄档：owner_idle / witness_is_owner / deputy_overlap。
#
# 写面的判词是**瞬时**的，有一条病它看不见：`owner_idle` 里「面主这个名字根本不是
# 单元」（cause=unknown_unit）那一支不会自己好——没有心跳生产者，等多久都不会有；
# 而刚重启、还没注册的会话与它长得一模一样。两者只差一件事：多久了。所以读面额外
# 取一次区间查询，同一面在这个状态里**连续满 6 小时**（阈值可调）就升级成派生判词
# `owner_idle_stuck`（红），why 里点名**库投影**里这一面的 unit（`owner_unit=`，与判词
# 同源；名册文件的值另印 `roster_owner=`，只在两者不等时出现）。这是读面的派生判词，
# 不进写面闭集，也不进 `red_rules`。缺窗口起点、中间断档、最后一点过期，任一条都
# 只印时长不判红：不知道多久不能读成已经很久。
#
# 输出：先三行 `run_by=` / `run_at=` / `previous_run=`（这一拍是谁跑的、上一次是几点），
# 然后每面一行 `face=… state=… cause=… age_s=… scrape_pods=… lag_s=… first_reading=…
# first_reading_fail=… owner_unit=… stuck_s=…`，按面名排序（`stuck_s` 是「已在
# owner_idle+unknown_unit 里持续几秒」，没有主体的面印 `-`，有主体但样点取不回来印
# `unread`）。`first_reading` 是该面在 `faces.tsv` 里欠的那条读数
# **这一刻的值**（`<名字>=<值>`，没有这一列写 `-`）：判词只判归属与
# 派工，不读它，所以它必须与判词并排印出来，否则「面绿而它欠的读数在失败」无人在场可见。
# 没有值时读不到有两种，形状**必须分开**：`quiet`（名字接上了，只是这一刻没有值——生产
# 者按设计不肯编一个数，比如混合滚动时「现网差几笔」宁可不印）与 `absent`（最近
# `COGNEVA_FACE_READING_QUIET_WINDOW` 里一条样点都没有，这个名字生产侧根本没有）。
# 合成一种，一次诚实的沉默就会被记成一面掉线。
# `first_reading_fail` 读判据表里这一面的判据 expr（判据表是任务图里的声明，
# 读者拿到的是 `governance project` 写出的平台投影；仓里没有副本，投影读不到时这一格
# 印 `unread` 并点名，不印成「没写判据」）：
# 返回非空写 `hold`、返回空写 `clear`、没取回来写 `unread`、没写判据写 `-`——
# 「还没人写」「没量到」「量到了没失败」三种形状必须不同；
# `first_reading_fail_at` 只说**是谁**在 hold：判 hold 时印判据结果行带的身份标签
# （去掉 instance/pod 这类抓取坐标），说不出来就印 `-`；判没判 hold 看同一行的
# `first_reading_fail`，这一格不重复答。
# `first_reading_hold_s` 只说**多久了**。它与 `first_reading_fail` **答的是两个问题**——
# 有没有坏、坏了多久——并且**不要求两者同时刻成立**：probe 可以早于判据成立，缺席类判据
# 自带 35 分钟窗，而「一个读数没了三十五分钟」不是第三十五分钟才开始没的。所以不要拿两个
# 数相减，那不是在算误差，是在算两句话的起始点之差。
# 同一张表可再给一格 `probe`（同一失败事的瞬时形状）与一格 `hours`（回看多久），读面按
# probe 的尾随连续段印 `Ns` 或 `>=Ns`——
# 段首压在窗口左边缘时它是下界，窗口之前是什么样读者不知道。判据不成立印 `-`；判据
# 成立但问不出来印 `unread`，旁边的 `first_reading_hold_why` 点名是哪一种：`no_probe`
# （这一行还没写 probe，要人补）／`no_samples`（probe 在窗口里没样点，量错了东西，要人
# 改）／`stale`（最后一点过期，这一条 probe 已经给不出样点）／`unreadable`（区间查询取不回来）。
# **`stale` 不许读成「生产者停了」**：probe 是判据的瞬时形状，天然带过滤（`x > 0`、`x == 0`、
# `absent(x)`），判据转晴时它本来就不发样点。生产者发没发是另一个问题，由同一行的
# `age_s`／`scrape_pods` 回答——两列并排就是为了不被互相顶替。2026-10-20 有人（就是写这一格
# 的人）把它读成「生产者停了 7~24 分钟」，而裸序列一小时 88 点、15 秒一拍、无断。
# 四种修法不同，所以不合并成一格 unread。这一格不改判词也不改退出码：时长本身不是故障。
# 每一行还带 `first_reading_hold_window_s=<秒>`：**这一面实际用的窗**（没有发区间查询时印
# `-`）。窗是判据表第 4 列逐面写的，`>=Ns` 里的「至少」覆盖多长完全取决于它，所以它必须
# 跟在时长旁边，不能只印在合计行上——2026-10-28 实测三面被同一个空池子 hold，窗不同时
# 并排印成 24 小时 / 40 分钟 / 40 分钟，一场故障读成三个年纪。
# 然后一行合计；再一行 `first_reading_resolved=<n>/<面数>`——那列读数名里接上了的占几面
# （这一刻有值，或最近这一个窗口里有过样点；表读不到写 `-`，与「量过、一条都没接上」的
# `0/N` 不同形）；
# 再一行 `first_reading_fail_hold=<写在判据的面里此刻判 hold 的面数>`（分子分母都印：
# `0/0` 是「还没人写判据」，`0/17` 是「都写了、此刻都不失败」）；再一行
# `first_reading_hold_timed=<问出时长的面数>/<判 hold 的面数>` 与
# `first_reading_hold_window_s=`（**默认**窗，逐面可覆盖，实际用的那个在每行的同名字段里）；
# 再一行 `red_streak=`；最后一行 `face_reading_verdict=ok|red|unread`。
# 退出码：0 读得到且无红；1 有红（读数）；2 连续 `COGNEVA_FACE_RED_BEATS` 拍（默认 3）
# 同一个红、且是定时器跑的那一拍（单元落 failed，`systemctl --user --failed` 是消费面）；
# 3 读不到、有过期的面、或读数自己崩了（崩不给 1：单元把 1 当读数收下，崩溃会被读成成功）。
# 「有红」包括**面欠的读数判 hold**（`face-reading-criteria.tsv` 的判据返回非空）：
# 面判词仍只答归属、不因此改档，但这份读数读到了「这一面此刻买不回东西」就不许退 0，
# 否则它唯一的消费面（退出码）永远是绿的，行上的 hold 谁也读不到。判据取不回来算 3。
#
# 用法：
#   cogneva-governance-face-reading.sh [--max-age <秒>] [--json]
# 环境：
#   COGNEVA_GOVERNANCE_PROM_URL   给了就走这个基址（手工排查、离线夹具）
#   COGNEVA_KUBECTL              默认 kubectl；宿主上需要免密 sudo 时自动加
#   COGNEVA_KUBECTL_SUDO         0/1 显式钉住（离线测试用）
#   COGNEVA_FACE_OWNER_IDLE_RED_HOURS         默认档（默认 6 小时）
set -uo pipefail

MAX_AGE=300  # tunable: fixed — Prometheus 的 5 分钟 staleness 约定（过期序列不再被当作在读）
JSON=0
while [ $# -gt 0 ]; do
  case "$1" in
    --max-age) MAX_AGE="${2:?--max-age needs a value}"; shift 2 ;;
    --json) JSON=1; shift ;;
    -h|--help) sed -n '2,40p' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "face_reading_verdict=unread (未知参数：$1)" >&2; exit 3 ;;
  esac
done

PROM="${COGNEVA_GOVERNANCE_PROM_URL:-}"
prom_ns="${COGNEVA_PROM_NAMESPACE:-monitoring}"
prom_svc="${COGNEVA_PROM_SERVICE:-cog-observability-prometheus}"
prom_svc_port="${COGNEVA_PROM_SERVICE_PORT:-9090}"
prom_proxy="/api/v1/namespaces/$prom_ns/services/$prom_svc:$prom_svc_port/proxy"
prom_where="${PROM:-k8s:$prom_ns/$prom_svc:$prom_svc_port}"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"

kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$PROM" ] && [ -z "$kubectl_sudo" ]; then
  if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# 这一拍是谁跑的、上一拍是什么时候。手跑一次与定时器在跑，输出逐字相同；没有这两行，
# 「上次看是几点」在盘上没有答案——而这份读数判的正是「有没有人在看」，一份停在一小时前
# 的绿与一份刚读出来的绿长得一模一样。
STATE_FILE="${COGNEVA_FACE_STATE:-${XDG_CACHE_HOME:-$HOME/.cache}/cogneva/governance-face-reading.last}"
now=$(date -u +%Y-%m-%dT%H:%M:%SZ)
prev=""
prev_red_streak=0
if [ -f "$STATE_FILE" ]; then
  prev=$(head -1 "$STATE_FILE" 2>/dev/null || true)
  # 第二行起上一拍留下的连续红拍数。读不出来按 0 算：状态文件是缓存，不是账本，
  # 它坏了不能让这一拍判不出话。取**最后**一条：写的人可能先留一条上一拍的、再追加
  # 这一拍的，先出现的那条是起点而不是结论。
  st=$(sed -n 's/^red_streak=\([0-9][0-9]*\)$/\1/p' "$STATE_FILE" 2>/dev/null | tail -1)
  [ -n "$st" ] && prev_red_streak=$st
fi
# 名字取自单元自己的 `Environment=COGNEVA_RUN_BY=%n`：systemd 不把 `SYSTEMD_UNIT`
# 放进服务进程的环境里，只认它的话，定时器跑的那拍也会印 `hand`。
run_by="${COGNEVA_RUN_BY:-${SYSTEMD_UNIT:-hand}}"
# `--json` 的第一行必须是 JSON：这几行是给人读的抬头，混在 stdout 前面会让 `jq` /
# `json.loads` 在第一个字节就失败，而失败点离真正的原因（抬头两行）很远。改走 stderr——
# 人手跑时两者都落在终端，形状不变；被程序消费时 stdout 只剩一份 JSON。
if [ "$JSON" = 1 ]; then
  json_hdr() { printf '%s\n' "$@" >&2; }
else
  json_hdr() { printf '%s\n' "$@"; }
fi
json_hdr "run_by=$run_by"
json_hdr "run_at=$now"
if [ -n "$prev" ] && prev_epoch=$(date -u -d "$prev" +%s 2>/dev/null); then
  json_hdr "previous_run=$prev"
  json_hdr "minutes_since_previous=$(( ( $(date -u +%s) - prev_epoch ) / 60 ))"
else
  json_hdr "previous_run=<never>"
fi
# 重写这个文件时把上一拍的连红计数**带上**：连红计数住在同一个文件里，而人手跑一次
# 也会走到这一行。只写时刻等于把定时器攒出来的计数清零——2026-10-20 实测，09:23 那拍
# 攒到 `red_streak=1`，中间有人手跑了一次，09:53 的定时器那拍又从头数 1，于是「连红三拍
# 落 failed」在有人看的时候永远到不了线。看这份读数不该改变它读的东西。
mkdir -p "$(dirname "$STATE_FILE")" 2>/dev/null && {
  printf '%s\n' "$now" >"$STATE_FILE" 2>/dev/null
  [ -n "${st:-}" ] && printf 'red_streak=%s\n' "$st" >>"$STATE_FILE" 2>/dev/null
} || true

# 要的是 `timestamp(...)` 而不是裸指标：instant 查询回来的 `[时刻, 值]` 里那个时刻是
# **这次查询**的时刻，不是样点被 scrape 的时刻——所有序列会是同一个数、年龄恒为 0，
# 过期规则永远不亮。`timestamp()` 才把样点自己的时刻取出来。判词本身在标签里，
# 值是恒 1 的旗标，所以不需要再取一遍值。
query='/api/v1/query?query=timestamp(cogneva_governance_face_state)'
prom_fetch() { # <查询串（含 /api/v1/query?query=）> <落点>
  if [ -n "$PROM" ]; then
    curl -sf "$PROM$1" -o "$2" 2>"$work/err"
  elif [ "$kubectl_sudo" = 1 ]; then
    # 落点是自己临时目录里的文件，重定向不需要 root；警告针对的是「sudo 不管重定向」这个一般形状。
    # shellcheck disable=SC2024
    sudo -n "$kubectl_bin" get --raw "$prom_proxy$1" >"$2" 2>"$work/err"
  else
    "$kubectl_bin" get --raw "$prom_proxy$1" >"$2" 2>"$work/err"
  fi
}

# 取回来的结果里有几条序列：0 才是「这一族一条都没有」，-1 是「这份字节解析不了」。
# 两件事不能合并——把解析失败读成空集，就是让一次坏响应冒充「没在测量」。
prom_rows() { # <json>
  python3 -I -c '
import json, sys
try:
    r = json.load(open(sys.argv[1], encoding="utf-8"))["data"]["result"]
    print(len(r) if isinstance(r, list) else -1)
except Exception:
    print(-1)' "$1" 2>/dev/null || echo -1
}

# `count(...)` 的答案：一条序列都没有时 Prometheus 回的是**空向量**，不是 0，所以
# 空向量读作 0。取不回来 / 解析不了仍然是 -1，不是 0 条。
prom_count() { # <json>
  python3 -I -c '
import json, sys
try:
    r = json.load(open(sys.argv[1], encoding="utf-8"))["data"]["result"]
    if not isinstance(r, list):
        raise ValueError("result is not a list")
    print(int(float(r[0]["value"][1])) if r else 0)
except Exception:
    print(-1)' "$1" 2>/dev/null || echo -1
}

prom_fetch "$query" "$work/out.json"
fetch_rc=$?
if [ "$fetch_rc" -ne 0 ] || [ ! -s "$work/out.json" ]; then
  json_hdr "prom_url=$prom_where"
  json_hdr "face_reading_verdict=unread (取不回来：读法=$prom_where；$(head -1 "$work/err" 2>/dev/null))"
  exit 3
fi

# 空结果与「这一族没有生产者」是两件相反的事，而旧读法把它们印成同一句话。2026-10-26
# 实测：05:46:33Z 与 05:46:46Z 连着两拍取回空集，各印一次「一条面序列都没有：没在测量」，
# 29 秒后同一条命令印出 18 个面——那两拍什么都没坏，只是取数抖了一下。
#
# 「没在测量」是一条关于平台的结论，读这份读数的人正是拿它决定要不要去叫醒面主；让一次
# 网络抖动冒充这条结论，比读不出来更坏。处置分两步：空集先重取一次（抖一下就能自愈，
# 别丢这一拍的读数）；仍空就问一次这一族此刻有几条序列——数得出就说明生产者都在，是取数
# 的问题，不是没人。问不出来则照实说判不了，不猜。
empty_retry_sleep="${COGNEVA_FACE_EMPTY_RETRY_SLEEP:-2}"
series_now=-1
if [ "$(prom_rows "$work/out.json")" = "0" ]; then
  [ "$empty_retry_sleep" -gt 0 ] 2>/dev/null && sleep "$empty_retry_sleep"
  prom_fetch "$query" "$work/out.json"
  fetch_rc=$?
  if [ "$fetch_rc" -ne 0 ] || [ ! -s "$work/out.json" ]; then
    json_hdr "prom_url=$prom_where"
    json_hdr "face_reading_verdict=unread (取不回来：读法=$prom_where；$(head -1 "$work/err" 2>/dev/null))"
    exit 3
  fi
  if [ "$(prom_rows "$work/out.json")" = "0" ]; then
    prom_fetch '/api/v1/query?query=count(cogneva_governance_face_state)' "$work/count.json"
    if [ $? -eq 0 ] && [ -s "$work/count.json" ]; then
      series_now="$(prom_count "$work/count.json")"
    fi
  fi
fi

# 写面每拍给的是**瞬时**判词，而「面主不是心跳登记里的单元」这条病里真正要问的不是
# 「现在是不是」，是**这样多久了**：一个刚重启、还没注册的会话与一个从来没有心跳
# 生产者的面主，前者会自己好、后者不会，而瞬时判词长得一模一样。持续时间不在任何
# 一拍里，只在样点历史里，所以单独取一次区间查询。
#
# 默认 6 小时：更短会把重启中的会话读成停机；更长会让一个缺心跳生产者的面主跨过
# 一整个工作段还在报黄。阈值与窗口可调（`COGNEVA_FACE_OWNER_IDLE_RED_HOURS`），
# 窗口比阈值多留 10 分钟，好让「恰好满窗」的样点落在区间内。
owner_idle_red_hours="${COGNEVA_FACE_OWNER_IDLE_RED_HOURS:-6}"
stuck_json="$work/stuck.json"
stuck_rc=1
stuck_q='timestamp(cogneva_governance_face_state{state="owner_idle",cause="unknown_unit"})'
stuck_enc="$(python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$stuck_q")"
stuck_end=$(date +%s)
stuck_start=$(( stuck_end - owner_idle_red_hours * 3600 - 600 ))
stuck_path="/api/v1/query_range?query=$stuck_enc&start=$stuck_start&end=$stuck_end&step=60"
if [ -n "$PROM" ]; then
  curl -sf "$PROM$stuck_path" -o "$stuck_json" 2>"$work/err2"
elif [ "$kubectl_sudo" = 1 ]; then
  # shellcheck disable=SC2024
  sudo -n "$kubectl_bin" get --raw "$prom_proxy$stuck_path" >"$stuck_json" 2>"$work/err2"
else
  "$kubectl_bin" get --raw "$prom_proxy$stuck_path" >"$stuck_json" 2>"$work/err2"
fi
stuck_rc=$?
[ -s "$stuck_json" ] || stuck_rc=1

# 面欠的那条读数（面表第 10 列 `first_reading`）单独取一次值，
# 只为了**印出来**，不改任何判词。判词判的是归属与派工，它不读这一列；于是「面绿而
# 它欠的读数在失败」在读数面完全不可见——2026-10-19 实测：token 面 `on_target`，
# 同一刻 `llm_pool_available` 三条序列全是 0、18 小时零成功，全表 `red=0`。
#
# 这里不替指标判「多少算失败」：每个读数的失败态是它自己的语义（0 对可用性是坏，
# 对积压是好），读面不知道就不猜。印出来的是一格事实，读的人拿它跟判词对照着看。
# 这一列（`first_reading`）只在图的投影里：投影还撑不起 13 列（部署没追上）时这一格读不出，
# 整条读数退 3——不拿一份手写的表顶替，那等于把副本读成平台此刻记着的值。
# shellcheck source=../faces-table.sh
source "$(dirname "${BASH_SOURCE[0]}")/../faces-table.sh"
faces_table_resolve
faces_tsv="$FACE_TABLE_PATH"
# 面主这一格读**被评估的那条记录**，也就是库投影，而不是别的文件。名册值另起
# `roster_owner=`，只在两份账不等时出现——把副本值印在 `owner_unit=` 上会让人去叫醒一个
# 正在船上的人，而真正被问到的是库里的另一个名字。
#
# 2026-11-14 起仓里没有独立的名册文件：声明就是图，投影是它唯一的机器写副本，再比一份
# 手写副本就是拿投影比投影。只有调用者显式注入 `COGNEVA_FACES_ROSTER_TSV` 时才有第二份账。
roster_tsv="${COGNEVA_FACES_ROSTER_TSV:-}"
governance_state="${COGNEVA_GOVERNANCE_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/cogneva/governance}"
graph_faces_tsv="${COGNEVA_FACE_PROJECTION_TSV:-$governance_state/faces.tsv}"
# 判据表也是图的机器写副本：仓里没有这张表，读者从 `governance project` 写出的
# `face-reading-criteria.tsv` 里读。读不到时**不拿旧表顶替**——那一格印 `unread`、点名，
# 判词落 unread、退出码 3：`-` 是「还没人写判据」（欠账），而这里是机器没交出来，
# 两种的修法相反，合成一件就会把机器的缺席记成人的欠账，还会让这一拍自报 ok。
criteria_tsv="${COGNEVA_FACE_CRITERIA_TSV:-}"
criteria_readable=1
if [ -z "$criteria_tsv" ]; then
    # shellcheck source=../governance-declarations.sh
    source "$(dirname "${BASH_SOURCE[0]}")/../governance-declarations.sh"
    declarations_table_resolve face-reading-criteria
    criteria_tsv="$DECLARATION_TABLE_PATH"
    if [ "$DECLARATION_TABLE_SOURCE" = projection_unusable ]; then
        criteria_readable=0
        printf 'check 面判据投影读不到（%s）——first_reading_fail 这一格没判，不是判过\n' \
            "$criteria_tsv" >&2
    fi
fi
readings_tsv="$work/readings.tsv"
: >"$readings_tsv"
# 名字接上了、只是这一刻没有值的那几条（每行一个名字）。
readings_quiet="$work/readings-quiet.txt"
: >"$readings_quiet"
# 缺席的名字 → 最后一条样点是几秒（`none` = 这三十天里一条都没有）。它替掉了一张人写的
# 「这一面为什么读不到」旁表：那张表 2026-10-20 写下的六行到 10-31 全部过期（六面的读数
# 早就能取到值），没有人记得回来改，而样点历史不会过期。
readings_absent="$work/readings-absent.tsv"
: >"$readings_absent"

# 同一个 query 打到哪里取回来，三种传输只写一次：名字与判据都走它。
query_prom() { # $1 = 已编码的 query 值；$2 = 输出文件
  rm -f "$2"
  if [ -n "$PROM" ]; then
    curl -sf "$PROM/api/v1/query?query=$1" -o "$2" 2>/dev/null || true
  elif [ "$kubectl_sudo" = 1 ]; then
    # shellcheck disable=SC2024
    sudo -n "$kubectl_bin" get --raw "$prom_proxy/api/v1/query?query=$1" >"$2" 2>/dev/null || true
  else
    "$kubectl_bin" get --raw "$prom_proxy/api/v1/query?query=$1" >"$2" 2>/dev/null || true
  fi
}

# 一拍里同时打几条：这一面的查询彼此独立（各自一条 expr、各自一个响应文件），串行发
# 等于把整拍的耗时按「条数×每条延迟」记账——2026-10-30 实测十八个读数＋十八个判据
# 串行要 20.7 秒，而聚合器给每个生产者 30 秒，宿主机一忙就撞上限（同一天
# `face_four_rings` 在读数面上反复被记成「没跑成」）。上限不是越大越好：这些查询
# 打的是同一个 API server 代理，压太满只会互相拖慢。
PAR_QUERIES="${COGNEVA_FACE_QUERY_PAR:-8}"
case "$PAR_QUERIES" in ''|*[!0-9]*|0) PAR_QUERIES=8 ;; esac
# 「这一刻没有值」与「这个名字根本没有」隔多长看：窗口里有过样点就算接上了（`quiet`）。
# 30 分钟是实测挑的：滚动落地时现网差几笔那条按设计不印，一次滚动的空档最长见过四分钟
# （2026-10-31 三次实测 1~4 分钟），三十倍于它就够把它与掉线分开。窗口变长等于推迟发现
# 掉线；变短等于把滚动读成掉线，而掉线会让这一面红十分钟——量错的代价比晚发现高。
QUIET_WINDOW="${COGNEVA_FACE_READING_QUIET_WINDOW:-30m}"
# 缺席时问「最后一条样点是几点」看多长：三十天。这一格要分辨的是「从来没有过」与
# 「有过、停了」，而一条被删掉的生产者留下的样点最久留几个月——窗口短了会把「停了
# 很久」读成「从来没有」。
LAST_WINDOW="${COGNEVA_FACE_READING_LAST_SAMPLE_WINDOW:-720h}"
throttle_queries() {
  while [ "$(jobs -rp | wc -l)" -ge "$PAR_QUERIES" ]; do
    wait -n 2>/dev/null || break
  done
}
# result 非空：两条路（读数与判据）共用同一个判法，所以定义在第一次用它之前。
result_nonempty() { # $1 = Prometheus 响应文件；result 非空退 0
  python3 -I -c '
import json, sys
try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception:
    sys.exit(1)
res = (d.get("data") or {}).get("result")
sys.exit(0 if isinstance(res, list) and res else 1)' "$1" 2>/dev/null
}

# 上游自报的复位时刻（`llm_pool_evidenced_recovery_unix`）：只给「读不到」的注解用，
# 不参与判词。没有它，`upstream-closed` 只能说出「关着」，说不出「等到什么时候」。
# 取不到就留空——那时注解只写 upstream-closed，不编一个时刻。
pool_recovery=""
query_prom 'llm_pool_evidenced_recovery_unix' "$work/pool_recovery.json"
pool_recovery="$(python3 -I -c '
import json, sys
try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
    v = float(d["data"]["result"][0]["value"][1])
except Exception:
    sys.exit(0)
print(int(v))' "$work/pool_recovery.json" 2>/dev/null || true)"

# 池子此刻关没关：`llm_pool_available` 各条序列的**最大值**是不是 0。以前这句是人写进
# 旁表的后缀（`+upstream-closed`），表一旧它就撒谎；现在读的是池子自己的序列。取不到就
# 不说——「没量到池子」不能印成「池子关了」，也不能印成「没关」。
pool_closed=0
query_prom 'llm_pool_available' "$work/pool_available.json"
pool_available="$(python3 -I -c '
import json, sys
try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
    print(max(float(x["value"][1]) for x in d["data"]["result"]))
except Exception:
    sys.exit(0)' "$work/pool_available.json" 2>/dev/null || true)"
case "$pool_available" in
  0|0.0) pool_closed=1 ;;
esac

# 一条读数名要试的两种查法，每行一条已编码的 query。
#
# `faces.tsv` 第 10 列写的是**读数的说法**，不是指标名：多数读数是挂在
# `cogneva_backup_run_readings` 这类指标上的一个 `readout` 标签。只拿裸名字去查，
# 返回空集，取不到的面一律印 `absent`——「没量到」与「查法不对」同形，而这两件事的
# 处置完全相反。2026-10-20 现网实测：17 面里 1 面（`llm_pool_available`）本身就是
# 指标名，2 面（`drill_latest_age_seconds`、`credential_surface_live`）标签查法能取到，
# 其余 14 面两种查法都没有序列。修好查法之后，`absent` 才真的等于「没量到」。
#
# `*_observed_timestamp_seconds` 必须排掉：它记的是样点被采的时刻（一个十几亿的秒数），
# 不是读数本身。混进来会让值变成两段无关数字的拼接，也会让一条**只有时间戳、没有值**的
# 读数看起来「量到了」。
reading_queries() { # $1 = 读数名
  printf '%s\n' "$1"
  python3 -I -c 'import sys, urllib.parse
print(urllib.parse.quote("{readout=\"%s\",__name__!~\".*_observed_timestamp_seconds\"}" % sys.argv[1], safe=""))' "$1"
}

# 「最近这一段有过样点吗」的两种查法，与 `reading_queries` 一一对应。只给两趟瞬时查法
# 都没取到序列的名字发，所以平时一条都不发：这一格问的是**名字接上没有**，答案不该随
# 某一秒有没有值翻面。
presence_queries() { # $1 = 读数名
  python3 -I -c 'import sys, urllib.parse
name, win = sys.argv[1], sys.argv[2]
print(urllib.parse.quote("count_over_time(%s[%s])" % (name, win), safe=""))
print(urllib.parse.quote("count_over_time({readout=\"%s\",__name__!~\".*_observed_timestamp_seconds\"}[%s])" % (name, win), safe=""))' "$1" "$QUIET_WINDOW"
}

# 最后一条样点是几点：`timestamp(last_over_time(...))`。同样两种查法。
last_sample_queries() { # $1 = 读数名
  python3 -I -c 'import sys, urllib.parse
name, win = sys.argv[1], sys.argv[2]
print(urllib.parse.quote("timestamp(last_over_time(%s[%s]))" % (name, win), safe=""))
print(urllib.parse.quote("timestamp(last_over_time({readout=\"%s\",__name__!~\".*_observed_timestamp_seconds\"}[%s]))" % (name, win), safe=""))' "$1" "$LAST_WINDOW"
}

# 「最后一条样点是几点」那一格取出来：多个发布者取最晚的那条；取不到就印空。
sample_unix() { # $1 = Prometheus 响应文件
  python3 -I -c '
import json, sys
try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
    print(int(max(float(x["value"][1]) for x in d["data"]["result"] if x.get("value"))))
except Exception:
    pass' "$1" 2>/dev/null
}

if [ -r "$faces_tsv" ]; then
  # 名册先落到盘上：两趟必须按同一份、同一个顺序走，第二趟的号才对得上第一趟的文件。
  reading_names="$work/reading-names.txt"
  awk -F'\t' '!/^#/ && $10 != "" && $10 != "-" { print $10 }' "$faces_tsv" | sort -u >"$reading_names"
  # 第一波：每条的**第一种**查法一起发。串行发的写法把整拍按「条数×每条延迟」记账。
  rn=0
  while IFS= read -r reading_name; do
    [ -n "$reading_name" ] || continue
    rn=$((rn + 1))
    reading_q="$(reading_queries "$reading_name" | sed -n 1p)"
    [ -n "$reading_q" ] || continue
    query_prom "$reading_q" "$work/reading-$rn-1.json" &
    throttle_queries
  done <"$reading_names"
  wait
  # 第二波：只给第一波**没取到序列**的那些发第二种查法。多数读数第一种查法就命中，
  # 给命中的也发一遍是白花一倍的查询——并发省的是等待，不是请求数。
  rn=0
  while IFS= read -r reading_name; do
    [ -n "$reading_name" ] || continue
    rn=$((rn + 1))
    reading_first="$work/reading-$rn-1.json"
    if [ -s "$reading_first" ] && result_nonempty "$reading_first"; then continue; fi
    reading_q="$(reading_queries "$reading_name" | sed -n 2p)"
    [ -n "$reading_q" ] || continue
    query_prom "$reading_q" "$work/reading-$rn-2.json" &
    throttle_queries
  done <"$reading_names"
  wait
  # 第二趟：按名册顺序取第一条真有序列的结果。「取不到」的判据因此是「两种查法都
  # 没有序列」，而不是「第一个查法没有序列」——后者会把查法不对读成没量到。
  rn=0
  while IFS= read -r reading_name; do
    [ -n "$reading_name" ] || continue
    rn=$((rn + 1))
    for f in "$work/reading-$rn-1.json" "$work/reading-$rn-2.json"; do
      [ -s "$f" ] || continue
      result_nonempty "$f" || continue
      printf '%s\t%s\n' "$reading_name" "$(tr -d '\n' <"$f")" >>"$readings_tsv"
      break
    done
  done <"$reading_names"
  # 第三趟：只给两种瞬时查法都没取到序列的名字问「最近这一段有过样点吗」。
  rn=0
  while IFS= read -r reading_name; do
    [ -n "$reading_name" ] || continue
    rn=$((rn + 1))
    have=0
    for f in "$work/reading-$rn-1.json" "$work/reading-$rn-2.json"; do
      if [ -s "$f" ] && result_nonempty "$f"; then have=1; fi
    done
    [ "$have" -eq 1 ] && continue
    pn=0
    while IFS= read -r presence_q; do
      [ -n "$presence_q" ] || continue
      pn=$((pn + 1))
      query_prom "$presence_q" "$work/presence-$rn-$pn.json" &
      throttle_queries
    done < <(presence_queries "$reading_name")
    # 同一个名字再问「历史上有过吗、最后一次是什么时候」：这一格回答的是**哪一种缺席**
    # ——从来没有过（这个名字生产侧不存在）还是有过、停了（生产者静了）。以前这一格靠
    # 人写一张旁表（每面一行原因），表一放就旧，且没人记得回来改；样点历史自己记得。
    pn=0
    while IFS= read -r last_q; do
      [ -n "$last_q" ] || continue
      pn=$((pn + 1))
      query_prom "$last_q" "$work/lastsample-$rn-$pn.json" &
      throttle_queries
    done < <(last_sample_queries "$reading_name")
  done <"$reading_names"
  wait
  # 第四趟：presence 任一查法有样点 ⇒ 接上了、只是这一刻没有值（quiet）；两种都空 ⇒ 缺席，
  # 缺席的再按最后一条样点分开写：`none` = 这三十天里一条都没有，`<秒>` = 最后一条是那时候。
  rn=0
  while IFS= read -r reading_name; do
    [ -n "$reading_name" ] || continue
    rn=$((rn + 1))
    have=0
    for f in "$work/reading-$rn-1.json" "$work/reading-$rn-2.json"; do
      if [ -s "$f" ] && result_nonempty "$f"; then have=1; fi
    done
    [ "$have" -eq 1 ] && continue
    quiet=0
    for f in "$work/presence-$rn-1.json" "$work/presence-$rn-2.json"; do
      [ -s "$f" ] || continue
      result_nonempty "$f" || continue
      printf '%s\n' "$reading_name" >>"$readings_quiet"
      quiet=1
      break
    done
    [ "$quiet" -eq 1 ] && continue
    # 三态，不能合成两态：空向量是**量到了「没有」**，有序列却取不出时刻是**没量到**。
    # 把后者写进 `none`，注解就会说「这个窗口里一条样点都没有」——一句没测过的话。
    last_state=none
    for f in "$work/lastsample-$rn-1.json" "$work/lastsample-$rn-2.json"; do
      [ -s "$f" ] || continue
      result_nonempty "$f" || continue
      last="$(sample_unix "$f")"
      if [ -n "$last" ]; then
        last_state="$last"
      else
        last_state=unread
      fi
      break
    done
    printf '%s\t%s\n' "$reading_name" "$last_state" >>"$readings_absent"
  done <"$reading_names"
fi

# 面欠的读数**怎么算失败**（判据表，任务图里的一种声明）。它不并进面表：面表是节点集合，
# 判据只是读面自己用的一列答案，混进面表会让一条判据的格式错误拖垮每一份面表的读法。
# 表里一格是**一条 expr，成立（返回非空）即该读数在失败**；没有这一行的面＝没写判据。
criteria_out="$work/criteria.tsv"
: >"$criteria_out"
# 判据成立**多久了**：判据只答「此刻在失败」，而「刚失败五分钟」与「失败一整天」的
# 处置相反（前者等它自愈，后者要人动手），时长不在任何一拍里，只在样点历史里。所以
# 每行可以再给一格 `probe`（同一判据的**瞬时**形状）与一格 `hours`（回看多久，默认
# 半小时），读面按 probe 的尾随连续段算时长。
#
# probe 只在**判据此刻成立**时才去取：不成立的面不需要时长，也就不付这次区间查询。
# 这钱要省——每拍十几条判据，多数面是绿的，给绿的面问「这样多久了」是白花。
hold_out="$work/hold.tsv"     # face \t probe \t 回看小时 \t 区间 JSON \t 退出码
: >"$hold_out"
hold_pending="$work/hold-pending.tsv"
: >"$hold_pending"
hold_window_h="${COGNEVA_FACE_HOLD_HOURS:-0.5}"
hold_n=0
if [ -r "$criteria_tsv" ]; then
  # 与读数那一段同一个做法：先把行落到盘上，两趟按同一份、同一个顺序走。
  criteria_rows="$work/criteria-rows.tsv"
  awk -F'\t' '!/^#/ && NF >= 2 && $2 != "" && $2 != "-" { print $1 "\t" $2 "\t" $3 "\t" $4 }' "$criteria_tsv" | sort -u >"$criteria_rows"
  # 第一趟：判据各自一条 expr，彼此独立，一起发。
  cn=0
  while IFS=$'\t' read -r face expr probe hours; do
    [ -n "$expr" ] || continue
    cn=$((cn + 1))
    # expr 里有 `==`、`[]`、`"`，不编码就进不了 query string；名字是纯标识符，不用转。
    enc="$(python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$expr")"
    query_prom "$enc" "$work/criterion-$cn.json" &
    throttle_queries
  done <"$criteria_rows"
  wait
  # 第二趟：按顺序读结果、判成立、只在**成立的**那几行上付一次区间查询（时长）。
  cn=0
  while IFS=$'\t' read -r face expr probe hours; do
    [ -n "$expr" ] || continue
    cn=$((cn + 1))
    criterion_json="$work/criterion-$cn.json"
    if [ -s "$criterion_json" ]; then
      printf '%s\t%s\n' "$expr" "$(tr -d '\n' <"$criterion_json")" >>"$criteria_out"
    fi
    [ -n "$probe" ] && [ "$probe" != "-" ] || continue
    result_nonempty "$criterion_json" || continue
    # `hours` 写坏不猜：没写取默认，写了不是正数也取默认。宽一点好过让一个手误把
    # 这一面的时长变成永远 unread——那会让「没量到」看着像「这一面没写 probe」。
    case "$hours" in
      ''|*[!0-9.]*|.*|*.) hours_use="$hold_window_h" ;;
      *) hours_use="$hours" ;;
    esac
    hold_n=$((hold_n + 1))
    hold_json="$work/hold-$hold_n.json"
    hold_enc="$(python3 -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$probe")"
    hold_end=$(date +%s)
    # 窗口比阈值多留 10 分钟：判据自己带 30 分钟窗时，段首会落在阈值之前一点点，
    # 窗口正好卡在阈值上会把「本来就是满窗」读成「刚满窗」。
    hold_start=$(awk -v h="$hours_use" -v e="$hold_end" 'BEGIN{printf "%d", e - h*3600 - 600}')
    hold_path="/api/v1/query_range?query=$hold_enc&start=$hold_start&end=$hold_end&step=60"
    # 区间查询是这一面最贵的一笔（二十四小时的窗口、六十秒一步）。只对**成立了的**
    # 判据付它，且这一笔也要并发发：它们彼此独立，串行发的写法把整拍的耗时按「几个
    # 红面」线性堆上去，而面一红往往是一批一起红。
    (
      if [ -n "$PROM" ]; then
        curl -sf "$PROM$hold_path" -o "$hold_json" 2>/dev/null
      elif [ "$kubectl_sudo" = 1 ]; then
        # shellcheck disable=SC2024
        sudo -n "$kubectl_bin" get --raw "$prom_proxy$hold_path" >"$hold_json" 2>/dev/null
      else
        "$kubectl_bin" get --raw "$prom_proxy$hold_path" >"$hold_json" 2>/dev/null
      fi
      hrc=$?
      [ -s "$hold_json" ] || hrc=1
      printf '%s\n' "$hrc" >"$work/hold-$hold_n.rc"
    ) &
    printf '%s\t%s\t%s\t%s\t%s\n' "$face" "$probe" "$hours_use" "$hold_json" "$hold_n" >>"$hold_pending"
    throttle_queries
  done <"$criteria_rows"
  wait
  # 第三趟：按顺序把区间查询的结果落进旁表。顺序仍由名册决定，与并发无关——下游按
  # face 取行，乱序会在「同一个面两条判据」时让时长落到错的那一行上。
  while IFS=$'\t' read -r face probe hours_use hold_json hold_n; do
    [ -n "$hold_json" ] || continue
    hold_rc="$(tr -d '[:space:]' <"$work/hold-$hold_n.rc" 2>/dev/null || echo 1)"
    [ -s "$hold_json" ] || hold_rc=1
    printf '%s\t%s\t%s\t%s\t%s\n' "$face" "$probe" "$hours_use" "$hold_json" "$hold_rc" >>"$hold_out"
  done <"$hold_pending"
fi

COGNEVA_FACE_STATE_FILE="$STATE_FILE" \
COGNEVA_FACE_PREV_RED_STREAK="$prev_red_streak" \
COGNEVA_FACE_RUN_BY="$run_by" \
COGNEVA_FACE_RED_BEATS="${COGNEVA_FACE_RED_BEATS:-3}" \
python3 -I - "$work/out.json" "$MAX_AGE" "$JSON" "$prom_where" "$faces_tsv" "$readings_tsv" "$criteria_out" "$criteria_tsv" "$stuck_json" "$stuck_rc" "$owner_idle_red_hours" "$pool_closed" "$pool_recovery" "$hold_out" "$hold_window_h" "$graph_faces_tsv" "$series_now" "$roster_tsv" "$readings_quiet" "$readings_absent" "$LAST_WINDOW" "$criteria_readable" <<'PY'
import json, sys, time, os


def _crashed_as_unread(exc_type, exc, tb):
    # 读数自己崩了不是「读到红」：红是 1 且被单元当读数收下，崩了必须走 3。
    # 不这么兜的话，python 的异常退出码 1 与红的 1 同形，单元把它读成一次成功的读数。
    print(f"face_reading_verdict=unread (读数自己崩了：{exc_type.__name__}: {exc})")
    sys.exit(3)


sys.excepthook = _crashed_as_unread

path, max_age, as_json, where = sys.argv[1], int(sys.argv[2]), sys.argv[3] == "1", sys.argv[4]
faces_tsv, readings_tsv = sys.argv[5], sys.argv[6]
criteria_results_tsv, criteria_table = sys.argv[7], sys.argv[8]
stuck_path, stuck_rc, idle_hours = sys.argv[9], int(sys.argv[10]), float(sys.argv[11])
pool_closed = (sys.argv[12] if len(sys.argv) > 12 else "") == "1"
pool_recovery_unix = sys.argv[13] if len(sys.argv) > 13 else ""
hold_paths_tsv = sys.argv[14] if len(sys.argv) > 14 else ""
try:
    hold_window_h = float(sys.argv[15]) if len(sys.argv) > 15 else 0.5
except ValueError:
    hold_window_h = 0.5
graph_faces_tsv = sys.argv[16] if len(sys.argv) > 16 else ""
quiet_tsv = sys.argv[19] if len(sys.argv) > 19 else ""
absent_tsv = sys.argv[20] if len(sys.argv) > 20 else ""
# 「最后一次样点」往回查多远。印在 `no-sample-in=` 里：说的是这个窗口里没有，不是「从来没有」。
absent_window = sys.argv[21] if len(sys.argv) > 21 else ""
# 判据表这一拍读不读得到。读不到时每一面印 `unread` 而不是 `-`：后者是「还没人写判据」，
# 一个欠账；前者是「机器没交出来」，两种的修法相反。
criteria_readable = (sys.argv[22] if len(sys.argv) > 22 else "1") == "1"
# 面序列这一拍取回空集时，同一刻这一族还有几条序列（宿主脚本先问过一次）。
# -1 = 问不出来 / 根本没有生产者；>0 = 生产者都在，空的是这一拍的取数。
try:
    series_now = int(sys.argv[17]) if len(sys.argv) > 17 else -1
except ValueError:
    series_now = -1

# 每个面欠的那条读数：`faces.tsv` 第 10 列。读不到这张表就是这一格没有，不是「读数正常」。
face_first_reading = {}
faces_tsv_readable = False
try:
    with open(faces_tsv, encoding="utf-8") as fh:
        faces_tsv_readable = True
        for line in fh:
            if line.startswith("#") or not line.strip():
                continue
            cols = line.rstrip("\n").split("\t")
            if len(cols) >= 10 and cols[9] not in ("", "-"):
                face_first_reading[cols[0]] = cols[9]
except OSError:
    pass

# 名册里写的面主：第 3 列。这是**目标值**，不是被评估的那条记录；它只用来与库投影对照，
# 印成 `roster_owner=`，出现就说明两份账在这一行上不一致。它的来源与上面那张表**可能是
# 两个文件**（解析器选了投影时，名册仍读声明文件），所以单独开一次；读不到就是没有这一格，
# 不是「两份账一致」。
roster_owner = {}
roster_tsv = sys.argv[18] if len(sys.argv) > 18 else faces_tsv
try:
    with open(roster_tsv, encoding="utf-8") as fh:
        for line in fh:
            if line.startswith("#") or not line.strip():
                continue
            cols = line.rstrip("\n").split("\t")
            if len(cols) >= 3 and cols[2] not in ("", "-"):
                roster_owner[cols[0]] = cols[2]
except OSError:
    pass

# 面主这一格的真源：库投影的 `owner` 列（由 `cogneva governance project` 60 秒一拍写出）。
# 判词、`cause` 与这一格必须来自同一条记录，否则一行里两个名字，读的人不知道该叫醒谁。
# 读不到投影就是这一格没有（印 `owner_unit=-`），不是「没有面主」。
graph_owner = {}
# 投影里有这一面的行，哪怕 owner 是空的。与 graph_owner 分开：owner 那格为空是
# 「这一面没有人答」，这一面根本不在投影里是「这一面没被读到」——汇总按人答不答
# 分类时，两者必须不同，否则投影缺一行就会被读成「面主缺位」。
graph_faces_present = set()
graph_readable = False
try:
    with open(graph_faces_tsv, encoding="utf-8") as fh:
        graph_readable = True
        for line in fh:
            if line.startswith("#") or not line.strip():
                continue
            cols = line.rstrip("\n").split("\t")
            if cols[0] == "face":
                continue
            graph_faces_present.add(cols[0])
            if len(cols) >= 3 and cols[2] not in ("", "-"):
                graph_owner[cols[0]] = cols[2]
except OSError:
    pass

# 读数名 → 该名字下所有序列的值（同一指标可能有多个发布者，值可能不完全一致，全印）。
reading_values = {}
try:
    with open(readings_tsv, encoding="utf-8") as fh:
        for line in fh:
            name, _, body = line.partition("\t")
            try:
                doc = json.loads(body)
            except ValueError:
                continue
            vals = []
            for r in doc.get("data", {}).get("result", []):
                v = r.get("value", [0, ""])
                try:
                    vals.append(float(v[1]))
                except (TypeError, ValueError, IndexError):
                    continue
            if vals:
                reading_values[name] = sorted(set(vals))
except OSError:
    pass

# 名字接上了、只是这一刻没有值的那几条。与 `absent` 分开：那边是这个名字生产侧根本没有，
# 这边是生产者在按设计沉默（混合滚动时「现网差几笔」宁可不印，任取一版算出来的差是编的）。
reading_quiet = set()
try:
    with open(quiet_tsv, encoding="utf-8") as fh:
        for line in fh:
            if line.strip():
                reading_quiet.add(line.rstrip("\n"))
except OSError:
    pass

# 缺席的读数名 → 最后一条样点是几秒（`None` = 这三十天里一条都没有）。这一格答的是
# **哪一种缺席**：从来没有过（这个名字生产侧不存在，面表写错了）还是有过、停了
# （生产者静了）。以前它靠一张人写的旁表答，表不会自己更新；样点历史会。
reading_last_seen = {}
try:
    with open(absent_tsv, encoding="utf-8") as fh:
        for line in fh:
            name, _, when = line.rstrip("\n").partition("\t")
            if not name:
                continue
            # `<秒>` = 最后一条样点的时刻；`none` = 窗口里一条都没有；`unread` = 取不回来。
            reading_last_seen[name] = int(when) if when.isdigit() else when
except OSError:
    pass


def first_reading_cell(face):
    """`first_reading=<名字>=<值>`，这一刻没有值时写 `quiet` 或 `absent`，缺表写 `-`。

    形状固定三段，读的人按 `=` 切两刀就能拿到名字和值；读不到与读到 0 必须不同形，
    否则「没量到」会被读成「量到了个 0」——这一整份读数的每一条判据都在防这件事。
    `quiet` 与 `absent` 也是同一件事的两面：前者名字接上了、只是这一刻没有值，后者
    连样点都没有。合成一种，一次诚实的沉默（滚动中的「差几笔」）会被记成一面掉线。
    """
    name = face_first_reading.get(face)
    if not name:
        return "first_reading=-"
    vals = reading_values.get(name)
    if not vals:
        if name in reading_quiet:
            return f"first_reading={name}=quiet"
        return f"first_reading={name}=absent"
    shown = ",".join(f"{v:g}" for v in vals)
    return f"first_reading={name}={shown}"


def fmt_age(seconds):
    """秒 → `3d4h` / `5h12m` / `40m` / `50s`：只留两级，够读就够，不堆精度。"""
    # not-a-bound: 负数秒归零是印之前的清洗，不结束任何活；删掉只会把负时长原样印出来
    seconds = max(0, int(seconds))
    if seconds >= 86400:
        return f"{seconds // 86400}d{(seconds % 86400) // 3600}h"
    if seconds >= 3600:
        return f"{seconds // 3600}h{(seconds % 3600) // 60}m"
    if seconds >= 60:
        return f"{seconds // 60}m"
    return f"{seconds}s"


def first_reading_why(face):
    """`absent` 的成因，从样点历史量出来，不是查旁表。

    `last-sample=<有多久没见到样点>`：名字在、历史上有过样点，生产者静了——这条同时就是
    「这种沉默挂了多久」，读者不用另一格去算。
    `no-sample-in=<窗口>`：这个窗口里一个样点都没有，名字从来没接上过（或断得比窗口还久）。
    两种都说清是被量的那一面，不猜「谁该发」——那个判断写进面表由人负责，写在这里的
    只能是序列自己说的话。
    """
    name = face_first_reading.get(face)
    # `quiet` 不是「读不到」：名字接上了、只是这一刻没有值，按设计沉默不需要解释缺口。
    if not name or reading_values.get(name) or name in reading_quiet:
        return ""
    # 没问过（这一拍没走到那一趟查询）与没量到，都不许写成「这个窗口里一条样点都没有」。
    if name not in reading_last_seen:
        return "unread"
    seen = reading_last_seen[name]
    if seen == "unread":
        note = "last-sample=unread"
    elif seen == "none" or seen is None:
        note = f"no-sample-in={absent_window}"
    else:
        note = f"last-sample={fmt_age(now - seen)}"
    # 池子关着时说清什么时候回来：这是与「这一面欠的读数」无关的横切事实，但它能解释
    # 一大片同时静下来的读数，且读者要知道什么时候回来看。时刻同样取自 Prometheus；
    # 取不到就只印 `pool=closed`，不编。
    if pool_closed:
        note += ",pool=closed"
        if pool_recovery_unix:
            try:
                iso = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(int(pool_recovery_unix)))
                note += f",recovery={iso}"
            except (TypeError, ValueError, OverflowError):
                pass
    return note


def first_reading_resolves(face):
    """这一面欠的读数名，接上了没有（这一刻有值，或者最近这一段里有过样点）。

    问的是**名字接上没有**，不是「这一秒有没有值」：按设计不肯编数的生产者（混合滚动
    时的「差几笔」）名字是接上的，把它计成没接上等于让一次诚实的沉默替一面掉线顶包。
    """
    name = face_first_reading.get(face)
    return bool(reading_values.get(name)) or name in reading_quiet


# 面 → 「这一面欠的读数怎么算失败」那条 expr。没有这一行的面就是**没写判据**，
# 与「写了判据、此刻不成立」不是一回事，两种都要能读出来。
face_fail_expr = {}
try:
    with open(criteria_table, encoding="utf-8") as fh:
        for line in fh:
            if line.startswith("#") or not line.strip():
                continue
            cols = line.rstrip("\n").split("\t")
            if len(cols) >= 2 and cols[1] not in ("", "-"):
                face_fail_expr[cols[0]] = cols[1]
except OSError:
    pass

# expr → 这一刻的结果。**没有键＝查询没取回来（unread），键对应的空列表＝取回来了、
# 结果为空（判据不成立）**：把这两件事并成一个值，就会让「没量到」冒充「没失败」。
criterion_results = {}
try:
    with open(criteria_results_tsv, encoding="utf-8") as fh:
        for line in fh:
            expr, _, body = line.partition("\t")
            try:
                doc = json.loads(body)
            except ValueError:
                continue
            if doc.get("status") != "success":
                continue
            criterion_results[expr] = doc.get("data", {}).get("result", [])
except OSError:
    pass


def first_reading_fail_cell(face):
    """`first_reading_fail=hold|clear|unread|-`。

    判据 expr 返回非空 ⇒ `hold`（这一面欠的读数此刻在失败）；返回空 ⇒ `clear`；
    查询没取回来 ⇒ `unread`；表里没给这一面写判据 ⇒ `-`。四种形状各不相同：
    `-` 是欠账（还没人写），`unread` 是没量到，`clear` 才是量到了、没失败。
    """
    expr = face_fail_expr.get(face)
    if not expr:
        return "first_reading_fail=-" if criteria_readable else "first_reading_fail=unread"
    if expr not in criterion_results:
        return "first_reading_fail=unread"
    return "first_reading_fail=hold" if criterion_results[expr] else "first_reading_fail=clear"

# 抓取坐标不是身份：instance / pod 每条序列都不同、随重启就变，印出来只说明
# 「从哪抓的」，不说明「是哪一环」。判 hold 要回答的是后者。
SCRAPE_LABELS = {"__name__", "container", "endpoint", "instance", "job",
                 "namespace", "pod", "service"}


def first_reading_fail_at_cell(face):
    """`first_reading_fail_at=<k=v,k=v;…>`：判 hold 时，是哪些行在成立。

    判据自己把「是谁」写在返回行的标签上（池子读数没有 upstream 标签，判据就把它乘到
    带 upstream 的家族上再返回），所以这里不另发查询，只把同一批行的身份标签印出来。
    非 hold 印 `-`；hold 但一行身份标签都没有也印 `-`——那时判据只答了「在失败」，
    没答「是谁」，喂一个空身份会被读成「没有哪一环」。
    """
    expr = face_fail_expr.get(face)
    rows = criterion_results.get(expr) if expr else None
    if not rows:
        return "first_reading_fail_at=-"
    who = []
    for row in rows:
        labels = row.get("metric") or {}
        named = ",".join(f"{k}={v}" for k, v in sorted(labels.items())
                         if k not in SCRAPE_LABELS)
        if named and named not in who:
            who.append(named)
    return "first_reading_fail_at=" + (";".join(who) if who else "-")


# 判据此刻成立**多久了**。判据只答「现在失败」，而「刚失败五分钟」与「失败一整天」
# 处置相反：前者等它自愈，后者要人动手。时长不在任何一拍里，只在样点历史里——所以
# 每行可以再给一格 `probe`（同一判据的瞬时形状），读面按它的尾随连续段算。
#
# 三条都不能省：最后一点要新鲜（否则读的是查询停摆前的旧照片）；中间断过就从断处
# 算起（翻过面又翻回来不是同一段）；段首压在窗口左边缘时只能说「至少这么久」——
# 窗口之前是什么样，读者不知道，印成一个精确数就是把「不知道」读成「刚发生」。
hold_rows = {}
try:
    with open(hold_paths_tsv, encoding="utf-8") as fh:
        for line in fh:
            parts = line.rstrip("\n").split("\t")
            if len(parts) >= 5:
                hold_rows[parts[0]] = parts[1:]
except (OSError, ValueError):
    pass


def hold_cell(face):
    """`(first_reading_hold_s, first_reading_hold_why, first_reading_hold_window_s)`。

    `first_reading_hold_s` 取 `Ns`、`>=Ns`、`unread`、`-`；判据不成立印 `-`（没有
    时长可问）。`why` 是闭集：`timed`／`at_least`／`no_probe`／`no_samples`／
    `stale`／`unreadable`／`-`。后四种一律让时长印 `unread`，**不印 `0`**——0 只有
    一个含义：刚发生。

    `no_probe` 与 `no_samples` 必须分开：前者是这一行还没写 probe（要人去写），后者
    是写了但它在窗口里一条样点都没有（probe 量的不是这次失败，要人去改 probe）。
    两种 unread 的修法不同，合成一格读者就分不出该补哪边。

    第三格是**这一面实际用的窗**（秒），没有发出区间查询时印 `-`。它必须逐面印：
    窗是判据表第 4 列逐面写的，`>=Ns` 里的「至少」覆盖多长完全取决于它。只在汇总行
    印一个默认值，读者就会拿半小时去解释一条用了一天窗的下界——2026-10-28 实测三面
    被同一个空池子 hold，窗不同时并排印成 24 小时 / 40 分钟 / 40 分钟。
    """
    if first_reading_fail_cell(face) != "first_reading_fail=hold":
        return "first_reading_hold_s=-", "-", "-"
    row = hold_rows.get(face)
    if row is None:
        return "first_reading_hold_s=unread", "no_probe", "-"
    hours, hold_json, hold_rc = row[1], row[2], row[3]
    try:
        window = str(int(float(hours) * 3600))
    except ValueError:
        window = "-"
    if hold_rc != "0":
        return "first_reading_hold_s=unread", "unreadable", window
    try:
        with open(hold_json, encoding="utf-8") as fh:
            hdoc = json.load(fh)
        if hdoc.get("status") != "success":
            return "first_reading_hold_s=unread", "unreadable", window
        stamps = sorted({float(v[0]) for r in hdoc.get("data", {}).get("result", [])
                         for v in r.get("values", []) if v})
    except (OSError, ValueError, TypeError):
        return "first_reading_hold_s=unread", "unreadable", window
    if not stamps:
        return "first_reading_hold_s=unread", "no_samples", window
    if now - stamps[-1] > max_age:
        return "first_reading_hold_s=unread", "stale", window
    start = stamps[-1]
    for i in range(len(stamps) - 1, 0, -1):
        if stamps[i] - stamps[i - 1] > GAP_TOL:
            break
        start = stamps[i - 1]
    held = int(max(0, now - start))
    try:
        window_start = now - float(hours) * 3600 - 600
    except ValueError:
        return "first_reading_hold_s=unread", "unreadable", window
    if start <= window_start + EDGE_TOL:
        return f"first_reading_hold_s=>={held}", "at_least", window
    return f"first_reading_hold_s={held}", "timed", window


RED = {"drifted_binding", "no_owner", "vacancy_expired", "unsigned_handover"}
YELLOW = {"owner_idle", "witness_is_owner", "deputy_overlap"}
GREEN = {"on_target"}

try:
    with open(path) as fh:
        doc = json.load(fh)
except Exception as exc:  # noqa: BLE001 - a body we cannot parse is a read we did not take
    print(f"face_reading_verdict=unread (取回来的不是 JSON：{exc})")
    sys.exit(3)

if doc.get("status") != "success":
    print(f"face_reading_verdict=unread (查询没有成功：{doc.get('status')})")
    sys.exit(3)

rows = doc.get("data", {}).get("result", [])
now = time.time()

# 「owner_idle + unknown_unit 这样一种状态已经持续多久」的样点。区间查询可能整体
# 取不回来（传输失败、Prometheus 拒了这个表达式）：那是**没量到**，不是「零」——
# 与主查询取不回来同一条规矩。取回来了但某面没有样点，按 0 记：这一刻主查询说
# 它是这种状态、历史里却一条都没有，最合理的读法是它刚变成这样。
window_s = idle_hours * 3600
EDGE_TOL = 900.0   # 窗口起点之后多久内出现第一条样点，才算「起点就有」
GAP_TOL = 300.0    # 相邻样点隔多久算断过（步长 60 秒 + scrape 抖动）
STUCK_STATE = "owner_idle_stuck"

stuck_span = {}
stuck_unread = stuck_rc != 0
if not stuck_unread:
    try:
        with open(stuck_path, encoding="utf-8") as fh:
            sdoc = json.load(fh)
        if sdoc.get("status") != "success":
            stuck_unread = True
        else:
            merged = {}
            for r in sdoc.get("data", {}).get("result", []):
                face = r.get("metric", {}).get("face") or "(未命名)"
                merged.setdefault(face, set()).update(
                    float(v[0]) for v in r.get("values", []) if v
                )
            for face, tss in merged.items():
                ts = sorted(tss)
                gaps = [b - a for a, b in zip(ts, ts[1:])]
                # 只量**最后这一段连续样点**的长度：从中途翻回过别状态又翻回来的面，
                # 「持续」已经断过一次，从窗口第一条样点算起会把两段拼成一段。
                # 2026-10-22 实测：变更管理面 07:38–07:42 黄了四分钟，之后转绿半个多
                # 小时又黄回来，`stuck_s` 印的却是 2289 秒 —— 读数声称的量（持续多久）
                # 与它算的量（窗口里第一条黄样点到现在）不是同一个。
                run_start = ts[-1]
                run_gap = 0.0
                for prev, cur in zip(reversed(ts[:-1]), reversed(ts)):
                    gap = cur - prev
                    if gap > GAP_TOL:
                        break
                    run_gap = max(run_gap, gap)
                    run_start = prev
                stuck_span[face] = {
                    "first": ts[0],
                    "run_start": run_start,
                    "last": ts[-1],
                    "max_gap": run_gap,
                    "held": max(0, int(now - run_start)),
                }
    except (OSError, ValueError, TypeError, IndexError):
        stuck_unread = True

# 判红要三条同时成立，缺哪条都只印时长、不判红：窗口起点就有样点（不是最近才这样）、
# 相邻样点没断过（中间翻过面又翻回来不算持续）、最后一点还新鲜（否则读的是循环停摆前
# 的最后一张照片）。「不知道多久」读成「已经很久」与「没量到」读成「零」是同一个错误。


def stuck_cell(face):
    """`(是否持续满窗, 已持续秒数)`；`None` 表示这一面没量到。

    区间查询整体取不回来 ⇒ `None`（不知道）。取回来了、这一面在窗口里一条样点都
    没有 ⇒ `(False, 0)`（量到了个空：它刚变成这样）。这两种形状不能合并。
    """
    if stuck_unread:
        return None
    span = stuck_span.get(face)
    if span is None:
        return False, 0
    proven = (
        span["run_start"] <= now - window_s + EDGE_TOL
        and span["max_gap"] <= GAP_TOL
        and now - span["last"] <= max_age
    )
    return proven and span["held"] >= window_s - EDGE_TOL, span["held"]

# 一面一判。同一面的两条序列是**两个抓取端点**在各自时刻取到的同一个问题：指标在
# 被 scrape 时从共享 store 现渲一遍（不是每个进程各算一遍），所以它们天然有先后：
# 新取到的那份覆盖旧的，判词取最新一刻，不取交集。
#
# **这里的条数不是发布者数**：`cogneva_governance_face_state` 不带发布者身份标签，
# 同一面出现两条只是因为两个 Pod 各暴露了一份（2026-10-20 实测 34 条 = 17 面 × 2 个
# Pod）。把 `len(samples)` 印成 `publishers=`，会被读成「两个独立写入者都这么说」——
# 那是佐证，而实际只是同一个共享状态的两次渲染。字段因此叫 `scrape_pods=`；要真数
# 发布者，得先让指标带上发布者身份。
#
# 先前的做法是「两条序列判词不同 ⇒ publisher_conflict（红）」，这会把一次真实的
# 翻面读成红：图在两次取样本之间变了，一个已经说 on_target、另一个还停在旧判词上。
# 那不是两个端点在吵架，是同一个状态的前后两拍。判断「谁对」不需要窗口，只需要
# 时刻——它们本来就带在样点上。
faces = {}
for r in rows:
    m = r.get("metric", {})
    face = m.get("face") or "(未命名)"
    state = m.get("state") or "(无判词)"
    # `[查询时刻, "样点时刻"]`：取第二个。取不出来的样点按 0 算，也就是「很旧」——
    # 宁可把读不到的样点报成 unread，不能把它当刚发出来的绿。
    try:
        ts = float(r.get("value", [0, "0"])[1])
    except (TypeError, ValueError, IndexError):
        ts = 0.0
    cause = m.get("cause") or ""
    if cause in ("", "-"):
        cause = ""
    faces.setdefault(face, []).append((ts, state, cause))

if not faces:
    print(f"prom_url={where}")
    # 空集有三种来路，判词必须分开：这一族真的一条序列都没有（没在测量）、这一拍取数
    # 空回来了而生产者都在（取数抖动）、以及问不出生产者有几条（这时不知道是哪一种，
    # 就照实说不知道）。把它们印成同一句，等于让一次抖动冒充一条平台结论。
    if series_now > 0:
        print(
            f"face_reading_verdict=unread (取回来是空集，而同一刻这一族有 {series_now} 条"
            "序列：这是这一拍取数空回了，不是没在测量；重取一次仍是空)"
        )
    elif series_now == 0:
        print("face_reading_verdict=unread (一条面序列都没有：没在测量，不是零漂移)")
    else:
        print(
            "face_reading_verdict=unread (取回来是空集，而这一族此刻有几条序列也问不出来："
            "是没在测量还是取数抖动，这一拍判不了)"
        )
    sys.exit(3)

out, counts = [], {
    "on_target": 0, "on_target_unstaffed": 0, "on_target_staffing_unread": 0,
    "yellow": 0, "red": 0, "unread": 0,
}
for face in sorted(faces):
    samples = faces[face]
    newest_ts = max(s[0] for s in samples)
    lag = int(max(0, newest_ts - min(s[0] for s in samples)))
    newest = [s for s in samples if s[0] == newest_ts]
    states = sorted({s[1] for s in newest})
    age = int(max(0, now - newest_ts))
    why = ""
    if len(states) > 1:
        # 同一次评估的两个答案不是在争先后——没有哪个更新，只有一个活着一个算错。
        state, why = "publisher_conflict", "同一秒评估出两个判词：" + ",".join(states)
    else:
        state = states[0]
        older = sorted({s[1] for s in samples if s[0] != newest_ts})
        if state not in RED | YELLOW | GREEN:
            state, why = "unrecognized_state", f"判词不在闭集：{state}"
        elif age > max_age:
            state, why = "unread", f"最新一次评估已 {age} 秒（> {max_age}），循环停了"
        elif older and older != [state]:
            why = f"更早的一份（另一个抓取端点）早 {lag} 秒给出 {','.join(older)}，已取新的那份"
    # 判词决定颜色，原因只说明是哪一种。原因取自**最新那一刻**的评估：早的那次说明
    # 的是图上当时的样子，印出来会被读成现在。同一刻两条序列给出不同原因时才并列，
    # 那不是两个面，是两条不同的修法。
    causes = sorted({s[2] for s in newest if s[2]})
    if len(causes) == 1:
        cause = causes[0]
    elif len(causes) > 1:
        cause = "disagree:" + ",".join(causes)
    else:
        cause = "-"
    # 持续多久的判词压在同一面之上：只有此刻确实是「面主不是登记里的单元」才问，
    # 且只在瞬时判词没被过期/闭集检查改写时才升级——判断据的样点必须是这一面这一拍
    # 自己的读数，借一个已过期的瞬时判词去说「持续了六小时」等于拿旧照片报现在。
    owner_unit = graph_owner.get(face, "-")
    roster_face_owner = roster_owner.get(face, "-")
    stuck_s = "-"
    if state == "owner_idle" and cause == "unknown_unit":
        sc = stuck_cell(face)
        if sc is None:
            stuck_s = "unread"
        else:
            proven, held = sc
            stuck_s = str(held)
            if proven:
                state = STUCK_STATE
                why = (
                    f"owner_idle(cause=unknown_unit) 已持续 {held / 3600:.1f} 小时"
                    f"（阈值 {idle_hours:g} 小时）：面主 unit {owner_unit} 不是心跳登记里的"
                    f"单元，没有任何心跳会把它叫醒，这不是这一面在忙"
                    + (
                        f"；名册写的是 {roster_face_owner}，与库里这条记录不一致"
                        if roster_face_owner not in ("-", owner_unit)
                        else ""
                    )
                )
    if state in RED or state in {"publisher_conflict", "unrecognized_state", STUCK_STATE}:
        counts["red"] += 1; bucket = "red"
        if state == STUCK_STATE:
            counts["stuck"] = counts.get("stuck", 0) + 1
    elif state in YELLOW:
        counts["yellow"] += 1; bucket = "yellow"
    elif state in GREEN:
        # on_target 有两个含义：面主在干这一面，或者**没有任何红规则判得动它**
        # ——后者最常见的样子是面主缺位（空 owner + 具名缺位），此时 o_idle 那条
        # 分支根本没进，什么都不检查就落到绿。汇总行把这两种算成一个数，只读汇总
        # 的人就会以为「有一面是好的」。按「这一刻有没有一个名字答得了这一面」再分
        # 一次：没有名字的绿不算绿，读不到面主那格的绿也不许算（说「不知道」，
        # 不是替它说好话）。
        if owner_unit not in ("-", ""):
            counts["on_target"] += 1; bucket = "on_target"
        elif graph_readable and face in graph_faces_present:
            counts["on_target_unstaffed"] += 1; bucket = "on_target_unstaffed"
        else:
            counts["on_target_staffing_unread"] += 1; bucket = "on_target_staffing_unread"
    else:
        counts["unread"] += 1; bucket = "unread"
    hold_s_cell, hold_why, hold_window_cell = hold_cell(face)
    out.append({
        "face": face, "state": state, "bucket": bucket, "age_s": age,
        "cause": cause, "scrape_pods": len(samples), "lag_s": lag, "why": why,
        "states": states, "causes": causes,
        "owner_unit": owner_unit, "stuck_s": stuck_s,
        # 只在两格不等时出现：出现即「名册与库在这一行上不一致」，是入向断点的读数。
        "roster_owner": (
            roster_face_owner
            if roster_face_owner not in ("-", owner_unit)
            else None
        ),
        "first_reading": first_reading_cell(face),
        "first_reading_fail": first_reading_fail_cell(face),
        "first_reading_fail_at": first_reading_fail_at_cell(face),
        "first_reading_hold_s": hold_s_cell,
        "first_reading_hold_why": hold_why,
        "first_reading_hold_window_s": hold_window_cell,
        "first_reading_why": first_reading_why(face),
    })

# 连续红拍数。一拍红是读数（某一面此刻有红档规则在响），连续若干拍同一个红才是
# 「没人管」的故障——而这份读数唯一的出口是 journal，这台宿主上没有任何东西读它，
# 于是红会一直是红。本机已有的消费面是 `systemctl --user --failed`（看护者单元与
# operator-stall 都走这条），所以连续到线的那一拍退 2、让单元落 failed；单拍仍是 1，
# 被 SuccessExitStatus 当读数收下。
try:
    red_beats = int(os.environ.get("COGNEVA_FACE_RED_BEATS", "3"))
except ValueError:
    red_beats = 3
state_file = os.environ.get("COGNEVA_FACE_STATE_FILE", "")
# 只有无人值守的那一拍推进连红计数：人手跑一次是在排查，不该把定时器推向 failed。
# 判据是单元自己盖的 run_by，不是「有没有终端」——从 cron 或人手里跑，读到的是同一份
# 盘上计数，但只有定时器算数。
unattended = os.environ.get("COGNEVA_FACE_RUN_BY", "hand") != "hand"
try:
    prev_streak = int(os.environ.get("COGNEVA_FACE_PREV_RED_STREAK", "0"))
except ValueError:
    prev_streak = 0


def record_red_streak(n):
    # 整份重写：bash 写下的时刻行 + 这一拍的连红计数。不追加，是因为这份缓存每拍都有
    # 人重写（人手跑也走同一条路），追加会让「哪一条算数」依赖读的人取第一条还是最后
    # 一条；文件固定成「每种一行」时两种取法给出同一个答案，也不会一年年长下去。
    # 写不进去不改判词：这份缓存读不到时，下一拍按 0 起算，最坏是晚一拍落 failed，
    # 而不是把红读成绿。
    if not state_file:
        return
    try:
        with open(state_file, encoding="utf-8") as fh:
            first = fh.readline().rstrip("\n")
        lines = []
        if first:
            lines.append(first)
        lines.append(f"red_streak={n}")
        with open(state_file, "w", encoding="utf-8") as fh:
            fh.write("\n".join(lines) + "\n")
    except OSError:
        pass


# 「持续多久」这条规则有主体（此刻确实有面主不是登记里的单元）而样点取不回来，
# 它的答案是「不知道」。不知道不能印成绿：这一格与主查询取不回来同一等级。已经红了
# 就保持红——一条确定的红不需要一条没量到的规则来加强，反过来也不行。
stuck_unknown = sum(1 for r in out if r["stuck_s"] == "unread")

# 面欠的读数里有几面此刻判 hold／判据取不回来。这两格**必须能把退出码拉出 0**：
# 这张表唯一的消费面是 `systemctl --user --failed`（看护者与 operator-stall 都读它），
# 它读的是退出码，不是 stdout。只印在行上的 hold 等于没人读——2026-10-20 那四小时停摆
# 的每一拍都是「行上写着池子读 0、退出码 0」，正是这个形状。判词仍答归属（面是不是
# on_target 不改），改的是**这份读数自己的判词**：它读到了红，就不许自报 ok。
criterioned = sum(1 for r in out if r["first_reading_fail"] != "first_reading_fail=-")
holding = sum(1 for r in out if r["first_reading_fail"] == "first_reading_fail=hold")
held = f"{holding}/{criterioned}"
held_faces = "|".join(r["face"] for r in out
                      if r["first_reading_fail"] == "first_reading_fail=hold")
criterion_unread = sum(1 for r in out
                       if r["first_reading_fail"] == "first_reading_fail=unread")
# 判 hold 的面里，时长真正问出来了的占几面。`unread` 不算——那不是「0 秒」，
# 是「问不出来」，两者在处置上隔着一整条修法。
timed = sum(1 for r in out
            if r["first_reading_hold_s"] not in ("first_reading_hold_s=-",
                                                 "first_reading_hold_s=unread"))


def red_beat():
    # 一拍红是读数；连续 COGNEVA_FACE_RED_BEATS 拍到线才落 failed。人手跑不推进计数。
    s = prev_streak + 1 if unattended else prev_streak
    if unattended:
        record_red_streak(s)
    return s, (2 if (unattended and red_beats > 0 and s >= red_beats) else 1)


streak = prev_streak
if counts["red"]:
    verdict = "red"
    streak, code = red_beat()
elif counts["unread"] or stuck_unknown or criterion_unread:
    # 判据取不回来与面判词取不回来同一等级：这一面欠的读数成不成立，此刻不知道。
    verdict, code = "unread", 3
elif holding:
    verdict = "red"
    streak, code = red_beat()
else:
    verdict, code = "ok", 0
    # 绿的一拍把计数清零，印出来的也必须是 0：只把文件写成 0、行上仍印上一拍的 3，
    # 读数自己就前后矛盾了。人手跑不推进也不清零——它不改这份计数，行上照旧印它读到的那条。
    if unattended:
        streak = 0
        record_red_streak(0)

# absent 原因的起点不受「人手跑不推进」那条规矩约束：它量的是同一个原因持续了多久，
# 与是谁在看无关（人手跑时原因没变，since 原样沿用，写回去等于没变）。不写的话，
# 连着看一小时的人手跑会让「这一条已经挂了多久」永远停在 0。
record_red_streak(streak)

# 面欠的读数里，这一刻真能取到值的占多少。**这是对「表本身有没有接上」的计数，
# 不是对判词的计数**：判词说的是归属，这一格说的是那列读数名有没有落成一条能读的序列。
# 2026-10-19 实测 1/17——`faces.tsv` 第 10 列写的是读数的**说法**（如
# `enforced_unenforced_retired_never_measured`），不是 Prometheus 序列名，于是 16 个面
# 欠的读数谁也读不到，而每一行都印 `absent`，看起来像「这一面恰好没数据」。单独计数，
# 这个「整列没接上」才会以 n/m 的形状露出来。
# 表读不到时印 `-` 而不是 `0/N`：0 是「量过了，一条都没接上」，与「没量到」不同形。
if faces_tsv_readable:
    resolved = sum(1 for r in out if first_reading_resolves(r["face"]))
    resolution = f"{resolved}/{len(out)}"
else:
    resolution = "-"

# 分数两个数都要印：`hold=0/0` 说的是「还没有人写判据」，`hold=0/17` 说的是「都写了、
# 此刻都不失败」——只印分子时这两件事同形。分母与 held 在判词那一段就算好了。

if as_json:
    print(json.dumps({
        "prom_url": where, "read_at_unix": int(now), "faces": out,
        "counts": counts, "verdict": verdict, "red_streak": streak,
        "first_reading_resolved": resolution,
        "first_reading_fail_hold": held,
        "first_reading_fail_held": held_faces,
        "first_reading_hold_timed": timed,
        "first_reading_hold_window_s": int(hold_window_h * 3600),
        "owner_idle_stuck_unknown": stuck_unknown,
    }, ensure_ascii=False, sort_keys=True))
else:
    print(f"prom_url={where}")
    for r in out:
        line = (f"face={r['face']}\tstate={r['state']}\tcause={r['cause']}"
                f"\tage_s={r['age_s']}\tscrape_pods={r['scrape_pods']}\tlag_s={r['lag_s']}"
                f"\t{r['first_reading']}\t{r['first_reading_fail']}"
                f"\t{r['first_reading_fail_at']}"
                f"\t{r['first_reading_hold_s']}"
                f"\tfirst_reading_hold_why={r['first_reading_hold_why']}"
                f"\tfirst_reading_hold_window_s={r['first_reading_hold_window_s']}"
                f"\towner_unit={r['owner_unit']}\tstuck_s={r['stuck_s']}")
        if r["why"]:
            line += f"\twhy={r['why']}"
        if r.get("first_reading_why"):
            line += f"\tfirst_reading_why={r['first_reading_why']}"
        if r.get("roster_owner"):
            line += f"\troster_owner={r['roster_owner']}"
        print(line)
    print(f"faces={len(out)} on_target={counts['on_target']} yellow={counts['yellow']}"
          f" red={counts['red']} unread={counts['unread']}")
    # on_target 之外的两格：判词是绿但没有名字答得了这一面（缺口在缺位那一侧），
    # 与面主那一格读不到（不知道）。两格分开，`0` 与「没量到」才不同形。
    print(f"on_target_unstaffed={counts['on_target_unstaffed']}"
          f" on_target_staffing_unread={counts['on_target_staffing_unread']}")
    print(f"owner_idle_stuck={counts.get('stuck', 0)}"
          f" owner_idle_stuck_unknown={stuck_unknown}")
    print(f"first_reading_resolved={resolution}")
    print(f"first_reading_fail_hold={held}")
    # 判词是 red 而上面的 counts 行 red=0 时，念的是这几面——判词答的是「这份读数读到红
    # 没有」，counts 答的是「面判词里的红档有几面」，两个问题，两行各答各的。
    print(f"first_reading_fail_held={held_faces or '-'}")
    # 判 hold 的面里，几面的时长真问出来了（分子分母都印：`0/3` 是「三面都在失败、
    # 三面都没写 probe」，不是「三面都没失败」）。窗口也印出来，但这一格是**默认值**：
    # 判据表第 4 列可以逐面覆盖它，实际用的那个跟着每一行印（同名字段），因为 `>=Ns`
    # 那句「至少」覆盖多长取决于**那一面**的窗，不取决于默认值。
    print(f"first_reading_hold_timed={timed}/{holding}")
    print(f"first_reading_hold_window_s={int(hold_window_h * 3600)}")
    print(f"red_streak={streak}")
    print(f"face_reading_verdict={verdict}")
sys.exit(code)
PY
rc=$?
# 判词只认四个码：0 绿、1 红（读数）、2 连红到线、3 读不到。别的码（被信号杀掉、
# 解释器自己失败）一律按读不到算——单元用 SuccessExitStatus 收下 1，一个陌生的码要是
# 原样传出去，读面就把「没读成」印成别的形状甚至成功。
case "$rc" in
  0|1|2|3) exit "$rc" ;;
  *) json_hdr "prom_url=$prom_where"
     json_hdr "face_reading_verdict=unread (读数脚本异常退出 rc=$rc)"
     exit 3 ;;
esac
