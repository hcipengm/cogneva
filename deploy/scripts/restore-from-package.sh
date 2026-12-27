#!/usr/bin/env bash
# 换机/重装恢复：把 `cogneva backup` 产出的 tar.zst 包恢复到目标集群。
#
# 前置：本机 kubectl 已指向目标集群；包文件在本机。顺序是身份先行——
# 从 manifest 恢复实例身份（其余凭证不进包，由归属方重新生成或签发），
# 再要求集群已完成正常安装（bootstrap/helm，表结构由迁移建好），
# 最后用一次性 Job 把数据灌回去并滚动重启业务部署。
#
# 用法：deploy/scripts/restore-from-package.sh <cogneva-backup-*.tar.zst> [命名空间]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
PKG="${1:-}"
NS="${2:-cogneva}"
# 数据面端口：与 chart 的 backends.*.port 是同一个事实。默认值就是 chart 的默认值；
# 部署把端口挪过之后，恢复这条路要跟着挪——写死一个数时它会去连一个没人听的端口，
# 而「连不上」与「包坏了」在恢复日志里读起来一样。
PG_PORT="${COGNEVA_PG_PORT:-5432}"
QDRANT_PORT="${COGNEVA_QDRANT_PORT:-6333}"

# 这条恢复路上等的四个上限，各自按**等的是什么**取名，不并成一个「超时」：库里
# 的包越大，等的只有恢复 Job；节点慢，等的只有工作负载。抬一个不该拖长其余三个。
# 单位都是秒。
WAIT_WORKLOAD_SECS="${COGNEVA_RESTORE_WAIT_WORKLOAD_SECS:-300}"   # 工作负载就绪/旧 Pod 退场
WAIT_STAGE_POD_SECS="${COGNEVA_RESTORE_WAIT_STAGE_POD_SECS:-180}"  # 版本探针/恢复 Pod 变成 Ready
WAIT_JOB_SECS="${COGNEVA_RESTORE_WAIT_JOB_SECS:-1800}"             # 恢复 Job 跑完
POLL_INTERVAL_SECS="${COGNEVA_RESTORE_POLL_INTERVAL_SECS:-1}"      # 两轮查询之间歇多久

if [ -z "$PKG" ] || [ ! -f "$PKG" ]; then
    echo "用法: $0 <cogneva-backup-*.tar.zst> [命名空间，默认 cogneva]" >&2
    exit 2
fi
command -v kubectl >/dev/null || { echo "缺少 kubectl" >&2; exit 2; }

BASE="$(basename "$PKG")"
STAGE_POD="cogneva-restore-stage"
# 调用方可以把名字定下来（空白机恢复要把 Job 名写进回执、事后按名字取日志）；
# 没给就按时刻取一个。
JOB_NAME="${COGNEVA_RESTORE_JOB_NAME:-cogneva-restore-$(date +%s)}"

