#!/usr/bin/env bash
# principle: feedback_an_event_invisible_in_the_values_needs_a_series_that_counts_it
# NVMe 磨损读数（`scripts/host/cogneva-nvme-wear-reading.sh`）的定向测试。
#
# 这一格最容易被写成「有数就行」：一块健康盘的读数与一块已经坏了 8% 的盘的读数都是
# 一个数字，而坏的那块要有人换盘、健康的那块什么都不用做。所以每格只反一个方向：
# 越过界、介质错误、critical warning、读不到、一块盘都没有——五种形状各自红在自己的格上。
#
# 界的三态各自成格（导出 / 退路 / 覆盖）：导出的界随这块盘自己的速率与提前期动，
# 这是它区别于一个写死的数的全部意义；退路要在 `source` 上说出来，不能装作导出的。
# 换盘计数另成一组：同一个位次换序列号才 +1，第一次见不算、状态读不懂时不发（不拿 0 顶上）。
#
# 夹具全部走注入：`COGNEVA_HOST_NVME_HELPER` 指向一个假 `nvme`，它只回答两件事
# （`list -o json` 与 `smart-log <dev> -o json`）。判这个读数不需要真盘、不需要 root。
set -uo pipefail
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PRODUCER="$HERE/cogneva-nvme-wear-reading.sh"
pass=0
fail=0
ok() { printf 'ok    %s\n' "$1"; pass=$((pass + 1)); }
no() { printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; fail=$((fail + 1)); }
ck() { if [ "$2" = "$3" ]; then ok "$1"; else no "$1" "expected [$3] got [$2]"; fi; }
ck_has() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then ok "$1"; else no "$1" "missing [$3] in [$2]"; fi; }
ck_not() { if grep -qF -- "$3" < <(printf '%s\n' "$2"); then no "$1" "unexpected [$3] in [$2]"; else ok "$1"; fi; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# 假 nvme：从 `$FAKE_NVME_DIR` 读三份夹具——设备清单、每块盘的 SMART、以及哪块盘读不出来。
# 它故意长得像 nvme-cli 的最小接口（`list -o json` / `smart-log <dev> -o json`），
# 这样读数本身不需要知道自己在被夹具喂。
fake="$work/nvme"
cat >"$fake" <<'SH'
#!/usr/bin/env bash
dir="$FAKE_NVME_DIR"
case "$1" in
    list)
        cat "$dir/list.json"; exit $? ;;
    smart-log)
        dev="$2"
        name="$(basename "$dev")"
        if [ -f "$dir/unreadable-$name" ]; then
            printf 'failed to open /dev/%s: Permission denied\n' "$name" >&2
            exit 1
        fi
        if [ -f "$dir/smart-$name.json" ]; then cat "$dir/smart-$name.json"; exit 0; fi
        printf 'no smart data for %s\n' "$name" >&2; exit 1 ;;
    *) printf 'unexpected %s\n' "$*" >&2; exit 1 ;;
esac
SH
chmod +x "$fake"

fixtures="$work/fx"
mkdir -p "$fixtures"
export FAKE_NVME_DIR="$fixtures"

# 默认：两块盘，一块 8%（健康）、一块 12%。
cat >"$fixtures/list.json" <<'EOF'
{"Devices":[{"DevicePath":"/dev/nvme0n1"},{"DevicePath":"/dev/nvme1n1"}]}
EOF
cat >"$fixtures/smart-nvme0n1.json" <<'EOF'
{"critical_warning":0,"percent_used":8,"media_errors":0}
EOF
cat >"$fixtures/smart-nvme1n1.json" <<'EOF'
{"critical_warning":0,"percent_used":12,"media_errors":0}
EOF

# `COGNEVA_HOST_NVME_SUDO` 置空：夹具自己扮演 root，判这个读数不需要真 sudo。
# `COGNEVA_HOST_NVME_STATE` 指进临时目录：换盘计数的基线绝不写到跑测试的人的家目录。
state="$work/state.json"
run() {
    COGNEVA_HOST_NVME_HELPER="$fake" COGNEVA_HOST_NVME_SUDO='' \
        COGNEVA_HOST_NVME_STATE="$state" bash "$PRODUCER" "$@"
}

