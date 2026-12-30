#!/usr/bin/env bash
# 落地证据：这个 rev 的 CI 结论，以及带内直接在现网集群跑声明为 cluster/self-hosted lane 的格。
#
# 为什么不再整跑：2026-12-12 起，编译与脚本格的权威在 GitHub（Format/Clippy/Test/
# Coverage、Entry Scripts 的 static+services、Test job 里的 binary 两格），cluster 格
# 由带内落地自己跑。带内落地若再整跑一遍，就是把同一读数买两次，
# 并把落地窗口拖长。落地要回答的是另一个问题：**这个 rev 在上游判过没有、判成什么**。
#
# 判据（触发条件 + 判据，来自三方评审的 D1 立场与属主的「带内也走这个流程」）：
#   - CI：该 rev（完整 SHA）的 `CI` run 存在且 conclusion=success；否则红（failure）或
#     未判（没有 run / 查不到）。
#   - self-hosted：**带内落地本身就在现网集群里，带内自己就是这条 lane 的执行器**——
#     在目标 rev 的树里按 `deploy/scripts/tests/*.test.sh` 头部 `# lane: cluster` 或
#     `# lane: self-hosted` 自动发现要跑的格，不等宿主 timer 的第二份读数。任何一格
#     未判（exit 2/4）记未判，任何一格红记红；一格都没发现也记未判（不把缺席当绿）。
#   - **缺席不是绿**：任何一项读不到或未判，退出码 2，落地停在证据这一步，不往前推。
#
# 用法：verify-landing-evidence.sh <rev>
# 环境缝（只给测试/网关用）：
#   COGNEVA_CI_REPO          owner/name（默认从本地包的 GitHub/Gitee remote URL 解析）
#   COGNEVA_CI_API_BASE      API 基址（默认复用已配置的 COGNEVA_GITHUB_API_BASE，否则 https://api.github.com）
#   COGNEVA_CI_JSON_FILE     直接读一份 runs 列表 JSON（测试缝；不联网）
#   COGNEVA_SELFHOSTED_CELLS 显式覆盖 self-hosted 格路径（测试缝；默认按格自己的 `# lane:` 头发现）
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
    while IFS= read -r remote; do
        [ -n "${remote}" ] || continue
        url="$(git remote get-url "${remote}" 2>/dev/null || true)"
        repo="$(printf '%s' "${url}" | sed -n 's#.*\(github\.com\|gitee\.com\)[:/]\([^/]*/[^/. ]*\)\(\.git\)\?$#\2#p')"
        [ -n "${repo}" ] && break
    done < <(git remote 2>/dev/null || true)
fi
[ -n "${repo}" ] || { echo "verify-landing-evidence: 解析不出 GitHub owner/name（设 COGNEVA_CI_REPO）" >&2; exit 2; }

# In-cluster callers reach GitHub through the security gateway (the base carries
# its path prefix), which carries an authenticated token.  Prefer the explicit
# CI base seam, then the gateway base, so a deployer poll does not spend the
# shared unauthenticated 60/h quota and turn a green revision into Unjudged.
api_base="${COGNEVA_CI_API_BASE:-${COGNEVA_GITHUB_API_BASE:-https://api.github.com}}"
api_base="${api_base%/}"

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

# self-hosted lane：带内落地跑在现网集群里，自己就是这条 lane 的执行器——从目标 rev 的
# 测试树里按格自己的 `# lane:` 头发现并直接跑，不等宿主 timer 的第二份读数。
# 0=绿；1=红；其它（2/4）记未判——缺席不是绿。
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
# The cells inspect the tree they run in (tracked identity strings and the
# quota the rendered manifests need). The deployer workspace can be ahead of or
# behind the revision being judged, so run the discovered cells from a detached
# worktree of that exact revision; an explicit cell override still runs as-is.
cell_root="${root}"
rev_tree=""
if [ -z "${COGNEVA_SELFHOSTED_CELLS:-}" ] \
    && git -C "${root}" rev-parse --verify --quiet "${rev}^{commit}" >/dev/null 2>&1; then
    rev_tree="$(mktemp -d)"
    if git -C "${root}" worktree add --detach --quiet "${rev_tree}" "${rev}" >/dev/null 2>&1; then
        cell_root="${rev_tree}"
        trap 'git -C "'"${root}"'" worktree remove --force "'"${rev_tree}"'" >/dev/null 2>&1 || rm -rf "'"${rev_tree}"'"' EXIT
    else
        rm -rf "${rev_tree}"
        rev_tree=""
    fi
fi
sh_cells=()
if [ -n "${COGNEVA_SELFHOSTED_CELLS:-}" ]; then
    read -r -a sh_cells <<< "${COGNEVA_SELFHOSTED_CELLS}"
else
    for cell in "${cell_root}"/deploy/scripts/tests/*.test.sh; do
        [ -f "${cell}" ] || continue
        lane="$(sed -n '1,20p' "${cell}" | sed -n 's/^# lane:[[:space:]]*\([a-z][a-z-]*\).*/\1/p' | head -n 1)"
        case "${lane}" in
            cluster|self-hosted) sh_cells+=("${cell}") ;;
        esac
    done
fi
if [ "${#sh_cells[@]}" -eq 0 ]; then
    echo "verify-landing-evidence: 没有发现 # lane: cluster/self-hosted 的 self-hosted 格——未判，不记绿" >&2
    exit 2
fi
sh_red=""
sh_unjudged=""
for cell in "${sh_cells[@]}"; do
    log="$(mktemp)"
    rc=0
    bash "${cell}" >"${log}" 2>&1 || rc=$?
    case "${rc}" in
        0) ;;
        1) sh_red+="${cell} "; tail -n 3 "${log}" >&2 ;;
        *) sh_unjudged+="${cell}(rc=${rc}) " ;;
    esac
    rm -f "${log}"
done
if [ -n "${sh_red}" ]; then
    echo "verify-landing-evidence: self-hosted 红：${sh_red}——落地停在这里" >&2
    exit 1
fi
if [ -n "${sh_unjudged}" ]; then
    echo "verify-landing-evidence: self-hosted 未判：${sh_unjudged}——不记绿" >&2
    exit 2
fi

printf 'verify-landing-evidence: %s CI=success self-hosted=ok\n' "${rev}"
exit 0
