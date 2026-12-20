#!/usr/bin/env bash
# lane: static
# `scripts/bounds-census.py` 认形状的本事：每一面各带一组标本——该认出的与不该认出的。
#
# 为什么要有这一条：普查器读到 0 时，「这棵树真没有」与「这一段没认出来」在输出上
# 同形（2026-11-23 实测：`walls` 与 `index-rows` 两面都读 0，没人分得开是哪一种）。
# 标本是唯一能把这两种「空」分开的东西：每一面都有至少一件它**必须**认出来的语料，
# 与至少一件它**不许**认成界的语料。
#
# 判的是函数本身，不是命令行输出：命令行只印计数，计数对不上一片语料时读不出红在哪。
set -uo pipefail
root=$(git rev-parse --show-toplevel)
census="$root/scripts/bounds-census.py"
[ -f "$census" ] || { echo "FAIL: 普查器不在：$census" >&2; exit 1; }

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
tree="$tmp/tree"
mkdir -p "$tree/crates/a/src" "$tree/config" "$tree/scripts"

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }

cat >"$tree/crates/a/src/x.rs" <<'RS'
// cap: fixed — 一份标记面的标本：它自己说了这个界从哪来
pub const BATCH_SIZE: usize = 16;

// cap: bound — 已退场的词，仍要被认出来并按未处置拒绝
pub const LEGACY_BOUND_LIMIT: usize = 8;

// cap: fixed — 夹具：这条常量已被处置，名字会被 by-constant 认出来
// keep: 删掉后这条夹具失去对照，由本测试兜住
pub const ALREADY_DISPOSED_CAP: usize = 4;

// cap: bound — 提到 ALREADY_DISPOSED_CAP，且带 keep 与 wall，仍必须被拒
// keep: 删掉后这条绕过夹具消失，由 LEGACY_BOUND_BYPASS 的断言兜住
// wall: 等一次回包；等不到记事件；可以续跑
pub const LEGACY_BOUND_BYPASS: usize = 2;

/// 一个 serde 默认值：它不是一个人拍的界，而是「没写时怎么办」的那条约定。
fn default_timeout_secs() -> u64 {
    30
}

// wall: 在等一条回包；等不到记 `upstream_silent` 事件；可以续跑
pub const UPSTREAM_TIMEOUT: u64 = 30;

// 两条墙之间隔开十几行：判据看的是「这个数前面那一段注释」，隔得近的那些行会
// 把上一条的 `// wall:` 一起带进来，于是「没答」被读成「答过了」。
// （这一段填充本身就是标本的一部分。）











pub const UNANSWERED_TIMEOUT: u64 = 45;

/// 拼出来的文件名才是一类记录文件：固定的 `config.json` 不是「每个 id 一份」。
pub fn write_record(dir: &std::path::Path, id: &str) {
    let path = dir.join(format!("{id}.json"));
    std::fs::write(path, b"{}");
    std::fs::write(dir.join("config.json"), b"{}");
}

CREATE TABLE IF NOT EXISTS change_candidate (id text);
CREATE TABLE IF NOT EXISTS event_log (id text);

pub fn purge() {
    sqlx::query("DELETE FROM task_rows WHERE id = $1");
    // DELETE FROM commented_out WHERE id = 1;
    let head: String = text.chars().take(32).collect();
}

// 三条紧挨着的常量：判词不许借邻居。甲有真判词，乙只有 not-a-bound，
// 丙什么都没有——按距离取窗口时乙会读到甲的 `keep:`，于是「不算界」被读成
// 「已处置」，而丙会读到乙的 `not-a-bound`。
// cap: fixed — 甲是一个有判词的界
// keep: 删掉后甲会坏；由「甲的读数」兜住
const NEIGHBOR_MAX_A: usize = 1;
// cap: fixed — 乙不是界，只是一条定义
// not-a-bound: 乙不是界，只是一条定义
const NEIGHBOR_MAX_B: usize = 2;
// cap: fixed — 丙没有写第一问
const NEIGHBOR_MAX_C: usize = 3;
RS

cat >"$tree/config/cogneva.json" <<'JSON'
{
  "app": {
    "limits": {
      "max_rows": 100,
      "ratio": 0.5,
      "enabled": true,
      "name": "not-a-number"
    },
    "list": [1, 2]
  }
}
JSON

