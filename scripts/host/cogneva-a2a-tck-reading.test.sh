#!/usr/bin/env bash
# principle: feedback_an_answer_received_must_not_be_filed_as_unreadable
# principle: feedback_a_judgement_family_written_by_the_implementers_needs_a_third_party_ruler
# `cogneva-a2a-tck-reading.sh` 的离线测试。
#
# 判五件：
#   1. 全绿 ⇒ conformant、退 0，并且把通过条数印出来。
#   2. 有失败 ⇒ drifted、退 1，点名第一条失败的用例（只说「不合规」等于没说）。
#   3. 没有 TCK 环境 ⇒ unreadable、退 3，而且**根本不去起转发**（先判再动手）。
#   4. 转发起来了但端点没人答话 ⇒ unreadable、退 3——套件跑得起来但量的是转发，不是端点。
#   5. 端点答了话但没有名片（404）⇒ drifted、退 1。这一格钉的是「确定的红不许记成没量过」：
#      旧镜像上名片回 401，脚本原先把 401 也记成 unreadable，等于把一条可判的缺陷读丢了。
# 另钉两件与「读数不留垃圾」有关的：脚本退出后转发进程必须已经没了；
# kubectl 的 argv 里不许出现 `get secret`。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-a2a-tck-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

tmp="$(mktemp -d)" || exit 1
trap 'rm -rf "$tmp"' EXIT

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL- %s\n        期望含：%s\n        实得：%s\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }

# 假 kubectl：起转发时就地 exec 一个真的 HTTP 服务（pid 就是转发进程，
# 于是「脚本有没有把转发杀掉」这一格可以被真的判出来），并照 kubectl 的格式印一行。
mkdir -p "$tmp/site/.well-known"
printf '{"name":"cogneva","supportedInterfaces":[{"protocolVersion":"1.0","protocolBinding":"JSONRPC","url":"http://x/a2a"}]}' \
  >"$tmp/site/.well-known/agent-card.json"
cat >"$tmp/kubectl" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >>"$tmp/argv.log"
case "\$*" in
  *"get secret"*) echo "the reading must not fetch a secret on this host" >&2; exit 9 ;;
  *"port-forward"*)
    port=\$(printf '%s' "\$*" | tr ' ' '\n' | grep -E '^[0-9]+:8080\$' | cut -d: -f1)
    [ -z "\$port" ] && { echo "no port in argv" >&2; exit 1; }
    echo "Forwarding from 127.0.0.1:\$port -> 8080"
    if [ -f "$tmp/dead_site" ]; then
      # 转发进程活着、但没人监听：连得上集群、连不上端点。用 sleep 而不是一个起不来的
      # http.server，因为「起来就死」会让「转发起没起来」这一判依据进程存活，落到另一个分支。
      exec sleep 30
    fi
    if [ -f "$tmp/blank_site" ]; then
      exec python3 -m http.server "\$port" --bind 127.0.0.1 --directory "$tmp/blank"
    fi
    exec python3 -m http.server "\$port" --bind 127.0.0.1 --directory "$tmp/site"
    ;;
  *) exit 1 ;;
esac
EOF
chmod +x "$tmp/kubectl"

# 假 TCK：一个接受任意参数、按夹具印小结并退指定码的 python。
make_tck() { # 目录 输出 退出码
  mkdir -p "$1/.venv/bin"
  cat >"$1/.venv/bin/python" <<EOF
#!/usr/bin/env bash
cat <<'OUT'
$2
OUT
exit $3
EOF
  chmod +x "$1/.venv/bin/python"
}

run() { # TCK 目录
  : >"$tmp/argv.log"
  out=$(COGNEVA_KUBECTL="$tmp/kubectl" COGNEVA_KUBECTL_SUDO=0 \
        COGNEVA_A2A_TCK_DIR="$1" COGNEVA_A2A_TCK_PORT="$picked_port" \
        bash "$script" 2>&1)
  rc=$?
}

