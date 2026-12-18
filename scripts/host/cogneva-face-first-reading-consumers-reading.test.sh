#!/usr/bin/env bash
# `cogneva-face-first-reading-consumers-reading.sh` 的离线测试：两棵树都换成夹具。
#
# 判的是**哪些出现算读者**，因为这条读数只有一个地方容易错、错了又特别像对的：把
# 「说过这个名字」当成「读它」。2026-10-28 手量时五种都真的发生过——登记表、注释、
# 测试、产出者自己、以及「名字在两本登记表上都找不到」。每一格都钉一条。
set -uo pipefail
# Generated observability tree: regenerate at read time (never committed).
_obs_root="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
while [ "${_obs_root}" != "/" ] && [ ! -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; do
  _obs_root="$(dirname "${_obs_root}")"
done
if [ -f "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" ]; then
  bash "${_obs_root}/deploy/scripts/lib/rendered-cache.sh" --ensure "${_obs_root}" >/dev/null 2>&1 || true
fi

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
REPO_ROOT="$(cd "$here/../.." && pwd)"
READER="$REPO_ROOT/scripts/host/cogneva-readings-declared.sh"
[ -f "$READER" ] || { echo "FAIL: 公开仓里没有名册读法：$READER" >&2; exit 1; }
script="${here}/cogneva-face-first-reading-consumers-reading.sh"
# 面表读法住在公开仓；夹具把 COGNEVA_REPO 指向假树，读法仍要来自真检出。
REAL_HELPER="$REPO_ROOT/scripts/faces-table.sh"
[ -f "$script" ] || { echo "FAIL: 读数脚本不在：$script" >&2; exit 1; }

pass=0
fail=0
ok() { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  %s\n' "$1"; fail=$((fail + 1)); }

work=$(mktemp -d)
trap 'rm -rf "${work}"' EXIT

tree="${work}/host-tree"
repo="${work}/cogneva"
mkdir -p "${tree}/scripts/data" "${tree}/scripts/host" "${tree}/scripts/gates" \
    "${repo}/crates/cog-core/src/contract" "${repo}/crates/cog-thing/src" \
    "${repo}/deploy/observability/manifests"

faces() { # <面名> <首读数> … → 名册夹具（第 10 列是首读数）
    : >"${tree}/scripts/data/faces.tsv"
    while [ $# -ge 2 ]; do
        printf '%s\tface\towner\tdeputy\twit\t-\t-\t-\t-\t%s\t-\t-\t-\n' "$1" "$2" \
            >>"${tree}/scripts/data/faces.tsv"
        shift 2
    done
}

# 五个面：读得到的、读不到的、名字压根没登记的、**名字只作为 `readout` 标签值登记**的、
# 以及**名字由一条记录规则发布**的（面表第 10 列有一半是前一种形状：`credential_surface_live`
# 就是族序列上的一个标签值，按序列名去两本登记表上找必然找不到，第一版正是这样把 8 个面
# 误标成 `unregistered`；后一种形状是 `资源管理` 的 `buildgate_refused_by_what`）。
faces "有读者的面" "series_read" "没人读的面" "series_unread" \
    "没登记的面" "series_unregistered" "只作标签登记的面" "series_readout_label" \
    "记录规则发布的面" "series_recorded" "公开仓脚本读面" "series_repo_script" \
    "工作流读面" "series_workflow" "公开仓产的面" "series_from_repo" \
    "只在测试里出现过的面" "series_only_in_test"

# 名册夹具：**自声明**（脚本头里的三行），不是一份表——这一面读的正是树上那份声明，
# 夹具换回「另写一张表」就测不到它了。
decl() { # <文件> <名字> <说明> <序列列> [正文]
    {
        printf '#!/usr/bin/env bash\n# reading: producer=%s\n# reading: note=%s\n# reading: series=%s\n' "$2" "$3" "$4"
        printf '%s\n' "${5:-echo hi}"
    } >"${tree}/$1"
}
decl scripts/host/good-reading.sh good '夹具：有读者的那一条' 'series_read=verdict' 'echo "series_read 1"'
decl scripts/host/unread-reading.sh unread '夹具：没人读的那一条' 'series_unread,series_unread_cases' 'echo "series_unread 1"'
decl scripts/host/repo-reading.sh reposcript '夹具：只有公开仓侧脚本读' 'series_repo_script=verdict'
decl scripts/host/wf-reading.sh workflow '夹具：只有工作流读' 'series_workflow=verdict'

# 平台指标登记表与帮助表：`series_platform` 在，`series_unregistered` 不在。
cat >"${repo}/crates/cog-core/src/contract/metric_names.rs" <<'RS'
pub const SERIES_PLATFORM: &str = "series_platform";
RS
cat >"${repo}/crates/cog-core/src/contract/metric_help.rs" <<'RS'
"series_platform",
RS

# 读者：规则文件与源码各一处，都读 `series_read`。
cat >"${repo}/deploy/observability/manifests/90-rule.yaml" <<'YAML'
expr: max(series_read) > 0
YAML
cat >"${repo}/crates/cog-thing/src/lib.rs" <<'RS'
let v = "series_read".to_string();
RS

# 五处「说过但不算读」的诱饵，全部指向 `series_unread`。
cat >"${tree}/scripts/data/decoy-table.tsv" <<'TSV'
open	提到 series_unread 的一行	下一动作	ledger:none:夹具
TSV
# 测试文件里的诱饵必须**不是注释**：写成注释的话，注释那一格先把它挡掉了，测试那一格
# 就永远没被考过（2026-10-28 第一版夹具正是这样，删掉测试豁免那条判据仍是 10/10）。
cat >"${tree}/scripts/host/unread-reading.test.sh" <<'SH'
printf '%s\n' "series_unread 1"
SH
cat >"${tree}/scripts/host/some-reading.sh" <<'SH'
#!/usr/bin/env bash
# 注释里举个例：series_unread 0 也要印出来
echo hi
SH
# `scripts/data/` 下也是脚本（生成器这类），它们生成登记表、不读序列，
# 所以这一格单独一个诱饵，否则那条豁免没有任何一格里被判过。
cat >"${tree}/scripts/data/render-fixture.sh" <<'SH'
printf '%s\n' "series_unread"
SH
printf '// series_in_comment_only 4\n' >"${repo}/crates/cog-thing/src/comment.rs"

# `readout` 标签值的登记面：发 readout 的源文件里出现这个带引号的名字，就算登记过。
# 这里刻意把 `readout` 三个字放在注释里——判据问的是「这个文件发不发 readout」，不问
# 这条名字出现在哪一种行上，读者面那一格才逐行判注释。
cat >"${repo}/crates/cog-thing/src/readout.rs" <<'RS'
// 这一族序列按 readout 标签值分格，下面这一格是「只作标签登记」的那个面。
let published = "series_readout_label";
RS

# 公开仓自己那一侧的读者：`scripts/` 下的脚本与 `.github/` 下的工作流。这两处最初是漏的，
# 漏掉的方向永远是「读者变少」——于是各自单独一面试，删掉对应那一行 SURFACES 就红。
mkdir -p "${repo}/scripts"
cat >"${repo}/scripts/board.py" <<'PY'
markers = read_comment_marker("series_repo_script")
PY
mkdir -p "${repo}/.github/workflows"
cat >"${repo}/.github/workflows/board.yml" <<'YAML'
- run: bash check.sh --series series_workflow
YAML

# 公开仓里的自声明：搬过去的读数（跑法是能力，不是私有知识）也必须认得出它的生产者。
# 2026-11-04 实测的反面：评测读数搬去公开仓之后，这一支只扫本树，两个面的首读数从此
# 印 `producer=-`，与「这一面压根没人发它」同形。
mkdir -p "${repo}/scripts/eval"
cat >"${repo}/scripts/eval/from-repo-reading.sh" <<'SH'
#!/usr/bin/env bash
# reading: producer=from_repo
# reading: note=夹具：公开仓里的读数
# reading: series=series_from_repo
echo "series_from_repo 1"
SH
cat >>"${repo}/deploy/observability/manifests/90-rule.yaml" <<'YAML'
expr: max(series_from_repo) > 0
YAML

# 测试文件里提到名字**不算登记**：这正是 `eval_judged_cases` 2026-11-04 的样子——生产者
# 搬走之后，名字只剩公开仓的契约测试里还有，而那一格把它读成「登记过」。
mkdir -p "${repo}/crates/cog-thing/tests"
cat >"${repo}/crates/cog-thing/tests/contract_test.rs" <<'RS'
// 这一族序列按 readout 标签值分格；本文件只做契约检查，不是生产者。
let expected = "series_only_in_test";
RS

# 记录规则的登记面：`- record: <名字>` 把一条查询发布成这个序列名——面表那一列正是当
# PromQL 发出去的，所以这是最直接的登记。它同时也是一个读者（规则里出现这个名字）。
cat >"${repo}/deploy/observability/manifests/16-recordingrules.yaml" <<'YAML'
kind: PrometheusRule
spec:
  groups:
    - rules:
        - record: series_recorded
          expr: sum by (asker) (increase(some_counter_total[1h]))
YAML

run() {
    out=$(COGNEVA_FIRST_READING_TREE="$tree" COGNEVA_REPO="$repo" COGNEVA_FACES_TABLE_HELPER="$REAL_HELPER" \
        COGNEVA_READINGS_DECLARED_READER="${COGNEVA_READINGS_DECLARED_READER:-$READER}" \
        COGNEVA_FACES_TABLE="${tree}/scripts/data/faces.tsv" bash "$script" "$@" 2>&1)
    rc=$?
}

has() { grep -qF -- "$1" < <(printf '%s' "$out"); }
line_for() { grep -F -- "$1" < <(printf '%s' "$out") | head -1; }

run
[ "$rc" -eq 0 ] && ok "1 夹具树能跑通（rc=0）" || bad "1 应 rc=0，实得 $rc：$(printf '%s' "$out" | tail -2)"

line="$(line_for $'有读者的面\t')"
case "$line" in
*"reader=1"*) ok "2 规则与源码点名 ⇒ 这个面有读者" ;;
*) bad "2 有读者的面应 reader=1：$line" ;;
esac
case "$line" in
*"deploy/observability/manifests/90-rule.yaml"*) ok "3 读者面点到规则文件" ;;
*) bad "3 没点到规则文件：$line" ;;
esac

