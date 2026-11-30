#!/usr/bin/env bash
# reading: producer=a2a_discovery_reach
# reading: series=a2a_reach_http_status,a2a_reach_card_cacheable,a2a_reach_defect=verdict
# reading: note=A2A 发现面：平台外部的对端第一步是拿名片（地址与鉴权方式）、第二步才按名片调业务面，所以这一面从 Pod 内**零凭据**打三条地址（`/health`、名片、RPC），把「外部对端走不走得通发现这一步」变成一个数。判词 `a2a_reach_defect`：0＝名片 2xx 且 RPC 401/403（名片公开、业务面按声明鉴权）；1＝三种坏法之一——名片要凭证（发现闭环）、名片声明 jwt 而 RPC 收匿名调用方（声明与实现不符）、服务不健康、或名片答了个既非 2xx 也非 401/403 的码。三种坏法的修法不同，具体是哪一种由不带 `--prometheus` 跑一次点名。另两条序列是值不是判词：`a2a_reach_http_status{probe=…}`（三条探针各拿到什么码，没打到的缺席而不是 0）、`a2a_reach_card_cacheable`（名片有没有给 `max-age` 窗口：对端会周期性重拉，没给是性能退化，与判词分开报才不会拿一条顶掉另一条）。只读、不带凭证；2026-10-23 起每拍跑。
# A2A 发现面的可达性读数：从集群里一只运行中的 Pod、**不带任何凭证**去打三条地址，
# 把「对端能不能先拿到名片」变成一个数。
#
# 为什么需要这份读数（2026-10-22）：A2A 的对端第一步是拉名片（拿地址与鉴权方式），
# 第二步才是按名片调 RPC。名片与 RPC 曾一起注册在 `operator_routes` 里，测试
# `a2a_rpc_round_trip` 的用例又每条都带 `admin_bearer`——于是「A2A 面已落」的读数全真，
# 平台外部的 agent 却连名片都取不到。
#
# 口径（2026-10-23 定，按原则而不是按部署现状）：**名片公开，业务面按名片声明的方式
# 拒绝无凭证调用方**。名片只公布地址、能力与鉴权方式，不含业务数据；它在业务鉴权组里
# 闭成环——先有凭证才能知道该用什么凭证。真正会动状态的两条（`message/stream`、RPC）
# 仍归 operator 组。判据因此是「名片 2xx 且 RPC 401/403」，两头都判。
#
#   interop-ready     名片 2xx、RPC 401/403 ⇒ 发现开、业务面按声明鉴权；退 0
#   discovery-closed  名片 401/403         ⇒ 发现入口要凭证，闭环；退 1
#   both-open         名片 2xx、RPC 也 2xx ⇒ 名片声明 jwt 而业务面不收，声明与实现不符；退 1
#   broken-service    /health 不是 200      ⇒ 服务本身挂了；退 1
#   unreadable        找不到 Pod／exec 打不通／状态码不是三位数字 ⇒ 读不到，不算绿；退 3
#
# `proven_by_reading` 只对一件事作证：**平台外部的匿名调用方能不能取到名片**。
# 名片 2xx 才是 1；其余情况是 0。
#
# 名片 2xx 时再读一项、但**不并进判词**：`cache-control` 里有没有短 TTL
# （`a2a_card_cacheability=declared|none`，另印原值）。名片是只读的发现文档，
# 对端会周期性重拉，所以它该带短 TTL；但没有 TTL 不会让对端接不上——那是性能
# 退化，不是发现闭环。两件事分开报，才不会拿一条把另一条顶掉。
#
# 只读：只发三条 GET/POST，不写任何东西，不打印任何令牌（本来也不带令牌）。
# 用法：
#   bash scripts/host/cogneva-a2a-discovery-reach-reading.sh               # key=value
#   bash scripts/host/cogneva-a2a-discovery-reach-reading.sh --prometheus  # 宿主读数聚合器的端口
#
# `--prometheus` 是**生产者契约**（`cogneva-host-readings.sh` 头里那三条）：退 3 时
# 一条序列都不印，连 `# HELP` 也不印——缺席要长得像缺席。这一面印两族：
# `a2a_reach_http_status{probe=…}`（三条探针各拿到什么码，值不是判词）与
# `a2a_reach_defect`（0/1 判词：1 就是「外部对端走不通发现这一步」）。名片 2xx 时
# 另印 `a2a_reach_card_cacheable`：没给可缓存窗口是性能退化，不与判词同形。
set -uo pipefail

