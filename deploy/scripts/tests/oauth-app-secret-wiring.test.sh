#!/usr/bin/env bash
# lane: static
# principle: feedback_a_declaration_nobody_delivers_reads_exactly_like_one_nobody_made
# principle: feedback_an_extractor_that_scans_between_two_markers_swallows_prose
# Deterministic gate for out-of-band credential delivery (chart-free delivery).
#
# Three silent failures are judged here:
#   1. a wizard field whose Secret key no manifest ever reads — it reports
#      "saved" and changes nothing;
#   2. a credential read from the wrong one of the two Secret objects — the
#      business half is read whole-object by every workload holding it, so a key
#      that belongs in the out-of-band half but sits in the business half is
#      handed to all of them, and nothing says so;
#   3. the two key tables (Rust runtime router and init-secrets.sh) drifting
#      apart, which moves a key between objects at runtime vs install time.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
fail() { echo "FAIL: $*" >&1; exit 1; }

admin="${repo}/crates/cog-gateway/src/contribution_admin.rs"
[ -f "${admin}" ] || fail "找不到 ${admin}"

OBJ_INTERNAL="cogneva-secrets"
OBJ_OOB="cogneva-secrets-oob"
ASSET_INTERNAL="${repo}/deploy/observability/secret-keys-internal.yaml"
ASSET_OOB="${repo}/deploy/observability/secret-keys-oob.yaml"
for f in "${ASSET_INTERNAL}" "${ASSET_OOB}"; do
  [ -f "${f}" ] || fail "找不到 ${f}"
done

wired_keys() { # <manifest> <secret-object>
  python3 - "$1" "$2" <<'PY'
import sys, yaml
path, want = sys.argv[1], sys.argv[2]
for doc in yaml.safe_load_all(open(path)):
    if not isinstance(doc, dict):
        continue
    if "env" in doc:
        containers = [doc]
    else:
        spec = doc.get("spec") or {}
        if doc.get("kind") == "CronJob":
            spec = (spec.get("jobTemplate") or {}).get("spec") or {}
        pod = (spec.get("template") or {}).get("spec") or spec
        containers = (pod.get("containers") or []) + (pod.get("initContainers") or [])
    for c in containers:
        for env in c.get("env") or []:
            ref = ((env.get("valueFrom") or {}).get("secretKeyRef") or {})
            if ref.get("name") == want and ref.get("key"):
                print(ref["key"])
PY
}

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

# --- negative control -----------------------------------------------------
cat > "${work}/wired.yaml" <<'YAML'
          env:
            - name: A
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets-oob
                  key: probe-key
                  optional: true
YAML
cp "${work}/wired.yaml" "${work}/unwired.yaml"
sed -i 's/probe-key/other-key/' "${work}/unwired.yaml"
wired_keys "${work}/wired.yaml" "${OBJ_OOB}" | grep -qx "probe-key" \
  || fail "自检失败：命中样本被判为未接线"
if wired_keys "${work}/unwired.yaml" "${OBJ_OOB}" | grep -qx "probe-key"; then
  fail "自检失败：缺失样本被判为已接线"
fi
if wired_keys "${work}/wired.yaml" "${OBJ_INTERNAL}" | grep -qx "probe-key"; then
  fail "自检失败：读到带外对象的样本被判成读内部对象（对象名互为前缀）"
fi

bash "${here}/../lib/rendered-cache.sh" --ensure "${repo}" \
  || { echo "真树的渲染产物生成失败：deploy/rendered" >&2; exit 2; }
shopt -s nullglob
rendered_gateways=("${repo}"/deploy/rendered/*/41-deployment-cogneva-security-gateway.yaml)
rendered_apps=("${repo}"/deploy/rendered/*/41-deployment-cogneva.yaml)
rendered_evolution=("${repo}"/deploy/rendered/*/41-deployment-cogneva-evolution.yaml)
[ "${#rendered_gateways[@]}" -gt 0 ] && [ "${#rendered_apps[@]}" -gt 0 ] && [ "${#rendered_evolution[@]}" -gt 0 ] \
  || fail "找不到渲染产物里的网关/主应用/进化清单"

# --- 1) the key the wizard writes is the key the workloads read -----------
mapfile -t oauth_keys < <(
  sed -n 's/.*const SECRET_[A-Z_]*OAUTH_CLIENT_SECRET: &str = "\([^"]*\)".*/\1/p' "${admin}"
)
[ "${#oauth_keys[@]}" -gt 0 ] \
  || fail "没能从 ${admin} 提取出 OAuth 密钥键名，断言会变成空转"

