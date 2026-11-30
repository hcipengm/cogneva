#!/usr/bin/env bash
# `cogneva-deployment-replica-drift-reading.sh` 的离线标本：清单按 namespace 分组、
# live 由注入给出，判的是「每个清单里的部署，live 副本是否等于声明」。
#
# 钉：对得上 ⇒ 0；live 少一份 ⇒ 1 并点名；live 缺席 ⇒ 1；清单没写 replicas 按缺省 1；
# 部署在 monitoring 命名空间时按清单自己的 namespace 比；kubectl 读不到 ⇒ 3；
# 清单目录不在 ⇒ 3；prometheus 模式印三组序列。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
producer="$here/cogneva-deployment-replica-drift-reading.sh"
[ -f "$producer" ] || { echo "FAIL: 读数不在：$producer" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  - %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL  - %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL  - %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -20 >&2; fail=$((fail + 1)); fi; }

mkdir -p "$work/app" "$work/mon"
cat >"$work/app/01-alpha.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: alpha
  namespace: cogneva
spec:
  replicas: 2
YAML
cat >"$work/app/02-beta.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: beta
spec:
  replicas: 1
YAML
cat >"$work/mon/03-blackbox.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: blackbox
  namespace: monitoring
spec:
  replicas: 1
YAML

run() { COGNEVA_DEPLOY_MANIFESTS="$work" COGNEVA_NS=cogneva COGNEVA_DEPLOY_REPLICAS="$1" bash "$producer" "${2:-}" 2>&1; }

out="$(run "alpha 2
beta 1
monitoring blackbox 1")"; rc=$?
ck_rc "逐部署对得上 ⇒ 0" 0 "$rc"
ck_has "分母是清单里的部署数" "deployments=3" "$out"

out="$(run "alpha 0
beta 1
monitoring blackbox 1")"; rc=$?
ck_rc "live 少一份 ⇒ 1" 1 "$rc"
ck_has "点名部署与两边数值" "alpha: manifest=2 live=0" "$out"

out="$(run "beta 1
monitoring blackbox 1")"; rc=$?
ck_rc "live 缺席 ⇒ 1" 1 "$rc"
ck_has "说清缺席那一侧" "alpha: manifest=2 live=absent" "$out"

# 清单没写 replicas：按 Kubernetes 的缺省 1 比。
cat >"$work/app/02-beta.yaml" <<'YAML'
apiVersion: apps/v1
kind: Deployment
metadata:
  name: beta
spec:
  template:
    spec:
      containers: []
YAML
out="$(run "alpha 2
beta 1
monitoring blackbox 1")"; rc=$?
ck_rc "没写 replicas 按缺省 1 ⇒ 0" 0 "$rc"

# prometheus 模式：三组序列都在。
out="$(run "alpha 2
beta 1
monitoring blackbox 1" --prometheus)"; rc=$?
ck_rc "prometheus 模式 ⇒ 0" 0 "$rc"
ck_has "声明那一侧" 'cogneva_deployment_replicas{deployment="alpha",source="manifest"} 2' "$out"
ck_has "live 那一侧" 'cogneva_deployment_replicas{deployment="alpha",source="live"} 2' "$out"
ck_has "漂移序列" 'cogneva_deployment_replica_drift{deployment="alpha"} 0' "$out"

# 清单目录不在：3，不是绿。
COGNEVA_DEPLOY_MANIFESTS="$work/nothing" bash "$producer" >/tmp/replica-drift-out 2>&1; rc=$?
ck_rc "清单目录不在 ⇒ 3" 3 "$rc"
ck_has "说清没判" "这一跑没判" "$(cat /tmp/replica-drift-out)"

# kubectl 读不到：3。
cat >"$work/fake-kubectl" <<'SH'
#!/usr/bin/env bash
exit 1
SH
chmod +x "$work/fake-kubectl"
out="$(COGNEVA_DEPLOY_MANIFESTS="$work" COGNEVA_KUBECTL="$work/fake-kubectl" bash "$producer" 2>&1)"; rc=$?
ck_rc "kubectl 读不到 ⇒ 3" 3 "$rc"
ck_has "不把它当成没有漂移" "不是没有漂移" "$out"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
