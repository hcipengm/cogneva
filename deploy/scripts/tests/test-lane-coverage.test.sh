#!/usr/bin/env bash
# lane: local
# Every test file declares exactly one lane. Local tests may only use a fake
# kubectl; ci tests may only need Postgres+migrations; self-hosted tests must
# say they are waiting for an executor (and therefore are not green).
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
fail=0
count=0
executor() {
    case "$1" in
        local) printf 'host check-before-push' ;;
        ci) printf 'GitHub Actions test/live/entry-scripts services.postgres' ;;
        self-hosted) printf 'pending-executor (not green)' ;;
        platform) printf 'GitHub Actions test (platform binary)' ;;
        *) printf 'unknown' ;;
    esac
}
printf '%-55s %-12s %-24s %s\n' "test" "lane" "deps" "executor"
while IFS= read -r t; do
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
        local)
            case "$deps" in
                none|fake-kubectl) ;;
                *) echo "FAIL $t: local deps=$deps (only none|fake-kubectl)" >&2; fail=1 ;;
            esac
            ;;
        ci)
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
        platform)
            [ "$deps" = binary ] \
                || { echo "FAIL $t: platform deps=$deps (only binary)" >&2; fail=1; }
            ;;
        self-hosted)
            grep -q '^# lane-status: pending-executor' "$t" \
                || { echo "FAIL $t: self-hosted needs '# lane-status: pending-executor'" >&2; fail=1; }
            ;;
        *)
            echo "FAIL $t: unknown lane '$lane'" >&2
            fail=1
            ;;
    esac
    printf '%-55s %-12s %-24s %s\n' "${t#deploy/scripts/tests/}" "$lane" "$deps" "$(executor "$lane")"
done < <(printf '%s\n' deploy/scripts/tests/*.test.sh .github/scripts/tests/*.test.sh)
if [ "$fail" -ne 0 ]; then
    echo "test-lane-coverage: FAIL ($count files)" >&2
    exit 1
fi
echo "test-lane-coverage: PASS ($count files)"
