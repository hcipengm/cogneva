#!/usr/bin/env bash
# 进程内那一库（部署配置的 `observability.infra_watch.rules`）里，**哪几条真的被证明过会响**。
#
# 为什么要有这一格：`test-acceptance-census-alert-rules.sh` 现在能读 `.json`，通路有了——
# 通路不等于覆盖。一库两百多条规则里有一条被夹具点名，剩下那些与「没人跑过」在读数上完全
# 一样，而所有结构门对它们一视同仁地绿。这条门把「谁被证明过」变成一个能读的数，并让
# **新增**规则必须自带一格证明：不带，这一笔就红。
#
# 判据三条：
#   1. 没被证明的规则必须在基线里。基线外的＝这一笔新加了一条没人跑过的规则。
#   2. 基线里的规则必须**仍然**没被证明。已经有人给它写了夹具的，要从基线里划掉——
#      留着不划，基线就成了「这些永远免检」的许可证。
#   3. 夹具点名的规则必须在这一库里。名字漂了（改名、拼错、删了规则）时，那一格夹具
#      会变成永远不执行的死指针，而 promtool 那边只会报「取不到规则」——这里先拦住。
#   4. 「点过名」不算「证明会响」：夹具里必须有至少一格断言它**响**（`exp_alerts` 非空）。
#      只断言安静的夹具证明的是「这份数据上它没响」，一条恒假的规则同样满足——而恒假
#      正是这一族最想抓住的形状。这样的规则留在欠账里，读数里单列成
#      `named-but-never-fires`。
#
# 基线按**名字**存，不按文件：改名就是删一条加一条，两条都会红，这是对的。
#
# 用法：check-alert-rule-firing-coverage.sh [--stock] [--update-baseline [--allow-grow]]
#   --stock            印出全部覆盖情况（含基线内的），退 0
#   --update-baseline  按当前树重写基线；基线只能变小，除非 --allow-grow
#   --allow-grow       允许 --update-baseline 把基线变大（重新划分射程时才用，并且要说清为什么）
#
# 退出码：0 绿 / 1 红 / 2 用法不对 / 3 读不到（配置或夹具不在——看不了不是一致）。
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
root=$(cd "$here/../.." && pwd)

# 覆盖口只给夹具用：它把配置复制到临时文件里加一条规则，看这一笔会不会红。
config="${COGNEVA_ALERT_CONFIG:-${root}/config/cogneva.json}"
fixtures_dir="${COGNEVA_ALERT_FIXTURES:-${root}/deploy/observability/tests}"
baseline_file="${COGNEVA_ALERT_COVERAGE_BASELINE:-${root}/deploy/observability/ops/baselines/alert-rule-firing-coverage.baseline}"

stock=0
update=0
grow=0
for arg in "$@"; do
    case "$arg" in
        --stock) stock=1 ;;
        --update-baseline) update=1 ;;
        --allow-grow) grow=1 ;;
        *) echo "usage: $0 [--stock] [--update-baseline [--allow-grow]]" >&2; exit 2 ;;
    esac
done

[ -f "$config" ] || { echo "找不到部署配置：$config" >&2; exit 3; }
[ -d "$fixtures_dir" ] || { echo "找不到夹具目录：$fixtures_dir" >&2; exit 3; }

# 人口与证据一次算完，交给 python 判：bash 里做集合运算是错的（排序规则依赖 LC_ALL，
# 而这里比的是标识符）。
python3 -I - "$config" "$fixtures_dir" "$baseline_file" "$stock" "$update" "$grow" <<'PY'
import glob
import json
import os
import re
import sys

config_path, fixtures_dir, baseline_path = sys.argv[1:4]
stock, update, grow = (a == "1" for a in sys.argv[4:7])

try:
    config = json.load(open(config_path, encoding="utf-8"))
except Exception as e:  # noqa: BLE001 - the reason is the message
    sys.exit(f"部署配置读不了：{config_path}: {e}")
library = ((config.get("observability") or {}).get("infra_watch") or {}).get("rules")
if not isinstance(library, list) or not library:
    sys.exit(f"部署配置里没有 observability.infra_watch.rules：{config_path}")
population = [r.get("name") for r in library if isinstance(r, dict) and r.get("name")]
if not population:
    sys.exit("规则库里一条带名字的规则都没有——人口为空时「全覆盖」是假的")

# 证据：夹具头部 `# rule: <名字>` 行。与跑者取规则的判据是同一条正则，两处漂了就会
# 出现「门说覆盖了、跑者却取不到」或反过来。
named = re.compile(r"^#\s*rule:\s*(\S+)\s*$", re.M)
proofs = {}
# 「被点过名」与「被证明会响」不是一件事：一份只断言安静的夹具（`exp_alerts: []`）证明的
# 是「这条规则在这份数据上没响」，恒假规则恰好满足它。所以另记一格：夹具里有没有一处
# `alertname: <它>` 下面跟着非空的 `exp_alerts`——这才是「会响」的那一半证据。
firing = {}
fixture_files = sorted(glob.glob(os.path.join(fixtures_dir, "*.test.yaml")))
# 零份证据与「每一条规则都还没被证明」不许共用一句话：后者是一种读数（整库记欠账），
# 前者是这条门没看成——目录指错了、夹具改名成 `.test.yml`、或者有人在空目录上跑它。
# 两者在下面的判词里长得一样（covered 为空、uncovered 全库），而在基线恰好覆盖全库时
# 连退出码都一样，所以分母必须在读证据之前先数出来。
if not fixture_files:
    print(
        f"夹具目录里一条 *.test.yaml 都没读到：{fixtures_dir}。零份证据与"
        "「这些规则都还没被证明」在判词上同形——前者是看不了，后者是一整库欠账，"
        "而基线覆盖全库时两者都退 0。先确认目录非空、夹具命名还是 *.test.yaml",
        file=sys.stderr,
    )
    sys.exit(3)
