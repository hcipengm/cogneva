#!/usr/bin/env bash
# reading: producer=a2a_conformance
# reading: series=a2a_conformance_cells,a2a_conformance_drift_cells=verdict,a2a_conformance_slowest_seconds
# reading: note=A2A 对端面：对端照着错误码与版本协商写自己的重试逻辑，所以这一面每拍打十五下——四个「A2A 定义了但这里不服务」的方法回 -32004 而不是 -32601、缺参数回 -32602、未知方法回 -32601、不服务的版本回 -32009 且**请求头胜过查询串**、不带令牌与坏令牌各 401、流式入口收坏 JSON 回 400、0.3 名片带顶层 url 而 1.0 名片走 supportedInterfaces（两种形状各错一次都点名）。判词：a2a_conformance_drift_cells（有一格答得不是协议说的那样 ⇒ 有人改了对外语义；修法在脚本不带参数跑出来的逐格明细里，它点名哪一格、实得什么、期望什么）。分母 a2a_conformance_cells 一起印：没有分母的 0 证不了「比过」。a2a_conformance_slowest_seconds **不标判词**（理由：今天没有一条界说得清多慢算坏——它是值，答得对但慢在对端那边就是超时重试，先发布不立界；等有了「对端超时率」这条读数，界应当从它来而不是拍一个秒数）
# A2A 对端面的错误与鉴权语义读数：对端要照着错误码写重试逻辑，所以这一面
# 得整拍量，不能抽查。
#
# 判据（触发条件＝网关路由／鉴权层／A2A 版本协商改动后，或有人问「对端能不能靠
# 错误码分辨该不该重试」）：
#   conformant   每一格都等于期望值 ⇒ 退 0
#   drifted      有一格不同 ⇒ 退 1，并且**点名是哪几格**（只印「不符合」等于没说）
#   unreadable   进不去 Pod／签名或请求失败／回的不是 JSON ⇒ 退 3
#
# 凭据：签名在网关 Pod 内完成，用 Pod 自己的 `COGNEVA_JWT_SECRET`；本机 argv 与
# 输出都不出现密钥，也不 `get secret`。名片那几格**不带令牌**——名片是公开的，
# 带上令牌就量不到「首次接触的对端读不读得到」这一件。
#
# 用法：
#   bash scripts/host/cogneva-a2a-conformance-reading.sh               # key=value
#   bash scripts/host/cogneva-a2a-conformance-reading.sh --prometheus  # 宿主读数聚合器的端口
#
# `--prometheus` 是**生产者契约**（`cogneva-host-readings.sh` 头里那三条）：退 3 时
# 一条序列都不印，连 `# HELP` 也不印——缺席要长得像缺席。这一面印三个数：分母
# （比了几格）、漂移数（漂了几格）、最慢一格几秒。漂移数既是判词也是明细，`> 0` 就是
# 有人要动手；分母在场才证得了「比过」；最慢那一格是值不是判词——今天没有一条界说得清
# 多慢算坏。「读不到」不由这里印，它归聚合器的 `host_reading_producer_unreadable`。
set -uo pipefail

MODE=kv
while [ $# -gt 0 ]; do
  case "$1" in
    --prometheus) MODE=prometheus; shift ;;
    # 用法印的是这份文件自己的头注，不写死行号：写死行号之后，头注一长就印到代码里，
    # 而「帮助里混进半行 shell」不会被任何断言抓住。
    -h|--help) awk 'NR>1 { if (/^#/) { sub(/^# ?/, ""); print; next } exit }' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "cogneva-a2a-conformance-reading: 不认识的参数 $1" >&2; exit 2 ;;
  esac
done

# 读不到只有这一个出口：key=value 档印一句人话，prometheus 档什么都不印。
unreadable() {
  [ "$MODE" = prometheus ] || echo "a2a_conformance_verdict=unreadable ($1)"
  exit 3
}

NS="${COGNEVA_NS:-cogneva}"
deploy="${COGNEVA_GATEWAY_DEPLOY:-deploy/cogneva}"
base="${COGNEVA_A2A_BASE:-http://127.0.0.1:8080}"
# 两档超时不是一回事：`timeout_s` 是**单次** curl 的上限，`budget_s` 是**整趟**的上限。
# 凑成一条是因为聚合器给每个生产者 30 秒（`COGNEVA_HOST_READINGS_TIMEOUT`），而这里有
# 十五格、每格一次 curl：只钉单次超时的话，网关卡住时十五次各拖到上限，整趟一定超过
# 30 秒被杀——生产者会每拍都「跑不成」，而真正发生的事是「这一拍读不完」。
timeout_s="${COGNEVA_A2A_TIMEOUT_S:-20}"
budget_s="${COGNEVA_A2A_BUDGET_S:-20}"
case "$budget_s" in ''|*[!0-9]*) budget_s=20 ;; esac
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"
kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$kubectl_sudo" ]; then
  if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi
# 免密 sudo 套在前面，不是当成 kubectl 的第一个参数：后者会让 kubectl 先读
# kubeconfig 再解析参数，报出来的是「permission denied」而不是用法错误。
kube() {
  if [ "$kubectl_sudo" = "1" ]; then sudo -n "$kubectl_bin" "$@"; else "$kubectl_bin" "$@"; fi
}

# roundtrip: 一次读的往返；到点放弃这一读并报 unreadable，不丢在飞的活
case "$timeout_s" in ''|*[!0-9]*) timeout_s=20 ;; esac
case "$base" in
  http://127.0.0.1:*|http://localhost:*) ;;
  *) unreadable "base must be a loopback address inside the pod: '$base'" ;;
esac

# shellcheck disable=SC2016  # 这一段要原样送进 Pod 由那边的 sh 展开，本机不许展开
inpod='
set -u
now=$(date +%s)
b64() { openssl base64 -A | tr "+/" "-_" | tr -d "="; }
hdr=$(printf "%s" "{\"alg\":\"HS256\",\"typ\":\"JWT\"}" | b64)
claims=$(printf "{\"sub\":\"00000000-0000-4000-8000-0000000000aa\",\"iss\":\"cogneva\",\"aud\":\"cogneva-api\",\"exp\":%s,\"iat\":%s,\"jti\":\"%s\",\"preferred_username\":\"a2a-conformance-probe\",\"user_type\":\"admin\",\"workspace_ids\":[],\"permissions\":[],\"roles\":[\"super_admin\"]}" \
  "$((now+300))" "$now" "$(cat /proc/sys/kernel/random/uuid)")
claims=$(printf "%s" "$claims" | b64)
sig=$(printf "%s" "$hdr.$claims" | openssl dgst -sha256 -hmac "$COGNEVA_JWT_SECRET" -binary | b64)
tok="$hdr.$claims.$sig"
rpc="$1/api/v1/protocol/a2a"
card="$1/api/v1/protocol/a2a/agent-card"

