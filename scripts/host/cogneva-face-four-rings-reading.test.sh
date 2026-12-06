#!/usr/bin/env bash
# `cogneva-face-four-rings-reading.sh` 的离线测试：四个正主全换成夹具，名册也换成夹具。
#
# 这条读数只做一件事——把四个正主按面名合流——所以它唯二容易做错的地方都在「合流」上：
# 一是把正主的**退出码**当成它的结论（正主用退 1／2 说「读到了，而且有面判红」），
# 二是把**没量到**写成 0（于是「读面今天没跑起来」长得像「十三面全断环」）。2026-10-28
# 第一版两条都犯了，13 面各缺两环、缺口被读成没量到而齐的地方反而读成缺口——那一拍的
# 输出是 `judged=0 unread_rings=26`，看着像系统烂了，其实只是 join 写错了。每一格钉一条。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-face-four-rings-reading.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

pass=0
fail=0
ok() { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$1"; fail=$((fail + 1)); }

work=$(mktemp -d)
trap 'rm -rf "${work}"' EXIT

# 一套夹具：名册（两面 + 一条横切线）＋三个正主，**默认全绿**，每一格只改自己那一样。
# 横切线放在名册里是故意的：它第 2 列是 `cross`，既不该进分母，也不该被算成「名册外的面」。
setup() { # <案子名>
    local d="${work}/$1"
    mkdir -p "$d"
    cat >"$d/faces.tsv" <<'TSV'
# 夹具名册
甲面	face	owner	-	-	-	-	-	-	series_a	-	-	-
乙面	face	owner	-	-	-	-	-	-	series_b	-	-	-
横切线	cross	owner	-	-	-	-	-	-	series_c	-	-	-
TSV
    cat >"$d/witness.sh" <<'SH'
#!/usr/bin/env bash
for f in 甲面 乙面 横切线; do printf 'reading_witness_face_resolved{face="%s"} 1\n' "$f"; done
exit 0
SH
    cat >"$d/consumer.sh" <<'SH'
#!/usr/bin/env bash
for f in 甲面 乙面 横切线; do printf 'face_first_reading_consumer{face="%s"} 1\n' "$f"; done
exit 0
SH
    cat >"$d/governance.sh" <<'SH'
#!/usr/bin/env bash
printf '{"faces":[{"face":"甲面","first_reading":"series_a=3","first_reading_fail":"clear"},'
printf '{"face":"乙面","first_reading":"series_b=0","first_reading_fail":"hold"},'
printf '{"face":"横切线","first_reading":"series_c=1","first_reading_fail":"clear"}]}\n'
exit 0
SH
    printf '%s\n' "$d"
}

run_case() { # <dir> [模式]
    local d="$1" mode="${2:-}"
    COGNEVA_FOUR_RINGS_FACES="$d/faces.tsv" \
        COGNEVA_FOUR_RINGS_WITNESS="$d/witness.sh" \
        COGNEVA_FOUR_RINGS_CONSUMER="$d/consumer.sh" \
        COGNEVA_FOUR_RINGS_GOVERNANCE="$d/governance.sh" \
        bash "$script" $mode 2>"$d/err"
}

field() { # <输出文件> <键>
    sed -n "s/^$2=//p" "$1" | head -1
}

# 一格：某面某环的值，从 key=value 那一行里取。
ring_of() { # <输出文件> <面> <环>
    awk -v f="$2" -v r="$3" '$0 ~ "^face=" f " " {
        for (i = 2; i <= NF; i++) { split($i, kv, "="); if (kv[1] == r) { print kv[2] } }
    }' "$1"
}

# ---- 1. 四环全在：分母是**面**行（2），横切线不进分母 -------------------------------
d=$(setup all-green)
out="$d/out"
run_case "$d" >"$out"
[ "$(field "$out" face_four_rings_faces)" = 2 ] \
    && ok "分母只数 face 行（2），横切线不进分母" \
    || bad "分母把横切线也数进去了：$(field "$out" face_four_rings_faces)"
[ "$(field "$out" face_four_rings_complete)" = 2 ] && [ "$(field "$out" face_four_rings_judged)" = 2 ] \
    && ok "四环全在时 complete=judged=faces" \
    || bad "四环全在却没读成齐：complete=$(field "$out" face_four_rings_complete) judged=$(field "$out" face_four_rings_judged)"
[ "$(field "$out" face_four_rings_off_roster)" = 0 ] \
    && ok "名册上的横切线报了也不算「名册外的面」" \
    || bad "横切线被算成了名册外的面：off_roster=$(field "$out" face_four_rings_off_roster)"
