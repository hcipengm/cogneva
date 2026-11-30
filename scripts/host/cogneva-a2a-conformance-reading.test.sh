#!/usr/bin/env bash
# principle: feedback_a_reading_of_n_probes_needs_a_whole_run_budget_apart_from_the_per_call_timeout
# principle: feedback_a_fixture_rewritten_by_a_prefix_matcher_must_reemit_the_record_through_its_formatter
# `cogneva-a2a-conformance-reading.sh` 的离线测试：三种判词各自注入。
#
# 判三件：
#   1. 全部等于期望 ⇒ conformant、退 0，且印出格数。
#   2. 一格漂了 ⇒ drifted、退 1，并且**点名那一格**（只说「不符合」等于没说）。
#   3. 进不去 Pod ⇒ unreadable、退 3；非环回地址 ⇒ 退 3 且根本不 exec。
# 另钉两件与「读数自证形状」有关的：名片的两种形状各错一次都要被点名；
# 本机 argv 里不许出现 `get secret`。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-a2a-conformance-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

tmp="$(mktemp -d)" || exit 1
trap 'rm -rf "$tmp"' EXIT

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
# 逐字子串用 `case` 判，不支 `printf | grep`（同 `host/cogneva-alert-mirror-reading.test.sh`
# 那一处的理由）：判词不该花第二个进程去回答「这段字节里有没有这句话」——那个进程没跑成时
# 拿回来的是「没跑成」，会被读成「没匹配上」，于是一条在场的话被读成不在。`*"$2"*` 与
# `grep -F` 同一语义，引用让 $2 里的通配符也按字面算。
ck_has() { case "$3" in *"$2"*) ok "$1" ;; *) printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2; fail=$((fail + 1)) ;; esac; }
ck_not() { case "$3" in *"$2"*) printf 'FAIL- %s\n        不该含：%s\n' "$1" "$2" >&2; fail=$((fail + 1)) ;; *) ok "$1" ;; esac; }

cat >"$tmp/kubectl" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >>"$tmp/argv.log"
case "\$*" in
  *"get secret"*) echo "the reading must not fetch a secret on this host" >&2; exit 9 ;;
  *exec*) [ -f "$tmp/exec_fail" ] && { echo "error: unable to upgrade connection" >&2; exit 1; }
          cat "$tmp/answer" ;;
  *) exit 1 ;;
esac
EOF
chmod +x "$tmp/kubectl"

CARD03='{"protocolVersion":"0.3","name":"cogneva","url":"http://127.0.0.1:8080/api/v1/protocol/a2a"}'
CARD10='{"name":"cogneva","supportedInterfaces":[{"protocolVersion":"1.0"},{"protocolVersion":"0.3"}]}'

# 一格：名字、HTTP、耗时、正文（耗时默认 0，只有专门测最慢那一格的用例才给值）
cell() { printf 'cell=%s http=%s took=%s body=%s\n' "$1" "$2" "${4:-0.000}" "$3"; }
err()  { printf '{"jsonrpc":"2.0","id":1,"error":{"code":%s,"message":"%s"}}' "$1" "$2"; }

answer_all_good() {
  {
    cell GetTask_missing_id   200 "$(err -32602 'missing id')"
    cell tasks_get_missing_id 200 "$(err -32602 'missing id')"
    cell push_config_method   200 "$(err -32004 'defined by A2A but not served here')"
    cell extended_card        200 "$(err -32004 'defined by A2A but not served here')"
    cell resubscribe_03       200 "$(err -32001 "no task 'x'")"
    cell resubscribe_empty_hdr 200 "$(err -32001 "no task 'x'")"
    cell unknown_method       200 "$(err -32601 'unknown method')"
    cell unserved_version_q   200 "$(err -32009 'not served; this endpoint speaks 0.3 and 1.0')"
    cell header_beats_query   200 "$(err -32001 'no task')"
    cell rpc_no_token         401 ""
    cell rpc_bad_token        401 ""
    cell stream_bad_json      400 '{"error":"invalid_request"}'
    cell card_v03             200 "$CARD03"
    cell card_v10             200 "$CARD10"
    cell card_unserved        400 '{"error":"version_not_supported"}'
  } >"$tmp/answer"
}

