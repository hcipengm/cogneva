#!/usr/bin/env bash
# `cogneva-reading-witness-reading.sh` 的离线标本：面表名字与名册序列的对数。
#
# 判的是「面表第 10 列那个名字在名册里接上没有」，三态：1 接了、0 没接、读不到面表/名册
# 退 3（一面都没判，不是「都没接」）。横切线（第 2 列 cross）不进结果。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="$here/cogneva-reading-witness-reading.sh"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

pass=0
fail=0
ok() { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  - %s\n' "$1" >&2; fail=$((fail + 1)); }

faces() { # 13 列：序号 类型 …（第 10 列 first_reading）
    cat >"$work/faces.tsv" <<'TSV'
甲面	face	owner	-	-	-	-	-	-	series_a	-	-	-
乙面	face	owner	-	-	-	-	-	-	series_b	-	-	-
横切线	cross	owner	-	-	-	-	-	-	series_c	-	-	-
TSV
}

roster() { # $1 = 退出码；名册的四列
    printf '#!/usr/bin/env bash\ncat <<"ROWS"\n%s\nROWS\n' "$2" >"$work/roster.sh"
    printf 'exit %s\n' "$1" >>"$work/roster.sh"
    chmod +x "$work/roster.sh"
}

run() { # [--prometheus]
    COGNEVA_READINGS_DECLARED="$work/roster.sh" COGNEVA_FACES_TABLE="$work/faces.tsv" \
        bash "$script" "$@" 2>"$work/err"
}

faces
roster 0 $'a\tx\tn\t"series_a,cogneva_other"\nb\ty\tn\tseries_c'
out="$(run --prometheus)"
if printf '%s\n' "$out" | grep -qxF 'reading_witness_face_resolved{face="甲面"} 1'; then
    ok "甲面：series_a 在名册里 ⇒ 1"
else
    bad "甲面没判成 1：$out"
fi
if printf '%s\n' "$out" | grep -qxF 'reading_witness_face_resolved{face="乙面"} 0'; then
    ok "乙面：series_b 不在名册里 ⇒ 0"
else
    bad "乙面没判成 0：$out"
fi
if printf '%s\n' "$out" | grep -q '横切线'; then
    bad "横切线不该进结果：$out"
else
    ok "横切线（cross）不进结果"
fi

# key-value 那一支同源：人名那一行是 `<面>\t<0|1>`。
kv="$(run)"
if printf '%s\n' "$kv" | grep -qxF $'甲面\t1'; then ok "key-value：甲面 1"; else bad "key-value 甲面：$kv"; fi

# 四环那一路递 json 进来：不读面表，按 json 里的 first_reading 判。
cat >"$work/gov.json" <<'JSON'
{"faces":[{"face":"甲面","first_reading":"series_a=3"},{"face":"乙面","first_reading":"series_b=0"}]}
JSON
json_out="$(COGNEVA_READINGS_DECLARED="$work/roster.sh" COGNEVA_READING_WITNESS_JSON="$work/gov.json" \
    bash "$script" --prometheus 2>"$work/err")"
if printf '%s\n' "$json_out" | grep -qxF 'reading_witness_face_resolved{face="甲面"} 1' \
    && printf '%s\n' "$json_out" | grep -qxF 'reading_witness_face_resolved{face="乙面"} 0'; then
    ok "读面 json：first_reading 的等号左边参与对数"
else
    bad "读面 json 没判：$json_out"
fi

# 名册读不到：3，不是「都没接」。
roster 3 'boom'
set +e
run --prometheus >/dev/null 2>"$work/err"; rc=$?
set -e
if [ "$rc" -eq 3 ]; then ok "名册读不到 ⇒ 3"; else bad "名册读不到退了 $rc，应为 3"; fi
if grep -q '名册读不到' "$work/err"; then ok "说清是名册读不到"; else bad "没点名：$(cat "$work/err")"; fi

# 面表为空：3。
: >"$work/faces.tsv"
roster 0 $'a\tx\tn\tseries_a'
set +e
run --prometheus >/dev/null 2>"$work/err"; rc=$?
set -e
if [ "$rc" -eq 3 ]; then ok "没有面行 ⇒ 3"; else bad "没有面行退了 $rc，应为 3"; fi

printf '\nprinciple-reading-witness-reading.test: %s passed, %s failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