[ "$(ring_of "$out" 甲面 producer)" = 1 ] && [ "$(ring_of "$out" 甲面 reading)" = 1 ] \
    && [ "$(ring_of "$out" 甲面 criterion)" = 1 ] && [ "$(ring_of "$out" 甲面 consumer)" = 1 ] \
    && ok "四个比特各自从它的正主取到 1" \
    || bad "四个比特没齐：$(grep '^face=甲面' "$out")"
grep -q '^face=甲面 .* gap=-$' "$out" \
    && ok "四环全在的面 gap 印 '-'（缺口为空，不是没量到）" \
    || bad "gap 格不对：$(grep '^face=甲面' "$out")"

# ---- 2. 缺口：一面 consumer=0 ⇒ 点得出是哪一环，且拉低 complete 而不动 judged ---------
d=$(setup gap-consumer)
cat >"$d/consumer.sh" <<'SH'
#!/usr/bin/env bash
printf 'face_first_reading_consumer{face="甲面"} 0\nface_first_reading_consumer{face="乙面"} 1\n'
exit 0
SH
out="$d/out"
run_case "$d" >"$out"
[ "$(ring_of "$out" 甲面 consumer)" = 0 ] \
    && ok "消费者那环的 0 原样落到这一面上" \
    || bad "consumer=0 没落到面上：$(grep '^face=甲面' "$out")"
grep -q '^face=甲面 .* gap=consumer$' "$out" \
    && ok "gap 点名缺的是消费者那一环（不是只印一个数）" \
    || bad "gap 没点名：$(grep '^face=甲面' "$out")"
[ "$(field "$out" face_four_rings_complete)" = 1 ] && [ "$(field "$out" face_four_rings_judged)" = 2 ] \
    && ok "缺口拉低 complete，不动 judged（齐与量到过是两件事）" \
    || bad "complete/judged 没分开：complete=$(field "$out" face_four_rings_complete) judged=$(field "$out" face_four_rings_judged)"
run_case "$d" --prometheus >"$d/prom"
grep -qx 'face_four_rings{face="甲面",ring="consumer"} 0' "$d/prom" \
    && ok "两模式说同一件事（prometheus 侧也印这一面这一环的 0）" \
    || bad "prometheus 模式没印这一面的 0：$(grep 'ring="consumer"' "$d/prom")"

# ---- 3. 一个正主读不到 ⇒ 它那几环是 `?`，不是 0 --------------------------------
# 这是第一版真犯过的错的对偶：那时把退 1（读到了、有面判红）读成读不到，于是缺口凭空出现。
# 反过来把读不到读成 0 更糟——「读面今天没跑起来」会长得像「十三面全断环」。
d=$(setup consumer-unread)
printf '#!/usr/bin/env bash\necho "consumer is not readable" >&2\nexit 3\n' >"$d/consumer.sh"
out="$d/out"
run_case "$d" >"$out"
rc=$?
[ "$rc" = 0 ] \
    && ok "一个正主读不到仍是「量到了」（其余三环有值，退 0；退 3 只留给四环全读不到）" \
    || bad "一个正主读不到就整体退 $rc——把部分读不到读成了整体读不到"
[ "$(ring_of "$out" 甲面 consumer)" = "?" ] \
    && ok "读不到的那一环印 '?'（既不是 0 也不是 1）" \
    || bad "读不到的那一环印成了 '$(ring_of "$out" 甲面 consumer)'"
[ "$(ring_of "$out" 甲面 producer)" = 1 ] \
    && ok "其余三环不受影响（一格读不到不许染指别的环）" \
    || bad "一格读不到把别的环也带成了 $(ring_of "$out" 甲面 producer)"
[ "$(field "$out" face_four_rings_unread_rings)" = 2 ] \
    && ok "没量到的环数按 faces×1 计（2 面各 1 环）" \
    || bad "没量到的环数不对：$(field "$out" face_four_rings_unread_rings)"
[ "$(field "$out" face_four_rings_complete)" = 0 ] \
    && ok "'?' 不算齐（complete=0）" \
    || bad "'?' 被算成了齐：complete=$(field "$out" face_four_rings_complete)"
run_case "$d" --prometheus >"$d/prom"
grep -q 'ring="consumer"' "$d/prom" \
    && bad "没量到的环在 prometheus 侧印了样点：$(grep 'ring="consumer"' "$d/prom")" \
    || ok "没量到的环一个样点都不印（缺席是它自己的形状，不是 0）"

# ---- 4. 正主退 1／2 是「读到了、有面判红」，不是读不到 ------------------------------
d=$(setup governance-red)
printf '%s\n' '#!/usr/bin/env bash' \
    'printf "%s\n" "{\"faces\":[{\"face\":\"甲面\",\"first_reading\":\"series_a=3\",\"first_reading_fail\":\"hold\"}]}"' \
    'echo "有面判红" >&2' 'exit 1' >"$d/governance.sh"