for key in "${oauth_keys[@]}"; do
  for manifest in "${rendered_gateways[@]}"
  do
    [ -f "${manifest}" ] || fail "找不到 ${manifest}"
    wired_keys "${manifest}" "${OBJ_OOB}" | grep -qx "${key}" \
      || fail "${manifest} 没有从 ${OBJ_OOB} 读 ${key}（向导写的值没人消费）"
  done
  grep -qE "^ensure_blank_oob[[:space:]]+${key}$" "${repo}/deploy/scripts/init-secrets.sh" \
    || fail "init-secrets.sh 没有为 ${key} 在 ${OBJ_OOB} 建空占位，全新安装时向导无处可写"
  grep -qE "^[[:space:]]*${key}:" "${ASSET_OOB}" \
    || fail "带外键表资产 ${ASSET_OOB} 没有声明 ${key}"
done

# Every key delivered out of band -- by the wizard, by the runtime itself, or by
# an operator editing the Secret -- lives only in the out-of-band Secret.
out_of_band=(
  llm-upstreams
  llm-pool-min-healthy
  github-token
  gitee-token
  github-webhook-secret
  gitee-webhook-token
  gitee-oauth-client-secret
  github-oauth-client-secret
  notification-dingtalk-secret
  notification-feishu-secret
  github-app-id
  github-app-installation-id
  github-app-private-key
  git-ssh-private-key
  git-ssh-private-key-pending
  gitee-refresh-token
  clickhouse-password
  search-fallback-upstreams
)
[ "${#out_of_band[@]}" -gt 0 ] || fail "带外凭证清单是空的，这一节会静默变成空转"

# --- 2b) the notification signing keys are wired the same way -------------
platform_sign="${repo}/crates/cog-core/src/contract/platform_sign.rs"
[ -f "${platform_sign}" ] || fail "找不到 ${platform_sign}"

_env_secret_ref() { # <manifest> <env-name> <field key|object>
  python3 - "$1" "$2" "$3" <<'PY'
import sys, yaml
path, want, field = sys.argv[1:4]
for doc in yaml.safe_load_all(open(path)):
    if not isinstance(doc, dict):
        continue
    if "env" in doc:
        containers = [doc]
    else:
        spec = doc.get("spec") or {}
        if doc.get("kind") == "CronJob":
            spec = (spec.get("jobTemplate") or {}).get("spec") or {}
        pod = (spec.get("template") or {}).get("spec") or spec
        containers = (pod.get("containers") or []) + (pod.get("initContainers") or [])
    for c in containers:
        for env in c.get("env") or []:
            if env.get("name") == want:
                ref = ((env.get("valueFrom") or {}).get("secretKeyRef") or {})
                value = ref.get("key") if field == "key" else ref.get("name")
                if value:
                    print(value)
                    raise SystemExit
PY
}
key_for_env() { _env_secret_ref "$1" "$2" key; }
object_for_env() { _env_secret_ref "$1" "$2" object; }

cat > "${work}/sign-wired.yaml" <<'YAML'
          env:
            - name: COGNEVA_NOTIFICATION_DINGTALK_SECRET
              valueFrom:
                secretKeyRef:
                  name: cogneva-secrets-oob
                  key: probe-sign-key
                  optional: true
YAML
[ "$(key_for_env "${work}/sign-wired.yaml" COGNEVA_NOTIFICATION_DINGTALK_SECRET)" = "probe-sign-key" ] \
  || fail "自检失败：命中样本没读出键名"
[ "$(object_for_env "${work}/sign-wired.yaml" COGNEVA_NOTIFICATION_DINGTALK_SECRET)" = "${OBJ_OOB}" ] \
  || fail "自检失败：命中样本没读出对象名"
if [ -n "$(key_for_env "${work}/sign-wired.yaml" COGNEVA_NOTIFICATION_FEISHU_SECRET)" ]; then
  fail "自检失败：没有这条 env 的文件被判为有接线"
fi

mapfile -t sign_envs < <(
  sed -n 's/.*const [A-Z_]*SECRET_ENV: &str = "\([^"]*\)".*/\1/p' "${platform_sign}"
)
[ "${#sign_envs[@]}" -gt 0 ] \
  || fail "没能从 ${platform_sign} 提取出签名密钥的投递键名，断言会变成空转"

