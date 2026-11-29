#!/usr/bin/env bash
# principle: feedback_a_registry_that_only_says_where_a_producer_lives_does_not_judge_whether_it_runs
# `cogneva-readings-declared.sh` 的离线测试：一棵合成树，判「谁是一条读数」这件事本身。
#
# 判四件：
#   1. 认内容不认文件名——名字不带 `-reading.sh`、也不在 `scripts/host/` 下，照样算。
#   2. 只认头 40 行——正文里提一句形状不许多出一条名册行。
#   3. 四列逐字与图上那本账同形（名字／相对路径／说明／序列列），读它的地方不必换解析。
#   4. 三种「没有名册」不许同形：一条自声明都没有、根下压根没有 `scripts/`、读到了。
#      前两种都退 3，但说的话不同——一个是「去写声明」，一个是「根给错了」。
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
script="${here}/cogneva-readings-declared.sh"
[ -f "$script" ] || { echo "FAIL: 自声明读法不在：$script" >&2; exit 1; }

pass=0; fail=0
ok()  { printf 'ok    - %s\n' "$1"; pass=$((pass + 1)); }
bad() { printf 'FAIL- %s\n' "$1" >&2; fail=$((fail + 1)); }
ck_eq() { if [ "$2" = "$3" ]; then ok "$1"; else
  printf 'FAIL- %s\n        期望: %q\n        实得: %q\n' "$1" "$2" "$3" >&2; fail=$((fail + 1)); fi; }
ck_has() { if grep -qF -- "$2" < <(printf '%s\n' "$3"); then ok "$1"; else
  printf 'FAIL- %s\n        期望含：%s\n' "$1" "$2" >&2
  printf '%s\n' "$3" | sed 's/^/        实得: /' | head -10 >&2; fail=$((fail + 1)); fi; }

tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
root="$tmp/tree"
mkdir -p "$root/scripts/host" "$root/scripts/elsewhere"

# 一条老老实实的声明。
{ printf '#!/usr/bin/env bash\n# reading: producer=alpha\n# reading: note=甲面\n# reading: series=a_v,a_w=verdict\n'
  printf 'echo a_v 1\n'; } >"$root/scripts/host/alpha-reading.sh"
# 名字不带 `-reading.sh`、也不在 scripts/host 下：按文件名圈定会漏掉它。
{ printf '#!/usr/bin/env bash\n# reading: producer=beta\n# reading: series=b_v\n'
  printf 'echo b_v 1\n'; } >"$root/scripts/elsewhere/watchdog.sh"
# 正文（第 41 行起）里提一句形状：不许算一条。
{ printf '#!/usr/bin/env bash\n'; for i in $(seq 1 45); do printf '# filler %s\n' "$i"; done
  printf '# reading: producer=ghost\n'; } >"$root/scripts/host/ghost-reading.sh"
# 形状像、但根本没声明。
printf '#!/usr/bin/env bash\necho gamma_v 1\n' >"$root/scripts/host/gamma-reading.sh"

# run 接受附加参数（个别用例要拿 `--root` 之外的写法）；没有用例传过参数的版本被
# SC2120 判成「写了参数却没人传」。
# shellcheck disable=SC2120
run() { COGNEVA_READINGS_DECLARED_ROOT="$root" bash "$script" "$@" >"$tmp/out" 2>"$tmp/err"; rc=$?; }

run
ck_eq "找到了 ⇒ 退 0" 0 "$rc"
ck_eq "只有两条自声明（正文里那句不算）" 2 "$(grep -c . "$tmp/out")"
ck_has "四列逐字：名字/相对路径/说明/序列列" "$(printf 'alpha\tscripts/host/alpha-reading.sh\t甲面\ta_v,a_w=verdict')" "$(cat "$tmp/out")"
ck_has "认内容不认文件名" "$(printf 'beta\tscripts/elsewhere/watchdog.sh\t\tb_v')" "$(cat "$tmp/out")"
ck_has "正文里提一句不算一条" "" "$(grep ghost "$tmp/out" || true)"
ck_has "没声明的不算一条" "" "$(grep gamma "$tmp/out" || true)"

# 根换得掉（`--root` 优先于注入变量），换到一个还没有 `scripts/` 的地方。
mkdir -p "$tmp/bare"
COGNEVA_READINGS_DECLARED_ROOT="$root" bash "$script" --root "$tmp/bare" >"$tmp/out" 2>"$tmp/err"; rc=$?
ck_eq "根下没有 scripts/ ⇒ 退 3" 3 "$rc"
ck_has "说清是问错了地方，不是「没有读数」" "问错了地方" "$(cat "$tmp/err")"
ck_eq "问错地方时什么都不印" "" "$(cat "$tmp/out")"

# 一棵真树、但一条自声明都没有：与上一种都退 3，理由不同——这一种是「去写声明」。
mkdir -p "$tmp/none/scripts/host"
printf '#!/usr/bin/env bash\necho nothing\n' >"$tmp/none/scripts/host/plain.sh"
COGNEVA_READINGS_DECLARED_ROOT="$tmp/none" bash "$script" >"$tmp/out" 2>"$tmp/err"; rc=$?
ck_eq "一条自声明都没有 ⇒ 退 3" 3 "$rc"
ck_has "说清是一条都没有" "一条自声明都没有" "$(cat "$tmp/err")"
ck_eq "一条都没有时什么都不印" "" "$(cat "$tmp/out")"

# 用法错误退 2：与「读不到」分开，否则调用方会把参数写错读成数据不对。
bash "$script" --bogus >/dev/null 2>&1; rc=$?
ck_eq "不认识的参数 ⇒ 退 2" 2 "$rc"
bash "$script" --root >/dev/null 2>&1; rc=$?
ck_eq "--root 少了值 ⇒ 退 2" 2 "$rc"

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