out="$d/out"
run_case "$d" >"$out"
[ "$(ring_of "$out" 甲面 criterion)" = 1 ] \
    && ok "读面退 1（有面判红）仍算量到了：判据那一环有值" \
    || bad "读面退 1 被当成了读不到：criterion=$(ring_of "$out" 甲面 criterion)"
[ "$(ring_of "$out" 乙面 reading)" = "?" ] \
    && ok "读面没报的面印 '?'（不许替它补一个 0）" \
    || bad "读面没报的面被补成了 $(ring_of "$out" 乙面 reading)"

# ---- 5. 取值／判据两环的三种形状能分开 -------------------------------------------
d=$(setup shapes)
# 缩进过的 JSON 也是同一份文档：按整段解，不按第一行解（第一版按第一行解，把缩进过的读成
# 「读不到」，于是每一面凭空多两个 `?`）。
cat >"$d/governance.sh" <<'SH'
#!/usr/bin/env bash
cat <<'JSON'
{"faces": [
  {"face": "甲面", "first_reading": "series_a=absent", "first_reading_fail": "-"},
  {"face": "乙面", "first_reading": "series_b=0", "first_reading_fail": "unread"}
]}
JSON
exit 0
SH
out="$d/out"
run_case "$d" >"$out"
[ "$(ring_of "$out" 甲面 reading)" = 0 ] && [ "$(ring_of "$out" 甲面 criterion)" = 0 ] \
    && ok "取值取不到（absent）与判据没写（'-'）各记 0，不互相顶替" \
    || bad "absent／'-' 没读成缺口：$(grep '^face=甲面' "$out")"
[ "$(ring_of "$out" 乙面 reading)" = 1 ] \
    && ok "值是 0 也算取到（0 是读数，不是缺席）" \
    || bad "值 0 被读成了取不到"
[ "$(ring_of "$out" 乙面 criterion)" = 1 ] \
    && ok "判据写着但这一拍 unread 仍算「写了判据」" \
    || bad "unread 被读成了没写判据"

# ---- 6. 名册外／名册读不到／四环全读不到 -----------------------------------------
d=$(setup off-roster)
printf '%s\n' '#!/usr/bin/env bash' \
    'printf "%s\n" "{\"faces\":[{\"face\":\"丙面\",\"first_reading\":\"series_x=1\",\"first_reading_fail\":\"clear\"}]}"' \
    'exit 0' >"$d/governance.sh"
out="$d/out"
run_case "$d" >"$out"
[ "$(field "$out" face_four_rings_off_roster)" = 1 ] \
    && ok "读面报了名册上根本没有的面：单独计数，不吞掉也不进分母" \
    || bad "名册外的面被吞了：off_roster=$(field "$out" face_four_rings_off_roster)"
[ "$(field "$out" face_four_rings_faces)" = 2 ] \
    && ok "名册外的面不进分母" \
    || bad "名册外的面进了分母：$(field "$out" face_four_rings_faces)"

d=$(setup no-roster)
rm -f "$d/faces.tsv"
run_case "$d" >"$d/out"
rc=$?
# 读不到时 key=value 侧只留 `measured=0` 一行（与同族的消费者读数同一个形状），
# prometheus 侧一个样点都不印：印 `face_four_rings{…} 0` 会被读成「十三面全断环」。
[ "$rc" = 3 ] && [ "$(wc -l <"$d/out")" = 1 ] && [ "$(field "$d/out" face_four_rings_measured)" = 0 ] \
    && ok "名册读不到 ⇒ 退 3，只印 measured=0（印 0 会被读成十三面全断环）" \
    || bad "名册读不到时的形状不对：rc=$rc 输出=$(head -2 "$d/out" | tr '\n' ' ')"
run_case "$d" --prometheus >"$d/prom"
[ ! -s "$d/prom" ] \
    && ok "名册读不到时 prometheus 侧一个样点都不印" \
    || bad "名册读不到却印了样点：$(head -2 "$d/prom" | tr '\n' ' ')"

d=$(setup none-readable)
for s in witness consumer governance; do
    printf '#!/usr/bin/env bash\necho unreadable >&2\nexit 3\n' >"$d/$s.sh"
done
run_case "$d" >"$d/out"
rc=$?
[ "$rc" = 3 ] && [ "$(wc -l <"$d/out")" = 1 ] \
    && ok "四环一处都取不回来 ⇒ 退 3，只印 measured=0" \
    || bad "四环全读不到时的形状不对：rc=$rc 输出=$(head -2 "$d/out" | tr '\n' ' ')"

printf '\n%s 格：%d 通过 / %d 失败\n' "$((pass + fail))" "$pass" "$fail"
[ "$fail" -eq 0 ]
