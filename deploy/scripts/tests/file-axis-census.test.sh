#!/usr/bin/env bash
# lane: static
# `deploy/scripts/check-file-axis-census.py` 的离线标本。
#
# 判据：探针找出「一个文件里有多个运行实体」的地方（只用来找到该问的地方），
# 被问到的地方要在文件头回答「是不是同一条变更轴」；回答点名的东西要在文件里，
# 多轴的不拆理由要落在闭集里。判词本身（这些部分将来会不会一起改）机器判不了。
# red-case: 文件里有多个运行实体却没有回答变更轴 / 回答点名不存在的东西 / 不拆的理由不在闭集 → 红并点名
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
census="${repo}/deploy/scripts/check-file-axis-census.py"
[ -f "$census" ] || { echo "FAIL: 普查器不在：$census" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL  - %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_rc() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL  - %s（期望退出码 %s，实得 %s）\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL  - %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -20 >&2; fail=$((fail + 1)); fi; }

run() { python3 -I "$census" --root "$work/tree" "$@" 2>&1; }

mk() { # $1 = 相对路径；正文由 stdin 给
    mkdir -p "$(dirname "$work/tree/$1")"
    cat >"$work/tree/$1"
}

# 一个运行实体：不判，也不需要判词。
mk crates/a/src/single.rs <<'RS'
fn main() {
    println!("one");
}
RS
out=$(run --report); rc=$?
ck_rc "单实体 ⇒ 0" 0 "$rc"
ck_has "人口里没有它" "multi_root_files=0" "$out"

# 两个运行实体、没有回答：红，并点名该在哪写。
mk crates/a/src/two.rs <<'RS'
pub fn spawn_one() { cog_core::loop_health::spawn("one", async {}); }
pub fn spawn_two() { cog_core::loop_health::spawn("two", async {}); }
RS
out=$(run --report); rc=$?
ck_rc "多实体没回答 ⇒ 1" 1 "$rc"
ck_has "点名这个文件" "crates/a/src/two.rs" "$out"
ck_has "给出两种写法" "file-axis: one-axis" "$out"

# 回答成一条轴：点名触发，且触发点的名字要在文件里找得到。
mk crates/a/src/two.rs <<'RS'
// file-axis: one-axis — 触发: `spawn_one` 与 `spawn_two`：同一次启动一起拉起
pub fn spawn_one() { cog_core::loop_health::spawn("one", async {}); }
pub fn spawn_two() { cog_core::loop_health::spawn("two", async {}); }
RS
out=$(run --report); rc=$?
ck_rc "一条轴且证人都在 ⇒ 0" 0 "$rc"
ck_has "数得出那一刻" "one_axis=1" "$out"

# 证人不在这个文件里：红（判词要指这一处的东西）。
mk crates/a/src/two.rs <<'RS'
// file-axis: one-axis — 触发: `not_here_anywhere`
pub fn spawn_one() { cog_core::loop_health::spawn("one", async {}); }
pub fn spawn_two() { cog_core::loop_health::spawn("two", async {}); }
RS
out=$(run --report); rc=$?
ck_rc "证人不在文件里 ⇒ 1" 1 "$rc"
ck_has "点名找不到的证人" "not_here_anywhere" "$out"

# 多轴不拆：理由要落在闭集里，各轴要点名两部分。
mk crates/a/src/two.rs <<'RS'
// file-axis: multi-axis — 各轴: `spawn_one` `spawn_two`；未拆因: 先这样
pub fn spawn_one() { cog_core::loop_health::spawn("one", async {}); }
pub fn spawn_two() { cog_core::loop_health::spawn("two", async {}); }
RS
out=$(run --report); rc=$?
ck_rc "未拆因不在闭集 ⇒ 1" 1 "$rc"
ck_has "印出闭集" "宏作用域" "$out"

mk crates/a/src/two.rs <<'RS'
// file-axis: multi-axis — 各轴: `spawn_one` `spawn_two`；未拆因: 宏作用域 — 证人 `both_macro`
pub fn spawn_one() { cog_core::loop_health::spawn("one", async {}); }
pub fn spawn_two() { cog_core::loop_health::spawn("two", async {}); }
RS
out=$(run --report); rc=$?
ck_rc "多轴落在闭集里且两轴都点名 ⇒ 0" 0 "$rc"
ck_has "数得出多轴" "multi_axis=1" "$out"

# 单实体却写了判词：无事可判，红（判词离开了它判的那一处）。
mk crates/a/src/single.rs <<'RS'
// file-axis: one-axis — 触发: `main`
fn main() {
    println!("one");
}
RS
out=$(run --report); rc=$?
ck_rc "单实体写了判词 ⇒ 1" 1 "$rc"
ck_has "说清无事可判" "无事可判" "$out"

# 测试半边不进人口：`#[cfg(test)]` 之后与 `crates/*/tests/` 之下的实体不算。
rm -f "$work/tree/crates/a/src/two.rs"
mk crates/a/src/single.rs <<'RS'
fn main() {
    println!("one");
}

#[cfg(test)]
mod tests {
    fn spawn_a() { cog_core::loop_health::spawn("a", async {}); }
    fn spawn_b() { cog_core::loop_health::spawn("b", async {}); }
}
RS
mk crates/a/tests/spawn_many.rs <<'RS'
fn one() { cog_core::loop_health::spawn("a", async {}); }
fn two() { cog_core::loop_health::spawn("b", async {}); }
RS
out=$(run --report); rc=$?
ck_rc "测试半边不算运行实体 ⇒ 0" 0 "$rc"
ck_has "人口仍是零" "multi_root_files=0" "$out"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
