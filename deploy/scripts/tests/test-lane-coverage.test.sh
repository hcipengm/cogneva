#!/usr/bin/env bash
# lane: static
# Every test file declares exactly one lane, named for what the cell needs
# rather than where it runs: `static` (the checkout and a fake kubectl), `services`
# (Postgres/migrations and the CI toolchain), `binary` (the platform binary),
# `cluster` (a live cluster), `web` (node/tsc). Every lane runs in CI; the names
# no longer claim a host.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail=0
count=0
executor() {
    case "$1" in
        static) printf 'host check-before-push' ;;
        services) printf 'GitHub Actions test/live/entry-scripts services.postgres' ;;
        cluster) printf 'pending-executor (not green)' ;;
        binary) printf 'GitHub Actions test (platform binary)' ;;
        web) printf 'GitHub Actions web job (after npm ci)' ;;
        *) printf 'unknown' ;;
    esac
}
printf '%-55s %-12s %-24s %s\n' "test" "lane" "deps" "executor"
while IFS= read -r t; do
    [ -f "$t" ] || continue
    count=$((count + 1))
    lanes=$(grep -c '^# lane: ' "$t" || true)
    if [ "$lanes" -ne 1 ]; then
        echo "FAIL $t: expected exactly one '# lane:', found $lanes" >&2
        fail=1
        continue
    fi
    lane=$(sed -n 's/^# lane: //p' "$t" | head -n1)
    deps=$(sed -n 's/^# deps: //p' "$t" | head -n1)
    [ -n "$deps" ] || deps=none
    case "$lane" in
        static)
            case "$deps" in
                none|fake-kubectl) ;;
                *) echo "FAIL $t: local deps=$deps (only none|fake-kubectl)" >&2; fail=1 ;;
            esac
            ;;
        services)
            # GitHub runners provide these; the entry-scripts job installs them.
            bad=""
            IFS=',' read -ra parts <<<"$deps"
            for d in "${parts[@]}"; do
                case "$d" in
                    # GitHub 的托管 runner 自带 node（actions/* 本身就跑在 node 上），
                    # 网页那几条门禁与它们的夹具都直接用它；这不是额外安装的依赖。
                    node|postgres|migrations|promtool|pyyaml|helm|static) ;;
                    *) bad="$d" ;;
                esac
            done
            [ -z "$bad" ] || { echo "FAIL $t: ci deps=$deps (unknown '$bad')" >&2; fail=1; }
            ;;
        binary)
            [ "$deps" = binary ] \
                || { echo "FAIL $t: platform deps=$deps (only binary)" >&2; fail=1; }
            ;;
        web)
            # web lane 只在装过 npm 依赖的 web 作业里判：tsc 从 web/node_modules 取，
            # node 由托管 runner 自带。词表统一写成 node,tsc，只用到其中一个的门也带齐，
            # 免得同一执行器有两套依赖写法。
            [ "$deps" = "node,tsc" ] \
                || { echo "FAIL $t: web deps=$deps (only node,tsc)" >&2; fail=1; }
            ;;
        cluster)
            grep -q '^# lane-status: pending-executor' "$t" \
                || { echo "FAIL $t: self-hosted needs '# lane-status: pending-executor'" >&2; fail=1; }
            ;;
        *)
            echo "FAIL $t: unknown lane '$lane'" >&2
            fail=1
            ;;
    esac
    printf '%-55s %-12s %-24s %s\n' "${t#deploy/scripts/tests/}" "$lane" "$deps" "$(executor "$lane")"
done < <(printf '%s\n' deploy/scripts/tests/*.test.sh .github/scripts/tests/*.test.sh scripts/eval/*.test.sh)
if [ "$fail" -ne 0 ]; then
    echo "test-lane-coverage: FAIL ($count files)" >&2
    exit 1
fi
echo "test-lane-coverage: PASS ($count files)"