TMP="$(mktemp -d)"
# 写者缩下去之后，任何一步失败都不能悄悄把它们停在 0 副本上：那是一条「装是装完了，
# 但服务全没起」的结局，而现场只看到脚本退出码非 0。恢复失败时**故意**不放行（半装
# 的数据不该被拿去服务），但必须把「现在是停着的、怎么放」喊出来。
APP_REPLICAS=()
RESUMED=0
STANDBY_CRON_SUSPENDED=0
cleanup() {
    local rc=$?
    rm -rf "$TMP"
    if [ "$rc" -ne 0 ] && [ "${#APP_REPLICAS[@]}" -gt 0 ] && [ "$RESUMED" -ne 1 ]; then
        echo "==> 业务部署仍是 0 副本（恢复没走完，故意不放行）。原副本数：${APP_REPLICAS[*]}" >&2
        echo "    修好后重跑本脚本即可；要手工放行：kubectl -n $NS scale --replicas=<数> deployment/<名字>" >&2
    fi
    if [ "$STANDBY_CRON_SUSPENDED" = 1 ]; then
        if ! kubectl -n "$NS" patch cronjob evolution-standby-reconcile --type merge \
            -p '{"spec":{"suspend":false}}' >/dev/null 2>&1; then
            echo "==> 未能解除 evolution-standby-reconcile 的 suspend；standby 不会自动接管，请手工解除" >&2
        fi
    fi
}
trap cleanup EXIT
package_is_encrypted() {
    python3 -I -c 'import sys; raise SystemExit(0 if open(sys.argv[1], "rb").read(21) == b"COGNEVA-BACKUP-ENC-1\n" else 1)' "$1"
}
ensure_package_key() {
    package_is_encrypted "$PKG" || return 0
    if [ -z "${COGNEVA_BACKUP_PACKAGE_KEY:-}" ]; then
        COGNEVA_BACKUP_PACKAGE_KEY="$(kubectl -n "$NS" get secret cogneva-secrets \
            -o jsonpath='{.data.backup-package-key}' 2>/dev/null | base64 -d 2>/dev/null || true)"
    fi
    if [ -z "${COGNEVA_BACKUP_PACKAGE_KEY:-}" ]; then
        echo "包是加密的，但 COGNEVA_BACKUP_PACKAGE_KEY 未设置且集群 Secret 里没有 backup-package-key" >&2
        exit 1
    fi
    export COGNEVA_BACKUP_PACKAGE_KEY
    # 空白机刚装的集群会生成一把新口令；恢复 Job 与后续演练都要用旧包的这一把，
    # 所以把操作者给的/本机取到的口令写回集群 Secret（只写有包口令这一把）。
    local current patch
    current="$(kubectl -n "$NS" get secret cogneva-secrets \
        -o jsonpath='{.data.backup-package-key}' 2>/dev/null | base64 -d 2>/dev/null || true)"
    if [ "$current" != "$COGNEVA_BACKUP_PACKAGE_KEY" ]; then
        patch="$(PACKAGE_KEY="$COGNEVA_BACKUP_PACKAGE_KEY" python3 -I -c \
            'import json, os; print(json.dumps({"stringData": {"backup-package-key": os.environ["PACKAGE_KEY"]}}))')"
        printf '%s' "$patch" \
            | kubectl -n "$NS" patch secret cogneva-secrets --type merge --patch-file /dev/stdin >/dev/null
        echo "    已把包口令写回集群 Secret（恢复 Job 与演练用这一把解密旧包）" >&2
    fi
}
extract_package() {
    if package_is_encrypted "$PKG"; then
        python3 -I "$ROOT/deploy/scripts/lib/decrypt-backup-package.py" "$PKG" \
            | tar --zstd -xf - -C "$TMP"
    else
        tar --zstd -xf "$PKG" -C "$TMP"
    fi
}
ensure_package_key
extract_package
# 包内顶层目录名 = 包名去掉 .tar.zst 后缀。
PKG_DIR="$TMP/${BASE%.tar.zst}"
[ -f "$PKG_DIR/manifest.json" ] || { echo "包内缺少 manifest.json，不是有效备份包" >&2; exit 1; }
if ! python3 -I -c 'import json,sys; json.load(open(sys.argv[1]))' "$PKG_DIR/manifest.json"; then
    echo "manifest.json 不是合法 JSON，拒绝在清单损坏时恢复" >&2
    exit 1
fi
echo "==> 包清单："
cat "$PKG_DIR/manifest.json"
# 出包那一版的源码 rev。代次判据用它，不用镜像 tag —— tag 是派生的，可以改。
PKG_REV="$(python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); print(m.get("revision") or "")' "$PKG_DIR/manifest.json")"

echo "==> 1/4 创建命名空间并恢复实例身份"
kubectl create namespace "$NS" --dry-run=client -o yaml | kubectl apply -f -
# secret-restore: start
# 凭证永不进包：包内没有 Secret 清单是正常形状，不是有损面。实例身份从
# manifest 的 instance_fingerprint 写回；旧包里残留的 secrets/*.yaml 只告警并忽略，
# 其余内部密钥由安装路径重新生成，带外凭证由向导或外部密钥系统重新签发。
instance_fingerprint_from_manifest() {
    python3 -I -c '
import json, re, sys
try:
    manifest = json.load(open(sys.argv[1]))
except Exception as exc:
    print(f"manifest.json 读不出来：{exc}", file=sys.stderr)
    raise SystemExit(2)
fp = str(manifest.get("instance_fingerprint") or "").strip()
if not re.fullmatch(r"[0-9a-fA-F]{64}", fp):
    print(f"manifest 没有可用的 instance_fingerprint（读到 {fp!r}）：实例身份无法恢复", file=sys.stderr)
    raise SystemExit(1)
print(fp)
' "$1"
}
restore_instance_identity() {
    local pkg_dir="$1" fp patch
    if [ -d "$pkg_dir/secrets" ] && compgen -G "$pkg_dir/secrets/*.yaml" >/dev/null; then
        echo "    包内带有旧版 Secret 清单；按终态不再从备份包恢复凭证，这些清单将被忽略" >&2
    fi
    fp="$(instance_fingerprint_from_manifest "$pkg_dir/manifest.json")" || return 1
    if kubectl -n "$NS" get secret cogneva-secrets >/dev/null 2>&1; then
        patch="$(python3 -I -c 'import json,sys; print(json.dumps({"stringData":{"instance-fingerprint":sys.argv[1]}}))' "$fp")"
        kubectl -n "$NS" patch secret cogneva-secrets --type merge -p "$patch" >/dev/null
    else
        kubectl -n "$NS" create secret generic cogneva-secrets --from-literal=instance-fingerprint="$fp" >/dev/null
    fi
    echo "    实例身份已按 manifest 写回（instance-fingerprint）；其余凭证由归属方重新生成或签发"
}
# secret-restore: end
restore_instance_identity "$PKG_DIR" || exit 1

