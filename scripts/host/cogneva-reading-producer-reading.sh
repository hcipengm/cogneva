#!/usr/bin/env bash
# reading: producer=reading_producer
# reading: series=reading_producer_absent=verdict,reading_producer_missing=conditional:reading_producer_absent,reading_producer_present
# reading: note=读数的生产者：`crates/cog-gateway/src/readings.rs` 里每条读数点名的指标，在 Prometheus 的抓取面上至少有一条样本。判的是抓取面，不取工作树、也不取「清单里写了没写」——清单写了端口、对象也 apply 上去了而序列一条都没有，读起来和「一切正常」一模一样（2026-10-25 两次栽在这里：边车没被要求发那条序列；blackbox exporter 部署起来却没有任何 scrape 配置去打它）。判词 `reading_producer_absent`（> 0 就有人要接一条抓取），`reading_producer_present` 是分母（证得了「查过」）
# 每条读数点名的序列，在抓取面上是不是真有一个活的生产者。
#
# 判的是**抓取面**，不是树：清单里写了端口、登记表里写了名字、对象也 apply 上去了，
# 三件同时为真而 Prometheus 里一条序列都没有，读起来和「一切正常」一模一样。今天两次
# 栽在这上面：一次是边车根本没被要求发那条序列（旗标是凭空造的），一次是 blackbox
# exporter 部署起来却没有任何 scrape 配置去打它。
#
# 判据（触发条件＝readings.rs 增删读数、改序列名，或抓取面改过之后）：
#   present   每条读数点名的每个指标在 Prometheus 里至少有一条样本 ⇒ 退 0
#   absent    有一条为零 ⇒ 退 1，并**逐条点名**（只印「有缺口」等于没说）
#   unreadable  进不去 Prometheus／回的 不是 JSON／读不到 readings.rs ⇒ 退 3，一条序列都不印
#
# 指标名从 `crates/cog-gateway/src/readings.rs` 的 `series:` 字段读出来，不从这份脚本里
# 再抄一份：抄一份就是第二个定义，漂掉的那处永远是这份。`series:` 里可能有标签选择器
# （`foo{code=~"5.."}`）和比值（`a / b`），两种都还原成裸指标名——判的是「这条序列有
# 没有生产者」，不是「这个过滤条件今天有没有样本」。
#
# 用法：
#   bash scripts/host/cogneva-reading-producer-reading.sh
#   bash scripts/host/cogneva-reading-producer-reading.sh --prometheus
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_PROM_URL            直接给基址，跳过服务代理（手工排查、离线夹具）
#   COGNEVA_PROM_NAMESPACE / COGNEVA_PROM_SERVICE / COGNEVA_PROM_SERVICE_PORT
#   COGNEVA_KUBECTL / COGNEVA_KUBECTL_SUDO  读不到集群时的手工出口
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd "${here}/../.." && pwd)"

MODE=kv
while [ $# -gt 0 ]; do
  case "$1" in
    --prometheus) MODE=prometheus; shift ;;
    -h|--help) awk 'NR>1 { if (/^#/) { sub(/^# ?/, ""); print; next } exit }' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "cogneva-reading-producer-reading: 不认识的参数 $1" >&2; exit 2 ;;
  esac
done

# 读不到只有这一个出口：key=value 档印一句人话，prometheus 档什么都不印。
unreadable() {
  [ "$MODE" = prometheus ] || echo "reading_producer_verdict=unreadable ($1)"
  exit 3
}

# Prometheus 从哪儿读：缺省走 API server 的服务代理，不依赖宿主上任何一条 port-forward。
# 这里从前默认 `http://127.0.0.1:19090`——那是某次排查时手工开的一条转发，没有常驻的东
# 西维护它。2026-10-26 23:18 它断了，这条读数就整条退 3 退了九个多小时：它要回答的问题
# （每条读数点名的指标在抓取面上有没有生产者）一个字都没答，而外面的告警只读得出「读不
# 到」。一条读数把「宿主上恰好有个转发」当成本机事实，等于把判据挂在一个没人接线的东西上。
PROM="${COGNEVA_PROM_URL:-}"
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
# 读数定义在 cogneva 工作树里（本仓库是私有经验库，不复制那份文件）。载入这份脚本的
# 那台机器上两棵树的位置不固定，所以认 `COGNEVA_REPO`，默认取与 private 仓库同级。
COGNEVA_REPO="${COGNEVA_REPO:-${repo_root}/../cogneva}"
SPEC_FILE="${COGNEVA_READINGS_FILE:-${COGNEVA_REPO}/crates/cog-gateway/src/readings.rs}"
[ -r "$SPEC_FILE" ] || unreadable "读不到读数定义 $SPEC_FILE"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# 一条读数一行：id<TAB>指标名。比值拆成两个指标各占一行，标签选择器剥掉。
python3 - "$SPEC_FILE" > "$work/pairs" <<'PY' || unreadable "解析读数定义失败"
import re, sys

