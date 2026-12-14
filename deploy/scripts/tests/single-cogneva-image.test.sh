#!/usr/bin/env bash
# lane: services
# deps: pyyaml
# The A45 gate: one cogneva tag in the manifests about to be applied. A second
# tag (a floating `local` next to the CI-green revision) must red and name both;
# third-party images are not the subject; an unreadable or cogneva-less input is
# "not judged", never a pass.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-single-cogneva-image.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }
work="$(mktemp -d)"; trap 'rm -rf "${work}"' EXIT
fail=0; ok(){ echo "ok   - $1"; }; bad(){ echo "FAIL - $1" >&2; fail=1; }

one="${work}/one.yaml"
cat >"${one}" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata: {name: app}
spec: {template: {spec: {containers: [
  {name: app, image: "registry.example.invalid/cogneva:main-abc"},
  {name: sidecar, image: "postgres:16-alpine"}]}}}
---
apiVersion: apps/v1
kind: StatefulSet
metadata: {name: worker}
spec: {template: {spec: {containers: [{name: w, image: "registry.example.invalid/cogneva:main-abc"}]}}}
YAML
out="$(bash "${gate}" --image registry.example.invalid/cogneva:main-abc --rendered "${one}" 2>&1)" && rc=0 || rc=$?
[ "${rc}" -eq 0 ] && ok "同一 tag ⇒ 绿" || bad "同一 tag 判红（rc=${rc}）：${out}"

floating="${work}/floating.yaml"
cat >"${floating}" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata: {name: app}
spec: {template: {spec: {containers: [{name: app, image: "registry.example.invalid/cogneva:local"}]}}}
YAML
out="$(bash "${gate}" --image registry.example.invalid/cogneva:local --rendered "${floating}" 2>&1)" && rc=0 || rc=$?
{ [ "${rc}" -eq 1 ] && grep -q '浮动 tag' <<<"${out}"; } \
  && ok "唯一输入是 :local ⇒ 红，不按单 tag 放行" || bad "唯一输入 :local 被判绿（rc=${rc}）：${out}"

two="${work}/two.yaml"
cat >"${two}" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata: {name: app}
spec: {template: {spec: {containers: [
  {name: app, image: "registry.example.invalid/cogneva:main-abc"},
  {name: eval, image: "registry.example.invalid/cogneva:local"}]}}}
YAML
out="$(bash "${gate}" --image registry.example.invalid/cogneva:main-abc --rendered "${two}" 2>&1)" && rc=0 || rc=$?
{ [ "${rc}" -eq 1 ] && grep -q 'main-abc' <<<"${out}" && grep -q 'local' <<<"${out}"; } \
  && ok "第二个 tag ⇒ 红并点名两个" || bad "第二个 tag 没判红或没点名（rc=${rc}）：${out}"

printf 'apiVersion: v1\nkind: Pod\nmetadata: {name: p}\nspec: {containers: [{name: x, image: "redis:7"}]}\n' >"${work}/none.yaml"
out="$(bash "${gate}" --image registry.example.invalid/cogneva:main-abc --rendered "${work}/none.yaml" 2>&1)" && rc=0 || rc=$?
[ "${rc}" -eq 3 ] && ok "没有 cogneva 镜像 ⇒ 3，不是绿" || bad "没有 cogneva 镜像退 ${rc}（应为 3）：${out}"

out="$(bash "${gate}" --image registry.example.invalid/cogneva:main-abc --rendered "${work}/absent.yaml" 2>&1)" && rc=0 || rc=$?
[ "${rc}" -eq 3 ] && ok "清单不在 ⇒ 3" || bad "清单不在退 ${rc}（应为 3）：${out}"

cat >"${work}/kubectl-one" <<'KUBECTLEOF'
#!/usr/bin/env bash
printf '{"items":[{"spec":{"containers":[{"name":"c","image":"registry.example.invalid/cogneva:main-abc"}]}}]}\n'
KUBECTLEOF
chmod +x "${work}/kubectl-one"
out="$(COGNEVA_KUBECTL="${work}/kubectl-one" bash "${gate}" --image registry.example.invalid/cogneva:main-abc --live 2>&1)" && rc=0 || rc=$?
[ "${rc}" -eq 0 ] && ok "live 同一 tag ⇒ 绿" || bad "live 同一 tag 判红（rc=${rc}）：${out}"

cat >"${work}/kubectl-broken" <<'KUBECTLEOF'
#!/usr/bin/env bash
exit 1
KUBECTLEOF
chmod +x "${work}/kubectl-broken"
out="$(COGNEVA_KUBECTL="${work}/kubectl-broken" bash "${gate}" --image registry.example.invalid/cogneva:main-abc --live 2>&1)" && rc=0 || rc=$?
[ "${rc}" -eq 4 ] && ok "live 读不到 ⇒ 4" || bad "live 读不到退 ${rc}（应为 4）：${out}"

[ "${fail}" -eq 0 ] || { echo "single-cogneva-image.test: FAILED" >&2; exit 1; }
echo "single-cogneva-image.test: all checks passed"
