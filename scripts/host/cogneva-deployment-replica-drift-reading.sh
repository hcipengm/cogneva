#!/usr/bin/env bash
# reading: producer=deployment_replica_drift
# reading: series=cogneva_deployment_replicas,cogneva_deployment_replica_drift,cogneva_deployment_replica_drift_measured
# reading: note=每个 Deployment 的 live 副本数与清单声明逐一对上；对不上就点名部署与两边数值（2026-11-30 现场：cogneva-evolution 的 live 1 曾被带外改成 0，而清单声明 1，部署器自己在那个 Pod 里，于是没有东西再核对它）
# 部署副本数漂移：清单声明几份、live 几份，逐部署比对。
#
# 为什么要有它：2026-11-30 现场，`cogneva-evolution` 的 live `spec.replicas` 被带外
# （kubectl patch／set）改成 0，而树里的清单声明 1。部署器循环**就在那个 Pod 里**：把
# 副本改成 0 等于亲手关掉唯一会把它改回来的东西，而部署面此前没有任何读数看这个数。
# 发现它的是一次人肉 `get pods`，不是一条门。
#
# 判据只有一条：对每个清单里点名的 Deployment，live `spec.replicas` 必须等于清单里的
# 声明（清单没写就是 Kubernetes 的缺省 1）。live 有、清单没有的部署不在这一条里——监控
# 栈由 helm 装，它们的副本不归这棵静态清单管。
#
# 读不到与没有漂移分开：kubectl 读不到退 3 并一条序列都不印（`drift=0` 是判词，不是
# 默认值）；清单目录读不到同样退 3。
#
# 注入（只为夹具替换“从哪儿读”，不替判据）：
#   COGNEVA_DEPLOY_MANIFESTS   清单目录（默认本仓 `deploy/rendered/k3s-single`）
#   COGNEVA_DEPLOY_REPLICAS    live 读数，每行「<部署名> <副本数>」，代替 kubectl
#   COGNEVA_KUBECTL / COGNEVA_NS
# 用法：cogneva-deployment-replica-drift-reading.sh [--prometheus]
# 退出码：0 判了且无漂移；1 判了且有漂移；3 读不到（没判）。
set -uo pipefail

MODE="${1:-}"
case "$MODE" in
    ""|--prometheus) ;;
    *) echo "usage: $0 [--prometheus]" >&2; exit 2 ;;
esac

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
MANIFESTS="${COGNEVA_DEPLOY_MANIFESTS:-$ROOT/deploy/rendered/k3s-single}"
NS="${COGNEVA_NS:-cogneva}"
KUBECTL="${COGNEVA_KUBECTL:-sudo -n kubectl}"

unreadable() {
    echo "deployment-replica-drift: $*——这一跑没判，不是没有漂移" >&2
    exit 3
}

if [ ! -d "$MANIFESTS" ] && [ -f "$ROOT/deploy/scripts/lib/rendered-cache.sh" ]; then
    # shellcheck source=../../deploy/scripts/lib/rendered-cache.sh
    source "$ROOT/deploy/scripts/lib/rendered-cache.sh"
    ensure_rendered "$ROOT" >/dev/null 2>&1 || unreadable "渲染产物生成失败"
fi
[ -d "$MANIFESTS" ] || unreadable "清单目录不在：$MANIFESTS"

# 清单：每个 Deployment 的 name、replicas（缺省 1）与 namespace（缺省用读数的 NS）。
# namespace 必须按清单自己的来：`deploy/k3s/observability/manifests/` 下的部署落在
# `monitoring`，拿应用命名空间去比会把它们读成「清单有、live 没有」的假漂移。
manifest_rows() {
    python3 - "$MANIFESTS" "$NS" <<'PY'
import pathlib, re, sys
root = pathlib.Path(sys.argv[1])
default_ns = sys.argv[2]
for path in sorted(root.rglob("*.yaml")):
    text = path.read_text(encoding="utf-8", errors="replace")
    for doc in text.split("\n---"):
        if not re.search(r"^kind:\s*Deployment\s*$", doc, re.M):
            continue
        ns = re.search(r"^\s+namespace:\s*(\S+)", doc, re.M)
        name = re.search(r"^metadata:\s*\n(?:.*\n)*?\s+name:\s*(\S+)", doc, re.M)
        if not name:
            name = re.search(r"^\s+name:\s*(\S+)", doc, re.M)
        replicas = re.search(r"^spec:\s*\n(?:.*\n)*?\s+replicas:\s*(\d+)", doc, re.M)
        if not name:
            continue
        print(f"{name.group(1)}\t{replicas.group(1) if replicas else '1'}\t{ns.group(1) if ns else default_ns}")
PY
}

