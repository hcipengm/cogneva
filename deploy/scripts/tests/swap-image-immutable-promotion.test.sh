#!/usr/bin/env bash
# lane: static
# deps: fake-kubectl
# 判据：换版必须先播种不可变版本 tag，用它渲染/apply/滚动并验证线上实际
# digest，全部一致后才晋级 registry 与节点本地 :local；已有 PVC 不得整份 apply。
#
# 为什么：旧脚本先把 :local 前移到新版本再 apply，任一环节失败都会让 :local
# 指向一个尚未验证的镜像；绑定后的 PVC spec 不可变，整份 apply 会直接被准入
# 拒绝，把换版卡在滚动之前。中断后重跑也必须能被放行，否则只能手工改 registry。
set -euo pipefail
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
script="${repo}/deploy/observability/ops/swap-image.sh"
[ -f "$script" ] || { echo "找不到换版脚本 ${script}" >&2; exit 1; }

pass=0
fail=0
ok()  { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$1" >&2; fail=$((fail + 1)); }

line_of() { grep -nF -- "$1" "$script" | head -n1 | cut -d: -f1; }
require_line() { # $1=pattern $2=desc
  local line
  line="$(line_of "$1")"
  if [ -n "$line" ]; then
    ok "$2（第 ${line} 行）"
  else
    bad "$2：脚本里找不到 $1"
  fi
}
before() { # $1=desc $2=line_a $3=line_b
  if [ -n "$2" ] && [ -n "$3" ] && [ "$2" -lt "$3" ]; then
    ok "$1（${2} < ${3}）"
  else
    bad "$1（${2:-缺} vs ${3:-缺}）"
  fi
}

push_new="$(line_of 'buildah push --tls-verify=false "${IMAGE}:${NEW_TAG}" "localhost:30500/cogneva:${NEW_TAG}"')"
render_block="$(line_of 'echo "==> 现场渲染本次交付清单"')"
verify_line="$(line_of 'echo "==> 换镜像面的容器均运行 localhost:30500/cogneva:${NEW_TAG}')"
promote_line="$(line_of 'echo "==> 晋级 :local（registry + 节点暖缓存）"')"
want_line="$(line_of 'want_id="$(registry_config_digest "$NEW_TAG" || true)"')"
promoted_check="$(line_of 'promoted_id="$(registry_config_digest local || true)"')"
site_discovery="$(line_of 'registry_endpoints="$(registry_site_endpoints "$NS")"')"
seed_call="$(line_of 'registry_seed_endpoints "${IMAGE}:${NEW_TAG}" "$NEW_TAG" "$target_id" "$REGISTRY_WAIT_SECS" "$registry_endpoints"')"
promote_call="$(line_of 'registry_promote_endpoints "${IMAGE}:${NEW_TAG}" "$want_id" "$REGISTRY_WAIT_SECS" "$registry_endpoints"')"

require_line 'COGNEVA_IMAGE="localhost:30500/cogneva:${NEW_TAG}"' "渲染输入使用不可变版本 tag"
require_line '. "$REPO_ROOT/deploy/scripts/lib/registry-image-supply.sh"' "换版脚本复用站点 registry 分发原语"
require_line 'registry_endpoints="$(registry_site_endpoints "$NS")"' "站点端点从发布的端点表发现"
if ! grep -qF 'COGNEVA_IMAGE="localhost:30500/cogneva:local"' "$script"; then
  ok "不再用浮动 :local 渲染交付清单"
else
  bad "渲染仍 pin 浮动 :local，滚动与回退无法独立"
fi
before "先发现全部站点 registry 再播种" "$site_discovery" "$seed_call"
before "全部站点 registry 校验通过后才现场渲染" "$seed_call" "$render_block"
before "不可变 tag 先于现场渲染播种" "$push_new" "$render_block"
first_deploy_apply="$(awk -v start="${render_block:-0}" 'NR>start && /kubectl apply/ {print NR; exit}' "$script")"
before "现场渲染前尚未 apply 任何清单" "$push_new" "$first_deploy_apply"
before "线上 digest 验证先于 :local 晋级" "$verify_line" "$promote_line"
before "线上 digest 验证先于全部 registry 的 :local 晋级" "$verify_line" "$promote_call"
before ":local 晋级先于晋级后 digest 核对" "$promote_line" "$promoted_check"
before "目标 digest 在晋级前求出" "$want_line" "$promoted_check"
if ! grep -qF 'buildah push --tls-verify=false "${IMAGE}:local" "localhost:30500/cogneva:local"' "$script"; then
  ok "不直接推进宿主 :local 镜像，晋级源是不可变版本 tag"
else
  bad "仍用宿主 :local 作为 registry 晋级源"
fi
first_local_tag="$(grep -nF 'ctr -n k8s.io images tag --force "${IMAGE}:${NEW_TAG}" "${IMAGE}:local"' "$script" | head -n1 | cut -d: -f1)"
before "节点 :local 只在滚动验证之后才更新" "$verify_line" "$first_local_tag"
before "全部 registry :local 晋级先于节点暖缓存更新" "$promote_call" "$first_local_tag"
# 端点与 NodePort 只能由 cogneva-registry-sites 动态发现；脚本里除集群内固定
# mirror 端口 30500 外不得出现数字端口字面量或 IP 端点。真实站点身份由 cluster
# lane 的 no-measured-environment-identities 在现网实测覆盖，不在静态格抄字面量。
hardcoded_ports="$(grep -oE ':[0-9]{4,5}\b' "$script" | tr -d ':' | grep -vx '30500' || true)"
if [ -n "$hardcoded_ports" ]; then
  bad "换版脚本硬编码了端口或 NodePort：$(printf '%s' "$hardcoded_ports" | tr '\n' ' ')"
elif grep -qE '[0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*' "$script"; then
  bad "换版脚本硬编码了 IP 端点"
else
  ok "换版脚本不硬编码站点端点与 NodePort，端点全部来自集群发布表"
fi

# PVC：存在性判断 + 只建不存在的那一份，不整份 apply 已绑定卷。
if grep -qF 'kubectl apply -f "$manifest_dir/20-persistentvolumeclaim-cogneva-registry-pvc.yaml"' "$script"; then
  bad "仍整份 apply 已存在的 registry PVC"
else
  ok "registry PVC 不再无条件整份 apply"
fi
pvc_helper="$(grep -nF 'apply_claim_if_absent()' "$script" | head -n1 | cut -d: -f1)"
pvc_get="$(grep -nF 'kubectl -n "$NS" get pvc "$name"' "$script" | head -n1 | cut -d: -f1)"
pvc_apply="$(grep -nF 'kubectl apply -f "$file"' "$script" | head -n1 | cut -d: -f1)"
pvc_call="$(grep -nF 'apply_claim_if_absent "$manifest_dir/20-persistentvolumeclaim-cogneva-registry-pvc.yaml"' "$script" | head -n1 | cut -d: -f1)"
if [ -n "$pvc_helper" ] && [ -n "$pvc_get" ] && [ -n "$pvc_apply" ] && [ -n "$pvc_call" ]; then
  before "PVC 先判存在再创建" "$pvc_get" "$pvc_apply"
  ok "registry PVC 走 create-if-absent 助手"
else
  bad "PVC create-if-absent 助手或调用缺失"
fi

if grep -qF '收敛后再晋级 :local' "$script" && ! grep -qF '此刻任何 apply/rollout 都会把线上打回旧版' "$script"; then
  ok "旧的 :local 偏差只报告不阻断，上一趟中断后可重跑"
else
  bad "旧的 :local 偏差仍会阻断重跑"
fi

# 功能格：运行镜像已是本次目标 tag、registry :local 仍是旧版 → check-only 必须放行。
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
stub="${work}/bin"
mkdir -p "$stub"
RUN_MANIFEST="sha256:$(printf 'a%.0s' {1..64})"
RUN_CONFIG="$(printf 'b%.0s' {1..64})"
STALE_CONFIG="$(printf 'c%.0s' {1..64})"
TARGET_TAG="9.9.9"
cat > "${work}/pods.json" <<JSON
{"items":[{"metadata":{"name":"cogneva-0"},
"spec":{"containers":[{"name":"cogneva"}]},
"status":{"containerStatuses":[{"name":"cogneva","ready":true,
"imageID":"localhost:30500/cogneva@${RUN_MANIFEST}"}]}}]}
JSON
cat > "${work}/running-inspecti.json" <<JSON
{"info":{},"status":{"id":"sha256:${RUN_CONFIG}",
"repoTags":["localhost:30500/cogneva:${TARGET_TAG}","localhost:30500/cogneva:local"]}}
JSON
cat > "${work}/node-local.json" <<JSON
{"info":{},"status":{"id":"sha256:${STALE_CONFIG}",
"repoTags":["localhost/cogneva:${TARGET_TAG}","localhost/cogneva:local"]}}
JSON
registry_manifest() {
  cat > "${work}/registry-$1.json" <<JSON
{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json",
"config":{"digest":"sha256:$2","mediaType":"application/vnd.oci.image.config.v1+json"},
"layers":[]}
JSON
}
registry_manifest "$RUN_MANIFEST" "$RUN_CONFIG"
registry_manifest local "$STALE_CONFIG"
cat > "${stub}/kubectl" <<JSON
#!/usr/bin/env bash
case " \$* " in
  *" get pods "*) cat "${work}/pods.json" ;;
  *) echo "stub kubectl 未实现: \$*" >&2; exit 1 ;;
