#!/usr/bin/env bash
# lane: static
# deps: none
# 带内落地的证据步：CI 在该 rev 的结论 + 按 `# lane:` 头发现的 cluster/self-hosted 格（带内自己就是集群里的执行器）。
# 夹具替掉联网与真实集群：CI 是一份 runs JSON，self-hosted 是几个只回退出码的脚本。
# 判的是「缺席不是绿」与「绿/红/未判分开」这两件事。
set -uo pipefail
# 夹具会建临时仓。外层带 GIT_DIR / GIT_WORK_TREE / GIT_INDEX_FILE 拉起时，git 会把
# 这些临时命令写进调用方那棵树；清掉环境，只让夹具写自己的临时仓。
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_COMMON_DIR COGNEVA_COMMIT_INDEX

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="${here}/../../..//scripts/hooks/verify-landing-evidence.sh"
[ -f "${script}" ] || script="${here}/../../../scripts/hooks/verify-landing-evidence.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "${tmp}"' EXIT

rev=0123456789abcdef0123456789abcdef01234567

runs_json() { # <success|failure|in_progress|none>
    local c="$1"
    case "${c}" in
    none)
        printf '{"workflow_runs":[]}\n'
        ;;
    *)
        local status=completed concl="\"${c}\""
        [ "${c}" = in_progress ] && { status=in_progress; concl=null; }
        printf '{"workflow_runs":[{"name":"CI","head_sha":"%s","status":"%s","conclusion":%s}]}\n' \
            "${rev}" "${status}" "${concl}"
        ;;
    esac
}

mk_cell() { # <文件名> <退出码>
    printf '#!/usr/bin/env bash\nexit %s\n' "$2" >"${tmp}/$1"
}

run() { # <ci-mode> <self-hosted 退出码> <rev-arg>
    local mode="$1" cell_rc="$2" arg="$3"
    runs_json "${mode}" >"${tmp}/runs.json"
    mk_cell cell.test.sh "${cell_rc}"
    COGNEVA_CI_REPO=acme/repo \
    COGNEVA_CI_JSON_FILE="${tmp}/runs.json" \
    COGNEVA_SELFHOSTED_CELLS="${tmp}/cell.test.sh" \
        bash "${script}" "${arg}"
}

# 1. CI success + self-hosted 绿 -> 0。
out="$(run success 0 "${rev}")" || fail "双绿被拒：${out}"
printf '%s' "${out}" | grep -q "CI=success self-hosted=ok" || fail "双绿没有印出判词：${out}"

# 2. CI failure -> 1（判了，红了）。
run failure 0 "${rev}" >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 1 ] || fail "CI failure 的退出码是 ${rc}，不是 1"

# 3. CI in_progress -> 2（未判，不记绿）。
run in_progress 0 "${rev}" >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 2 ] || fail "CI in_progress 的退出码是 ${rc}，不是 2"

# 4. 没有该 rev 的 CI run -> 2。
run none 0 "${rev}" >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 2 ] || fail "没有 CI run 的退出码是 ${rc}，不是 2"

# 5. self-hosted 红 -> 1。
run success 1 "${rev}" >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 1 ] || fail "self-hosted 红的退出码是 ${rc}，不是 1"

# 6. self-hosted 未判（退 4 或 2）-> 2（缺席不是绿）。
run success 4 "${rev}" >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 2 ] || fail "self-hosted 未判的退出码是 ${rc}，不是 2"

# 7. 短 SHA -> 2，并点名。
out="$(run success 0 "${rev:0:9}" 2>&1)"; rc=$?
[ "${rc}" -eq 2 ] || fail "短 SHA 的退出码是 ${rc}，不是 2"
printf '%s' "${out}" | grep -q "不是完整 SHA" || fail "短 SHA 没有被点名：${out}"

# 8. COGNEVA_CI_REPO 缺席时从本地 remote 解析 owner/name（Gitee 镜像同样可用）。
git init -q "${tmp}/repo"
git -C "${tmp}/repo" remote add origin https://gitee.com/acme/repo.git
runs_json success >"${tmp}/runs.json"
mk_cell cell.test.sh 0
out="$(cd "${tmp}/repo" && env -u COGNEVA_CI_REPO \
    COGNEVA_CI_JSON_FILE="${tmp}/runs.json" \
    COGNEVA_SELFHOSTED_CELLS="${tmp}/cell.test.sh" \
    bash "${script}" "${rev}" 2>&1)" || fail "Gitee remote 解析失败：${out}"
