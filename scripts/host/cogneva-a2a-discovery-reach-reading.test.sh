#!/usr/bin/env bash
# principle: feedback_a_discovery_entry_inside_the_business_auth_group_cannot_be_read_by_a_peer
# `cogneva-a2a-discovery-reach-reading.sh` 的离线测试：每个状态各自注入。
#
# 判的是**「对端能不能先拿到名片」这一格分得开**：
#   1. 名片 2xx、RPC 401 ⇒ interop-ready，退 0，proven_by_reading=1（先发现、再按名片鉴权）。
#   2. 名片 401           ⇒ discovery-closed，退 1，proven_by_reading=0（发现闭环是缺陷）。
#   3. 名片 2xx、RPC 2xx  ⇒ both-open，退 1（名片声明 jwt 而业务面不收）。
#   4. 名片 403           ⇒ 同样算 discovery-closed，退 1（403 也是「要凭据」那一族）。
#   5. 名片 404           ⇒ unexpected，退 1（不是「要凭据」，也不是「能用」）。
#   6. /health 非 200     ⇒ broken-service，退 1（服务本身挂了才是红）。
#   7. 状态码 000         ⇒ unreadable，退 3（连不上不是服务回的码）。
#   8. 选择器下没有 Pod   ⇒ unreadable，退 3。
#   9. exec 失败          ⇒ unreadable，退 3（读不到不算绿）。
#  10. 探针不许带凭据：整趟 argv 里不许出现 Authorization。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-a2a-discovery-reach-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

tmp="$(mktemp -d)" || exit 1
trap 'rm -rf "$tmp"' EXIT

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -30 >&2; fail=$((fail + 1)); fi; }
ck_not() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then
  printf 'FAIL- %s\n        不该含：%s\n' "$1" "$2" >&2; fail=$((fail + 1)); else ok "$1"; fi; }

# —— 假 kubectl：get pods 与 exec curl 各一处；每条 curl 的 argv 都记下来 ——
cat >"$tmp/kubectl" <<EOF
#!/usr/bin/env bash
printf '%s\n' "\$*" >>"$tmp/argv.log"
case "\$*" in
  *"get pods"*)
    [ -f "$tmp/no_pod" ] && { printf ''; exit 0; }
    printf '%s' "\${FAKE_POD:-cogneva-probe-abc}"
    ;;
  *"exec"*)
    [ -f "$tmp/exec_fail" ] && { echo "error: unable to upgrade connection" >&2; exit 1; }
    case "\$*" in
      *"-D -"*|*"-D"*)
        if [ -f "$tmp/no_cc" ]; then
          printf 'HTTP/1.1 200 OK\r\n\r\n'
        else
          printf 'HTTP/1.1 200 OK\r\nCache-Control: public, max-age=300\r\n\r\n'
        fi
        exit 0 ;;
    esac
    url="\${@: -1}"
    case "\$url" in
      */api/v1/protocol/a2a/agent-card) cat "$tmp/status_card" ;;
      */api/v1/protocol/a2a)            cat "$tmp/status_rpc" ;;
      */health)                          cat "$tmp/status_health" ;;
      *) echo "unknown url: \$url" >&2; exit 1 ;;
    esac
    ;;
  *) exit 1 ;;
esac
EOF
chmod +x "$tmp/kubectl"

set_status() { printf '%s' "$1" >"$tmp/status_$2"; }
run() { # → 全局 rc/out
  out=$(COGNEVA_KUBECTL="$tmp/kubectl" COGNEVA_KUBECTL_SUDO=0 bash "$script" 2>&1)
  rc=$?
}

# 基线：三条都放好，逐格覆盖
set_status 200 health; set_status 200 card; set_status 401 rpc
run
ck_rc  "第 1 格：名片 2xx ＋ RPC 401 退 0" 0 "$rc"
ck_has "第 1 格：判词 interop-ready" "a2a_reach_verdict=interop-ready" "$out"
ck_has "第 1 格：proven_by_reading=1" "proven_by_reading=1" "$out"
ck_has "第 1 格：印出探针 Pod" "a2a_probe_pod=cogneva-probe-abc" "$out"
ck_has "第 1 格：名片带短 TTL ⇒ cacheability=declared" "a2a_card_cacheability=declared" "$out"
ck_has "第 1 格：TTL 原值照印" "a2a_card_cache_control=public, max-age=300" "$out"

: >"$tmp/no_cc"
run
ck_rc  "第 1b 格：名片 2xx 但没有 TTL 仍退 0（性能退化不是发现闭环）" 0 "$rc"
ck_has "第 1b 格：判词仍 interop-ready" "a2a_reach_verdict=interop-ready" "$out"
ck_has "第 1b 格：cacheability=none" "a2a_card_cacheability=none" "$out"
rm -f "$tmp/no_cc"

set_status 401 card
run
ck_rc  "第 2 格：名片 401 退 1（发现闭环是缺陷）" 1 "$rc"
ck_has "第 2 格：判词 discovery-closed" "a2a_reach_verdict=discovery-closed" "$out"
ck_has "第 2 格：proven_by_reading=0（401 不证明互通）" "proven_by_reading=0" "$out"
ck_has "第 2 格：名片状态码照印" "a2a_card_status=401" "$out"

set_status 200 card; set_status 200 rpc
run
ck_rc  "第 3 格：名片与 RPC 都开 退 1（声明与实现不符）" 1 "$rc"
ck_has "第 3 格：判词 both-open" "a2a_reach_verdict=both-open" "$out"
ck_has "第 3 格：proven_by_reading=1" "proven_by_reading=1" "$out"

set_status 403 card; set_status 401 rpc
run
ck_rc  "第 4 格：名片 403 退 1" 1 "$rc"
ck_has "第 4 格：403 也算 discovery-closed" "a2a_reach_verdict=discovery-closed" "$out"