# 一格 = 名字 ＋ 一条 curl。正文压成一行（紧凑 JSON 本来就没有换行，tr -d 是防万一），
# 状态码单独一行：两者黏在一起时，解析器会把整条正文当成状态——这个坑上一份脚本踩过。
#
# 十五格**并发打**，不排队：2026-10-23 实测这一面每格 0.4–1.6 秒（同一台 Pod 里连打三
# 次名片是 0.71 / 1.59 / 0.44），串行十五格就要 10–24 秒，而聚合器给每个生产者 30 秒
# （`COGNEVA_HOST_READINGS_TIMEOUT`）——串行时网关一慢，整趟被砍，读数会退化成「每拍
# 都读不到」。这些格彼此独立（各自一条请求、判各自的期望值），并发不改变任何一格的
# 语义。每个格写自己的文件，最后按序号拼回去，与打到哪一格无关。
#
# 整趟还有个截止时刻：单次上限与剩余预算取小。预算用完就**不再往下打**——少打几格的
# 结果与「那几格漂了」在解析器眼里同形（missing cells），所以这里要自己报一声
# `incomplete=1`，让上面把它读成「这一拍没读完」，而不是读成十五格里少了八格。
deadline=$(( $(date +%s) + @BUD@ ))
outdir="/tmp/a2a-conf-$$"
mkdir -p "$outdir" || exit 1
calls=0
call() {
  name=$1; shift
  calls=$((calls + 1))
  idx=$(printf "%03d" "$calls")
  (
    left=$(( deadline - $(date +%s) ))
    if [ "$left" -lt 1 ]; then : >"$outdir/incomplete"; exit 0; fi
    mt=@TMO@
    if [ "$left" -lt "$mt" ]; then mt=$left; fi
    bodyf="$outdir/$idx.raw"
    out=$(curl -s -o "$bodyf" -w "%{http_code} %{time_total}" --max-time "$mt" "$@" 2>/dev/null)
    code=${out%% *}
    took=${out##* }
    body=$(tr -d "\n" <"$bodyf" 2>/dev/null)
    printf "cell=%s http=%s took=%s body=%s\n" "$name" "$code" "${took:-0}" "$body" >"$outdir/$idx-$name"
  ) &
}

call GetTask_missing_id  -H "Authorization: Bearer $tok" -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"GetTask\",\"params\":{}}" "$rpc"
call tasks_get_missing_id -H "Authorization: Bearer $tok" -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tasks/get\",\"params\":{}}" "$rpc"
call push_config_method  -H "Authorization: Bearer $tok" -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"CreateTaskPushNotificationConfig\",\"params\":{}}" "$rpc"
call extended_card       -H "Authorization: Bearer $tok" -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"GetExtendedAgentCard\",\"params\":{}}" "$rpc"
call resubscribe_03      -H "Authorization: Bearer $tok" -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"tasks/resubscribe\",\"params\":{\"id\":\"x\"}}" "$rpc"
call resubscribe_empty_hdr -H "Authorization: Bearer $tok" -H "A2A-Version;" -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"tasks/resubscribe\",\"params\":{\"id\":\"x\"}}" "$rpc"
call unknown_method      -H "Authorization: Bearer $tok" -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"frobnicate/all\",\"params\":{}}" "$rpc"
call unserved_version_q  -H "Authorization: Bearer $tok" -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"GetTask\",\"params\":{\"id\":\"x\"}}" "$rpc?a2a-version=1.2"
call header_beats_query  -H "Authorization: Bearer $tok" -H "A2A-Version: 1.0" -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"GetTask\",\"params\":{\"id\":\"x\"}}" "$rpc?a2a-version=1.2"
call rpc_no_token        -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":10,\"method\":\"GetTask\",\"params\":{\"id\":\"x\"}}" "$rpc"
call rpc_bad_token       -H "Authorization: Bearer not.a.token" -H "Content-Type: application/json" -d "{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"GetTask\",\"params\":{\"id\":\"x\"}}" "$rpc"
call stream_bad_json     -H "Authorization: Bearer $tok" -H "Content-Type: application/json" -d "not json" "$rpc/message/stream"
call card_v03            "$card"
call card_v10            -H "A2A-Version: 1.0" "$card"
call card_unserved       -H "A2A-Version: 9.9" "$card"

wait
for f in "$outdir"/[0-9][0-9][0-9]-*; do
  [ -f "$f" ] || continue
  cat "$f"
done
if [ -f "$outdir/incomplete" ]; then echo "incomplete=1"; fi
rm -rf "$outdir"
'
inpod="${inpod//@TMO@/$timeout_s}"
inpod="${inpod//@BUD@/$budget_s}"

# shellcheck disable=SC2086
out=$(kube -n "$NS" exec "$deploy" -- sh -c "$inpod" _ "$base" 2>&1)
rc=$?
if [ "$rc" -ne 0 ]; then
  unreadable "pod exec failed rc=$rc: $(printf '%s' "$out" | head -1)"
fi
if printf '%s\n' "$out" | grep -qx "incomplete=1"; then
  unreadable "ran out of the ${budget_s}s budget before the last cell"
fi

verdict=$(printf '%s\n' "$out" | python3 -c '
import json,sys

cells={}
for line in sys.stdin:
    line=line.rstrip("\n")
    if not line.startswith("cell="): continue
    name=line[5:].split(" ",1)[0]
    rest=line[5:].split(" ",1)[1] if " " in line[5:] else ""
    http=rest.split(" ",1)[0].split("=",1)[1] if rest else ""
    took=0.0
    if "took=" in rest:
        try: took=float(rest.split("took=",1)[1].split(" ",1)[0])
        except ValueError: took=0.0
    body=rest.split("body=",1)[1] if "body=" in rest else ""
    try: d=json.loads(body)
    except Exception: d=None
    code=None; msg=""
    if isinstance(d,dict) and isinstance(d.get("error"),dict):
        code=d["error"].get("code"); msg=d["error"].get("message") or ""
    cells[name]={"http":http,"code":code,"msg":msg,"raw":body,"took":took}

# 期望：RPC 类看 JSON-RPC 的 code，名片类看 HTTP 状态。
expect={
 "GetTask_missing_id":   ("code",-32602,""),
 "tasks_get_missing_id": ("code",-32602,""),
 "push_config_method":   ("code",-32004,"defined by A2A"),
 "extended_card":        ("code",-32004,"defined by A2A"),
 "resubscribe_03":       ("code",-32001,"no task \x27x\x27"),
 "resubscribe_empty_hdr":("code",-32001,"no task \x27x\x27"),
 "unknown_method":       ("code",-32601,""),
 "unserved_version_q":   ("code",-32009,"0.3 and 1.0"),
 "header_beats_query":   ("code",-32001,""),
 "rpc_no_token":         ("http","401",""),
 "rpc_bad_token":        ("http","401",""),
 "stream_bad_json":      ("http","400",""),
 "card_v03":             ("http","200",""),
 "card_v10":             ("http","200",""),
 "card_unserved":        ("http","400",""),
}
bad=[]
missing=[]
for name,(kind,val,frag) in expect.items():
    c=cells.get(name)
    if c is None:
        missing.append(name); continue
    got = c["http"] if kind=="http" else c["code"]
    ok = str(got)==str(val)
    if ok and frag and frag not in c["msg"]:
        ok=False
    if not ok:
        bad.append("%s(got %s, want %s%s)" % (name, got, val, ("+%r"%frag) if frag else ""))

for name in ["card_v03","card_v10"]:
    c=cells.get(name)
    if not c: continue
    try: d=json.loads(c["raw"])
    except Exception: bad.append("%s(unparseable card)"%name); continue
    if name=="card_v03" and "url" not in d:
        bad.append("card_v03(no top-level url)")
    if name=="card_v10":
        if "url" in d: bad.append("card_v10(has top-level url)")
        vers=sorted({i.get("protocolVersion","") for i in (d.get("supportedInterfaces") or []) if isinstance(i,dict)})
        if vers!=["0.3","1.0"]: bad.append("card_v10(interfaces=%s)"%(",".join(vers) or "none"))

if missing: bad.append("missing cells: "+",".join(sorted(missing)))
# 最慢的那一格：对外面答得对不对与答得快不快是两件事，而「对但慢」在对端那边就是超时
# 重试——重试又加深拥塞。它不当判词（今天没有一条界说得清多慢算坏），先当值发布。
slowest=max((c["took"] for c in cells.values()), default=0.0)
if bad:
    print("drifted %d %d %.3f %s" % (len(expect), len(bad), slowest, " ".join(bad)))
else:
    print("conformant %d %d %.3f" % (len(expect), 0, slowest))
') || unreadable "could not parse the pod output"

# 解析器的输出是机器话：`<判词> <格数> <漂了几格> <最慢一格秒数> <逐格明细>`。格数从解析器
# 来而不是写死 15——写死之后，有人加一格却忘了改这一处，读数会一直说「比了 15 格」而实际比了 16 格。
read -r word cells drift slowest rest <<<"$verdict"
case "$word" in
  conformant|drifted) ;;
  *) unreadable "unexpected parser output" ;;
