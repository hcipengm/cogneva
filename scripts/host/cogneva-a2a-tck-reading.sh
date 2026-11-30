#!/usr/bin/env bash
# reading: producer=a2a_tck
# reading: series=a2a_tck_card_status,a2a_tck_conformant=verdict,a2a_tck_errors,a2a_tck_failed,a2a_tck_passed
# reading: note=A2A 对端面·第三方尺子：其余 A2A 读数都是「我们照规范写出来的判据」，写判据与写实现的是同一拨人，判据错在同一个方向上时两边一起错。这一格跑上游官方套件 a2aproject/a2a-tck 的名片用例（`tests/compatibility/agent_card`：发现路径、必填字段、传输声明、缓存头），红的地方没法用「我们的理解就是这样」解释过去。只量名片那一层：套件不带凭证，本平台 RPC 按名片声明的方案要 bearer，跑下去只会得到一片 401——那不是「不合规」，是「量法不适用」，要量那一层得先决定令牌怎么给套件，不在这里假装量过。判词 `a2a_tck_conformant`：1＝全部通过，0＝有名片状态非 200 或有失败/错误；`card_status`/`passed`/`failed`/`errors` 是值（`passed` 是分母：没有分母的 conformant 证不了「比过」）。依赖一份 TCK 检出（`COGNEVA_A2A_TCK_DIR`，默认 `~/work/a2a-tck`），缺了退 3——「尺子没装」与「全绿」在退出码上同形，这一格宁可让聚合器报 producer_unreadable，也不印一个 1 冒充量过。2026-10-23 实测整趟 1.4 秒（10 passed），只读：转发是只读 TCP 通道，套件量的是公开名片，全程不提交、不改任何一行
# 用**上游官方**的 A2A 一致性套件（a2aproject/a2a-tck）量一遍我们的对端面。
#
# 为什么要有这一件：其它读数都是「我们照规范读出来的判据」，写判据的人和写实现
# 的人是同一拨，判据错在同一个方向上时两边一起错。TCK 是第三方写的、拿规范正文
# 逐条对照的读数，它红的地方我们没法用「我们的理解就是这样」解释过去。
#
# 量的是名片那一层（`tests/compatibility/agent_card`）：发现路径、必填字段、
# 传输声明、缓存头。RPC 那一层**不在这里量**——TCK 不带凭证，而我们的 RPC 按
# 名片声明的方案要求 bearer，跑起来只会得到一片 401；那不是「不合规」的读数，
# 是「量法不适用」。要量那一层得先解决「TCK 怎么拿到令牌」，那是另一个决定，
# 不在这里假装量过。
#
# 判据：
#   conformant  全部通过 ⇒ 退 0
#   drifted     名片答了话但不是 200，或有失败／有错误 ⇒ 退 1，
#               并印出名片状态码、失败/错误条数与失败的第一条用例名
#   unreadable  进不去集群／转发起来了但那个地址**没人答话**（连不上）／TCK 没装／
#               pytest 没给出小结 ⇒ 退 3
#
# 「答了话但不是 200」与「没人答话」必须分开：前者是端点在这一格上给了一个可判的答案
# （401 说明名片不公开，404 说明根本没这条路由），后者才是「尺子坏了」。把前者记成
# unreadable，等于把一条确定的红读作「没量过」——离线 6 格里有专门一格钉这件事。
#
# 与其它读数一样：本机 argv 与输出里不出现密钥，也不去取密钥（这张名片是公开的）。
#
# 用法：
#   bash scripts/host/cogneva-a2a-tck-reading.sh               # key=value
#   bash scripts/host/cogneva-a2a-tck-reading.sh --prometheus  # 宿主读数聚合器的端口
#
# `--prometheus` 是**生产者契约**（`cogneva-host-readings.sh` 头里那三条）：退 3 时
# 一条序列都不印，连 `# HELP` 也不印——缺席要长得像缺席。「尺子坏了」与「全绿」
# 在退出码上同形，正是这一格最容易骗人的地方，所以读不到时宁可什么都不说。
#
# 这一条能进每拍通道，是因为它只读：转发是只读的 TCP 通道，套件量的是公开名片，
# 全程不提交、不改任何一行。2026-10-23 实测整趟 1.4 秒，远在聚合器给每个生产者的
# 30 秒之内；唯一的宿主依赖是一份 TCK 检出（`COGNEVA_A2A_TCK_DIR`），缺了退 3。
set -uo pipefail

MODE=kv
while [ $# -gt 0 ]; do
  case "$1" in
    --prometheus) MODE=prometheus; shift ;;
    -h|--help) awk 'NR>1 { if (/^#/) { sub(/^# ?/, ""); print; next } exit }' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) echo "cogneva-a2a-tck-reading: 不认识的参数 $1" >&2; exit 2 ;;
  esac