for env in "${sign_envs[@]}"; do
  for manifest in "${rendered_gateways[@]}"
  do
    key="$(key_for_env "${manifest}" "${env}")"
    [ -n "${key}" ] \
      || fail "${manifest} 没有为 ${env} 接一个 secretKeyRef（签名面拿不到密钥）"
    object="$(object_for_env "${manifest}" "${env}")"
    [ "${object}" = "${OBJ_OOB}" ] \
      || fail "${manifest} 的 ${env} 从 ${object:-空} 读密钥，应读 ${OBJ_OOB}（内部份是整对象 get，等于铺给每个业务 Pod）"
    grep -qE "^ensure_blank_oob[[:space:]]+${key}$" "${repo}/deploy/scripts/init-secrets.sh" \
      || fail "init-secrets.sh 没有为 ${key} 在 ${OBJ_OOB} 建空占位，全新安装时运维无处可写"
    grep -qE "^[[:space:]]*${key}:" "${ASSET_OOB}" \
      || fail "带外键表资产 ${ASSET_OOB} 没有声明 ${key}"
    printf '%s\n' "${out_of_band[@]}" | grep -qx "${key}" \
      || fail "${key} 不在带外凭证清单里，升级保留规则没覆盖它"
  done
done

# --- 2c) the borrow face reaches every workload that can sign --------------
sign_base="$(sed -n 's/.*const SIGN_BASE_ENV: &str = "\([^"]*\)".*/\1/p' "${platform_sign}")"
[ -n "${sign_base}" ] || fail "没能从 ${platform_sign} 提取出签名借用面的 env 名"
app_workloads=(
  "${rendered_apps[@]}"
  "${rendered_evolution[@]}"
)
for manifest in "${app_workloads[@]}"; do
  grep -qF "${sign_base}" "${manifest}" \
    || fail "${manifest} 没有 ${sign_base}：这个进程发出的通知会退回未签名"
done

# --- 2d) the pool's declared floor is wired the same way -------------------
min_healthy_env="$(sed -n 's/.*const LLM_POOL_MIN_HEALTHY_ENV: &str = "\([^"]*\)".*/\1/p' \
  "${repo}/crates/cog-gateway/src/security_gateway.rs")"
if [ -z "${min_healthy_env}" ]; then
  env_const="$(sed -n 's/.*const LLM_POOL_MIN_HEALTHY_ENV: &str = cog_core::env::\([A-Z0-9_]*\);.*/\1/p' \
    "${repo}/crates/cog-gateway/src/security_gateway.rs")"
  [ -n "${env_const}" ] || fail "没能从 security_gateway.rs 提取出冗余下限的 env 名，这一节会变成空转"
  min_healthy_env="$(sed -n "s/.*pub const ${env_const}: &str = \"\([^\"]*\)\".*/\1/p" \
    "${repo}/crates/cog-core/src/env.rs")"
fi
[ -n "${min_healthy_env}" ] || fail "没能从 security_gateway.rs 提取出冗余下限的 env 名，这一节会变成空转"
llm_admin="${repo}/crates/cog-gateway/src/llm_admin.rs"
[ -f "${llm_admin}" ] || fail "找不到 ${llm_admin}"
min_healthy_key="$(sed -n 's/.*const SECRET_MIN_HEALTHY_KEY: &str = "\([^"]*\)".*/\1/p' "${llm_admin}")"
[ -n "${min_healthy_key}" ] || fail "没能从 ${llm_admin} 提取出冗余下限的 Secret 键名，这一节会变成空转"

for manifest in "${rendered_gateways[@]}"
do
  [ -f "${manifest}" ] || fail "找不到 ${manifest}"
  got_key="$(key_for_env "${manifest}" "${min_healthy_env}")"
  [ "${got_key}" = "${min_healthy_key}" ] \
    || fail "${manifest} 的 ${min_healthy_env} 读的是「${got_key:-空}」，应读 ${min_healthy_key}（声明送不进来，判定就永远按未声明走）"
  got_object="$(object_for_env "${manifest}" "${min_healthy_env}")"
  [ "${got_object}" = "${OBJ_OOB}" ] \
    || fail "${manifest} 的 ${min_healthy_env} 从 ${got_object:-空} 读，应读 ${OBJ_OOB}"
  grep -qE "^ensure_blank_oob[[:space:]]+${min_healthy_key}$" "${repo}/deploy/scripts/init-secrets.sh" \
    || fail "init-secrets.sh 没有为 ${min_healthy_key} 在 ${OBJ_OOB} 建空占位，全新安装时向导无处可写"
  grep -qE "^[[:space:]]*${min_healthy_key}:" "${ASSET_OOB}" \
    || fail "带外键表资产 ${ASSET_OOB} 没有声明 ${min_healthy_key}"
  printf '%s\n' "${out_of_band[@]}" | grep -qx "${min_healthy_key}" \
    || fail "${min_healthy_key} 不在带外凭证清单里，升级保留规则没覆盖它"
done

for key in "${oauth_keys[@]}"; do
  printf '%s\n' "${out_of_band[@]}" | grep -qx "${key}" \
    || fail "${key} 不在带外凭证清单里，升级保留规则没覆盖它"
done

# --- 4) no out-of-band key stayed behind in the business object -----------
for k in "${out_of_band[@]}"; do
  if grep -qE "^[[:space:]]*${k}:" "${ASSET_INTERNAL}"; then
    fail "${OBJ_INTERNAL} 键表资产仍在声明 ${k}：这个键只该存在于 ${OBJ_OOB}"
  fi
  if grep -qE "^ensure_blank[[:space:]]+${k}$" "${repo}/deploy/scripts/init-secrets.sh"; then
    fail "init-secrets.sh 仍在为 ${k} 写内部份占位，应改为 ensure_blank_oob"
  fi
done
for manifest in "${rendered_gateways[@]}"
do
  for k in "${out_of_band[@]}"; do
    if wired_keys "${manifest}" "${OBJ_INTERNAL}" | grep -qx "${k}"; then
      fail "${manifest} 从 ${OBJ_INTERNAL} 读带外键 ${k}，应读 ${OBJ_OOB}"
    fi
  done
done

# --- 5) the two key tables agree -----------------------------------------
layout="${repo}/crates/cog-gateway/src/secret_layout.rs"
[ -f "${layout}" ] || fail "找不到 ${layout}"
mapfile -t rust_oob < <(
  awk '/^pub\(crate\) const OOB_SECRET_KEYS/{in_list=1} in_list && /^];/{exit}
       in_list { sub(/\/\/.*/, ""); while (match($0, /"[^"]+"/)) { print substr($0, RSTART+1, RLENGTH-2); $0 = substr($0, RSTART+RLENGTH) } }' \
    "${layout}"
)
[ "${#rust_oob[@]}" -gt 0 ] || fail "没能从 ${layout} 读出带外键表，这一节会变成空转"

mapfile -t shell_oob < <(
  awk '/^OOB_KEYS=\(/{in_list=1; next} in_list && /^\)/{exit} in_list && NF{print $1}' \
    "${repo}/deploy/scripts/init-secrets.sh"
)
[ "${#shell_oob[@]}" -gt 0 ] || fail "没能从 init-secrets.sh 读出带外键表，这一节会变成空转"

for k in "${shell_oob[@]}"; do
  printf '%s\n' "${rust_oob[@]}" | grep -qx "${k}" \
    || fail "init-secrets.sh 的带外表里有 ${k}，Rust 的键表没有：写入会落在内部份，而安装期会把它当带外键搬走"
done
for k in "${rust_oob[@]}"; do
  printf '%s\n' "${shell_oob[@]}" | grep -qx "${k}" \
    || fail "Rust 的键表里有 ${k}，init-secrets.sh 的带外表没有：老安装里会留下一份副本在被业务 Pod 读得到的地方"
done
for k in "${out_of_band[@]}"; do
  printf '%s\n' "${rust_oob[@]}" | grep -qx "${k}" \
    || fail "${k} 在这份清单里，Rust 的带外键表没有：这一节的断言对象与运行期实际路由的键已经分家"
done
for k in "${rust_oob[@]}"; do
  printf '%s\n' "${out_of_band[@]}" | grep -qx "${k}" \
    || fail "Rust 的键表里有 ${k}，这份清单没有：升级保留规则在这一节里没有被断言"
done

echo "PASS: ${oauth_keys[*]} 与 ${sign_envs[*]} 都有消费面（k3s/预渲染），${sign_base} 到得了每个能签名的进程，且没有一个带外键留在业务份里；两处键表一致（${#rust_oob[@]} 个带外键）"
