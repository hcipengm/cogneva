#!/usr/bin/env sh
# Cogneva 元启动入口（第一步：Shell 拉引导器）。
# 用法: curl -fsSL https://raw.githubusercontent.com/hcipengm/cogneva/main/bootstrap.sh | sh
# Linux 裸机直接引导；macOS 自动经 Lima 虚拟机提供 Linux 运行层后走同一流程；
# Windows 请用 bootstrap.ps1（WSL2）。
# Linux 上默认下载 release 预编译静态引导器（内嵌全部部署资产）直接运行；
# 下载/校验失败或 COGNEVA_BOOTSTRAP_FROM_SOURCE=1 时回退源码构建路径
# （取码 → 装 Rust 工具链 → 编译引导器），两条路径最终都移交 Rust 引导器。
set -eu

REPO_URL="https://github.com/hcipengm/cogneva.git"
GITEE_REPO_URL="https://gitee.com/hcipengm/cogneva.git"
TARBALL_URL="https://codeload.github.com/hcipengm/cogneva/tar.gz/refs/heads/main"
GITEE_TARBALL_URL="https://gitee.com/hcipengm/cogneva/repository/archive/main.tar.gz"
DEFAULT_HOME="${COGNEVA_HOME:-$HOME/.cogneva}"
# 提权前缀（空 = 已是 root），由 ensure_privileges 结算；CN_MIRROR 同理由
# detect_restricted_net 结算，这里给初值只是为了让 `set -u` 下的引用安全。
SUDO=""
CN_MIRROR=0
# Gitee's raw face answers 451 ("content may contain violation information")
# for bootstrap.sh itself. The judgement is per-file, asynchronous and
# re-evaluated, so the fallback leg reads the same bytes from Gitee's API
# contents endpoint instead: JSON in, base64 "content" field out, decode.
# Measured 2026-09-30 from a blank VM: raw 451 3/3, while that endpoint
# returned the byte-identical script 3/3 using nothing but coreutils.
GITEE_ENTRY_FETCH="curl -fsSL -m 15 'https://gitee.com/api/v5/repos/hcipengm/cogneva/contents/bootstrap.sh?ref=main' | sed -n 's/.*\"content\":\"\([^\"]*\)\".*/\1/p' | base64 -d"
GITHUB_ENTRY_FETCH="curl -fsSL -m 15 https://raw.githubusercontent.com/hcipengm/cogneva/main/bootstrap.sh"
# 与 README / bootstrap.ps1 逐字同一条入口命令（VM/WSL 内复用），CN 模式 Gitee 优先。
# 判据是**先取进变量、验到内容、再喂 sh**，两条腿都必须同时过「退出码」和「取到东西」
# 两关：
#  - `(A || B) | sh` 在两条腿都失败时递给 sh 的是**空输入**，而 sh 读空 stdin 以 0
#    退出——一切照旧，命令报成功、机器上什么都没装（实测：旧写法两腿都失败 rc=0、
#    零输出），macOS/WSL 路径还会接着打印「完成！」并打开指向空服务的浏览器；
#  - Gitee 那条腿是 `curl | sed | base64 -d`，管道状态取的是 base64 的：curl 失败时它
#    照样回 0，于是 `A || B` 根本不会轮到 B。所以每条腿都要自己验一次取到的内容。
# `sh -c` 里那句 export 是给 `COGNEVA_CN_MIRROR=1 <一键命令>` 这种前缀写法兜底的：
# 换成变量赋值后前缀不再落在管道上，不显式 export 就传不到真正的引导器。
ENTRY_FETCH_FAIL="bootstrap: 入口脚本取不到（两个镜像都不可达，网络受限或镜像故障）；未做任何改动 / could not fetch the entry script, nothing was changed"
ENTRY_CMD_INTL="src=\"\$($GITHUB_ENTRY_FETCH)\" || src=\"\"; [ -n \"\$src\" ] || { src=\"\$($GITEE_ENTRY_FETCH)\" || src=\"\"; }; export COGNEVA_CN_MIRROR=\"\${COGNEVA_CN_MIRROR-}\"; if [ -n \"\$src\" ]; then printf \"%s\\n\" \"\$src\" | sh; else echo \"$ENTRY_FETCH_FAIL\" >&2; false; fi"
ENTRY_CMD_CN="src=\"\$($GITEE_ENTRY_FETCH)\" || src=\"\"; [ -n \"\$src\" ] || { src=\"\$($GITHUB_ENTRY_FETCH)\" || src=\"\"; }; export COGNEVA_CN_MIRROR=\"\${COGNEVA_CN_MIRROR-}\"; if [ -n \"\$src\" ]; then printf \"%s\\n\" \"\$src\" | sh; else echo \"$ENTRY_FETCH_FAIL\" >&2; false; fi"

# COGNEVA_BOOTSTRAP_FAKE_OS 仅用于干跑测试（模拟 darwin 分支）
detect_os() {
    if [ -n "${COGNEVA_BOOTSTRAP_FAKE_OS:-}" ]; then
        BOOTSTRAP_OS="$COGNEVA_BOOTSTRAP_FAKE_OS"
        return
    fi
    case "$(uname -s)" in
        Linux)  BOOTSTRAP_OS="linux" ;;
        Darwin) BOOTSTRAP_OS="darwin" ;;
        *)      BOOTSTRAP_OS="other" ;;
    esac
}

# 单条信号探活：5s 内拿到**任何** HTTP 状态码即算可达。
# 判据用状态码而不是 curl 退出码——401/403/404 都说明"这条路通到目标了"，
# 只有连接失败/超时（000）才是不通。用 -f 会让这些状态码被当成不通，
# 于是把一台网络正常的机器误判成受限。
probe_reachable() {
    code=$(curl --proto '=https' --tlsv1.2 -sS -o /dev/null -m 5 -w '%{http_code}' "$1" 2>/dev/null || true)
    [ -n "$code" ] && [ "$code" != "000" ]
}

