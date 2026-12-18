#!/usr/bin/env bash
# lane: services
# deps: pyyaml
# The app and security-gateway containers take their resources from the live
# workload reading (COGNEVA_WORKLOAD_RESOURCES_JSON), not from a constant.
# A constant would drop a container the adaptive loop raised back to the
# constant on the next roll; an absent reading must be refused, not replaced by
# a guessed default.
set -euo pipefail
# Generated observability tree: regenerate at read time (never committed).
_obs_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
while [ "${_obs_root}" != "/" ] && [ ! -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; do
  _obs_root="$(dirname "${_obs_root}")"
done
if [ -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; then
  bash "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" --ensure "${_obs_root}" >/dev/null 2>&1 || true
fi

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
export COGNEVA_BIN="${COGNEVA_BIN:-$repo/target/debug/cogneva}"
[ -x "${COGNEVA_BIN}" ] || { echo "缺渲染器二进制：${COGNEVA_BIN}（先 cargo build --bin cogneva）" >&2; exit 2; }
command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }

work="$(mktemp -d)"; trap 'rm -rf "${work}"' EXIT
printf '{"default.yaml":"prompts","system_prompts.yaml":"system"}' >"${work}/prompts.json"
"${COGNEVA_BIN}" render-manifests --evolution-config-json single > "${work}/evolution.json"
bootstrap_json="$("${COGNEVA_BIN}" render-manifests --db-role-bootstrap-sh | python3 -c 'import json,sys; print(json.dumps({"db-role-bootstrap.sh": sys.stdin.read()}, separators=(",", ":")))')"

render() { # <workload-resources-json> <out> <err>
    env -u COGNEVA_MIN_CPU -u COGNEVA_DEFAULT_CPU -u COGNEVA_DEFAULT_MEMORY \
        -u COGNEVA_PVC_DEFAULT_STORAGE -u COGNEVA_PVC_MAX_STORAGE -u COGNEVA_PVC_MIN_STORAGE \
        -u COGNEVA_LARGEST_LIMIT_SOURCE -u COGNEVA_LARGEST_LIMIT_CPU_MILLI -u COGNEVA_LARGEST_LIMIT_MEMORY_BYTES \
        COGNEVA_PROFILE=single COGNEVA_READY_SERVERS=3 \
        COGNEVA_IMAGE=registry.example.invalid/cogneva:test \
        COGNEVA_RENDER_RAW=1 \
        COGNEVA_CONFIG_JSON_FILE="${repo}/config/cogneva.json" \
        COGNEVA_PROMPTS_JSON_FILE="${work}/prompts.json" \
        COGNEVA_EVOLUTION_CONFIG_JSON_FILE="${work}/evolution.json" \
        COGNEVA_DB_ROLE_BOOTSTRAP_JSON="${bootstrap_json}" \
        COGNEVA_WORKLOAD_RESOURCES_JSON="$1" \
        "${COGNEVA_BIN}" render-manifests >"$2" 2>"$3"
}

resources() { # <manifest> <deployment> <container>
    python3 - "$1" "$2" "$3" <<'PY'
import sys, yaml
docs = [d for d in yaml.safe_load_all(open(sys.argv[1])) if d]
for d in docs:
    if d.get("kind") == "Deployment" and d.get("metadata", {}).get("name") == sys.argv[2]:
        for c in d["spec"]["template"]["spec"]["containers"]:
            if c.get("name") == sys.argv[3]:
                print(yaml.safe_dump(c.get("resources"), sort_keys=True)); raise SystemExit
raise SystemExit(f"no {sys.argv[2]}/{sys.argv[3]}")
PY
}

block='{"cogneva":{"requests_cpu":"230m","requests_memory":"1104Mi","limits_cpu":"8","limits_memory":"16Gi"},"cogneva-evolution":{"requests_cpu":"2050m","requests_memory":"3408Mi","limits_cpu":"8","limits_memory":"16Gi"},"cogneva-security-gateway":{"requests_cpu":"10m","requests_memory":"32Mi","limits_cpu":"900m","limits_memory":"1Gi"},"cogneva-sandbox-executor":{"requests_cpu":"50m","requests_memory":"144Mi","limits_cpu":"4","limits_memory":"8Gi"}}'
render "${block}" "${work}/live.yaml" "${work}/live.err" || { echo "FAIL: renderer failed: $(cat "${work}/live.err")" >&2; exit 1; }
app="$(resources "${work}/live.yaml" cogneva cogneva)"
sg="$(resources "${work}/live.yaml" cogneva-security-gateway security-gateway)"
grep -q "cpu: '8'" <<<"${app}" || { echo "FAIL: app limits 没按活读数 8：${app}" >&2; exit 1; }
grep -q 'memory: 16Gi' <<<"${app}" || { echo "FAIL: app limits 没按活读数 16Gi：${app}" >&2; exit 1; }
grep -q 'cpu: 900m' <<<"${sg}" || { echo "FAIL: 安全网关没按活读数 900m：${sg}" >&2; exit 1; }
grep -q 'memory: 1Gi' <<<"${sg}" || { echo "FAIL: 安全网关没按活读数 1Gi：${sg}" >&2; exit 1; }

block2='{"cogneva":{"requests_cpu":"230m","requests_memory":"1104Mi","limits_cpu":"10","limits_memory":"20Gi"},"cogneva-evolution":{"requests_cpu":"2050m","requests_memory":"3408Mi","limits_cpu":"8","limits_memory":"16Gi"},"cogneva-security-gateway":{"requests_cpu":"10m","requests_memory":"32Mi","limits_cpu":"900m","limits_memory":"1Gi"},"cogneva-sandbox-executor":{"requests_cpu":"50m","requests_memory":"144Mi","limits_cpu":"4","limits_memory":"8Gi"}}'
render "${block2}" "${work}/changed.yaml" "${work}/changed.err" || { echo "FAIL: second render failed: $(cat "${work}/changed.err")" >&2; exit 1; }
grep -q "cpu: '10'" <<<"$(resources "${work}/changed.yaml" cogneva cogneva)" \
    || { echo "FAIL: 换读数后 app limits 没跟着变" >&2; exit 1; }

# 首启没有活工作负载：读数缺席被拒绝，不猜一个默认资源声明写进容器。
rc=0
render '{}' "${work}/missing.yaml" "${work}/missing.err" || rc=$?
[ "${rc}" -ne 0 ] || { echo "FAIL: missing workload reading was accepted" >&2; exit 1; }
grep -q "workload resources reading missing" "${work}/missing.err" \
    || { echo "FAIL: refusal did not name the missing reading: $(cat "${work}/missing.err")" >&2; exit 1; }

echo "app-resources-follow-the-live-reading: ok"
