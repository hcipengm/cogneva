#!/usr/bin/env bash
# principle: feedback_an_exit_code_is_a_vocabulary_so_an_unhandled_argument_speaks_a_verdict
# 夹具：十二个面里此刻有几面真打通了。
#
# 这一条读数最容易写成的三种假绿，都在下面钉住：
# - 判据脚本没判（rc=3、或一行判词都没出来）时印 `faces_up=0`：0 会被读成「一面都没通」，
#   而真答案是「这一跑什么都没判」——两者的修法相反；
# - 只印分子不印分母：表被删掉几行会让通过率凭空变好，`faces_total` 必须单列；
# - 把 `--list` 自己的退出码转述成判词：`--list` 有失败也退 0，拿它当「全通」就是假绿。
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
READING="$HERE/cogneva-face-acceptance-reading.sh"

pass=0
fail=0
ok() { pass=$((pass + 1)); printf 'ok    %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '%s\n' "$2" | sed 's/^/        /'; return 0; }
has() { case "$2" in *"$1"*) return 0 ;; *) return 1 ;; esac; }

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

# 桩判据：按 $1 吐出判词行，按 $2 退码。判词行的形状与真 gate 的 `--list` 一致。
gate() {
    printf '#!/usr/bin/env bash\ncat <<"EOF"\n%s\nEOF\nexit %s\n' "$1" "$2" >"$TMP/gate.sh"
}

run() { # $1 = 模式（可空）
    out="$(COGNEVA_FACE_LINKS_GATE="$TMP/gate.sh" COGNEVA_FACE_ACCEPTANCE_ROOT="$TMP" \
           timeout 30 bash "$READING" ${1:+"$1"} 2>&1)"
    rc=$?
}

# --- 1. 两面都通 ⇒ 0，分子分母对上 -------------------------------------------
gate 'up	甲
up	乙' 0
run
if [ "$rc" -eq 0 ] && has 'faces_up=2' "$out" && has 'faces_total=2' "$out" && has 'faces_down=0' "$out"; then
    ok "1 全通 ⇒ 0，faces_up=2/2"
else
    bad "1 全通应退 0 且印 2/2，实得 rc=$rc：$out"
fi

# --- 2. 一面没通 ⇒ 1，并点名是哪一面缺什么 --------------------------------------
gate 'up	甲
not-up	乙	no_consumer unlanded:scripts/x.sh' 1
run
if [ "$rc" -eq 1 ] && has 'faces_up=1' "$out" && has 'faces_down=1' "$out" && has '乙:no_consumer' "$out"; then
    ok "2 一面没通 ⇒ 1，点名面与缺口"
else
    bad "2 应退 1 并点名乙缺什么，实得 rc=$rc：$out"
fi

# --- 3. prometheus 模式：逐面 0/1 + 分母 --------------------------------------
run --prometheus
if [ "$rc" -eq 1 ] \
    && has 'cogneva_face_up{face="甲"} 1' "$out" \
    && has 'cogneva_face_up{face="乙"} 0' "$out" \
    && has 'cogneva_face_acceptance_faces 2' "$out" \
    && has 'cogneva_face_acceptance_rows{verdict="up"} 1' "$out"; then
    ok "3 prometheus：逐面 0/1，分母单列一格"
else
    bad "3 prometheus 输出不对，实得 rc=$rc：$out"
fi

# --- 4. 判据脚本说「什么都没判」⇒ 3，且一条序列都不印 --------------------------
gate 'x' 3
run --prometheus
if [ "$rc" -eq 3 ] && ! has 'cogneva_face_up' "$out"; then
    ok "4 gate rc=3 ⇒ 本身退 3，不印序列"
else
    bad "4 gate 没判时应退 3 且一条序列都不印，实得 rc=$rc：$out"
fi

# --- 5. 判词一行都没出来 ⇒ 3（不是「0 面通过」）--------------------------------
gate '' 0
run
if [ "$rc" -eq 3 ] && has 'unreadable' "$out"; then
    ok "5 空判词 ⇒ 3，不拿 0 冒充"
else
    bad "5 空判词应退 3 并说 unreadable，实得 rc=$rc：$out"
fi

# --- 6. 判据脚本不在 ⇒ 3 ------------------------------------------------------
out="$(COGNEVA_FACE_LINKS_GATE="$TMP/nope.sh" timeout 30 bash "$READING" 2>&1)"
rc=$?
if [ "$rc" -eq 3 ] && has 'unreadable' "$out"; then
    ok "6 判据脚本不在 ⇒ 3"