# 受限网络探测：多信号判据。信号表与 cog-core 的 RESTRICTED_NET_SIGNALS 一致
# （Rust 侧有测试盯着这两份清单不漂移）。
#
# 判据方向偏保守：任何一条不可达即判受限，全部可达才判开放。两个方向的代价
# 不对称——误判「开放」会让安装在墙前挂死（拉镜像超时、取码 404），误判
# 「受限」只是多走一趟镜像站，慢但能成。
# 单探一个 rustup 分发域是不够的：它可达而 GitHub 被墙的机器真实存在，
# 那种机器会判成「开放」，紧接着源码 clone 就失败。
# 可用 COGNEVA_CN_MIRROR=1/0 强制开关，跳过探测。
# 受限网络判据的信号表（唯一一份；cog-core 契约里的同名常量由测试盯着同步）。
meta_bootstrap_net_signal_urls() {
    printf '%s\n' \
        "https://registry-1.docker.io/v2/" \
        "https://raw.githubusercontent.com/hcipengm/cogneva/main/bootstrap.sh" \
        "https://static.rust-lang.org/rustup/release-stable.toml"
}

# 网络画像证据：每条信号输出 "<url> reachable|unreachable"，供网关等读者
# 直接消费元启动的环境探测结果。
meta_bootstrap_net_probe_evidence() {
    # 三条信号并行探，总耗时是一次探测的墙而不是三次相加。
    for url in $(meta_bootstrap_net_signal_urls); do
        (
            if probe_reachable "$url"; then
                echo "$url reachable"
            else
                echo "$url unreachable"
            fi
        ) &
    done
    wait
}

detect_restricted_net() {
    if [ -n "${COGNEVA_CN_MIRROR:-}" ]; then
        [ "$COGNEVA_CN_MIRROR" = "1" ] && CN_MIRROR=1 || CN_MIRROR=0
        return
    fi
    blocked=""
    for url in $(meta_bootstrap_net_signal_urls); do
        probe_reachable "$url" || blocked="$blocked $url"
    done
    if [ -n "$blocked" ]; then
        CN_MIRROR=1
        echo "[bootstrap] 检测到受限网络（不可达:$blocked），启用国内镜像..."
    else
        CN_MIRROR=0
    fi
}

# 提权：元启动会把宿主机改成另一个状态（装 K3s、写 /etc/rancher、建
# /var/lib/cogneva-data），硬依赖 root。非 root 时在这里把提权方式一次定下来，
# 并在 exec 引导器时升到位——而不是把 sudo 渗透进下面每个特权步骤：漏一处就会在
# 深处的写文件上 EACCES，报错还指向不相干的那一步（实测就是这么发生的：
# 报的是「安装 K3s 失败」，真正失败的是它前面写 registries.yaml）。
ensure_privileges() {
    SUDO=""
    [ "$(id -u)" -eq 0 ] && return 0
    if command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
        SUDO="sudo"
        echo "[bootstrap] 非 root 运行：特权步骤经 sudo 执行"
        return 0
    fi
    echo "[bootstrap] 元启动需要 root 权限（安装 K3s、写 /etc/rancher、建 /var/lib/cogneva-data）。" >&2
    echo "  管道方式: curl -fsSL <入口地址>/bootstrap.sh | sudo sh" >&2
    echo "  脚本方式: sudo -E ./bootstrap.sh" >&2
    echo "  （已配置免密 sudo 时会自动提权，此处未检测到）" >&2
    exit 1
}

# exec 引导器：非 root 时连同环境一起提权。提权边界只此一处，
# 下游（Rust 引导器）永远以 root 运行，不必再关心权限。
run_launcher() {
    if [ "$(id -u)" -eq 0 ]; then
        exec "$@"
    fi
    exec sudo -E "$@"
}

# 把官方 apt 源换成国内镜像基址（$1 已含发行版路径，如 .../ubuntu）。纯函数：
# stdin 进 stdout 出，便于单测。只认这几家官方站，其余条目（第三方 PPA、
# 内网源）原样不动。宿主清单与 Rust 侧 apt.rs 的 APT_HOST_REWRITES 同源，
# 由那个模块的测试盯着不漂移。
rewrite_apt_sources() {
    sed -E \
        -e "s#https?://archive\.ubuntu\.com/ubuntu#${1}#g" \
        -e "s#https?://security\.ubuntu\.com/ubuntu#${1}#g" \
        -e "s#https?://ports\.ubuntu\.com/ubuntu#${1}#g" \
        -e "s#https?://deb\.debian\.org/debian#${1}#g" \
        -e "s#https?://security\.debian\.org/debian-security#${1}-security#g"
}

# 探活出可用的国内 apt 镜像基址（回显；全不可达返回非零）。
# 探测目标取 dists/<codename>/Release：镜像站有没有收录这个发行版一看便知。
pick_cn_apt_mirror() {
    id=ubuntu
    codename=stable
    if [ -r /etc/os-release ]; then
        id="$(sed -n 's/^ID=//p' /etc/os-release | tr -d '"' | head -n1)"
        codename="$(sed -n 's/^VERSION_CODENAME=//p' /etc/os-release | tr -d '"' | head -n1)"
    fi
    [ -n "$id" ] || id=ubuntu
    [ -n "$codename" ] || codename=stable
    best=""; best_bps=0
    for host in $(meta_bootstrap_apt_mirror_candidates); do
        base="$host/$id"
        bps="$(measure_download_bps "$base/dists/$codename/Release")"
        echo "[bootstrap] apt 镜像测速 $base: ${bps}B/s" >&2
        if awk -v a="$bps" -v b="$best_bps" 'BEGIN { exit !(a > b) }'; then
            best="$base"; best_bps="$bps"
        fi
    done
    [ -n "$best" ] && [ "$best_bps" != "0" ] || return 1
    echo "$best"
}

