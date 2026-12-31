//! Generated operations/host-unit/baseline asset group — owned by the typed renderer.

use super::ObservabilityFile;
use crate::render::db_role_bootstrap;

pub(super) const FILES: &[ObservabilityFile] = &[
    ObservabilityFile {
        path: "ops/db-role-bootstrap.sh",
        contents: db_role_bootstrap::SCRIPT,
    },
    ObservabilityFile {
        path: r#"ops/swap-image.sh"#,
        contents: r#"#!/usr/bin/env bash
# cogneva K3s 快速换版：增量构建 → buildah 叠层 → 版本 tag + :local 双标签 →
# 导入 k3s → 播种 writer 与各站 cache registry → 换镜像面滚动 → 滚动后校验实际运行镜像。
#
# 用法：
#   deploy/observability/ops/swap-image.sh [版本号] [--prev <基镜像tag>] [--web] [--no-deploy]
#   [--check-only] [--list-workloads]
#   版本号缺省取 Cargo.toml workspace version（镜像版本与代码版本单一同源）。
#   --check-only：只读出现状（registry 的 :local vs 线上运行镜像），
#   不构建、不 apply——读数本身要能在不动线上时被单独看一次。
#   --list-workloads：只印出这一趟会滚哪些工作负载（kind/名字/容器），不构建、
#   不碰集群。这一份是从交付树读出来的，所以它能被单独读一次、也能被单独测。
#
# 版本与标签不变式：
#   - 换版先推不可变版本 tag 到 writer 与每个站点 cache，并用它渲染/apply/滚动；
#     线上验证实际 digest 与目标一致后，才把每个 registry 与节点本地 :local
#     晋级到该版本。站点端点来自节点 bootstrap 同一份 `cogneva-registry-sites`
#     表，不在这里猜站点名或 NodePort。验证失败时
#     :local 不前进，线上仍可回退到上一版，重跑可继续收敛（2026-08-06 透传
#     404 事故根因是 apply 引用了 registry 里尚未播种的浮动签，故播种失败
#     直接中止——此刻线上未动，安全失败）。
#   - 叠层基镜像永远取"线上 Ready Pod 实际运行镜像"对应的不可变版本 tag，
#     绝不基于 :local 叠层——:local 一旦与运行版本脱节，叠层会把错误镜像
#     当基底自我放大（2026-09-04 :local 指向一个多月前老镜像的事故根因）。
#     脚本启动即校验 registry 里的 :local 与运行镜像一致，脱节则拒绝执行并给
#     止血命令。判据必须读 registry 那一份：跑本镜像的工作负载 pin 的是
#     localhost:30500/cogneva:local 且 imagePullPolicy: Always，kubelet 每次
#     启动都从 registry 拉，节点本地 :local 只作暖缓存/离线回退，不在运行路径上
#     ——按它判会把运行面已经对齐的换版拒掉，而印出的止血命令修的是那个不参与
#     运行的面。故节点 :local 不一致只告警。
#   - 镜像带 OCI LABEL（version/revision），二进制内嵌 git sha（--version），
#     线上版本可直接追溯到 commit，不靠标签记忆。
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && while [ "$(pwd)" != "/" ] && [ ! -d "$(pwd)/deploy/scripts" ]; do cd ..; done; pwd)"
NS=cogneva
IMAGE=localhost/cogneva
# 等集群就绪的上限，秒。两个数分开给：registry Pod 起来与单个工作负载滚完不是
# 同一个量，节点多只会拖长后者。写死的那一版慢机器上只能改脚本。
REGISTRY_WAIT_SECS="${COGNEVA_SWAP_REGISTRY_WAIT_SECS:-180}"
ROLLOUT_WAIT_SECS="${COGNEVA_SWAP_ROLLOUT_WAIT_SECS:-300}"
REGISTRY_TAGS_TIMEOUT_SECS="${COGNEVA_SWAP_REGISTRY_TAGS_TIMEOUT_SECS:-15}"
REGISTRY_MANIFEST_RETRY_DELAY_SECS="${COGNEVA_SWAP_REGISTRY_MANIFEST_RETRY_DELAY_SECS:-1}"
NEW_TAG=""
PREV_TAG=""
BUILD_WEB=0
DO_DEPLOY=1
CHECK_ONLY=0
LIST_WORKLOADS=0

# k3s 的 containerd/crictl 套接字属 root；宿主以普通用户执行时，k3s 调用
# 要经过提权前缀。COGNEVA_SUDO 可换前缀（置空直连，供 root 与测试使用）。
K3S_CMD=(k3s)
if [ "$(id -u)" -ne 0 ] && [ -n "${COGNEVA_SUDO-sudo -n}" ]; then
  read -r -a K3S_SUDO <<<"${COGNEVA_SUDO-sudo -n}"
  K3S_CMD=("${K3S_SUDO[@]}" k3s)
fi

while [ $# -gt 0 ]; do
  case "$1" in
    --prev) PREV_TAG="$2"; shift 2 ;;
    --web) BUILD_WEB=1; shift ;;
    --no-deploy) DO_DEPLOY=0; shift ;;
    --check-only) CHECK_ONLY=1; DO_DEPLOY=0; shift ;;
    --list-workloads) LIST_WORKLOADS=1; shift ;;
    # 头部注释区块整体就是帮助文本：按内容取，不按行号取
    -h|--help) awk 'NR>1 && /^set -euo/{exit} NR>1' "$0"; exit 0 ;;
    *) NEW_TAG="$1"; shift ;;
  esac
done

cd "$REPO_ROOT"

# 换镜像面：哪些工作负载跑着本项目的二进制，由交付树回答（见
# deploy/scripts/platform-image-workloads.sh），不在这里列名字。镜像被不止四个
# Deployment 用着：宿主账本 / 进程普查 / 声明仓是 DaemonSet，注册仓的卷走查是
# 边车，redis 的 AOF 修复是 initContainer。写死一份四个名字的名单，它们不在
# 这一趟滚动里，而脚本末尾的「均运行新镜像」照样成立——它们的「已更新」与
# 「根本没查」在读数上分不开，于是旧二进制可以一直跑下去。
#
# 取的是**常驻容器**：initContainer 只在新 Pod 起来时跑一次，它跟着所属工作负载
# 一起换，单独 set image 反而会为了一个不常驻的进程重启整个 StatefulSet（redis
# 就是这样）。CronJob 也不进来：它每次起 Pod 都按浮动签 :local + Always 拉，
# 下一次运行自然就是新镜像，没有要滚的东西。
#
# 镜像仓库名用不上 IMAGE（那是节点本地 tag localhost/cogneva）：清单 pin 的是
# 集群内 registry 引用 localhost:30500/cogneva，两者都认。清单里一个都认不出来时
# 读出的集合是空的，于是这一趟判不了——而不是悄悄换掉另一批工作负载。
platform_image_workloads() {
  bash "$REPO_ROOT/deploy/scripts/platform-image-workloads.sh" "$@"
}

if [ "$LIST_WORKLOADS" = 1 ]; then
  platform_image_workloads || exit 2
  exit 0
fi

# shellcheck source=lib/registry-image-supply.sh
. "$REPO_ROOT/deploy/scripts/lib/registry-image-supply.sh"

# 环境探测与下载选源只由元启动定义：叠层自愈需要的 apt/cargo 镜像从
# bootstrap.sh 的同一组函数取，不在脚本里另写镜像地址。
layer_apt_host=""
layer_cargo_sparse=""
if [ -r "$REPO_ROOT/bootstrap.sh" ]; then
  layer_mirror_env="$(
    set -eu
    COGNEVA_BOOTSTRAP_SOURCE_ONLY=1 . "$REPO_ROOT/bootstrap.sh" >/dev/null 2>&1
    detect_restricted_net >&2
    [ "$CN_MIRROR" = "1" ] || exit 0
    apt_base="$(pick_cn_apt_mirror 2>/dev/null || true)"
    case "$apt_base" in
      https://*|http://*) h="${apt_base#*://}"; h="${h%%/*}"; echo "layer_apt_host=$h" ;;
    esac
    echo "layer_cargo_sparse=$(pick_cn_crates_mirror)"
  )" || layer_mirror_env=""
  eval "$layer_mirror_env"
fi
# One source for the version: Cargo.toml's workspace.package.version, read only
# through declared-version.sh
WORKSPACE_VERSION="$(bash "$REPO_ROOT/deploy/scripts/declared-version.sh")"
[ -n "$NEW_TAG" ] || NEW_TAG="$WORKSPACE_VERSION"
echo "==> 新版本 ${IMAGE}:${NEW_TAG}（workspace version ${WORKSPACE_VERSION}）"

# git revision 注入二进制（build.rs 也会自查 git，显式传双保险）
GIT_REVISION="$(git rev-parse --short HEAD)$(git status --porcelain | grep -q . && echo -dirty || true)"
# The derived label: declared version plus commits since the nearest release plus
# the rev. Injected alongside the rev; without it a new image can only report the
# bare declared version and cannot tell "the 0.5.8 release" from "the 93rd commit
# after 0.5.8".
VERSION_ID="$(bash "$REPO_ROOT/deploy/scripts/version-id.sh")"

# 输出线上 Ready 主 Pod 的 <name> <imageID>（完整 repo@sha256:manifest 引用），没有则空
running_pod_info() {
  kubectl -n "$NS" get pods -l app.kubernetes.io/component=gateway,app.kubernetes.io/name=cogneva -o json | python3 -c '
import json,sys
d=json.load(sys.stdin)
for p in d.get("items",[]):
    for cs in p.get("status",{}).get("containerStatuses",[]):
        if cs.get("name")=="cogneva" and cs.get("ready"):
            print(p["metadata"]["name"], cs.get("imageID",""))
            sys.exit(0)
'
}

# 线上 Ready Pod 实际运行镜像对应的不可变版本 tag（非 local）。
# imageID 是 repo@sha256:manifest 引用：crictl 不认裸 digest，完整引用才能查。
resolve_running_tag() {
  local info pod image_id inspect tag host name want tags candidate got
  info="$(running_pod_info)"
  [ -n "$info" ] || {
    echo "找不到 Ready 的 cogneva Pod（集群未部署？用 --no-deploy 并显式 --prev）" >&2
    return 1; }
  pod="${info%% *}"; image_id="${info##* }"
  # 本机 containerd 有这张镜像时可直接读 repo tag；Pod 落在别的站点节点时本机
  # 必然查不到，不能再把它当成「镜像不存在」。共享 registry 才是多站共同读数。
  if inspect="$("${K3S_CMD[@]}" crictl inspecti "$image_id" 2>/dev/null)"; then
    tag="$(printf '%s' "$inspect" | python3 -c '
import json,sys
d=json.load(sys.stdin)
for t in d.get("status",{}).get("repoTags") or []:
    p=("localhost/cogneva:", "localhost:30500/cogneva:")
    for pre in p:
        if t.startswith(pre):
            v=t[len(pre):]
            if v != "local":
                print(v); sys.exit(0)
')"
    if [ -n "$tag" ]; then
      printf '%s' "$tag"
      return 0
    fi
  fi

  case "$image_id" in
    *@sha256:*) ;;
    *) echo "Pod $pod 的运行镜像不是 digest 引用（${image_id}），本机 containerd 也读不到不可变 tag；请显式 --prev" >&2; return 1 ;;
  esac
  host="${image_id%%/*}"
  name="${image_id#*/}"; name="${name%@sha256:*}"
  [ "$host" = "localhost" ] && host="localhost:30500"
  want="$(resolve_config_digest "$image_id")" || {
    echo "Pod $pod 的运行镜像 ${image_id} 在本机 containerd 查不到，registry 也无法解析其 digest" >&2
    return 1; }
  tags="$(curl -sf --max-time "$REGISTRY_TAGS_TIMEOUT_SECS" "http://${host}/v2/${name}/tags/list" | python3 -c '
import json, re, sys
tags = json.load(sys.stdin).get("tags") or []
def rank(tag):
    if tag == "local":
        return (9, tag)
    if re.fullmatch(r"[0-9]+(?:\.[0-9]+)+(?:[-+].*)?", tag):
        return (0, tag)
    if tag.startswith("main-"):
        return (1, tag)
    return (2, tag)
for tag in sorted(tags, key=rank):
    print(tag)
')" || {
    echo "Pod $pod 的运行镜像 ${image_id} 在本机 containerd 查不到，registry 也无法列出 tag" >&2
    return 1; }
  while IFS= read -r candidate; do
    [ -n "$candidate" ] || continue
    [ "$candidate" != local ] || continue
    got="$(registry_tag_digest "$host" "$candidate" || true)"
    if [ -n "$got" ] && [ "$got" = "$want" ]; then
      printf '%s' "$candidate"
      return 0
    fi
  done <<<"$tags"
  echo "Pod $pod 的运行镜像 ${image_id} 在本机 containerd 查不到，registry 里也没有与其 digest 一致的不可变 tag；请显式 --prev" >&2
  return 1
}

