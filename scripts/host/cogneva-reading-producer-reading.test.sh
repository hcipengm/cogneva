#!/usr/bin/env bash
# cogneva-reading-producer-reading.sh 的判据自测：用一个假 Prometheus 跑，不碰真集群。
#
# 要钉住的四件事，每一件都是这条读数读错时的形状：
#   1. 「有序列 / 没序列」必须分得开——只印总数会把两种情况印成同一行；
#   2. 没序列的那几条必须**点名**到读数 id 与指标名，否则看读数的人不知道该去接哪条抓取；
#   3. `series:` 里的标签选择器与比值必须还原成裸指标名去问——拿 `a / b` 整串去查
#      只会永远查不到，而「查不到」与「没有生产者」在这里同形；
#   4. Prometheus 读不到必须退 3 且一条序列都不印（prometheus 档），不许印成 0——
#      没量到与量到 0 必须不同形。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/cogneva-reading-producer-reading.sh"
pass=0
fail=0

ok() { pass=$((pass + 1)); echo "ok    - $1"; }
no() { fail=$((fail + 1)); echo "FAIL  - $1"; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cat > "$work/readings.rs" <<'RS'
pub const A: ReadingSpec = ReadingSpec {
    id: "ratio_reading",
    series: "avail_bytes / size_bytes",
    produced_by: "node-exporter",
};

pub const B: ReadingSpec = ReadingSpec {
    id: "labelled_reading",
    series: "traefik_requests_total{code=~\"5..\"}",
    produced_by: "traefik",
};

pub const C: ReadingSpec = ReadingSpec {
    id: "missing_reading",
    series: "probe_success",
    produced_by: "blackbox-exporter",
};
RS

# 假 Prometheus：存在的指标回一条结果，其余回空结果；把问到的表达式记下来备查。
cat > "$work/fake_prom.py" <<'PY'
import json, sys, urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer

PRESENT = {"avail_bytes", "size_bytes", "traefik_requests_total"}
LOG = sys.argv[2]

class H(BaseHTTPRequestHandler):
    def do_GET(self):
        q = urllib.parse.parse_qs(urllib.parse.urlparse(self.path).query)
        expr = q.get("query", [""])[0]
        with open(LOG, "a", encoding="utf-8") as f:
            f.write(expr + "\n")
        name = expr[len("count("):-1] if expr.startswith("count(") else expr
        result = [{"metric": {}, "value": [0, "1"]}] if name in PRESENT else []
        body = json.dumps({"status": "success", "data": {"resultType": "vector", "result": result}})
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body.encode())

    def log_message(self, *a):
        pass

HTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
PY

port=$(( 20000 + RANDOM % 20000 ))
python3 "$work/fake_prom.py" "$port" "$work/queries.log" &
srv=$!
trap 'kill '"$srv"' 2>/dev/null; rm -rf "$work"' EXIT

for _ in $(seq 1 50); do
  (exec 3<>"/dev/tcp/127.0.0.1/${port}") 2>/dev/null && break
  sleep 0.1
done

run() {
  COGNEVA_PROM_URL="http://127.0.0.1:${port}" \
  COGNEVA_READINGS_FILE="$work/readings.rs" \
  bash "$script" "$@"
}

out="$(run 2>&1)"; rc=$?
[ "$rc" -eq 1 ] && ok "有一条读数没序列时退 1" || no "有一条读数没序列时应当退 1，实得 ${rc}"
case "$out" in
  *"missing_reading (probe_success)"*) ok "点名了没序列的那一条（读数 id ＋ 指标名）" ;;
  *) no "没有点名缺序列的那一条：${out}" ;;
esac
case "$out" in
  *"ratio_reading"*|*"labelled_reading"*)
    no "把有序列的读数也报成缺口了：${out}" ;;
  *) ok "有序列的那几条没有误报成缺口" ;;
esac

grep -qx "count(avail_bytes)" "$work/queries.log" && ok "比值拆成两个裸指标名去查（avail_bytes）" \
  || no "比值没有拆开：$(tr '\n' ' ' < "$work/queries.log")"
grep -qx "count(size_bytes)" "$work/queries.log" && ok "比值拆成两个裸指标名去查（size_bytes）" \
  || no "比值没有拆开：$(tr '\n' ' ' < "$work/queries.log")"
grep -qx "count(traefik_requests_total)" "$work/queries.log" && ok "标签选择器剥掉了，按裸指标名去查" \
  || no "标签选择器没有剥掉：$(tr '\n' ' ' < "$work/queries.log")"