done

# 三档出口收在一处，因为「印什么」与「退几」必须一一对应：拼错了模式，红绿就会
# 落在错的通道上（key=value 档的判词被聚合器当成序列行，或者 prometheus 档在退 3
# 时印了半张表）。
#   finish <rc> <verdict> <reason> [passed] [failed] [errors]
finish() {
  local rc="$1" verdict="$2" reason="$3" passed="${4:-}" failed="${5:-}" errors="${6:-}"
  if [ "$rc" -eq 3 ]; then
    # 读不到：prometheus 档什么都不印。
    [ "$MODE" = prometheus ] || echo "a2a_tck_verdict=unreadable ($reason)"
    rm -f "/tmp/a2a-tck-pf-$$.log"
    exit 3
  fi
  if [ "$MODE" = prometheus ]; then
    # 判词一格（conformant），其余是值：`card_status` 说明名片答了什么，
    # `passed` 是分母的一部分——没有分母的 conformant 证不了「比过」。
    local conformant=0
    [ "$verdict" = conformant ] && conformant=1
    cat <<EOF
# HELP a2a_tck_conformant Whether the upstream A2A conformance suite passed every card-layer case (1) or something disagreed with the specification (0).
# TYPE a2a_tck_conformant gauge
a2a_tck_conformant $conformant
# HELP a2a_tck_card_status The HTTP status the discovery card answered with; anything but 200 is a disagreement a peer can read, not a broken probe.
# TYPE a2a_tck_card_status gauge
a2a_tck_card_status ${card_status:-0}
# HELP a2a_tck_passed Conformance cases that passed this beat; the denominator that makes a zero failure count mean something.
# TYPE a2a_tck_passed gauge
a2a_tck_passed ${passed:-0}
# HELP a2a_tck_failed Conformance cases that failed this beat.
# TYPE a2a_tck_failed gauge
a2a_tck_failed ${failed:-0}
# HELP a2a_tck_errors Conformance cases that errored this beat.
# TYPE a2a_tck_errors gauge
a2a_tck_errors ${errors:-0}
EOF
  else
    [ -n "$card_status" ] && echo "a2a_tck_card_status=$card_status"
    [ -n "$passed" ] && echo "a2a_tck_passed=$passed a2a_tck_failed=$failed a2a_tck_errors=$errors"
    echo "a2a_tck_verdict=$verdict${reason:+ ($reason)}"
  fi
  rm -f "/tmp/a2a-tck-pf-$$.log"
  exit "$rc"
}

NS="${COGNEVA_NS:-cogneva}"
svc="${COGNEVA_A2A_TCK_SVC:-svc/cogneva}"
tck_dir="${COGNEVA_A2A_TCK_DIR:-$HOME/work/a2a-tck}"
port_base="${COGNEVA_A2A_TCK_PORT:-18187}"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"
kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$kubectl_sudo" ]; then
  if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi
# 免密 sudo 套在二进制前面，不能当成它的第一个参数——否则 kubectl 先读 kubeconfig，
# 报出来的是「permission denied」，看起来像权限问题。转发那一段直接按这个顺序拼。

case "$port_base" in ''|*[!0-9]*) port_base=18187 ;; esac

# TCK 没装就是「量不了」，不是「量过了没问题」。这一格要单独说清楚：
# 一个没跑起来的套件与一个全绿的套件在退出码上同形，正是这类读数最容易骗人的地方。
card_status=""
pytest_bin="$tck_dir/.venv/bin/python"
if [ ! -x "$pytest_bin" ]; then
  finish 3 unreadable "no TCK environment at '$tck_dir/.venv/bin/python'; clone a2aproject/a2a-tck and run 'python3 -m venv .venv && .venv/bin/pip install -e .' there, or point COGNEVA_A2A_TCK_DIR at one"
fi

# 转发必须连同它的进程组一起收掉：`sudo -n kubectl …` 里 `$!` 是 sudo（或函数
# 那层子 shell），只杀它会把真正的监听进程留在原地——本机端口被占住，下一拍读数
# 起不来，而且没有任何人报错。`setsid` 让转发自成一个进程组，组号就是 `$!`。
pf_pid=""
# shellcheck disable=SC2317  # 由 trap 调用，静态看是「不可达」
cleanup() {
  if [ -n "$pf_pid" ]; then
    kill -TERM -- "-$pf_pid" 2>/dev/null || kill -TERM "$pf_pid" 2>/dev/null
    wait "$pf_pid" 2>/dev/null
  fi
}
trap cleanup EXIT INT TERM

