#!/usr/bin/env bash
# lane: static
# deps: fake-kubectl
# 判据：换版镜像必须分发到端点表里的每一个站点 registry，并逐个校验目标 tag
# 的 digest；任一站点缺失或 digest 不符时，分发原语必须失败，滚动不得开始。
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
lib="${repo}/deploy/scripts/lib/registry-image-supply.sh"
[ -f "$lib" ] || { echo "找不到站点 registry 分发原语 ${lib}" >&2; exit 1; }

# shellcheck source=../lib/registry-image-supply.sh
source "$lib"

pass=0
fail=0
ok()  { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$1" >&2; fail=$((fail + 1)); }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

cat >"${work}/kubectl" <<'EOF'
#!/usr/bin/env bash
printf 'kubectl %s\n' "$*" >>"${REGISTRY_TEST_ROOT}/calls.log"
case " $* " in
  *" get configmap cogneva-registry-sites "*)
    [ -f "${REGISTRY_TEST_ROOT}/cm.json" ] && cat "${REGISTRY_TEST_ROOT}/cm.json" || true ;;
  *) echo "stub kubectl 未实现: $*" >&2; exit 1 ;;
esac
EOF

cat >"${work}/curl" <<'EOF'
#!/usr/bin/env bash
url="${@: -1}"
printf 'curl %s\n' "$url" >>"${REGISTRY_TEST_ROOT}/calls.log"
case "$url" in
  http://127.0.0.1:39999/v2/) exit 7 ;;
  http://*/v2/) exit 0 ;;
  http://*/v2/cogneva/manifests/*)
    endpoint="${url#http://}"
    endpoint="${endpoint%%/*}"
    tag="${url##*/}"
    file="${REGISTRY_TEST_ROOT}/digest-${endpoint//:/_}-${tag}"
    [ -f "$file" ] || exit 22
    printf '{"config":{"digest":"sha256:%s"}}\n' "$(cat "$file")"
    ;;
  *) exit 22 ;;
esac
EOF

cat >"${work}/buildah" <<'EOF'
#!/usr/bin/env bash
printf 'buildah %s\n' "$*" >>"${REGISTRY_TEST_ROOT}/calls.log"
EOF
chmod +x "${work}/kubectl" "${work}/curl" "${work}/buildah"

export PATH="${work}:${PATH}"
export REGISTRY_TEST_ROOT="${work}"

EXPECTED="$(printf 'd%.0s' {1..64})"
TARGET_TAG="9.9.9"
SOURCE_REF="localhost/cogneva:${TARGET_TAG}"

cat >"${work}/cm.json" <<'JSON'
{"data":{"mirrorHost":"localhost:30500","siteLabel":"cogneva.io/site","writerSite":"site-a","site-a":"http://127.0.0.1:39000","site-b":"http://127.0.0.1:39001","site-c":"http://127.0.0.1:39002","site-d":"http://127.0.0.1:39003"}}
JSON

expected_endpoints="$(cat <<'EOF'
site-a	127.0.0.1:39000	1
site-b	127.0.0.1:39001	0
site-c	127.0.0.1:39002	0
site-d	127.0.0.1:39003	0
EOF
)"
actual_endpoints="$(registry_site_endpoints cogneva)"
if [ "$actual_endpoints" = "$expected_endpoints" ]; then
  ok "从端点表动态发现 writer 与全部站点 cache，不把元数据行当端点"
else
  bad "端点发现结果不符：$(printf '%s' "$actual_endpoints" | tr '\n' ' ')"
fi

rm -f "${work}/cm.json"
if [ -z "$(registry_site_endpoints cogneva)" ]; then
  ok "单站缺端点表时返回空集合，保持单 writer 路径"
else
  bad "缺端点表时不应臆造站点端点"
fi
cat >"${work}/cm.json" <<'JSON'
{"data":{"mirrorHost":"localhost:30500","siteLabel":"cogneva.io/site","writerSite":"site-a","site-a":"http://127.0.0.1:39000","site-b":"http://127.0.0.1:39001","site-c":"http://127.0.0.1:39002","site-d":"http://127.0.0.1:39003"}}
JSON

