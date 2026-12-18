#!/usr/bin/env bash
# 夹具：面名的正本与树内载体对不对得上。
#
# 这一条读数最容易写成的四种假绿，都在下面钉住：
# - 载体扫到 0 个文件就报对齐：什么都没扫到与「都申报了」在读数上逐字同形；
# - 把测试夹具里的面名当申报：夹具是副本，一次改名后旧名字还在，`uncovered` 会假性归零；
# - 欠账当成一个总数：总数为 2 时随便哪两个面都可以没有规则，豁免说不出给的是谁；
#   所以欠账按面名登记（`carrier` 豁免），没被豁免的面一律算涨过；
# - 正本有坏行时照印两个计数：残缺的分母会冒充「只差几条」。
#
# 豁免从图里读（`carrier` 那一型：面、理由、到期日）；夹具用 `COGNEVA_FACE_CARRIERS_FILE`
# 注入一份同样的行。到期日当天仍在效，次日起不再豁免。
set -uo pipefail
# Generated observability tree: regenerate at read time (never committed).
_obs_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
while [ "${_obs_root}" != "/" ] && [ ! -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; do
  _obs_root="$(dirname "${_obs_root}")"
done
if [ -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; then
  bash "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" --ensure "${_obs_root}" >/dev/null 2>&1 || true
fi

# 夹具自己建仓、自己 add：外壳若导出索引（提交门就是这么跑夹具的），这些写会落进
# 别人正在提交的那一笔。文件作用域内摘掉，不是每条命令各加一次。
unset GIT_INDEX_FILE COGNEVA_COMMIT_INDEX

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
READING="$HERE/cogneva-face-symmetry-reading.sh"
# 面表读法住在公开仓；夹具把 COGNEVA_REPO 指向假树，读法仍要来自真检出。
REAL_HELPER="$(bash -c '. "$1"; cogneva_repo_path' _ "$HERE/../principles/cogneva-repo.sh" 2>/dev/null)/scripts/faces-table.sh"

pass=0
fail=0
ok() { pass=$((pass + 1)); printf 'ok    %s\n' "$1"; }
bad() { fail=$((fail + 1)); printf 'FAIL  %s\n' "$1"; [ -n "${2:-}" ] && printf '%s\n' "$2" | sed 's/^/        /'; return 0; }
has() { case "$2" in *"$1"*) return 0 ;; *) return 1 ;; esac; }
hasnt() { case "$2" in *"$1"*) return 1 ;; *) return 0 ;; esac; }

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
REPO="$TMP/repo"
TABLE="$TMP/faces.tsv"

fresh_repo() {
    rm -rf "$REPO"
    mkdir -p "$REPO"
    git -C "$REPO" init -q
}
add() { # $1 = 相对路径，$2 = 内容
    mkdir -p "$REPO/$(dirname "$1")"
    printf '%s\n' "$2" >"$REPO/$1"
    git -C "$REPO" add -- "$1"
}
table() { printf '%s\n' "$@" >"$TABLE"; }

EMPTY_CARRIERS="$TMP/carriers-empty.tsv"
: >"$EMPTY_CARRIERS"
run() {
    out="$(COGNEVA_REPO="$REPO" COGNEVA_FACES_TABLE_HELPER="$REAL_HELPER" COGNEVA_FACES_TABLE="$TABLE" \
           COGNEVA_FACE_CARRIERS_FILE="${CARRIERS:-$EMPTY_CARRIERS}" \
           timeout 30 bash "$READING" ${1:+"$1"} 2>&1)"
    rc=$?
}

# 一个最小但真实的载体：YAML 规则里挂一个面，JSON 规则表里挂另一个面。
base_carriers() {
    add deploy/observability/manifests/15-rules.yaml '# 规则
      - alert: A
        expr: up
        labels:
          cogneva_io_face: "变更管理"'
    add deploy/assets/files/cogneva.json '{"observability":{"infra_watch":{"rules":[{"name":"B","face":"通信"}]}}}'
}

# --- 1. 两侧对齐 ⇒ 0 ---------------------------------------------------------
fresh_repo
base_carriers
table '# 两个面' '变更管理	face' '通信	face'
run
if [ "$rc" -eq 0 ] && has 'measured=1 declared=2 carried=2' "$out" && has 'unknown=0 uncovered=0' "$out"; then
    ok "1 两侧对齐 ⇒ rc=0，unknown=0"
else
    bad "1 两侧对齐应 rc=0" "rc=$rc out=$out"
fi