out="$(run 2>"$work/err")"
rc=$?
ck "健康：退出码" "$rc" 0
ck_has "健康：盘数" "$out" "cogneva_host_nvme_devices 2"
ck_has "健康：读到的盘数" "$out" "cogneva_host_nvme_readable 2"
ck_has "健康：一块的磨损" "$out" 'cogneva_host_nvme_percentage_used{device="nvme0"} 8'
ck_has "健康：另一块的磨损" "$out" 'cogneva_host_nvme_percentage_used{device="nvme1"} 12'
ck_has "健康：介质错误是 0 也要发" "$out" 'cogneva_host_nvme_media_errors_total{device="nvme0"} 0'
ck_has "健康：没有通电小时数时界退回固定线并说明来源" "$out" \
    'cogneva_host_nvme_wear_headroom_pct{device="nvme0",source="default"} 72.00'
ck_not "健康：算不出速率时不发速率序列（不拿 0 顶上）" "$out" 'cogneva_host_nvme_wear_rate_pct_per_day'
ck_not "健康：SMART 里没有写入量时不发写入量序列（不拿 0 顶上）" "$out" 'cogneva_host_nvme_written_bytes'
ck_has "健康：提前期这个政策输入本身也发" "$out" 'cogneva_host_nvme_lead_days 90'
ck_has "健康：第一次见到的盘换盘计数是 0" "$out" 'cogneva_host_nvme_replacements_total{device="nvme0"} 0'

# 1. 磨损越过界：只因为这一格红，其余序列照发。
cat >"$fixtures/smart-nvme0n1.json" <<'EOF'
{"critical_warning":0,"percent_used":85,"media_errors":0}
EOF
out="$(run 2>"$work/err")"
ck "磨损越界：退出码" "$?" 1
ck_has "磨损越界：仍然印出那个数" "$out" 'cogneva_host_nvme_percentage_used{device="nvme0"} 85'
ck_has "磨损越界：点名是哪块盘" "$(cat "$work/err")" "nvme0"
ck_has "磨损越界：另一块盘的读数不受影响" "$out" 'cogneva_host_nvme_percentage_used{device="nvme1"} 12'

# 1b. 界是可调的，且界本身不是红线的一部分：85% 在默认界 80 下红、在界 90 下不红。
out="$(COGNEVA_HOST_NVME_WEAR_LIMIT=90 run 2>/dev/null)"
ck "界抬到 90：85% 不红了" "$?" 0
ck_has "界抬到 90：数照印" "$out" 'cogneva_host_nvme_percentage_used{device="nvme0"} 85'
cat >"$fixtures/smart-nvme0n1.json" <<'EOF'
{"critical_warning":0,"percent_used":8,"media_errors":0}
EOF

# 2. 介质错误：盘还没磨完，但已经在掉块。这一格的修法与磨损不同——它要立刻换盘。
cat >"$fixtures/smart-nvme1n1.json" <<'EOF'
{"critical_warning":0,"percent_used":12,"media_errors":3}
EOF
out="$(run 2>"$work/err")"
ck "介质错误：退出码" "$?" 1
ck_has "介质错误：数印出来" "$out" 'cogneva_host_nvme_media_errors_total{device="nvme1"} 3'
ck_has "介质错误：点名" "$(cat "$work/err")" "media_errors=3"
cat >"$fixtures/smart-nvme1n1.json" <<'EOF'
{"critical_warning":0,"percent_used":12,"media_errors":0}
EOF

# 3. critical warning：位图非零是控制器自己举手，不需要等它磨到 100%。
cat >"$fixtures/smart-nvme1n1.json" <<'EOF'
{"critical_warning":4,"percent_used":12,"media_errors":0}
EOF
out="$(run 2>"$work/err")"
ck "critical warning：退出码" "$?" 1
ck_has "critical warning：数印出来" "$out" 'cogneva_host_nvme_critical_warning{device="nvme1"} 4'
cat >"$fixtures/smart-nvme1n1.json" <<'EOF'
{"critical_warning":0,"percent_used":12,"media_errors":0}
EOF