manifest="$(manifest_rows)" || unreadable "清单读不出"
[ -n "$manifest" ] || unreadable "清单里一个 Deployment 都没有（读法不对或目录选错）"

if [ -n "${COGNEVA_DEPLOY_REPLICAS:-}" ]; then
    # 每行「<部署名> <副本数>」或「<namespace> <部署名> <副本数>」。
    live="$(printf '%s\n' "$COGNEVA_DEPLOY_REPLICAS" | awk -v ns="${COGNEVA_DEPLOY_REPLICAS_NS:-cogneva}" 'NF==3{print $1"\t"$2"\t"$3} NF==2{print ns"\t"$1"\t"$2}')"
else
    live=""
    for ns in $(printf '%s\n' "$manifest" | awk -F'\t' '{print $3}' | sort -u); do
        rows="$($KUBECTL -n "$ns" get deploy -o jsonpath='{range .items[*]}{.metadata.name}{"\t"}{.spec.replicas}{"\n"}{end}' 2>/dev/null)" ||
            unreadable "kubectl 读不到命名空间 $ns 的 Deployment"
        live="$live$(printf '%s\n' "$rows" | awk -v ns="$ns" 'NF>=2{print ns"\t"$0}')
"
    done
fi
[ -n "$live" ] || unreadable "live 一个 Deployment 都没有（命名空间选错或 kubectl 没答）"

python3 - "$MODE" "$manifest" "$live" <<'PY'
import sys

mode, manifest_text, live_text = sys.argv[1], sys.argv[2], sys.argv[3]
manifest = {}
for line in manifest_text.splitlines():
    parts = line.split("\t")
    if len(parts) >= 2 and parts[0]:
        manifest[(parts[2] if len(parts) > 2 else "cogneva", parts[0])] = int(parts[1].strip() or "1")
live = {}
for line in live_text.splitlines():
    parts = line.split("\t")
    if len(parts) >= 3 and parts[1] and parts[2].strip().isdigit():
        live[(parts[0], parts[1])] = int(parts[2].strip())

rows = []
drift = 0
for (ns, name) in sorted(manifest):
    want = manifest[(ns, name)]
    got = live.get((ns, name))
    drifts = 1 if got is None or got != want else 0
    drift += drifts
    rows.append((name, want, got, drifts))
# live 有、清单没有的部署不在这里判：监控栈由 helm 装，它的 Deployment 不属于这棵
# 静态清单；把别人的账算成这条读数的漂移，会把一个正确的部署读成缺陷。

if mode == "--prometheus":
    print("# HELP cogneva_deployment_replicas Declared and live replica counts per Deployment")
    print("# TYPE cogneva_deployment_replicas gauge")
    for name, want, got, _ in rows:
        if want is not None:
            print(f'cogneva_deployment_replicas{{deployment="{name}",source="manifest"}} {want}')
        if got is not None:
            print(f'cogneva_deployment_replicas{{deployment="{name}",source="live"}} {got}')
    print("# HELP cogneva_deployment_replica_drift 1 when the live replica count differs from the manifest's declaration or the Deployment is absent")
    print("# TYPE cogneva_deployment_replica_drift gauge")
    for name, _, _, drifts in rows:
        print(f'cogneva_deployment_replica_drift{{deployment="{name}"}} {drifts}')
    print("# HELP cogneva_deployment_replica_drift_measured 1 when both sides were read this beat")
    print("# TYPE cogneva_deployment_replica_drift_measured gauge")
    print("cogneva_deployment_replica_drift_measured 1")
else:
    print(f"deployment_replica_drift_measured=1 deployments={len(manifest)} drift={drift}")
    for name, want, got, drifts in rows:
        if drifts:
            print(f"  drift {name}: manifest={want if want is not None else 'absent'} live={got if got is not None else 'absent'}")

sys.exit(1 if drift else 0)
PY
