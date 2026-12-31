#!/usr/bin/env bash
# lane: static
# deps: fake-kubectl
# 换版启动前的只读现状读数：判据面是 **registry 里的 :local**，不是节点本地 tag。
#
# 为什么仍要读 registry：节点本地 localhost/cogneva:local 只是暖缓存/离线回退，
# 不在运行路径上；拿它当读数会把一个不参与运行的面报成偏差。
# 为什么不再阻断：换版用不可变版本 tag 渲染与滚动，:local 只在线上 digest
# 验证通过后才晋级。旧的 :local 可能是上一趟失败留下的，阻断它会让集群无法重跑。
#
# 三格互为对照（都按 --check-only 跑，不构建、不 apply）：
#   A registry 与运行镜像一致、节点不同 → 报一致并提示节点偏差
#   B registry 与运行镜像不同 → 报偏差（带两侧 digest），但不退出非 0
#   C registry 旧、节点恰好是运行镜像 → 仍报 registry 偏差（证明读的是 registry）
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
repo_root="$(cd "${here}/../../.." && pwd)"
script="${repo_root}/deploy/observability/ops/swap-image.sh"
[ -f "$script" ] || { echo "找不到换版脚本 ${script}"; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
stub="${work}/bin"
mkdir -p "$stub"

RUN_MANIFEST="sha256:$(printf 'a%.0s' {1..64})"
RUN_CONFIG="$(printf 'b%.0s' {1..64})"
STALE_CONFIG="$(printf 'c%.0s' {1..64})"
RUN_VERSION_TAG="main-0123456789ab"

cat > "${work}/pods.json" <<JSON
{"items":[{"metadata":{"name":"cogneva-6b56846d59-ppcm7"},
"spec":{"containers":[{"name":"cogneva"}]},
"status":{"containerStatuses":[{"name":"cogneva","ready":true,
"imageID":"localhost:30500/cogneva@${RUN_MANIFEST}"}]}}]}
JSON

cat > "${work}/running-inspecti.json" <<JSON
{"info":{},"status":{"id":"sha256:${RUN_CONFIG}",
"repoTags":["localhost:30500/cogneva:${RUN_VERSION_TAG}","localhost:30500/cogneva:local"]}}
JSON
node_local() {
  cat > "${work}/node-local.json" <<JSON
{"info":{},"status":{"id":"sha256:$1",
"repoTags":["localhost/cogneva:0.5.7","localhost/cogneva:local"]}}
JSON
}
node_local "$STALE_CONFIG"

registry_manifest() {
  cat > "${work}/registry-$1.json" <<JSON
{"schemaVersion":2,"mediaType":"application/vnd.oci.image.manifest.v1+json",
"config":{"digest":"sha256:$2","mediaType":"application/vnd.oci.image.config.v1+json"},
"layers":[]}
JSON
}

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
      *) echo "no such image: \$ref" >&2; exit 1 ;;
    esac ;;
  *) echo "stub k3s 未实现: \$*" >&2; exit 1 ;;
esac
JSON

cat > "${stub}/sudo" <<JSON
#!/usr/bin/env bash
printf '%s\n' "\$*" >> "${work}/sudo.log"
[ "\${1:-}" = "-n" ] && shift
exec "\$@"
JSON

cat > "${stub}/curl" <<JSON
#!/usr/bin/env bash
url="\${@: -1}"
case "\$url" in
  */v2/cogneva/tags/list) cat "${work}/tags.json" ;;
  */v2/cogneva/manifests/*) cat "${work}/registry-\${url##*/}.json" ;;
  *) echo "stub curl 未实现: \$*" >&2; exit 22 ;;
esac
JSON
cat > "${stub}/buildah" <<JSON
#!/usr/bin/env bash
case " \$* " in
  *" images -q "*) echo "stub-image-id" ;;
  *) echo "stub buildah 未实现: \$*" >&2; exit 1 ;;
esac
JSON
cat > "${stub}/cargo" <<'EOF'
#!/usr/bin/env bash
echo "stop before compiling in preflight test" >&2
exit 99
EOF
chmod +x "${stub}/kubectl" "${stub}/k3s" "${stub}/sudo" "${stub}/curl" "${stub}/buildah" "${stub}/cargo"

registry_manifest "$RUN_MANIFEST" "$RUN_CONFIG"
registry_manifest local "$RUN_CONFIG"
registry_manifest "$RUN_VERSION_TAG" "$RUN_CONFIG"
cat > "${work}/tags.json" <<JSON
{"name":"cogneva","tags":["local","${RUN_VERSION_TAG}"]}
JSON