# 宿主脚本里的时钟界：写死的 `timeout N` / `--max-time N` / `sleep N` 要认出来；
# 值在变量里的（`timeout "$BOUND"`）不在这里判——它的数在赋值处；标了 not-a-bound 的
# 轮询节拍要通过判据，不被当成未处置。
mkdir -p "$tree/scripts/host"
cat >"$tree/scripts/host/bound.sh" <<'SH'
#!/bin/sh
timeout 30 bash something.sh
curl -s --max-time 5 http://example.invalid/x
# not-a-bound: 轮询节拍，删掉会忙等
sleep 2
timeout "$BOUND" bash other.sh
SH
# 夹具不是生产读数：`.test.sh` 里的秒数一颗也不该被数进来。
printf '#!/bin/sh\ntimeout 99 bash test-only.sh\n' >"$tree/scripts/host/ignored.test.sh"

# 后缀不在扫描面里的毁数据语句：它不该被数进来。
echo "DELETE FROM invented WHERE x = 1;" >"$tree/scripts/notes.txt"

rows() { # $1 = 面的函数名（不带 `surface_` 前缀）
  python3 -I - "$census" "$tree" "$1" <<'PY'
import importlib.util, pathlib, sys
spec = importlib.util.spec_from_file_location("bounds_census", sys.argv[1])
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
face = getattr(module, "surface_" + sys.argv[3].replace("-", "_"))
for row in face(pathlib.Path(sys.argv[2])):
    print(row["kind"], row["name"][:80])
PY
}

# 面一 markers：标了来源的界要认出来。
out=$(rows markers); rc=$?
printf '%s' "$out" | grep -q "BATCH_SIZE" \
    && ok "标记面：cap 标记认出来了" || bad "cap 标记没认出来（rc=$rc）：$out"

# 面二 consts：形如界的常量要认出来。
out=$(rows consts); rc=$?
printf '%s' "$out" | grep -q "BATCH_SIZE" \
    && ok "常量面：常量认出来了" || bad "常量没认出来（rc=$rc）：$out"

# 面三 config：数值叶子逐个认出来，布尔与字符串不许被当成数。
out=$(rows config); rc=$?
printf '%s' "$out" | grep -q "app.limits.max_rows" \
    && ok "配置面：整数叶子认出来了" || bad "整数叶子没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q "app.limits.ratio" \
    && ok "配置面：浮点叶子认出来了" || bad "浮点叶子没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q "app.list.0" \
    && ok "配置面：数组里的数也认" || bad "数组里的数没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q "app.limits.enabled" \
    && bad "布尔被当成了界：$out" || ok "配置面：布尔不是数"
printf '%s' "$out" | grep -q "app.limits.name" \
    && bad "字符串被当成了界：$out" || ok "配置面：字符串不是数"
printf '%s' "$out" | grep -q "serde-default default_timeout_secs" \
    && ok "配置面：serde 默认函数认出来了" || bad "serde 默认函数没认出来（rc=$rc）：$out"

# 面四 destroys：真正的毁数据语句认出来；注释掉的、后缀不认识的不算。
out=$(rows destroys); rc=$?
printf '%s' "$out" | grep -q "DELETE FROM task_rows" \
    && ok "毁数据面：DELETE FROM 认出来了" || bad "DELETE FROM 没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q "commented_out" \
    && bad "毁数据面把注释里那一句也数进来了：$out" || ok "毁数据面：注释不算"
printf '%s' "$out" | grep -q "\.chars()\.take(" \
    && ok "毁数据面：截断式 take 认出来了" || bad "截断式 take 没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q "invented" \
    && bad "毁数据面扫了后缀之外的文件：$out" || ok "毁数据面：后缀之外的文件不扫"

# 面五 walls：答了三问的墙不算欠；没答的那一条要认出来。
out=$(rows walls); rc=$?
printf '%s' "$out" | grep -q "UNANSWERED_TIMEOUT" \
    && ok "墙面：没答三问的墙认出来了" || bad "没答的墙没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q "UPSTREAM_TIMEOUT" \
    && bad "答过三问的墙被当成了欠的：$out" || ok "墙面：答过的不算欠"

# 面六 index-rows：索引点名了不存在的行才产出；指向活着的行不算。
ledger="$tmp/ledger.md"
printf '| S1 | 正文 | 未落 | 判据 |｜touches: crates/a/src/x.rs\n| S9 | 见 §三 的索引（S1） | 未落 | 判据 |｜touches: crates/a/src/x.rs\n| S10 | 见 §三 的索引（S404） | 未落 | 判据 |｜touches: crates/a/src/x.rs\n' >"$ledger"
out=$(COGNEVA_TODO_LEDGER="$ledger" rows index-rows); rc=$?
printf '%s' "$out" | grep -q "S10" \
    && ok "索引面：点名了不存在的行，认出来了" || bad "悬空索引没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q "S9" \
    && bad "指向活着的行的索引被当成了悬空：$out" || ok "索引面：指向活着的行不算"
