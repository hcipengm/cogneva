#!/usr/bin/env bash
# principle: feedback_a_check_that_cannot_run_must_not_answer_absent
# principle: feedback_a_closed_set_reading_prints_every_member_including_its_zero
# 持久化面读数的夹具：三条判据都必须能从绿翻红，且「读不到」不许落成零。
#
# 为什么值得单独一格：这条读数替换掉的两条检查，一条因为读不到 kubeconfig 从来没跑成
# 过、一条只印不判——两种失败都长得像绿（stale 不判红、退出码总是 0）。所以每一格都
# 从一个正确样本出发、只改一处，并且**必须有一条反例**：把样本改成红要真的变红，
# 否则这条读数和它替换掉的那两条是同一种东西。
set -uo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
READING="$HERE/cogneva-persistence-face-reading.sh"

pass=0
fail=0
report() { # $1 = 实际，$2 = 期望，$3 = 名字
    if [ "$1" = "$2" ]; then
        printf 'ok    %s\n' "$3"
        pass=$((pass + 1))
    else
        printf 'FAIL  %s\n      实际=%s\n      期望=%s\n' "$3" "$1" "$2" >&2
        fail=$((fail + 1))
    fi
}

[ -x "$READING" ] || { printf 'FAIL  读数器不可执行：%s\n' "$READING" >&2; exit 1; }

work="$(mktemp -d)" || exit 3
trap 'rm -rf "$work"' EXIT

# 假 kubectl：`get --raw` 按 query 里的字面量挑一份 JSON，`exec` 印一句演练覆盖。
# 真 kubectl 的两种用法各走各的，所以夹具不必知道 URL 编码长什么样——只看解码后的片段。
cat >"$work/kubectl" <<'SH'
#!/usr/bin/env bash
# 子命令可能被全局旗子挡在后面（`-n cogneva exec …`），所以按参数里出现的那个词判它问
# 的是哪一路。只认 $1 会漏掉 exec 这一支，而那正是「判据没跑却像绿」的形状。
all=" $* "
case "$all" in
    *" exec "*)
        [ "${FAKE_WINDOW_RC:-0}" -eq 0 ] || { echo "${FAKE_WINDOW_ERR:-boom}" >&2; exit "${FAKE_WINDOW_RC:-0}"; }
        printf '%s\n' "${FAKE_WINDOW:-7 of 7}"
        ;;
    *" get "*)
        url=""
        for a in "$@"; do url="$a"; done
        case "$url" in
            *credential_surface_live*) cat "${FAKE_LIVE:?}" 2>/dev/null ;;
            *credential_surface_violations*) cat "${FAKE_PARTS:?}" 2>/dev/null ;;
            *drill_window_unproven_packages*) cat "${FAKE_UNPROVEN:-/dev/null}" 2>/dev/null ;;
            *) exit 1 ;;
        esac
        ;;
    *) exit 1 ;;
esac
SH
chmod +x "$work/kubectl"

series() { # $1 = 目标文件；其余 = "readout:value" 对
    local out="$1"; shift
    python3 -I - "$out" "$@" <<'PY'
import json, sys
rows = []
for spec in sys.argv[2:]:
    readout, value = spec.split(":", 1)
    rows.append({"metric": {"__name__": "cogneva_backup_run_readings", "readout": readout},
                 "value": [1792798766, value]})
json.dump({"status": "success", "data": {"result": rows}}, open(sys.argv[1], "w"))
PY
}

run() { # $@ = 额外的环境赋值
    set +e
    OUT="$(env COGNEVA_KUBECTL="$work/kubectl" COGNEVA_KUBECTL_SUDO=0 "$@" bash "$READING" 2>&1)"
    RC=$?
    set -e
}

# 1. 全绿：一类总数 0、三类分读数齐且为 0、窗口 7 of 7 ⇒ 0，且把量到的数都印出来。
series "$work/live0.json" credential_surface_live:0 credential_surface_live:0
series "$work/parts0.json" credential_surface_violations_backup_pvc:0 \
    credential_surface_violations_offsite:0 credential_surface_violations_state_dir:0
series "$work/unproven0.json" drill_window_unproven_packages:0
run FAKE_LIVE="$work/live0.json" FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="7 of 7" \
    FAKE_UNPROVEN="$work/unproven0.json"