# CN 模式下换 apt 源：不换的话 `apt-get update` 直连 archive.ubuntu.com /
# deb.debian.org，装 gcc/git 会长时间卡在这一步（国内几十 KB/s 甚至超时）。
# 原地改并留 *.cogneva-orig 备份；标记文件记录已切到哪个基址，命中即跳过（幂等）。
apply_apt_mirror() {
    base="$1"
    mark=/etc/apt/.cogneva-cn-mirror
    if $SUDO test -f "$mark" && [ "$($SUDO cat "$mark")" = "$base" ]; then
        return 0
    fi
    changed=0
    for f in /etc/apt/sources.list /etc/apt/sources.list.d/*.list \
             /etc/apt/sources.list.d/*.sources
    do
        [ -f "$f" ] || continue
        new="$(rewrite_apt_sources "$base" < "$f")"
        if [ "$new" = "$(cat "$f")" ]; then
            continue
        fi
        if [ ! -f "$f.cogneva-orig" ]; then
            $SUDO cp -p "$f" "$f.cogneva-orig"
        fi
        printf '%s\n' "$new" | $SUDO tee "$f" >/dev/null
        changed=1
    done
    printf '%s' "$base" | $SUDO tee "$mark" >/dev/null
    if [ "$changed" = "1" ]; then
        echo "[bootstrap] apt 源已切到 $base（原件备份为 *.cogneva-orig）"
    fi
}

ensure_apt_mirror() {
    [ "$CN_MIRROR" = "1" ] || return 0
    command -v apt-get >/dev/null 2>&1 || return 0
    base="$(pick_cn_apt_mirror)" || base=""
    if [ -z "$base" ]; then
        echo "[bootstrap] 国内 apt 镜像站均不可达，沿用原有源" >&2
        return 0
    fi
    apply_apt_mirror "$base"
}

# 多镜像候选探测：按顺序探活（5s 超时），返回第一个可达的地址，
# 全部不可达时回退第一个候选（保持与写死单镜像相同的下限行为，
# 后续下载层的重试机制仍会兜底）。
pick_first_ok() {
    for url in "$@"; do
        if curl --proto '=https' --tlsv1.2 -fsSL -m 5 -o /dev/null "$url" 2>/dev/null; then
            echo "$url"
            return
        fi
        echo "[bootstrap] 镜像不可达，换下一个: $url" >&2
    done
    echo "$1"
}

# 国内镜像候选是公开镜像站的地址约定（fixed）：与 crates/bootstrap/src/main.rs
# 里的同类清单保持一致，由 cn_mirror_candidate_hosts_match_shell 测试盯着不漂移。
# 量一个真实小文件的下载吞吐（字节/秒）；测不到回 0。只探"HTTP 200"不够：
# 镜像站可以秒回一个索引，却在下一个 crate 文件上挂死。
# 测速探针的两个时限：换慢机器/慢网络时由环境改写，不写死在命令里。
MIRROR_PROBE_CONNECT_TIMEOUT="${COGNEVA_MIRROR_PROBE_CONNECT_TIMEOUT:-4}"
MIRROR_PROBE_MAX_TIME="${COGNEVA_MIRROR_PROBE_MAX_TIME:-10}"

measure_download_bps() {
    raw="$(curl --proto '=https' --tlsv1.2 -sSL -o /dev/null --connect-timeout "$MIRROR_PROBE_CONNECT_TIMEOUT" --max-time "$MIRROR_PROBE_MAX_TIME" -w '%{speed_download}' "$1" 2>/dev/null || true)"
    case "$raw" in ''|*[!0-9.]*) raw=0 ;; esac
    printf '%s' "$raw"
}

# 按实测下载吞吐从 "value|sample_url" 候选中选最快；全测不到回退第一项
# （国内环境默认国内镜像，不回落国外源）。结果回显在 stdout，测速读数打 stderr。
pick_fastest_sample() {
    best=""; best_bps=0; first=""
    for spec in "$@"; do
        value="${spec%%|*}"; sample="${spec#*|}"
        [ -n "$first" ] || first="$value"
        bps="$(measure_download_bps "$sample")"
        echo "[bootstrap] 下载测速 $value: ${bps}B/s" >&2
        if awk -v a="$bps" -v b="$best_bps" 'BEGIN { exit !(a > b) }'; then
            best="$value"; best_bps="$bps"
        fi
    done
    if [ -n "$best" ]; then printf '%s' "$best"; else printf '%s' "$first"; fi
}

# crates 稀疏索引镜像：索引与 crate 文件都自托管（TUNA 的 dl 仍指向
# static.crates.io，国内照样卡）。按真实 crate 文件下载吞吐选最快；全测不到
# 也默认第一家国内镜像，不回落国外源。
pick_cn_crates_mirror() {
    pick_fastest_sample \
        "https://rsproxy.cn/index/|https://rsproxy.cn/api/v1/crates/itoa/1.0.15/download" \
        "https://mirrors.ustc.edu.cn/crates.io-index/|https://mirrors.ustc.edu.cn/crates.io/api/v1/crates/itoa/1.0.15/download"
}

# rustup 镜像：TUNA 与 USTC 布局不同，按 rustup-init 的实际下载吞吐选，
# 回显 "<dist_server> <update_root>"。
pick_cn_rustup_mirror() {
    arch="$(uname -m)"
    dist="$(pick_fastest_sample \
        "https://mirrors.tuna.tsinghua.edu.cn/rustup|https://mirrors.tuna.tsinghua.edu.cn/rustup/rustup/dist/$arch-unknown-linux-gnu/rustup-init" \
        "https://mirrors.ustc.edu.cn/rust-static|https://mirrors.ustc.edu.cn/rust-static/rustup/dist/$arch-unknown-linux-gnu/rustup-init")"
    case "$dist" in
        *ustc*) printf '%s %s\n' "https://mirrors.ustc.edu.cn/rust-static" "https://mirrors.ustc.edu.cn/rust-static/rustup" ;;
        *) printf '%s %s\n' "https://mirrors.tuna.tsinghua.edu.cn/rustup" "https://mirrors.tuna.tsinghua.edu.cn/rustup/rustup" ;;
    esac
}

# npm registry 候选：每行 "<registry>|<probe_url>"。候选地址只在这里声明一次；
# 测速只决定首选顺序，不作为「某一家永不出错」的承诺。
meta_bootstrap_npm_mirror_candidates() {
    printf '%s\n' \
        "https://registry.npmmirror.com|https://registry.npmmirror.com/react" \
        "https://mirrors.cloud.tencent.com/npm|https://mirrors.cloud.tencent.com/npm/react" \
        "https://repo.huaweicloud.com/repository/npm|https://repo.huaweicloud.com/repository/npm/react"
}

# 按实测下载吞吐选最快作首选，其余按声明顺序作为失败回退；输出逗号分隔列表。
pick_cn_npm_mirrors() {
    set --
    while IFS= read -r spec; do
        set -- "$@" "$spec"
    done <<EOF
$(meta_bootstrap_npm_mirror_candidates)
EOF
    [ "$#" -gt 0 ] || return 0
    primary="$(pick_fastest_sample "$@")"
    printf '%s' "$primary"
    for spec in "$@"; do
        registry="${spec%%|*}"
        [ "$registry" = "$primary" ] || printf ',%s' "$registry"
    done
    printf '\n'
}

# 按选定的 docker 镜像站推出各 registry 的镜像前缀（kubespray / 群组变量用）：
# 每行 "<registry> <host>"。daocloud 按域代理，其余站只代理 docker.io 回落自身；
# 这些镜像站子域是公开镜像站地址约定（fixed），只在这里定义。
meta_bootstrap_image_proxy_hosts() {
    docker_host="$1"
    case "$docker_host" in
        *.m.daocloud.io|m.daocloud.io)
            echo "docker $docker_host"
            echo "quay quay.m.daocloud.io"
            echo "kube k8s-gcr.m.daocloud.io"
            echo "gcr gcr.m.daocloud.io"
            echo "github ghcr.m.daocloud.io" ;;
        *)
            for registry in docker quay kube gcr github; do
                echo "$registry $docker_host"
            done ;;
    esac
}

# apt 镜像候选基址（CN）：每行一个 "https://host"（不含发行版路径）。
# 这张表只在这里定义；WSL 预装 curl 之前的 Windows 入口也通过它取候选。
meta_bootstrap_apt_mirror_candidates() {
    printf '%s\n' \
        "https://mirrors.tuna.tsinghua.edu.cn" \
        "https://mirrors.ustc.edu.cn" \
        "https://mirrors.aliyun.com" \
        "https://mirrors.huaweicloud.com"
}

# Alpine minirootfs 镜像基址（CN）：按顺序探活，返回第一个可达的基址。
pick_cn_alpine_mirror() {
    pick_first_ok \
        "https://mirrors.tuna.tsinghua.edu.cn/alpine" \
        "https://mirrors.ustc.edu.cn/alpine"
}

# 容器 registry 镜像端点表（CN）：每行 "<registry> <endpoint>"。docker.io /
# registry.k8s.io / quay.io 的镜像站地址只在这里定义（公开镜像站地址约定 fixed）。
meta_bootstrap_registry_endpoints() {
    for h in docker.m.daocloud.io docker.1ms.run docker.1panel.live hub.rat.dev; do
        echo "docker.io https://$h"
    done
    for h in k8s-gcr.m.daocloud.io m.daocloud.io/registry.k8s.io; do
        echo "registry.k8s.io https://$h"
    done
    for h in quay.nju.edu.cn quay.m.daocloud.io; do
        echo "quay.io https://$h"
    done
}

# docker.io registry 镜像：按顺序探活，返回第一个可达的镜像主机。
pick_cn_docker_mirror() {
    result=""
    lines="$(meta_bootstrap_registry_endpoints)"
    while IFS=' ' read -r registry endpoint; do
        [ "$registry" = "docker.io" ] || continue
        host="${endpoint#https://}"
        if probe_reachable "$endpoint/v2/"; then
            echo "$host"
            return 0
        fi
        [ -n "$result" ] || result="$host"
    done <<EOF
$lines
EOF
    printf '%s\n' "$result"
}

# 只给出 overlay 构建要用的 npm registry 候选列表（逗号分隔，首个为测速最快）：
# 国内环境给完整回退次序，开放网络无输出（调用方让 npm 用官方默认）。
meta_bootstrap_pick_npm_registries() {
    detect_restricted_net >&2
    [ "$CN_MIRROR" = "1" ] || return 0
    pick_cn_npm_mirrors
}

# 元启动对"这台机器的网络环境 + 如何下载"的唯一定义：探测环境分支，
# 国内环境按实测下载吞吐选定镜像，输出 buildah 构建参数（每行 KEY=VALUE；
# 开放网络不输出任何行）。站点镜像构建与 Rust 引导器都调用这一个函数。
meta_bootstrap_build_mirror_args() {
    detect_restricted_net >&2
    [ "$CN_MIRROR" = "1" ] || return 0
    echo "RUST_TOOLCHAIN=stable"
    rustup_pair="$(pick_cn_rustup_mirror)"
    echo "RUSTUP_DIST_SERVER=${rustup_pair%% *}"
    echo "RUSTUP_UPDATE_ROOT=${rustup_pair#* }"
    echo "CARGO_REGISTRY_SPARSE=$(pick_cn_crates_mirror)"
    apt_base="$(pick_cn_apt_mirror 2>/dev/null || true)"
    case "$apt_base" in
        https://*|http://*)
            host="${apt_base#*://}"
            host="${host%%/*}"
            echo "APT_MIRROR_HOST=$host" ;;
    esac
    echo "NPM_REGISTRIES=$(pick_cn_npm_mirrors)"
}

# 部署密钥路径；不存在就说明 SSH 通道结构上不可用（判据与网关/引导器同款）。
git_ssh_key() {
    key="${COGNEVA_GIT_SSH_KEY:-$DEFAULT_HOME/.ssh/id_ed25519}"
    [ -f "$key" ] && printf '%s\n' "$key"
    return 0
}

# SSH 传输命令：与网关/引导器逐字同款。BatchMode 让任何需要交互的提示直接失败，
# 而不是在无人值守的元启动里挂住等输入。
git_ssh_command() {
    printf 'ssh -i %s -o IdentitiesOnly=yes -o StrictHostKeyChecking=accept-new -o BatchMode=yes' "$1"
}

# 当前时刻（毫秒）。优先纳秒时钟；不支持 %N 的 date 退回秒级。
now_ms() {
    ns=$(date +%s%N 2>/dev/null || true)
    case "$ns" in
        *[!0-9]*|"") echo "$(date +%s)000" ;;
        *) echo $((ns / 1000000)) ;;
    esac
}

# 给一条本该快速给结论的命令加硬上限。丢包型防火墙（不是回 RST）会让 TCP 连接
# 挂满内核重传（分钟级），而没有上限的探测会把"选路"这一步变成新的卡点——
# 这里只是挑个先后，测不出来就该立刻退回策略表。系统无 timeout 时原样执行。
within_timeout() {
    secs="$1"
    shift
    if command -v timeout >/dev/null 2>&1; then
        timeout "$secs" "$@"
    else
        "$@"
    fi
}

# 一次真实握手的耗时（毫秒）；不可达则无输出。
# 用 ls-remote 而不是 curl：判的必须是**这条通道**通不通、多快。
git_handshake_ms() {
    url="$1"
    key="$2"
    start=$(now_ms)
    if [ -n "$key" ]; then
        GIT_SSH_COMMAND="$(git_ssh_command "$key")" GIT_TERMINAL_PROMPT=0 \
            within_timeout 20 git ls-remote --exit-code "$url" HEAD >/dev/null 2>&1 || return 0
    else
        GIT_TERMINAL_PROMPT=0 within_timeout 20 git ls-remote --exit-code "$url" HEAD >/dev/null 2>&1 || return 0
    fi
    echo $(( $(now_ms) - start ))
}

# git 候选远端，按序尝试。次序 = **实测优先 + 策略表兜底**，与网关/Rust 侧同一张
# 选路表（判据本体在 cog-core 的选路契约里，这里只做同一件事）：
#   受限网络 → SSH 优先、失败回落 HTTPS；开放网络 → HTTPS 优先、失败回落 SSH；
#   没有部署密钥时 SSH 不进候选（不是排后面，而是结构上不可用）。
# 实测只决定"先用哪个"，测不到就退回策略表——一次握手的耗时**不预测**大流量下的
# 吞吐，所以两条通道始终都在候选里，先选的失败了就轮下一个。
# 末尾恒定补一个 Gitee：它不在传输层的候选里，而是引导链自己的区域镜像（恒定
# HTTPS），只在 GitHub 两条通道都不通时才轮到——它的 main 是对齐基线的同步点，
# 不是基线本身。
git_candidates() {
    ssh_url="git@github.com:hcipengm/cogneva.git"
    key="$(git_ssh_key)"
    ssh_ms=""
    [ -n "$key" ] && ssh_ms="$(git_handshake_ms "$ssh_url" "$key")"
    https_ms="$(git_handshake_ms "$REPO_URL" "")"

    if [ -n "$ssh_ms" ] && [ -n "$https_ms" ]; then
        if [ "$ssh_ms" -le "$https_ms" ]; then first=ssh; else first=https; fi
        why="实测 SSH ${ssh_ms}ms / HTTPS ${https_ms}ms"
    elif [ -n "$ssh_ms" ]; then
        first=ssh
        why="实测仅 SSH 可达（${ssh_ms}ms）"
    elif [ -n "$https_ms" ]; then
        first=https
        why="实测仅 HTTPS 可达（${https_ms}ms）"
    else
        # 两条都没测到：实测给不出结论，按部署期画像（策略表）
        if [ "$CN_MIRROR" = "1" ]; then first=ssh; else first=https; fi
        why="两条通道均未测通，按策略表（CN_MIRROR=$CN_MIRROR）"
    fi
    # 没有部署密钥时 SSH 即便被排在前面也走不通（不是"慢"，是结构上不可用）
    if [ -z "$key" ] && [ "$first" = "ssh" ]; then
        first=https
    fi
    echo "[bootstrap] git 选路: $why" >&2

    if [ "$first" = "ssh" ]; then
        printf '%s\n' "$ssh_url" "$REPO_URL" "$GITEE_REPO_URL"
    elif [ -n "$key" ]; then
        printf '%s\n' "$REPO_URL" "$ssh_url" "$GITEE_REPO_URL"
    else
        printf '%s\n' "$REPO_URL" "$GITEE_REPO_URL"
    fi
}

# 按远端形态选传输：SSH 远端带部署密钥，HTTPS 远端不带凭证（公开仓库）。
clone_repo() {
    url="$1"
    case "$url" in
        git@*|ssh://*)
            key="$(git_ssh_key)"
            [ -n "$key" ] || return 1
            GIT_SSH_COMMAND="$(git_ssh_command "$key")" GIT_TERMINAL_PROMPT=0 \
                git clone --depth 1 "$url" "$REPO_ROOT"
            ;;
        *)
            GIT_TERMINAL_PROMPT=0 git clone --depth 1 "$url" "$REPO_ROOT"
            ;;
    esac
}

# 源码归档（恒定 HTTPS：归档不是 git 对象，SSH 结构上够不着）。
# GitHub 与 Gitee 的先后按部署期画像排——国内直连 codeload 常年不稳，先试近的。
fetch_source_tarball() {
    if [ "$CN_MIRROR" = "1" ]; then
        tb_first="$GITEE_TARBALL_URL"
        tb_second="$TARBALL_URL"
    else
        tb_first="$TARBALL_URL"
        tb_second="$GITEE_TARBALL_URL"
    fi
    if ! curl --proto '=https' --tlsv1.2 -fsSL -m 120 "$tb_first" | tar -xz --strip-components=1 -C "$REPO_ROOT"; then
        echo "[bootstrap] 归档下载失败，改用另一个镜像源..."
        rm -rf "$REPO_ROOT"
        mkdir -p "$REPO_ROOT"
        curl --proto '=https' --tlsv1.2 -fsSL -m 120 "$tb_second" | tar -xz --strip-components=1 -C "$REPO_ROOT"
    fi
}

fetch_source() {
    # 已在仓库内（克隆后执行 ./bootstrap.sh）则直接使用
    if [ -f "$(dirname "$0")/crates/bootstrap/Cargo.toml" ] 2>/dev/null; then
        REPO_ROOT="$(cd "$(dirname "$0")" && pwd)"
        echo "[bootstrap] 使用当前仓库: $REPO_ROOT"
        return
    fi
    if [ -n "${COGNEVA_REPO_ROOT:-}" ] && [ -f "$COGNEVA_REPO_ROOT/crates/bootstrap/Cargo.toml" ]; then
        REPO_ROOT="$COGNEVA_REPO_ROOT"
        echo "[bootstrap] 使用 COGNEVA_REPO_ROOT: $REPO_ROOT"
        return
    fi
    # curl | sh 模式：空机器，先取源码
    REPO_ROOT="$DEFAULT_HOME/src"
    if [ -f "$REPO_ROOT/crates/bootstrap/Cargo.toml" ]; then
        echo "[bootstrap] 源码已存在: $REPO_ROOT"
        return
    fi
    echo "[bootstrap] 空机器模式，获取 Cogneva 源码 → $REPO_ROOT"
    mkdir -p "$REPO_ROOT"
    # 候选次序由 git_candidates 给出（实测优先 + 策略表兜底）；一个个试过去，
    # 谁先成功算谁的。clone 失败会留半份目录，试下一个前必须清干净——半份克隆
    # 上接着 clone 会以"目录非空"再失败一次，看起来像是"所有源都不通"。
    if command -v git >/dev/null 2>&1; then
        for url in $(git_candidates); do
            echo "[bootstrap] 尝试 git 远端: $url"
            if clone_repo "$url"; then
                return 0
            fi
            echo "[bootstrap] 该远端失败，试下一个..."
            rm -rf "$REPO_ROOT"
            mkdir -p "$REPO_ROOT"
        done
        echo "[bootstrap] 所有 git 远端均失败，改用归档下载..."
    else
        echo "[bootstrap] 无 git，改用归档下载..."
    fi
    fetch_source_tarball
}

ensure_rust() {
    if command -v cargo >/dev/null 2>&1; then
        echo "[bootstrap] Rust 工具链已存在: $(rustc --version)"
        return
    fi
    echo "[bootstrap] 未检测到 Rust，安装 rustup..."
    if [ "$CN_MIRROR" = "1" ]; then
        # rustup 候选：TUNA → USTC（两家布局不同）；按实测下载吞吐选最快。
        arch="$(uname -m)"
        rustup_pair="$(pick_cn_rustup_mirror)"
        RUSTUP_DIST_SERVER="${rustup_pair%% *}"
        RUSTUP_UPDATE_ROOT="${rustup_pair#* }"
        export RUSTUP_DIST_SERVER RUSTUP_UPDATE_ROOT
        init_url="$RUSTUP_DIST_SERVER/rustup/dist/$arch-unknown-linux-gnu/rustup-init"
        echo "[bootstrap] rustup 镜像: $RUSTUP_DIST_SERVER"
        # 镜像站都不托管 rustup-init.sh 脚本（404），直接拉 rustup-init 二进制
        curl --proto '=https' --tlsv1.2 -fsSL "$init_url" -o /tmp/rustup-init
        chmod +x /tmp/rustup-init
        /tmp/rustup-init -y --profile minimal
        rm -f /tmp/rustup-init
    else
        # `curl … | sh -s` 的退出码是 sh 的，而 sh 读到空 stdin 会以 0 退出：取不到与
        # 装好了同形。原来的兜底是下面那句 `. "$HOME/.cargo/env"`，它点名的是**后果**
        # （文件不存在），不是「脚本没取到」这一步；同仓 Rust 版安装器
        # （cog-reflection 的 install_rust）反而把 `~/.cargo/env` 当可缺项跳过。
        # 判据改落在「取到东西了没有」上，失败当场说清是哪一步。
        rustup_sh="$(curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs)" || rustup_sh=""
        if [ -z "$rustup_sh" ]; then
            echo "[bootstrap] rustup 安装脚本取不到（sh.rustup.rs 不可达，网络受限）；Rust 未安装，未做其他改动" >&2
            exit 1
        fi
        printf '%s\n' "$rustup_sh" | sh -s -- -y --profile minimal
        unset rustup_sh
    fi
    # shellcheck disable=SC1091
    . "$HOME/.cargo/env"
}

ensure_cargo_mirror() {
    [ "$CN_MIRROR" = "1" ] || return
    cfg="$HOME/.cargo/config.toml"
    mkdir -p "$HOME/.cargo"
    if [ -f "$cfg" ] && grep -q 'source.crates-io' "$cfg"; then
        echo "[bootstrap] cargo 已配置源替换，跳过镜像写入"
        return
    fi
    # crates 镜像由同一套国内候选表按实测下载吞吐选出（不回落国外源）。
    sparse="sparse+$(pick_cn_crates_mirror)"
    cat >> "$cfg" <<EOF
[source.crates-io]
replace-with = "mirror"
[source.mirror]
registry = "$sparse"

[http]
multiplexing = false

[net]
retry = 10
EOF
    echo "[bootstrap] 已写入 cargo 镜像源 $sparse: $cfg"
}

build_bootstrap() {
    echo "[bootstrap] 编译 cogneva-bootstrap（release）..."
    cargo build --release --manifest-path "$REPO_ROOT/Cargo.toml" -p cogneva-bootstrap
}

ensure_cc() {
    # git 同样是硬依赖：ensure_git_remote 要对源码做 git clone --bare，
    # tarball 方式取得的源码没有 .git，必须由本函数保证 git 可用
    # cogneva-bootstrap 的传递依赖要在宿主编译 openssl-sys 与 tonic/prost 的
    # build script，因此 pkg-config、OpenSSL 头文件与 protoc 同样是硬依赖。
    if command -v cc >/dev/null 2>&1 &&
        command -v git >/dev/null 2>&1 &&
        command -v pkg-config >/dev/null 2>&1 &&
        pkg-config --exists openssl 2>/dev/null &&
        command -v protoc >/dev/null 2>&1; then
        return
    fi
    echo "[bootstrap] 未检测到 C/OpenSSL/protobuf 构建依赖或 git（Rust 链接、依赖 build script 与自进化仓库需要），尝试自动安装..."
    if command -v apt-get >/dev/null 2>&1; then
        ensure_apt_mirror
        $SUDO apt-get update -qq && $SUDO apt-get install -y build-essential git pkg-config libssl-dev protobuf-compiler
    elif command -v dnf >/dev/null 2>&1; then
        $SUDO dnf install -y gcc gcc-c++ make git pkgconf-pkg-config openssl-devel protobuf-compiler
    elif command -v yum >/dev/null 2>&1; then
        $SUDO yum install -y gcc gcc-c++ make git pkgconfig openssl-devel protobuf-compiler
    elif command -v apk >/dev/null 2>&1; then
        $SUDO apk add build-base git pkgconf openssl-dev protobuf
    else
        echo "[bootstrap] 不认识的包管理器，请手动安装 gcc、pkg-config、OpenSSL 头文件与 protoc 后重试" >&2
        exit 1
    fi
}

# ---------- 预编译静态引导器（默认路径） ----------
# 下载 release 附件里的 musl 静态二进制（内嵌全部部署资产，无需源码/Rust），
# sha256 校验通过后直接 exec，成功不返回。任何失败返回非零，由调用方回退到
# 源码构建路径（fetch_source → cargo build），两条路径互不影响。
fetch_prebuilt_bootstrap() {
    case "$(uname -m)" in
        x86_64|aarch64) arch="$(uname -m)" ;;
        *) echo "[bootstrap] 预编译引导器无 $(uname -m) 架构产物，回退源码构建" >&2; return 1 ;;
    esac
    # 最新 release 标签与下载基址：CN 先 Gitee 后 GitHub，海外反之
    if [ "$CN_MIRROR" = "1" ]; then
        api_candidates="https://gitee.com/api/v5/repos/hcipengm/cogneva/releases/latest https://api.github.com/repos/hcipengm/cogneva/releases/latest"
        dl_primary="https://gitee.com/hcipengm/cogneva/releases/download"
        dl_secondary="https://github.com/hcipengm/cogneva/releases/download"
    else
        api_candidates="https://api.github.com/repos/hcipengm/cogneva/releases/latest https://gitee.com/api/v5/repos/hcipengm/cogneva/releases/latest"
        dl_primary="https://github.com/hcipengm/cogneva/releases/download"
        dl_secondary="https://gitee.com/hcipengm/cogneva/releases/download"
    fi
    tag=""
    for api in $api_candidates; do
        tag=$(curl --proto '=https' --tlsv1.2 -fsSL -m 10 "$api" 2>/dev/null \
            | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' \
            | head -n1)
        [ -n "$tag" ] && break
    done
    if [ -z "$tag" ]; then
        echo "[bootstrap] 未能获取最新 release 标签（release 未发布或网络不可达），回退源码构建" >&2
        return 1
    fi
    name="cogneva-bootstrap-${tag}-linux-${arch}"
    bindir="$DEFAULT_HOME/bin"
    binpath="$bindir/$name"
    mkdir -p "$bindir"
    if [ ! -x "$binpath" ]; then
        tmp="$(mktemp -d)"
        ok=0
        for base in "$dl_primary" "$dl_secondary"; do
            echo "[bootstrap] 下载预编译引导器 $name: $base/$tag/$name"
            if curl --proto '=https' --tlsv1.2 -fsSL -m 300 --retry 2 \
                    -o "$tmp/$name" "$base/$tag/$name" \
                && curl --proto '=https' --tlsv1.2 -fsSL -m 30 \
                    -o "$tmp/$name.sha256" "$base/$tag/$name.sha256"; then
                if (cd "$tmp" && sha256sum -c "$name.sha256" >/dev/null 2>&1); then
                    mv "$tmp/$name" "$binpath"
                    chmod 0755 "$binpath"
                    ok=1
                    break
                fi
                echo "[bootstrap] sha256 校验失败，换下一个来源" >&2
            else
                echo "[bootstrap] 下载失败，换下一个来源: $base/$tag/$name" >&2
            fi
        done
        rm -rf "$tmp"
        [ "$ok" = "1" ] || return 1
    fi
    echo "[bootstrap] 使用预编译静态引导器 $tag（$arch），移交控制权..."
    # 不 export COGNEVA_REPO_ROOT：二进制解包内嵌资产自取自用
    export COGNEVA_CN_MIRROR="$CN_MIRROR"
    run_launcher "$binpath"
}

# ---------- macOS：Lima 虚拟机提供 Linux 运行层 ----------
# K3s 不能原生运行于 macOS；Lima（CNCF 项目）是最小 Linux VM 方案。
# 所有依赖都装在 VM 内，宿主只需 limactl。

ensure_lima() {
    if command -v limactl >/dev/null 2>&1; then
        echo "[bootstrap] Lima 已安装: $(limactl --version 2>/dev/null | head -1)"
        return
    fi
    if ! command -v brew >/dev/null 2>&1; then
        echo "[bootstrap] macOS 需要 Lima 虚拟机，安装 Lima 需要 Homebrew：" >&2
        echo '  /bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)"' >&2
        echo "  （国内可用 TUNA 镜像安装 Homebrew: https://mirrors.tuna.tsinghua.edu.cn/help/homebrew/）" >&2
        exit 1
    fi
    echo "[bootstrap] 安装 Lima（brew install lima）..."
    if [ "$CN_MIRROR" = "1" ]; then
        # brew bottle 候选：TUNA → USTC → 阿里云
        bottle=$(pick_first_ok \
            "https://mirrors.tuna.tsinghua.edu.cn/homebrew-bottles/api/formula.json" \
            "https://mirrors.ustc.edu.cn/homebrew-bottles/api/formula.json" \
            "https://mirrors.aliyun.com/homebrew/homebrew-bottles/api/formula.json")
        bottle="${bottle%/api/formula.json}"
        export HOMEBREW_BOTTLE_DOMAIN="$bottle"
        export HOMEBREW_API_DOMAIN="$bottle/api"
        echo "[bootstrap] Homebrew bottle 镜像: $bottle"
    fi
    brew install lima
}

write_lima_config() {
    LIMA_CFG="$DEFAULT_HOME/lima-cogneva.yaml"
    mkdir -p "$DEFAULT_HOME"
    # 镜像文件名用 amd64/arm64，lima arch 字段用 x86_64/aarch64
    case "$(uname -m)" in
        arm64)  img_name_arch="arm64"; lima_arch="aarch64" ;;
        *)      img_name_arch="amd64"; lima_arch="x86_64" ;;
    esac
    # 资源：默认 2 核 / 4GiB，小内存 Mac 收敛
    host_cpus="$(sysctl -n hw.ncpu 2>/dev/null || echo 4)"
    host_mem_bytes="$(sysctl -n hw.memsize 2>/dev/null || echo 8589934592)"
    cpus=2
    [ "$host_cpus" -lt 4 ] && cpus=1
    mem_gib=4
    [ $((host_mem_bytes / 1073741824)) -lt 8 ] && mem_gib=2
    if [ "$CN_MIRROR" = "1" ]; then
        # ubuntu cloudimg 国内候选只有 USTC 收录完整目录（TUNA/阿里无此路径）；
        # 不可达时回退官方站（直连慢但可用）。img 文件数百 MB，探测用 Range 取 1 字节
        img_name="ubuntu-24.04-server-cloudimg-$img_name_arch.img"
        img_base=""
        for base in "https://mirrors.ustc.edu.cn/ubuntu-cloud-images/releases/24.04/release" \
                    "https://cloud-images.ubuntu.com/releases/24.04/release"; do
            if curl --proto '=https' --tlsv1.2 -fsSL -m 8 -r 0-0 -o /dev/null "$base/$img_name" 2>/dev/null; then
                img_base="$base"
                break
            fi
            echo "[bootstrap] cloudimg 镜像不可达，换下一个: $base" >&2
        done
        [ -z "$img_base" ] && img_base="https://mirrors.ustc.edu.cn/ubuntu-cloud-images/releases/24.04/release"
    else
        img_base="https://cloud-images.ubuntu.com/releases/24.04/release"
    fi
    cat > "$LIMA_CFG" <<EOF
# Cogneva Linux 运行层（bootstrap.sh 生成；VM 已存在时本文件改动不生效，
# 需 limactl delete cogneva 后重跑才会按新配置重建）
images:
  - location: "$img_base/ubuntu-24.04-server-cloudimg-$img_name_arch.img"
    arch: "$lima_arch"
cpus: $cpus
memory: "${mem_gib}GiB"
disk: "60GiB"
containerd:
  system: false
  user: false
mounts:
  - location: "~"
    writable: false
portForwards:
  - guestIP: "0.0.0.0"
    guestPort: 8080
    hostIP: "127.0.0.1"
    hostPort: 8080
EOF
    echo "[bootstrap] Lima 配置: $LIMA_CFG（$cpus 核 / ${mem_gib}GiB / 60GiB 磁盘）"
}

start_lima_vm() {
    if limactl list -q 2>/dev/null | grep -qx "cogneva"; then
        if [ "$(limactl list 2>/dev/null | awk '$1=="cogneva" {print $2}')" = "Running" ]; then
            echo "[bootstrap] Lima VM 'cogneva' 已在运行，复用"
            return
        fi
        echo "[bootstrap] 启动已存在的 Lima VM 'cogneva'..."
        limactl start cogneva
        return
    fi
    echo "[bootstrap] 创建 Lima VM 'cogneva'（首次需下载 Ubuntu 镜像，约数百 MB）..."
    limactl start --name=cogneva "$LIMA_CFG"
}

macos_bootstrap() {
    echo "[bootstrap] 检测到 macOS：K3s 需 Linux 内核，将使用 Lima 虚拟机作为运行层（依赖全部装在 VM 内）..."
    detect_restricted_net
    ensure_lima
    write_lima_config
    start_lima_vm
    if [ "$CN_MIRROR" = "1" ]; then
        entry="$ENTRY_CMD_CN"
    else
        entry="$ENTRY_CMD_INTL"
    fi
    echo "[bootstrap] 在 VM 内执行与 Linux 完全相同的一键命令，COGNEVA_CN_MIRROR=$CN_MIRROR 已透传..."
    # 入口命令自己会在取不到脚本时报错退出；这里再核一次 rc——不核就等于把「VM 内
    # 什么都没装」读成「完成」，还会接着打开一个指向空服务的浏览器。
    # shellcheck disable=SC2086
    if ! limactl shell cogneva -- sh -c "COGNEVA_CN_MIRROR=$CN_MIRROR $entry"; then
        echo "[bootstrap] VM 内引导未完成（原因见上面的输出），宿主侧没有做任何改动。" >&2
        exit 1
    fi
    echo ""
    echo "[bootstrap] 完成！Cogneva 已在 VM 内运行，WebUI 经端口转发暴露到本机："
    echo "  http://localhost:8080"
    echo "常用命令: limactl shell cogneva（进 VM）| limactl stop cogneva | limactl delete cogneva（还原）"
    if command -v open >/dev/null 2>&1; then
        open http://localhost:8080 2>/dev/null || true
    fi
}

usage() {
    cat <<'EOF'
Cogneva 元启动入口（Shell 层：取引导器并移交控制权）

用法:
    curl -fsSL <地址>/bootstrap.sh | sh

本脚本不接受参数，安装参数一律经环境变量传入；不认识的参数一律拒绝执行。
（管道方式下要传参得写成 `sh -s -- <参数>`，参数才会到本脚本。）

    COGNEVA_CN_MIRROR=1              强制国内镜像路径（0 强制海外），缺省自动探测
    COGNEVA_HOME=<目录>              安装目录，缺省 ~/.cogneva
    COGNEVA_BOOTSTRAP_FROM_SOURCE=1  强制源码构建引导器（离线介质 / 本地改动调试）
    COGNEVA_BOOTSTRAP_NONINTERACTIVE=1   全程不提问（无人值守）
    COGNEVA_BOOTSTRAP_STANDALONE=1   不发现/加入已有集群，直接安装独立新集群（空白机恢复用）
    COGNEVA_REPO_ROOT=<目录>         引导器使用的部署资产目录

引导器（cogneva-bootstrap）自身的选项见 `cogneva-bootstrap --help`。
EOF
}

# 参数在入口处就结算：本脚本会把宿主机改成另一个状态（装集群、写
# /var/lib/cogneva-data、装宿主工具），静默吞掉一个参数等于让调用方以为它
# 生效了——安装照样成功，错的是配置而不是结果，事后无从发现。所以不认识的
# 参数只能拒绝，而不是丢给下一环去丢。
settle_args() {
    for arg in "$@"; do
        case "$arg" in
            -h|--help)
                usage
                exit 0
                ;;
            -V|--version)
                echo "[bootstrap] 本入口脚本无版本号：引导器版本在安装时按最新 release 选定。" >&2
                echo "  安装后可运行 cogneva-bootstrap --version 查看实际版本。" >&2
                exit 2
                ;;
            *)
                echo "[bootstrap] 无法识别的参数: $arg" >&2
                usage >&2
                exit 2
                ;;
        esac
    done
}

main() {
    settle_args "$@"
    detect_os
    case "$BOOTSTRAP_OS" in
        darwin)
            macos_bootstrap
            return
            ;;
        linux)
            ;;
        *)
            echo "[bootstrap] 未支持的操作系统: $(uname -s)" >&2
            echo "  Windows 请用管理员 PowerShell 运行:" >&2
            echo "  iwr -useb https://raw.githubusercontent.com/hcipengm/cogneva/main/bootstrap.ps1 | iex" >&2
            exit 1
            ;;
    esac
    detect_restricted_net
    # 权限在此结算：后面每一步都要写系统目录，越早失败越省事，报错也才指得准。
    ensure_privileges
    # 默认路径：预编译静态二进制（下载 → 校验 → 运行，无需源码与 Rust）；
    # 失败自动回退源码构建路径（取码 → 装 Rust → cargo build）。
    # COGNEVA_BOOTSTRAP_FROM_SOURCE=1 强制源码构建（离线介质 / 本地改动调试）。
    # 参数已由 settle_args 结算，两条路径都不再透传任何参数。
    if [ -z "${COGNEVA_BOOTSTRAP_FROM_SOURCE:-}" ] && fetch_prebuilt_bootstrap; then
        exit 0
    fi
    echo "[bootstrap] 预编译引导器不可用，回退源码构建路径..."
    fetch_source
    ensure_rust
    ensure_cc
    ensure_cargo_mirror
    build_bootstrap
    echo "[bootstrap] 启动 Rust 引导器，移交控制权..."
    export COGNEVA_REPO_ROOT="$REPO_ROOT"
    export COGNEVA_CN_MIRROR="$CN_MIRROR"
    run_launcher "$REPO_ROOT/target/release/cogneva-bootstrap"
}

# 测试钩子：置位时只加载函数定义、不执行安装（deploy/scripts/tests/ 下的
# 判据测试靠它 source 本文件）。
if [ -z "${COGNEVA_BOOTSTRAP_SOURCE_ONLY:-}" ]; then
    main "$@"
fi