set_digest() { # <endpoint> <tag> <digest>
  printf '%s' "$3" >"${work}/digest-${1//:/_}-${2}"
}
for endpoint in 127.0.0.1:39000 127.0.0.1:39001 127.0.0.1:39002 127.0.0.1:39003; do
  set_digest "$endpoint" "$TARGET_TAG" "$EXPECTED"
done

: >"${work}/calls.log"
if output="$(registry_seed_endpoints "$SOURCE_REF" "$TARGET_TAG" "$EXPECTED" 0 "$actual_endpoints" 2>&1)"; then
  ok "所有站点 digest 一致时不可变 tag 播种通过"
else
  bad "站点都就绪时播种失败：$(printf '%s' "$output" | tr '\n' ' ')"
fi
for endpoint in 127.0.0.1:39001 127.0.0.1:39002 127.0.0.1:39003; do
  push="buildah push --tls-verify=false ${SOURCE_REF} ${endpoint}/cogneva:${TARGET_TAG}"
  verify="curl http://${endpoint}/v2/cogneva/manifests/${TARGET_TAG}"
  push_line="$(grep -nF -- "$push" "${work}/calls.log" | head -n1 | cut -d: -f1 || true)"
  verify_line="$(grep -nF -- "$verify" "${work}/calls.log" | head -n1 | cut -d: -f1 || true)"
  if [ -n "$push_line" ] && [ -n "$verify_line" ] && [ "$push_line" -lt "$verify_line" ]; then
    ok "站点 ${endpoint} 先收到 ${TARGET_TAG}，再核对 digest"
  else
    bad "站点 ${endpoint} 未按「推送后校验」顺序完成"
  fi
done
if grep -qF -- "buildah push --tls-verify=false ${SOURCE_REF} 127.0.0.1:39000/cogneva:${TARGET_TAG}" "${work}/calls.log"; then
  bad "writer 已由调用方先播种，不应重复推送"
else
  ok "writer 只校验不重复推送"
fi

rm -f "${work}/digest-127.0.0.1_39002-${TARGET_TAG}"
: >"${work}/calls.log"
if output="$(registry_seed_endpoints "$SOURCE_REF" "$TARGET_TAG" "$EXPECTED" 0 "$actual_endpoints" 2>&1)"; then
  bad "站点缺目标 tag 时仍判成功"
else
  if printf '%s' "$output" | grep -qF '127.0.0.1:39002' && printf '%s' "$output" | grep -qF 'digest 不符'; then
    ok "任一站点缺目标 tag 时立即失败并点名端点"
  else
    bad "失败输出没有点名缺失站点：$(printf '%s' "$output" | tr '\n' ' ')"
  fi
fi
set_digest 127.0.0.1:39002 "$TARGET_TAG" "$EXPECTED"

for endpoint in 127.0.0.1:39000 127.0.0.1:39001 127.0.0.1:39002 127.0.0.1:39003; do
  set_digest "$endpoint" local "$EXPECTED"
done
: >"${work}/calls.log"
if output="$(registry_promote_endpoints "$SOURCE_REF" "$EXPECTED" 0 "$actual_endpoints" 2>&1)"; then
  ok "全部站点 :local 晋级并核对通过"
else
  bad ":local 晋级失败：$(printf '%s' "$output" | tr '\n' ' ')"
fi
for endpoint in 127.0.0.1:39000 127.0.0.1:39001 127.0.0.1:39002 127.0.0.1:39003; do
  if grep -qF -- "buildah push --tls-verify=false ${SOURCE_REF} ${endpoint}/cogneva:local" "${work}/calls.log" \
    && grep -qF -- "curl http://${endpoint}/v2/cogneva/manifests/local" "${work}/calls.log"; then
    ok "registry ${endpoint} 的 :local 已晋级并校验"
  else
    bad "registry ${endpoint} 的 :local 没有晋级或未校验"
  fi
done
if registry_wait_endpoint 127.0.0.1:39999 0 >/dev/null 2>&1; then
  bad "不可达端点被误判为就绪"
else
  ok "不可达端点在有界等待后失败"
fi

if [ "$fail" -ne 0 ]; then
  echo "${fail} 条判据未通过" >&2
  exit 1
fi
echo "站点 registry 分发判据：全部通过"
