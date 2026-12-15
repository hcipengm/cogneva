#!/usr/bin/env bash
# Run a package's full test suite through the host's build slot.
#
# The criterion is one command with one meaning:
#   bash deploy/scripts/test-package.sh cog-core
# resolves the workspace package (a crate directory name such as `cog-core`,
# `crates/cog-core`, or a package name), acquires a build slot through the
# canonical client, and runs `cargo test -p <package> --no-fail-fast`.
# Unknown packages are refused instead of silently running nothing.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "${here}/../.." && pwd)"

if [ "$#" -eq 0 ]; then
    echo "usage: $(basename "$0") <package-or-crate-dir>..." >&2
    exit 2
fi

if [ ! -r "${here}/lib/build-slot.sh" ]; then
    echo "RED  test-package: 构建槽客户端不在 ${here}/lib/build-slot.sh" >&2
    exit 1
fi
# shellcheck source=lib/build-slot.sh
. "${here}/lib/build-slot.sh"

package_of() { # <manifest>
    sed -n 's/^name *= *"\([^"]*\)".*/\1/p' "$1" | head -1
}

resolve_package() { # <argument> -> package name
    local arg="$1" manifest pkg
    if [ -f "${root}/crates/${arg}/Cargo.toml" ]; then
        package_of "${root}/crates/${arg}/Cargo.toml"
        return
    fi
    if [ -f "${root}/${arg}/Cargo.toml" ]; then
        package_of "${root}/${arg}/Cargo.toml"
        return
    fi
    for manifest in "${root}"/crates/*/Cargo.toml; do
        [ -f "${manifest}" ] || continue
        pkg="$(package_of "${manifest}")"
        if [ "${pkg}" = "${arg}" ]; then
            printf '%s\n' "${pkg}"
            return
        fi
    done
    printf '%s\n' "${arg}"
}

packages=()
cargo_args=()
for arg in "$@"; do
    pkg="$(resolve_package "${arg}")"
    if [ -z "${pkg}" ]; then
        echo "RED  test-package: 读不到 ${arg} 对应的包名" >&2
        exit 2
    fi
    found=0
    for manifest in "${root}"/crates/*/Cargo.toml; do
        [ -f "${manifest}" ] || continue
        if [ "$(package_of "${manifest}")" = "${pkg}" ]; then
            found=1
            break
        fi
    done
    if [ "${found}" -ne 1 ]; then
        echo "RED  test-package: 工作区里没有包 ${arg}（按目录名或 Cargo.toml 的 name 找）" >&2
        exit 2
    fi
    packages+=("${pkg}")
    cargo_args+=(-p "${pkg}")
done

cargo_bin="${COGNEVA_CARGO:-cargo}"
build_slot_run "test-package ${packages[*]}" \
    "${cargo_bin}" test "${cargo_args[@]}" --no-fail-fast
