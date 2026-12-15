#!/usr/bin/env bash
# reads: deploy/helm/cogneva/profiles/*.yaml subject
# reads: deploy/assets/{evolution-config,registry-sites.json} fixed data assets
# writes: deploy/rendered/*/* generated
# writes: deploy/helm/cogneva/values.resource-governance.*.yaml generated
# writes: deploy/k3s/resource-quota.yaml generated
# 预渲染部署 profile：渲染器（`cogneva render-manifests`）是唯一渲染实现，本脚本
# 把它的输出落成 standalone YAML（deploy/rendered/<profile>/），供元启动
# "读目录 -> kubectl apply" 消费。两遍渲染：raw 一遍（治理层关闭）喂给治理投影，
# 投影产出 LimitRange/配额读数后，再带完整 env 渲染最终清单。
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
# 渲染产物是构建产物，不要手改；改渲染输入请动渲染器或 deploy/assets，
# 让读它的人在读的那一刻重新生成。
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
CHART_DIR="$REPO_ROOT/deploy/helm/cogneva"
PROFILES_DIR="$CHART_DIR/profiles"
ASSETS_DIR="$REPO_ROOT/deploy/assets"
RENDERED_DIR="$REPO_ROOT/deploy/rendered"

# profile 的集合是**读出来的**：deploy/helm/cogneva/profiles/ 下的每个 `<名字>.yaml` 就是
# 一个 profile。写死一份名单，新增的那一个会安静地不渲染，
# `deploy/rendered/<新名字>/` 也不会出现——下游按目录读 profile 的那几条门（采集器覆盖、
# 读权限载体）于是也看不见它，几处一起空白，而空白读作「本来就没有这个 profile」。
PROFILES=()
for profile_file in "$PROFILES_DIR"/*.yaml; do
    [ -e "$profile_file" ] || continue
    PROFILES+=("$(basename "$profile_file" .yaml)")
done
if [ "${#PROFILES[@]}" -eq 0 ]; then
    echo "FAIL: ${PROFILES_DIR} 下一个 profile 都没有——判不了该渲染哪些，这不等于全过" >&2
    exit 2
fi

# 额度是投影出来的产物，不是 values 里手写的一段：见 project-resource-governance.py
# 的头部。它单独成文件，是因为 values.yaml 里全是人写的注释，而投影要整份重写；
# 又按 profile 各一份，因为同一份清单在不同拓扑下声明的卷与副本并不相同（生产
# profile 不建本地 Retain StorageClass，卷就少一条），投影也就不是同一个数。
generated_values() { echo "$CHART_DIR/values.resource-governance.$1.yaml"; }
# deploy/k3s 的配额清单是 parity 基线兼 GitOps 消费物，与 k3s-single 的投影同源。
QUOTA_BASELINE="$REPO_ROOT/deploy/k3s/resource-quota.yaml"

# 入参集合不在这里拼：`render-chart.sh` 是它唯一的构造点，宿主机上量「交付时会是
# 哪一份清单」的那几格读数也走同一个脚本。本脚本只是把它的输出落到文件里。
# `raw` 是"先渲染一遍好让投影有输入"的那一遍，见 render-chart.sh 里那个开关。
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

# 模板资产（尚未搬到 deploy/assets/files）：prompts 组装成渲染器要的「文件名→正文」
# 对象，db-role-bootstrap 同样包成一个键的 JSON（渲染器只认内联 env）。
prepare_aux_assets() {
  python3 - "$CHART_DIR/files" "$AUX_DIR" <<'PY'
import json, os, sys

files_dir, out_dir = sys.argv[1], sys.argv[2]
prompts = {
    "default.yaml": open(os.path.join(files_dir, "prompts-default.yaml")).read(),
    "system_prompts.yaml": open(os.path.join(files_dir, "prompts-system.yaml")).read(),
}
with open(os.path.join(out_dir, "prompts.json"), "w") as fh:
    json.dump(prompts, fh)
bootstrap = {
    "db-role-bootstrap.sh": open(os.path.join(files_dir, "db-role-bootstrap.sh")).read()
}
with open(os.path.join(out_dir, "db-role-bootstrap.json"), "w") as fh:
    json.dump(bootstrap, fh, separators=(",", ":"))
PY
}

workload_resources_file() { echo "$AUX_DIR/workload-resources-$1.json"; }
render_env_file() { echo "$AUX_DIR/render-env-$1.env"; }

ensure_workload_resources_json() {
  local profile="$1" out
  out="$(workload_resources_file "$profile")"
  [ -s "$out" ] && return 0
  python3 "$SCRIPT_DIR/project-resource-governance.py" \
    --workload-resources-json \
    --workload-resources-from "$(generated_values "$profile")" \
    > "$out"
}

renderer_render() {
  local profile="$1" out="$2" mode="${3:-governed}"
  local raw=0
  [ "$mode" = raw ] && raw=1
  local renderer_profile="${profile##*-}"
  local bin
  bin="$(resolve_renderer)" || return 1
  # 现场读集群；读不到（0）时不注入，让调用方的测试/离线夹具（COGNEVA_READY_SERVERS）
  # 或渲染器的"没有读数"（多站拒绝）去决定。读到就注入实测值。
  local ready="${COGNEVA_READY_SERVERS:-}"
  if [ -z "$ready" ]; then
    ready="$(bash "$SCRIPT_DIR/ready-servers.sh")"
    [ "$ready" != 0 ] || ready=""
  fi
  local image="${COGNEVA_IMAGE:-}"
  if [ -z "$image" ]; then
    # 过渡期（chart 尚未删除）：调用方没给唯一镜像输入时，沿用现行交付来源——
    # values 的 repository 与 profile 的 tag（现在还是 :local）。chart 退役后
    # 这两个文件不再存在，届时 COGNEVA_IMAGE 必须由交付方给出。
    image="$(python3 - "$CHART_DIR/values.yaml" "$PROFILES_DIR/$profile.yaml" <<'PY'
import sys, yaml
base = yaml.safe_load(open(sys.argv[1])) or {}
profile = yaml.safe_load(open(sys.argv[2])) or {}
img = base.get("image") or {}
pimg = profile.get("image") or {}
repository = pimg.get("repository", img.get("repository", ""))
tag = pimg.get("tag", img.get("tag", ""))
print(f"{repository}:{tag}" if repository and tag else "")
PY
)"
  fi
  if [ -z "$image" ]; then
    echo "render-deploy: COGNEVA_IMAGE 缺席，profile 里也没有可沿用的镜像引用：交付的镜像引用是读数，渲染器不替它猜一个" >&2
    return 2
  fi
  local evolution_config="$ASSETS_DIR/evolution-config-$renderer_profile.json"
  [ -f "$evolution_config" ] || {
    echo "render-deploy: 缺少 evolution-config 资产：$evolution_config" >&2
    return 2
  }
  local registry_sites=""
  if [ "$renderer_profile" = multi ]; then
    [ -f "$ASSETS_DIR/registry-sites.json" ] || {
      echo "render-deploy: 缺少 registry-sites 资产：$ASSETS_DIR/registry-sites.json" >&2
      return 2
    }
    registry_sites="$(cat "$ASSETS_DIR/registry-sites.json")"
  fi
  local db_bootstrap=""
  if [ "$renderer_profile" != multi ]; then
    db_bootstrap="$(cat "$AUX_DIR/db-role-bootstrap.json")"
  fi
  ensure_workload_resources_json "$profile"
  local workload_json
  workload_json="$(cat "$(workload_resources_file "$profile")")"

  (
    unset COGNEVA_DEFAULT_CPU COGNEVA_DEFAULT_MEMORY \
          COGNEVA_DEFAULT_REQUEST_CPU COGNEVA_DEFAULT_REQUEST_MEMORY \
          COGNEVA_MIN_CPU COGNEVA_MIN_MEMORY \
          COGNEVA_PVC_DEFAULT_STORAGE COGNEVA_PVC_MAX_STORAGE COGNEVA_PVC_MIN_STORAGE \
          COGNEVA_LARGEST_LIMIT_SOURCE COGNEVA_LARGEST_LIMIT_CPU_MILLI \
          COGNEVA_LARGEST_LIMIT_MEMORY_BYTES \
          COGNEVA_TOTAL_NODES COGNEVA_CLUSTER_DISK_CAPACITY_BYTES \
          COGNEVA_RENDER_RAW COGNEVA_PROFILE COGNEVA_READY_SERVERS COGNEVA_IMAGE \
          COGNEVA_CONFIG_JSON COGNEVA_CONFIG_JSON_FILE \
          COGNEVA_PROMPTS_JSON COGNEVA_PROMPTS_JSON_FILE \
          COGNEVA_EVOLUTION_CONFIG_JSON COGNEVA_EVOLUTION_CONFIG_JSON_FILE \
          COGNEVA_DB_ROLE_BOOTSTRAP_JSON COGNEVA_REGISTRY_SITES_JSON
    if [ "$raw" = 0 ]; then
      set -a
      # shellcheck disable=SC1090
      . "$(render_env_file "$profile")"
      set +a
    fi
    export COGNEVA_PROFILE="$renderer_profile"
    export COGNEVA_IMAGE="$image"
    [ -z "$ready" ] || export COGNEVA_READY_SERVERS="$ready"
    export COGNEVA_WORKLOAD_RESOURCES_JSON="$workload_json"
    export COGNEVA_CONFIG_JSON_FILE="$CHART_DIR/files/cogneva.json"
    export COGNEVA_PROMPTS_JSON_FILE="$AUX_DIR/prompts.json"
    export COGNEVA_EVOLUTION_CONFIG_JSON_FILE="$evolution_config"
    [ -z "$db_bootstrap" ] || export COGNEVA_DB_ROLE_BOOTSTRAP_JSON="$db_bootstrap"
    [ -z "$registry_sites" ] || export COGNEVA_REGISTRY_SITES_JSON="$registry_sites"
    if [ "$raw" = 1 ]; then
      export COGNEVA_RENDER_RAW=1
    else
      unset COGNEVA_RENDER_RAW
    fi
    "$bin" render-manifests > "$out"
  )
}

# 从一次渲染里投影出额度并写回。读的只有工作负载自己的声明、chart values 里的
# LimitRange 策略，以及拓扑（节点数）：写回的那一路从 live cluster 读，`--out`
# 那一路按生成文件首部记下的拓扑重算（不需要集群）。
project_governance() {
  local profile="$1" raw="$2" values_out="$3" quota_out="$4"
  shift 4
  local quota_args=()
  [ -n "$quota_out" ] && quota_args=(--write-quota "$quota_out")
  python3 "$SCRIPT_DIR/project-resource-governance.py" \
    --rendered "$raw" \
    --values "$CHART_DIR/values.yaml" \
    --profile "$PROFILES_DIR/$profile.yaml" \
    --write-values "$values_out" \
    ${quota_args[@]+"${quota_args[@]}"} \
    "$@"
  # 渲染器读的准入层输入（默认值/上下限/最大活声明/拓扑）从同一次投影读出，
  # 两次解析的输入逐项相同：节点、容量、最大声明都按同一组参数解析。
  python3 "$SCRIPT_DIR/project-resource-governance.py" \
    --rendered "$raw" \
    --values "$CHART_DIR/values.yaml" \
    --profile "$PROFILES_DIR/$profile.yaml" \
    --write-values "$values_out" \
    "$@" \
    --render-env > "$(render_env_file "$profile")"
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
    "# Source: cogneva render-manifests (inputs: deploy/assets + measured readings)\n"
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
  # 渲染产物自身必须自洽：治理额度/上下限与卷声明、容器声明之间的矛盾在
  # 安装面才炸，且炸出来的是"声明越界"而不是"版本不好"，但足以让落地通道
  # 停下。这里就挡住，并把头寸打出来（数值该是多少是 values 的事，本步只
  # 管彼此不矛盾）。
  bash "$SCRIPT_DIR/check-governance-consistency.sh" "$out_dir"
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
  # 产物一个字节都不落进仓：治理投影写进 chart 的临时副本，渲染也从那份副本读。
  mkdir -p "$out_dir"
  out_dir="$(cd "$out_dir" && pwd)"
  stage="$(mktemp -d)"
  CLEANUP_DIRS+=("$stage")
  mkdir -p "$stage/chart"
  cp -a "$CHART_DIR/." "$stage/chart/"
  CHART_DIR="$stage/chart"
  PROFILES_DIR="$CHART_DIR/profiles"
  prepare_aux_assets
  for p in "${PROFILES[@]}"; do
    # raw 一遍：治理层关闭，给投影当输入（工作负载声明一分不少）。
    renderer_render "$p" "$stage/raw-$p.yaml" raw
    # 节点数优先读活集群：这一路是部署器在集群里渲染自己那套清单时走的，
    # 拓扑就是它脚下的集群。读不到（离线 CI、没有 kubectl）才落到副本里那份
    # 已提交的投影首部——那份是离线复算的标定，不是这台集群的拓扑。用错来源
    # 的后果是额度：4 节点集群按 1 节点铺 DaemonSet 的额度去切，滚动时新 Pod
    # 会被准入拒掉，理由写成别的维度的越界。
    # 容量来源：显式环境（实测量到的值）优先；没给时才按生成文件首部那份
    # 上一次的读数重算。拓扑与容量是两次读，节点列表读到了、allocatable 被
    # API 抖动打断时，首部那份是这台集群量到过的数，不是猜一个规格。
    capacity_args=()
    if [ -z "${COGNEVA_CAPACITY_CPU_MILLI:-}" ] && [ -z "${COGNEVA_CAPACITY_MEMORY_BYTES:-}" ]; then
      capacity_args=(--capacity-from "$(generated_values "$p")")
    fi
    # 活声明上限（LimitRange max 的派生输入）：连得上集群时那条路自己现读；
    # 这一路（--out，离线复算）按产物首部记下的读数重算，与节点数同一处置。
    largest_args=()
    if [ -z "${COGNEVA_LARGEST_LIMIT_CPU_MILLI:-}" ] && [ -z "${COGNEVA_LARGEST_LIMIT_MEMORY_BYTES:-}" ]; then
      largest_args=(--largest-limit-from "$(generated_values "$p")")
    fi
    nodes_args=(--nodes-from "$(generated_values "$p")" ${capacity_args[@]+"${capacity_args[@]}"} ${largest_args[@]+"${largest_args[@]}"})
    if live_nodes="$(kubectl get nodes --no-headers 2>/dev/null | wc -l | tr -d ' ')"; then
      if [ -n "$live_nodes" ] && [ "$live_nodes" -ge 1 ] 2>/dev/null; then
        nodes_args=(--nodes "$live_nodes" ${capacity_args[@]+"${capacity_args[@]}"} ${largest_args[@]+"${largest_args[@]}"})
      fi
    fi
    project_governance "$p" "$stage/raw-$p.yaml" "$(generated_values "$p")" "" \
      "${nodes_args[@]}"
  done
  for p in "${PROFILES[@]}"; do
    render_profile "$p" "$out_dir/$p"
  done
  echo "渲染完成：$out_dir"
  exit 0
fi

# 写回：一次渲染当投影的输入，再渲染正式产物。这一路从当前连着的集群读节点数，
# 写回的是投影产物（`values.resource-governance.*.yaml` 与 k3s 的配额基线）；
# 读者要的是渲染产物本身，那条入口是上面的 `--out`。
tmp="$(mktemp -d)"
CLEANUP_DIRS+=("$tmp")
prepare_aux_assets
# 投影要一次渲染当输入，而渲染又要读投影产物。先渲染一遍（额度那时是上一版
# 或空，而额度不影响任何工作负载的声明），算出这一版，再渲染正式产物。
for p in "${PROFILES[@]}"; do
  renderer_render "$p" "$tmp/raw-$p.yaml" raw
  if [ "$p" = k3s-single ]; then
    project_governance "$p" "$tmp/raw-$p.yaml" "$(generated_values "$p")" "$QUOTA_BASELINE"
  else
    project_governance "$p" "$tmp/raw-$p.yaml" "$(generated_values "$p")" ""
  fi
done
for p in "${PROFILES[@]}"; do
  render_profile "$p" "$RENDERED_DIR/$p"
done
echo "渲染完成：$RENDERED_DIR"
# 静态清单里有两块是渲染出来的（配置正文、Pod 模板的配置指纹），渲染完就写回去：
# 这两块此前要人记得重抄一遍，而三道门只发现漂移、不消除漂移。同一个命令做完。
echo
bash "$SCRIPT_DIR/sync-static-manifests.sh"