# 改写/删掉某一格：用 python 而不是 sed——行里既有 JSON 又有空格，
# sed 的替换串很容易把 `cell=NAME http=CODE body=` 的形状写错，
# 而形状一错，读数会被读成「这一格没了」或直接解析失败。
set_cell() { # 名字 HTTP 正文 [耗时]
  python3 - "$tmp/answer" "$1" "$2" "$3" "${4:-0.000}" <<'PYEOF'
import sys
path,name,http,body,took=sys.argv[1:6]
lines=[l for l in open(path).read().splitlines() if not l.startswith("cell=%s "%name)]
lines.append("cell=%s http=%s took=%s body=%s"%(name,http,took,body))
open(path,"w").write("\n".join(lines)+"\n")
PYEOF
}
drop_cell() {
  python3 - "$tmp/answer" "$1" <<'PYEOF'
import sys
path,name=sys.argv[1:3]
lines=[l for l in open(path).read().splitlines() if not l.startswith("cell=%s "%name)]
open(path,"w").write("\n".join(lines)+"\n")
PYEOF
}

run() {
  : >"$tmp/argv.log"
  out=$(COGNEVA_KUBECTL="$tmp/kubectl" COGNEVA_KUBECTL_SUDO=0 \
        COGNEVA_A2A_BASE="${BASE_OVERRIDE:-http://127.0.0.1:8080}" bash "$script" 2>&1)
  rc=$?
}

# 生产者契约那一档（聚合器每 60 秒跑一次 `--prometheus`）。它与 key=value 档
# 只有一处不同要紧：退 3 时**一个字都不能印**——聚合器按行拼正文，印了半行就是
# 一条会被 Prometheus 判 down 的坏抓取；而「没有样本」正是「读不到」该有的样子。
run_prom() {
  : >"$tmp/argv.log"
  out=$(COGNEVA_KUBECTL="$tmp/kubectl" COGNEVA_KUBECTL_SUDO=0 \
        COGNEVA_A2A_BASE="${BASE_OVERRIDE:-http://127.0.0.1:8080}" bash "$script" --prometheus 2>&1)
  rc=$?
}

# 1. 全对
answer_all_good
run
ck_rc  "第 1 格：全部符合 退 0" 0 "$rc"
ck_has "第 1 格：判词 conformant" "a2a_conformance_verdict=conformant" "$out"
ck_has "第 1 格：格数照印" "a2a_conformance_cells=15" "$out"

# 2. 一格漂了：resubscribe 回了 -32601 —— 判词必须点名它，并说清实得多少
set_cell resubscribe_03 200 "$(err -32601 'unknown method')"
run
ck_rc  "第 2 格：一格漂了 退 1" 1 "$rc"
ck_has "第 2 格：判词 drifted" "a2a_conformance_verdict=drifted" "$out"
ck_has "第 2 格：点名那一格与实得值" "resubscribe_03(got -32601, want -32001" "$out"
ck_not "第 2 格：没漂的格不点名" "unknown_method(got" "$out"

# 3. 1.0 名片又带上顶层 url
answer_all_good
set_cell card_v10 200 '{"name":"cogneva","url":"http://x/api/v1/protocol/a2a","supportedInterfaces":[{"protocolVersion":"1.0"},{"protocolVersion":"0.3"}]}'
run
ck_rc  "第 3 格：1.0 名片带 url 退 1" 1 "$rc"
ck_has "第 3 格：点名顶层 url" "card_v10(has top-level url)" "$out"

# 4. 0.3 名片丢了 url（对端拼不出调用地址）
answer_all_good
set_cell card_v03 200 '{"protocolVersion":"0.3","name":"cogneva"}'
run
ck_rc  "第 4 格：0.3 名片缺 url 退 1" 1 "$rc"
ck_has "第 4 格：点名缺 url" "card_v03(no top-level url)" "$out"

# 5. 少了一格：读数没跑完也必须是红，不能当成「那格没问题」
answer_all_good
drop_cell card_unserved
run
ck_rc  "第 5 格：少一格 退 1" 1 "$rc"
ck_has "第 5 格：点名缺席的格" "missing cells: card_unserved" "$out"

# 6. exec 进不去：退 3
answer_all_good
: >"$tmp/exec_fail"
run
ck_rc  "第 6 格：exec 失败 退 3" 3 "$rc"
ck_has "第 6 格：判词 unreadable" "a2a_conformance_verdict=unreadable" "$out"
rm -f "$tmp/exec_fail"

# 7. 非环回地址：退 3 且根本不 exec
BASE_OVERRIDE="https://cogneva.example" run
ck_rc  "第 7 格：非环回地址 退 3" 3 "$rc"
if [ -s "$tmp/argv.log" ]; then bad "第 7 格：非环回地址不该 exec"; else ok "第 7 格：非环回地址未 exec"; fi

# 8. 本机 argv 里没有取密钥
answer_all_good
run
if grep -q "get secret" "$tmp/argv.log"; then
  bad "第 8 格：argv 出现 get secret"
else
  ok "第 8 格：argv 不含 get secret"
fi

