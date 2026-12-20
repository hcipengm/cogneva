#!/usr/bin/env bash
# lane: static
# 恢复端怎么恢复实例身份与处理包内凭证。
#
# 终态：凭证永不进包。恢复端只从 manifest 写回实例身份（64 位十六进制指纹），
# 不 apply 包内任何 Secret 清单；旧包里残留的 secrets/*.yaml 只告警并忽略，
# 其余凭证由安装路径重新生成、带外凭证由向导或外部密钥系统重新签发。
#
# 这一段从脚本里按标记抽出来跑，不复制一份：复制的那份会在脚本改了之后继续绿。
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
script="${repo}/deploy/scripts/restore-from-package.sh"
fail() { echo "FAIL: $*" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
mkdir -p "${work}/bin"

# kubectl 只回答 secret 的读/写；apply 一律记下来（预期永不被调用）。
cat >"${work}/bin/kubectl" <<'STUB'
#!/usr/bin/env bash
case "$*" in
    "-n cogneva get secret cogneva-secrets")
        [ "${SECRET_EXISTS:-1}" = 1 ] && exit 0 || exit 1 ;;
    "-n cogneva patch secret cogneva-secrets --type merge -p"*)
        printf '%s\n' "$*" >>"${PATCHED_LOG}" ;;
    "-n cogneva create secret generic cogneva-secrets"*)
        printf '%s\n' "$*" >>"${CREATED_LOG}" ;;
    "apply -f "*)
        printf '%s\n' "$3" >>"${APPLIED_LOG}" ;;
    *)
        echo "stub kubectl: unexpected call: $*" >&2; exit 1 ;;
esac
STUB
chmod +x "${work}/bin/kubectl"
export PATH="${work}/bin:${PATH}"
export APPLIED_LOG="${work}/applied.log"
export PATCHED_LOG="${work}/patched.log"
export CREATED_LOG="${work}/created.log"

sed -n '/^# secret-restore: start$/,/^# secret-restore: end$/p' "${script}" >"${work}/block.sh"
[ -s "${work}/block.sh" ] || fail "no secret-restore block found in ${script}"

run_block() {
    local dir="$1"
    : >"${APPLIED_LOG}"
    : >"${PATCHED_LOG}"
    : >"${CREATED_LOG}"
    (
        set -euo pipefail
        export NS=cogneva
        # shellcheck disable=SC1090
        source "${work}/block.sh"
        restore_instance_identity "${dir}" || exit 1
    )
}

manifest() {  # manifest <dir> <fingerprint>
    cat >"$1/manifest.json" <<JSON
{
  "schema_version": 1,
  "instance_fingerprint": "$2",
  "secrets_keys": [],
  "lossy_surfaces": []
}
JSON
}

FP="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"

# 1) 正常包：只按 manifest 写回实例身份，不 apply 任何东西。
pkg="${work}/plain"
mkdir -p "${pkg}"
manifest "${pkg}" "${FP}"
run_block "${pkg}" || fail "正常包没能恢复"
[ -s "${APPLIED_LOG}" ] && fail "终态不该 apply 凭证：$(cat "${APPLIED_LOG}")"
grep -Fq "\"instance-fingerprint\": \"${FP}\"" "${PATCHED_LOG}" \
    || fail "实例身份没有写回：$(cat "${PATCHED_LOG}")"
[ -s "${CREATED_LOG}" ] && fail "secret 已存在时不该 create：$(cat "${CREATED_LOG}")"

# 2) 旧包残留 secrets/*.yaml：明确告警并忽略，仍然只写回身份、不 apply。
pkg="${work}/legacy"
mkdir -p "${pkg}/secrets"
manifest "${pkg}" "${FP}"
: >"${pkg}/secrets/cogneva-secrets.yaml"
: >"${pkg}/secrets/cogneva-secrets-oob.yaml"
out="$(run_block "${pkg}" 2>&1)" || fail "旧包按身份恢复被判成坏包：${out}"
[ -s "${APPLIED_LOG}" ] && fail "旧包的 Secret 清单被 apply 了：$(cat "${APPLIED_LOG}")"
grep -q "忽略" <<<"${out}" || fail "旧包里的 Secret 清单没有被告警忽略：${out}"
grep -Fq "\"instance-fingerprint\": \"${FP}\"" "${PATCHED_LOG}" \
    || fail "旧包没有写回实例身份：$(cat "${PATCHED_LOG}")"

# 3) secret 不存在时创建只含实例身份的 Secret（其余键由安装路径补齐）。
pkg="${work}/fresh"
mkdir -p "${pkg}"
manifest "${pkg}" "${FP}"
SECRET_EXISTS=0 run_block "${pkg}" || fail "目标 secret 不存在时没能创建"
grep -Fq "instance-fingerprint=${FP}" "${CREATED_LOG}" \
    || fail "创建 Secret 时没带上实例身份：$(cat "${CREATED_LOG}")"
[ -s "${PATCHED_LOG}" ] && fail "secret 不存在时不该 patch：$(cat "${PATCHED_LOG}")"

# 4) manifest 没有可用指纹：拒绝恢复，不写任何东西。
for bad in "" "abc123" "unknown"; do
    pkg="${work}/bad-${bad:-empty}"
    mkdir -p "${pkg}"
    manifest "${pkg}" "${bad}"
    if run_block "${pkg}" >/dev/null 2>&1; then
        fail "指纹 ${bad:-<empty>} 不可用却判成恢复成功"
    fi
    [ -s "${PATCHED_LOG}" ] && fail "坏指纹仍写了 Secret：$(cat "${PATCHED_LOG}")"
    [ -s "${CREATED_LOG}" ] && fail "坏指纹仍创建了 Secret：$(cat "${CREATED_LOG}")"
done

echo "OK：实例身份按 manifest 写回；包内凭证忽略不 apply；坏指纹拒绝恢复"