pout="$(run --prometheus 2>&1)"; prc=$?
[ "$prc" -eq 0 ] && ok "prometheus 档退 0（缺席是值，不是这个生产者读不到）" || no "prometheus 档应当退 0，实得 ${prc}"
case "$pout" in
  *"reading_producer_absent 1"*) ok "prometheus 档印出了缺席条数" ;;
  *) no "prometheus 档没有印缺席条数：${pout}" ;;
esac
case "$pout" in
  *'reading_producer_missing{reading="missing_reading",metric="probe_success"} 1'*) \
    ok "prometheus 档按读数 id 与指标名打标印出缺的那条" ;;
  *) no "prometheus 档没有按 id/指标名打标：${pout}" ;;
esac

# 缺省读法：不给 COGNEVA_PROM_URL 时走 API server 的服务代理，**不**依赖宿主上有没有一条
# port-forward。这一格是 2026-10-27 那次「退 3 退了九个多小时」的直接判据：从前这里默认
# `http://127.0.0.1:19090`，那条转发一断，整条读数一个字都答不出来，而外面的告警只读得出
# 「读不到」。假 kubectl 只认 `get --raw`，路径记下来备查。
mkdir -p "$work/bin"
cat > "$work/bin/kubectl" <<'SH'
#!/usr/bin/env bash
# 假 kubectl：只认 `get --raw <路径>`，与假 Prometheus 同一套「哪些指标在」的规则。
printf '%s\n' "$*" >>"$FAKE_KUBECTL_LOG"
[ "${1:-}" = get ] && [ "${2:-}" = --raw ] || { echo "fake kubectl: 只认 get --raw" >&2; exit 1; }
path="$3"
expr="${path#*query=}"
expr="${expr//%28/(}"
expr="${expr//%29/)}"
name="${expr#count(}"
name="${name%)}"
case " avail_bytes size_bytes traefik_requests_total " in
  *" $name "*) printf '%s' '{"status":"success","data":{"resultType":"vector","result":[{"metric":{},"value":[0,"1"]}]}}' ;;
  *) printf '%s' '{"status":"success","data":{"resultType":"vector","result":[]}}' ;;
esac
SH
chmod +x "$work/bin/kubectl"

: >"$work/kubectl.log"
kout="$(env -u COGNEVA_PROM_URL COGNEVA_KUBECTL="$work/bin/kubectl" COGNEVA_KUBECTL_SUDO=0 \
  COGNEVA_READINGS_FILE="$work/readings.rs" FAKE_KUBECTL_LOG="$work/kubectl.log" \
  bash "$script" 2>&1)"; krc=$?
[ "$krc" -eq 1 ] && ok "不给 COGNEVA_PROM_URL 时经服务代理读出结果（退 1：有一条没序列）" \
  || no "缺省读法应当经服务代理读出结果并退 1，实得 ${krc}：${kout}"
grep -qF 'services/cog-observability-prometheus:9090/proxy/api/v1/query?query=count%28avail_bytes%29' \
  "$work/kubectl.log" && ok "缺省读法走的是 API server 的服务代理（括号转义过）" \
  || no "缺省读法没走服务代理：$(tr '\n' ' ' <"$work/kubectl.log")"
case "$kout" in
  *"missing_reading (probe_success)"*) ok "服务代理档同样点名了没序列的那一条" ;;
  *) no "服务代理档没有点名缺序列的那一条：${kout}" ;;
esac

# 读不到集群：退 3，且那句人话要说出「读法是什么」——不然看的人不知道该去修转发还是修代理。
gout="$(env -u COGNEVA_PROM_URL COGNEVA_KUBECTL=/bin/false COGNEVA_KUBECTL_SUDO=0 \
  COGNEVA_READINGS_FILE="$work/readings.rs" bash "$script" 2>&1)"; grc=$?
[ "$grc" -eq 3 ] && ok "服务代理取不到时退 3" || no "服务代理取不到时应当退 3，实得 ${grc}：${gout}"
case "$gout" in
  *"k8s:monitoring/cog-observability-prometheus:9090"*) ok "退 3 时印出了读法（从哪儿读不到）" ;;
  *) no "退 3 时没说读法：${gout}" ;;
esac

# 读不到 Prometheus：退 3，且 prometheus 档一条序列都不印。
uout="$(COGNEVA_PROM_URL="http://127.0.0.1:1" COGNEVA_READINGS_FILE="$work/readings.rs" \
  bash "$script" --prometheus 2>&1)"; urc=$?
[ "$urc" -eq 3 ] && ok "Prometheus 读不到时退 3" || no "Prometheus 读不到时应当退 3，实得 ${urc}"
[ -z "$uout" ] && ok "读不到时 prometheus 档一条序列都不印" || no "读不到时不该印任何序列：${uout}"

echo
echo "${pass} passed, ${fail} failed"
[ "$fail" -eq 0 ]