printf '%s' "${out}" | grep -q "CI=success self-hosted=ok" || fail "Gitee remote 没有判绿：${out}"

# 9. self-hosted 默认格在目标 rev 的树里跑：工作树 HEAD 是另一版时仍按 rev 判。
repo9="${tmp}/revrepo"
mkdir -p "${repo9}/scripts/hooks" "${repo9}/deploy/scripts/tests"
cp "${script}" "${repo9}/scripts/hooks/verify-landing-evidence.sh"
git init -q "${repo9}"
git -C "${repo9}" config user.email test@example.invalid
git -C "${repo9}" config user.name test
mk_good_cells() {
    printf '#!/usr/bin/env bash\n# lane: cluster\nexit 0\n' >"${repo9}/deploy/scripts/tests/no-measured-environment-identities.test.sh"
    printf '#!/usr/bin/env bash\n# lane: cluster\nexit 0\n' >"${repo9}/deploy/scripts/tests/quota_holds_the_adaptive_steady_state.test.sh"
}
mk_bad_cells() {
    printf '#!/usr/bin/env bash\n# lane: cluster\nexit 1\n' >"${repo9}/deploy/scripts/tests/no-measured-environment-identities.test.sh"
    printf '#!/usr/bin/env bash\n# lane: cluster\nexit 1\n' >"${repo9}/deploy/scripts/tests/quota_holds_the_adaptive_steady_state.test.sh"
}
mk_good_cells
git -C "${repo9}" add .
git -C "${repo9}" commit -qm "rev with green cells"
rev_good="$(git -C "${repo9}" rev-parse HEAD)"
mk_bad_cells
git -C "${repo9}" commit -qam "rev with red cells"
printf '{"workflow_runs":[{"name":"CI","head_sha":"%s","status":"completed","conclusion":"success"}]}\n' \
    "${rev_good}" >"${tmp}/runs9.json"
out="$(cd "${repo9}" && env -u COGNEVA_SELFHOSTED_CELLS \
    COGNEVA_CI_REPO=acme/repo \
    COGNEVA_CI_JSON_FILE="${tmp}/runs9.json" \
    bash "${repo9}/scripts/hooks/verify-landing-evidence.sh" "${rev_good}" 2>&1)" \
    || fail "目标 rev 的工作树判据失败：${out}"
printf '%s' "${out}" | grep -q "CI=success self-hosted=ok" || fail "目标 rev 没有判绿：${out}"

# 10. 未显式给 CI_API_BASE 时复用带认证的网关基址（COGNEVA_GITHUB_API_BASE），
#     不再直连共享出口会被限流的 api.github.com。
out="$(env -u COGNEVA_CI_API_BASE \
    COGNEVA_GITHUB_API_BASE="http://127.0.0.1:9/github/" \
    COGNEVA_CI_REPO=acme/repo \
    COGNEVA_SELFHOSTED_CELLS="${tmp}/cell.test.sh" \
    bash "${script}" "${rev}" 2>&1)"; rc=$?
[ "${rc}" -eq 2 ] || fail "网关基址连不上时应为未判 2，实际 ${rc}：${out}"
printf '%s' "${out}" | grep -q "CI 结论读不到（http://127.0.0.1:9/github/repos/acme/repo/actions/runs" \
    || fail "没有把网关基址当作 CI API 基址：${out}"