# 9. `--prometheus` 全对 ⇒ 退 0，分母与漂移数都印成可抓取的形状
answer_all_good
run_prom
ck_rc  "第 9 格：--prometheus 全对 退 0" 0 "$rc"
ck_has "第 9 格：格数照印成可抓取形状" "a2a_conformance_cells 15" "$out"
ck_has "第 9 格：漂移数印 0" "a2a_conformance_drift_cells 0" "$out"
ck_not "第 9 格：不另印 one-hot（同一事实只留一种形状）" "a2a_conformance_state" "$out"
ck_not "第 9 格：prometheus 档不印 key=value 判词" "a2a_conformance_verdict=" "$out"

# 10. `--prometheus` 一格漂了 ⇒ 退 1，漂移数跟着走，分母不变
answer_all_good
set_cell resubscribe_03 200 "$(err -32601 'unknown method')"
run_prom
ck_rc  "第 10 格：--prometheus 漂一格 退 1" 1 "$rc"
ck_has "第 10 格：漂移数照印" "a2a_conformance_drift_cells 1" "$out"
ck_has "第 10 格：分母不跟着动" "a2a_conformance_cells 15" "$out"

# 11. `--prometheus` 读不到 ⇒ 退 3 且**一个字都不印**（生产者契约第 2 条）
answer_all_good
: >"$tmp/exec_fail"
run_prom
ck_rc  "第 11 格：--prometheus 读不到 退 3" 3 "$rc"
if [ -z "$out" ]; then ok "第 11 格：读不到时一条序列都不印"; else
  printf 'FAIL- 第 11 格：读不到却印了东西：%s\n' "$out" >&2; fail=$((fail + 1)); fi
rm -f "$tmp/exec_fail"

# 12. 整趟超预算：少打的格在解析器眼里与「漂了」同形，必须先在 bash 这一侧拦住
answer_all_good
printf 'incomplete=1\n' >>"$tmp/answer"
run
ck_rc  "第 12 格：预算用完 退 3（不是 1）" 3 "$rc"
ck_has "第 12 格：判词 unreadable" "a2a_conformance_verdict=unreadable" "$out"
ck_not "第 12 格：不许报成 drifted" "a2a_conformance_verdict=drifted" "$out"
run_prom
ck_rc  "第 12 格：--prometheus 预算用完 退 3" 3 "$rc"
if [ -z "$out" ]; then ok "第 12 格：读不完时一条序列都不印"; else
  printf 'FAIL- 第 12 格：读不完却印了东西：%s\n' "$out" >&2; fail=$((fail + 1)); fi

# 13. 最慢那一格：取的是全场最大，不是最后一格、也不是第一格
answer_all_good
set_cell card_v03 200 "$CARD03" 0.400
set_cell stream_bad_json 400 '{"error":"invalid_request"}' 9.500
run
ck_rc  "第 13 格：慢不等于漂 退 0" 0 "$rc"
ck_has "第 13 格：最慢一格照印" "a2a_conformance_slowest_seconds=9.500" "$out"
run_prom
ck_has "第 13 格：--prometheus 印最慢一格" "a2a_conformance_slowest_seconds 9.500" "$out"

# 14. `--help` 只印头注：写死行号的写法在头注变长之后会把代码一起印出来
out=$(bash "$script" --help 2>&1); rc=$?
ck_rc  "第 14 格：--help 退 0" 0 "$rc"
ck_has "第 14 格：印得出用法" "用法：" "$out"
ck_not "第 14 格：不印进代码" "set -uo pipefail" "$out"

# 15. 夹具改写结构化记录只能走格式化口（`set_cell`／`drop_cell`）。
#     按前缀替换是 2026-10-23 三格同红的来源：替换串是手打的，`=` 与 `http=` 很容易漏掉，
#     形状一错读数要么直接解析失败、要么按位置取到空，而红的文案读起来像断言写错了——
#     照那句话去改断言，删掉的就是这几格唯一在判的东西。
#     反例普查：这份夹具里今天没有一处按前缀改写的替换。正例一侧同时断言两个格式化口还在，
#     否则一个根本没有 helper 的文件也会绿——「没人违规」与「没人能违规」在读数上同形。
a2a_self="${BASH_SOURCE[0]}"
prefix_rewrite='sed .*[\^]cell='
if grep -nE "$prefix_rewrite" "$a2a_self" >/dev/null; then
  bad "第 15 格：夹具里出现按前缀改写的替换——改写要走 set_cell／drop_cell"
else
  ok "第 15 格：夹具里没有按前缀改写 cell 行的替换"
fi
if grep -q '^set_cell()' "$a2a_self" && grep -q '^drop_cell()' "$a2a_self"; then
  ok "第 15 格：两个格式化口都还在"
else
  bad "第 15 格：set_cell／drop_cell 不在了——这一格绿的只是「没有改写」"
fi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
