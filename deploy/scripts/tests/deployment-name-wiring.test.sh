#!/usr/bin/env bash
# lane: static
# red-case: COGNEVA_DEPLOYMENT_NAME 取 valueFrom / 值不等于自己的名字 / 两条共用同一个值 / 只有一条工作负载设了它 → 门必须红
# `check-deployment-name-wiring.sh` 的离线夹具：一棵只有渲染产物的树，按四种坏法各剪一刀。
#
# 这道门的失败在渲染期没有症状（清单合法、parity 绿、Pod 照常起），所以「红了」这件事
# 本身必须被证明过：只跑真树的版本在真树修好之后永远绿，它看不看得见「身份被别人顶了」
# 没人知道。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-deployment-name-wiring.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

mk_tree() { # <dir> — 只摆这道门读的东西：render/deploy/rendered/<profile>/*.yaml
    local dir="$1"
    mkdir -p "${dir}/deploy/rendered/p1"
}

workload() { # <name> <env-block>
    local name="$1" block="$2"
    cat <<YML
apiVersion: apps/v1
kind: Deployment
metadata:
  name: ${name}
spec:
  template:
    spec:
      containers:
        - name: app
          image: example.invalid/app
          env:
${block}
YML
}

literal() { # <name> — 正确的自名 env
    workload "$1" "            - name: COGNEVA_DEPLOYMENT_NAME
              value: \"$1\""
}

run_gate() { # <dir>
    bash "${gate}" "$1" 2>&1
}

# 1) 两条工作负载各自写自己的名字 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
literal alpha >"${tree}/deploy/rendered/p1/a.yaml"
literal beta >"${tree}/deploy/rendered/p1/b.yaml"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "两条自名的工作负载 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 取 valueFrom（别人也有的标签）⇒ 红，点名「不是字面量」。
tree="${work}/from"
mk_tree "${tree}"
cat >"${tree}/deploy/rendered/p1/a.yaml" <<'YML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: alpha
spec:
  template:
    spec:
      containers:
        - name: app
          image: example.invalid/app
          env:
            - name: COGNEVA_DEPLOYMENT_NAME
              valueFrom:
                fieldRef:
                  fieldPath: metadata.labels['app.kubernetes.io/name']
YML
literal beta >"${tree}/deploy/rendered/p1/b.yaml"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '不是字面量' <<<"${out}" &&
    ok "valueFrom ⇒ 红并点名「不是字面量」" ||
    fail "valueFrom 没有判红或没点名（rc=${rc}）：${out}"

# 3) 值不等于自己的名字 ⇒ 红，点名两边的值。
tree="${work}/wrong-name"
mk_tree "${tree}"
workload alpha "            - name: COGNEVA_DEPLOYMENT_NAME
              value: \"someone-else\"" >"${tree}/deploy/rendered/p1/a.yaml"
literal beta >"${tree}/deploy/rendered/p1/b.yaml"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q "不等于工作负载自己的名字" <<<"${out}" &&
    ok "值不是自己 ⇒ 红并点名" ||
    fail "错名没有判红或没点名（rc=${rc}）：${out}"

# 4) 两条共用同一个值 ⇒ 红（写者身份被顶替）。
tree="${work}/shared"
mk_tree "${tree}"
workload alpha "            - name: COGNEVA_DEPLOYMENT_NAME
              value: \"same\"" >"${tree}/deploy/rendered/p1/a.yaml"
workload beta "            - name: COGNEVA_DEPLOYMENT_NAME
              value: \"same\"" >"${tree}/deploy/rendered/p1/b.yaml"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'same' <<<"${out}" &&
    ok "同值 ⇒ 红并点名那个值" ||
    fail "同值没有判红或没点名（rc=${rc}）：${out}"

# 5) 只有一条设了它（下界 2）⇒ 红。
tree="${work}/one"
mk_tree "${tree}"
literal alpha >"${tree}/deploy/rendered/p1/a.yaml"
workload beta "" >"${tree}/deploy/rendered/p1/b.yaml"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '下界是 2' <<<"${out}" &&
    ok "不足两条 ⇒ 红并点名下界" ||
    fail "下界没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "deployment-name-wiring.test: all checks passed"
