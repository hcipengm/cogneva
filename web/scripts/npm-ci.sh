#!/usr/bin/env sh
# 两条前端构建路径共用的依赖安装入口：镜像 webbuilder 与部署器 overlay 都跑这一份。
#
# NPM_REGISTRIES 是 bootstrap.sh 给出的逗号分隔候选（首个为实测最快）。每个候选
# 用 npm 自身的有界重试跑一次；连接被重置或镜像站失败时切下一个，全部失败才退出。
# 没有候选（开放网络）时不设置 registry，走 npm 官方默认。
set -eu

if [ ! -f package.json ] || [ ! -f package-lock.json ]; then
    echo "npm-ci: 当前目录不是 web 包根（缺 package.json 或 package-lock.json）" >&2
    exit 2
fi

registries="${NPM_REGISTRIES:-}"
if [ -n "$registries" ]; then
    old_ifs=$IFS
    IFS=,
    # shellcheck disable=SC2086
    set -- $registries
    IFS=$old_ifs
else
    set -- ""
fi

for registry in "$@"; do
    [ -n "$registry" ] || registry=""
    if [ -n "$registry" ]; then
        npm config set registry "$registry"
    fi
    label="${registry:-default}"
    echo "npm-ci: registry=$label" >&2
    # node:22-slim 自带 npm 有 "Exit handler never called!" bug，先升级 npm 再 ci。
    # 重试次数与退避是 npm 的协议参数；外层按候选切换，避免单个镜像站重置连接后整段失败。
    if npm install -g npm@latest --no-audit --no-fund \
            --fetch-retries=5 --fetch-retry-mintimeout=2000 --fetch-retry-maxtimeout=30000 \
       && npm ci --no-audit --no-fund \
            --fetch-retries=5 --fetch-retry-mintimeout=2000 --fetch-retry-maxtimeout=30000 --prefer-offline; then
        exit 0
    fi
    echo "npm-ci: registry=$label 失败，切换下一候选" >&2
done

echo "npm-ci: 所有 npm registry 候选都失败" >&2
exit 1
