#!/usr/bin/env bash
# lane: static
# red-case: 渲染产物被提交进仓 / 某个 profile 渲染不出任何清单 / 没有 profile 或不是 git 树 → 门必须红或退 2
# `check-rendered-trees.sh` 的离线夹具：一棵带假渲染器的 git 树，按四种坏法各剪一刀。
#
# 这条门的两面（产物不入仓、生成链跑得通）都只在读的那一刻成立，所以「它看得见」必须
# 被证明过：只跑真树的版本在成链修好之后永远绿。
set -uo pipefail
# 夹具里的 git 只该动夹具的仓。外层递下来的 `GIT_DIR` / `GIT_WORK_TREE` / `GIT_INDEX_FILE`
# 会让夹具里的 `git init` / `git add` 写进**调用方**的仓；`test-git-env.test.sh` 普查这一条。
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_COMMON_DIR COGNEVA_COMMIT_INDEX

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate_src="${here}/../check-rendered-trees.sh"
[ -f "${gate_src}" ] || { echo "FAIL: 门不在：${gate_src}" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

mk_tree() { # <dir> — 门、假渲染器、一个 profile、一个 git 树
    local dir="$1"
    mkdir -p "${dir}/deploy/scripts/lib" "${dir}/deploy/helm/cogneva/profiles"
    cp "${gate_src}" "${dir}/deploy/scripts/check-rendered-trees.sh"
    cat >"${dir}/deploy/scripts/lib/rendered-cache.sh" <<'SH'
# 假渲染器：按 RENDER_MODE 决定是否产出清单。夹具只判门的两种结局，不判渲染本身。
ensure_rendered() {
    local root="$1"
    [ "${RENDER_MODE:-ok}" = "empty" ] && return 0
    local profile
    for profile_file in "${root}"/deploy/helm/cogneva/profiles/*.yaml; do
        [ -e "${profile_file}" ] || continue
        local name
        name="$(basename "${profile_file}" .yaml)"
        mkdir -p "${root}/deploy/rendered/${name}"
        printf 'apiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: %s\n' "${name}" \
            >"${root}/deploy/rendered/${name}/cm.yaml"
    done
}
SH
    printf 'namespace: cogneva\n' >"${dir}/deploy/helm/cogneva/profiles/p1.yaml"
    git -C "${dir}" init -q
    git -C "${dir}" config user.email t@t.invalid
    git -C "${dir}" config user.name t
}

run_gate() { # <dir> [env...]
    local dir="$1"
    shift
    env "$@" bash "${dir}/deploy/scripts/check-rendered-trees.sh" "${dir}" 2>&1
}

# 1) 产物不在仓里、profile 渲染得出来 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
git -C "${tree}" add -A
git -C "${tree}" commit -qm base
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "无产物且能渲染 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 产物被提交进仓 ⇒ 红并列出文件。
tree="${work}/tracked"
mk_tree "${tree}"
mkdir -p "${tree}/deploy/rendered/p1"
echo 'stale: true' >"${tree}/deploy/rendered/p1/cm.yaml"
git -C "${tree}" add -A
git -C "${tree}" commit -qm base
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'deploy/rendered/p1/cm.yaml' <<<"${out}" &&
    ok "产物入仓 ⇒ 红并列出文件" ||
    fail "产物入仓没有判红或没列出（rc=${rc}）：${out}"

# 3) 渲染器跑完但 profile 目录是空的 ⇒ 红，「空」不是「本来就没有」。
tree="${work}/empty"
mk_tree "${tree}"
git -C "${tree}" add -A
git -C "${tree}" commit -qm base
out="$(run_gate "${tree}" RENDER_MODE=empty)" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '渲染不出任何清单' <<<"${out}" &&
    ok "空渲染 ⇒ 红" ||
    fail "空渲染没有判红（rc=${rc}）：${out}"

# 4) 一个 profile 都没有 ⇒ 退 2（判不了）。
tree="${work}/no-profile"
mk_tree "${tree}"
rm -f "${tree}/deploy/helm/cogneva/profiles/p1.yaml"
git -C "${tree}" add -A
git -C "${tree}" commit -qm base
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 2 ] && grep -q '判不了' <<<"${out}" &&
    ok "没有 profile ⇒ 2，不是绿" ||
    fail "没有 profile 时退 ${rc}，不是 2：${out}"

# 5) 不是 git 树 ⇒ 退 2。
tree="${work}/no-git"
mk_tree "${tree}"
rm -rf "${tree}/.git"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 2 ] && grep -q '不是 git 工作树' <<<"${out}" &&
    ok "非 git 树 ⇒ 2" ||
    fail "非 git 树时退 ${rc}，不是 2：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "rendered-trees.test: all checks passed"