# Pod imageID 是 registry 拉取侧的 manifest digest（repo@sha256:...），而
# containerd CRI 的 image id 是 config digest——两种 digest 直接比永远不相等。
# 统一折算到 config digest 再比：manifest 经 registry API 解出 config。
resolve_config_digest() {
  local iid="$1"
  case "$iid" in
    *@sha256:*)
      local host name manifest attempt digest
      host="${iid%%/*}"
      name="${iid#*/}"; name="${name%@sha256:*}"
      manifest="${iid##*@}"
      # containerd 偶发把节点本地引用归一成 localhost:30500，旧的写法则会把
      # localhost 当成 80 端口；统一落到集群内 registry 端点。
      [ "$host" = "localhost" ] && host="localhost:30500"
      for attempt in 1 2 3; do
        if digest="$(curl -sf --max-time "$REGISTRY_MANIFEST_TIMEOUT_SECS" \
          -H 'Accept: application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json' \
          "http://${host}/v2/${name}/manifests/${manifest}" | python3 -c '
import json,sys
try:
    config = json.load(sys.stdin).get("config") or {}
    digest = config.get("digest")
    if not digest:
        sys.exit(1)
    print(digest.rsplit(":", 1)[-1])
except Exception:
    sys.exit(1)
')" && [ -n "$digest" ]; then
          printf '%s' "$digest"
          return 0
        fi
        [ "$attempt" = 3 ] || sleep "$REGISTRY_MANIFEST_RETRY_DELAY_SECS"
      done
      return 1
      ;;
    sha256:*) printf '%s' "${iid#sha256:}" ;;
    *) printf '%s' "$iid" ;;
  esac
}

# registry 里某个 tag 的 config digest（与 resolve_config_digest / 滚动后校验同源折算）
registry_config_digest() {
  local tag="$1" endpoint="${2:-localhost:30500}"
  registry_tag_digest "$endpoint" "$tag"
}

# 已绑定的 PVC 的 spec（storageClassName/volumeName/容量等）不可变，整份 apply
# 会被 apiserver 拒绝；卷声明归安装面管理，换版只负责把不存在的建出来。
apply_claim_if_absent() {
  local file="$1" name
  [ -f "$file" ] || return 0
  name="$(kubectl create --dry-run=client -o json -f "$file" | python3 -c '
import json,sys
print(json.load(sys.stdin)["metadata"]["name"])
')"
  if kubectl -n "$NS" get pvc "$name" >/dev/null 2>&1; then
    echo "    PVC $name 已存在：保留现有卷声明，不整份 apply"
  else
    kubectl apply -f "$file"
  fi
}

# 启动前读数：registry 里的浮动 :local 与线上运行镜像的现状。
#
# 只报告、不阻断。换版用不可变版本 tag 渲染与滚动，:local 只在线上 digest
# 验证通过后才晋级；阻断在旧的 :local 偏差上会让上一趟失败留下的集群无法
# 重跑，而那正是最需要它收敛的时候。节点本地 :local 只作暖缓存/离线回退，
# 与运行镜像不同也不影响运行时。
report_local_pin_state() {
  local running_ref running_id registry_id node_id
  running_ref="$(kubectl -n "$NS" get pods     -l app.kubernetes.io/component=gateway,app.kubernetes.io/name=cogneva -o json | python3 -c '
import json,sys
d=json.load(sys.stdin)
for p in d.get("items",[]):
    if p["metadata"].get("deletionTimestamp"):
        continue
    for cs in p.get("status",{}).get("containerStatuses",[]):
        if cs.get("name")=="cogneva" and cs.get("ready"):
            print(cs.get("imageID",""))
            sys.exit(0)
')"
  if [ -n "$running_ref" ]; then
    running_id="$(resolve_config_digest "$running_ref" || true)"
    registry_id="$(registry_config_digest local || true)"
    if [ -n "$running_id" ] && [ -n "$registry_id" ]; then
      if [ "$running_id" != "$registry_id" ]; then
        echo "==> 注意：registry :local（${registry_id:0:12}）与运行镜像（${running_id:0:12}）不同；本趟用不可变 tag 滚动，收敛后再晋级 :local" >&2
      else
        echo "==> registry :local 与运行镜像一致（${registry_id:0:12}）"
      fi
    elif [ -z "$registry_id" ]; then
      echo "==> 注意：registry 里读不到 localhost:30500/cogneva:local（registry 没起或还没播种）" >&2
    else
      echo "==> 注意：运行镜像 $running_ref 折算 config digest 失败" >&2
    fi
  else
    echo "==> 注意：线上没有 Ready 的 gateway Pod；本趟仍会按目标不可变 tag 收敛" >&2
  fi

  node_id="$("${K3S_CMD[@]}" crictl inspecti "${IMAGE}:local" 2>/dev/null | python3 -c '
import json,sys
try:
    print(json.load(sys.stdin)["status"]["id"].rsplit(":",1)[-1])
except Exception:
    pass
' || true)"
  if [ -n "$node_id" ] && [ -n "${running_id:-}" ] && [ "$node_id" != "$running_id" ]; then
    echo "==> 注意：节点本地 ${IMAGE}:local（${node_id:0:12}）与运行镜像不同；它只作暖缓存/离线回退，本趟末尾会同步" >&2
  fi
}

if [ "$CHECK_ONLY" = 1 ]; then
  report_local_pin_state
  echo "==> 现状读数完成（未构建、未 apply）"
  exit 0
fi

if [ "$DO_DEPLOY" = 1 ]; then
  [ -n "$PREV_TAG" ] || PREV_TAG="$(resolve_running_tag)"
  report_local_pin_state
else
  [ -n "$PREV_TAG" ] || { echo "--no-deploy 模式必须显式 --prev <基镜像tag>" >&2; exit 1; }
fi

# 叠层在宿主 buildah 存储发生，基镜像版本 tag 必须在宿主侧存在
buildah images -q "${IMAGE}:${PREV_TAG}" | grep -q . || {
  echo "宿主 buildah 存储缺基镜像 ${IMAGE}:${PREV_TAG}。" >&2
  echo "可从集群导回: ${K3S_CMD[*]} ctr -n k8s.io images export /tmp/prev.tar ${IMAGE}:${PREV_TAG} \\" >&2
  echo "             && buildah pull docker-archive:/tmp/prev.tar" >&2
  exit 1; }
echo "==> 基镜像 ${IMAGE}:${PREV_TAG} → 新版本 ${IMAGE}:${NEW_TAG}（rev ${GIT_REVISION}）"

if [ "$BUILD_WEB" = 1 ]; then
  echo "==> 构建 web 前端"
  (cd web && npm run build)
fi

echo "==> 增量构建 release 二进制"
COGNEVA_GIT_REVISION="$GIT_REVISION" COGNEVA_VERSION_ID="$VERSION_ID" \
  cargo build --release --bin cogneva
strip target/release/cogneva

echo "==> buildah 叠层 ${PREV_TAG} → ${NEW_TAG}"
CTR="$(buildah from "${IMAGE}:${PREV_TAG}")"
trap 'buildah rm "$CTR" >/dev/null 2>&1 || true' EXIT
buildah copy "$CTR" target/release/cogneva /opt/cogneva/cogneva
buildah copy "$CTR" crates/cog-storage/migrations /opt/cogneva/crates/cog-storage/migrations
# kubectl 自愈层：GitOps 拉取端（主 Pod 内）apply L0 配置/金丝雀编排需要。
# 叠层流不经过全量构建，基镜像可能还没有 kubectl。首选宿主 k3s 二进制
# （多调用，拷为 kubectl 即用，版本与集群一致）；宿主没有就跳过——
# deployment.yaml 的 hostPath 文件挂载会在运行时兜底提供。
if ! buildah run "$CTR" -- test -x /usr/local/bin/kubectl 2>/dev/null; then
  if [ -x /usr/local/bin/k3s ]; then
    echo "==> 拷入宿主 k3s 作为镜像内 kubectl（多调用二进制）"
    buildah copy "$CTR" /usr/local/bin/k3s /usr/local/bin/kubectl
  else
    echo "==> 宿主无 k3s，kubectl 由部署清单 hostPath 挂载兜底，跳过镜像层"
  fi
