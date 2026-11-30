#!/usr/bin/env bash
# 夹具：读数见证那一面的生产者。钉住的是「接上」与「没接上」的几种冒充：
#   - `absent` 与 `-` 都算没接上，而**取到 0 算接上**（0 是量到的值，不是没量到）；
#   - 面表读不到 / 读面自己读不到 ⇒ 一条序列都不印、退 3，不许印成 0/0 的绿；
#   - 主读数只发一格，逐面那几格放在另一个名字下（否则按名字取会拿回 1,0,1）；
#   - 分母是面表里的面数，不是「接上的面数」也不是登记表里的生产者数。
#
# 注：本文件在 scripts/host/，不在提交门的 must-green 面；门是「改这份读数的人跑它」。
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
READING="$HERE/cogneva-reading-witness-reading.sh"

pass=0; fail=0
ok()  { pass=$((pass + 1)); printf 'ok    - %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL- %s\n' "$1"; [ -n "${2:-}" ] && printf '        期望 %s\n' "$2"; [ -n "${3:-}" ] && printf '        实得 %s\n' "$3"; }

tmp="$(mktemp -d)" || exit 1
trap 'rm -rf "$tmp"' EXIT

run() { # $1 = JSON 夹具路径
    out="$(COGNEVA_READING_WITNESS_JSON="$1" bash "$READING" --prometheus 2>&1)"; rc=$?
}
kvr() { # $1 = JSON 夹具路径，跑 key=value
    out="$(COGNEVA_READING_WITNESS_JSON="$1" bash "$READING" 2>&1)"; rc=$?
}
has() { case "$2" in *"$1"*) return 0 ;; *) return 1 ;; esac; }

doc() { # $1…= "face|first_reading" 若干
    python3 -I - "$@" <<'PY'
import json, sys
faces = []
for spec in sys.argv[1:]:
    face, cell = spec.split("|", 1)
    faces.append({"face": face, "first_reading": cell})
print(json.dumps({"faces": faces, "first_reading_resolved": "-"}, ensure_ascii=False))
PY
}

# 1) 两面都接上：见证 2/2、unresolved 0、退 0。
doc "甲|first_reading=foo=1" "乙|first_reading=bar=0" >"$tmp/a.json"
run "$tmp/a.json"
[ "$rc" -eq 0 ] && ok "都接上 ⇒ 退 0" || bad "都接上 ⇒ 退 $rc" "0" "$rc"
grep -qxF 'reading_producer_consumer_witness{readout="reading_producer_consumer_witness",denominator="face_roster"} 2' < <(printf '%s\n' "$out")\
    && ok "都接上 ⇒ 见证 2，且带 denominator=face_roster" || bad "见证那一格不对" '…} 2' "$out"
grep -qxF 'reading_witness_faces{readout="reading_witness_faces"} 2' < <(printf '%s\n' "$out")\
    && ok "分母是面表里的面数" || bad "分母那格不对" '…} 2' "$out"

# 2) 取到 0 算接上：0 是量到的值，与没量到必须不同形。
doc "甲|first_reading=foo=0" >"$tmp/b.json"
run "$tmp/b.json"
[ "$rc" -eq 0 ] && ok "值 0 ⇒ 仍算接上、退 0" || bad "值 0 被当成没接上：退 $rc" "0" "$rc"
grep -q 'reading_witness_unresolved' < <(printf '%s\n' "$out")&& \
    grep -qxF 'reading_witness_unresolved{readout="reading_witness_unresolved"} 0' < <(printf '%s\n' "$out")\
    && ok "值 0 ⇒ unresolved 0" || bad "值 0 时 unresolved 不是 0" '…} 0' "$out"

# 3) `absent` 与 `-` 都算没接上，且两种分开不了也得都计进去；退 1。
doc "甲|first_reading=foo=absent" "乙|first_reading=-" "丙|first_reading=baz=7" >"$tmp/c.json"
run "$tmp/c.json"
[ "$rc" -eq 1 ] && ok "有面没接上 ⇒ 退 1" || bad "有面没接上 ⇒ 退 $rc" "1" "$rc"
grep -qxF 'reading_producer_consumer_witness{readout="reading_producer_consumer_witness",denominator="face_roster"} 1' < <(printf '%s\n' "$out")\
    && ok "absent 与 - 都不计" || bad "absent/- 被计成接上了" '…} 1' "$out"
grep -qxF 'reading_witness_unresolved{readout="reading_witness_unresolved"} 2' < <(printf '%s\n' "$out")\
    && ok "unresolved 数是 2" || bad "unresolved 不是 2" '…} 2' "$out"
# 逐面那几格在另一个名字下：主读数若也逐面发，按名字取会拿回 1,0,1 而看不出方向。
grep -qxF 'reading_witness_face_resolved{face="甲"} 0' < <(printf '%s\n' "$out")\
    && grep -qxF 'reading_witness_face_resolved{face="丙"} 1' < <(printf '%s\n' "$out")\
    && ok "逐面两格各归各位" || bad "逐面格不对" '甲 0 / 丙 1' "$out"