echo "==> 1b/4 恢复控制面渲染清单"
if [ -f "$PKG_DIR/render/manifests.yaml" ]; then
    expected="$(python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); print((m.get("rendered_manifests") or {}).get("sha256", ""))' "$PKG_DIR/manifest.json" 2>/dev/null || true)"
    if [ -z "$expected" ]; then
        echo "包内有 render/manifests.yaml 但 manifest 没有 rendered_manifests.sha256，拒绝未校验 apply" >&2
        exit 1
    fi
    actual="$(sha256sum "$PKG_DIR/render/manifests.yaml" | awk '{print $1}')"
    [ "$actual" = "$expected" ] || {
        echo "render/manifests.yaml sha256 与 manifest 不符：$actual != $expected" >&2
        exit 1
    }
    kubectl apply --server-side --force-conflicts -f "$PKG_DIR/render/manifests.yaml"
    echo "    render/manifests.yaml 已应用"
else
    if ! declared="$(python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); print(1 if m.get("rendered_manifests") else 0)' "$PKG_DIR/manifest.json")"; then
        echo "manifest.json 读不出来，拒绝在控制面清单情况不明时继续恢复" >&2
        exit 1
    fi
    if [ "$declared" = 1 ]; then
        echo "manifest 声明了 rendered_manifests 但包内没有 render/manifests.yaml，拒绝静默跳过控制面" >&2
        exit 1
    fi
    echo "    包内没有 render/manifests.yaml：控制面清单未恢复（manifest 的 rendered-manifests 有损面会点名）"
fi

echo "==> 2/4 等待正常安装就绪（postgres / qdrant）"
if ! kubectl -n "$NS" get deployment cogneva >/dev/null 2>&1; then
    echo "命名空间 $NS 内没有 cogneva 部署——先跑 bootstrap/helm 完成正常安装，再执行本脚本" >&2
    exit 1
fi
# The data backends have different workload kinds per profile: a single
# Deployment in the small profiles, a StatefulSet on the multi-site profile
# (Patroni pair and Qdrant cluster). Wait for whichever this install declared
# instead of assuming one spelling.
wait_ready_workload() {
    local target kind name
    for target in "$@"; do
        kind="${target%%/*}"
        name="${target#*/}"
        if kubectl -n "$NS" get "$kind" "$name" >/dev/null 2>&1; then
            kubectl -n "$NS" rollout status "$target" --timeout="${WAIT_WORKLOAD_SECS}s"
            return 0
        fi
    done
    echo "找不到就绪目标：$*（先完成正常安装，再执行本脚本）" >&2
    return 1
}
wait_ready_workload deployment/postgres statefulset/patroni
wait_ready_workload deployment/qdrant statefulset/qdrant-cluster

# Which database identity does this install have? The plain Postgres image
# seeds a cog_user superuser from pg-password; the Patroni pair bootstraps a
# `postgres` superuser carrying the password in patroni-credentials. Using the
# wrong pair fails at authentication before the restore Job can write a row.
PG_USER="cog_user"
PG_PASSWORD_SECRET="cogneva-secrets"
PG_PASSWORD_KEY="pg-password"
MULTI=0
if kubectl -n "$NS" get statefulset patroni >/dev/null 2>&1; then
    MULTI=1
    PG_USER="${COGNEVA_RESTORE_PG_USER:-postgres}"
    PG_PASSWORD_SECRET="${COGNEVA_RESTORE_PG_PASSWORD_SECRET:-patroni-credentials}"
    PG_PASSWORD_KEY="${COGNEVA_RESTORE_PG_PASSWORD_KEY:-superuser-password}"
fi

# 用运行中的业务镜像做恢复载体：集群内必然拉得到，版本与部署面一致。
IMAGE="$(kubectl -n "$NS" get deployment cogneva -o jsonpath='{.spec.template.spec.containers[0].image}')"
# The application data claim follows the live deployment: single uses
# cogneva-data-pvc, multi-site renamed it to app-data-new during the volume
# migration. A transcribed name restores the objects into a claim no workload
# mounts.
DATA_CLAIM="$(kubectl -n "$NS" get deployment cogneva \
    -o jsonpath='{.spec.template.spec.volumes[?(@.name=="app-data")].persistentVolumeClaim.claimName}' 2>/dev/null || true)"
[ -n "$DATA_CLAIM" ] || {
    echo "无法从 deployment/cogneva 读出 app-data 卷的 claimName；拒绝猜测恢复目标卷" >&2
    exit 1
}