# 4. 一块盘读不出来：旧值不许顶上去（这里根本没有旧值），计数要分开。
touch "$fixtures/unreadable-nvme1n1"
out="$(run 2>"$work/err")"
rc=$?
ck "一块读不到：退出码" "$rc" 0
ck_has "一块读不到：发现的盘数不少" "$out" "cogneva_host_nvme_devices 2"
ck_has "一块读不到：读到的只有一块" "$out" "cogneva_host_nvme_readable 1"
ck_not "一块读不到：不发读不到那块的序列" "$out" 'device="nvme1"'
ck_has "一块读不到：理由进 stderr" "$(cat "$work/err")" "nvme1"
rm -f "$fixtures/unreadable-nvme1n1"

# 5. 一块盘都读不到：这与「零块盘健康」同形，必须退 3 且一条序列都不印。
touch "$fixtures/unreadable-nvme0n1" "$fixtures/unreadable-nvme1n1"
out="$(run --prometheus 2>"$work/err")"
ck "全读不到：退出码" "$?" 3
ck "全读不到：prometheus 格式一条都不印" "$out" ""
ck_has "全读不到：理由进 stderr" "$(cat "$work/err")" "nvme-wear"
rm -f "$fixtures/unreadable-nvme0n1" "$fixtures/unreadable-nvme1n1"

# 6. 清单本身是空的：没有 NVMe 的机器与读不到 SMART 的机器不是一回事，但两者都不能
#    印成「零健康」——空清单同样退 3。
printf '{"Devices":[]}\n' >"$fixtures/list.json"
out="$(run 2>"$work/err")"
ck "空清单：退出码" "$?" 3
ck "空清单：一条都不印" "$out" ""
cat >"$fixtures/list.json" <<'EOF'
{"Devices":[{"DevicePath":"/dev/nvme0n1"},{"DevicePath":"/dev/nvme1n1"}]}
EOF

# 7. 清单解析不了：与空清单同形（都是没有盘），但理由要说得出是解析。
printf 'not json at all' >"$fixtures/list.json"
out="$(run 2>"$work/err")"
ck "清单坏：退出码" "$?" 3
ck "清单坏：一条都不印" "$out" ""
cat >"$fixtures/list.json" <<'EOF'
{"Devices":[{"DevicePath":"/dev/nvme0n1"},{"DevicePath":"/dev/nvme1n1"}]}
EOF

# 8. 工具不在：退 3，不是「没有盘」。
out="$(COGNEVA_HOST_NVME_HELPER="$work/does-not-exist" COGNEVA_HOST_NVME_SUDO='' \
    bash "$PRODUCER" 2>"$work/err")"
ck "工具不在：退出码" "$?" 3
ck "工具不在：一条都不印" "$out" ""

# 9. 界不是正整数：退 2（用法错），不是红。
ck "界写成 0：退出码" "$(COGNEVA_HOST_NVME_WEAR_LIMIT=0 run >/dev/null 2>&1; echo $?)" 2

# 10. 界从盘自己的寿命曲线导出：两块盘都通电 2400 小时，磨损 8% 与 12% 就是 0.08 与
#     0.12 %/天，留 90 天提前期之后界分别落在 92.80% 与 89.20%——**两个不同的数**。
cat >"$fixtures/smart-nvme0n1.json" <<'EOF'
{"critical_warning":0,"percent_used":8,"media_errors":0,"power_on_hours":2400,"data_units_written":1000}
EOF
cat >"$fixtures/smart-nvme1n1.json" <<'EOF'
{"critical_warning":0,"percent_used":12,"media_errors":0,"power_on_hours":2400,"data_units_written":2500}
EOF
out="$(run 2>"$work/err")"
ck "导出界：退出码" "$?" 0
ck_has "导出界：慢盘的界" "$out" 'cogneva_host_nvme_wear_headroom_pct{device="nvme0",source="derived"} 84.80'
ck_has "导出界：快盘的界更低" "$out" 'cogneva_host_nvme_wear_headroom_pct{device="nvme1",source="derived"} 77.20'
ck_has "导出界：速率是第二格读数" "$out" 'cogneva_host_nvme_wear_rate_pct_per_day{device="nvme0"} 0.080'
ck_has "导出界：另一块的速率" "$out" 'cogneva_host_nvme_wear_rate_pct_per_day{device="nvme1"} 0.120'
ck_not "导出界：界不再是退路来源" "$out" 'wear_headroom_pct{device="nvme0",source="default"}'
# 写入量：Data Units Written 一格是 1000 × 512 字节，换算成字节发；终生平均写入速率
# 是加速判据的基线，与窗口速率同一条尺子。
ck_has "写入量：累计字节按 512 KB 一格换算" "$out" \
    'cogneva_host_nvme_written_bytes_total{device="nvme0"} 512000000'