# 11. self-hosted 格按目标 rev 的树里各自的 `# lane:` 头发现：新增的 cluster 格自动
#     进入判词，`self-hosted` 写法同样识别，非 cluster/self-hosted 格不被拿来充数。
repo11="${tmp}/discorepo"
mkdir -p "${repo11}/scripts/hooks" "${repo11}/deploy/scripts/tests"
cp "${script}" "${repo11}/scripts/hooks/verify-landing-evidence.sh"
git init -q "${repo11}"
git -C "${repo11}" config user.email test@example.invalid
git -C "${repo11}" config user.name test
printf '#!/usr/bin/env bash\n# lane: static\nexit 1\n' >"${repo11}/deploy/scripts/tests/static-red.test.sh"
printf '#!/usr/bin/env bash\n# lane: cluster\nexit 0\n' >"${repo11}/deploy/scripts/tests/cluster-green.test.sh"
git -C "${repo11}" add .
git -C "${repo11}" commit -qm "cluster cell"
rev11="$(git -C "${repo11}" rev-parse HEAD)"
printf '{"workflow_runs":[{"name":"CI","head_sha":"%s","status":"completed","conclusion":"success"}]}\n' \
    "${rev11}" >"${tmp}/runs11.json"
out="$(cd "${repo11}" && env -u COGNEVA_SELFHOSTED_CELLS \
    COGNEVA_CI_REPO=acme/repo \
    COGNEVA_CI_JSON_FILE="${tmp}/runs11.json" \
    bash "${repo11}/scripts/hooks/verify-landing-evidence.sh" "${rev11}" 2>&1)" \
    || fail "新增 cluster 格没有被自动发现为绿：${out}"
printf '%s' "${out}" | grep -q "CI=success self-hosted=ok" || fail "新增 cluster 格没有判绿：${out}"
printf '#!/usr/bin/env bash\n# lane: self-hosted\nexit 1\n' >"${repo11}/deploy/scripts/tests/self-hosted-red.test.sh"
git -C "${repo11}" add deploy/scripts/tests/self-hosted-red.test.sh
git -C "${repo11}" commit -qm "self-hosted red cell"
rev11b="$(git -C "${repo11}" rev-parse HEAD)"
printf '{"workflow_runs":[{"name":"CI","head_sha":"%s","status":"completed","conclusion":"success"}]}\n' \
    "${rev11b}" >"${tmp}/runs11b.json"
out="$(cd "${repo11}" && env -u COGNEVA_SELFHOSTED_CELLS \
    COGNEVA_CI_REPO=acme/repo \
    COGNEVA_CI_JSON_FILE="${tmp}/runs11b.json" \
    bash "${repo11}/scripts/hooks/verify-landing-evidence.sh" "${rev11b}" 2>&1)"; rc=$?
[ "${rc}" -eq 1 ] || fail "新增 self-hosted 红格没有被发现并判红（rc=${rc}）：${out}"
printf '%s' "${out}" | grep -q "self-hosted-red.test.sh" || fail "红格没有被点名：${out}"

# 12. 一个 cluster/self-hosted 格都没有就是未判（exit 2），不能把缺席当绿。
repo12="${tmp}/nocellrepo"
mkdir -p "${repo12}/scripts/hooks" "${repo12}/deploy/scripts/tests"
cp "${script}" "${repo12}/scripts/hooks/verify-landing-evidence.sh"
git init -q "${repo12}"
git -C "${repo12}" config user.email test@example.invalid
git -C "${repo12}" config user.name test
printf '#!/usr/bin/env bash\n# lane: static\nexit 0\n' >"${repo12}/deploy/scripts/tests/static-green.test.sh"
git -C "${repo12}" add .
git -C "${repo12}" commit -qm "no self-hosted cells"
rev12="$(git -C "${repo12}" rev-parse HEAD)"
printf '{"workflow_runs":[{"name":"CI","head_sha":"%s","status":"completed","conclusion":"success"}]}\n' \
    "${rev12}" >"${tmp}/runs12.json"
out="$(cd "${repo12}" && env -u COGNEVA_SELFHOSTED_CELLS \
    COGNEVA_CI_REPO=acme/repo \
    COGNEVA_CI_JSON_FILE="${tmp}/runs12.json" \
    bash "${repo12}/scripts/hooks/verify-landing-evidence.sh" "${rev12}" 2>&1)"; rc=$?
[ "${rc}" -eq 2 ] || fail "没有任何 self-hosted 格时应为未判 2，实际 ${rc}：${out}"
printf '%s' "${out}" | grep -q "没有发现.*self-hosted 格" || fail "缺格没有点名：${out}"

echo "verify-landing-evidence: ok"