# The set is read from the cluster rather than transcribed: what the restore gives
# back is the persistent layer, and the deployments that have to replay in-memory
# state are the ones running an image this project publishes -- a set that grows.
# A transcribed list keeps working when it grows and skips the new deployment in
# silence: the restore reports success while that deployment still holds the state
# it had before. The repository name comes from the same $IMAGE read above (digest
# and tag stripped), so the registry prefix and the rev tag follow the live cluster
# instead of being maintained here.
# rollout-set: start
IMAGE_REPO="$(printf '%s' "$IMAGE" | sed -E 's/@.*$//; s/:[^/]*$//')"
APP_DEPLOYMENTS=()
while IFS=$'\t' read -r name images; do
    [ -n "$name" ] || continue
    read -ra imgs <<<"$images"
    for img in "${imgs[@]}"; do
        repo="$(printf '%s' "$img" | sed -E 's/@.*$//; s/:[^/]*$//')"
        if [ "$repo" = "$IMAGE_REPO" ]; then
            APP_DEPLOYMENTS+=("$name")
            break
        fi
    done
done < <(kubectl -n "$NS" get deploy \
    -o jsonpath='{range .items[*]}{.metadata.name}{"\t"}{range .spec.template.spec.containers[*]}{.image}{" "}{end}{"\n"}{end}')
if [ "${#APP_DEPLOYMENTS[@]}" -eq 0 ]; then
    echo "No deployment runs this project's image ($IMAGE_REPO); the restore would leave every" \
        "in-memory state unreplayed" >&2
    exit 1
fi
# rollout-set: end

# 写者必须先后退。恢复写的是持久层，而读同一批数据的进程此刻还在跑：写者不停，
# 恢复回去的字节与它们手里那份内存态就没有先后关系，恢复「成功」之后它们继续按
# 旧状态写同一张表；进化 Pod 还握着策略库所在的卷，恢复写进去的版本文件可能被它
# 下一轮覆盖。所以先把这些部署缩到 0，等 Pod 真的没了再动数据。
#
# 集合只算一次：下面缩容、放行都用上面那一份，不在两处各读一遍集群（两处会漂）。
# quiesce: start
APP_REPLICAS=()
quiesce_writers() {
    local d r sel
    for d in "${APP_DEPLOYMENTS[@]}"; do
        r="$(kubectl -n "$NS" get deploy "$d" -o jsonpath='{.spec.replicas}')"
        APP_REPLICAS+=("$d=${r:-1}")
        kubectl -n "$NS" scale --replicas=0 "deployment/$d" >/dev/null
    done
    # 缩容是异步的：desired 变 0 时 Pod 还在正常退出，此刻开恢复会和它们抢同一块卷。
    # 按 Deployment 自己的 selector 等 Pod 全消失；卷是 RWO，最后一个读者走了才挂得上。
    for d in "${APP_DEPLOYMENTS[@]}"; do
        sel="$(kubectl -n "$NS" get deploy "$d" \
            -o jsonpath='{range $k,$v := .spec.selector.matchLabels}{$k}={$v},{end}')"
        sel="${sel%,}"
        if kubectl -n "$NS" get pods -l "$sel" -o name 2>/dev/null | grep -q .; then
            kubectl -n "$NS" wait --for=delete pod -l "$sel" --timeout="${WAIT_WORKLOAD_SECS}s" >/dev/null
        fi
    done
    # 走到这里＝每个部署的 Pod 都等没了（等超时会被 set -e 带走），所以这一行是
    # 读数而不是声明。原副本数一并印出来：回执与日志里能对上「待会儿要放回几个」。
    echo "    writers_running=0 originals: ${APP_REPLICAS[*]}"
}
resume_writers() {
    local pair d r
    for pair in "${APP_REPLICAS[@]}"; do
        d="${pair%%=*}"
        r="${pair##*=}"
        kubectl -n "$NS" scale --replicas="$r" "deployment/$d" >/dev/null
    done
    # 从 0 起回来的 Pod 是新的，本身就把内存态重放了一遍，不再额外 restart。
    for pair in "${APP_REPLICAS[@]}"; do
        d="${pair%%=*}"
        kubectl -n "$NS" rollout status "deployment/$d" --timeout="${WAIT_WORKLOAD_SECS}s"
    done
    RESUMED=1
}
# quiesce: end

# 独立 SeaweedFS 卷也归停写者：恢复会写回它，不能让它和恢复 Job 同时碰同一块 RWO 卷。
if [ "$MULTI" = 0 ] && kubectl -n "$NS" get pvc seaweedfs-pvc >/dev/null 2>&1 \
    && kubectl -n "$NS" get deploy seaweedfs >/dev/null 2>&1; then
    APP_DEPLOYMENTS+=("seaweedfs")
fi

echo "==> 3/4 停写者、上传包到备份卷并跑恢复 Job（镜像 $IMAGE）"
quiesce_writers