set_status 404 card
run
ck_rc  "第 5 格：名片 404 退 1" 1 "$rc"
ck_has "第 5 格：判词 unexpected" "a2a_reach_verdict=unexpected" "$out"
ck_has "第 5 格：proven_by_reading=0" "proven_by_reading=0" "$out"

set_status 200 card; set_status 500 health
run
ck_rc  "第 6 格：/health 500 退 1" 1 "$rc"
ck_has "第 6 格：判词 broken-service" "a2a_reach_verdict=broken-service" "$out"
ck_has "第 6 格：proven_by_reading=0" "proven_by_reading=0" "$out"

set_status 200 health; set_status 000 card
run
ck_rc  "第 7 格：状态码 000 退 3" 3 "$rc"
ck_has "第 7 格：判词 unreadable" "a2a_reach_verdict=unreadable" "$out"

: >"$tmp/no_pod"
run
ck_rc  "第 8 格：没有 Pod 退 3" 3 "$rc"
ck_has "第 8 格：判词 unreadable" "a2a_reach_verdict=unreadable" "$out"
rm -f "$tmp/no_pod"

: >"$tmp/exec_fail"
run
ck_rc  "第 9 格：exec 失败退 3" 3 "$rc"
ck_has "第 9 格：判词 unreadable" "a2a_reach_verdict=unreadable" "$out"
rm -f "$tmp/exec_fail"

# 第 10 格：整趟探针的 argv 里都不许出现 Authorization——这一格量的就是「零凭据」。
if [ -s "$tmp/argv.log" ] && ! grep -qi "authorization" "$tmp/argv.log"; then
  ok "第 10 格：探针 argv 里没有 Authorization"
else
  bad "第 10 格：探针 argv 里出现了 Authorization（或一次都没打）"
fi

# —— 生产者契约那一档（聚合器每 60 秒跑一次 `--prometheus`）——
# 它与 key=value 档只有一处不同要紧：退 3 时**一个字都不能印**——聚合器按行拼正文，
# 印了半行就是一条会被 Prometheus 判 down 的坏抓取；而「没有样本」正是「读不到」该有的样子。
run_prom() {
  : >"$tmp/argv.log"
  out=$(COGNEVA_KUBECTL="$tmp/kubectl" COGNEVA_KUBECTL_SUDO=0 bash "$script" --prometheus 2>&1)
  rc=$?
}

# 11. 互通 ⇒ 判词 0，三条探针各印一条，名片可缓存窗口是独立的数
set_status 200 health; set_status 200 card; set_status 401 rpc
run_prom
ck_rc  "第 11 格：--prometheus 互通 退 0" 0 "$rc"
ck_has "第 11 格：判词 0" "a2a_reach_defect 0" "$out"
ck_has "第 11 格：health 探针照印" 'a2a_reach_http_status{probe="health"} 200' "$out"
ck_has "第 11 格：card 探针照印" 'a2a_reach_http_status{probe="card"} 200' "$out"
ck_has "第 11 格：rpc 探针照印" 'a2a_reach_http_status{probe="rpc"} 401' "$out"
ck_has "第 11 格：可缓存窗口单独成一条" "a2a_reach_card_cacheable 1" "$out"
ck_not "第 11 格：prometheus 档不印 key=value 判词" "a2a_reach_verdict=" "$out"
ck_not "第 11 格：prometheus 档不印 key=value 状态码" "a2a_card_status=" "$out"

# 12. 发现闭环 ⇒ 判词 1；名片不是 2xx 就没有可缓存窗口那一条（缺席，不用 0 冒充）
set_status 401 card
run_prom
ck_rc  "第 12 格：--prometheus 发现闭环 退 1" 1 "$rc"
ck_has "第 12 格：判词 1" "a2a_reach_defect 1" "$out"
ck_has "第 12 格：名片那一条照印 401" 'a2a_reach_http_status{probe="card"} 401' "$out"
ck_not "第 12 格：名片非 2xx 时不印可缓存窗口" "a2a_reach_card_cacheable" "$out"

# 13. 服务挂了 ⇒ 只量得到 health，另外两条探针根本没打（缺席 ≠ 0）
set_status 500 health
run_prom
ck_rc  "第 13 格：--prometheus 服务挂了 退 1" 1 "$rc"
ck_has "第 13 格：判词 1" "a2a_reach_defect 1" "$out"
ck_has "第 13 格：health 照印 500" 'a2a_reach_http_status{probe="health"} 500' "$out"
ck_not "第 13 格：没打的 card 探针不印" 'probe="card"' "$out"
ck_not "第 13 格：没打的 rpc 探针不印" 'probe="rpc"' "$out"

# 14. 读不到 ⇒ 退 3 且**一个字都不印**（生产者契约第 2 条）
set_status 200 health; set_status 200 card; set_status 401 rpc
: >"$tmp/exec_fail"
run_prom
ck_rc  "第 14 格：--prometheus 读不到 退 3" 3 "$rc"
if [ -z "$out" ]; then ok "第 14 格：读不到时一条序列都不印"; else
  printf 'FAIL- 第 14 格：读不到却印了东西：%s\n' "$out" >&2; fail=$((fail + 1)); fi
rm -f "$tmp/exec_fail"

# 15. `--help` 只印头注：写死行号的写法在头注变长之后会把代码一起印出来
out=$(bash "$script" --help 2>&1); rc=$?
ck_rc  "第 15 格：--help 退 0" 0 "$rc"
ck_has "第 15 格：印得出用法" "用法：" "$out"
ck_not "第 15 格：不印进代码" "set -uo pipefail" "$out"

printf '\n%s passed, %s failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
