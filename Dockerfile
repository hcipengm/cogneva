# Multi-stage build for Cogneva (Rust)
# Compatible with Docker, buildah, podman, and containerd (K3s)

# 受限网络（CN）构建参数，默认空 = 官方源；引导器在 CN_MIRROR 模式下传入 TUNA 镜像。
# RUST_TOOLCHAIN：官方源按版本钉死；TUNA 不镜像按版本 channel（仅 stable/beta/nightly），
# CN 模式必须传 stable。
ARG RUST_TOOLCHAIN="1.95.0"
ARG RUSTUP_DIST_SERVER=""
ARG RUSTUP_UPDATE_ROOT=""
ARG RUSTUP_INIT_URL="https://sh.rustup.rs"
ARG CARGO_REGISTRY_SPARSE=""
# CN 模式传镜像主机（如 mirrors.tuna.tsinghua.edu.cn），替换 debian/ubuntu 官方源
ARG APT_MIRROR_HOST=""
# 低内存机器（如 2-4G 空白机）限制 cargo 并行度防 OOM；"default" = 按核数自动
#（不能放空字符串，cargo 会解析报错）
ARG CARGO_BUILD_JOBS="default"
# 版本与来源：由构建脚本从 Cargo.toml / git 注入，写进二进制与镜像 LABEL，
# 让线上镜像能回答"我是哪个版本、哪个 commit"，不依赖浮动 tag :local 追溯。
ARG VERSION=""
ARG GIT_REVISION=""
# The derived label (git describe semantics): declared version plus commits since
# that release plus the rev. The source tree has no .git inside the container, so
# like GIT_REVISION this can only be injected by the builder.
ARG VERSION_ID=""

# ------------------------------------------------------------------------------
# Stage 1: Build
# ------------------------------------------------------------------------------
# 基底必须 ubuntu 24.04（glibc 2.39），不能用 debian bookworm（glibc 2.36）：
# fastembed/ort 下载的 ONNX Runtime 预编译库引用 __isoc23_*（glibc 2.38+）符号，
# bookworm 上最终链接必挂（undefined symbol: __isoc23_strtoll）。
FROM ubuntu:24.04 AS builder

ARG RUST_TOOLCHAIN
ARG RUSTUP_DIST_SERVER
ARG RUSTUP_UPDATE_ROOT
ARG RUSTUP_INIT_URL
ARG CARGO_REGISTRY_SPARSE
ARG APT_MIRROR_HOST
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH

WORKDIR /build

