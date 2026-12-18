#!/usr/bin/env bash
# 渲染产物的消费点生成器。
#
# `deploy/rendered/<profile>/` 不是源：chart、values、profile 与这一族脚本完全决定它。
# 所以仓里不再提交它，任何读者（引导器构建、契约测试、部署门、集群内落地端）在
# **读的那一刻**把它生成出来。输入摘要没变就不重新渲染；变了就整棵换掉。
#
# 为什么生成在 `deploy/rendered` 而不是别处：仓里每个读者都用这个路径认这份产物
# （`deploy/rendered/<profile>/…` 是它写进日志、判词与配置里的名字）。生成到别处
# 就等于把同一个名字再抄一遍，而抄出来的那份迟早与读者写的分叉。
#
# 这份脚本不打开 `-e`：它被别人的脚本 source，开关属于调用方。函数失败时返回
# 非零并说明原因；调用方要么 `|| exit`，要么自己判。
#
# 用法：
#   source deploy/scripts/lib/rendered-cache.sh && ensure_rendered [<树根>]
#   bash deploy/scripts/lib/rendered-cache.sh --ensure [<树根>]

# 摘要覆盖「决定产物字节」的每一份输入：chart 整棵树（含已提交的治理投影，
# 它们是渲染入参）、渲染器源码与根 config/prompts、渲染链的脚本。
rendered_digest() {
    local root="$1"
    local inputs=(
        deploy/scripts/render-deploy.sh
        deploy/scripts/project-resource-governance.py
        deploy/scripts/check-governance-consistency.sh
    )
    local f
    for f in "${inputs[@]}"; do
        [ -f "$root/$f" ] || {
            echo "rendered-tree: 缺少渲染输入：$root/$f" >&2
            return 1
        }
    done
    # 摘要按**树内相对路径**算：同一棵树的两份副本（测试的复制、别处的检出）必须
    # 得到同一个摘要，否则每份副本都会重渲一次，而重渲会把测试摆出来的夹具覆盖掉。
    (
        cd "$root" || exit 1
        {
            {
                [ -d crates/cogneva/src/render ] && find crates/cogneva/src/render -type f -print0
                [ -f crates/cogneva/src/render_manifests.rs ] && printf '%s\0' crates/cogneva/src/render_manifests.rs
                [ -f crates/cogneva/src/pg_wal_archive.rs ] && printf '%s\0' crates/cogneva/src/pg_wal_archive.rs
                [ -f config/cogneva.json ] && printf '%s\0' config/cogneva.json
                [ -f prompts/default.yaml ] && printf '%s\0' prompts/default.yaml
                [ -f prompts/system_prompts.yaml ] && printf '%s\0' prompts/system_prompts.yaml
                true
            } | LC_ALL=C sort -z | xargs -0 -r sha256sum
            sha256sum "${inputs[@]}"
        } | sha256sum | awk '{print $1}'
    )
}

# 这棵树是不是一份「渲染产物已经就位」的真树：有 chart、有渲染器。
rendered_tree_is_renderable() {
    local root="$1"
    [ -f "$root/deploy/scripts/render-deploy.sh" ]
}

# 产物树真的在，而且是**这一版渲染器写出的那一整棵**。
#
# 摘要对上还不够：`rm -rf dir/*` 或一次被杀掉的渲染会留下 `.stamp` 而少掉可见文件。
# 只判「每个 profile 目录非空」也还不够——2026-11-28 实测这里就漏了：一棵只剩
# `30-service-cogneva-sandbox-executor-pods.yaml` 与 `42-statefulset-…` 两件的树，
# 摘要与 `.stamp` 都对得上（渲染器字节没变），于是 `--ensure` 判它新鲜，读者在
# `deploy/rendered/k3s-multi/10-configmap-cogneva-json.yaml` 上读到 No such file。
#
# 所以渲染时把**自己写出的文件清单**记进 `.manifest`，完整性按那份清单逐条判。
# 清单与产物同生同灭：少一份文件就整棵重渲，而不是把「剩下的还非空」当完整。
rendered_tree_is_complete() {
    local root="$1" dir="$2" line
    [ -f "$dir/.manifest" ] || return 1
    while IFS= read -r line; do
        [ -n "$line" ] || continue
        [ -f "$dir/$line" ] || return 1
    done <"$dir/.manifest"
    return 0
}

# 观测栈交付树与 profile 渲染树由同一份渲染器源码决定，同样现场生成、不落仓。
observability_tree_is_complete() {
    local root="$1"
    local dir="$root/deploy/observability" line
    [ -f "$dir/.manifest" ] || return 1
    while IFS= read -r line; do
        [ -n "$line" ] || continue
        [ -f "$dir/$line" ] || return 1
    done <"$dir/.manifest"
    return 0
}

observability_tree_is_current() {
    local root="$1" digest="$2"
    local dir="$root/deploy/observability"
    # 夹具树没有 deploy/observability 就不生成；真树带着 scripts 目录，必生成。
    [ -d "$dir" ] || return 0
    observability_tree_is_complete "$root" \
        && [ -f "$dir/.stamp" ] && [ "$(cat "$dir/.stamp")" = "$digest" ]
}

