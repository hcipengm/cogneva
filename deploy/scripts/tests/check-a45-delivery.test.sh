#!/usr/bin/env bash
# lane: services
# deps: pyyaml
# The A45 delivery gate composes the landing evidence (CI + self-hosted) with
# the single-image check. Red is red; unjudged is hold (2), never green.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-a45-delivery.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }
work="$(mktemp -d)"; trap 'rm -rf "${work}"' EXIT
fail=0; ok(){ echo "ok   - $1"; }; bad(){ echo "FAIL - $1" >&2; fail=1; }
rev=0123456789abcdef0123456789abcdef01234567

runs_json() {
    case "$1" in
    none) printf '{"workflow_runs":[]}\n' ;;
    failure) printf '{"workflow_runs":[{"name":"CI","head_sha":"%s","status":"completed","conclusion":"failure"}]}\n' "${rev}" ;;
    *) printf '{"workflow_runs":[{"name":"CI","head_sha":"%s","status":"completed","conclusion":"success"}]}\n' "${rev}" ;;
    esac
}
printf '#!/usr/bin/env bash\nexit 0\n' >"${work}/cell-green"
printf '#!/usr/bin/env bash\nexit 1\n' >"${work}/cell-red"
printf '#!/usr/bin/env bash\nexit 4\n' >"${work}/cell-unjudged"
chmod +x "${work}"/cell-*
cat >"${work}/one.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata: {name: app}
spec: {template: {spec: {containers: [{name: app, image: "registry.example.invalid/cogneva:main-abc"}]}}}
YAML
cat >"${work}/local.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata: {name: app}
spec: {template: {spec: {containers: [{name: app, image: "registry.example.invalid/cogneva:local"}]}}}
YAML
cat >"${work}/two.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata: {name: app}
spec: {template: {spec: {containers: [
  {name: app, image: "registry.example.invalid/cogneva:main-abc"},
  {name: eval, image: "registry.example.invalid/cogneva:local"}]}}}
YAML

run() { # <ci-mode> <cell> <manifest> <image> [rev]
    runs_json "$1" >"${work}/runs.json"
    COGNEVA_CI_REPO=acme/repo \
    COGNEVA_CI_JSON_FILE="${work}/runs.json" \
    COGNEVA_SELFHOSTED_CELLS="${work}/$2" \
        bash "${gate}" --rev "${5:-${rev}}" --image "$4" --rendered "$3"
}

out="$(run success cell-green "${work}/one.yaml" registry.example.invalid/cogneva:main-abc 2>&1)" && rc=0 || rc=$?
[ "${rc}" -eq 0 ] && grep -q 'CI+self-hosted=green single-tag=ok' <<<"${out}" \
  && ok "双绿 + 单 tag ⇒ 0" || bad "双绿没判绿（rc=${rc}）：${out}"

run success cell-red "${work}/one.yaml" registry.example.invalid/cogneva:main-abc >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 1 ] && ok "self-hosted 红 ⇒ 1" || bad "self-hosted 红退 ${rc}（应为 1）"

run success cell-unjudged "${work}/one.yaml" registry.example.invalid/cogneva:main-abc >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 2 ] && ok "self-hosted 未判 ⇒ 2（hold）" || bad "self-hosted 未判退 ${rc}（应为 2）"

run failure cell-green "${work}/one.yaml" registry.example.invalid/cogneva:main-abc >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 1 ] && ok "CI 红 ⇒ 1" || bad "CI 红退 ${rc}（应为 1）"

run success cell-green "${work}/two.yaml" registry.example.invalid/cogneva:main-abc >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 1 ] && ok "第二个 tag ⇒ 1" || bad "第二个 tag 退 ${rc}（应为 1）"

run success cell-green "${work}/absent.yaml" registry.example.invalid/cogneva:main-abc >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 2 ] && ok "清单不在 ⇒ 2（hold）" || bad "清单不在退 ${rc}（应为 2）"

run success cell-green "${work}/one.yaml" registry.example.invalid/cogneva:main-abc 0123456789abcdef >/dev/null 2>&1; rc=$?
[ "${rc}" -eq 2 ] && ok "短 SHA ⇒ 2（hold）" || bad "短 SHA 退 ${rc}（应为 2）"

run success cell-green "${work}/one.yaml" registry.example.invalid/cogneva:local >/dev/null 2>&1; rc=$?
[ "${rc}" -ne 0 ] && ok "浮动 :local 输入 ⇒ 非绿" || bad "浮动 :local 输入被判绿"

run success cell-green "${work}/local.yaml" registry.example.invalid/cogneva:local >/dev/null 2>&1; rc=$?
[ "${rc}" -ne 0 ] && ok "清单和输入都是 :local ⇒ 非绿" || bad "单 tag :local 被判绿"

# --evidence-only: the picker asks before an export exists; only the evidence
# leg runs, and unjudged still holds.
printf '#!/usr/bin/env bash\nexit 0\n' >"${work}/ev-ok"
printf '#!/usr/bin/env bash\nexit 1\n' >"${work}/ev-red"
printf '#!/usr/bin/env bash\nexit 2\n' >"${work}/ev-unj"
chmod +x "${work}"/ev-ok "${work}"/ev-red "${work}"/ev-unj
COGNEVA_VERIFY_LANDING_EVIDENCE="${work}/ev-ok" bash "${gate}" --rev "${rev}" --evidence-only >/dev/null 2>&1 && rc=0 || rc=$?
[ "${rc}" -eq 0 ] && ok "--evidence-only 证据绿 ⇒ 0（不需要 image/rendered）" || bad "--evidence-only 绿退 ${rc}"
COGNEVA_VERIFY_LANDING_EVIDENCE="${work}/ev-red" bash "${gate}" --rev "${rev}" --evidence-only >/dev/null 2>&1 && rc=0 || rc=$?
[ "${rc}" -eq 1 ] && ok "--evidence-only 证据红 ⇒ 1" || bad "--evidence-only 红退 ${rc}"
COGNEVA_VERIFY_LANDING_EVIDENCE="${work}/ev-unj" bash "${gate}" --rev "${rev}" --evidence-only >/dev/null 2>&1 && rc=0 || rc=$?
[ "${rc}" -eq 2 ] && ok "--evidence-only 证据未判 ⇒ hold 2" || bad "--evidence-only 未判退 ${rc}"

[ "${fail}" -eq 0 ] || { echo "check-a45-delivery.test: FAILED" >&2; exit 1; }
echo "check-a45-delivery.test: all checks passed"
