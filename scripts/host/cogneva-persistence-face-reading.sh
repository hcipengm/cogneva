#!/usr/bin/env bash
# 持久化面两条 `kind: live` 判据的读面：一组一格，各自判各自的，不把两件事压成一个绿。
#
# 为什么单立一条读数：这两条判据原本写成裸 `kubectl` 命令行，而跑验收的那个宿主账号
# 读不到 `/etc/rancher/k3s/k3s.yaml`（kubectl 退非 0，判词落成 stale＝「规格说谎」），
# 于是**判据从来没跑成过一次**，红的是它自己而不是被量的东西。两条还各有一个别的病：
# 一条 exec 进 pod 用 `wget` 取 `/metrics`（镜像里没有 wget，取回空），另一条只把
# `N of M` 印出来、不带任何断言（印什么都是退出码 0）。三处叠起来的效果是：这一面
# 在读数面上一直是「没判」，而成与败写成同一个样子。
#
# 两条判据各要什么：
#   credential-surface  包、卷外复制件、状态目录三处的权限违例必须量到、且全为 0。
#                       读指标而不是读某个 pod 的 `/metrics`：判据要的是现在的现场，
#                       而序列跟着发布者滚动消失。三类的**分读数必须齐**——合计为 0
#                       也可以是「一类都没量」。
#   drill-window        保留窗口里**此刻**每一份包都证明得了可恢复。判词取自平台自己发的
#                       `cogneva_backup_run_readings{readout="drill_window_unproven_packages"}`
#                       ——它按**每份包最近一次**演练算（一周前证明过、昨夜失败算未证明），
#                       与「问的是现在证明了什么，不是曾经证明过什么」同一句判据。
#                       `N of M` 照旧印出来，但它是窗口大小与「从没开过」那一支的上下文：
#                       只按它判会漏掉一个面——**曾经成功过的包不会被判红**，哪怕此后每一次
#                       演练都失败（2026-10-26 现场：一条 04:13 的失败演练与一条 03:47 的
#                       成功并列，`N of M` 仍是 7 of 7，而平台自己的未证明数已经是 1）。
#                       **只印不判等于没判**：这里把两个数都变成判词。
#
# 退出码：0 所问的每一组都绿；1 有红（点名哪一组、哪个数）；2 量不出来（读不到指标、
# 读不到库，或那一格压根没有序列）。2 不记绿：没量到不是零。
#
# 用法：bash scripts/host/cogneva-persistence-face-reading.sh [--group credential-surface|drill-window]
set -uo pipefail

groups=()
while [ $# -gt 0 ]; do
    case "$1" in
        --group)
            shift
            [ $# -gt 0 ] || { echo "persistence_reading_argument=--group 缺值" >&2; exit 3; }
            groups+=("$1")
            ;;
        --group=*) groups+=("${1#--group=}") ;;
        -h|--help) sed -n '2,29p' "${BASH_SOURCE[0]}"; exit 0 ;;
        *) echo "persistence_reading_argument=不认得的参数：$1" >&2; exit 3 ;;
    esac
    shift