fi
# python3 是工具执行面（sandbox-executor / run_command 写脚本再跑）的硬依赖，
# 老基镜像没有。叠层流补装；全量构建由 Dockerfile runtime stage 保证。
# CN 模式下由元启动选出的 apt 镜像替换 ubuntu 官方源，避免 archive.ubuntu.com 超时。
if ! buildah run "$CTR" -- python3 --version >/dev/null 2>&1; then
  echo "==> 基镜像缺 python3，叠层补装"
  buildah run --user root -e "APT_MIRROR_HOST=${layer_apt_host:-}" "$CTR" -- sh -c '
    if [ -n "${APT_MIRROR_HOST:-}" ]; then
      sed -i -e "s|//archive.ubuntu.com|//${APT_MIRROR_HOST}|" \
             -e "s|//security.ubuntu.com|//${APT_MIRROR_HOST}|" \
             /etc/apt/sources.list /etc/apt/sources.list.d/*.sources 2>/dev/null || true
    fi
    apt-get update && apt-get install -y --no-install-recommends python3 \
      && rm -rf /var/lib/apt/lists/*'
fi
# buildah 是 GitOps publisher 打金丝雀 overlay 镜像的硬依赖（仅特权进化
# Pod 用；主应用 Pod 非特权装了也用不了）。老基镜像（Dockerfile runtime
# 补装前的全量构建）没有，叠层流补装；全量构建由 Dockerfile 保证。
# buildah 在 ubuntu 24.04 的 universe 源，官方基础镜像可能只开 main，
# 先显式补齐 deb822 Components；CN 模式同步换元启动选出的 apt 镜像。
if ! buildah run "$CTR" -- buildah --version >/dev/null 2>&1; then
  echo "==> 基镜像缺 buildah，叠层补装（启用 universe 源）"
  buildah run --user root -e "APT_MIRROR_HOST=${layer_apt_host:-}" "$CTR" -- sh -c '
    if [ -n "${APT_MIRROR_HOST:-}" ]; then
      sed -i -e "s|//archive.ubuntu.com|//${APT_MIRROR_HOST}|" \
             -e "s|//security.ubuntu.com|//${APT_MIRROR_HOST}|" \
             /etc/apt/sources.list /etc/apt/sources.list.d/*.sources 2>/dev/null || true
    fi
    sed -i "s/^Components: main.*/Components: main restricted universe multiverse/" \
      /etc/apt/sources.list.d/*.sources 2>/dev/null || true
    apt-get update && apt-get install -y --no-install-recommends buildah \
      && rm -rf /var/lib/apt/lists/*'
fi
# 原生构建依赖：沙盒内自进化/主线跟踪的 cargo build 要编译完整依赖树——
# openssl-sys 的 build script 靠 pkg-config 找 libssl-dev 头文件与链接符号，
# etcd-client 的 build.rs 用 tonic-build 编 .proto，容器内必须有 protoc；
# buildah run 在叠层内执行 --version 校验需要 OCI 运行时 crun（build/copy
# /push 不需要，所以缺它到主线部署才暴露 "exec: no command"）。
# 只装 libssl3 运行库时整个构建在 openssl-sys 处必挂。老基镜像（Dockerfile
# runtime stage 补装前）缺这些，叠层流补装；全量构建由 Dockerfile 保证。
# protobuf-compiler/crun 在 universe 源，显式补齐 Components。
if ! buildah run "$CTR" -- sh -c 'command -v pkg-config >/dev/null && pkg-config --exists openssl && command -v protoc >/dev/null && command -v crun >/dev/null' 2>/dev/null; then
  echo "==> 基镜像缺原生构建依赖（pkg-config/libssl-dev/protobuf-compiler/crun），叠层补装"
  buildah run --user root -e "APT_MIRROR_HOST=${layer_apt_host:-}" "$CTR" -- sh -c '
    if [ -n "${APT_MIRROR_HOST:-}" ]; then
      sed -i -e "s|//archive.ubuntu.com|//${APT_MIRROR_HOST}|" \
             -e "s|//security.ubuntu.com|//${APT_MIRROR_HOST}|" \
             /etc/apt/sources.list /etc/apt/sources.list.d/*.sources 2>/dev/null || true
    fi
    sed -i "s/^Components: main.*/Components: main restricted universe multiverse/" \
      /etc/apt/sources.list.d/*.sources 2>/dev/null || true
    apt-get update && apt-get install -y --no-install-recommends \
      pkg-config libssl-dev protobuf-compiler crun \
      && rm -rf /var/lib/apt/lists/*'
fi
# cargo sparse 镜像配置：沙盒内自进化/主线跟踪构建直接跑 cargo，
# 缺 config 会直连 crates.io，受限网络下稀疏索引拉取慢到构建超时。
# 叠层自愈（全量构建由 Dockerfile runtime stage 保证）。镜像由元启动的
# pick_cn_crates_mirror 按实测下载测速选出（索引与 crate 文件都自托管）。
if [ -n "${layer_cargo_sparse:-}" ] && ! buildah run "$CTR" -- test -s /usr/local/cargo/config.toml 2>/dev/null; then
  echo "==> 写入 cargo sparse 镜像配置（${layer_cargo_sparse}）"
  buildah run --user root -e "CARGO_REGISTRY_SPARSE=${layer_cargo_sparse}" "$CTR" -- sh -c '
    mkdir -p /usr/local/cargo &&
    printf "[source.crates-io]\nreplace-with = \"mirror\"\n[source.mirror]\nregistry = \"sparse+%s\"\n\n[http]\nmultiplexing = false\ntimeout = 30\n\n[net]\nretry = 1\n" "$CARGO_REGISTRY_SPARSE" > /usr/local/cargo/config.toml'
fi
if [ -f web/dist/index.html ]; then
  # web/dist 是 git 忽略的构建产物——拷的是磁盘现状，要新鲜前端先加 --web
  buildah copy "$CTR" web/dist /opt/cogneva/web
fi
# 换版即验证：新二进制必须能自报版本与 revision（追溯性的运行时证据）
buildah run "$CTR" -- /opt/cogneva/cogneva --version
# OCI label 经 config 写进容器配置再 commit（buildah commit 无 --label flag）。
buildah config \
  --label "org.opencontainers.image.version=${NEW_TAG}" \
  --label "org.opencontainers.image.revision=${GIT_REVISION}" \
  "$CTR"
buildah commit "$CTR" "${IMAGE}:${NEW_TAG}"
buildah rm "$CTR" >/dev/null
trap - EXIT

TAR="/tmp/cogneva-${NEW_TAG}.tar"
echo "==> 导出并导入 k3s（tar 已存在会报 modifying existing images，先删）"
rm -f "$TAR"
buildah push "${IMAGE}:${NEW_TAG}" "docker-archive:${TAR}:${IMAGE}:${NEW_TAG}"
"${K3S_CMD[@]}" ctr -n k8s.io images import "$TAR"
rm -f "$TAR"

if [ "$DO_DEPLOY" = 1 ]; then
  # Registry 只先播种不可变版本 tag：apply 与滚动都引用它，不碰浮动签 :local。
  # :local 只在线上验证实际运行 digest 一致后才晋级，失败时它仍指向上一个稳定版。
  echo "==> 播种集群内 registry（${NEW_TAG}）"
  kubectl -n "$NS" wait --for=condition=Available deployment/cogneva-registry --timeout="${REGISTRY_WAIT_SECS}s"
  buildah push --tls-verify=false "${IMAGE}:${NEW_TAG}" "localhost:30500/cogneva:${NEW_TAG}"
  target_id="$(registry_config_digest "$NEW_TAG" || true)"
  [ -n "$target_id" ] || { echo "registry 查询 localhost:30500/cogneva:${NEW_TAG} manifest 失败" >&2; exit 1; }
  registry_endpoints="$(registry_site_endpoints "$NS")" || {
    echo "读取站点 registry 端点表 cogneva-registry-sites 失败" >&2; exit 1; }
  if [ -n "$registry_endpoints" ]; then
    echo "==> 播种站点 registry 缓存（$(printf '%s\n' "$registry_endpoints" | wc -l | tr -d ' ') 个端点）"
    registry_seed_endpoints "${IMAGE}:${NEW_TAG}" "$NEW_TAG" "$target_id" "$REGISTRY_WAIT_SECS" "$registry_endpoints"
  else
    echo "    registry 已写入不可变 tag（localhost:30500/cogneva:${NEW_TAG}，${target_id:0:12}）"
  fi

  # 结构性变更随版本滚动（幂等 apply）。清单由当前树现场渲染到临时目录——
  # 渲染器是唯一正本，仓里不再保留静态清单副本。目标 rev 的清单 pin 本次
  # 不可变版本 tag（不是 :local），所以滚动与回退彼此独立。
  echo "==> 现场渲染本次交付清单"
  rendered_out="$(mktemp -d)"
  trap 'rm -rf "$rendered_out"' EXIT
  ready_servers="$(bash "$REPO_ROOT/deploy/scripts/ready-servers.sh" || echo 0)"
  target_profile="k3s-single"
  if [ "$(kubectl get nodes --no-headers 2>/dev/null | wc -l | tr -d ' ')" -gt 1 ]; then
    target_profile="k3s-multi"
  fi
  [ -n "$ready_servers" ] && [ "$ready_servers" != 0 ] || ready_servers=3
  COGNEVA_BIN="$REPO_ROOT/target/release/cogneva" \
  COGNEVA_IMAGE="localhost:30500/cogneva:${NEW_TAG}" \
  COGNEVA_READY_SERVERS="$ready_servers" \
    bash "$REPO_ROOT/deploy/scripts/render-deploy.sh" --out "$rendered_out" >/dev/null
  manifest_dir="$rendered_out/$target_profile"
  [ -d "$manifest_dir" ] || { echo "现场渲染没有产出 $target_profile" >&2; exit 1; }

  echo "==> 应用 GitOps RBAC / 进化 configmap / 主部署结构（$target_profile 现场渲染）"
  kubectl apply -f "$manifest_dir/16-role-cogneva-gitops-puller.yaml"
  kubectl apply -f "$manifest_dir/17-rolebinding-cogneva-gitops-puller.yaml"
  kubectl apply -f "$manifest_dir/10-configmap-cogneva-evolution-config.yaml"
  kubectl apply -f "$manifest_dir/41-deployment-cogneva.yaml"
  # evolution 自己就是 registry site controller 的宿主；其渲染输入里的当前镜像
  # 会传给 volume-walker，漏 apply 会让站点缓存被旧版控制器拉回旧镜像。
  kubectl apply -f "$manifest_dir/41-deployment-cogneva-evolution.yaml"
  standby_manifest="$manifest_dir/41-deployment-evolution-standby.yaml"
  if [ -f "$standby_manifest" ] && kubectl -n "$NS" get deployment evolution-standby >/dev/null 2>&1; then
    # standby 的 replicas 归外部协调器管，只同步 Pod 模板，不覆盖当前副本状态。
    standby_patch="$(kubectl create --dry-run=client -o json -f "$standby_manifest" \
      | python3 -c 'import json,sys; d=json.load(sys.stdin); print(json.dumps({"spec": {"template": d["spec"]["template"]}}))')"
    kubectl -n "$NS" patch deployment evolution-standby --type=strategic -p "$standby_patch" >/dev/null
  fi
  # 主配置（sandbox_executor_url 等 system 段）随版本幂等 apply；
  # 下方 set image 触发的滚动会让新 Pod 启动时读到新值。
  #
  # 这一份必须走 server-side apply：client-side 会把整份对象再抄一遍进
  # `kubectl.kubernetes.io/last-applied-configuration` 注解，而注解的上限是
  # Kubernetes 规定的默认值 256KiB（262144 字节）。
  # 实测 2026-11-24：这份 ConfigMap 已长到 767KB，apply 在「应用主部署结构」这一步
  # 被拒（`metadata.annotations: Too long: may not be more than 262144 bytes`），
  # 换版停在那儿。server-side 不写这条注解，对象本身仍受 etcd 默认的 1.5MiB 上限约束。
  kubectl apply --server-side -f "$manifest_dir/10-configmap-cogneva-json.yaml"
  # 沙箱执行器（第 5 Pod）：主应用经 system.sandbox_executor_url 路由
  # run_command/read_file/write_file 到此。
  #
  # 对象**已存在**时不能整份 apply：`spec.volumeClaimTemplates` 是不可变字段，而它
  # 上面带的是安装来源标签（chart 装出来的那份有 instance/managed-by，静态清单没有）。
  # apply 想改这个字段，apiserver 以 `spec.volumeClaimTemplates: Invalid value: …:
  # field is immutable` 拒收——client-side 与 server-side 同一条（实测 2026-11-25，
  # 换版跑到这一步会停；这台集群是 helm 装的，静态清单是从那以后第一次 apply 它）。
  # 已存在 ⇒ 只 patch 能变的那棵子树（Pod 模板里就是镜像、env、资源声明）；不存在
  # ⇒ 照常 apply，对象由静态清单建出来。
  if kubectl -n "$NS" get statefulset cogneva-sandbox-executor >/dev/null 2>&1; then
    exec_patch="$(kubectl create --dry-run=client -o json \
      -f "$manifest_dir/42-statefulset-cogneva-sandbox-executor.yaml" \
      | python3 -c 'import json,sys; d=json.load(sys.stdin); print(json.dumps({"spec": {"template": d["spec"]["template"]}}))')"
    kubectl -n "$NS" patch statefulset cogneva-sandbox-executor \
      --type=strategic -p "$exec_patch" >/dev/null
    echo "    执行器 StatefulSet 已存在：patch Pod 模板（卷模板不可变，整份 apply 会被拒）"
  else
    kubectl apply -f "$manifest_dir/42-statefulset-cogneva-sandbox-executor.yaml"
  fi
  kubectl apply -f "$manifest_dir/30-service-cogneva-sandbox-executor-pods.yaml"
  # 集群内镜像仓库（金丝雀 overlay 秒级分发通道），随换版幂等落地存量集群
  apply_claim_if_absent "$manifest_dir/20-persistentvolumeclaim-cogneva-registry-pvc.yaml"
  kubectl apply -f "$manifest_dir/30-service-cogneva-registry.yaml"
  kubectl apply -f "$manifest_dir/41-deployment-cogneva-registry.yaml"

  # prompts configmap 随换版重建：挂载的旧 prompts 会遮蔽新镜像的更新，
  # 每次换版从仓库 prompts/ 全量刷新（与 GitOps 拉取端 L0/L1 重建同源）
  echo "==> 重建 cogneva-prompts configmap"
  kubectl create configmap cogneva-prompts -n "$NS" \
    --from-file=prompts/ --dry-run=client -o yaml | kubectl apply -f -

  # 工作负载按拓扑约定 pin 集群内 registry 引用（localhost:30500），且
  # imagePullPolicy: Always——必须用 registry 引用滚动，写节点本地
  # localhost/cogneva:<tag> 会让 kubelet 去 https://localhost 拉取直接失败。
  # 工作负载集合必须来自本次实际渲染的 profile：多节点集群渲染 k3s-multi
  # （含 edge / 联邦 standby / patroni 侧车），单节点渲染 k3s-single。默认
  # 读 k3s-single 会让多站换版永远漏滚这些工作负载，校验又把它们读成旧镜像。
  workloads="$(platform_image_workloads "$manifest_dir")" || {
    echo "换镜像面的工作负载读不出来（理由见上），拒绝在判不了该滚谁时动集群" >&2
    exit 1
  }
  echo "==> 换镜像面滚动到 localhost:30500/cogneva:${NEW_TAG}（$(printf '%s\n' "$workloads" | wc -l) 个容器）"
  while IFS=$'\t' read -r workload_kind workload_name container_name; do
    [ -n "$workload_kind" ] || continue
    kubectl set image -n "$NS" \
      "$(printf '%s' "$workload_kind" | tr 'A-Z' 'a-z')/${workload_name}" \
      "${container_name}=localhost:30500/cogneva:${NEW_TAG}"
  done <<<"$workloads"
  # 一个工作负载只等一次：同一份清单里两个容器指向同一对象时，第二条 rollout
  # status 等的是同一个滚动，读起来却像是两个各自独立的证据。
  while IFS=$'\t' read -r workload_kind workload_name; do
    [ -n "$workload_kind" ] || continue
    kubectl rollout status -n "$NS" \
      "$(printf '%s' "$workload_kind" | tr 'A-Z' 'a-z')/${workload_name}" --timeout="${ROLLOUT_WAIT_SECS}s"
  done < <(printf '%s\n' "$workloads" | cut -f1,2 | sort -u)

  echo "==> 校验新 Pod 实际运行镜像"
  # want 侧从 registry 取 NEW_TAG 的 manifest 折算 config digest；Pod imageID
  # 是 manifest digest，两侧统一经 resolve_config_digest 折算再比（同
  # verify_local_matches_running 的 digest 种类对齐）。
  want_id="$(registry_config_digest "$NEW_TAG" || true)"
  [ -n "$want_id" ] || { echo "registry 查询 localhost:30500/cogneva:${NEW_TAG} manifest 失败" >&2; exit 1; }
  # 核对的是本次交付清单里的常驻容器（workloads），不是命名空间里所有跑着
  # 本镜像的 Pod：同命名空间还跑着多站站点 registry、遗留 restore Pod 等，
  # 它们不在这一趟交付树的权限面内，读成「没更新」会让一次换版永远无法收敛。
  # 按 Pod 的真实归属（ownerReferences → Deployment/DaemonSet/StatefulSet）
  # 匹配本次交付的工作负载，不按 selector 猜：多站写仓与站点 cache 的 selector
  # 重叠，labels 命中会把站点 cache 的 Pod 误算到写仓头上。归属关系同时天然
  # 排掉 Job Pod 和孤儿 Pod。正在删除的 Pod 仍可能 Ready 且读数是过期的，跳过。
  # stdout 只留过期工作负载清单（空 = 全部已更新），逐行读数走 stderr。
  running_image_digests() {
    local wanted="$1"
    kubectl -n "$NS" get pods,replicasets -o json 2>/dev/null | python3 -c '
import json,sys
wanted = {}
for line in sys.argv[1].splitlines():
    parts = line.split("\t")
    if len(parts) >= 3:
        wanted.setdefault((parts[0], parts[1]), set()).add(parts[2])
items = json.load(sys.stdin).get("items", [])
replicaset_owner = {}
for obj in items:
    if obj.get("kind") != "ReplicaSet":
        continue
    rs = obj["metadata"]["name"]
    for ref in obj["metadata"].get("ownerReferences") or []:
        if ref.get("kind") == "Deployment":
            replicaset_owner[rs] = ("Deployment", ref.get("name"))
for pod in items:
    if pod.get("kind") != "Pod":
        continue
    md = pod["metadata"]
    if md.get("deletionTimestamp"):
        continue
    key = None
    for ref in md.get("ownerReferences") or []:
        kind = ref.get("kind")
        if kind in ("Deployment", "DaemonSet", "StatefulSet"):
            key = (kind, ref.get("name"))
            break
        if kind == "ReplicaSet":
            key = replicaset_owner.get(ref.get("name"))
            if key:
                break
    if key not in wanted:
        continue
    for cs in (pod.get("status") or {}).get("containerStatuses") or []:
        if cs.get("name") in wanted[key] and cs.get("ready"):
            print("%s\t%s\t%s\t%s\t%s" % (key[0], key[1], md["name"], cs.get("name"), cs.get("imageID", "")))
' "$wanted"
  }
  stale_containers() {
    local wanted="$1" kind name pod container iid rid key stale=""
    local -A seen=()
    while IFS=$'\t' read -r kind name pod container iid; do
      [ -n "$pod" ] || continue
      [ -n "$iid" ] || { echo "容器 ${pod}/${container} 没有 imageID，无法核对" >&2; return 1; }
      rid="$(resolve_config_digest "$iid")" || {
        echo "容器 ${pod}/${container} 的运行镜像 ${iid} 折算 digest 失败" >&2
        return 1
      }
      [ -n "$rid" ] || {
        echo "容器 ${pod}/${container} 的运行镜像 ${iid} 解不出 config digest" >&2
        return 1
      }
      printf '    %-30s %-18s %s\n' "$pod" "$container" "${rid:0:12}" >&2
      if [ "$rid" != "$want_id" ]; then
        key="${kind}/${name}"
        if [ -z "${seen[$key]:-}" ]; then
          seen[$key]=1
          stale="${stale}${kind}"$'\t'"${name}"$'\n'
        fi
      fi
    done < <(running_image_digests "$wanted")
    printf '%s' "$stale"
  }
  stale="$(stale_containers "$workloads")" || {
    echo "换版后镜像核对失败：读不到 digest 不能被当成旧镜像" >&2
    exit 1
  }
  if [ -n "$stale" ]; then
    # 同版本号重跑（tag 字符串没变）时 set image 不触发滚动，Pod 仍跑旧镜像
    # ID；只重启真正过期的工作负载，让 :<tag> 解析到新 ID。全量重启会把本来
    # 已经收敛的 DaemonSet/状态集再滚一遍，把一次换版拖到超时。
    stale_display="$(printf '%s' "$stale" | awk -F'\t' '{printf "%s%s/%s", sep, $1, $2; sep=" "}')"
    echo "==> 以下工作负载仍跑旧镜像（同版本重跑未触发滚动），重启：${stale_display}"
    while IFS=$'\t' read -r workload_kind workload_name; do
      [ -n "$workload_kind" ] || continue
      kubectl -n "$NS" rollout restart \
        "$(printf '%s' "$workload_kind" | tr 'A-Z' 'a-z')/${workload_name}"
    done <<<"$stale"
    while IFS=$'\t' read -r workload_kind workload_name; do
      [ -n "$workload_kind" ] || continue
      kubectl rollout status -n "$NS" \
        "$(printf '%s' "$workload_kind" | tr 'A-Z' 'a-z')/${workload_name}" --timeout="${ROLLOUT_WAIT_SECS}s"
    done <<<"$stale"
    stale="$(stale_containers "$workloads")" || {
      echo "换版后镜像复核失败：读不到 digest 不能被当成旧镜像" >&2
      exit 1
    }
  fi
  if [ -n "$stale" ]; then
    stale_display="$(printf '%s' "$stale" | awk -F'\t' '{printf "%s%s/%s", sep, $1, $2; sep=" "}')"
    echo "滚动后仍有容器镜像不符（期望 ${want_id:0:12}）：${stale_display}" >&2
    exit 1
  fi
  echo "==> 换镜像面的容器均运行 localhost:30500/cogneva:${NEW_TAG}（${want_id:0:12}，rev ${GIT_REVISION}）"

  echo "==> 晋级 :local（registry + 节点暖缓存）"
  buildah tag "${IMAGE}:${NEW_TAG}" "${IMAGE}:local"
  if [ -n "${registry_endpoints:-}" ]; then
    registry_promote_endpoints "${IMAGE}:${NEW_TAG}" "$want_id" "$REGISTRY_WAIT_SECS" "$registry_endpoints"
  else
    buildah push --tls-verify=false "${IMAGE}:${NEW_TAG}" "localhost:30500/cogneva:local"
    promoted_id="$(registry_config_digest local || true)"
    [ "$promoted_id" = "$want_id" ] || {
      echo "registry :local 晋级后 digest 不符（期望 ${want_id:0:12}，实际 ${promoted_id:0:12}）" >&2
      exit 1
    }
    echo "    registry :local 已晋级（localhost:30500，${promoted_id:0:12}）"
  fi
  "${K3S_CMD[@]}" ctr -n k8s.io images tag --force "${IMAGE}:${NEW_TAG}" "${IMAGE}:local"
else
  # --no-deploy 只构建与导入，不碰 registry 浮动签；节点本地 tag 仅作暖缓存。
  buildah tag "${IMAGE}:${NEW_TAG}" "${IMAGE}:local"
  "${K3S_CMD[@]}" ctr -n k8s.io images tag --force "${IMAGE}:${NEW_TAG}" "${IMAGE}:local"
fi

echo "==> 完成：${IMAGE}:${NEW_TAG}（rev ${GIT_REVISION}）"
"#,
    },
    ObservabilityFile {
        path: r#"ops/pull-upstream-main.sh"#,
        contents: r#"#!/usr/bin/env bash
# 公版 GitHub main → 宿主工作仓库 → K3s git-remote bare 仓库的源头拉取。
#
# 【已被取代】集群内的主线跟踪部署器现在自己从各平台拉 main（配置
# self_evolution.mainline_deployer.upstreams，两端镜像都跟，经安全网关的
# git 透传面取，凭证只存在于网关）。这条链不再需要宿主机参与，正常部署
# 不要启用下面的 timer：两个写者同时推 bare 的 main 会互相打脸。
# 本脚本保留作无网/救援时的手动通道（宿主机是唯一能直连 GitHub SSH 的地方）。
#
# 历史：2026-09-08 的"20 个修复在 main 躺一天、集群仍跑旧镜像"事故，根因
# 就是当时 bare 只由 sync-git-remote.sh 从宿主工作树推送，而宿主工作树
# 不会自己从 GitHub 拉取——公版 main 前进后没有任何环节把它带进集群。
# 当时的补法是在宿主补一个定时器；现在这条源头搬进了集群内。
#
# 手动用法（仅在集群内跟踪不可用时），在检出目录里直接跑：
#   deploy/observability/ops/pull-upstream-main.sh [源仓库] [bare 仓库]
# 配套 timer 已于 2026-09-19 停用（systemctl disable --now
# cogneva-upstream-pull.timer）；本脚本只是手动通道，别再把 timer 装回去。
#
# 安全约束：只快进，永不强推/reset；GitHub 走 SSH deploy key（本机 HTTPS
# 被墙、SSH 通）；任何失败只记日志不致命。
set -euo pipefail

# 源仓库默认就是本脚本所在的那棵树：脚本住在 <检出>/deploy/observability/ops/ 里，向上找到含 deploy/scripts 的检出根
# 即检出根。检出位置逐机不同（旧机 /root/omc_workspace、新机 ~/work/…），写成字面量
# 的那一份只在一台机器上成立，换机后它以「源仓库不存在」退出——和「根本没配」分不开。
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC_REPO="${1:-$(cd "$SCRIPT_DIR" && while [ "$(pwd)" != "/" ] && [ ! -d "$(pwd)/deploy/scripts" ]; do cd ..; done; pwd)}"
BARE="${2:-/var/lib/cogneva-data/git-remote}"
# deploy key 没有可推导的位置（它不在检出里、也不该进检出），所以不给默认值：
# 空串让下面那条存在性检查以「未设置」的措辞失败，而不是指向某台机器上的路径。
DEPLOY_KEY="${COGNEVA_DEPLOY_KEY:-}"
UPSTREAM_URL="${COGNEVA_UPSTREAM_URL:-git@github.com:hcipengm/cogneva.git}"
SYNC_SCRIPT="$SCRIPT_DIR/sync-git-remote.sh"

# flock 防重入：上一轮 fetch/推送还没跑完时跳过。
LOCK="/tmp/cogneva-upstream-pull.lock"
exec 9>"$LOCK"
if ! flock -xn 9; then
  echo "another upstream pull in progress; skip" >&2
  exit 0
fi

log() { echo "[$(date '+%Y-%m-%d %H:%M:%S')] $*"; }

[ -d "$SRC_REPO/.git" ] || { log "源仓库不存在: $SRC_REPO" >&2; exit 1; }
[ -f "$BARE/HEAD" ] || { log "bare 仓库不存在: $BARE（bootstrap 未 seed？）" >&2; exit 1; }
[ -n "$DEPLOY_KEY" ] || { log "未设置 COGNEVA_DEPLOY_KEY（指向 GitHub 的 SSH deploy key）" >&2; exit 1; }
[ -f "$DEPLOY_KEY" ] || { log "deploy key 不存在: $DEPLOY_KEY" >&2; exit 1; }

# GIT_CONFIG_GLOBAL=/dev/null：绕开宿主全局 git 配置里的 HTTPS 重写/署名，
# 仓库级配置（user/remote）不受影响；显式指定 deploy key，不吃 ssh-agent。
export GIT_CONFIG_GLOBAL=/dev/null
export GIT_TERMINAL_PROMPT=0
export GIT_SSH_COMMAND="ssh -i $DEPLOY_KEY -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new"

log "fetching upstream main from $UPSTREAM_URL"
if ! git -C "$SRC_REPO" fetch "$UPSTREAM_URL" main; then
  log "fetch 失败（网络/密钥？）；下轮重试" >&2
  exit 1
fi

UPSTREAM="$(git -C "$SRC_REPO" rev-parse FETCH_HEAD)"
BARE_MAIN="$(git --git-dir="$BARE" rev-parse main 2>/dev/null || true)"

if [ "$UPSTREAM" = "$BARE_MAIN" ]; then
  log "bare main 已是上游 ${UPSTREAM:0:12}，无事可做"
  exit 0
fi

# 工作树干净且停在 main 分支：快进合并本地 main，再串调既有同步脚本
# （它自带祖先校验，推本地 main → bare）。
DIRTY="$(git -C "$SRC_REPO" status --porcelain | head -1 || true)"
CUR_BRANCH="$(git -C "$SRC_REPO" symbolic-ref --quiet --short HEAD 2>/dev/null || true)"
if [ -z "$DIRTY" ] && [ "$CUR_BRANCH" = "main" ]; then
  log "工作树干净，ff-only 合并本地 main → ${UPSTREAM:0:12}"
  git -C "$SRC_REPO" merge --ff-only "$UPSTREAM"
  if [ -x "$SYNC_SCRIPT" ]; then
    "$SYNC_SCRIPT" "$SRC_REPO" "$BARE" || log "sync-git-remote 失败（不致命）" >&2
  fi
  log "done（经本地 main）"
  exit 0
fi

# 工作树忙：不动用户现场，直接把上游提交快进推给 bare。普通 push 对已
# 存在引用天然拒绝非快进，分叉时祖先校验先拦下并留人工处置。
log "工作树忙（dirty='${DIRTY:-none}' branch='${CUR_BRANCH:-detached}'），直推上游到 bare"
if [ -n "$BARE_MAIN" ] && ! git -C "$SRC_REPO" merge-base --is-ancestor "$BARE_MAIN" "$UPSTREAM"; then
  log "bare main 与上游分叉（bare=$BARE_MAIN upstream=$UPSTREAM），拒绝推送，人工处置" >&2
  exit 1
fi
git -C "$SRC_REPO" push "$BARE" "$UPSTREAM:main"
log "done（直推 bare）: ${BARE_MAIN:0:12} -> ${UPSTREAM:0:12}"
"#,
    },
    ObservabilityFile {
        path: r#"ops/sync-git-remote.sh"#,
        contents: r#"#!/usr/bin/env bash
# 宿主主线 → K3s git-remote bare 仓库同步。
#
# 【已被取代，除救援外不要启用】集群内的主线跟踪部署器现在自己从各平台取
# 上游 main 并 CAS 推进 bare（配置 self_evolution.mainline_deployer.upstreams）。
# 本脚本连同 /etc/crontab 里那行 `*/5` 以及 pull-upstream-main.sh 的 timer
# 都属旧的宿主写者链：两个写者同时推 bare 的 main 会互相打脸，正常部署
# 应全部停用。本脚本保留作无网/救援时的手动通道（宿主能直连 GitHub）。
#
# 停用宿主写者（2026-09-19 已做）：
#   systemctl disable --now cogneva-upstream-pull.timer
#   /etc/crontab 里本脚本那行改注释（原文件备份 /etc/crontab.bak-20260919）
#
# 安全约束：只快进（--no-force）；分叉即报错留人工处置，绝不强推覆盖。
set -euo pipefail

# 源仓库默认就是本脚本所在的那棵树：脚本住在 <检出>/deploy/observability/ops/ 里，向上找到含 deploy/scripts 的检出根
# 即检出根。检出位置逐机不同，写成字面量的那一份只在某一台机器上成立。
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SRC_REPO="${1:-$(cd "$SCRIPT_DIR" && while [ "$(pwd)" != "/" ] && [ ! -d "$(pwd)/deploy/scripts" ]; do cd ..; done; pwd)}"
BARE="${2:-/var/lib/cogneva-data/git-remote}"

[ -d "$SRC_REPO/.git" ] || { echo "源仓库不存在: $SRC_REPO" >&2; exit 1; }
[ -f "$BARE/HEAD" ] || { echo "bare 仓库不存在: $BARE（bootstrap 未 seed？）" >&2; exit 1; }

LOCAL_MAIN="$(git -C "$SRC_REPO" rev-parse main)"
REMOTE_MAIN="$(git --git-dir="$BARE" rev-parse main 2>/dev/null || true)"

if [ "$LOCAL_MAIN" = "$REMOTE_MAIN" ]; then
  exit 0
fi

# 快进校验：bare main 必须是本地 main 的祖先，否则分叉报错。
if [ -n "$REMOTE_MAIN" ] && ! git -C "$SRC_REPO" merge-base --is-ancestor "$REMOTE_MAIN" "$LOCAL_MAIN"; then
  echo "bare main 与宿主 main 分叉（bare=$REMOTE_MAIN local=$LOCAL_MAIN），拒绝推送，人工处置" >&2
  exit 1
fi

git -C "$SRC_REPO" push "$BARE" main:main
echo "synced: $REMOTE_MAIN -> $LOCAL_MAIN"
"#,
    },
    ObservabilityFile {
        path: r#"ops/units/k3s/cogneva-upstream-pull.service"#,
        contents: r#"[Unit]
Description=Cogneva upstream GitHub main pull (host repo -> k3s git-remote bare)
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
# 检出位置逐机不同（旧机 /root/omc_workspace、新机 ~/work/…），所以单元里不写死。
# 装机时把 COGNEVA_CHECKOUT=<检出根> 写进 /etc/cogneva/host.conf；没写就让启动
# 以一句点名该变量的错误失败——写一个只在某一台机器上存在的路径，失败信息指向的
# 是一个根本不该存在的目录，读起来跟「这台机器没装好」是两回事，实际是同一个。
Environment=COGNEVA_CHECKOUT=
EnvironmentFile=-/etc/cogneva/host.conf
ExecStart=/bin/sh -c 'exec "${COGNEVA_CHECKOUT:?COGNEVA_CHECKOUT 未设置：检出位置见本单元注释}/deploy/observability/ops/pull-upstream-main.sh"'
Nice=10
"#,
    },
    ObservabilityFile {
        path: r#"ops/units/k3s/cogneva-upstream-pull.timer"#,
        contents: r#"[Unit]
Description=Run cogneva upstream main pull every 10 minutes

[Timer]
OnCalendar=*:0/10
Persistent=true

[Install]
WantedBy=timers.target
"#,
    },
    ObservabilityFile {
        path: r#"ops/units/systemd/cogneva.service"#,
        contents: r#"[Unit]
Description=Cogneva 7x24 Autonomous Multi-Agent Platform
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=/opt/cogneva/cogneva
ExecReload=/bin/kill -HUP $MAINPID
Restart=on-failure
RestartSec=5
StandardOutput=journal
StandardError=journal
SyslogIdentifier=cogneva
Environment=COGNEVA_CONFIG_PATH=/etc/cogneva/cogneva.json
Environment=COGNEVA_WEB_DIR=/opt/cogneva/web
Environment=RUST_LOG=info

# Security hardening (optional — adjust for your environment)
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/cogneva-data /var/log/cogneva /run/cogneva

[Install]
WantedBy=multi-user.target
"#,
    },
    ObservabilityFile {
        path: r#"ops/units/systemd/cogneva-backup-offsite.service"#,
        contents: r#"[Unit]
Description=Cogneva offsite copy of the backup packages (restic)
Documentation=file:/opt/cogneva/README.md
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
# 跑在宿主上而不是集群里：这条腿要走外网、要拿仓库口令，而「业务 Pod 零凭证」
# 是硬约束——把 restic 塞进备份 Job 等于让一个业务 Pod 握着异地仓库的钥匙。
# 备份 Job 只管把包写到本机目录，这一步把那个目录推到仓库里。
ExecStart=/usr/local/lib/cogneva/backup-offsite-restic.sh
User=root
Group=root

# 非密钥的配置（仓库地址、保留策略）走一个 0644 文件：其中没有任何秘密，
# 而把它设成加密凭证会让「仓库地址换了」也要动一次 systemd-creds。
# cred: perms=0644 rotator=operator — 仓库地址与保留策略；里面没有任何秘密，所以敢让它是 0644
EnvironmentFile=/etc/cogneva/backup-offsite.env

# 密钥只经 systemd 加密凭证进入：`LoadCredentialEncrypted` 的值由宿主密钥解密，
# 落在 $CREDENTIALS_DIRECTORY 里（tmpfs，只此进程可见），磁盘上不存在明文口令。
# 明文文件在 install-backup-offsite.sh 里加密完即删——「加密完之后还留一份明文」
# 会让这条约束只剩一句声明。
# cred: perms=0400 rotator=operator — restic 仓库口令；加密后明文文件由安装脚本删除，运行时只在 tmpfs
LoadCredentialEncrypted=restic-password:/etc/cogneva/credentials/restic-password.cred
# cred: perms=0400 rotator=operator — 桶的写权限密钥；桶策略不给 DeleteObject，丢了两份副本不会一起没
LoadCredentialEncrypted=aws-access-key-id:/etc/cogneva/credentials/aws-access-key-id.cred
# cred: perms=0400 rotator=operator — 同上，与 access-key-id 配成一对
LoadCredentialEncrypted=aws-secret-access-key:/etc/cogneva/credentials/aws-secret-access-key.cred

# 失败要让 systemd 记下来：定时器下这一跑失败了，下一次不会补做，只有 journal
# 和 `systemctl status` 能说清是哪一步。
StandardOutput=journal
StandardError=journal
SyslogIdentifier=cogneva-backup-offsite
TimeoutStartSec=3h

NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
PrivateTmp=true
# ProtectSystem=strict 已经把整棵树设成只读，可写的只有下面这两个由 systemd
# 建出来的目录：restic 的缓存，以及它自己的状态。要推的那棵备份目录因此天然
# 是只读的——这条腿不该有改动备份包的能力。
CacheDirectory=cogneva-backup-offsite
StateDirectory=cogneva-backup-offsite

[Install]
WantedBy=multi-user.target
"#,
    },
    ObservabilityFile {
        path: r#"ops/units/systemd/cogneva-backup-offsite.timer"#,
        contents: r#"[Unit]
Description=Push cogneva backup packages to the offsite restic repository

[Timer]
# 时刻是算出来的，不是写的：备份作业的排期、时区与它的两个界都在
# deploy/helm/cogneva/values.yaml 里，install-backup-offsite.sh 把它们读出来，
# 换成「备份最晚可能跑完的那一刻」的宿主本地时刻填进 @ON_CALENDAR@。
# 为什么必须这样：这一步推的是本机目录里已有的包，跑在包还没写出来的时候只会把
# 上一次的再推一遍，而推成功是绿的——前一天写死的 02:17 是照着 03:17 排的，
# 可那个 03:17 是 UTC（= 本地 11:17），于是每天的推都早于当天那份包九个多小时。
OnCalendar=@ON_CALENDAR@
Persistent=true
RandomizedDelaySec=300
AccuracySec=60

[Install]
WantedBy=timers.target
"#,
    },
    ObservabilityFile {
        path: r#"ops/units/launchd/cogneva.plist"#,
        contents: r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- 仅供开发态/Lima VM 内参考：生产一键路径由 bootstrap.sh（K3s）托管，无需本单元 -->
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.cogneva.cogneva</string>

    <key>ProgramArguments</key>
    <array>
        <string>/opt/cogneva/cogneva</string>
    </array>

    <key>WorkingDirectory</key>
    <string>/opt/cogneva</string>

    <key>StandardOutPath</key>
    <string>/var/log/cogneva/cogneva.log</string>

    <key>StandardErrorPath</key>
    <string>/var/log/cogneva/cogneva.error.log</string>

    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
        <key>Crashed</key>
        <true/>
    </dict>

    <key>RunAtLoad</key>
    <true/>

    <key>ThrottleInterval</key>
    <integer>5</integer>

    <key>EnvironmentVariables</key>
    <dict>
        <key>COGNEVA_CONFIG_PATH</key>
        <string>/etc/cogneva/cogneva.json</string>
        <key>COGNEVA_WEB_DIR</key>
        <string>/opt/cogneva/web</string>
        <key>RUST_LOG</key>
        <string>info</string>
    </dict>
</dict>
</plist>
"#,
    },
    ObservabilityFile {
        path: r#"ops/units/k8s/cogneva.service"#,
        contents: r#"# Cogneva 裸机 systemd 单元（生产周边参考，不进 bootstrap 一键路径——
# 一键路径一律经 K3s/K8s 运行容器镜像）。适用于不用容器编排的裸机部署：
# 二进制放 /opt/cogneva/bin/cogneva，配置 /etc/cogneva/cogneva.json，
# 数据目录沿用 /var/lib/sf-data（与容器内挂载路径一致，便于互相迁移）。
[Unit]
Description=Cogneva AI Multi-Agent Collaboration Platform
Documentation=https://github.com/hcipengm/cogneva
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=/opt/cogneva/bin/cogneva
ExecReload=/bin/kill -HUP $MAINPID

# Security hardening
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/sf-data /var/log/cogneva
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectControlGroups=true

# Resource limits
LimitNOFILE=65536
LimitNPROC=4096

# Environment
Environment="RUST_LOG=info"

# Restart policy
Restart=on-failure
RestartSec=5s
StartLimitInterval=60s
StartLimitBurst=3

# Graceful shutdown timeout
TimeoutStopSec=30s

[Install]
WantedBy=multi-user.target
"#,
    },
    ObservabilityFile {
        path: r#"ops/observability-install.sh"#,
        contents: r#"#!/usr/bin/env bash
# Cogneva 可观测性栈一键安装脚本
#
# 用法:
#   ./install.sh                  # 默认：small 档指标栈 + Loki/ClickHouse 两个日志与
#                                 #        时序明细后端（适配 4C/7.5G 单节点，本机）
#   PROFILE=full ./install.sh     # 指标栈换成全量档（alertmanager 等），面向多节点生产
#   BACKENDS=0 ./install.sh       # 不装 Loki / ClickHouse，只要指标栈
#
# PROFILE 只决定指标栈（kube-prometheus-stack）用缩配还是全量 values；
# 日志与时序明细后端是否安装由 BACKENDS 独立控制，两者互不牵连。

set -euo pipefail

PROFILE="${PROFILE:-small}"
BACKENDS="${BACKENDS:-1}"

# 等的上限，带单位（helm 与 kubectl 都认 `600s` 这种写法）。三个数分开给，因为它们
# 等的东西不同：装一整套指标栈、装一个 Jaeger、等一批 Pod 变 Ready。慢盘上要抬的是
# 头一个，抬它不该连带把后两个也拖长。
STACK_WAIT="${COGNEVA_OBS_STACK_WAIT:-600s}"
JAEGER_WAIT="${COGNEVA_OBS_JAEGER_WAIT:-300s}"
PODS_READY_WAIT="${COGNEVA_OBS_PODS_READY_WAIT:-300s}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../../.." && pwd)"
# 观测栈的 Helm values、清单与夹具由 typed renderer 现场生成（不落仓）；安装前现生成。
if [ -f "${REPO_ROOT}/deploy/scripts/lib/rendered-cache.sh" ]; then
    bash "${REPO_ROOT}/deploy/scripts/lib/rendered-cache.sh" --ensure "${REPO_ROOT}" >/dev/null
fi
HELM_DIR="${SCRIPT_DIR}/../helm"
MANIFESTS_DIR="${SCRIPT_DIR}/../manifests"
NAMESPACE="monitoring"
GRAFANA_PW_FILE="${HOME}/.cogneva/grafana-admin-password"

# 颜色定义
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m' # No Color

log_info()  { echo -e "${GREEN}[INFO]${NC}  $*"; }
log_warn()  { echo -e "${YELLOW}[WARN]${NC}  $*"; }
log_error() { echo -e "${RED}[ERROR]${NC} $*" >&2; }

# ─── 前置检查 ─────────────────────────────────────────────────────
check_prerequisites() {
    log_info "检查前置依赖..."

    if ! command -v kubectl &> /dev/null; then
        log_error "kubectl 未安装，请先安装 K3s 并配置 kubeconfig"
        exit 1
    fi

    if ! command -v helm &> /dev/null; then
        log_error "helm 未安装，请执行: curl https://raw.githubusercontent.com/helm/helm/main/scripts/get-helm-3 | bash"
        exit 1
    fi

    if ! kubectl cluster-info &> /dev/null; then
        log_error "无法连接 K3s 集群，请检查 kubeconfig"
        exit 1
    fi

    log_info "前置依赖检查通过 ✓"
}

# ─── 添加 Helm 仓库 ───────────────────────────────────────────────
add_helm_repos() {
    log_info "添加 Helm 仓库..."
    helm repo add prometheus-community https://prometheus-community.github.io/helm-charts 2>/dev/null || true
    helm repo add jaegertracing https://jaegertracing.github.io/helm-charts 2>/dev/null || true
    helm repo update
    log_info "Helm 仓库更新完成 ✓"
}

# ─── ClickHouse 凭证（只能在清单之前）───────────────────────────
# 仓库零可用密钥：首次安装生成强随机密码存 monitoring/clickhouse-credentials，
# 再镜像一份到 cogneva/clickhouse-password 供安全网关连接（跨命名空间不能在
# Pod env 里直接引用 Secret，只能各存一份，值同源）。已存在则保留不动。
ensure_clickhouse_credentials() {
    log_info "准备 ClickHouse 凭证..."

    if ! kubectl -n "${NAMESPACE}" get secret clickhouse-credentials >/dev/null 2>&1; then
        local pw
        pw="$(openssl rand -hex 24)"
        create_secret_from_value clickhouse-credentials password "${pw}"
        log_info "clickhouse-credentials 已生成随机密码"
    else
        log_info "clickhouse-credentials 已存在，保留不动"
    fi
}

# 用值建 Secret，值不经过 argv（--from-literal 会把密码暴露在宿主的 ps 里）。
# 非敏感的伴生键经 extra 透传给 kubectl（形如 --from-literal=admin-user=admin）。
create_secret_from_value() {
    local name="$1" key="$2" value="$3"
    shift 3
    local dir
    dir="$(mktemp -d)"
    chmod 700 "${dir}"
    ( umask 077; printf '%s' "${value}" > "${dir}/${key}" )
    kubectl -n "${NAMESPACE}" create secret generic "${name}" \
        --from-file="${key}=${dir}/${key}" "$@" --dry-run=client -o yaml | kubectl apply -f - >/dev/null
    rm -rf "${dir}"
}

# ─── Grafana 管理员凭证 ───────────────────────────────────────────
# 清单里不声明这个 Secret：写字面量等于把密码提交进仓库（历史清不掉），写空值
# 则每次 apply 都把已生效的密码清掉。所以安装时生成一次、已存在则保留，密码落
# 一份 600 的本地文件，日志只给路径。轮换用 scripts/rotate-grafana-password.sh。
ensure_grafana_admin_credentials() {
    log_info "准备 Grafana 管理员凭证..."

    if kubectl -n "${NAMESPACE}" get secret grafana-admin-credentials >/dev/null 2>&1; then
        log_info "grafana-admin-credentials 已存在，保留不动"
        return
    fi

    local pw
    pw="$(openssl rand -base64 20)"
    create_secret_from_value grafana-admin-credentials admin-password "${pw}" --from-literal=admin-user=admin
    mkdir -p "$(dirname "${GRAFANA_PW_FILE}")"
    ( umask 077; printf '%s\n' "${pw}" > "${GRAFANA_PW_FILE}" )
    log_info "grafana-admin-credentials 已生成随机密码，写入 ${GRAFANA_PW_FILE}（权限 600）"
}

# ─── 清单交付处置（与集群内收敛循环共用一张表）─────────────────────
# 哪些清单永不交付、哪些由 BACKENDS 开关决定，写在
# `manifests/delivery-dispositions.txt` 里。首次安装（本脚本）与周期收敛
# （部署器 Pod）读同一份：两处各留一份名单必然会分叉，分叉的样子是
# 「装的时候跳过、收敛的时候照做」，互相拆台。
DISPOSITIONS_FILE="${MANIFESTS_DIR}/delivery-dispositions.txt"

# 打出该文件的处置（`exempt`/`backends`）；没登记则打空并返回 1。
# 没登记不是跳过理由——调用方按「交付」处理，这是刻意的失效方向。
disposition_of() {
    local want="$1" name disp reason
    [ -f "${DISPOSITIONS_FILE}" ] || return 1
    while read -r name disp reason; do
        case "${name}" in ''|'#'*) continue ;; esac
        if [ "${name}" = "${want}" ]; then
            printf '%s' "${disp}"
            return 0
        fi
    done < "${DISPOSITIONS_FILE}"
    return 1
}

# 需要 monitoring.coreos.com CRD 的清单：CRD 由 chart 安装，先应用会直接报
# "no matches for kind"，所以这几个只能在 chart 之后。按**文件内容的 kind**
# 判，不按名单——名单会漏掉新加的那个 ServiceMonitor。
needs_monitoring_crds() {
    grep -qE '^[[:space:]]*kind:[[:space:]]*(ServiceMonitor|PodMonitor|ScrapeConfig|PrometheusRule)[[:space:]]*$' "$1"
}

# 该文件这一轮该不该交付：打印跳过理由，空表示交付。
#
# 未登记 → 交付。这是刻意的失效方向：漏登记的结果是它被应用（看得见），反
# 方向是静默不交付，而那正是这条路要修的缺陷。覆盖方向由 CI 门禁兜（目录里
# 每个 yaml 都必须在这里有一行），所以漏登记进不了仓库，运行时这一步只是兜底。
skip_reason() {
    local base="$1" disp
    disp="$(disposition_of "${base}")" || disp=""
    case "${disp}" in
        ''|deliver)
            return 0 ;;
        exempt)
            printf '%s' "已登记为永不交付（见 delivery-dispositions.txt）" ;;
        backends)
            if [ "${BACKENDS}" != "1" ]; then
                printf '%s' "BACKENDS=0"
            fi ;;
    esac
}

# 处置表自身的检查：取值只认那两个，指向的文件必须真在。
# 放在部署之前跑一次，而不是在 skip_reason 里 `exit`——那个函数是在命令替换
# 里调的，`exit` 只会结束子 shell，表写错会退化成"静默按交付处理"。
validate_dispositions() {
    local name disp reason
    [ -f "${DISPOSITIONS_FILE}" ] || { log_error "缺少 ${DISPOSITIONS_FILE}"; exit 1; }
    while read -r name disp reason; do
        case "${name}" in ''|'#'*) continue ;; esac
        case "${disp}" in
            deliver|exempt|backends) ;;
            *)
                log_error "${DISPOSITIONS_FILE##*/}: ${name} 的处置值非法: ${disp:-（空）}"
                exit 1
                ;;
        esac
        if [ ! -f "${MANIFESTS_DIR}/${name}" ]; then
            log_error "${DISPOSITIONS_FILE##*/}: ${name} 指向的文件不存在"
            exit 1
        fi
    done < "${DISPOSITIONS_FILE}"

    # 反向覆盖：目录里有、表里没有的清单。这里只警告不拦——记账的小疏漏不该
    # 挡住监控装机（按「交付」处理，方向是安全的），拦的责任在 CI 门禁。
    local f
    for f in "${MANIFESTS_DIR}"/*.yaml; do
        if ! disposition_of "$(basename "$f")" >/dev/null; then
            log_warn "${DISPOSITIONS_FILE##*/}: $(basename "$f") 没有登记处置，按交付处理"
        fi
    done
}

deploy_manifests() {
    log_info "部署 K8s 基础资源 (Namespace / Secret / ServiceMonitor / Dashboard)..."

    # 命名空间先于一切：下面的凭证准备要在它里面建 Secret，首次安装时它还
    # 不存在——若等遍历清单时才创建，凭证那一步会在空命名空间上失败。
    log_info "应用: 01-namespace.yaml"
    kubectl apply -f "${MANIFESTS_DIR}/01-namespace.yaml"

    # 清单里没有 Grafana 的那个 Secret：它必须由这里在 apply 之前备好
    # （kube-prometheus-stack 的 grafana 从 existingSecret 读）。
    ensure_grafana_admin_credentials

    for f in "${MANIFESTS_DIR}"/*.yaml; do
        local base reason
        base="$(basename "$f")"
        # 01 已在上面应用（凭证准备依赖它）。
        [ "${base}" = "01-namespace.yaml" ] && continue
        reason="$(skip_reason "${base}")"
        if [ -n "${reason}" ]; then
            log_warn "跳过: ${base}（${reason}）"
            continue
        fi
        # 凭证只能在清单之前备好：ClickHouse 从 secretKeyRef 读密码。
        [ "${base}" = "09-clickhouse.yaml" ] && ensure_clickhouse_credentials
        if needs_monitoring_crds "$f"; then
            log_info "延后: ${base}（等待 chart 安装 CRD）"
            continue
        fi
        log_info "应用: ${base}"
        kubectl apply -f "$f"
    done

    log_info "基础资源部署完成 ✓"
}

# ─── 宿主读数生产者的抓取目标：给本机节点打标 ──────────────────────
# `image_wiring_yes` 的生产者是宿主侧的一个 systemd 单元，既不在集群里、也不在
# 镜像里——它存在的理由正是「镜像滚不上去」，做进镜像就等于让它等它自己报告的
# 那次滚动。抓取配置按节点标签选目标，而「装了那个单元的是哪台机器」只有安装器
# 自己知道：本脚本就跑在它上面。
#
# 标上了而单元没装，结果是这个抓取目标 DOWN——那是对的读数（声明了、没在跑）。
# 不标的话，目标根本不存在，与「这台机器压根不该有这个生产者」同形。
label_host_producer() {
    local node
    node="$(hostname -s 2>/dev/null || true)"
    if [ -z "${node}" ] || ! kubectl get node "${node}" >/dev/null 2>&1; then
        log_warn "本机主机名（${node:-读不到}）不是已知节点，跳过打标；宿主读数的抓取目标将没有目标"
        return 0
    fi
    kubectl label node "${node}" cogneva.io/host-producer=true --overwrite >/dev/null \
        && log_info "已给节点 ${node} 打标 cogneva.io/host-producer=true（宿主读数的抓取目标）"
}

# ─── chart 安装之后才能应用的清单 ─────────────────────────────────
deploy_crd_dependent_manifests() {
    label_host_producer
    for f in "${MANIFESTS_DIR}"/*.yaml; do
        local base reason
        base="$(basename "$f")"
        needs_monitoring_crds "$f" || continue
        reason="$(skip_reason "${base}")"
        if [ -n "${reason}" ]; then
            log_warn "跳过: ${base}（${reason}）"
            continue
        fi
        log_info "应用: ${base}"
        kubectl apply -f "$f"
    done
}

# ─── 把 ClickHouse 密码镜像给安全网关命名空间 ─────────────────────
# 网关从 cogneva-secrets-oob/clickhouse-password 读，值必须与 ClickHouse 服务端一致。
# 写带外那一份而不是 cogneva-secrets：观测栈的口令今天只被网关读，放进内部份
# 等于把它铺给持那一份的每个业务 Pod（那份是整对象 get）。写错对象不会报错，
# 只会让网关永远读到一个空口令、而观测栈这边看起来一切正常。
mirror_clickhouse_password() {
    kubectl -n cogneva get ns >/dev/null 2>&1 || { log_warn "cogneva 命名空间不存在，跳过密码镜像"; return; }
    local pw_b64
    pw_b64="$(kubectl -n "${NAMESPACE}" get secret clickhouse-credentials -o jsonpath='{.data.password}')"
    kubectl -n cogneva get secret cogneva-secrets-oob >/dev/null 2>&1 \
        || kubectl -n cogneva create secret generic cogneva-secrets-oob
    kubectl -n cogneva patch secret cogneva-secrets-oob --type=json \
        -p="[{\"op\":\"add\",\"path\":\"/data/clickhouse-password\",\"value\":\"${pw_b64}\"}]" >/dev/null 2>&1 \
        || kubectl -n cogneva patch secret cogneva-secrets-oob --type=merge \
            -p="{\"data\":{\"clickhouse-password\":\"${pw_b64}\"}}" >/dev/null
    log_info "ClickHouse 密码已镜像到 cogneva-secrets-oob"
}

# ─── 入口形态决定可达性探针探哪里 ────────────────────────────────
# 探针目标有一半由入口形态决定（traefik 还是 ingress-nginx），而 Prometheus 的
# 静态目标不会判断"这个地址在我这台机器上该不该存在"：选错就是一条
# probe_success=0，与真断线同形。所以这里按 IngressClass 选，**认不出来就不加**，
# 由调用方明说"入口可达性没有目标"——少一条读数看得见，错的读数看不见。
#
# 优先用默认 IngressClass：同时装着两个 controller 时，"默认"才是入口实际走的
# 那一条；没有标默认才退回任意一个。
resolve_reachability_values() {
    local ctrl=""
    local classes
    classes="$(kubectl get ingressclass -o jsonpath='{range .items[*]}{.metadata.annotations.ingressclass\.kubernetes\.io/is-default-class}{"|"}{.spec.controller}{"\n"}{end}' 2>/dev/null)"
    ctrl="$(printf '%s\n' "${classes}" | awk -F'|' '$1=="true"{print $2; exit}')"
    if [ -z "${ctrl}" ]; then
        ctrl="$(printf '%s\n' "${classes}" | awk -F'|' 'NF>1 && $2!=""{print $2; exit}')"
    fi
    case "${ctrl}" in
        *traefik.io/ingress-controller*)
            printf '%s' "${HELM_DIR}/kube-prometheus-stack-values-reachability-traefik.yaml" ;;
        *k8s.io/ingress-nginx*|*nginx.org/ingress-controller*)
            printf '%s' "${HELM_DIR}/kube-prometheus-stack-values-reachability-nginx.yaml" ;;
        *)
            return 1 ;;
    esac
}

# ─── 部署 kube-prometheus-stack ───────────────────────────────────
deploy_prometheus_stack() {
    if [ "${PROFILE}" = "full" ]; then
        VALUES_FILE="${HELM_DIR}/kube-prometheus-stack-values.yaml"
        log_info "部署 kube-prometheus-stack 全量档（含 alertmanager 双副本）..."
    else
        VALUES_FILE="${HELM_DIR}/kube-prometheus-stack-values-small.yaml"
        log_info "部署 kube-prometheus-stack 缩配档（Prometheus + Grafana + node-exporter + kube-state-metrics）..."
    fi

    # 可达性探针的目标按入口形态二选一；认不出来就不加（见
    # resolve_reachability_values 里的理由），并在这里明说。
    local reach_args=()
    local reach=""
    if reach="$(resolve_reachability_values)"; then
        reach_args=(--values "${reach}")
        log_info "可达性探针目标：$(basename "${reach}")"
    else
        log_warn "认不出入口形态（IngressClass），本次不装可达性探针：入口与外网可达性不会有读数"
    fi

    helm upgrade --install kube-prometheus-stack prometheus-community/kube-prometheus-stack \
        --namespace "${NAMESPACE}" \
        --create-namespace \
        --values "${VALUES_FILE}" \
        ${reach_args[@]+"${reach_args[@]}"} \
        --wait \
        --timeout "${STACK_WAIT}"

    log_info "kube-prometheus-stack 部署完成 ✓"
}

# ─── 部署 Jaeger ──────────────────────────────────────────────────
deploy_jaeger() {
    log_info "部署 Jaeger (链路追踪)..."

    helm upgrade --install jaeger jaegertracing/jaeger \
        --namespace "${NAMESPACE}" \
        --values "${HELM_DIR}/jaeger-values.yaml" \
        --wait \
        --timeout "${JAEGER_WAIT}"

    log_info "Jaeger 部署完成 ✓"
}

# ─── 打开 k3s 自带 traefik 的指标端点 ─────────────────────────────
# 为什么不由收敛循环管：这个对象是 k3s 的集群级配置（namespace kube-system），
# 而循环的 Role 只覆盖 monitoring；放进去会让它每轮报一次权限被拒，而那条拒绝
# 在日志里看起来像"清单本身有问题"。
#
# 只在 k3s 上做：别的发行版没有 helm-controller 的 traefik chart，apply 一个
# 没人认领的 HelmChartConfig 只会留下一个永远不生效的对象。
enable_traefik_metrics() {
    local cfg="${SCRIPT_DIR}/../traefik-metrics-helmchartconfig.yaml"
    if [ ! -f "${cfg}" ]; then
        log_warn "找不到 ${cfg}，跳过入口代理指标开关；入口 5xx 率将没有数据"
        return 0
    fi
    if ! kubectl -n kube-system get helmchart traefik >/dev/null 2>&1; then
        log_info "不是 k3s 自带 traefik 的形态，跳过入口代理指标开关"
        return 0
    fi
    log_info "打开 traefik 指标端点（会触发一次入口滚动，几秒钟）..."
    kubectl apply -f "${cfg}"
}

# ─── 验证部署 ─────────────────────────────────────────────────────
verify_deployment() {
    log_info "验证部署状态..."

    kubectl wait --for=condition=Ready pods --all -n "${NAMESPACE}" --timeout="${PODS_READY_WAIT}"

    echo ""
    log_info "=== 部署状态 ==="
    kubectl get pods -n "${NAMESPACE}"

    echo ""
    log_info "=== 服务访问地址 ==="
    echo "  Prometheus:   https://prometheus.sf-network.local"
    echo "  Grafana:      https://grafana.sf-network.local    (admin / 密码见 ${GRAFANA_PW_FILE})"
    echo "  Alertmanager: https://alertmanager.sf-network.local"
    echo "  Jaeger:       https://jaeger.sf-network.local"
    echo ""
    log_warn "请先配置 DNS 或 /etc/hosts 指向 Ingress IP"
    echo "  <K3s-Node-IP>  prometheus.sf-network.local grafana.sf-network.local alertmanager.sf-network.local jaeger.sf-network.local"
    echo ""
    log_warn "Grafana 管理员密码由安装时随机生成（${GRAFANA_PW_FILE}），不写在清单里；对外暴露前用 rotate-grafana-password.sh 轮换一次。"
}

# ─── 主流程 ───────────────────────────────────────────────────────
main() {
    echo "═══════════════════════════════════════════════════════════════"
    echo "  SF-Network 可观测性栈 — K3s 生产环境部署"
    echo "  采集（Prometheus/Node/K3s/Redis/Postgres/Qdrant/Traefik）＋ 分析（Grafana）"
    echo "  ＋ 可达性（Blackbox）＋ 日志（Loki，BACKENDS 开关）"
    echo "═══════════════════════════════════════════════════════════════"
    echo ""

    check_prerequisites
    # 交付处置表先自检：表写错就在这里断，别等它退化成"静默按交付处理"。
    validate_dispositions
    add_helm_repos
    deploy_manifests
    # 入口代理的指标端点是 k3s 集群级配置，只能在安装面打开（循环没有那份权）。
    # 它要在 chart 之前：抓取目标引用的是它开出来的那个端口。
    enable_traefik_metrics
    deploy_prometheus_stack
    # ServiceMonitor 依赖 chart 带来的 CRD，只能排在 chart 之后。
    deploy_crd_dependent_manifests
    # Loki / ClickHouse 清单已在 deploy_manifests 应用；这里把 ClickHouse 密码同步给
    # 网关命名空间，网关据此连 ClickHouse 写时序明细
    # （securityGateway.observability.clickhouse）。
    if [ "${BACKENDS}" = "1" ]; then
        mirror_clickhouse_password
    else
        log_info "BACKENDS=0：跳过日志与时序明细后端（Loki / ClickHouse）"
    fi
    if [ "${PROFILE}" = "full" ]; then
        deploy_jaeger
    fi
    verify_deployment

    echo ""
    log_info "全部部署完成！"
}

main "$@"
"#,
    },
    ObservabilityFile {
        path: r#"ops/rotate-grafana-password.sh"#,
        contents: r#"#!/usr/bin/env bash
# 轮换 Grafana 管理员密码

set -euo pipefail

NAMESPACE="monitoring"
SECRET_NAME="grafana-admin-credentials"

NEW_PASSWORD=$(openssl rand -base64 32)

kubectl patch secret "${SECRET_NAME}" -n "${NAMESPACE}" \
  --type='json' \
  -p='[{"op": "replace", "path": "/data/admin-password", "value":"'"$(echo -n "$NEW_PASSWORD" | base64 -w 0)"'"}]'

# 触发 Grafana Pod 重启以加载新密码
kubectl rollout restart deployment/sf-observability-grafana -n "${NAMESPACE}"

echo "Grafana 密码已更新并滚动重启"
echo "新密码: ${NEW_PASSWORD}"
echo "请妥善保存"
"#,
    },
    ObservabilityFile {
        path: r#"ops/observability-uninstall.sh"#,
        contents: r#"#!/usr/bin/env bash
# SF-Network 可观测性栈 — K3s 卸载脚本

set -euo pipefail

NAMESPACE="monitoring"

echo "警告：这将删除 monitoring namespace 中的所有资源（包括持久化数据）！"
read -r -p "确认卸载? [y/N] " response
if [[ ! "$response" =~ ^[Yy]$ ]]; then
    echo "已取消"
    exit 0
fi

echo "卸载 Helm releases..."
helm uninstall kube-prometheus-stack -n "${NAMESPACE}" 2>/dev/null || true
helm uninstall loki -n "${NAMESPACE}" 2>/dev/null || true
helm uninstall jaeger -n "${NAMESPACE}" 2>/dev/null || true

echo "删除 Namespace (将级联删除所有资源)..."
kubectl delete namespace "${NAMESPACE}" --wait=false 2>/dev/null || true

echo "卸载完成。PVC 中的持久化数据如需彻底删除，请手动清理："
echo "  kubectl get pvc -n ${NAMESPACE}"
"#,
    },
    ObservabilityFile {
        path: r#"ops/baselines/alert-rule-firing-coverage.baseline"#,
        contents: r#"# 进程内那一库（observability.infra_watch.rules）里还没有「会响」证明的规则名。
# 一行一条。划掉一条 = 给它写了夹具；新债不许记进来（--update-baseline 会先拒绝）。
"#,
    },
    ObservabilityFile {
        path: r#"ops/baselines/alert-rule-proof.baseline"#,
        contents: r#"# 托管告警规则（deploy/observability/manifests/*prometheusrule*.yaml）里
# 还没有**本仓**证明的规则名。一行一条。划掉一条 = 它在本仓有了一格会响、一格不响；
# 新债不许记进来（--update-baseline 会先拒绝）。旧的证明先在值守那棵树里，搬过来就划掉。
"#,
    },
    ObservabilityFile {
        path: r#"ops/baselines/comment-capacity-figures.baseline"#,
        contents: r#"0322b568d348de5348d065b86200e47c521e1d1b
048002314a73eee1fc78c3b2ab2950397cd9aa86
054f0e2895ebcc575654036c8ce3d420a093339c
089a21d9b63451bb40517b2d9821681c82a6ae98
099a8f7a1c09eb9c2be11b23787731e63a36b0c5
0ea02ce4a788e06ec1433af65548952c128cd1d2
0f60cdc9c0f1fadab0ce09a9b8041ad32af14b9a
121d0c32843735154fbe18d0a50a2ceefcd856a3
12aaed40d28dcb35a07d2f96426701c76e0cb3b7
15d7233772e6d51be27eda3c3e002d69aa652372
169093a76360453caad5478ccdc8c1c29b958fcb
16b1b5ce2cc375cb488d6b57cc985de415d04067
1b2211b0535766831bead3d6b7095882be76c28e
1c6a70828136996455316a704afb880e38295d7c
1e7a665cf709c6762f86cf6f1b6ef29548a6fcf4
1f98e86401efd746bd5a4b9ae96ae7a4b35aadf6
20a70fedc7c8a1a169d6cf76c976aff71f7a3459
21622d7b79e02d919f7b2589013d7088368d5acb
220cda5002a0bab7c43100f8378f3d70e79292e1
22fdd446c53154ab01c598d10219054830c234fb
2373dcbf64b031a3bf78b0e91688194bb601fa82
23afbc7cc7085ebe978334082353d3903045130d
242f0464536f79714175d0a2b2d5a8d36f319cf8
242f0464536f79714175d0a2b2d5a8d36f319cf8
26b176a31d42e326c2d5a498550edb8fc830c3e0
26c8b29c1574e8c228a1ee911635a686d14db1db
293b268e03d9bcb028d96094264f5badf49dfb18
2adc6573c4b7db24e4c675e66b453212bed4dbb5
2b1d7383ece407879dd17ae5c8d166ef09916bd8
2d62b4b832c6bc73b8446f03fc0196c1f1b5b81e
32b1f60fe8fbde9c78f6b103ef524d14e4070f4a
33af7af63b26c79e9f7b445bc1f73f31419b2ad3
36cea48b5d1418d6007cc7bea71d944b9768e16e
388e87509b62424530f5149e260cc2406b9be815
3c550efcfb9221df5b78cc5c0b3c53e545a5226f
3cbc218470314154c5088170cc0d0f7c2eb61dfa
3f25c47827ce85d0f86cc1c37f4cf0ff3b353a94
3f3fa201039067b3f34f97892b1d9490d31c67c1
3f5ef2140cc8d30995764bf9d4e8cb03cba7db38
40a3fb484c8ba2cf45a7eccd98dc4a5210026781
428b70a14854c3c2253625b5b2a01a24f97c6c7d
4362dd10becfed1dd50387b686c2a93e36d173c3
4534299f2524c54938a64bb1c017b625f4009261
46fdaeabc8909c0912a4f18c59ec4a98220d5cff
4764db349bfb9da988ecae49cd76c485f88ddbf6
4a3b32b74603baf2ec1a591a4820fd977d15eb67
4b554aa7fd7c86116c248b99fb45a44a9642c159
4bd3028ac8189ed4530ff31b3beb9a4f53613509
4d055da43d995d42110157d7cc2ce03c4f5f5311
527a4e2f165b5dbfd34a53c3b5900ce08a35cf79
57d2482e3fc0b40a996c9b24a3a21b12a5b2167f
5854d9cfc162eb796d65c521b94358728b23bf0e
5854d9cfc162eb796d65c521b94358728b23bf0e
59e9bcac5fe5a1634217321b9933df2934ea7142
5a75feddb2344976c1fbfbfef5a5eb8430f0974e
5b11f5b67113519e9270fc99c7a1c0112cbf9660
5fc8fc545aebae0c1f3a73718893edd4e744a0e6
600c804c6ad7883c37e65308534ee54ded3bdec9
61dd2341d0d0ff6d7632b11573fee4a08b31e657
63466b2627415b92aff30e9c12f6a2b94213c503
63601060f2f0a47cdcd99f856bfd2afa62ba316d
63a310a2c647620c2ca7c2b900c8d9716e07f5d0
63ab4ae146c2fb1e990eb59b9c9dcd7e3a6359f9
65387c55d00567fc6d3bb3268ccac45161a6c1c9
6572459eb9af11d886a4671f907f87677389c47c
66d221437880f227edec9c16c566cdadc652df0e
6905d7282ceba05e6f0fa96a9059f1e9b12d3a90
699ef2c74e955d3d302bac2dcc0f3f9cc7961fc4
6a3eef8d49200fbb2d0e0fe9080f9844b11b3e59
6c612a12257c8fcdea336a011c428cb6539d5c09
6e096f5164c5b03efa95d56ea1a0978675fdad2b
703945c9e6a345a603a933a6b5b26263a0966f0d
707a8e0fe4e882d1f7af2cf97d2f11cc8209a756
72169e0eb5b965b7bc77081f63c6a16f5d51b52d
731f6ca04a624c66fc0343fadd913c85fba60122
73e41a2fe04af3ce5afc01c0f79b9204d540234a
749d5ec314f7af3c3639cd2956f9825097fb6bad
762a55ae78867a3ab6383a5b93e4275029775d12
775d01be88dc7a8e8a099312fd6168bcb861705c
7795dba7814971aedb409d3f02a2710005dd84b9
7995e27cd7ed495a28e94e0bbde8c28f8712460a
79f2e129ab1069596b07db5aae9d33c3958e36b7
7a97f4aac44dc2085163142bb031fff17cf80972
7c5e916f58a1d757c94f3613b524a58863d15489
7cd87b3572c3d9a5293e246994260d066c04f3e0
7efb7fb048ff0ba2aedcc8cf0b8c76e663a9b426
800eecec25514e3b2958bcbbe11aa59d0ee7314b
812cef65635adfc308447e62606ab4d62814e035
81e341f247bfa0ba39d204649dff1dc140428263
81e9d51f5d06732025396b7851df9211675dc908
82ffce338da1831c7d04874af613761fbd544669
84aecb4b4edd7ea79b4f00580e19e103611e9143
86018efac85d522e1f6f7f62bfa1bdbf44be2946
886ef87b8f1fc1585a999c9eb1610ed2b25a4c46
89161062e62e116f4ad528139ded67d0bc9c0919
898314fed486bddf9ab11ccf350794be25eff1ab
8bab0077fe84ca734156fa8c49acba60acc5625c
8bcb3fdd67b6557c0ed5e06a56f213f03bc3cd43
8c738f30e776a6a5edfd14abce66680cff144023
8ce272463a064d47c99e36b24b1366e561b2e2bc
8d6f65b81da7c8ac8a07e9696a738497435af45f
90d20d068ae0638bb6736ea4ded91ec68bb7c931
927cb975f1b83f01a672b57ae00c263e405925ce
9c0c040b392c5d3e1bb28473b02c408e508f8ad9
9d33f3c93a0b08d3818b93bd93b9988c0c0df194
9dc223e5d19b00a509b6076166218ec147a2d5e8
9ed355e272cd256b4a8fdce5336541b2e0d88283
a1e21fdb205cc62509cbd0767be95b815d9d5588
a43846e7ab72327a30b0a126e8264d0d4fee6e27
a7eb8e90f3fcdce922b1262a87f4e1c68677fb86
a9a3ed000e28b3f812c2356f8da83a44dce2edf7
aa88c5a490ab68d5c02074ffcf8461093925a20f
ab66548280258c57accba43a125596a331c427a0
abb1abfe03fc46766e7588fd402bba5dfd2672ba
acd3ec94ccc683ce63d153a3f38e0a679950c474
aff1396dc99fc0d637f3f5df963d5ac263bc8481
aff1adbe8a87b5f1949d12dac35dbfb1a0ffe466
b0d4cc6997c8335efdd0880095df56deea690cf4
b11602e5b67b1f33b8e27cc5bf332b63f868bab7
b21e49268cf2d5ad8626626b1a92240ec86d0514
b2731535592acc39508c0fafe53c42fb6956665e
b4425434bb5ef9d002aa1ca3fa69b62c40645255
b45c1e1367f0a4e40c9d5ddb68173731c4f227c2
b45dce275b3332977f2d52a0b94c782256f50377
b4726512bf41fc7f77361a4282d50679b93eb08d
b611be4e76a87062dcf564cf1f12b2366c49537d
b78340912f4f141399a805f390f410e55afe09ba
b7b07298ba0453354bf152261b585386f79e28ee
b9b1be43e21bb33a69100d8679807ada2ee22959
ba01ec978e8a33f93f9a1b76dfa0b86cce4036d0
ba0abeec662f4139707739c69f031448ff3b0e25
bbecd633edb002d6fe423a1afc4499e61a885670
bd16b04a2f894421d94734bf08799f2f3027f233
c070573764a5a45a6c47e11abb0ed73dcdd3e148
c1064ba2936d035ce429eba3a6e1c6bd61972dcb
c1b7fe19bda7138ca3f7577102a4c528bfd8e43f
c20b71d13080f76dc6111ef91a92b3d76f54062e
c213a428d2c76a688febe1005da09be463d07848
c309b11116b9ebba8b7814f607e1b2ff3289cc21
c5c7575dc593e7c8968969080843df9baeb52b61
c6220dca6aa17b6d914e40cd6d3d45d75494042f
c7c0b94db7193d2dcb92fdb082f4e13a4353b8d5
c9619b34a898e937662931b2da7b238fd712d8b0
c99da17954e565f7e03d4494663609a98b0be11d
cb5ebaa176d1268fd93a82b113ec711fd3931002
cc4ce342737a36773d4d506c1e0a9cff64f74543
cc6683ed612a0c13365853478d102c44685b89f5
ce122eb93dbf83a378639c14e328df29db1a6624
cec9b92e7677acc95f9be7a26d5719b8ae38d23a
cee083d5ca2865a1704c9fba852abf684e09f892
d380c0ffd414c30fd9458ab5f6bbea77a986af8c
d41e5488a8a67a6a5276b6aa4e8d1110e1c91215
d4accf7f874c98af0aec9009f2af90692d9c2f61
d6cef06b8a2eeebdd6ebe9b17f5757b0c6506322
d7d65a34d8377d1f9da1d747dc8f438a314c480b
d8fead4526ef4a6072135dbbe6c1126fe90cdabb
dbaad4dd8287c2b219900f2e750e9c129dfe535c
dc150cd62d99f50915df63e9a80a66336a591333
df613bd0e1ebddd6f4cb405fba10ce010f75bbc8
e1cba3a715170c42064068ece907b3dd700b59e4
e2533fa00e9bece256d7e9da2da7552186b9ea83
e3d18dc9d42c07c0d7374825166f72ac7ca912d3
e74d9affba2b6e5f71d6aad252f013aef5e213f2
e8627c0f9af0e386f0b1c13b4bbc2ef512db63ba
eaa13257cc441f17d4451a5f36336797d114851d
ec3a2bbd174661ab0d67f5d7b7d87f31fd3040b6
f2ed471d159f0c980cecbf9762a3d4964b9adcce
f414813e8b3567b0e43c11a8118b71d5be6113cc
f496574c7c83089c276944747e3e1847716b7745
f50c04302a890a57d3b5e27e13ca880ffad53529
f57eb6cd648b45b955566811d4a0dbf37cbd5d7a
f57eb6cd648b45b955566811d4a0dbf37cbd5d7a
f5c4129df892ac685bbb605b9a1bb2530bfdcaf2
f617dd7e52f3185d500c44a7de43cc0816c939dd
f682c2fcd09086db0044e3f3bb2ce9b9d411d6d1
f6b10cfb970353eb330717290945c805d21ff648
f6d39d244de0927db30e9bf710f26a0b3dbcc66b
f7ecaa297e618f1b380f3d4132dbbf450b4f9394
f97cf9407a3826b0bcdaa2c8b93b8cd7324b5053
fa57117c80e208e13c83f8ec4217b7972e3aefd3
fa5d8dfcc50c08509d25b0ce7ff21b2aae92b1a5
fae70d3007f154c92b3587dcfc7c0969dcf372b9
fb8825b6ce4a5572f39e9d67a0992d3d47c04d55
fb8825b6ce4a5572f39e9d67a0992d3d47c04d55
fbad32b18d41aa127ba704d6df0ac13e2b7d93d9
fd9904c970f383b68207793d799982408d674c52
fe0d5dd3d57a6e214dbd98b39cf6d85912c96e09
"#,
    },
    ObservabilityFile {
        path: r#"ops/baselines/config-default-bounds.baseline"#,
        contents: r#"# 配置面默认值的存量底账：每行「文件<TAB>未声明来源的条数」，只许减。
# 数的是 1) `fn default_…() -> T` 且函数体头两行里出现数字 token（注释与字符串不算，
# 所以 `A2A`、`"1.0.0"` 这类不是数），与 2) `impl Default for X` 块里 `字段: 数字`；
# 紧挨着的上一行写了 `// cap: fixed` 或 `// cap: derived` 的那一条已声明来源，不计入。
# 函数体只是一个具名常量时不算新的叶子——那个数已经在那条常量上判过。
# 减的办法：改成由一条读数算出（并补换输入值就跟着变的测试），或删掉它、说清
# 这件事此後由哪条读数在什么条件下被看见。门在 the_config_default_book_only_shrinks_test.rs。
crates/cog-core/src/config.rs	0
crates/cog-gateway/src/governance.rs	0
crates/cog-net/src/config.rs	0
crates/cog-reflection/src/config.rs	0
"#,
    },
    ObservabilityFile {
        path: r#"ops/baselines/generation-triggers.baseline"#,
        contents: r#"# 生成任务的触发点存量底账：每行「文件<TAB>条数」，只许减。
# 数的是创建生成任务的锚点：同一行同时出现 `INPUT_EVOLUTION_MODE` 与
# `EVOLUTION_MODE_GENERATE_CHANGE`——一处新的锚点就是又一条产生生成的旁路。
# 生成只有一条主路：意图进入 → 识别 → 任务行，整批交给生成器；新的触发点必须
# 先说明它为何不是旁路，并把这一行改小/删掉后才能进树。
# 门在 crates/cogneva/tests/the_generation_trigger_book_only_shrinks_test.rs。
crates/cog-github/src/discovery_loop.rs	3
crates/cog-github/src/landing.rs	1
crates/cog-reflection/src/baseline_port.rs	1
crates/cog-reflection/src/lib.rs	1
crates/cog-reflection/src/mainline_deployer.rs	1
crates/cog-reflection/src/signal_watcher.rs	1
"#,
    },
    ObservabilityFile {
        path: r#"ops/baselines/must-green-red-cases.baseline"#,
        contents: r#"# N126 棘轮：must-green 门里还没有声明红反例的（gate <TAB> kind）。只许减。
# 格式：<gate 路径> <TAB> no-test|no-red-case。加声明后把这行删掉，普查会拒绝过期的基线。
"#,
    },
    ObservabilityFile {
        path: r#"ops/baselines/state-files.baseline"#,
        contents: r#"# 盘上「每个 id 一份记录」的存量底账：每行「文件<TAB>条数」，只许减。
# 数的是拼出来的文件名：同一行里 `format!(` 之后先出现 `{`、再出现 `}.json"`。
# 固定的 `config.json` 不算——它不是每个 id 一份；夹具不计；临时目录不算。
# 减的办法：让它成为某条流上的事实（投影带水位与重建），或删掉这份盘上副本。
# 中间件（缓存、跨进程队列、一次性产物、文件后端自己的介质、未接流时的兜底）
# 在**那一行**写 `// state-file: <kind> — <为什么它不是第二份正本>`。
# 门在 the_state_file_book_only_shrinks_test.rs。
#
# 2026-11-27：清空——最后一处（落地账的文件）现在只在写口或读口没接上时兜底；
# 两边接上之后事实是正本，文件既不写也不读。
"#,
    },
    ObservabilityFile {
        path: r#"ops/baselines/eval-host-arm-footprint.baseline"#,
        contents: r#""#,
    },
];
