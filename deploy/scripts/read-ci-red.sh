#!/usr/bin/env bash
# reads: .github/workflows/ci.yml subject
# 读远端 CI 的红：指定 rev 的运行、失败的 job 与失败的那一步，外加失败步骤日志的尾巴。
# 它读的是 `.github/workflows/ci.yml` 在 GitHub 上的运行记录（经安全网关代理），不是本地文件。
#
# 为什么要有它：重的验证都在远端 CI（Windows／macOS／真 promtool／整门），本地不重复；
# 但红了要**无损地拿回本地**再修。集群里那把 GitHub token 只在安全网关里，客户端不该持有
# 第二份，所以两条腿都走同一个 `/github/...` 代理：
#   * 带外（宿主上有 kubectl）：exec 进网关 Pod，curl 它自己的 `127.0.0.1:8081/github/...`；
#   * 带内（集群里零凭证的智能体）：同一台服务的 `http://<gateway>:8081/github/...`，
#     用 `COGNEVA_CI_BASE` 指向它。
# 两条腿读的是同一个代理、同一把 token、同一份 GitHub 响应。
#
# 用法：read-ci-red.sh <rev> [--repo owner/name] [--log-lines N]
# 退出码：0 这条 rev 没有红；1 有红（已逐条印出）；3 读不到（没有 rev、代理不通、形状不认识）。
set -uo pipefail

REV="${1:-}"
[ -n "$REV" ] || { echo "usage: read-ci-red.sh <rev> [--repo owner/name] [--log-lines N]" >&2; exit 3; }
shift
REPO="${COGNEVA_CI_REPO:-hcipengm/cogneva}"
LOG_LINES="${COGNEVA_CI_LOG_LINES:-15}"
API_TIMEOUT_SECS="${COGNEVA_CI_API_TIMEOUT:-30}"
LOG_TIMEOUT_SECS="${COGNEVA_CI_LOG_TIMEOUT:-60}"
# not-a-bound: 端口转发就绪的轮询节拍，不结束任何活；它只决定等多久看一次
POLL_SECS="${COGNEVA_CI_POLL_SECS:-0.2}"
while [ "$#" -gt 0 ]; do
    case "$1" in
        --repo) REPO="${2:?--repo needs a value}"; shift 2 ;;
        --log-lines) LOG_LINES="${2:?--log-lines needs a value}"; shift 2 ;;
        *) echo "read-ci-red: 不认识的参数 $1" >&2; exit 3 ;;
    esac
done

NS="${COGNEVA_NS:-cogneva}"
KUBECTL="${COGNEVA_KUBECTL:-sudo -n kubectl}"

# 只有一条路：打安全网关的 `/github/...` 代理（token 只在那里）。带内直接用服务的 DNS
# （`COGNEVA_CI_BASE=http://cogneva-security-gateway:8081`）；带外把同一个地址用一条
# 端口转发接到本机——桥的是地址，不是第二种读法。转发失败就说“没读到”，不当成没有红。
BASE="${COGNEVA_CI_BASE:-}"
if [ -z "$BASE" ]; then
    pf_log="$(mktemp)"
    # shellcheck disable=SC2086
    $KUBECTL -n "$NS" port-forward svc/cogneva-security-gateway :8081 >"$pf_log" 2>&1 &
    pf_pid=$!
    trap 'kill "$pf_pid" 2>/dev/null; rm -f "$pf_log"' EXIT
    local_port=""
    for _ in $(seq 1 50); do
        local_port="$(sed -n 's/.*127\.0\.0\.1:\([0-9][0-9]*\) -> 8081.*/\1/p' "$pf_log" | head -1)"
        [ -n "$local_port" ] && break
        kill -0 "$pf_pid" 2>/dev/null || break
        sleep "$POLL_SECS"
    done
    if [ -z "$local_port" ]; then
        echo "read-ci-red: 网关的端口转发没起来——这一跑没读到，不是没有红" >&2
        exit 3
    fi
    BASE="http://127.0.0.1:${local_port}"
fi

fetch() { # <path under /github> [follow]
    local path="$1" follow="${2:-}"
    if [ "$follow" = follow ]; then
        curl -sSLf --max-time "$LOG_TIMEOUT_SECS" -H 'Accept: application/vnd.github+json' "${BASE}$path" 2>/dev/null
    else
        curl -sS --max-time "$API_TIMEOUT_SECS" -H 'Accept: application/vnd.github+json' "${BASE}$path" 2>/dev/null
    fi
}