report "$RC" 0 "全绿：退出码"
case "$OUT" in *"persistence_reading_verdict=ok"*) report yes yes "全绿：总判词";; *) report "$OUT" yes "全绿：总判词";; esac
case "$OUT" in *"credential_surface_live_values=0,0"*) report yes yes "全绿：印出两个发布者各自的值";; *) report "$OUT" yes "全绿：印出两个发布者各自的值";; esac
case "$OUT" in *"credential_surface_violation_classes=credential_surface_violations_backup_pvc,credential_surface_violations_offsite,credential_surface_violations_state_dir"*)
    report yes yes "全绿：印出三类的名字";; *) report "$OUT" yes "全绿：印出三类的名字";; esac
case "$OUT" in *"drill_window_proven=7"*) report yes yes "全绿：印出分子";; *) report "$OUT" yes "全绿：印出分子";; esac

# 2. 一个发布者报到非零 ⇒ 红。两个发布者各发一份，绿必须要求**全**为 0，不是取最小。
series "$work/live1.json" credential_surface_live:0 credential_surface_live:1
run FAKE_LIVE="$work/live1.json" FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="7 of 7"
report "$RC" 1 "有非零：退出码"
case "$OUT" in *"credential_surface_verdict=red"*) report yes yes "有非零：判红";; *) report "$OUT" yes "有非零：判红";; esac

# 3. 一条 live 序列都没有 ⇒ 「量不出来」，不是零违例。
: >"$work/empty.json"
run FAKE_LIVE="$work/empty.json" FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="7 of 7"
report "$RC" 2 "没有序列：退出码"
case "$OUT" in *"credential_surface_verdict=unmeasured"*) report yes yes "没有序列：判量不出来";; *) report "$OUT" yes "没有序列：判量不出来";; esac

# 4. 分读数缺一类 ⇒ 红。合计为 0 也可以是「一类都没量」，这一格正是那个差别。
series "$work/parts2.json" credential_surface_violations_backup_pvc:0 \
    credential_surface_violations_offsite:0
run FAKE_LIVE="$work/live0.json" FAKE_PARTS="$work/parts2.json" FAKE_WINDOW="7 of 7"
report "$RC" 1 "分读数不齐：退出码"
case "$OUT" in *"分读数不齐"*) report yes yes "分读数不齐：点名为什么";; *) report "$OUT" yes "分读数不齐：点名为什么";; esac

# 5. 某一类分读数非零 ⇒ 红（总数那一格可以是 0 而分项有值，两者矛盾时不许读绿）。
series "$work/parts_bad.json" credential_surface_violations_backup_pvc:0 \
    credential_surface_violations_offsite:2 credential_surface_violations_state_dir:0
run FAKE_LIVE="$work/live0.json" FAKE_PARTS="$work/parts_bad.json" FAKE_WINDOW="7 of 7"
report "$RC" 1 "分读数非零：退出码"

# 6. 窗口里有一份没成功演练 ⇒ 红，并把差数说出来。
run FAKE_LIVE="$work/live0.json" FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="6 of 7" \
    FAKE_UNPROVEN="$work/unproven0.json"
report "$RC" 1 "窗口没覆盖：退出码"
case "$OUT" in *"drill_window_verdict=red"*) report yes yes "窗口没覆盖：判红";; *) report "$OUT" yes "窗口没覆盖：判红";; esac
case "$OUT" in *"1 份包没有"*) report yes yes "窗口没覆盖：说出差几份";; *) report "$OUT" yes "窗口没覆盖：说出差几份";; esac

# 6b. 分子分母都齐（7 of 7），但平台说有一份此刻证明不了 ⇒ 红。
# 这是 2026-10-26 的现场：03:47 那次演练成功、04:13 那次失败，同一份包「曾经成功过」，
# 于是按 `N of M` 判永远是 7 of 7——失败的那一夜在面上没有痕迹。这一格钉的就是
# 「曾经证明过」与「此刻证明得了」不是同一个数。
series "$work/unproven1.json" drill_window_unproven_packages:1
run FAKE_LIVE="$work/live0.json" FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="7 of 7" \
    FAKE_UNPROVEN="$work/unproven1.json"