else
    bad "6 判据脚本不在应退 3，实得 rc=$rc：$out"
fi

# --- 7. `--list` 有失败也退 0 时，读数仍按判词判红 ---------------------------
# 这一格防的是「把 gate 的退出码当判词」：真 gate 的 `--list` 恒退 0（它只印判词），
# 若这条读数偷懒转述那个 0，一条全红的面也会读成绿。
gate 'not-up	甲	unfilled' 0
run
if [ "$rc" -eq 1 ] && has 'faces_up=0' "$out"; then
    ok "7 --list 退 0 但判词全红 ⇒ 读数仍退 1"
else
    bad "7 应不看 gate 退出码、按判词判红，实得 rc=$rc：$out"
fi

# --- 8. 不认识的参数 ⇒ 2（用法错，不是「这一面没通」）------------------------
# 聚合器的夹具对登记表里每一份生产者跑 `--serve`，要求退 2：端口只归聚合器。参数分支没
# 处理时脚本会顺着默认模式跑完并退 1，读起来像「有面没打通」——两种修法相反。
gate 'up	甲' 0
out="$(COGNEVA_FACE_LINKS_GATE="$TMP/gate.sh" COGNEVA_FACE_ACCEPTANCE_ROOT="$TMP" \
       timeout 30 bash "$READING" --serve 2>&1)"
rc=$?
if [ "$rc" -eq 2 ]; then
    ok "8 不认识的参数 ⇒ 2，不冒充判词"
else
    bad "8 --serve 应退 2（用法错），实得 rc=$rc：$out"
fi

# --- 9. 只有 `unlanded` ⇒ 算「等落地」，不算「没做完」---------------------------
# 截止时刻这两类的处置相反：「没做完」按交付令下线，「做完但不在 HEAD」是延迟上线。
# 合成一个 faces_down 时读的人只能看到「没通」。2026-10-20 实测十面 not-up 里有七面是纯排队。
gate 'up	甲
not-up	乙	unlanded:scripts/x.sh' 1
run
if [ "$rc" -eq 1 ] && has 'faces_waiting_land=1' "$out" && has 'faces_unbuilt=0' "$out" && has 'faces_unclassified=0' "$out"; then
    ok "9 只缺落地 ⇒ 记 waiting_land，不记 unbuilt"
else
    bad "9 只缺落地应记 waiting_land=1/unbuilt=0，实得 rc=$rc：$out"
fi

# --- 10. 缺环与卡落地同时存在 ⇒ 记「没做完」（缺环优先）-------------------------
gate 'not-up	乙	unfilled missing_ring:消费者 unlanded:scripts/x.sh' 1
run
if [ "$rc" -eq 1 ] && has 'faces_unbuilt=1' "$out" && has 'faces_waiting_land=0' "$out"; then
    ok "10 缺环优先：同时卡着落地也先记 unbuilt"
else
    bad "10 应记 unbuilt=1/waiting_land=0，实得 rc=$rc：$out"
fi

# --- 11. 认不出的判词 ⇒ 自己一桶，不许塞进上面两桶 ------------------------------
# 塞进 waiting_land 会把「判不了」读成「快好了」；塞进 unbuilt 会拿一个没读懂的词去下线一面。
gate 'not-up	乙	whatever_new_reason' 1
run
if [ "$rc" -eq 1 ] && has 'faces_unclassified=1' "$out" && has 'faces_unbuilt=0' "$out" && has 'faces_waiting_land=0' "$out"; then
    ok "11 认不出的判词记 unclassified，不冒充另外两类"
else
    bad "11 应记 unclassified=1 且另两桶为 0，实得 rc=$rc：$out"
fi

# --- 12. 三桶在 prometheus 面上逐格印，且相加等于 not_up ------------------------
gate 'up	甲
not-up	乙	unlanded:scripts/x.sh
not-up	丙	unfilled
not-up	丁	whatever_new_reason' 1
run --prometheus
if [ "$rc" -eq 1 ] \
    && has 'cogneva_face_acceptance_not_up_by_cause{cause="unbuilt"} 1' "$out" \
    && has 'cogneva_face_acceptance_not_up_by_cause{cause="waiting_land"} 1' "$out" \
    && has 'cogneva_face_acceptance_not_up_by_cause{cause="unclassified"} 1' "$out"; then
    ok "12 prometheus 逐因印三格，三格相加=3=not_up"
else
    bad "12 三因应各 1 且合计等于 not_up，实得 rc=$rc：$out"
fi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