for path in fixture_files:
    text = open(path, encoding="utf-8").read()
    base = os.path.basename(path)
    for name in named.findall(text):
        proofs.setdefault(name, []).append(base)
    current = None
    for line in text.splitlines():
        hit = re.match(r"^\s*alertname:\s*(\S+)\s*$", line)
        if hit:
            current = hit.group(1)
            continue
        # 一条断言块里只认它自己那一层：出现下一个 key 就换对象。
        if re.match(r"^\s*-\s+eval_time:", line) or re.match(r"^\s*alertname:", line):
            current = None
            continue
        if current and re.match(r"^\s*-\s+exp_labels:", line):
            firing.setdefault(current, set()).add(base)

pop = set(population)
covered = pop & set(proofs)
uncovered = pop - set(proofs)
stray = set(proofs) - pop
# 点过名、但从来没被断言过「响」的规则：不算证明，留在欠账里。
silent_only = covered - set(firing)
uncovered |= silent_only
covered -= silent_only

baseline = set()
if os.path.exists(baseline_path):
    for line in open(baseline_path, encoding="utf-8"):
        line = line.strip()
        if line and not line.startswith("#"):
            baseline.add(line)

# 基线里那些「已经不算欠账」的条目：已经被证明，或规则已经不在库里。
retired = baseline - uncovered
# 基线外的新欠账：这一笔新加的、没人跑过的规则。
new_debt = uncovered - baseline

if stock:
    for name in sorted(pop):
        who = ",".join(proofs.get(name, []))
        if name in covered:
            state = "proven"
        elif name in silent_only:
            state = "named-but-never-fires"
        else:
            state = "unproven"
        print(f"{state}\t{name}\t{who}")
    print()
    for name in sorted(stray):
        print(f"stray\t{name}\t{','.join(proofs[name])}")

if update:
    # 基线还不存在＝这门自己刚立起来，第一次写不算「长债」；存在了再变大就必须显式放行。
    # 删掉基线再重建也能绕过这一步，但那要两笔可见的提交，且 baseline 文件本身在 diff 里。
    if not grow and os.path.exists(baseline_path) and len(uncovered) > len(baseline):
        print(
            f"拒绝写基线：现在有 {len(uncovered)} 条没被证明，基线是 {len(baseline)} 条。"
            " 新债要补夹具，不是记进基线（真的要重新划分射程时加 --allow-grow 并在提交信息里说清）。",
            file=sys.stderr,
        )
        sys.exit(1)
    with open(baseline_path, "w", encoding="utf-8") as f:
        f.write(
            "# 进程内那一库（observability.infra_watch.rules）里还没有「会响」证明的规则名。\n"
            "# 一行一条。划掉一条 = 给它写了夹具；新债不许记进来（--update-baseline 会先拒绝）。\n"
        )
        for name in sorted(uncovered):
            f.write(name + "\n")
    print(f"BASELINE WRITTEN：{baseline_path}（未证明 {len(uncovered)} / 全库 {len(pop)}）")
    sys.exit(0)

fail = 0

if new_debt:
    fail = 1
    print(
        f"FAIL：{len(new_debt)} 条规则没有「会响」的证明，也不在基线里"
        "（新加的规则要自带夹具，或在提交信息里说明为什么这一条不适用）:",
        file=sys.stderr,
    )
    for name in sorted(new_debt):
        print(f"  {name}", file=sys.stderr)

if retired:
    fail = 1
    print(
        f"FAIL：基线里 {len(retired)} 条已经不是欠账了，把它们划掉"
        "（已证明，或规则已不在库里——留着就是一张永久免检的许可证）:",
        file=sys.stderr,
    )
    for name in sorted(retired):
        why = "已证明" if name in covered else "规则不在库里"
        print(f"  {name}（{why}）", file=sys.stderr)

if stray:
    fail = 1
    print(
        f"FAIL：{len(stray)} 条夹具点名的规则不在这一库里（改名或删了规则，夹具成了死指针）:",
        file=sys.stderr,
    )
    for name in sorted(stray):
        print(f"  {name}（{','.join(proofs[name])}）", file=sys.stderr)

if fail:
    sys.exit(1)

print(
    f"ALERT FIRING COVERAGE OK：全库 {len(pop)} 条，已证明 {len(covered)} 条，"
    f"基线内未证明 {len(uncovered)} 条（新增零条；其中 {len(silent_only)} 条被夹具点过名、"
    "却从没被断言过响——静格不算证明）。"
)
PY