# The evolution standby reconciler watches the advisory lease; with the primary
# quiesced the lease frees and the reconciler would scale a second evolution
# process up in the middle of the restore. Suspend it while writers are down.
if kubectl -n "$NS" get cronjob evolution-standby-reconcile >/dev/null 2>&1; then
    suspend="$(kubectl -n "$NS" get cronjob evolution-standby-reconcile \
        -o jsonpath='{.spec.suspend}' 2>/dev/null || true)"
    if [ "$suspend" != "true" ]; then
        kubectl -n "$NS" patch cronjob evolution-standby-reconcile --type merge \
            -p '{"spec":{"suspend":true}}' >/dev/null
        STANDBY_CRON_SUSPENDED=1
    fi
fi

# 恢复 Job 跑的就是这份镜像，所以代次比对要问它自己，而不是问 tag：tag 是派生
# 的，可以改；二进制里 baked 的那个 rev 才是代码状态。问不到就跳过，退回显式接受。
# 一个短命 probe Pod 只跑 --version，不挂任何数据卷，所以不会被卷的节点亲和卡住。
kubectl -n "$NS" delete pod "$STAGE_POD" --ignore-not-found --wait=true >/dev/null 2>&1 || true
kubectl -n "$NS" run "$STAGE_POD" --restart=Never --image="$IMAGE" \
    --command -- /opt/cogneva/cogneva --version >/dev/null 2>&1 || true
probe_attempt=0
while [ "$(kubectl -n "$NS" get pod "$STAGE_POD" -o jsonpath='{.status.phase}' 2>/dev/null || true)" != "Succeeded" ]; do
    probe_attempt=$((probe_attempt + 1))
    [ "$probe_attempt" -lt "${WAIT_STAGE_POD_SECS}" ] || break
    # not-a-bound: 等一次性版本探针 Pod 收敛的轮询节拍，只决定多久看一次；180 次到点即放弃
    sleep "${POLL_INTERVAL_SECS}"
done
IMAGE_REV="$(kubectl -n "$NS" logs "$STAGE_POD" 2>/dev/null \
    | sed -n 's/.*(rev \(.*\))$/\1/p' | tr -d '[:space:]' || true)"
kubectl -n "$NS" delete pod "$STAGE_POD" --ignore-not-found --wait=true >/dev/null 2>&1 || true

# 产物层写回：包里按数据根带了策略库与决策统计，恢复 Job 就必须每个根都挂得到。
# 少挂一个根，恢复端会因为「包里有这个根、给不出目标路径」直接失败——这是有意
# 的：静默少写一份，换机后那套进化状态就是空的，而回执说成功。
EVOLUTION_ENV=""
EVOLUTION_MOUNTS=""
EVOLUTION_VOLUMES=""
EVOLUTION_AFFINITY=""
# The evolution data claim is read off the live deployment's app-data volume.
# If the deployment exists but that claim cannot be read, refuse to guess a
# stale/promoted name; only an absent deployment keeps the pre-migration name.
EVOLUTION_DATA_CLAIM="$(kubectl -n "$NS" get deployment cogneva-evolution \
    -o jsonpath='{.spec.template.spec.volumes[?(@.name=="app-data")].persistentVolumeClaim.claimName}' 2>/dev/null || true)"
if [ -z "$EVOLUTION_DATA_CLAIM" ]; then
    if kubectl -n "$NS" get deployment cogneva-evolution >/dev/null 2>&1; then
        echo "无法从 deployment/cogneva-evolution 读出 app-data 卷的 claimName；拒绝猜测恢复目标卷" >&2
        exit 1
    fi
    EVOLUTION_DATA_CLAIM=cogneva-evolution-data-pvc
fi
if kubectl -n "$NS" get pvc "$EVOLUTION_DATA_CLAIM" >/dev/null 2>&1; then
    EVOLUTION_ENV='            - name: COGNEVA_RESTORE_EXTRA_DATA_ROOTS
              value: "evolution=/var/lib/cogneva-evolution-data"'
    EVOLUTION_MOUNTS='            - name: evolution-data
              mountPath: /var/lib/cogneva-evolution-data'
    EVOLUTION_VOLUMES="        - name: evolution-data
          persistentVolumeClaim:
            claimName: $EVOLUTION_DATA_CLAIM"
    # 进化卷是 RWO：只有与持有它的 Pod 落在同一节点才挂得上。进化 Pod 不在场时
    # 加这条会让 Job 永远调度不上（required 亲和找不到目标），所以只在场才钉。
    if kubectl -n "$NS" get pods \
        -l app.kubernetes.io/name=cogneva-evolution,app.kubernetes.io/component=evolution \
        -o name | grep -q .; then
        EVOLUTION_AFFINITY='      affinity:
        podAffinity:
          requiredDuringSchedulingIgnoredDuringExecution:
            - labelSelector:
                matchLabels:
                  app.kubernetes.io/name: cogneva-evolution
                  app.kubernetes.io/component: evolution
              topologyKey: kubernetes.io/hostname'
    fi