# --- 2. 载体多出一个正本不认的名字 ⇒ 1，且点名 --------------------------------
fresh_repo
base_carriers
add deploy/observability/manifests/16-more.yaml '        cogneva_io_face: 幽灵面'
table '# 两个面' '变更管理	face' '通信	face'
run
if [ "$rc" -eq 1 ] && has 'unknown=1' "$out" && has 'unknown_member face=幽灵面' "$out"; then
    ok "2 载体多出的名字 ⇒ rc=1，逐条点名"
else
    bad "2 载体多出的名字应 rc=1 并点名" "rc=$rc out=$out"
fi

# --- 3. uncovered 涨过欠账 ⇒ 1 ----------------------------------------------
fresh_repo
base_carriers
table '# 三个面，其中一个还没规则' '变更管理	face' '通信	face' '端到端演练	cross'
run
if [ "$rc" -eq 1 ] && has 'uncovered=1 uncovered_excess=1' "$out" && has 'uncovered_member face=端到端演练' "$out"; then
    ok "3 没有规则的面涨过欠账 ⇒ rc=1"
else
    bad "3 没有规则的面应 rc=1" "rc=$rc out=$out"
fi

# --- 4. uncovered 被按名字豁免 ⇒ 0（豁免是写下来的账，不是每天的新闻） --------
table '# 三个面' '变更管理	face' '通信	face' '端到端演练	cross'
printf 'carrier\t端到端演练\t还没有人写这条规则\t2999-01-01\n' >"$TMP/carriers-live.tsv"
CARRIERS="$TMP/carriers-live.tsv"
run
if [ "$rc" -eq 0 ] && has 'uncovered=1 uncovered_excess=0' "$out" && has 'ceiling=1' "$out" \
   && has 'carrier_source=file' "$out"; then
    ok "4 按名字豁免的 uncovered ⇒ rc=0"
else
    bad "4 被豁免的 uncovered 应 rc=0" "rc=$rc out=$out"
fi
CARRIERS=""

# --- 4b. 豁免过期 ⇒ 不再豁免（到期是这把豁免唯一的自动出口） -------------------
printf 'carrier\t端到端演练\t还没有人写这条规则\t2020-01-01\n' >"$TMP/carriers-expired.tsv"
CARRIERS="$TMP/carriers-expired.tsv"
run
if [ "$rc" -eq 1 ] && has 'carrier_expired=1' "$out" && has 'uncovered_excess=1' "$out" \
   && has 'unexempted_member face=端到端演练' "$out"; then
    ok "4b 过期豁免不再豁免，且计入 expired ⇒ rc=1"
else
    bad "4b 过期豁免应不再豁免" "rc=$rc out=$out"
fi
CARRIERS=""

# --- 5. 豁免点到名册不认的面 ⇒ 红（一条给不存在的人发的豁免会遮住下一个面） ----
table '变更管理	face' '通信	face'
printf 'carrier\t幽灵面\t不存在\t2999-01-01\n' >"$TMP/carriers-stale.tsv"
CARRIERS="$TMP/carriers-stale.tsv"
run
if [ "$rc" -eq 1 ] && has 'carrier_stale=1' "$out" && has 'carrier_stale_member face=幽灵面' "$out"; then
    ok "5 豁免点到不存在的面 ⇒ rc=1 并点名"
else
    bad "5 stale 豁免应 rc=1" "rc=$rc out=$out"
fi
CARRIERS=""

# --- 5b. 豁免行的形状不对 ⇒ 3（读不到不是「没有豁免」） ------------------------
printf 'carrier\t变更管理\t缺到期日\n' >"$TMP/carriers-bad.tsv"
CARRIERS="$TMP/carriers-bad.tsv"
run
if [ "$rc" -eq 3 ] && hasnt 'declared=' "$out" && has 'measured=0' "$out"; then
    ok "5b 豁免行少一列 ⇒ rc=3，不印计数"
else
    bad "5b 形状不对的豁免行应 rc=3" "rc=$rc out=$out"
fi
CARRIERS=""

# --- 6. 载体扫到 0 个文件 ⇒ 3（扫到 0 个不是「都申报了」） --------------------
fresh_repo
add deploy/k3s/README.md '没有规则'
table '# 两个面' '变更管理	face' '通信	face'
run
if [ "$rc" -eq 3 ] && hasnt 'carried=' "$out"; then
    ok "6 载体扫到 0 个 ⇒ rc=3"
else
    bad "6 载体扫到 0 个应 rc=3" "rc=$rc out=$out"
fi

