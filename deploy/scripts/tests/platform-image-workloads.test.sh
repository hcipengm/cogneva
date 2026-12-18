#!/usr/bin/env bash
# lane: static
# 「这一趟会滚哪些工作负载」的判据来自交付树，不是脚本里的一份名单。
#
# 为什么要有这一格：镜像不只有几个 Deployment 在用——宿主账本 / 进程普查 /
# 声明仓是 DaemonSet，注册仓的卷走查是边车。名单里没有它们时，换版不滚它们，
# 而脚本末尾的「均运行新镜像」/「全部节点已导入」照样成立：它们的「已更新」与
# 「根本没查」在读数上分不开，旧二进制于是一直跑下去。所以这里判的不是「名单
# 对不对」，是「名单还在不在」——任一调用方退回写死几个名字，它就与另一方的
# 读数对不上，这一格先红。
set -uo pipefail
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
helper="${repo}/deploy/scripts/platform-image-workloads.sh"
swap="${repo}/deploy/observability/ops/swap-image.sh"

pass=0
fail=0
ok()  { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$1" >&2; fail=$((fail + 1)); }

for f in "$helper" "$swap"; do
    [ -f "$f" ] || { bad "脚本不在树上：$f"; exit 1; }
done

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# 一棵夹具树：两个调用方都从自己所在的树去找这份判定，所以两者都要在。
fixture_tree() {
    mkdir -p "$1/deploy/k3s" "$1/deploy/scripts" "$1/deploy/observability/ops" "$1/deploy/rendered/k3s-single"
    cp "$helper" "$1/deploy/scripts/platform-image-workloads.sh"
    cp "$swap" "$1/deploy/observability/ops/swap-image.sh"
}

# 1. 真树：DaemonSet 与边车都在集合里，不只是几个 Deployment。
out="$(bash "$swap" --list-workloads 2>&1)"
rc=$?
if [ "$rc" -eq 0 ] \
   && printf '%s\n' "$out" | grep -q '^DaemonSet	cogneva-claim-store	claim-store$' \
   && printf '%s\n' "$out" | grep -q '^Deployment	cogneva	cogneva$' \
   && printf '%s\n' "$out" | grep -q 'volume-walker'; then
    ok "真树里读出了 DaemonSet 与边车，不只是几个 Deployment"
else
    bad "--list-workloads 没读全（rc=$rc）：$(printf '%s' "$out" | tr '\n' ' ')"
fi
if printf '%s\n' "$out" | grep -q 'postgres'; then
    bad "第三方镜像的工作负载也进了滚动集合：postgres"
else
    ok "只收跑着本项目镜像的容器，postgres 这类第三方镜像不进集合"
fi
# redis 只有 initContainer 用本镜像：它跟着所属 StatefulSet 一起换，单独 set image
# 会为一个不常驻的进程重启数据存储。
if printf '%s\n' "$out" | grep -q 'aof-repair'; then
    bad "initContainer 进了常驻滚动集合（aof-repair）：会为一次性的修复进程重启 redis"
else
    ok "initContainer 不进常驻集合（redis 的 aof-repair 不在里面）"
fi

# 2. 换版脚本直接调用的就是这份 helper：同一棵树、同一件事只有一个答案。
helper_out="$(bash "$helper" 2>&1)"
if [ "$helper_out" = "$(printf '%s\n' "$out")" ]; then
    ok "换版脚本读到的集合与 helper 一致（同一棵树只有一个答案）"
else
    bad "换版脚本与 helper 的集合不一致：
    换版: $(printf '%s' "$out" | tr '\n' ' ')
    helper: $(printf '%s' "$helper_out" | tr '\n' ' ')"
fi

# 3. 夹具树：清单里新加一个 DaemonSet，它必须自己出现在集合里。
FIX="$WORK/fixture"
fixture_tree "$FIX"
cat > "$FIX/deploy/rendered/k3s-single/10-extra.yaml" <<'EOF'
kind: DaemonSet
metadata:
  name: cogneva-branch-watcher
spec:
  template:
    spec:
      containers:
        - name: branch-watcher
          image: localhost:30500/cogneva:local
EOF
# 同一个文件里放三种不该进来的：第三方镜像、CronJob（每次起 Pod 自己拉新签）、
# 只出现在 initContainers 里的容器。
cat > "$FIX/deploy/rendered/k3s-single/20-not-rolled.yaml" <<'EOF'
kind: Deployment
metadata:
  name: postgres
spec:
  template:
    spec:
      containers:
        - name: postgres
          image: postgres:16
---
kind: CronJob
metadata:
  name: cogneva-backup
spec:
  jobTemplate:
    spec:
      template:
        spec:
          containers:
            - name: backup
              image: localhost:30500/cogneva:local
---
kind: StatefulSet
metadata:
  name: redis
spec:
  template:
    spec:
      initContainers:
        - name: aof-repair
          image: localhost:30500/cogneva:local
      containers:
        - name: redis
          image: redis:7
EOF

out="$(bash "$FIX/deploy/observability/ops/swap-image.sh" --list-workloads 2>&1)"
rc=$?
if [ "$rc" -eq 0 ] \
   && printf '%s\n' "$out" | grep -q '^DaemonSet	cogneva-branch-watcher	branch-watcher$' \
   && [ "$(printf '%s\n' "$out" | wc -l)" -eq 1 ]; then
    ok "清单里新增的工作负载自己进了集合，另外三种形状都没进来"
else
    bad "夹具树那一趟不对（rc=$rc）：$(printf '%s' "$out" | tr '\n' ' ')"
fi
helper_out="$(bash "$FIX/deploy/scripts/platform-image-workloads.sh" 2>&1)"
if [ "$helper_out" = "$(printf '%s\n' "$out")" ]; then
    ok "夹具树里换版脚本与 helper 同样读到同一份集合"
else
    bad "夹具树上换版脚本与 helper 分叉了：换版=[$(printf '%s' "$out" | tr '\n' ' ')] helper=[$(printf '%s' "$helper_out" | tr '\n' ' ')]"
fi

# 4. 一棵读不出任何工作负载的树：必须是「判不了」而不是「没有要滚的」。
EMPTY="$WORK/empty"
fixture_tree "$EMPTY"
printf 'kind: ConfigMap\nmetadata:\n  name: nothing\n' \
    > "$EMPTY/deploy/rendered/k3s-single/10-configmap.yaml"
out="$(bash "$EMPTY/deploy/observability/ops/swap-image.sh" --list-workloads 2>&1)"
rc=$?
if [ "$rc" -eq 2 ] && printf '%s' "$out" | grep -q '判不了该滚谁'; then
    ok "空树是「判不了该滚谁」，不是一次静默的空滚动（swap-image.sh）"
else
    bad "空树没有判不了（rc=$rc，swap-image.sh）：$(printf '%s' "$out" | tr '\n' ' ')"
fi
out="$(bash "$EMPTY/deploy/scripts/platform-image-workloads.sh" 2>&1)"
rc=$?
if [ "$rc" -eq 2 ] && printf '%s' "$out" | grep -q '判不了该滚谁'; then
    ok "空树是「判不了该滚谁」，不是一次静默的空滚动（platform-image-workloads.sh）"
else
    bad "空树没有判不了（rc=$rc，platform-image-workloads.sh）：$(printf '%s' "$out" | tr '\n' ' ')"
fi

# 5. 清单目录根本不在：同样是判不了，不是空集合。
out="$(bash "$helper" "$WORK/no-such-dir" 2>&1)"
rc=$?
if [ "$rc" -eq 2 ] && printf '%s' "$out" | grep -q '判不了该滚谁'; then
    ok "目录不在时也是「判不了该滚谁」"
else
    bad "目录不在时没有判不了（rc=$rc）：$(printf '%s' "$out" | tr '\n' ' ')"
fi

printf '\nplatform-image-workloads.test: %s passed, %s failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
