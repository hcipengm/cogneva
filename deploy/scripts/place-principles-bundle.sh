#!/usr/bin/env bash
# 投放原则密封包：签名 → 放进对象存储（读回逐字节核对）→ 印出平台装载要的三格。
#
# 装载器读的是三个环境变量（包 key、**载荷**的 sha256、发布公钥）；这三格必须
# 描述同一份字节。分开写三处最容易错的是 sha：`put-object` 印的是**密封信封文件**
# 的摘要，而装载器核的是**载荷**（信封里的 payload）的摘要——两个值不同，拿错一个
# 启动时就验不过，且错在「哈希不对」这种与投放无关的判词上。所以这里对载荷自己
# 算一次，并把「信封已读回」交给 put-object 的读回那一格。
#
# 用法：
#   place-principles-bundle.sh --payload <载荷.json> --key <ed25519.pem> --key-id <id>
#       [--object-key <对象存储里的 key>] [--seal <seal-principles-bundle.py>]
#       [--cogneva <cogneva 可执行文件>] [--print-env-only]
#
# 退出码：0 三格已印出（对象存储里读回来的字节与交出去的一致）；
#         1 输入／签名／读回有一处不成立，点名是哪一处；2 参数不成形。
set -uo pipefail

usage() { sed -n '2,20p' "${BASH_SOURCE[0]}"; }

payload="" key="" key_id="" object_key="principles/bundle.json" seal="" cogneva="${COGNEVA_BIN:-cogneva}" print_env_only=0
while [ $# -gt 0 ]; do
    case "$1" in
        --payload) shift; payload="${1:-}" ;;
        --key) shift; key="${1:-}" ;;
        --key-id) shift; key_id="${1:-}" ;;
        --object-key) shift; object_key="${1:-}" ;;
        --seal) shift; seal="${1:-}" ;;
        --cogneva) shift; cogneva="${1:-}" ;;
        --print-env-only) print_env_only=1 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "place-principles-bundle: 不认得的参数：$1" >&2; exit 2 ;;
    esac
    shift
done
seal="${seal:-${COGNEVA_SEAL_SCRIPT:-}}"
for need in payload key key_id seal; do
    if [ -z "${!need}" ]; then
        echo "place-principles-bundle: 缺 --${need//_/-}（或用 COGNEVA_SEAL_SCRIPT 点名签名脚本）" >&2
        exit 2
    fi
done
for path in "$payload" "$key" "$seal"; do
    [ -r "$path" ] || { echo "place-principles-bundle: 读不到 $path" >&2; exit 1; }
done

work="$(mktemp -d)" || exit 1
trap 'rm -rf "$work"' EXIT
sealed="$work/bundle.sealed.json"

if ! python3 -I "$seal" --payload "$payload" --key "$key" --key-id "$key_id" --out "$sealed" >"$work/seal.log" 2>&1; then
    echo "place-principles-bundle: 签名失败（$(tr -d '\n' <"$work/seal.log" | cut -c1-160)）" >&2
    exit 1
fi
if ! public="$(python3 -I "$seal" --key "$key" --key-id "$key_id" --print-public 2>"$work/pub.log")"; then
    echo "place-principles-bundle: 公钥读不出（$(tr -d '\n' <"$work/pub.log" | cut -c1-160)）" >&2
    exit 1
fi
# 装载器核的是**载荷**的 sha256，不是密封信封文件的。
payload_sha="$(sha256sum "$payload" | cut -d' ' -f1)"
[ -n "$payload_sha" ] || { echo "place-principles-bundle: 载荷摘要算不出" >&2; exit 1; }

if [ "$print_env_only" -eq 0 ]; then
    if ! out="$("$cogneva" put-object "$sealed" "$object_key" 2>"$work/put.log")"; then
        echo "place-principles-bundle: 放进对象存储失败（$(tr -d '\n' <"$work/put.log" | cut -c1-160)）" >&2
        exit 1
    fi
    # put-object 自己已经读回逐字节核对过；这里只认它印出的那两格（key/sha256）都在，
    # 因为安装脚本要拿它的 key 去配环境，而「命令退 0」不等于它说清了对象在哪。
    case "$out" in
        key=*) ;;
        *) echo "place-principles-bundle: put-object 没印出 key（输出：$(printf '%s' "$out" | cut -c1-160)）" >&2; exit 1 ;;
    esac
    case "$out" in
        *sha256=*) ;;
        *) echo "place-principles-bundle: put-object 没印出读回摘要" >&2; exit 1 ;;
    esac
fi

printf 'COGNEVA_PRINCIPLE_BUNDLE_KEY=%s\n' "$object_key"
printf 'COGNEVA_PRINCIPLE_BUNDLE_SHA256=%s\n' "$payload_sha"
printf 'COGNEVA_PRINCIPLE_BUNDLE_PUBKEY=%s\n' "$public"