ck_has "写入量：另一块的累计字节" "$out" \
    'cogneva_host_nvme_written_bytes_total{device="nvme1"} 1280000000'
ck_has "写入量：终生平均写入速率（字节/天）" "$out" \
    'cogneva_host_nvme_written_bytes_per_day{device="nvme0"} 5120000'
ck_has "写入量：另一块的终生平均" "$out" \
    'cogneva_host_nvme_written_bytes_per_day{device="nvme1"} 12800000'

# 11. 提前期是政策输入，改它界就跟着动：同一块盘，提前期 30 天时界 97.60、180 天时 85.60。
out="$(COGNEVA_HOST_NVME_LEAD_DAYS=30 run 2>/dev/null)"
ck_has "提前期 30：界更晚" "$out" 'cogneva_host_nvme_wear_headroom_pct{device="nvme0",source="derived"} 89.60'
ck_has "提前期 30：政策值本身也发" "$out" 'cogneva_host_nvme_lead_days 30'
out="$(COGNEVA_HOST_NVME_LEAD_DAYS=180 run 2>/dev/null)"
ck_has "提前期 180：界更早" "$out" 'cogneva_host_nvme_wear_headroom_pct{device="nvme0",source="derived"} 77.60'

# 12. 红是按导出界判的，不是按一个固定数：两块盘都磨到 88%，通电 2400 小时的（0.88 %/天）
#     已经越过它自己的界 20.80%，通电 100000 小时的（0.021 %/天）离界 98.10% 还很远。
cat >"$fixtures/smart-nvme0n1.json" <<'EOF'
{"critical_warning":0,"percent_used":88,"media_errors":0,"power_on_hours":2400}
EOF
cat >"$fixtures/smart-nvme1n1.json" <<'EOF'
{"critical_warning":0,"percent_used":88,"media_errors":0,"power_on_hours":100000}
EOF
out="$(run 2>"$work/err")"
ck "按导出界红：退出码" "$?" 1
ck_has "按导出界红：快盘越界" "$out" 'cogneva_host_nvme_wear_headroom_pct{device="nvme0",source="derived"} -67.20'
ck_has "按导出界红：慢盘没越界" "$out" 'cogneva_host_nvme_wear_headroom_pct{device="nvme1",source="derived"} 10.10'
detail="$(cat "$work/err")"
ck_has "按导出界红：点名快盘" "$detail" "nvme0("
ck_not "按导出界红：不点名慢盘" "$detail" "nvme1("

# 13. 刚上机的盘（通电不足 24 小时）没有可用速率：退回 80% 那条固定线，并在 source 上说清。
cat >"$fixtures/smart-nvme0n1.json" <<'EOF'
{"critical_warning":0,"percent_used":1,"media_errors":0,"power_on_hours":12,"data_units_written":10}
EOF
out="$(run 2>/dev/null)"
ck_has "新盘：界是退路" "$out" 'cogneva_host_nvme_wear_headroom_pct{device="nvme0",source="default"} 79.00'
ck_not "新盘：不发速率" "$out" 'cogneva_host_nvme_wear_rate_pct_per_day{device="nvme0"}'
# 写入量的累计值照发：新盘也有写入量，只是还没有「一生平均」这个基线——两件事分开。
ck_has "新盘：累计写入量照发" "$out" 'cogneva_host_nvme_written_bytes_total{device="nvme0"} 5120000'
ck_not "新盘：通电不足一天时没有终生平均基线" "$out" 'cogneva_host_nvme_written_bytes_per_day{device="nvme0"}'