# 让 `<树根>/deploy/rendered` 等于当前 chart/profile 的渲染结果。
#
# 夹具树（没有 chart 或渲染器）原样放过：它的 `deploy/rendered` 是它自己的题目，
# 由夹具摆出来，不是这里有资格改写的东西。
ensure_rendered() {
    local root="${1:-}"
    local dir digest lock
    [ -n "$root" ] || {
        echo "rendered-tree: 没给树根" >&2
        return 2
    }
    root="$(cd "$root" && pwd)" || return 1
    rendered_tree_is_renderable "$root" || return 0
    dir="$root/deploy/rendered"
    digest="$(rendered_digest "$root")" || return 1
    if rendered_tree_is_complete "$root" "$dir" \
        && [ -f "$dir/.stamp" ] && [ "$(cat "$dir/.stamp")" = "$digest" ] \
        && observability_tree_is_current "$root" "$digest"; then
        return 0
    fi
    lock="$root/deploy/.rendered.lock"
    # 一把锁包住「判摘要 → 渲染 → 换树」：多个测试二进制与门会同时醒来。
    # 整段放进 if 的条件里：调用方的 `set -e` 不该把一次可读的失败变成整份脚本消失。
    if (
        if command -v flock >/dev/null 2>&1; then
            flock -x 9
        fi
        digest="$(rendered_digest "$root")" || exit 1
        if rendered_tree_is_complete "$root" "$dir" \
            && [ -f "$dir/.stamp" ] && [ "$(cat "$dir/.stamp")" = "$digest" ] \
            && observability_tree_is_current "$root" "$digest"; then
            exit 0
        fi
        if ! rendered_tree_is_complete "$root" "$dir" \
            || [ ! -f "$dir/.stamp" ] || [ "$(cat "$dir/.stamp")" != "$digest" ]; then
            tmp="$root/deploy/.rendered.tmp.$$"
            old="$root/deploy/.rendered.old.$$"
            rm -rf "$tmp" "$old"
            if ! COGNEVA_RENDER_OFFLINE=1 COGNEVA_KUBECTL=false \
                COGNEVA_READY_SERVERS="${COGNEVA_READY_SERVERS:-3}" \
                COGNEVA_IMAGE="${COGNEVA_IMAGE:-localhost:30500/cogneva:local}" \
                bash "$root/deploy/scripts/render-deploy.sh" --out "$tmp" >&2; then
                rm -rf "$tmp"
                exit 1
            fi
            printf '%s\n' "$digest" >"$tmp/.stamp"
            # 清单写在自己的 `.` 路径下、按相对路径记：换树时它跟着整棵一起换名。
            ( cd "$tmp" && find . -type f -name '*.yaml' -printf '%P\n' | LC_ALL=C sort ) \
                >"$tmp/.manifest"
            # 换名而不是先删后拷：读的人要么看见旧的一整棵，要么看见新的一整棵。
            if [ -d "$dir" ]; then
                mv "$dir" "$old"
            fi
            mv "$tmp" "$dir"
            rm -rf "$old"
            echo "rendered-tree: 已从渲染器与根输入现场生成 $dir（$digest）" >&2
        fi
        if ! observability_tree_is_current "$root" "$digest"; then
            obs_tmp="$root/deploy/.observability.tmp.$$"
            rm -rf "$obs_tmp"
            if ! COGNEVA_RENDER_OFFLINE=1 COGNEVA_KUBECTL=false \
                bash "$root/deploy/scripts/render-deploy.sh" --observability-out "$obs_tmp" >&2; then
                rm -rf "$obs_tmp"
                exit 1
            fi
            mkdir -p "$root/deploy/observability"
            rm -rf "$root/deploy/observability/helm" "$root/deploy/observability/manifests" \
                "$root/deploy/observability/ops" "$root/deploy/observability/governance" \
                "$root/deploy/observability/tests" \
                "$root/deploy/observability/traefik-metrics-helmchartconfig.yaml"
            cp -a "$obs_tmp"/. "$root/deploy/observability"/
            rm -rf "$obs_tmp"
            ( cd "$root/deploy/observability" && find helm manifests tests governance ops -type f -printf '%p\n' 2>/dev/null; printf '%s\n' traefik-metrics-helmchartconfig.yaml ) \
                | LC_ALL=C sort >"$root/deploy/observability/.manifest"
            printf '%s\n' "$digest" >"$root/deploy/observability/.stamp"
            echo "observability-tree: 已从渲染器现场生成 $root/deploy/observability（$digest）" >&2
        fi
    ) 9>"$lock"; then
        return 0
    else
        return $?
    fi
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
    case "${1:-}" in
        --ensure)
            shift
            ensure_rendered "${1:-$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)}"
            ;;
        *)
            echo "usage: rendered-cache.sh --ensure [<树根>]" >&2
            exit 2
            ;;
    esac
fi