MODE=kv
while [ $# -gt 0 ]; do
  case "$1" in
    --prometheus) MODE=prometheus; shift ;;
    # 用法印的是这份文件自己的头注，不写死行号：写死行号之后，头注一长就印到代码里。
    -h|--help) awk 'NR>1 { if (/^#/) { sub(/^# ?/, ""); print; next } exit }' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "cogneva-a2a-discovery-reach-reading: 不认识的参数 $1" >&2; exit 2 ;;
  esac
done

kv() { [ "$MODE" = prometheus ] || echo "$*"; }

NS="${COGNEVA_NS:-cogneva}"
selector="${COGNEVA_A2A_SELECTOR:-app.kubernetes.io/name=cogneva,app.kubernetes.io/component=gateway}"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"
base="${COGNEVA_A2A_BASE:-http://127.0.0.1:8080}"
card_path="${COGNEVA_A2A_CARD_PATH:-/api/v1/protocol/a2a/agent-card}"
rpc_path="${COGNEVA_A2A_RPC_PATH:-/api/v1/protocol/a2a}"
# 一条最小的 JSON-RPC 信封：地址不认识时 RPC 会回错误体，但**鉴权在路由之前**，
# 所以匿名调用方拿到的仍然是 401。这里要的是那个状态码，不是业务结果。
rpc_body="${COGNEVA_A2A_RPC_BODY:-{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tasks/get\",\"params\":{\"id\":\"reach-probe\"}}}"

# 宿主上普通用户读不了 /etc/rancher/k3s/k3s.yaml，exec 要给 kubectl 免密 sudo；
# 不能 sudo 时不加（让 kubectl 自己把原因写进 stderr）。
kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$kubectl_sudo" ]; then
  if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi

kc() {
  if [ "$kubectl_sudo" = 1 ]; then sudo -n "$kubectl_bin" "$@"; else "$kubectl_bin" "$@"; fi
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

unreadable() { # 一句话原因
  [ "$MODE" = prometheus ] || echo "a2a_reach_verdict=unreadable ($1)"
  exit 3
}

if ! kc -n "$NS" get pods -l "$selector" -o jsonpath='{.items[0].metadata.name}' \
     >"$work/pod" 2>"$work/pod.err"; then
  unreadable "Pod 列表取不回来：$(head -1 "$work/pod.err" 2>/dev/null)"
fi
pod="$(cat "$work/pod")"
[ -n "$pod" ] || unreadable "选择器 \`$selector\` 下没有 Pod"

kv "a2a_probe_pod=$pod"
kv "a2a_probe_base=$base"

probe() { # url [curl 参数…] → 三位状态码（失败时退 1）
  kc -n "$NS" exec "$pod" -- curl -s -o /dev/null -w '%{http_code}' "$@" \
    2>"$work/curl.err"
}

code_of() { # 名 值：只校验，不印——印什么由档决定，校验只此一处
  case "$2" in
    # curl 的 000 是「连不上/超时」，不是服务回的状态码——读不到，不读成 unexpected。
    000) unreadable "$1 连不上（curl 000）：$(head -1 "$work/curl.err" 2>/dev/null)" ;;
    [0-9][0-9][0-9]) return 0 ;;
    *) unreadable "$1 不是三位状态码（实得 \`$2\`）：$(head -1 "$work/curl.err" 2>/dev/null)" ;;
  esac
}

health="$(probe "$base/health")" || true
code_of a2a_health_status "$health"
if [ "$health" != 200 ]; then
  kv "a2a_health_status=$health"
  kv "proven_by_reading=0"
  kv "a2a_reach_verdict=broken-service"
  if [ "$MODE" = prometheus ]; then
    cat <<EOF
# HELP a2a_reach_http_status The HTTP status each probe got this beat. A value, not a verdict: what counts as right differs per probe (health 200, card 2xx, rpc 401/403), and a probe that could not be made is absent rather than zero.
# TYPE a2a_reach_http_status gauge
a2a_reach_http_status{probe="health"} $health
# HELP a2a_reach_defect 1 when an outside peer cannot get through discovery the way the agent card promises: the card needs a credential, the card promises jwt while the RPC takes anonymous callers, the service is not healthy, or the card answers something that is neither 2xx nor 401/403. 0 is the only green.
# TYPE a2a_reach_defect gauge
a2a_reach_defect 1
EOF
  fi
  exit 1