report "$RC" 1 "此刻未证明：退出码"
case "$OUT" in *"drill_window_verdict=red"*) report yes yes "此刻未证明：判红（曾经成功过不算）";; *) report "$OUT" yes "此刻未证明：判红（曾经成功过不算）";; esac
case "$OUT" in *"1 份包此刻证明不了"*) report yes yes "此刻未证明：说出几份";; *) report "$OUT" yes "此刻未证明：说出几份";; esac
case "$OUT" in *"drill_window_proven=7"*) report yes yes "此刻未证明：分子照旧印出来（两格问的不是一件事）";; *) report "$OUT" yes "此刻未证明：分子照旧印出来";; esac

# 6c. 那一格没有序列 ⇒ 量不出来，不许拿「7 of 7」替它答绿。
run FAKE_LIVE="$work/live0.json" FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="7 of 7"
report "$RC" 2 "未证明那一格缺席：退出码"
case "$OUT" in *"drill_window_unproven_series=0"*) report yes yes "未证明那一格缺席：印出 0 条序列";; *) report "$OUT" yes "未证明那一格缺席：印出 0 条序列";; esac

# 6d. 两个发布者对同一格给了不同的数 ⇒ 量不出来（先弄清谁在算）。
series "$work/unproven_split.json" drill_window_unproven_packages:0 drill_window_unproven_packages:2
run FAKE_LIVE="$work/live0.json" FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="7 of 7" \
    FAKE_UNPROVEN="$work/unproven_split.json"
report "$RC" 2 "发布者分歧：退出码"
case "$OUT" in *"不同"*) report yes yes "发布者分歧：点名分歧";; *) report "$OUT" yes "发布者分歧：点名分歧";; esac

# 7. 库读不到 ⇒ 「量不出来」，不许把读失败读成「窗口是空的」。
run FAKE_LIVE="$work/live0.json" FAKE_PARTS="$work/parts0.json" FAKE_WINDOW_RC=1 FAKE_WINDOW_ERR="connection refused"
report "$RC" 2 "库读不到：退出码"
case "$OUT" in *"读不到库"*) report yes yes "库读不到：点名库";; *) report "$OUT" yes "库读不到：点名库";; esac

# 8. 库里回来一句读不出 N of M 的东西（例如 psql 打了个警告）⇒ 量不出来，不是绿。
run FAKE_LIVE="$work/live0.json" FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="NOTICE: something"
report "$RC" 2 "形状不认识：退出码"

# 9. 窗口 0 份包 ⇒ 量不出来：分母是零时「全覆盖」是空话。
run FAKE_LIVE="$work/live0.json" FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="0 of 0"
report "$RC" 2 "零份包：退出码"

# 10. 只问一组时不去问另一组：凭证那一组没序列也拉不红演练那一组。
set +e
OUT="$(env COGNEVA_KUBECTL="$work/kubectl" COGNEVA_KUBECTL_SUDO=0 FAKE_LIVE="$work/empty.json" \
    FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="7 of 7" FAKE_UNPROVEN="$work/unproven0.json" \
    bash "$READING" --group drill-window 2>&1)"
RC=$?
set -e
report "$RC" 0 "只问一组：退出码只看那一组"
case "$OUT" in *credential_surface_verdict*) report 出现了 没有 "只问一组：没被问的那组不印判词";; *) report 没有 没有 "只问一组：没被问的那组不印判词";; esac

# 11. 红压过「量不出来」：两组一个没量到一个红，总判词是红。
set +e
OUT="$(env COGNEVA_KUBECTL="$work/kubectl" COGNEVA_KUBECTL_SUDO=0 FAKE_LIVE="$work/empty.json" \
    FAKE_PARTS="$work/parts0.json" FAKE_WINDOW="6 of 7" FAKE_UNPROVEN="$work/unproven0.json" \
    bash "$READING" 2>&1)"
RC=$?
set -e
report "$RC" 1 "红压过没量到：退出码"
case "$OUT" in *"persistence_reading_verdict=red"*) report yes yes "红压过没量到：总判词";; *) report "$OUT" yes "红压过没量到：总判词";; esac

# 12. 不认得的组 ⇒ 3（参数错，不是判词）。
set +e
OUT="$(env COGNEVA_KUBECTL="$work/kubectl" COGNEVA_KUBECTL_SUDO=0 bash "$READING" --group nonsense 2>&1)"
RC=$?
set -e
report "$RC" 3 "不认得的组：退出码"

printf '\ncogneva-persistence-face-reading: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