text = open(sys.argv[1], encoding="utf-8").read()
blocks = re.findall(r"ReadingSpec\s*\{(.*?)\n\};", text, re.S)
if not blocks:
    sys.exit(1)
emitted = 0
for block in blocks:
    rid = re.search(r'\bid:\s*"([^"]+)"', block)
    series = re.search(r'\bseries:\s*"([^"]+)"', block)
    if not rid or not series:
        continue
    for part in series.group(1).split("/"):
        name = part.split("{", 1)[0].strip()
        if not name:
            continue
        print(f"{rid.group(1)}\t{name}")
        emitted += 1
if emitted == 0:
    sys.exit(1)
PY

read -r total < <(wc -l < "$work/pairs")

# 一次查询的响应体。三条读法只在「从哪儿取」上不同，下面的判据（present / absent）不跟
# 着变——换读法不该顺手换标准。
#
# 服务代理那条路把查询塞进 URL 路径，括号得转义：`count(` / `)` 不转义能被 curl 传出去，
# 但 `kubectl get --raw` 走的是 API server 的路径解析，留个裸括号等于把查询交给一层额外
# 的解析去赌。指标名只含 `[a-zA-Z0-9_:]`，所以只转括号就够。
query_body() { # <表达式> <输出文件>
  local enc
  enc="$(printf '%s' "$1" | sed 's/(/%28/g; s/)/%29/g')"
  if [ -n "$PROM" ]; then
    curl -s --get --data-urlencode "query=$1" "$PROM/api/v1/query" -o "$2" 2>/dev/null
  elif [ "$kubectl_sudo" = 1 ]; then
    # shellcheck disable=SC2024  # 重定向落在用户自己的临时文件里，sudo 只包住读
    sudo -n "$kubectl_bin" get --raw "$prom_proxy/api/v1/query?query=$enc" >"$2" 2>/dev/null
  else
    "$kubectl_bin" get --raw "$prom_proxy/api/v1/query?query=$enc" >"$2" 2>/dev/null
  fi
}

present=0
absent=""
while IFS=$'\t' read -r rid metric; do
  body="$work/body.json"
  : >"$body"
  query_body "count(${metric})" "$body" || unreadable "抓不到 Prometheus（${metric}；读法=${prom_where}）"
  [ -s "$body" ] || unreadable "Prometheus 回了个空响应（${metric}；读法=${prom_where}）"
  n="$(python3 -I -c '
import json,sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(2)
if d.get("status") != "success":
    sys.exit(2)
print(len(d["data"]["result"]))
' <"$body" 2>/dev/null)" || unreadable "Prometheus 回的不是可解析的查询结果（${metric}；读法=${prom_where}）"
  if [ "$n" -gt 0 ]; then
    present=$((present + 1))
  else
    absent="${absent}${rid} (${metric})
"
  fi
done < "$work/pairs"

absent_n=$(printf '%s' "$absent" | grep -c . || true)

if [ "$MODE" = prometheus ]; then
  echo "# HELP reading_producer_present 这一拍在 Prometheus 里查到了序列的读数指标条数（分母）"
  echo "# TYPE reading_producer_present gauge"
  echo "reading_producer_present ${present}"
  echo "# HELP reading_producer_absent 这一拍一条序列都没有的读数指标条数（判词：> 0 就有人要接一条抓取）"
  echo "# TYPE reading_producer_absent gauge"
  echo "reading_producer_absent ${absent_n}"
  if [ "$absent_n" -gt 0 ]; then
    echo "# HELP reading_producer_missing 一条序列都没有的那几条，按读数 id 与指标名打标"
    echo "# TYPE reading_producer_missing gauge"
    printf '%s' "$absent" | while IFS= read -r line; do
      [ -n "$line" ] || continue
      id="${line%% (*}"
      metric="${line#*(}"
      metric="${metric%)}"
      echo "reading_producer_missing{reading=\"${id}\",metric=\"${metric}\"} 1"
    done
  fi
  exit 0
fi

echo "reading_producer_total=${total} present=${present} absent=${absent_n}"
if [ "$absent_n" -gt 0 ]; then
  echo "下面这几条读数在抓取面里没有生产者（清单有没有写它、对象在不在集群里，都不是这条判据）："
  printf '%s' "$absent" | sed '/^$/d; s/^/  - /'
  exit 1
fi
exit 0