# 端口可能被同机别的会话占着：从基址往后找第一个能起转发的位置。
# 「起不来」与「起得来但对面不通」是两种毛病，这里只处理前者，后者交给就绪轮询。
started=0
port=""
for offset in 0 1 2 3 4 5 6 7 8 9; do
  candidate=$((port_base + offset))
  if [ "$kubectl_sudo" = "1" ]; then
    setsid sudo -n "$kubectl_bin" -n "$NS" port-forward "$svc" "$candidate:8080" \
      >"/tmp/a2a-tck-pf-$$.log" 2>&1 &
  else
    setsid "$kubectl_bin" -n "$NS" port-forward "$svc" "$candidate:8080" \
      >"/tmp/a2a-tck-pf-$$.log" 2>&1 &
  fi
  pf_pid=$!
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    # not-a-bound: 轮询/让路节拍——它决定多久看一次，不结束任何活；删掉会忙等
    sleep 0.3
    if ! kill -0 "$pf_pid" 2>/dev/null; then break; fi
    if grep -q "Forwarding from" "/tmp/a2a-tck-pf-$$.log" 2>/dev/null; then started=1; break; fi
  done
  if [ "$started" = "1" ]; then port="$candidate"; break; fi
  kill -TERM -- "-$pf_pid" 2>/dev/null || kill -TERM "$pf_pid" 2>/dev/null
  wait "$pf_pid" 2>/dev/null; pf_pid=""
done
if [ "$started" != "1" ] || [ -z "$port" ]; then
  finish 3 unreadable "could not open a port-forward to $svc in $NS: $(head -1 /tmp/a2a-tck-pf-$$.log 2>/dev/null)"
fi

base="http://127.0.0.1:$port"
for _ in $(seq 1 40); do
  card_status=$(curl -s -o /dev/null -w "%{http_code}" \
    "$base/.well-known/agent-card.json" 2>/dev/null)
  [ "$card_status" = "200" ] && break
  # not-a-bound: 轮询/让路节拍——它决定多久看一次，不结束任何活；删掉会忙等
  sleep 0.5
done
card_status=${card_status:-000}
if [ "$card_status" = "000" ]; then
  # 连不上：转发起来了但那个地址上没人答话。这时绝不能往下跑套件——套件的每一条都会红，
  # 而那一片红记的是转发，不是应用。
  finish 3 unreadable "nothing answered at $base/.well-known/agent-card.json; the forward is up but no endpoint is behind it, so the suite would measure the forward, not the endpoint"
fi
if [ "$card_status" != "200" ]; then
  # 答了话但不是 200：这是端点自己给的可判答案，不是尺子坏了。规范对这一条的措辞是
  # 「这个 URI 必须返回一张名片」，401／403 说明它不公开，404／405 说明没这条路由。
  # 不跑套件：它的输出会是一片同一原因的 401/404，不如把状态码本身说清楚。
  finish 1 drifted "the discovery card at $base/.well-known/agent-card.json must answer 200 without a credential; it answered $card_status"
fi

out=$(cd "$tck_dir" && "$pytest_bin" -m pytest tests/compatibility/agent_card -q \
        --sut-host="$base" 2>&1)
rc=$?

summary=$(printf '%s\n' "$out" | grep -E '^[0-9]+ (passed|failed|error)' | tail -1)
if [ -z "$summary" ]; then
  summary=$(printf '%s\n' "$out" | tail -1)
fi
passed=$(printf '%s' "$summary" | grep -oE '[0-9]+ passed' | grep -oE '[0-9]+' || true)
failed=$(printf '%s' "$summary" | grep -oE '[0-9]+ failed' | grep -oE '[0-9]+' || true)
errors=$(printf '%s' "$summary" | grep -oE '[0-9]+ errors?' | grep -oE '[0-9]+' || true)
passed=${passed:-0}; failed=${failed:-0}; errors=${errors:-0}

if [ "$rc" -ne 0 ] && [ "$rc" -ne 1 ]; then
  finish 3 unreadable "pytest exited $rc without a summary: $(printf '%s' "$summary" | head -c 200)"
fi

if [ "$failed" -eq 0 ] && [ "$errors" -eq 0 ] && [ "$passed" -gt 0 ]; then
  finish 0 conformant "" "$passed" "$failed" "$errors"
fi
# 只印「不合规」等于没说：点名第一条失败的用例，让人知道从哪儿开始。
# 只认 `<文件>::<用例>` 那一形：套件自己也会印一行 `FAILED REQUIREMENTS:` 的表头，
# 它没有 `::`，按「以 FAILED 开头」取会把它当成用例名印出来。
first=$(printf '%s\n' "$out" | grep -E '^(FAILED|ERROR) [^ ]+::' | head -1 | cut -d' ' -f2)
[ "$MODE" = kv ] && echo "a2a_tck_first=${first:-<none named>}"
finish 1 drifted "failed=$failed errors=$errors passed=$passed first=${first:-<none named>}" "$passed" "$failed" "$errors"
