#!/usr/bin/env bash
# reads: prompts/default.yaml subject
# reads: prompts/system_prompts.yaml subject
# reads: config/cogneva.json subject
# writes: deploy/rendered/*/* generated
# writes: deploy/observability/* generated
# 固定输入由渲染器代码与根 prompts/default.yaml、prompts/system_prompts.yaml、config/cogneva.json 内嵌提供；
# 渲染产物落 deploy/rendered/、deploy/observability/。
# 预渲染部署 profile：渲染器（`cogneva render-manifests`）是唯一渲染实现，本脚本
# 把它的输出落成 standalone YAML（deploy/rendered/<profile>/），供元启动
# "读目录 -> kubectl apply" 消费。
#
# 用法：
#   bash deploy/scripts/render-deploy.sh           # 渲染全部 profile，写回 deploy/rendered/
#   bash deploy/scripts/render-deploy.sh --out DIR # 同上，但产物只写到 DIR，一个字节都不碰仓
#
# `deploy/rendered/` 不进仓：读者（引导器构建、契约测试、部署门、集群内落地端）在
# **读的那一刻**生成它，入口是 scripts/lib/rendered-cache.sh；它调这里的 `--out`。
# `--out` 先把治理投影写进临时副本——整条渲染链不写仓。没有「产物是否新鲜」这道门：
# 够了就现场生成，生成物不是被比对的对象。
#
# 额度里的节点数（DaemonSet 逐节点铺开）在写回的那一路从当前连着的集群读；
# 没有集群的机器要显式给拓扑：COGNEVA_NODES=N bash deploy/scripts/render-deploy.sh。
# `--out` 只按生成文件首部记下的拓扑重算，不需要集群。
#
# 渲染器二进制经 `COGNEVA_BIN` 指定；缺省按 target/{debug,release}/cogneva、
# COGNEVA_APP_DIR/cogneva、PATH 顺序找。镜像引用 `COGNEVA_IMAGE` 是交付输入，必填。
#
# 渲染产物是构建产物，不要手改；改渲染输入请动渲染器（内嵌数据或 config/prompts），
# 让读它的人在读的那一刻重新生成。
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
# 渲染输入由渲染器自身内嵌；不再有 deploy/assets 目录。
RENDERED_DIR="$REPO_ROOT/deploy/rendered"

# 入参集合在这里构造，宿主机上量「交付时会是哪一份清单」的那几格读数也走同一份
# 渲染入口。本脚本把渲染器的输出落到文件里。
# 有状态副本数的实测输入：**就绪的** server 站节点数。唯一实现在
# `ready-servers.sh`（引导器的 helm 投递读同一个脚本）；这里的生产路径只读集群，
# `COGNEVA_RENDER_OFFLINE=1` 才转成读夹具 `COGNEVA_READY_SERVERS`，那是没有集群的
# 渲染机与测试的入口，不是生产开关。读不到时脚本给 0，多站 chart 会拒绝 0——
# 一次投递因此停住，而不是把 NATS/Qdrant 悄悄缩成 1 副本。
resolve_renderer() {
  local candidate
  if [ -n "${COGNEVA_BIN:-}" ]; then
    [ -x "$COGNEVA_BIN" ] || {
      echo "render-deploy: COGNEVA_BIN=$COGNEVA_BIN 不可执行" >&2
      return 1
    }
    printf '%s\n' "$COGNEVA_BIN"
    return 0
  fi
  for candidate in \
    "$REPO_ROOT/target/debug/cogneva" \
    "$REPO_ROOT/target/release/cogneva" \
    "${COGNEVA_APP_DIR:-/opt/cogneva}/cogneva"; do
    if [ -x "$candidate" ]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  candidate="$(command -v cogneva 2>/dev/null || true)"
  if [ -n "$candidate" ]; then
    printf '%s\n' "$candidate"
    return 0
  fi
  echo "render-deploy: 找不到渲染器二进制 cogneva（设 COGNEVA_BIN，或先 cargo build --bin cogneva）" >&2
  return 1
}