done
[ ${#groups[@]} -gt 0 ] || groups=(credential-surface drill-window)

prom_ns="${COGNEVA_PROM_NAMESPACE:-monitoring}"
prom_svc="${COGNEVA_PROM_SERVICE:-cog-observability-prometheus}"
prom_port="${COGNEVA_PROM_SERVICE_PORT:-9090}"
prom_proxy="/api/v1/namespaces/$prom_ns/services/$prom_svc:$prom_port/proxy"
kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"
kubectl_sudo="${COGNEVA_KUBECTL_SUDO:-}"
if [ -z "$kubectl_sudo" ]; then
    if sudo -n true 2>/dev/null; then kubectl_sudo=1; else kubectl_sudo=0; fi
fi
pg_ns="${COGNEVA_PG_NAMESPACE:-cogneva}"
pg_pod="${COGNEVA_PG_POD:-postgres-0}"
pg_user="${COGNEVA_PG_USER:-cog_user}"
pg_db="${COGNEVA_PG_DB:-cogneva}"

work="$(mktemp -d)" || exit 3
trap 'rm -rf "$work"' EXIT

# 同一个 query 打到哪取回来只写一处：直连 Prometheus、经 apiserver 代理、直连 kubectl
# 三条传输在各条读面上都出现过，少一条就会在某台机器上静默读空。
query_prom() { # $1 = 已编码 query；$2 = 输出文件
    rm -f "$2"
    if [ -n "${COGNEVA_PROM_URL:-}" ]; then
        curl -sf "$COGNEVA_PROM_URL/api/v1/query?query=$1" -o "$2" 2>/dev/null || true
    elif [ "$kubectl_sudo" = 1 ]; then
        # shellcheck disable=SC2024
        sudo -n "$kubectl_bin" get --raw "$prom_proxy/api/v1/query?query=$1" >"$2" 2>/dev/null || true
    else
        "$kubectl_bin" get --raw "$prom_proxy/api/v1/query?query=$1" >"$2" 2>/dev/null || true
    fi
}

kube() { # $@ = kubectl 参数
    if [ "$kubectl_sudo" = 1 ]; then sudo -n "$kubectl_bin" "$@"; else "$kubectl_bin" "$@"; fi
}

# 一条 PromQL 的取样，逐行 `metric<TAB>readout<TAB>value`。取不回来或序列为空都印空，
# 由调用方把「没有序列」判成量不出来——**读空了不许落成零**。
samples() { # $1 = PromQL
    local out="$work/q-$$.json"
    query_prom "$(python3 -I -c 'import sys, urllib.parse; print(urllib.parse.quote(sys.argv[1], safe=""))' "$1")" "$out"
    python3 -I - "$out" <<'PY'
import json, sys
try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
    rows = d["data"]["result"]
except Exception:
    sys.exit(0)
for row in rows:
    m = row["metric"]
    print("%s\t%s\t%s" % (m.get("__name__", "?"), m.get("readout", "-"), row["value"][1]))
PY
    rm -f "$out"
}

nonzero() { # $1 = samples 文件；有任何一行第三列不是 0 就退 1
    awk -F'\t' 'NF >= 3 && $3 != "0" { found = 1 } END { exit(found ? 1 : 0) }' "$1"
}

read_credential_surface() {
    samples '{__name__="cogneva_backup_run_readings",readout="credential_surface_live"}' >"$work/live.tsv"
    samples '{__name__="cogneva_backup_run_readings",readout=~"credential_surface_violations_.*"}' >"$work/parts.tsv"
    local live_n classes
    live_n="$(wc -l <"$work/live.tsv" | tr -d ' ')"
    classes="$(cut -f2 "$work/parts.tsv" | sort -u | paste -sd, -)"
    echo "credential_surface_live_series=$live_n"
    echo "credential_surface_live_values=$(cut -f3 "$work/live.tsv" | paste -sd, - | sed 's/^$/-/')"
    echo "credential_surface_violation_classes=${classes:--}"

    if [ "$live_n" -eq 0 ]; then
        echo "credential_surface_verdict=unmeasured"
        echo "credential_surface_why=credential_surface_live 一条序列都没有：今天没人量，不是零违例"
        return 2
    fi
    if ! nonzero "$work/live.tsv"; then
        echo "credential_surface_verdict=red"
        echo "credential_surface_why=有发布者报到非零违例（值见上，多个发布者各一份，任一非零即红）"
        return 1
    fi
    if [ "$(cut -f2 "$work/parts.tsv" | sort -u | wc -l | tr -d ' ')" -ne 3 ]; then
        echo "credential_surface_verdict=red"
        echo "credential_surface_why=三类的分读数不齐（${classes:--}）：合计为 0 也可能是「一类都没量」"
        return 1
    fi
    if ! nonzero "$work/parts.tsv"; then
        echo "credential_surface_verdict=red"
        echo "credential_surface_why=某一类的分读数非零（值见上）"
        return 1
    fi
    echo "credential_surface_verdict=ok"
    return 0
}

read_drill_window() {
    local sql out="$work/window.out" err="$work/window.err" line proven total
    sql="select (select count(*) from (select package from backup_runs order by started_at desc limit (select packages_on_volume from backup_drills order by started_at desc limit 1)) w where exists (select 1 from backup_drills d where d.package=w.package and d.error is null)) || ' of ' || (select packages_on_volume from backup_drills order by started_at desc limit 1)"
    if ! kube -n "$pg_ns" exec "$pg_pod" -- psql -U "$pg_user" -d "$pg_db" -At -c "$sql" >"$out" 2>"$err"; then
        echo "drill_window_verdict=unmeasured"
        echo "drill_window_why=读不到库（$(tr -d '\n' <"$err" | cut -c1-120)）"
        return 2
    fi
    line="$(tr -d '\r' <"$out" | sed -n '1p')"
    proven="${line%% of *}"
    total="${line##* of }"
    echo "drill_window_proven=${proven:--}"
    echo "drill_window_packages=${total:--}"
    # 判词的主格：平台自己发的「此刻没被证明的包数」，按每份包**最近一次**演练算。
    # 它和上面那对分子分母问的不是同一件事，两个都印——一个说「从没开过几份」，
    # 一个说「现在证明不了几份」；只有后者会随「昨夜失败」变。
    samples '{__name__="cogneva_backup_run_readings",readout="drill_window_unproven_packages"}' >"$work/unproven.tsv"
    local unproven_series unproven_values unproven
    unproven_series="$(wc -l <"$work/unproven.tsv" | tr -d ' ')"
    unproven_values="$(cut -f3 "$work/unproven.tsv" | sort -u | paste -sd, -)"
    unproven="${unproven_values%%,*}"
    echo "drill_window_unproven_series=${unproven_series}"
    echo "drill_window_unproven_packages=${unproven_values:--}"
    if ! [[ "$proven" =~ ^[0-9]+$ && "$total" =~ ^[0-9]+$ ]]; then
        echo "drill_window_verdict=unmeasured"
        echo "drill_window_why=库回的这句读不出「N of M」（读到：${line:-空}）"
        return 2
    fi
    if [ "$total" -eq 0 ]; then
        echo "drill_window_verdict=unmeasured"
        echo "drill_window_why=窗口里 0 份包：分母是零时「全覆盖」是空话"
        return 2
    fi
    if [ "$unproven_series" -eq 0 ]; then
        echo "drill_window_verdict=unmeasured"
        echo "drill_window_why=drill_window_unproven_packages 一条序列都没有：没人量「此刻证明了什么」，不是零"
        return 2
    fi
    if [ "$(printf '%s\n' "$unproven_values" | tr ',' '\n' | sort -u | wc -l | tr -d ' ')" -gt 1 ]; then
        echo "drill_window_verdict=unmeasured"
        echo "drill_window_why=多个发布者对同一格给了不同的数（${unproven_values:-空}）：先弄清谁在算，再判"
        return 2
    fi
    if ! [[ "$unproven" =~ ^[0-9]+$ ]]; then
        echo "drill_window_verdict=unmeasured"
        echo "drill_window_why=drill_window_unproven_packages 不是个数（读到：${unproven:-空}）"
        return 2
    fi
    if [ "$unproven" -gt 0 ]; then
        echo "drill_window_verdict=red"
        echo "drill_window_why=窗口里有 ${unproven} 份包此刻证明不了可恢复：最近一次演练失败，或从没开过（曾经成功过不算，问的是现在）"
        return 1
    fi
    if [ "$proven" -eq "$total" ]; then
        echo "drill_window_verdict=ok"
        return 0
    fi
    echo "drill_window_verdict=red"
    echo "drill_window_why=窗口里有 $((total - proven)) 份包没有任何一次成功演练"
    return 1
}

worst=0
for g in "${groups[@]}"; do
    case "$g" in
        credential-surface) read_credential_surface ;;
        drill-window) read_drill_window ;;
        *) echo "persistence_reading_argument=不认得的组：$g" >&2; exit 3 ;;
    esac
    grc=$?
    # 红压过「量不出来」：一个红加一个没量到，不能说成没量到。
    if [ "$grc" -eq 1 ] || { [ "$grc" -eq 2 ] && [ "$worst" -eq 0 ]; }; then worst=$grc; fi
done

case "$worst" in
    0) echo "persistence_reading_verdict=ok" ;;
    1) echo "persistence_reading_verdict=red" ;;
    *) echo "persistence_reading_verdict=unmeasured" ;;
esac
exit "$worst"