# --- 7. 正本有坏行 ⇒ 1，且两个计数都不印 ------------------------------------
fresh_repo
base_carriers
table '# 坏行：kind 写错' '变更管理	face' '通信	通信'
run
if [ "$rc" -eq 1 ] && has 'unknown=unknown uncovered=unknown' "$out" && has 'invalid_row' "$out"; then
    ok "7 正本坏行 ⇒ rc=1，两个计数不印"
else
    bad "7 正本坏行应 rc=1 且不印计数" "rc=$rc out=$out"
fi

# --- 8. 测试夹具里的面名不算申报 --------------------------------------------
fresh_repo
base_carriers
add deploy/observability/tests/15-rules.test.yaml '          cogneva_io_face: 幽灵面'
table '# 两个面' '变更管理	face' '通信	face'
run
if [ "$rc" -eq 0 ] && has 'unknown=0' "$out"; then
    ok "8 夹具里的面名不算申报 ⇒ rc=0"
else
    bad "8 夹具里的面名应被排除" "rc=$rc out=$out"
fi

# --- 9. 整行注释里点到的面名不算申报 ----------------------------------------
fresh_repo
base_carriers
add deploy/observability/manifests/17-comment.yaml '# cogneva_io_face: 幽灵面'
table '# 两个面' '变更管理	face' '通信	face'
run
if [ "$rc" -eq 0 ] && has 'unknown=0' "$out"; then
    ok "9 注释里的面名不算申报 ⇒ rc=0"
else
    bad "9 注释里的面名应被排除" "rc=$rc out=$out"
fi

# --- 10. --prometheus 的每一条非注释行都是「名字[{标签}] 数」 ---------------
fresh_repo
base_carriers
table '# 两个面' '变更管理	face' '通信	face'
run --prometheus
badshape="$(printf '%s\n' "$out" | grep -vE '^[[:space:]]*#' | grep -vE '^[a-zA-Z_:][a-zA-Z0-9_:]*(\{[^}]*\})? -?[0-9.eE+]+$' | sed '/^$/d')"
if [ "$rc" -eq 0 ] && [ -z "$badshape" ] && has 'face_symmetry_measured 1' "$out" && has 'face_symmetry{face="变更管理",side="both"} 1' "$out"; then
    ok "10 --prometheus 形状合法，one-hot 逐条点名"
else
    bad "10 --prometheus 形状" "rc=$rc badshape=$badshape out=$out"
fi

# --- 12. 投影 13 列 ⇒ 直接读投影（欠账不再要求表头那一行） ---------------------
# 欠账搬进图里之后，这一读法只要 13 列就能成立：投影够宽就直接读投影，不必因为
# 「名册里那行 uncovered_ceiling」而回落。这一格就是那个形状。
fresh_repo
base_carriers
PROJECTION="$TMP/projection.tsv"
printf '# generated_at: 2026-10-23T15:08:34Z\n# source_revision: 3\n# face\tkind\towner\tdeputy\twitness\ttime_share\tvacancy_until\tvacancy_assigner\tgap_task\tfirst_reading\tentry_path\tupdated_at\tsource_fronts\n变更管理\tface\tworker\t-\t-\t-\t-\t-\t-\tread\t-\t2026-10-19T14:55:00+08:00\t-\n通信\tface\tworker\t-\t-\t-\t-\t-\t-\tread\t-\t2026-10-19T14:55:00+08:00\t-\n' >"$PROJECTION"
out="$(env -u COGNEVA_FACES_TABLE -u COGNEVA_FACES_TSV \
    COGNEVA_REPO="$REPO" COGNEVA_FACES_TABLE_HELPER="$REAL_HELPER" COGNEVA_FACE_PROJECTION_TSV="$PROJECTION" \
    COGNEVA_FACE_CARRIERS_FILE="$EMPTY_CARRIERS" \
    timeout 30 bash "$READING" 2>&1)"; rc=$?
if [ "$rc" -eq 0 ] && has 'measured=1 declared=2 carried=2' "$out" && has 'table_source=projection' "$out"; then
    ok "12 投影 13 列 ⇒ 直接读投影"
else
    bad "12 投影够宽时应直接读投影" "rc=$rc out=$out"
fi

# --- 11. 用法不对 ⇒ 2 ---------------------------------------------------------
out="$(timeout 30 bash "$READING" --nonsense 2>&1)"; rc=$?
if [ "$rc" -eq 2 ]; then
    ok "11 未知参数 ⇒ rc=2"
else
    bad "11 未知参数应 rc=2" "rc=$rc out=$out"
fi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