fi

# 进化 bare 仓的落点：跟着目标部署自己的声明走（pvc / hostPath 两种模式）。
# 包里那份 bundle 由恢复 Job 种回去，且必须发生在写者重新启动之前——它此刻
# 正被停在 0 副本上。
GIT_ENV=""
GIT_MOUNTS=""
GIT_VOLUMES=""
GIT_VOLUME_JSON="$(kubectl -n "$NS" get deployment cogneva-evolution \
    -o jsonpath='{.spec.template.spec.volumes[?(@.name=="git-remote")]}' 2>/dev/null || true)"
if printf '%s' "$GIT_VOLUME_JSON" | grep -q '"persistentVolumeClaim"'; then
    GIT_CLAIM="$(printf '%s' "$GIT_VOLUME_JSON" | python3 -c \
        'import json,sys; print(json.load(sys.stdin)["persistentVolumeClaim"]["claimName"])' 2>/dev/null || true)"
    [ -n "$GIT_CLAIM" ] || GIT_CLAIM=cogneva-git-remote-pvc
    GIT_VOLUMES="        - name: git-remote
          persistentVolumeClaim:
            claimName: $GIT_CLAIM"
elif printf '%s' "$GIT_VOLUME_JSON" | grep -q '"hostPath"'; then
    GIT_HOST_PATH="$(printf '%s' "$GIT_VOLUME_JSON" | python3 -c \
        'import json,sys; print(json.load(sys.stdin)["hostPath"]["path"])' 2>/dev/null || true)"
    if [ -n "$GIT_HOST_PATH" ]; then
        GIT_VOLUMES="        - name: git-remote
          hostPath:
            path: \"$GIT_HOST_PATH\""
    fi
fi
if [ -n "$GIT_VOLUMES" ]; then
    GIT_ENV='            - name: COGNEVA_RESTORE_GIT_REMOTE_DIR
              value: "/git-remote"'
    GIT_MOUNTS='            - name: git-remote
              mountPath: /git-remote'
fi

# 代次：包 rev 必须被恢复镜像的 rev 包含，不是字符串相等。仓库在宿主上，所以
# 「包含」这件事只能在这里用 git 回答；证明的两个 rev 一起交给 Job，它核对证明
# 说的正是眼前的包与自己。包更新（或宿主上没有那段历史）时证明不出来，仍旧
# 退回显式接受，并在下面说清楚为什么。
#
# 抽成函数是为了单独跑得动：这段唯一的产物是「交给 Job 的两条 env」，证明不出来时
# 产物为空、只印原因。产物走 stdout、人读的话走 stderr，判据才钉得住方向——
# 否则「向前放了、向后也放」在输出里长得一样。
# ancestry: start
ancestry_proof_env() { # 读 PKG_REV / IMAGE_REV / ROOT：能证明包含关系就打印 env；证明不出来返回 1
    [ -n "$PKG_REV" ] && [ -n "$IMAGE_REV" ] && [ "$PKG_REV" != "$IMAGE_REV" ] || return 0
    if command -v git >/dev/null 2>&1 \
        && git -C "$ROOT" cat-file -e "${IMAGE_REV}^{commit}" 2>/dev/null \
        && git -C "$ROOT" merge-base --is-ancestor "$PKG_REV" "$IMAGE_REV" 2>/dev/null; then
        echo "    代次：包 rev $PKG_REV 是恢复镜像 $IMAGE_REV 的祖先，按前进方向安装" >&2
        printf '            - name: COGNEVA_RESTORE_ANCESTRY_PACKAGE_REV\n              value: "%s"\n            - name: COGNEVA_RESTORE_ANCESTRY_SOURCE_REV\n              value: "%s"\n' \
            "$PKG_REV" "$IMAGE_REV"
        return 0
    fi
    echo "    代次：证明不了包 rev $PKG_REV 是恢复镜像 $IMAGE_REV 的祖先（源码更旧或宿主上没有那段历史）；要恢复请显式设 COGNEVA_RESTORE_ACCEPT_REV_MISMATCH=1" >&2
    return 1
}
# ancestry: end
ANCESTRY_ENV="$(ancestry_proof_env)" || true

