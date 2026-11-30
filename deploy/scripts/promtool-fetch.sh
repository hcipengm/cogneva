#!/usr/bin/env bash
# 取一份 promtool 并印出它的路径。版本钉在**现网 evaluate 规则的那一版**：
# `monitoring/prometheus-cog-observability-prometheus` 跑的是 `quay.io/prometheus/prometheus:v3.14.0`。
# 夹具要证明的是「这些规则在现网那一版引擎里算得出 true」——随手取最新版，证明的就不是
# 现网跑的那件事。
#
# 为什么不再只走 apt：GitHub 的 ubuntu 镜像上 `prometheus` 这个包已经不在默认仓库里
# （2026-11-29 实测 `E: Unable to locate package prometheus`），CI 的 Entry Scripts 那一步
# 因此每次红，而红的是「装不上工具」，不是被测的门。这里改成从 GitHub release 取 tarball，
# 并用同一个 release 的 `sha256sums.txt` 核对字节；取不到 / 核对不上都退 3（看不了 ≠ 一致）。
#
# 用法：promtool-fetch.sh [--version vX.Y.Z]
#   $PROMTOOL 与 PATH 里的 promtool 直接用它（本机缓存、开发机自带）。
# 输出：可用路径（一行）。退出码：0 有；1 用法；3 取不到或核对不上。
set -uo pipefail

VERSION="${COGNEVA_PROMTOOL_VERSION:-v3.14.0}"
case "${1:-}" in
    --version) VERSION="${2:?--version needs a value}" ;;
    "") ;;
    *) echo "usage: $0 [--version vX.Y.Z]" >&2; exit 1 ;;
esac

if [ -n "${PROMTOOL:-}" ] && [ -x "${PROMTOOL}" ]; then
    printf '%s\n' "$PROMTOOL"
    exit 0
fi
if command -v promtool >/dev/null 2>&1; then
    command -v promtool
    exit 0
fi
legacy="${XDG_CACHE_HOME:-$HOME/.cache}/cogneva-promtool/usr/bin/promtool"
if [ -x "$legacy" ]; then
    printf '%s\n' "$legacy"
    exit 0
fi

case "$(uname -m)" in
    x86_64 | amd64) arch=amd64 ;;
    aarch64 | arm64) arch=arm64 ;;
    *)
        echo "promtool-fetch: 不认识的架构 $(uname -m)——没有可取的包" >&2
        exit 3
        ;;
esac

# 两段等待都从变量来（换一台慢镜像只改环境，不改脚本）；它们是各自一次的往返。
FETCH_TIMEOUT_SECS="${COGNEVA_PROMTOOL_FETCH_TIMEOUT:-180}"
SUMS_TIMEOUT_SECS="${COGNEVA_PROMTOOL_SUMS_TIMEOUT:-60}"
cache="${XDG_CACHE_HOME:-$HOME/.cache}/cogneva-promtool/${VERSION}"
bin="$cache/promtool"
if [ -x "$bin" ]; then
    printf '%s\n' "$bin"
    exit 0
fi

# 现网镜像优先：里面那份 promtool 与现网 evaluate 规则的引擎是同一份字节。带外这台机器
# 有集群时才走这条（`k3s ctr images mount` 现网已缓存的镜像）；远端 CI 没有集群，落到
# 下面的发布包兜底，取的是同一个版本。
image="${COGNEVA_PROMTOOL_IMAGE:-quay.io/prometheus/prometheus:v3.14.0-distroless}"
if [ -z "${COGNEVA_PROMTOOL_NO_IMAGE:-}" ] && command -v k3s >/dev/null 2>&1; then
    mnt="$(mktemp -d)"
    if sudo -n k3s ctr -n k8s.io images mount "$image" "$mnt" >/dev/null 2>&1; then
        mkdir -p "$cache" 2>/dev/null || true
        tmp="${cache}/.promtool.$$"
        # shellcheck disable=SC2024  # 重定向落在用户自己的缓存里，sudo 只包住读那一端
        if sudo -n cat "${mnt}/bin/promtool" >"${tmp}" 2>/dev/null && [ -s "${tmp}" ]; then
            chmod +x "${tmp}" && mv -f "${tmp}" "$bin"
        fi
        rm -f "${tmp}" 2>/dev/null || true
        sudo -n k3s ctr -n k8s.io images unmount "$mnt" >/dev/null 2>&1 || true
        rmdir "$mnt" 2>/dev/null || true
    else
        rmdir "$mnt" 2>/dev/null || true
    fi
    if [ -x "$bin" ]; then
        printf '%s\n' "$bin"
        exit 0
    fi
fi

base="https://github.com/prometheus/prometheus/releases/download/${VERSION}"
tarball="prometheus-${VERSION#v}.linux-${arch}.tar.gz"
mkdir -p "$cache" || { echo "promtool-fetch: 缓存目录写不进去：$cache" >&2; exit 3; }

# roundtrip: 一次下载往返；到点放弃并退 3，不丢在飞的活
if ! curl -fsSL --retry 3 --max-time "$FETCH_TIMEOUT_SECS" -o "$cache/$tarball" "$base/$tarball"; then
    echo "promtool-fetch: 下载失败 $base/$tarball" >&2
    exit 3
fi
# roundtrip: 一次校验文件下载往返；到点放弃并退 3
if ! curl -fsSL --retry 3 --max-time "$SUMS_TIMEOUT_SECS" -o "$cache/sha256sums.txt" "$base/sha256sums.txt"; then
    echo "promtool-fetch: 校验文件下载失败 $base/sha256sums.txt" >&2
    exit 3
fi
want="$(awk -v name="$tarball" '$2 == name || $2 == "*" name {print $1}' "$cache/sha256sums.txt" | head -1)"
if [ -z "$want" ]; then
    echo "promtool-fetch: 校验文件里没有 $tarball——版本写错了？" >&2
    exit 3
fi
got="$(sha256sum "$cache/$tarball" | awk '{print $1}')"
if [ "$want" != "$got" ]; then
    echo "promtool-fetch: 字节与校验文件对不上（want=$want got=$got）" >&2
    exit 3
fi

# 只解 promtool 这一个文件：整包里有 prometheus 本体，夹具只要工具。
if ! tar -xzf "$cache/$tarball" -C "$cache" --strip-components=1 \
    "prometheus-${VERSION#v}.linux-${arch}/promtool"; then
    echo "promtool-fetch: 解包失败 $cache/$tarball" >&2
    exit 3
fi
[ -x "$bin" ] || chmod +x "$bin" 2>/dev/null || true
if [ ! -x "$bin" ]; then
    echo "promtool-fetch: 解出来的 promtool 不可执行" >&2
    exit 3
fi
printf '%s\n' "$bin"