line="$(line_for $'没人读的面\t')"
case "$line" in
*"reader=0"*) ok "4 登记表 / 注释 / 测试 / 产出者自己都不算读者" ;;
*) bad "4 诱饵被当成了读者：$line" ;;
esac

line="$(line_for $'没登记的面\t')"
case "$line" in
*"reader=0"*"cause=unregistered"*) ok "5 两本登记表上都没有名字 ⇒ 单独标 unregistered，不混进「没读者」" ;;
*) bad "5 没登记的面没标出来：$line" ;;
esac

# 5b. 只作 `readout` 标签值登记的面：名字在两本登记表上都找不到，但它**登记过**，
# 所以这一句不能判成 `unregistered`——那一格只留给「两处都没有」的面。
line="$(line_for $'只作标签登记的面\t')"
case "$line" in
*cause=*) bad "5b 只作标签登记的面被误标成没登记：$line" ;;
*) ok "5b 只作 readout 标签值登记 ⇒ 不算 unregistered" ;;
esac

# 5c. 记录规则发布的面：名字不在两本登记表上，但序列名由 `- record:` 发布过，所以
# 它登记过——这一格不能和「两处都没有」混成一句。
line="$(line_for $'记录规则发布的面\t')"
case "$line" in
*cause=*) bad "5c 记录规则发布的面被误标成没登记：$line" ;;
*) ok "5c 名字由记录规则发布 ⇒ 不算 unregistered" ;;
esac