# 受限网络：ubuntu 源替换为镜像主机（deb822 与旧格式都覆盖）
RUN if [ -n "$APT_MIRROR_HOST" ]; then \
    sed -i "s|archive.ubuntu.com|$APT_MIRROR_HOST|g; s|security.ubuntu.com|$APT_MIRROR_HOST|g" \
    /etc/apt/sources.list /etc/apt/sources.list.d/*.sources 2>/dev/null || true; \
    fi

# Install build dependencies (libssl-dev for rustls-tls, pkg-config for sqlx,
# protobuf-compiler for etcd-client, build-essential 提供 cc/g++/libstdc++.so
# —— ort 的 ONNX Runtime C++ 库最终链接需要）
RUN apt-get update && apt-get install -y --no-install-recommends \
    build-essential \
    pkg-config \
    libssl-dev \
    ca-certificates \
    curl \
    protobuf-compiler \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /usr/local/cargo /usr/local/rustup /build/target

# Install the Rust toolchain via rustup (ubuntu 基底不自带 Rust)。
# Cargo.lock contains crates requiring 1.91+, 按 RUST_TOOLCHAIN 钉版本。
# 注意 TUNA 不托管 rustup-init.sh 脚本（404），CN 模式直接拉
# $RUSTUP_UPDATE_ROOT/dist/<arch>-unknown-linux-gnu/rustup-init 二进制。
RUN if [ ! -x /usr/local/cargo/bin/rustup ]; then \
    if [ -n "$RUSTUP_DIST_SERVER" ]; then \
    export RUSTUP_DIST_SERVER RUSTUP_UPDATE_ROOT; \
    arch=$(uname -m); \
    curl --proto '=https' --tlsv1.2 -fsSL "$RUSTUP_UPDATE_ROOT/dist/$arch-unknown-linux-gnu/rustup-init" -o /tmp/rustup-init && \
    chmod +x /tmp/rustup-init && /tmp/rustup-init -y --default-toolchain none; \
    else \
    curl --proto '=https' --tlsv1.2 -sSf "$RUSTUP_INIT_URL" | sh -s -- -y --default-toolchain none; \
    fi; \
    fi && \
    /usr/local/cargo/bin/rustup toolchain install "$RUST_TOOLCHAIN" && \
    /usr/local/cargo/bin/rustup default "$RUST_TOOLCHAIN"

# 受限网络：crates 走 sparse 镜像。注意 TUNA 的 crates 镜像只镜像索引、
# crate 文件回源 static.crates.io（其 config.json 的 dl 字段），国内必挂；
# 必须用 rsproxy（字节 CDN）或 USTC 这类索引+文件都自托管的镜像。
# multiplexing=false 强制 HTTP/1.1，规避 HTTP/2 被中间设备干扰（PROTOCOL_ERROR 重置）
RUN if [ -n "$CARGO_REGISTRY_SPARSE" ] && [ ! -s /usr/local/cargo/config.toml ]; then \
    mkdir -p /usr/local/cargo && \
    printf '[source.crates-io]\nreplace-with = "mirror"\n[source.mirror]\nregistry = "sparse+%s"\n\n[http]\nmultiplexing = false\n\n[net]\nretry = 10\n' "$CARGO_REGISTRY_SPARSE" > /usr/local/cargo/config.toml; \
    fi

# Copy workspace manifest files first for dependency caching.
# 工作区全部 27 个成员的 Cargo.toml 都必须齐全，缺任何一个 workspace 解析直接失败
#（曾经只复制 14 个，导致下面的依赖预热层秒挂、缓存从未生效）。
COPY Cargo.toml ./
COPY Cargo.lock ./
COPY crates/cog-core/Cargo.toml crates/cog-core/
COPY crates/cog-storage/Cargo.toml crates/cog-storage/
COPY crates/cog-llm/Cargo.toml crates/cog-llm/
COPY crates/cog-agent/Cargo.toml crates/cog-agent/
COPY crates/cog-collaboration/Cargo.toml crates/cog-collaboration/
COPY crates/cog-orchestrator/Cargo.toml crates/cog-orchestrator/
COPY crates/cogneva/Cargo.toml crates/cogneva/
COPY crates/cog-auth/Cargo.toml crates/cog-auth/
COPY crates/cog-quota/Cargo.toml crates/cog-quota/
COPY crates/cog-wiki/Cargo.toml crates/cog-wiki/
COPY crates/cog-observability/Cargo.toml crates/cog-observability/
COPY crates/cog-memory/Cargo.toml crates/cog-memory/
COPY crates/cog-reflection/Cargo.toml crates/cog-reflection/
COPY crates/cog-prompt/Cargo.toml crates/cog-prompt/
COPY crates/cog-eval/Cargo.toml crates/cog-eval/
COPY crates/cog-guardrail/Cargo.toml crates/cog-guardrail/
COPY crates/cog-protocol/Cargo.toml crates/cog-protocol/
COPY crates/cog-stream/Cargo.toml crates/cog-stream/
COPY crates/cog-net/Cargo.toml crates/cog-net/
COPY crates/cog-notification/Cargo.toml crates/cog-notification/
COPY crates/cog-extension/Cargo.toml crates/cog-extension/
COPY crates/cog-skill/Cargo.toml crates/cog-skill/
COPY crates/cog-gateway/Cargo.toml crates/cog-gateway/
COPY crates/cog-supervisor/Cargo.toml crates/cog-supervisor/
COPY crates/cog-github/Cargo.toml crates/cog-github/
COPY crates/bootstrap/Cargo.toml crates/bootstrap/
COPY crates/cog-test-support/Cargo.toml crates/cog-test-support/

# Create dummy sources so the dependency warm-up layer compiles.
# lib 型 crate 必须补空 lib.rs；Cargo.toml 里显式声明的 target
#（cog-storage 的 cog-migrate bin、cog-collaboration 的 pge_cycle bench）也要补占位文件。
RUN for crate in cog-core cog-storage cog-llm cog-agent cog-collaboration cog-orchestrator \
    cogneva cog-auth cog-quota cog-wiki cog-observability cog-memory cog-reflection cog-prompt \
    cog-eval cog-guardrail cog-protocol cog-stream cog-net cog-notification cog-extension \
    cog-skill cog-gateway cog-supervisor cog-github bootstrap cog-test-support; do \
    mkdir -p crates/$crate/src && \
    echo '' > crates/$crate/src/lib.rs && \
    echo 'fn main() {}' > crates/$crate/src/main.rs; \
    done && \
    mkdir -p crates/cog-storage/src/migrate crates/cog-collaboration/benches && \
    echo 'fn main() {}' > crates/cog-storage/src/migrate/main.rs && \
    echo 'fn main() {}' > crates/cog-collaboration/benches/pge_cycle.rs

# The build width belongs to the dependency/compile layers only; keeping it out
# of the early ENV means apt/rustup layers stay cached when the selected node's
# measured budget changes.
ARG CARGO_BUILD_JOBS
ENV CARGO_BUILD_JOBS=${CARGO_BUILD_JOBS}
# Build and cache all third-party dependencies (strict: 失败必须暴露，不允许静默退化为无缓存)。
# fetch 单独加 shell 重试：镜像偶发单 crate 失败时，重试在同一层内进行、
# 已下载的 registry 缓存不会丢（层失败被 buildah 整体丢弃的教训）。
RUN ok=0; for i in $(seq 1 10); do cargo fetch --locked && { ok=1; break; }; \
    echo "[fetch] 重试 $i/10"; sleep 5; done; \
    [ "$ok" = "1" ] && cargo build --release --locked --bin cogneva

# Copy actual source code
COPY crates/ ./crates/
# 元启动 bootstrap.sh 在编译期内嵌进 cog-core（共享入口），构建上下文必须带上它。
COPY bootstrap.sh ./bootstrap.sh

# 编译期被 include_str! 嵌入的固定输入：配置正文、prompt 源、init-secrets 脚本。
# 少了这些行，从构建上下文出发的编译会直接失败；哪些文件必须在这里，由
# deploy/scripts/check-docker-context.sh 判。
COPY config ./config
COPY prompts ./prompts
COPY deploy/scripts/init-secrets.sh ./deploy/scripts/init-secrets.sh

# Touch source files to invalidate cached object files only
RUN touch crates/*/src/lib.rs crates/*/src/main.rs 2>/dev/null || true

# Revision and version id change every rollout; inject them only here so the
# dependency warm-up layer stays reusable across revisions.
ARG GIT_REVISION
ARG VERSION_ID
ENV COGNEVA_GIT_REVISION=${GIT_REVISION} \
    COGNEVA_VERSION_ID=${VERSION_ID}
# Build the release binary
RUN cargo build --release --locked --bin cogneva

# Strip the binary to reduce size
RUN strip target/release/cogneva
# The site source build bind-mounts the node's cargo target at /build/target.
# A bind mount is not part of this stage's layer, so stage the stripped binary
# outside /build/target for the runtime stage's COPY --from=builder.
RUN install -m 0755 target/release/cogneva /cogneva

# ------------------------------------------------------------------------------
# Stage 1b: 钉版本的 helm
# ------------------------------------------------------------------------------
# 运行镜像要自带一把 helm：部署器读 `deploy/rendered/<profile>` 时，那个 rev 下
# 没有可读的字节，它用**目标 rev 自己的**渲染器现场生成，而渲染器要 helm。运行期
# 下载会让「滚动一拍」取决于出站网络，所以构建期就装好。
#
# 版本从引导器的源码读，不由入口传：HELM_VERSION 只在
# crates/bootstrap/src/main.rs 里声明一次（宿主上的引导器装的就是那个版本），
# 不同 helm 版本渲染块标量的尾随空白不同，两处版本漂移会让现场渲出的字节和
# 构建期内嵌的那份对不上。单独一层、只依赖那一个文件：改其它源码不重下 helm。
FROM ubuntu:24.04 AS helm
ARG APT_MIRROR_HOST
RUN if [ -n "$APT_MIRROR_HOST" ]; then \
    sed -i "s|archive.ubuntu.com|$APT_MIRROR_HOST|g; s|security.ubuntu.com|$APT_MIRROR_HOST|g" \
    /etc/apt/sources.list /etc/apt/sources.list.d/*.sources 2>/dev/null || true; \
    fi; \
    sed -i 's/^Components: main.*/Components: main restricted universe multiverse/' \
    /etc/apt/sources.list.d/*.sources 2>/dev/null || true
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    curl \
    && rm -rf /var/lib/apt/lists/*
COPY crates/bootstrap/src/main.rs /tmp/helm-version.rs
RUN HELM_VERSION="$(sed -n 's/^const HELM_VERSION: &str = "\([^"]*\)";$/\1/p' /tmp/helm-version.rs)"; \
    rm -f /tmp/helm-version.rs; \
    [ -n "$HELM_VERSION" ] || { echo "未从 crates/bootstrap/src/main.rs 读到 HELM_VERSION" >&2; exit 1; }; \
    case "$(uname -m)" in \
        x86_64) arch=amd64 ;; \
        aarch64) arch=arm64 ;; \
        *) echo "helm 自动安装不支持架构 $(uname -m)" >&2; exit 1 ;; \
    esac; \
    ok=0; \
    for base in https://mirrors.huaweicloud.com/helm https://get.helm.sh; do \
        curl -fsSL "$base/$HELM_VERSION/helm-$HELM_VERSION-linux-$arch.tar.gz" -o /tmp/helm.tgz \
            && { ok=1; break; }; \
    done; \
    [ "$ok" = 1 ] || { echo "取不到 helm $HELM_VERSION" >&2; exit 1; }; \
    tar -xzf /tmp/helm.tgz -C /tmp; \
    install -m 0755 "/tmp/linux-$arch/helm" /usr/local/bin/helm; \
    rm -rf /tmp/helm.tgz "/tmp/linux-$arch"

# ------------------------------------------------------------------------------
# Stage 1c: WebUI 构建（干净克隆也能产出 dist，不依赖本机预构建）
# ------------------------------------------------------------------------------
FROM node:22-slim AS webbuilder

# 受限网络：npm  registry 镜像（如 https://registry.npmmirror.com）
ARG NPM_REGISTRY=""

WORKDIR /web

COPY web/package.json web/package-lock.json ./
# node:22-slim 自带 npm 版本有 "Exit handler never called!" bug（npm/cli 已知
# 问题，CI 容器内稳定复现），先升级 npm 再 ci。
# 重试与退避是给「包源在公网上」这一事实写的：ECONNRESET 在镜像站上不是罕见事件，
# 而一次 25 分钟的镜像构建走到这里才断，重来的是整段。npm 对注册表请求的默认重试
# 只有两次，且对连接被重置不够。--prefer-offline 让同一台构建机上的 npm 缓存先被用。
RUN if [ -n "$NPM_REGISTRY" ]; then npm config set registry "$NPM_REGISTRY"; fi && \
    npm install -g npm@latest --fetch-retries=5 --fetch-retry-mintimeout=2000 --fetch-retry-maxtimeout=30000 && \
    npm ci --fetch-retries=5 --fetch-retry-mintimeout=2000 --fetch-retry-maxtimeout=30000 --prefer-offline

COPY web/ ./
RUN npm run build

# ------------------------------------------------------------------------------
# Stage 2: Runtime
# ------------------------------------------------------------------------------
FROM ubuntu:24.04

ARG APT_MIRROR_HOST

# 受限网络：ubuntu 源替换为镜像主机；buildah 在 universe 源，官方基础镜像
# 可能只启用 main/restricted，显式补齐组件列表
RUN if [ -n "$APT_MIRROR_HOST" ]; then \
    sed -i "s|archive.ubuntu.com|$APT_MIRROR_HOST|g; s|security.ubuntu.com|$APT_MIRROR_HOST|g" \
    /etc/apt/sources.list /etc/apt/sources.list.d/*.sources 2>/dev/null || true; \
    fi; \
    sed -i 's/^Components: main.*/Components: main restricted universe multiverse/' \
    /etc/apt/sources.list.d/*.sources 2>/dev/null || true