printf '%s' "$out" | grep -q "S1 " \
    && bad "普通行被当成了索引行：$out" || ok "索引面：普通行不算"

# 面七 state-files：拼出来的 `<id>.json` 认出来；固定的 `config.json` 不算。
out=$(rows state-files); rc=$?
printf '%s' "$out" | grep -q 'format!("{id}.json")' \
    && ok "状态文件面：拼出来的文件名认出来了" || bad "拼出来的记录文件没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q "config.json" \
    && bad "固定的 config.json 被当成了一类记录文件：$out" || ok "状态文件面：固定的文件名不算"

# 面八 facts-without-events：有表、没有事件的那一类认出来；带 event 的那张不算。
out=$(rows facts-without-events); rc=$?
printf '%s' "$out" | grep -q "change_candidate" \
    && ok "无事件事实面：没有事件的表认出来了" || bad "没有事件的表没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q "event_log" \
    && bad "名字带 event 的表被当成了欠事件的：$out" || ok "无事件事实面：事件表本身不算"

# 面九 处置归属：判词只属于它自己那条常量，不许借邻居的。
disposition() { # $1 = 常量名
  python3 -I - "$census" "$tree" "$1" <<'PY'
import importlib.util, pathlib, sys
spec = importlib.util.spec_from_file_location("bounds_census", sys.argv[1])
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
root = pathlib.Path(sys.argv[2])
for row in module.surface_markers(root):
    if sys.argv[3] not in row["name"]:
        continue
    print(module.disposition_of(root, row, module.projection_tables(root), {}))
PY
}

[ "$(disposition NEIGHBOR_MAX_A)" = keep ] \
    && ok "处置归属：有自己的判词就是 keep" \
    || bad "有判词的常量没读成 keep（$(disposition NEIGHBOR_MAX_A)）"
[ "$(disposition NEIGHBOR_MAX_B)" = definition ] \
    && ok "处置归属：not-a-bound 不借邻居的 keep" \
    || bad "not-a-bound 借了邻居的判词（$(disposition NEIGHBOR_MAX_B)）"
[ "$(disposition NEIGHBOR_MAX_C)" = reason-incomplete ] \
    && ok "处置归属：自己没写第一问就是理由不全" \
    || bad "没有判词的常量被邻居兜住了（$(disposition NEIGHBOR_MAX_C)）"
[ "$(disposition LEGACY_BOUND_LIMIT)" = undisposed ] \
    && ok "词表：已退场的 bound 标记按未处置拒绝" \
    || bad "bound 标记没有被拒绝（$(disposition LEGACY_BOUND_LIMIT)）"
[ "$(disposition LEGACY_BOUND_BYPASS)" = undisposed ] \
    && ok "词表：bound 不能被 keep/wall/by-constant 绕过" \
    || bad "bound 被早返回兜成了已处置（$(disposition LEGACY_BOUND_BYPASS)）"

# 面六 shell-clocks：宿主脚本里写死的时钟界。
out=$(rows shell-clocks); rc=$?
printf '%s' "$out" | grep -q "timeout 30" \
    && ok "shell 面：写死的 timeout 认出来了" || bad "写死的 timeout 没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q -- "--max-time 5" \
    && ok "shell 面：--max-time 认出来了" || bad "--max-time 没认出来（rc=$rc）：$out"
printf '%s' "$out" | grep -q "timeout \"\$BOUND\"" \
    && bad "值在变量里的调用被当成了界：$out" || ok "shell 面：变量里的值不在调用点判"
printf '%s' "$out" | grep -q "timeout 99" \
    && bad "夹具里的秒数被数进来了：$out" || ok "shell 面：.test.sh 不算生产界"

out=$(python3 -I "$census" --root "$tree" --surface shell-clocks --check 2>&1); rc=$?
[ "$rc" -ne 0 ] \
    && ok "shell 面：写死的界让判据红（rc=$rc）" \
    || bad "写死的界没有让判据红：$out"
printf '%s' "$out" | grep -q "sleep 2" \
    && bad "标了 not-a-bound 的节拍被当成未处置" || ok "shell 面：有判词的节拍通过"

# 这四面在这份标本上都必须**非空**：空产出与「这一面没跑」在命令行上是同一个读数。
for face in markers consts config destroys walls state-files facts-without-events shell-clocks; do
  count=$(rows "$face" | wc -l)
  [ "$count" -gt 0 ] \
      && ok "面 $face 在这份标本上非空（$count）" \
      || bad "面 $face 在这份标本上读到 0——「没有」与「没认出来」分不开"
done

printf 'bounds-census-shapes.test.sh: %d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
