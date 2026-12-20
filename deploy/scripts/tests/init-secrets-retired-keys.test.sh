#!/usr/bin/env bash
# lane: static
# deps: fake-kubectl
# A retired internal Secret key must be removed by init-secrets on upgrade,
# while keys an operator wrote into the same Secret stay untouched.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../../.." && pwd)"
SCRIPT="${ROOT}/deploy/scripts/init-secrets.sh"
TMP="$(mktemp -d)"
trap 'rm -rf "${TMP}"' EXIT

BIN="${TMP}/bin"
STATE="${TMP}/state"
mkdir -p "${BIN}" "${STATE}"
cat > "${BIN}/kubectl" <<'EOF'
#!/usr/bin/env bash
set -u
state="${FAKE_STATE:?}"
mkdir -p "${state}/secrets"
printf '%s\n' "$*" >> "${state}/calls"

args=("$@")
rest=()
for ((i = 0; i < ${#args[@]}; i++)); do
    if [ "${args[i]}" = "-n" ]; then i=$((i + 1)); continue; fi
    rest+=("${args[i]}")
done

case "${rest[0]:-}" in
create)
    if [ "${rest[1]:-}" = "namespace" ]; then
        cat >/dev/null
        printf 'apiVersion: v1\nkind: Namespace\n'
        exit 0
    fi
    if [ "${rest[1]:-}" = "secret" ]; then
        name="${rest[3]:-}"
        mkdir -p "${state}/secrets/${name}"
        exit 0
    fi
    exit 0
    ;;
apply)
    cat >/dev/null
    exit 0
    ;;
get)
    [ "${rest[1]:-}" = "secret" ] || exit 1
    name="${rest[2]:-}"
    dir="${state}/secrets/${name}"
    [ -d "${dir}" ] || { echo "NotFound" >&2; exit 1; }
    fmt=""
    for ((i = 0; i < ${#rest[@]}; i++)); do
        [ "${rest[i]}" = "-o" ] && fmt="${rest[i + 1]}"
    done
    case "${fmt}" in
    "")
        exit 0
        ;;
    jsonpath=*)
        key="${fmt##*.data.}"; key="${key%\}}"
        [ -f "${dir}/${key}" ] && cat "${dir}/${key}"
        exit 0
        ;;
    go-template=*)
        for f in "${dir}"/*; do
            [ -f "${f}" ] && basename "${f}"
        done
        exit 0
        ;;
    *)
        exit 0
        ;;
    esac
    ;;
patch)
    [ "${rest[1]:-}" = "secret" ] || exit 0
    name="${rest[2]:-}"
    dir="${state}/secrets/${name}"
    patch=""
    kind=""
    for ((i = 0; i < ${#rest[@]}; i++)); do
        case "${rest[i]}" in
        --type=*) kind="${rest[i]#--type=}" ;;
        -p=*) patch="${rest[i]#-p=}" ;;
        -p) patch="${rest[i + 1]}" ;;
        esac
    done
    python3 - "${dir}" "${kind}" "${patch}" <<'PY'
import json, os, sys
directory, kind, patch = sys.argv[1], sys.argv[2], sys.argv[3]
doc = json.loads(patch)
if kind == "merge":
    for key, value in (doc.get("data") or {}).items():
        with open(os.path.join(directory, key), "w") as handle:
            handle.write(value)
elif kind == "json":
    for op in doc:
        if op.get("op") == "remove" and op.get("path", "").startswith("/data/"):
            path = os.path.join(directory, op["path"][len("/data/"):])
            if os.path.exists(path):
                os.remove(path)
PY
    exit 0
    ;;
esac
exit 1
EOF
chmod +x "${BIN}/kubectl"

mkdir -p "${STATE}/secrets/cogneva-secrets"
printf '%s' 'eyJtYW51YWwiOiJvbGQifQ==' > "${STATE}/secrets/cogneva-secrets/seaweedfs-s3.json"
printf '%s' 'b3BlcmF0b3ItdmFsdWU=' > "${STATE}/secrets/cogneva-secrets/operator-added"

run() {
    env -i PATH="${BIN}:${PATH}" HOME="${TMP}/home" FAKE_STATE="${STATE}" \
        COGNEVA_HOST_STATE_DIR="${TMP}/host-state" COGNEVA_NS="cogneva" \
        COGNEVA_KUBECTL_RETRY_SLEEP=0 bash "${SCRIPT}" >/dev/null
}

run
[ ! -e "${STATE}/secrets/cogneva-secrets/seaweedfs-s3.json" ] || {
    echo "FAIL: retired seaweedfs-s3.json survived init-secrets" >&2
    exit 1
}
[ -f "${STATE}/secrets/cogneva-secrets/operator-added" ] || {
    echo "FAIL: init-secrets removed a key an operator wrote" >&2
    exit 1
}
[ -s "${STATE}/secrets/cogneva-secrets/s3-access-key" ] || {
    echo "FAIL: s3-access-key was not generated" >&2
    exit 1
}
[ -s "${STATE}/secrets/cogneva-secrets/s3-secret-key" ] || {
    echo "FAIL: s3-secret-key was not generated" >&2
    exit 1
}
run
[ ! -e "${STATE}/secrets/cogneva-secrets/seaweedfs-s3.json" ] || {
    echo "FAIL: retired key reappeared on the second run" >&2
    exit 1
}
echo "ok - retired key removed and operator-written keys preserved"
