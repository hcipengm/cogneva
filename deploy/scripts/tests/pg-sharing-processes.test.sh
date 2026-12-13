#!/usr/bin/env bash
# lane: static
# red-case: 分滩份数少于常驻进程+滚动影子 / 一个连库 Deployment 都没有 / 声明不是整数或缺失 → 门必须红
# `check-pg-sharing-processes.sh` 的离线夹具：一棵只有渲染产物的树，按四种坏法各剪一刀。
#
# 这道门的失败只在滚动的那几十秒里现形（新 Pod 已连上、旧 Pod 还没退），所以
# 「它看得见份数不够」必须被证明过，而不是等下一次现网滚动来当判据。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-pg-sharing-processes.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

mk_tree() { # <dir> <share 值>
    local dir="$1" share="$2"
    mkdir -p "${dir}/deploy/rendered/p1"
    cat >"${dir}/deploy/rendered/p1/config.yaml" <<YML
apiVersion: v1
kind: ConfigMap
metadata:
  name: cogneva-config
data:
  COGNEVA_PG_SHARING_PROCESSES: "${share}"
YML
    cat >"${dir}/deploy/rendered/p1/app.yaml" <<'YML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: app
spec:
  replicas: 1
  template:
    spec:
      containers:
        - name: app
          image: example.invalid/app
          env:
            - name: COGNEVA_DATABASE_URL
              value: postgres://x
YML
}

run_gate() { # <dir>
    bash "${gate}" "$1" 2>&1
}

# 1) 1 个常驻进程，声明 2 份 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}" 2
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "份数够 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 同一棵树把份数改成 1 ⇒ 红，点名少算的那份。
tree="${work}/small"
mk_tree "${tree}" 1
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '少算的那份会在滚动里被当成余量用掉' <<<"${out}" &&
    ok "份数不够 ⇒ 红并点名滚动" ||
    fail "份数不够没有判红或没点名（rc=${rc}）：${out}"

# 3) 同一个 Deployment 扩到两副本 ⇒ 进程数按副本算（2 份不够，要 3）。
tree="${work}/replicas"
mk_tree "${tree}" 2
sed -i 's/replicas: 1/replicas: 2/' "${tree}/deploy/rendered/p1/app.yaml"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '常驻进程有 2 个' <<<"${out}" &&
    ok "扩副本 ⇒ 按副本数重算并红" ||
    fail "扩副本没有按副本数判（rc=${rc}）：${out}"

# 4) 没有任何带 DSN 的 Deployment ⇒ 红（判据读不到消费者，空不是绿）。
tree="${work}/no-consumer"
mk_tree "${tree}" 2
cat >"${tree}/deploy/rendered/p1/app.yaml" <<'YML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: app
spec:
  replicas: 1
  template:
    spec:
      containers:
        - name: app
          image: example.invalid/app
YML
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '判据读不到消费者' <<<"${out}" &&
    ok "没有连库进程 ⇒ 红" ||
    fail "空消费者没有判红（rc=${rc}）：${out}"

# 5) 声明不是整数 ⇒ 红。
tree="${work}/not-int"
mk_tree "${tree}" many
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '不是整数' <<<"${out}" &&
    ok "声明不是整数 ⇒ 红" ||
    fail "非整数没有判红（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "pg-sharing-processes.test: all checks passed"