run_check() {
  local rc=0
  PATH="${stub}:${PATH}" COGNEVA_SUDO="" bash "$script" --check-only >"$1" 2>"$2" || rc=$?
  printf '%s' "$rc"
}
fails=0
check() {
  if [ "$2" -ne 0 ]; then
    echo "FAIL: $1"
    fails=$((fails + 1))
  else
    echo "ok: $1"
  fi
}
contains() { grep -qF -- "$2" "$1"; }

echo "--- 场景 A：registry 与运行镜像一致，节点本地 tag 不同"
registry_manifest local "$RUN_CONFIG"
rc="$(run_check "${work}/a.out" "${work}/a.err")"
check "退出码 0（实际 ${rc}）" "$([ "$rc" -eq 0 ] && echo 0 || echo 1)"
check "报出与运行镜像一致的 registry 读数（含 ${RUN_CONFIG:0:12}）" \
  "$(contains "${work}/a.out" "registry :local 与运行镜像一致（${RUN_CONFIG:0:12}）" && echo 0 || echo 1)"
check "提示节点本地 tag 偏差" \
  "$(contains "${work}/a.err" "节点本地" && echo 0 || echo 1)"

echo "--- 场景 B：registry 与运行镜像不同（只报告，不阻断换版）"
registry_manifest local "$STALE_CONFIG"
rc="$(run_check "${work}/b.out" "${work}/b.err")"
check "退出码 0（实际 ${rc}）" "$([ "$rc" -eq 0 ] && echo 0 || echo 1)"
check "提示 registry :local 与运行镜像不同" \
  "$(contains "${work}/b.err" "registry :local（${STALE_CONFIG:0:12}）与运行镜像（${RUN_CONFIG:0:12}）不同" && echo 0 || echo 1)"
check "提示将以不可变 tag 滚动并在收敛后晋级 :local" \
  "$(contains "${work}/b.err" "收敛后再晋级 :local" && echo 0 || echo 1)"

echo "--- 场景 C：registry 旧、节点本地 tag 恰好是运行镜像（仍读 registry）"
registry_manifest local "$STALE_CONFIG"
node_local "$RUN_CONFIG"
rc="$(run_check "${work}/c.out" "${work}/c.err")"
check "退出码 0（实际 ${rc}）" "$([ "$rc" -eq 0 ] && echo 0 || echo 1)"
check "仍报 registry :local 偏差（${STALE_CONFIG:0:12}）" \
  "$(contains "${work}/c.err" "registry :local（${STALE_CONFIG:0:12}）" && echo 0 || echo 1)"
check "不把节点本地 tag 当作一致读数" \
  "$(contains "${work}/c.out" "registry :local 与运行镜像一致" && echo 1 || echo 0)"

echo "--- 场景 D：普通用户调用 k3s 前经过 COGNEVA_SUDO 前缀"
registry_manifest local "$RUN_CONFIG"
node_local "$STALE_CONFIG"
: > "${work}/sudo.log"
rc=0
PATH="${stub}:${PATH}" COGNEVA_SUDO="${stub}/sudo -n" \
  bash "$script" --check-only >"${work}/d.out" 2>"${work}/d.err" || rc=$?
check "退出码 0（实际 ${rc}）" "$([ "$rc" -eq 0 ] && echo 0 || echo 1)"
check "k3s 调用走 COGNEVA_SUDO 前缀" \
  "$(contains "${work}/sudo.log" "k3s crictl inspecti" && echo 0 || echo 1)"

echo "--- 场景 E：Pod 在别的站点节点，本机 containerd 查不到，从 registry digest 反查基镜像 tag"
rc=0
PATH="${stub}:${PATH}" COGNEVA_SUDO="" \
  bash "$script" 9.9.9 >"${work}/e.out" 2>"${work}/e.err" || rc=$?
check "未把本机查不到当成镜像不存在（实际退出码 ${rc}）" \
  "$([ "$rc" -eq 99 ] && echo 0 || echo 1)"
check "多站反查得到运行镜像的不可变 tag（${RUN_VERSION_TAG}）" \
  "$(contains "${work}/e.out" "基镜像 localhost/cogneva:${RUN_VERSION_TAG} → 新版本 localhost/cogneva:9.9.9" && echo 0 || echo 1)"

if [ "$fails" -ne 0 ]; then
  for f in a.out a.err b.out b.err c.out c.err d.out d.err e.out e.err; do
    echo "--- ${f} ---"
    cat "${work}/${f}" 2>/dev/null || echo "(未产生)"
  done
  echo "${fails} 条判据未通过"
  exit 1
fi
echo "换版启动前只读读数判据面：全部通过"