# Install runtime dependencies (ca-certificates for TLS, libssl3 for rustls)
# and Rust toolchain so the self-evolution worker can build patches inside K3s.
# libstdc++6：ONNX Runtime（fastembed/ort）动态链接依赖
# buildah：自进化 publisher 打金丝雀 overlay 镜像并 push 到集群内 registry
# （仅特权进化 Pod 用；主应用 Pod 非特权，装了也无法使用）
# pkg-config + libssl-dev：沙盒内 cargo build 编译 openssl-sys 时 build script
# 靠 pkg-config 找 OpenSSL 头文件与链接符号，只有 libssl3 运行库必挂。
# protobuf-compiler：etcd-client 的 build.rs 用 tonic-build 编译 .proto，
# 容器内必须有 protoc 可执行文件。
# crun：buildah run 在沙盒内执行叠层校验命令（如 --version）所需的 OCI
# 运行时；--no-install-recommends 不会随 buildah 装它，build/copy/push
# 不需要运行时所以缺它一直没暴露，到 buildah run 才报 "exec: no command"。
# shellcheck：变更验证里的「入口脚本」一格（deploy/scripts/check-entry-scripts.sh）
# 就是全树 *.sh 的 shellcheck，而门禁判的是「跑不了」还是「跑了且红」——没有它，
# 这一格在沙箱里恒为 exit 2，一段脚本都没扫过。CI 那侧由 ubuntu-latest 的 apt
# 装同一个版本（24.04 上是 0.9.0），两边手上有的是同一把尺子。
# postgresql-client：备份 CronJob 的 pg-basebackup-ship 用它跑 pg_basebackup，
# 拿每日物理基线；与 Patroni 镜像里的同一份客户端工具对齐主版本。
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates \
    libssl3 \
    libssl-dev \
    libstdc++6 \
    curl \
    build-essential \
    pkg-config \
    protobuf-compiler \
    crun \
    git \
    openssh-client \
    python3 \
    python3-yaml \
    buildah \
    shellcheck \
    postgresql-client \
    && rm -rf /var/lib/apt/lists/*

# helm 在独立的构建阶段装好（版本读自引导器源码，只依赖那一个文件），这里只把
# 二进制带进最终镜像：运行镜像自带与构建期内嵌产物同一版的 helm，宿主既不需要
# 装 helm，也不能用宿主那份把它盖掉。
COPY --from=helm /usr/local/bin/helm /usr/local/bin/helm

# Install rustup/stable toolchain. 这一把与上面钉住的 RUST_TOOLCHAIN 无关、有意不同：
# 它既给自进化 worker 在运行期编译系统写给自己、之后要落地的变更，也**就是部署器
# 编译主线二进制的那把**——`mainline_deployer` 在同一个镜像的 Pod 里跑 `cargo build
# --release`，不传工具链覆盖，所以「跑着的那个二进制是谁编的」读运行 Pod 里的
# `rustc -V` 就是它，而不是本文件构建段那把（构建段只产底座镜像自己的二进制）。
# 它跟 stable 通道（最新）⇒ RUST_TOOLCHAIN 这句声明**不覆盖**它：别把「Dockerfile
# 钉了版本」读成「这个镜像里的编译器是钉住的」。
ENV RUSTUP_HOME=/usr/local/rustup \
    CARGO_HOME=/usr/local/cargo \
    PATH=/usr/local/cargo/bin:$PATH
ARG RUSTUP_DIST_SERVER
ARG RUSTUP_UPDATE_ROOT
ARG RUSTUP_INIT_URL
# CN 模式同上：TUNA 无 rustup-init.sh 脚本，直接拉 rustup-init 二进制
RUN if [ -n "$RUSTUP_DIST_SERVER" ]; then \
    export RUSTUP_DIST_SERVER RUSTUP_UPDATE_ROOT; \
    arch=$(uname -m); \
    curl --proto '=https' --tlsv1.2 -fsSL "$RUSTUP_UPDATE_ROOT/dist/$arch-unknown-linux-gnu/rustup-init" -o /tmp/rustup-init && \
    chmod +x /tmp/rustup-init && /tmp/rustup-init -y --default-toolchain stable; \
    else \
    curl --proto '=https' --tlsv1.2 -sSf "$RUSTUP_INIT_URL" | sh -s -- -y --default-toolchain stable; \
    fi && \
    /usr/local/cargo/bin/rustup component add rustfmt clippy

# 工具链来源在**运行期**也要读得到：变更验证在判格式化之前跑一趟
# `rustup update stable`（`change_pipeline` 的 `BUILTIN_FMT_REFRESH`），为的是让改写
# 这笔改动的那把 rustfmt 与 CI 判它的那把是同一次发布——镜像只在有变更落地时才重建，
# stable 一发布，镜像里的判据就落后，而形成那条环：判据旧 ⇒ 每笔红 ⇒ 没有落地 ⇒
# 没有重建。构建期那一把 `export` 出不了 RUN，所以这里写进 ENV；没给镜像源时回落到
# 官方源，空串会让 rustup 拼出一个空 URL。
ENV RUSTUP_DIST_SERVER=${RUSTUP_DIST_SERVER:-https://static.rust-lang.org} \
    RUSTUP_UPDATE_ROOT=${RUSTUP_UPDATE_ROOT:-https://static.rust-lang.org/rustup}

# 受限网络：运行时镜像里的自进化/主线跟踪构建也要走 sparse 镜像。
# builder 阶段写的 /usr/local/cargo/config.toml 不跨阶段，这里必须重写一份，
# 否则沙盒内 cargo 直连 crates.io，家庭网络上索引拉取慢到构建超时。
ARG CARGO_REGISTRY_SPARSE
RUN if [ -n "$CARGO_REGISTRY_SPARSE" ] && [ ! -s /usr/local/cargo/config.toml ]; then \
    mkdir -p /usr/local/cargo && \
    printf '[source.crates-io]\nreplace-with = "mirror"\n[source.mirror]\nregistry = "sparse+%s"\n\n[http]\nmultiplexing = false\n\n[net]\nretry = 10\n' "$CARGO_REGISTRY_SPARSE" > /usr/local/cargo/config.toml; \
    fi

# Create FHS directory structure
RUN mkdir -p /opt/cogneva /var/lib/cogneva-data /etc/cogneva /run/cogneva

# Create non-root user (overridden to root in evolution mode for build tooling)
RUN groupadd -r cogneva -g 1001 && \
    useradd -r -g cogneva -u 1001 -d /opt/cogneva -s /sbin/nologin cogneva

# Copy the built binary
COPY --from=builder /cogneva /opt/cogneva/cogneva

# Copy SQL migrations so the storage plugin can apply them at runtime
COPY --from=builder /build/crates/cog-storage/migrations /opt/cogneva/crates/cog-storage/migrations

# WebUI 静态资源（网关同源直接服务，浏览器打开即用）
COPY --from=webbuilder /web/dist /opt/cogneva/web

# 前端工具链：沙盒执行器要判 `web/src/**` 的变更，判它的就是前端构建
# （`deploy/scripts/web-build.sh`：装依赖、类型检查、打包）。容器里没有 node 时
# 那条命令启动不起来——这一族因此没有可执行的准入条件，只能整族拒收，而「拒收
# 一条本来编得过的变更」与「放行一条编不过的变更」一样贵，都是白跑一轮。
#
# 从**已经装着这份工具链的那一段**拷过来，而不是另装一遍：这样沙盒里判它的 node
# 与镜像里编它的 node 是同一个版本，钉版本的地方也只有一个（上面那个 `FROM
# node:22-slim`）。npm 同理——那一段先 `npm install -g npm@latest` 再 `npm ci`，
# 为的是避开 slim 镜像自带 npm 的 "Exit handler never called!"，这里拷到的就是
# 升过级的那一份。
COPY --from=webbuilder /usr/local/bin/node /usr/local/bin/node
COPY --from=webbuilder /usr/local/lib/node_modules /usr/local/lib/node_modules
RUN ln -sf ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm && \
    ln -sf ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx && \
    node --version && npm --version

# 执行器表的三行样例（planner/generator/evaluator）。表可以为空——空表时目标照常分解，
# 只是 planner 点不到已登记的种类，且这几类手不再声明自己的工具边界（不声明＝拿整个注册表），
# 所以镜像是带着样例发的，不是带着必需品。运维可以删、可以改、可以加自己的行。
COPY skills /opt/cogneva/skills

# Set ownership
RUN chown -R cogneva:cogneva /opt/cogneva /var/lib/cogneva-data /etc/cogneva && \
    chmod +x /opt/cogneva/cogneva

# Revision/version metadata changes every rollout; declare it below the
# install and copy layers so those stay cached across revisions.
ARG VERSION
ARG GIT_REVISION
LABEL org.opencontainers.image.title="cogneva" \
      org.opencontainers.image.version="${VERSION}" \
      org.opencontainers.image.revision="${GIT_REVISION}"

# Default environment variables (overridden by K8s ConfigMap/Secret)
ENV SF_APP_NAME=cogneva \
    SF_APP_VERSION=${VERSION} \
    SF_LOG_LEVEL=info \
    SF_DATA_DIR=/var/lib/cogneva-data \
    SF_CONFIG_DIR=/etc/cogneva \
    SF_APP_DIR=/opt/cogneva \
    SF_DB_PROVIDER=mysql \
    SF_PG_PROVIDER=postgres \
    SF_VECTOR_PROVIDER=lancedb \
    SF_MEDIA_PROVIDER=local-sfu \
    SF_STORAGE_PROVIDER=local-fs \
    SF_REDIS_URL=redis://127.0.0.1:6379 \
    SF_WORKSPACE_ID=default \
    SF_CONSUMER_GROUP=cogneva \
    SF_HTTP_PORT=8080 \
    COGNEVA_WEB_DIR=/opt/cogneva/web \
    SF_WS_PORT=8081 \
    SF_METRICS_PORT=9090 \
    RUST_LOG=info

WORKDIR /opt/cogneva

EXPOSE 8080 8081 9090

HEALTHCHECK --interval=10s --timeout=5s --start-period=5s --retries=3 \
    CMD ["/opt/cogneva/cogneva", "--health-check"] || exit 1

ENTRYPOINT ["/opt/cogneva/cogneva"]
