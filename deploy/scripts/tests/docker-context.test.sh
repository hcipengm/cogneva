#!/usr/bin/env bash
# lane: static
# red-case: 内嵌文件被 .dockerignore 排除 / Dockerfile 没有 COPY 它 / 内嵌解析到仓库树之外 → 门必须红并点名
# `check-docker-context.sh` 的离线夹具：一棵最小树（一份工作区、一个 crate、一条内嵌），
# 按三种坏法各剪一刀。这道门的失败只在 tag 发版的镜像路上现形，所以「它看得见缺文件」
# 必须被证明过。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-docker-context.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

mk_tree() { # <dir> — 一棵能判的最小树
    local dir="$1"
    mkdir -p "${dir}/crates/a/src" "${dir}/crates/bootstrap" "${dir}/deploy"
    cat >"${dir}/Cargo.toml" <<'TOML'
[workspace]
members = ["crates/a"]
TOML
    printf '[package]\nname = "a"\nversion = "0.0.0"\n' >"${dir}/crates/a/Cargo.toml"
    : >"${dir}/crates/bootstrap/build.rs"
    : >"${dir}/.dockerignore"
    cat >"${dir}/Dockerfile" <<'DOCKER'
FROM rust:1 AS build
COPY crates/a/Cargo.toml crates/a/Cargo.toml
COPY deploy/ /app/deploy/
DOCKER
    cat >"${dir}/crates/a/src/lib.rs" <<'RS'
pub const CONFIG: &str = include_str!("../../../deploy/x.json");
RS
    echo '{}' >"${dir}/deploy/x.json"
}

run_gate() { # <dir>
    bash "${gate}" "$1" 2>&1
}

# 1) 上下文里有、Dockerfile 也 COPY 了 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "内嵌在上下文里且被 COPY ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) .dockerignore 排除 deploy/ ⇒ 红，点名被排除的路径。
tree="${work}/ignored"
mk_tree "${tree}"
printf 'deploy/\n' >"${tree}/.dockerignore"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '被 .dockerignore 排除在构建上下文之外' <<<"${out}" &&
    ok ".dockerignore 排除 ⇒ 红并点名路径" ||
    fail "被排除没有判红或没点名（rc=${rc}）：${out}"

# 3) 上下文里有，但 Dockerfile 没有 COPY 它 ⇒ 红。
tree="${work}/uncopied"
mk_tree "${tree}"
cat >"${tree}/Dockerfile" <<'DOCKER'
FROM rust:1 AS build
COPY crates/a/Cargo.toml crates/a/Cargo.toml
DOCKER
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'Dockerfile 没有 COPY 它' <<<"${out}" &&
    ok "没有 COPY ⇒ 红并点名路径" ||
    fail "缺 COPY 没有判红或没点名（rc=${rc}）：${out}"

# 4) 内嵌解析到仓库树之外 ⇒ 红（最该红的一格：跳过它就是在必然坏的文件上变绿）。
tree="${work}/outside"
mk_tree "${tree}"
cat >"${tree}/crates/a/src/lib.rs" <<'RS'
pub const CONFIG: &str = include_str!("../../../../outside.json");
RS
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '解析到仓库树之外' <<<"${out}" &&
    ok "树外内嵌 ⇒ 红并点名" ||
    fail "树外内嵌没有判红或没点名（rc=${rc}）：${out}"

# 5) Dockerfile COPY 的单文件在上下文里但被 .dockerignore 排除 ⇒ 红
#（该文件由 build.rs 生成进 OUT_DIR 再内嵌，不在 include_str! 的扫描面里）。
tree="${work}/copied-file-ignored"
mkdir -p "${tree}/crates/a/src" "${tree}/crates/bootstrap" "${tree}/config" "${tree}/deploy/scripts"
cat >"${tree}/Cargo.toml" <<'TOML'
[workspace]
members = ["crates/a"]
TOML
printf '[package]\nname = "a"\nversion = "0.0.0"\n' >"${tree}/crates/a/Cargo.toml"
: >"${tree}/crates/bootstrap/build.rs"
cat >"${tree}/crates/a/src/lib.rs" <<'RS'
pub const CONFIG: &str = include_str!("../../../config/x.json");
RS
echo '{}' >"${tree}/config/x.json"
printf '#!/bin/sh\nexit 0\n' >"${tree}/deploy/scripts/init-secrets.sh"
printf 'deploy/*\n' >"${tree}/.dockerignore"
cat >"${tree}/Dockerfile" <<'DOCKER'
FROM rust:1 AS build
COPY crates/a/Cargo.toml crates/a/Cargo.toml
COPY config ./config
COPY deploy/scripts/init-secrets.sh ./deploy/scripts/init-secrets.sh
DOCKER
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'deploy/scripts/init-secrets.sh 被 .dockerignore 排除' <<<"${out}" &&
    ok "Dockerfile COPY 的单文件被 .dockerignore 排除 ⇒ 红并点名" ||
    fail "COPY 的单文件被排除没有判红（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "docker-context.test: all checks passed"