# 5d/5e. 公开仓自己那一侧的两个读者面：`scripts/` 下的脚本、`.github/` 下的工作流。
# 这两行 SURFACES 是 2026-10-28 才补的，之前漏掉的方向是「读者变少」——所以各占一面。
line="$(line_for $'公开仓脚本读面\t')"
case "$line" in
*"reader=1"*"scripts/board.py"*) ok "5d 公开仓 \`scripts/\` 下的脚本点名 ⇒ 算读者" ;;
*) bad "5d 公开仓脚本没被算成读者：$line" ;;
esac
line="$(line_for $'工作流读面\t')"
case "$line" in
*"reader=1"*".github/workflows/board.yml"*) ok "5e \`.github/\` 工作流点名 ⇒ 算读者" ;;
*) bad "5e 工作流没被算成读者：$line" ;;
esac

# 5f. 公开仓里的自声明也算生产者：搬家不该把一条读数变成 `producer=-`。
line="$(line_for $'公开仓产的面\t')"
case "$line" in
*"producer=from_repo"*) ok "5f 公开仓里的自声明认得出生产者" ;;
*) bad "5f 公开仓里的声明没被认成生产者：$line" ;;
esac

# 5g. 只在测试文件里出现过的名字**不算登记**：契约测试说过一个名字，与这一面有没有
# 生产者是两件事。把测试算成登记，正好会把「生产者已经不在名册上」读成「只是没读者」。
line="$(line_for $'只在测试里出现过的面\t')"
case "$line" in
*cause=unregistered*) ok "5g 名字只出现在测试里 ⇒ 仍算没登记" ;;
*) bad "5g 测试文件被当成了登记：$line" ;;
esac

case "$(printf '%s' "$out" | tail -1)" in
*"unread=3"*"unregistered=2"*"faces=9"*) ok "6 三个计数各归各的：没读者 3、没登记 2、分母 9" ;;
*) bad "6 计数不对：$(printf '%s' "$out" | tail -1)" ;;
esac

run --prometheus
if has 'face_first_reading_consumer{face="没人读的面",series="series_unread",producer="unread"} 0'; then
    ok "7 暴露格式逐面带 series 与 producer 标签"
else
    bad "7 暴露格式缺定位标签：$(printf '%s' "$out" | grep '没人读的面' | head -1)"
fi
if has 'face_first_reading_consumer{face="没登记的面",series="series_unregistered",producer="-",cause="unregistered"} 0'; then
    ok "8 没登记的面在暴露格式里带 cause 标签"
else
    bad "8 没登记的面缺 cause：$(printf '%s' "$out" | grep '没登记的面' | head -1)"
fi

# 9. 名册读不到：不许印 0 冒充「每一面都没读者」。
mv "${tree}/scripts/data/faces.tsv" "${work}/faces.bak"
run
if [ "$rc" -eq 3 ] && ! has 'unread=0'; then
    ok "9 名册读不到 ⇒ 退 3，不印计数"
else
    bad "9 名册读不到时应退 3 且不印计数：rc=$rc $(printf '%s' "$out" | tail -1)"
fi
mv "${work}/faces.bak" "${tree}/scripts/data/faces.tsv"

# 10. 参数按闭集收：不认识的参数是用法错，不是「这一面没读者」。
run --nonsense
[ "$rc" -eq 2 ] && ok "10 不认识的参数 ⇒ 退 2" || bad "10 应退 2，实得 $rc"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