esac
JSON
cat > "${stub}/k3s" <<JSON
#!/usr/bin/env bash
case " \$* " in
  *" crictl inspecti "*)
    ref="\${@: -1}"
    case "\$ref" in
      *":local") cat "${work}/node-local.json" ;;
      *) cat "${work}/running-inspecti.json" ;;
    esac ;;
  *) echo "stub k3s 未实现: \$*" >&2; exit 1 ;;
esac
JSON
cat > "${stub}/curl" <<JSON
#!/usr/bin/env bash
url="\${@: -1}"
case "\$url" in
  */v2/cogneva/manifests/*) cat "${work}/registry-\${url##*/}.json" ;;
  *) echo "stub curl 未实现: \$*" >&2; exit 22 ;;
esac
JSON
chmod +x "${stub}/kubectl" "${stub}/k3s" "${stub}/curl"
rc=0
PATH="${stub}:${PATH}" COGNEVA_SUDO="" \
  bash "$script" "$TARGET_TAG" --check-only >"${work}/out" 2>"${work}/err" || rc=$?
if [ "$rc" -eq 0 ] && grep -qF '收敛后再晋级 :local' "${work}/err"; then
  ok "运行镜像已到目标 tag、:local 未晋级时 check-only 放行并说明将收敛"
else
  bad "中断重跑场景没有放行（rc=${rc}）：$(tr '\n' ' ' < "${work}/err")"
fi

if [ "$fail" -ne 0 ]; then
  echo "${fail} 条判据未通过" >&2
  exit 1
fi
echo "换版不可变 tag 与 PVC 判据：全部通过"