fi

card="$(probe "$base$card_path")" || true
code_of a2a_card_status "$card"

rpc="$(probe -X POST -H 'Content-Type: application/json' -d "$rpc_body" "$base$rpc_path")" || true
code_of a2a_rpc_status "$rpc"

is_2xx() { case "$1" in 2[0-9][0-9]) return 0 ;; *) return 1 ;; esac; }
is_auth() { case "$1" in 401|403) return 0 ;; *) return 1 ;; esac; }

card_cache_control=""
card_cacheability=not_checked
if is_2xx "$card"; then
  # 用 GET ＋ `-D -`（把响应头打到 stdout、正文丢进 /dev/null）。不走 HEAD：
  # 反向代理与服务对 HEAD 的支持各有各的做法，405 会把「没有 TTL」误报出来，
  # 而这条读的是「名片的响应头里写了什么」，GET 是它对端真实会发的那一条。
  cc_raw="$(kc -n "$NS" exec "$pod" -- curl -s -o /dev/null -D - "$base$card_path" 2>>"$work/curl.err" \
            | tr -d '\r' | sed -n 's/^[Cc]ache-[Cc]ontrol: *//p' | head -1)"
  card_cache_control="$cc_raw"
  # 判「有没有给出可缓存窗口」看的是 max-age 这个数字，不是字面上出现了
  # cache 这个词：`no-cache` 配上 `max-age` 是「可以存、每次用前问一下」，仍是
  # 一个声明的窗口；没有 max-age 的 `no-cache`/`no-store` 才是真不给存。
  case "$cc_raw" in
    *max-age=[0-9]*) card_cacheability=declared ;;
    *) card_cacheability=none ;;
  esac
fi

proven=0
defect=1
if is_2xx "$card"; then
  proven=1
  if is_auth "$rpc"; then
    verdict=interop-ready; defect=0
  else
    # 名片写着 jwt，业务面却收无凭证调用方：声明与实现不符，不是「更开放」。
    verdict=both-open
  fi
elif is_auth "$card"; then
  # 要凭证才能读到「该用什么凭证」，发现这一步永远走不到。
  verdict=discovery-closed
else
  verdict=unexpected
fi

case "$verdict" in
  interop-ready) rc=0 ;;
  *) rc=1 ;;
esac

kv "a2a_health_status=$health"
kv "a2a_card_status=$card"
kv "a2a_rpc_status=$rpc"
if is_2xx "$card"; then
  kv "a2a_card_cache_control=${card_cache_control:-none}"
  kv "a2a_card_cacheability=$card_cacheability"
fi
kv "proven_by_reading=$proven"
kv "a2a_reach_verdict=$verdict"

if [ "$MODE" = prometheus ]; then
  cat <<EOF
# HELP a2a_reach_http_status The HTTP status each probe got this beat. A value, not a verdict: what counts as right differs per probe (health 200, card 2xx, rpc 401/403), and a probe that could not be made is absent rather than zero.
# TYPE a2a_reach_http_status gauge
a2a_reach_http_status{probe="health"} $health
a2a_reach_http_status{probe="card"} $card
a2a_reach_http_status{probe="rpc"} $rpc
EOF
  # 名片 2xx 时才读得到响应头；没读到时这一族缺席，不用 0 冒充「没有窗口」。
  if is_2xx "$card"; then
    case "$card_cacheability" in
      declared) cacheable=1 ;;
      *) cacheable=0 ;;
    esac
    cat <<EOF
# HELP a2a_reach_card_cacheable Whether the card's response carried a max-age window this beat. Peers re-fetch the card periodically, so no window is a performance regression -- kept out of the verdict so it cannot mask a discovery defect.
# TYPE a2a_reach_card_cacheable gauge
a2a_reach_card_cacheable $cacheable
EOF
  fi
  cat <<EOF
# HELP a2a_reach_defect 1 when an outside peer cannot get through discovery the way the agent card promises: the card needs a credential, the card promises jwt while the RPC takes anonymous callers, the service is not healthy, or the card answers something that is neither 2xx nor 401/403. 0 is the only green.
# TYPE a2a_reach_defect gauge
a2a_reach_defect $defect
EOF
fi
exit "$rc"