printf '%s\n' "$out" | grep -c '^reading_producer_consumer_witness{' | grep -qxF '1' \
    && ok "主读数只有一格（多了会被拼成 1,0,1）" || bad "主读数发了不止一格" "1" "$(printf '%s\n' "$out" | grep -c '^reading_producer_consumer_witness{')"

# 4) 面表读空：0/0 会被读成「每一面都接上了」，必须退 3 且一条序列都不印。
printf '{"faces": []}\n' >"$tmp/d.json"
run "$tmp/d.json"
[ "$rc" -eq 3 ] && ok "面表空 ⇒ 退 3" || bad "面表空 ⇒ 退 $rc" "3" "$rc"
[ -z "$out" ] && ok "面表空 ⇒ 一条序列都不印" || bad "面表空却印了输出" "（空）" "$out"

# 5) 读面自己读不到（退 3）⇒ 这一面也是读不到，不是「每一面都没接上」。
cat >"$tmp/reader3.sh" <<'EOS'
#!/usr/bin/env bash
echo 'face_reading_verdict=unread'
exit 3
EOS
chmod +x "$tmp/reader3.sh"
out="$(COGNEVA_READER="$tmp/reader3.sh" bash "$READING" --prometheus 2>&1)"; rc=$?
[ "$rc" -eq 3 ] && ok "读面退 3 ⇒ 本面退 3" || bad "读面退 3 ⇒ 本面退 $rc" "3" "$rc"
[ -z "$out" ] && ok "读面退 3 ⇒ 一条序列都不印（连 HELP 也不印）" || bad "读面退 3 却印了输出" "（空）" "$out"

# 6) 读面退 1（读到红）不算读不到：那份 JSON 是完整的，照常印。
cat >"$tmp/reader1.sh" <<EOS
#!/usr/bin/env bash
cat '$tmp/c.json'
exit 1
EOS
chmod +x "$tmp/reader1.sh"
out="$(COGNEVA_READER="$tmp/reader1.sh" bash "$READING" --prometheus 2>&1)"; rc=$?
[ "$rc" -eq 1 ] && ok "读面退 1 ⇒ 照常印、本面退 1" || bad "读面退 1 ⇒ 本面退 $rc" "1" "$rc"
grep -q 'reading_witness_unresolved{readout="reading_witness_unresolved"} 2' < <(printf '%s\n' "$out")\
    && ok "读面退 1 ⇒ 读数照常出来" || bad "读面退 1 时读数没出来" 'unresolved 2' "$out"

# 7) JSON 坏掉（第一行不是 JSON）⇒ 读不到，退 3，不印。
printf 'this is not json\n' >"$tmp/e.json"
run "$tmp/e.json"
[ "$rc" -eq 3 ] && ok "JSON 坏 ⇒ 退 3" || bad "JSON 坏 ⇒ 退 $rc" "3" "$rc"
[ -z "$out" ] && ok "JSON 坏 ⇒ 不印" || bad "JSON 坏却印了输出" "（空）" "$out"

# 7b) `quiet` 算接上：名字接上了、只是这一刻没有值（生产者在按设计沉默，比如混合滚动时
#     「现网差几笔」不肯编一个数）。它与 `absent` 不同形，也就不该让这一面掉一格——掉了
#     一格，读数正确性那面的判据会把它读成「这一面掉线」，红十分钟。
doc "甲|first_reading=foo=quiet" "乙|first_reading=bar=1" >"$tmp/q.json"
run "$tmp/q.json"
[ "$rc" -eq 0 ] && ok "quiet 算接上 ⇒ 退 0" || bad "quiet 被当成没接上：退 $rc" "0" "$rc"
grep -qxF 'reading_producer_consumer_witness{readout="reading_producer_consumer_witness",denominator="face_roster"} 2' < <(printf '%s\n' "$out")\
    && ok "quiet 算接上 ⇒ 见证仍是 2/2" || bad "quiet 让见证掉了" '…} 2' "$out"
kvr "$tmp/q.json"
grep -qxF 'reading_witness_face_resolved=1 face=甲' < <(printf '%s\n' "$out")\
    && ok "quiet 那一面逐面那格是 1" || bad "quiet 的逐面格是 0" 'face=甲 1' "$out"

# 8) key=value 模式与暴露格式同一份结论（不能各算一遍得出两个数）。
kvr "$tmp/c.json"
grep -qxF 'reading_producer_consumer_witness=1' < <(printf '%s\n' "$out")\
    && grep -qxF 'reading_witness_unresolved=2' < <(printf '%s\n' "$out")\
    && ok "key=value 与暴露格式同数" || bad "两种输出模式不同数" 'witness=1 unresolved=2' "$out"

printf '\n%d ok, %d fail\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