# API 的 head_sha 过滤要完整 40 位。短 sha 先在本机仓里解析成全文；解析不出来（带内没有
# 检出）就退回最近 30 个运行按前缀筛——不能退回最近 100 个：实测 2026-11-30 本机经网关代理读 100 个运行约 1.1 MB、30 秒超时。
FULL="$(git -C "${COGNEVA_CI_REPO_DIR:-.}" rev-parse --verify --quiet "${REV}^{commit}" 2>/dev/null || true)"
case "$REV" in
    *[!0-9a-f]*) ;;
    ????????????????????????????????????????) FULL="$REV" ;;
esac
if [ -n "$FULL" ]; then
    runs="$(fetch "/github/repos/$REPO/actions/runs?head_sha=$FULL&per_page=5")" || {
        echo "read-ci-red: 代理不通（$REPO@$REV）——这一跑没读到，不是没有红" >&2
        exit 3
    }
else
    runs="$(fetch "/github/repos/$REPO/actions/runs?per_page=30")" || {
        echo "read-ci-red: 代理不通（$REPO@$REV）——这一跑没读到，不是没有红" >&2
        exit 3
    }
fi
[ -n "$runs" ] || { echo "read-ci-red: 代理回了空——没读到，不是没有红" >&2; exit 3; }

# 第一步只读运行列表：没有失败的运行就直接说没有红；有就把它下面的 job 拉下来逐条印。
run_id="$(printf '%s' "$runs" | python3 -c '
import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(3)
rev = sys.argv[1]
matching = [r for r in (d.get("workflow_runs") or []) if (r.get("head_sha") or "").startswith(rev)]
if not matching:
    print("NORUN"); sys.exit(0)
failed = [r for r in matching if r.get("conclusion") == "failure"]
if not failed:
    pending = [r for r in matching if r.get("status") != "completed"]
    print("PENDING" if pending else "NONE"); sys.exit(0)
r = failed[0]
print("%s\t%s\t%s" % (r.get("id"), r.get("name", ""), r.get("conclusion")))
' "$REV" 2>/dev/null)" || run_id=""
case "$run_id" in
    NORUN) echo "read-ci-red: $REPO 上没有 $REV 的运行——没读到，不是没有红" >&2; exit 3 ;;
    NONE) echo "read-ci-red: $REV 的已结束运行没有失败的"; exit 0 ;;
    PENDING) echo "read-ci-red: $REV 还有运行没结束——没结论，不是绿" >&2; exit 3 ;;
    "") echo "read-ci-red: 运行列表读不成（形状不认识）——没读到，不是没有红" >&2; exit 3 ;;
esac
IFS=$'\t' read -r id name _ <<<"$run_id"
echo "run $id $name :: failure"

jobs="$(fetch "/github/repos/$REPO/actions/runs/$id/jobs?per_page=100")"
rows="$(printf '%s' "$jobs" | python3 -c '
import json, sys
try:
    d = json.load(sys.stdin)
except Exception:
    sys.exit(3)
for j in d.get("jobs", []):
    if j.get("conclusion") in ("success", "skipped", None):
        continue
    print("job\t%s\t%s\t%s" % (j.get("id"), j.get("name"), j.get("conclusion")))
    for s in j.get("steps", []):
        if s.get("conclusion") in ("success", "skipped", None):
            continue
        print("step\t%s\t%s\t%s" % (j.get("id"), s.get("name"), s.get("conclusion")))
' 2>/dev/null)"; prc=$?
if [ "$prc" -ne 0 ]; then
    echo "read-ci-red: job 列表读不成（形状不认识）——没读到，不是没有红" >&2
    exit 3
fi
[ -n "$rows" ] || { echo "run $id 判 failure，但 job 列表里没有失败的 job——形状对不上，不当成没有红" >&2; exit 3; }
printf '%s\n' "$rows"
failed_jobs="$(printf '%s\n' "$rows" | awk -F'\t' '$1=="job"{print $2}')"

# 日志尾巴：每个失败 job 取一次；取不到只印一行，不把「日志没取到」读成「步骤通过」。
if [ "${LOG_LINES}" -gt 0 ] 2>/dev/null; then
    while IFS= read -r job; do
        [ -n "$job" ] || continue
        log="$(fetch "/github/repos/$REPO/actions/jobs/$job/logs" follow)" || log=""
        if [ -z "$log" ]; then
            echo "log job=$job 没取到（重定向或权限）；不当作这一 job 通过"
            continue
        fi
        echo "log job=$job tail=$LOG_LINES"
        printf '%s\n' "$log" | tail -n "$LOG_LINES" | sed 's/^/  /'
    done <<<"$failed_jobs"
fi
exit 1