RENDERER_BIN="$(resolve_renderer)" || exit 2
# 观测栈交付树同样由渲染器现场生成；入口与 profile 渲染分开，调用方给 --out。
if [ "${1:-}" = "--observability-out" ]; then
  [ "$#" -ge 2 ] || { echo "usage: render-deploy.sh --observability-out DIR" >&2; exit 2; }
  "$RENDERER_BIN" render-manifests --observability --out "$2" >/dev/null
  exit 0
fi
# profile 的集合由渲染器给出：写死名单会让新增 profile 安静地不渲染。
mapfile -t PROFILES < <("$RENDERER_BIN" render-manifests --list-profiles)
if [ "${#PROFILES[@]}" -eq 0 ]; then
    echo "FAIL: 渲染器没有列出任何 profile——判不了该渲染哪些，这不等于全过" >&2
    exit 2
fi

# 对象，db-role-bootstrap 同样包成一个键的 JSON（渲染器只认内联 env）。
prepare_aux_assets() {
  "$RENDERER_BIN" render-manifests --prompts-json > "$AUX_DIR/prompts.json"
  "$RENDERER_BIN" render-manifests --declared-config-json > "$AUX_DIR/cogneva.json"
  "$RENDERER_BIN" render-manifests --db-role-bootstrap-sh > "$AUX_DIR/db-role-bootstrap.raw"
  python3 - "$AUX_DIR" <<'PY'
import json, os, sys

out_dir = sys.argv[1]
bootstrap = {"db-role-bootstrap.sh": open(os.path.join(out_dir, "db-role-bootstrap.raw")).read()}
with open(os.path.join(out_dir, "db-role-bootstrap.json"), "w") as fh:
    json.dump(bootstrap, fh, separators=(",", ":"))
PY
}
node_count() {
  if [ -n "${COGNEVA_NODES:-}" ]; then
    printf '%s\n' "$COGNEVA_NODES"
    return 0
  fi
  local kubectl_cmd="${COGNEVA_KUBECTL:-kubectl}"
  if [ "${COGNEVA_RENDER_OFFLINE:-0}" != 1 ] && command -v "${kubectl_cmd%% *}" >/dev/null 2>&1; then
    local n
    if n="$(${kubectl_cmd} get nodes --no-headers 2>/dev/null | wc -l | tr -d ' ')"; then
      [ "${n:-0}" -ge 1 ] 2>/dev/null && { printf '%s\n' "$n"; return 0; }
    fi
  fi
  printf '%s\n' "${COGNEVA_TOTAL_NODES:-0}"
}