# 取一个**此刻没人监听**的端口：第 6 格判的是「脚本退出后这个端口不再有人监听」，
# 所以它读的那个端口必须在起跑前是空的。只取随机数不看占用时，一个别处漏下来的监听
# （同一份测试自己上一次失败留下的假转发、或别的会话的临时服务）会让被测脚本跳到下一个
# 候选端口、而这一格仍去看那个被占的号 ⇒ 报的是「脚本没把转发杀掉」，红在别处。
# 2026-10-23 实测一次：18508 被七小时前那份测试漏下的 `python3 -m http.server` 占着，
# 第 6 格红，复跑即绿——判的是别人的进程。
pick_port() {
  local p tries=0
  while [ "$tries" -lt 50 ]; do
    p=$((18200 + RANDOM % 500))
    if ! ss -ltn 2>/dev/null | grep -q ":$p "; then picked_port=$p; return 0; fi
    tries=$((tries + 1))
  done
  picked_port=$p
}

# 1. 全绿
pick_port
make_tck "$tmp/tck-green" "10 passed in 1.23s" 0
run "$tmp/tck-green"
ck_rc  "第 1 格：全绿 退 0" 0 "$rc"
ck_has "第 1 格：判词 conformant" "a2a_tck_verdict=conformant" "$out"
ck_has "第 1 格：通过条数照印" "a2a_tck_passed=10" "$out"
ck_has "第 1 格：名片那一格先印" "a2a_tck_card_status=200" "$out"

# 2. 有失败：点名第一条
pick_port
make_tck "$tmp/tck-red" "FAILED REQUIREMENTS:
  ✗ CARD-CACHE-003 (agent_card): Agent Card response may include a Last-Modified header
FAILED tests/compatibility/agent_card/test_agent_card.py::TestAgentCardDiscovery::test_agent_card_retrievable
1 failed, 9 passed in 2.00s" 1
run "$tmp/tck-red"
ck_rc  "第 2 格：有失败 退 1" 1 "$rc"
ck_has "第 2 格：判词 drifted" "a2a_tck_verdict=drifted" "$out"
ck_has "第 2 格：点名第一条失败" "a2a_tck_first=tests/compatibility/agent_card/test_agent_card.py::TestAgentCardDiscovery::test_agent_card_retrievable" "$out"

# 3. 没有 TCK 环境：退 3，且没有起过转发
pick_port
run "$tmp/no-such-tck"
ck_rc  "第 3 格：没有 TCK 退 3" 3 "$rc"
ck_has "第 3 格：判词 unreadable" "a2a_tck_verdict=unreadable" "$out"
if [ -s "$tmp/argv.log" ]; then bad "第 3 格：没有 TCK 时不该起转发"; else ok "第 3 格：没有 TCK 时未起转发"; fi

# 4. 转发起来了但没人答话（连不上）：这才是「量不了」，退 3
pick_port
: >"$tmp/dead_site"
make_tck "$tmp/tck-green" "10 passed in 1.23s" 0
run "$tmp/tck-green"
rm -f "$tmp/dead_site"
ck_rc  "第 4 格：没人答话 退 3" 3 "$rc"
ck_has "第 4 格：判词 unreadable" "a2a_tck_verdict=unreadable" "$out"
ck_has "第 4 格：说清量的是转发" "measure the forward" "$out"

# 5. 端点答了话但没有名片（404）：这是端点给的可判答案，判 drifted，不是「没量过」。
#    这一格是这一轮的真事：旧镜像上名片回 401，脚本原先把它记成 unreadable。
pick_port
mkdir -p "$tmp/blank"
: >"$tmp/blank_site"
run "$tmp/tck-green"
rm -f "$tmp/blank_site"
ck_rc  "第 5 格：名片 404 退 1" 1 "$rc"
ck_has "第 5 格：判词 drifted" "a2a_tck_verdict=drifted" "$out"
ck_has "第 5 格：把状态码说出来" "a2a_tck_card_status=404" "$out"
ck_has "第 5 格：点名规范要求 200" "must answer 200" "$out"
if grep -q "unreadable" < <(printf '%s\n' "$out"); then
  bad "第 5 格：端点答了话就不该判 unreadable"
else
  ok "第 5 格：没有把确定答案记成量不了"
fi

# 6. 跑完不留转发进程
pick_port
run "$tmp/tck-green"
if ss -ltn 2>/dev/null | grep -q ":$picked_port "; then
  bad "第 6 格：脚本退出后转发仍在监听 $picked_port"
else
  ok "第 6 格：脚本退出后转发已收"
fi

# 7. 本机 argv 里没有取密钥
if grep -q "get secret" "$tmp/argv.log"; then bad "第 7 格：argv 出现 get secret"; else ok "第 7 格：argv 不含 get secret"; fi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