# 独立 SeaweedFS：单机 profile 的恢复 Job 把卷挂进来并写回；多站 profile 的
# SeaweedFS 卷在另一台节点上，恢复 Job 改走同一个 S3 接口把对象写回运行中的
# SeaweedFS，因此不能把 seaweedfs 部署停掉。两条路都按清单的字节数与文件数对账。
SEAWEEDFS_ENV=""
SEAWEEDFS_MOUNTS=""
SEAWEEDFS_INIT_MOUNTS=""
SEAWEEDFS_VOLUMES=""
SEAWEEDFS_CHOWN=""
if [ "$MULTI" = 1 ]; then
    SEAWEEDFS_ENV='            - name: COGNEVA_RESTORE_SEAWEEDFS_OBJECT_STORE
              value: "1"
            - name: COGNEVA_CONFIG_PATH
              value: /etc/cogneva/cogneva.json
            - name: S3_ACCESS_KEY
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: s3-access-key
            - name: S3_SECRET_KEY
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: s3-secret-key'
    SEAWEEDFS_MOUNTS='            - name: cogneva-json
              mountPath: /etc/cogneva
              readOnly: true'
    SEAWEEDFS_VOLUMES='        - name: cogneva-json
          configMap:
            name: cogneva-json'
elif kubectl -n "$NS" get pvc seaweedfs-pvc >/dev/null 2>&1; then
    SEL_CLAIM_JSON="$(kubectl -n "$NS" get deploy seaweedfs         -o jsonpath='{.spec.template.spec.volumes[?(@.name=="data")].persistentVolumeClaim.claimName}' 2>/dev/null || true)"
    [ -n "$SEL_CLAIM_JSON" ] || SEL_CLAIM_JSON=seaweedfs-pvc
    SEAWEEDFS_ENV='            - name: COGNEVA_RESTORE_SEAWEEDFS_DIR
              value: "/seaweedfs"'
    SEAWEEDFS_MOUNTS='            - name: seaweedfs
              mountPath: /seaweedfs'
    SEAWEEDFS_INIT_MOUNTS='            - name: seaweedfs
              mountPath: /seaweedfs'
    SEAWEEDFS_VOLUMES="        - name: seaweedfs
          persistentVolumeClaim:
            claimName: $SEL_CLAIM_JSON"
    SEAWEEDFS_CHOWN=" /seaweedfs"
fi

kubectl -n "$NS" apply -f - <<EOF
apiVersion: batch/v1
kind: Job
metadata:
  name: $JOB_NAME
  namespace: $NS
  labels:
    app.kubernetes.io/name: cogneva
    app.kubernetes.io/component: restore
spec:
  backoffLimit: 0
  ttlSecondsAfterFinished: 86400
  template:
    spec:
      restartPolicy: Never
      # 恢复与备份、演练跑在同一个专用非 root uid 上。恢复读的正是备份写的包，
      # 三处 uid 一致，「包只有属主可读」才是一句真话；恢复端若还是 root，
      # A8 在演练那边绿了而换机这一条路照样谁都能读。
      securityContext:
        runAsNonRoot: true
        runAsUser: 1001
        runAsGroup: 1001
      # 0700 的卷目录对非属主连遍历都不给，先把属主交给主容器的 uid。
      initContainers:
        - name: own-backups
          image: $IMAGE
          command: ["/bin/sh", "-c", "chown -R 1001:1001 /backups$SEAWEEDFS_CHOWN"]
          securityContext:
            runAsNonRoot: false
            runAsUser: 0
          volumeMounts:
            - name: backup
              mountPath: /backups
$SEAWEEDFS_INIT_MOUNTS
$EVOLUTION_AFFINITY
      containers:
        - name: restore
          image: $IMAGE
          command: ["/bin/sh", "-c"]
          args:
            - "while [ ! -f /backups/.restore-ready ]; do sleep \"$RESTORE_POLL_INTERVAL_SECS\"; done; exec /opt/cogneva/cogneva restore /backups/$BASE"
          env:
            - name: RESTORE_POLL_INTERVAL_SECS
              value: "$POLL_INTERVAL_SECS"
            - name: PG_PASSWORD
              valueFrom:
                secretKeyRef:
                  name: $PG_PASSWORD_SECRET
                  key: $PG_PASSWORD_KEY
            # 恢复跑在实例的属主角色上，**故意**不是业务那个受限角色：目标实例
            # 此刻可能还没有角色引导 Job 建出来的那个角色，恢复先于它跑是正常顺序。
            # 超级用户位不是必需的：有它时恢复关掉外键检查一次装完，没有它时按
            # 依赖顺序装、外键照样在检查。
            - name: COGNEVA_DATABASE_URL
              value: "postgres://$PG_USER:\$(PG_PASSWORD)@postgres.$NS.svc.cluster.local:$PG_PORT/cogneva"
            - name: COGNEVA_QDRANT_HTTP_URL
              value: "http://qdrant.$NS.svc.cluster.local:$QDRANT_PORT"
            # 出包那一代的镜像引用，只作对照：同一个 rev 可以有多个构建产物，
            # 拿它当身份会拦住合法恢复。
            - name: COGNEVA_BACKUP_PACKAGE_KEY
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets
                  key: backup-package-key
                  optional: true
            - name: COGNEVA_IMAGE_REF
              value: "$IMAGE"
            # 跨代恢复要显式接受。默认 0：包与二进制不是一个 rev 就停，让属主
            # 自己说「我知道，装吧」，而不是默认滑过去。
            - name: COGNEVA_RESTORE_ACCEPT_REV_MISMATCH
              value: "${COGNEVA_RESTORE_ACCEPT_REV_MISMATCH:-0}"
            # 默认 0：缺权威面（对象/wiki、etcd、渲染清单等）的包拒绝恢复；
            # 只有属主显式接受有损时才允许继续，并会在恢复日志里点名缺了什么。
            - name: COGNEVA_RESTORE_ALLOW_LOSSY
              value: "${COGNEVA_RESTORE_ALLOW_LOSSY:-0}"