renderer_render() {
  local profile="$1" out="$2"
  local renderer_profile="${profile##*-}"
  local bin="$RENDERER_BIN"
  local ready="${COGNEVA_READY_SERVERS:-}"
  if [ -z "$ready" ]; then
    ready="$(bash "$SCRIPT_DIR/ready-servers.sh")"
    [ "$ready" != 0 ] || ready=""
  fi
  local image="${COGNEVA_IMAGE:-}"
  if [ -z "$image" ]; then
    echo "render-deploy: COGNEVA_IMAGE 缺席：交付的镜像引用是读数，渲染器不替它猜一个" >&2
    return 2
  fi
  local evolution_config
  evolution_config="$(mktemp "${AUX_DIR}/evolution-$renderer_profile.XXXXXX.json")"
  CLEANUP_DIRS+=("$evolution_config")
  "$RENDERER_BIN" render-manifests --evolution-config-json "$renderer_profile" > "$evolution_config" || {
    echo "render-deploy: 渲染器给不出 evolution-config（profile=$renderer_profile）" >&2
    return 2
  }
  local registry_sites=""
  if [ "$renderer_profile" = multi ]; then
    registry_sites="$("$RENDERER_BIN" render-manifests --registry-sites-json)" || {
      echo "render-deploy: 渲染器给不出 registry-sites" >&2
      return 2
    }
  fi
  local db_bootstrap=""
  db_bootstrap="$(cat "$AUX_DIR/db-role-bootstrap.json")"
  local nodes
  nodes="$(node_count)"
  (
    unset COGNEVA_TOTAL_NODES COGNEVA_CLUSTER_DISK_CAPACITY_BYTES \
          COGNEVA_PROFILE COGNEVA_READY_SERVERS COGNEVA_IMAGE \
          COGNEVA_CONFIG_JSON COGNEVA_CONFIG_JSON_FILE \
          COGNEVA_PROMPTS_JSON COGNEVA_PROMPTS_JSON_FILE \
          COGNEVA_EVOLUTION_CONFIG_JSON COGNEVA_EVOLUTION_CONFIG_JSON_FILE \
          COGNEVA_DB_ROLE_BOOTSTRAP_JSON COGNEVA_REGISTRY_SITES_JSON
    export COGNEVA_PROFILE="$renderer_profile"
    export COGNEVA_IMAGE="$image"
    [ -z "$ready" ] || export COGNEVA_READY_SERVERS="$ready"
    export COGNEVA_TOTAL_NODES="$nodes"
    export COGNEVA_CONFIG_JSON_FILE="$AUX_DIR/cogneva.json"
    export COGNEVA_PROMPTS_JSON_FILE="$AUX_DIR/prompts.json"
    export COGNEVA_EVOLUTION_CONFIG_JSON_FILE="$evolution_config"
    [ -z "$db_bootstrap" ] || export COGNEVA_DB_ROLE_BOOTSTRAP_JSON="$db_bootstrap"
    [ -z "$registry_sites" ] || export COGNEVA_REGISTRY_SITES_JSON="$registry_sites"
    "$bin" render-manifests > "$out"
  )
}