# 14. 覆盖位仍然压过导出：钉了界就照钉的判，但速率照发——钉了界不等于不想看它磨得快不快。
cat >"$fixtures/smart-nvme0n1.json" <<'EOF'
{"critical_warning":0,"percent_used":8,"media_errors":0,"power_on_hours":2400}
EOF
out="$(COGNEVA_HOST_NVME_WEAR_LIMIT=95 run 2>/dev/null)"
ck "覆盖位：退出码" "$?" 0
ck_has "覆盖位：界是钉的那个并说明来源" "$out" 'cogneva_host_nvme_wear_headroom_pct{device="nvme0",source="override"} 87.00'
ck_has "覆盖位：速率照发" "$out" 'cogneva_host_nvme_wear_rate_pct_per_day{device="nvme0"} 0.080'
ck_not "覆盖位：导出的界不出现" "$out" 'source="derived"}'

# 15. 换盘是事件：同一位次上的序列号变了才 +1，第一次见不算，换过之后稳定在 1。
cat >"$fixtures/list.json" <<'EOF'
{"Devices":[{"DevicePath":"/dev/nvme0n1","SerialNumber":"S-AAA"},{"DevicePath":"/dev/nvme1n1","SerialNumber":"S-BBB"}]}
EOF
rm -f "$state"
out="$(run 2>/dev/null)"
ck_has "换盘：第一次见不算换过" "$out" 'cogneva_host_nvme_replacements_total{device="nvme0"} 0'
out="$(run 2>/dev/null)"
ck_has "换盘：没换就是 0" "$out" 'cogneva_host_nvme_replacements_total{device="nvme0"} 0'
cat >"$fixtures/list.json" <<'EOF'
{"Devices":[{"DevicePath":"/dev/nvme0n1","SerialNumber":"S-NEW"},{"DevicePath":"/dev/nvme1n1","SerialNumber":"S-BBB"}]}
EOF
out="$(run 2>/dev/null)"
ck_has "换盘：换了就是 1" "$out" 'cogneva_host_nvme_replacements_total{device="nvme0"} 1'
ck_has "换盘：没换的那块不动" "$out" 'cogneva_host_nvme_replacements_total{device="nvme1"} 0'
out="$(run 2>/dev/null)"
ck_has "换盘：计数只增不减" "$out" 'cogneva_host_nvme_replacements_total{device="nvme0"} 1'

# 16. 状态文件读不懂：这一格**不发**（不拿 0 冒充「没换过」），其余序列照发、退出码照旧。
printf 'this is not json' >"$state"
out="$(run 2>"$work/err")"
ck "状态坏：退出码不受影响" "$?" 0
ck_not "状态坏：不发换盘计数" "$out" 'cogneva_host_nvme_replacements_total'
ck_has "状态坏：理由进 stderr 并点名状态文件" "$(cat "$work/err")" "$state"
ck_has "状态坏：别的序列照发" "$out" 'cogneva_host_nvme_percentage_used{device="nvme0"} 8'
rm -f "$state"

# 17. 状态写不进去（目录只读）：与读不懂同形——不发那一格，但读数照常。换盘计数靠下一拍重试，
#     不能因为它写不了就把整条读数判成读不到。
#     这一格靠 0500 目录造 EACCES，root 不受权限位约束（它照样写得进去）；以 root 跑时
#     这一跑拿不到「写不了」这一档，说「没有样本」，不拿「写进去了」去判「写不进去」的判词。
if [ "$(id -u)" -eq 0 ]; then
    echo "skip  17. 以 root 跑时 0500 目录仍可写——状态写不进去这一档今天没有样本（不是绿）"
else
    mkdir -p "$work/ro"
    chmod 500 "$work/ro"
    out="$(COGNEVA_HOST_NVME_HELPER="$fake" COGNEVA_HOST_NVME_SUDO='' \
        COGNEVA_HOST_NVME_STATE="$work/ro/state.json" bash "$PRODUCER" 2>"$work/err")"
    ck "状态写不了：退出码不受影响" "$?" 0
    ck_not "状态写不了：不发换盘计数" "$out" 'cogneva_host_nvme_replacements_total'
    chmod 700 "$work/ro"
fi

cat >"$fixtures/list.json" <<'EOF'
{"Devices":[{"DevicePath":"/dev/nvme0n1"},{"DevicePath":"/dev/nvme1n1"}]}
EOF
cat >"$fixtures/smart-nvme1n1.json" <<'EOF'
{"critical_warning":0,"percent_used":12,"media_errors":0}
EOF

printf '\ncogneva-nvme-wear-reading: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
