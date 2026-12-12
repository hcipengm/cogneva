#!/usr/bin/env bash
# 落地证据：这个 rev 的 CI 结论，以及 self-hosted lane 在该 rev 上的最近一拍。
#
# 为什么不再整跑：2026-12-12 起，编译与脚本格的权威在 GitHub（Format/Clippy/Test/
# Coverage、Entry Scripts 的 local+ci、Test job 里的 platform 两格），self-hosted 两格
# 在执行器宿主的 timer 上。带内落地（land-batch）若再整跑一遍，就是把同一读数买两次，
# 并把落地窗口拖长。落地要回答的是另一个问题：**这个 rev 在上游判过没有、判成什么**。
#
# 判据（触发条件 + 判据，来自三方评审的 D1 立场与属主的「带内也走这个流程」）：
#   - CI：该 rev（完整 SHA）的 `CI` run 存在且 conclusion=success；否则红（failure）或
#     未判（没有 run / 查不到）。
#   - self-hosted：最近一拍的 rev == 该 rev 且 verdict=ok；缺席或 rev 不匹配记未判。
#   - **缺席不是绿**：任何一项读不到，退出码 2，落地停在证据这一步，不往前推。
#
# 用法：verify-landing-evidence.sh <rev>
# 环境缝（只给测试/网关用）：
#   COGNEVA_CI_REPO          owner/name（默认从 origin 的 GitHub URL 解析）
#   COGNEVA_CI_API_BASE      API 基址（默认 https://api.github.com）
#   COGNEVA_CI_JSON_FILE     直接读一份 runs 列表 JSON（测试缝；不联网）
#   COGNEVA_SELFHOSTED_READING  直接读一份 "rev<TAB>verdict<TAB>at" 文本（测试/宿主缝）
#   COGNEVA_KUBECTL          kubectl 命令（默认 kubectl；用于读 ConfigMap）
set -uo pipefail

rev="${1:-}"
[ -n "${rev}" ] || { echo "usage: verify-landing-evidence.sh <rev>" >&2; exit 2; }
# 只接受完整 SHA：短哈希在 runs 列表里对不上，会被读成「没有 run」。
case "${rev}" in
    [0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f][0-9a-f]) ;;
    *) echo "verify-landing-evidence: ${rev} 不是完整 SHA（40 位）——短哈希会把「没有 run」读成未判" >&2; exit 2 ;;
esac

repo="${COGNEVA_CI_REPO:-}"
if [ -z "${repo}" ]; then
    url="$(git remote get-url origin 2>/dev/null || true)"
    repo="$(printf '%s' "${url}" | sed -n 's#.*github\.com[:/]\([^/]*/[^/. ]*\)\(\.git\)\?$#\1#p')"
fi
[ -n "${repo}" ] || { echo "verify-landing-evidence: 解析不出 GitHub owner/name（设 COGNEVA_CI_REPO）" >&2; exit 2; }

api_base="${COGNEVA_CI_API_BASE:-https://api.github.com}"

ci_json=""
if [ -n "${COGNEVA_CI_JSON_FILE:-}" ]; then
    [ -f "${COGNEVA_CI_JSON_FILE}" ] || { echo "verify-landing-evidence: 读不到 CI JSON 夹具 ${COGNEVA_CI_JSON_FILE}" >&2; exit 2; }
    ci_json="$(cat "${COGNEVA_CI_JSON_FILE}")"
else
    url="${api_base}/repos/${repo}/actions/runs?head_sha=${rev}&per_page=50"
    if ! ci_json="$(curl -fsS --max-time 20 "${url}" 2>/dev/null)"; then
        echo "verify-landing-evidence: CI 结论读不到（${url}）——未判，不记绿" >&2
        exit 2
    fi
fi

# 找这个 rev 的 `CI` run：head_sha 必须逐字相等，名字必须是 CI（pages 那条 run 不算）。
ci_state="$(
    printf '%s' "${ci_json}" | python3 -c '
import json, sys
rev = sys.argv[1]
try:
    d = json.load(sys.stdin)
except Exception:
    print("unreadable"); raise SystemExit
runs = [r for r in d.get("workflow_runs", []) if r.get("head_sha") == rev]
ci = [r for r in runs if r.get("name") == "CI"]
if not ci:
    print("none"); raise SystemExit
r = ci[0]
st, concl = r.get("status"), r.get("conclusion")
print(concl if st == "completed" else "in_progress")
' "${rev}"
)"
case "${ci_state}" in
    success) ;;
    none|unreadable|in_progress|"")
        echo "verify-landing-evidence: ${rev} 的 CI 结论是「${ci_state}」——未判，不记绿" >&2
        exit 2
        ;;
    *)
        echo "verify-landing-evidence: ${rev} 的 CI 结论是「${ci_state}」——红，落地停在这里" >&2
        exit 1
        ;;
esac

# self-hosted lane 的最近一拍：优先读显式文件（宿主/测试缝），否则读集群里的
# ConfigMap `cogneva-selfhosted-lane`（timer 发布；data: rev/verdict/at）。
sh_line=""
if [ -n "${COGNEVA_SELFHOSTED_READING:-}" ]; then
    [ -f "${COGNEVA_SELFHOSTED_READING}" ] || { echo "verify-landing-evidence: 读不到 self-hosted 读数 ${COGNEVA_SELFHOSTED_READING}" >&2; exit 2; }
    sh_line="$(head -n1 "${COGNEVA_SELFHOSTED_READING}")"
else
    kubectl="${COGNEVA_KUBECTL:-kubectl}"
    if ! sh_line="$("${kubectl}" -n cogneva get configmap cogneva-selfhosted-lane \
            -o jsonpath='{.data.rev}{"\t"}{.data.verdict}{"\t"}{.data.at}' 2>/dev/null)"; then
        echo "verify-landing-evidence: self-hosted lane 的读数读不到（ConfigMap cogneva-selfhosted-lane）——未判，不记绿" >&2
        exit 2
    fi
fi
sh_rev="$(printf '%s' "${sh_line}" | cut -f1)"
sh_verdict="$(printf '%s' "${sh_line}" | cut -f2)"
sh_at="$(printf '%s' "${sh_line}" | cut -f3)"
if [ "${sh_rev}" != "${rev}" ]; then
    echo "verify-landing-evidence: self-hosted 最近一拍是 rev ${sh_rev:-<空>}（${sh_at:-?}），不是 ${rev}——未判，不记绿" >&2
    exit 2
fi
if [ "${sh_verdict}" != "ok" ]; then
    echo "verify-landing-evidence: self-hosted 在 ${rev} 上是「${sh_verdict:-<空>}」（${sh_at:-?}）——红，落地停在这里" >&2
    exit 1
fi

printf 'verify-landing-evidence: %s CI=success self-hosted=ok@%s\n' "${rev}" "${sh_at:-?}"
exit 0