render_profile() {
  local profile="$1" out_dir="$2"
  mkdir -p "$out_dir"
  find "$out_dir" -name '*.yaml' -delete
  renderer_render "$profile" "$out_dir/.rendered.yaml"
  python3 - "$out_dir/.rendered.yaml" "$out_dir" "$profile" <<'PY'
import os, re, sys

src, out_dir, profile = sys.argv[1], sys.argv[2], sys.argv[3]
text = open(src).read()
header = (
    "# GENERATED by deploy/scripts/render-deploy.sh — DO NOT EDIT.\n"
    "# Source: cogneva render-manifests (inputs: renderer embedded assets + measured readings)\n"
    "# Change the renderer inputs, then re-run render-deploy.sh.\n"
)
docs = re.split(r"(?m)^---\s*$", text)

try:
    import yaml
except ImportError:
    sys.exit("需要 python3-yaml（与 check-deploy-parity.sh 同一依赖）")


class StrictLoader(yaml.SafeLoader):
    """safe_load keeps the last of two equal keys and says nothing.

    A Kubernetes object with a repeated key is refused by every consumer that
    parses it — the API server, the deployer's manifest reader — so the render
    must not produce one. Accepting the duplicate here only moves the refusal
    to the install, where it arrives as "the version is bad" instead of "two
    labels collided in a template".
    """


def _no_duplicate_keys(loader, node, deep=False):
    seen = {}
    for key_node, value_node in node.value:
        key = loader.construct_object(key_node, deep=deep)
        if key in seen:
            raise yaml.constructor.ConstructorError(
                None, None,
                f"duplicate key {key!r}",
                key_node.start_mark,
            )
        seen[key] = loader.construct_object(value_node, deep=deep)
    return seen


StrictLoader.add_constructor(
    yaml.resolver.BaseResolver.DEFAULT_MAPPING_TAG, _no_duplicate_keys
)

order = {
    "Namespace": "00", "ResourceQuota": "01", "LimitRange": "02",
    "StorageClass": "05", "Secret": "08",
    "ConfigMap": "10", "ServiceAccount": "15", "Role": "16",
    "ClusterRole": "16", "RoleBinding": "17", "ClusterRoleBinding": "17",
    "PersistentVolumeClaim": "20", "Service": "30",
    "DaemonSet": "40", "Deployment": "41", "StatefulSet": "42",
    "NetworkPolicy": "50", "Ingress": "60", "Middleware": "70",
}
written = []
for doc in docs:
    doc = doc.strip("\n")
    if not doc.strip():
        continue
    try:
        parsed = yaml.load(doc, Loader=StrictLoader)
    except yaml.YAMLError as exc:
        sys.exit(
            f"{profile}: 渲染产物里有解析不了的文档，拒绝写出（装机会同样被拒）：\n{exc}"
        )
    if not parsed or not parsed.get("kind"):
        continue
    kind = parsed["kind"]
    name = parsed["metadata"]["name"]
    # 名字是 API server 的判据，不是渲染的：容器名要走 DNS-1123（不许下划线、
    # 不许大写），端口名还多一条 15 字符的上限。两边都不在 yaml 层面报错，整份
    # 对象在 apply 时被拒——落地通道为这一条停了 12 小时，而 CI 是绿的。
    label = re.compile(r"^[a-z0-9]([-a-z0-9]*[a-z0-9])?$")
    for section in ("containers", "initContainers"):
        for c in parsed.get("spec", {}).get("template", {}).get("spec", {}).get(section, []) or []:
            cname = c.get("name", "")
            if not label.match(cname):
                sys.exit(
                    f"{profile}: {kind}/{name} 的容器名 {cname!r} 不是 DNS-1123 标签"
                    f"（小写字母数字与 `-`，首尾不能是 `-`）——apply 会拒整份对象"
                )
            for p in c.get("ports", []) or []:
                pname = p.get("name")
                if pname is None:
                    continue
                if not label.match(pname):
                    sys.exit(
                        f"{profile}: {kind}/{name} 容器 {cname} 的端口名 {pname!r} 不是 DNS-1123 标签"
                    )
                if len(pname) > 15:
                    sys.exit(
                        f"{profile}: {kind}/{name} 容器 {cname} 的端口名 {pname!r} 有 {len(pname)} 个字符，"
                        f"超过 15 的上限——apply 会拒整份对象"
                    )
    prefix = order.get(kind, "90")
    fname = f"{prefix}-{kind.lower()}-{name}.yaml"
    with open(os.path.join(out_dir, fname), "w") as f:
        f.write(header + doc + "\n")
    written.append(fname)

os.remove(src)
print(f"{profile}: {len(written)} resources rendered")
PY
}

mode="write"
out_dir=""
AUX_DIR="$(mktemp -d)"
CLEANUP_DIRS=("$AUX_DIR")
cleanup() { local d; for d in "${CLEANUP_DIRS[@]}"; do rm -rf "$d"; done; }
trap cleanup EXIT
while [ "$#" -gt 0 ]; do
  case "$1" in
    --out)
      [ "$#" -ge 2 ] || { echo "usage: render-deploy.sh --out DIR" >&2; exit 2; }
      mode="out"
      out_dir="$2"
      shift
      ;;
    *) echo "usage: render-deploy.sh [--out DIR]" >&2; exit 2 ;;
  esac
  shift
done

if [ "$mode" = out ]; then
  mkdir -p "$out_dir"
  out_dir="$(cd "$out_dir" && pwd)"
  prepare_aux_assets
  for p in "${PROFILES[@]}"; do
    render_profile "$p" "$out_dir/$p"
  done
  echo "渲染完成：$out_dir"
  exit 0
fi

# 写回：把渲染产物落到仓库的 deploy/rendered/<profile>/。
prepare_aux_assets
for p in "${PROFILES[@]}"; do
  render_profile "$p" "$RENDERED_DIR/$p"
done
echo "渲染完成：$RENDERED_DIR"
# 静态清单副本不再是交付面：唯一交付物是渲染产物本身（deploy/rendered 或 --out）。