esac
case "${cells:-}${drift:-}" in ''|*[!0-9]*) unreadable "unexpected parser output" ;; esac
case "${slowest:-}" in ''|*[!0-9.]*|*.*.*) unreadable "unexpected parser output" ;; esac

if [ "$MODE" = prometheus ]; then
  # 两个数、一个判词：`drift_cells` 既是判词也是明细（> 0 就是有人要动手），
  # 另印一格「比了几格」当分母——没有分母的 0 证不了「比过」。**不另印 one-hot 的
  # `state`**：同一个事实写两种形状，读者就得决定信哪一条，而两条迟早会不一致。
  cat <<EOF
# HELP a2a_conformance_cells How many peer-facing behaviours the reading compared this beat.
# TYPE a2a_conformance_cells gauge
a2a_conformance_cells $cells
# HELP a2a_conformance_drift_cells How many of them answered something other than what the protocol says (0 with a non-zero a2a_conformance_cells is the only green).
# TYPE a2a_conformance_drift_cells gauge
a2a_conformance_drift_cells $drift
# HELP a2a_conformance_slowest_seconds The slowest of the peer-facing calls this beat, in seconds. Answers that are right but slow are timeouts on the peer's side, so this is a value worth watching, not a verdict: nothing here says how slow is too slow.
# TYPE a2a_conformance_slowest_seconds gauge
a2a_conformance_slowest_seconds $slowest
EOF
else
  echo "a2a_conformance_cells=$cells"
  echo "a2a_conformance_drift_cells=$drift"
  echo "a2a_conformance_slowest_seconds=$slowest"
  if [ "$word" = conformant ]; then
    echo "a2a_conformance_verdict=conformant"
  else
    echo "a2a_conformance_drift=${rest:-}"
    echo "a2a_conformance_verdict=drifted"
  fi
fi

if [ "$word" = conformant ]; then exit 0; fi
exit 1