$ANCESTRY_ENV
$GIT_ENV
$EVOLUTION_ENV
$SEAWEEDFS_ENV
          volumeMounts:
            - name: data
              mountPath: /var/lib/cogneva-data
$EVOLUTION_MOUNTS
$GIT_MOUNTS
$SEAWEEDFS_MOUNTS
            - name: backup
              mountPath: /backups
      volumes:
        - name: data
          persistentVolumeClaim:
            claimName: $DATA_CLAIM
$EVOLUTION_VOLUMES
$GIT_VOLUMES
$SEAWEEDFS_VOLUMES
        - name: backup
          emptyDir: {}
EOF
# The package is copied directly into the running restore pod: a persistent
# backup claim can be bound to a different local-path node than the data
# volumes, which would make the restore pod unschedulable.
RESTORE_POD=""
pod_attempt=0
while [ -z "$RESTORE_POD" ]; do
    RESTORE_POD="$(kubectl -n "$NS" get pods -l "job-name=$JOB_NAME" \
        -o jsonpath='{.items[0].metadata.name}' 2>/dev/null || true)"
    [ -n "$RESTORE_POD" ] && break
    pod_attempt=$((pod_attempt + 1))
    [ "$pod_attempt" -lt "${WAIT_STAGE_POD_SECS}" ] || {
        echo "恢复 Job 的 Pod 没起来（等了 ${WAIT_STAGE_POD_SECS}s）" >&2
        exit 1
    }
    # not-a-bound: 等恢复 Job 的 Pod 被调度起来的轮询节拍，只决定多久看一次；180 次到点即报错
    sleep "${POLL_INTERVAL_SECS}"
done
kubectl -n "$NS" wait --for=condition=Ready "pod/$RESTORE_POD" --timeout="${WAIT_STAGE_POD_SECS}s"
kubectl -n "$NS" cp "$PKG" "$RESTORE_POD:/backups/$BASE"
kubectl -n "$NS" exec "$RESTORE_POD" -- touch /backups/.restore-ready
kubectl -n "$NS" wait --for=condition=Complete "job/$JOB_NAME" --timeout="${WAIT_JOB_SECS}s" || {
    echo "==> 恢复 Job 失败，日志：" >&2
    kubectl -n "$NS" logs "job/$JOB_NAME" >&2
    exit 1
}
kubectl -n "$NS" logs "job/$JOB_NAME" | tail -20

echo "==> 4/4 放行业务部署，让它们从持久层重放内存态"
resume_writers
if [ "$STANDBY_CRON_SUSPENDED" = 1 ]; then
    kubectl -n "$NS" patch cronjob evolution-standby-reconcile --type merge \
        -p '{"spec":{"suspend":false}}' >/dev/null
    STANDBY_CRON_SUSPENDED=0
fi
# rebuildable-surfaces: start
# Every self-rebuilding surface (NATS/Redis/Meilisearch/registry, ...) is not in
# the package: after writers resume, their workloads must actually be ready, and
# any failure to roll out is a failed restore rather than a silent "complete".
wait_rebuildable_workloads() {
    local kind name replicas
    for kind in deployment statefulset; do
        while IFS= read -r name; do
            [ -n "$name" ] || continue
            replicas="$(kubectl -n "$NS" get "$kind" "$name" -o jsonpath='{.spec.replicas}' 2>/dev/null || true)"
            [ "${replicas:-1}" = "0" ] && continue
            kubectl -n "$NS" rollout status "$kind/$name" --timeout="${WAIT_WORKLOAD_SECS}s"
        done < <(kubectl -n "$NS" get "$kind" -o name 2>/dev/null | sed -e "s#^${kind}\.apps/##" -e "s#^${kind}/##")
    done
}
wait_rebuildable_workloads
echo "    rebuildable workloads ready"
# rebuildable-surfaces: end
echo "==> 恢复完成"
echo "==> 凭证未随包恢复：内部密钥由安装路径重新生成；带外凭证（LLM 上游、平台 token、git 私钥等）请经向导或外部密钥系统重新注入。"
