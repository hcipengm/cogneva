#!/usr/bin/env bash
# lane: static
# `project-values.py` 的两问：
#   1. 有叶子没有来源时，投影器拒绝生成并点名它们；全部有来源时，`--check` 必须绿。
#      两条不许混：一个没有规则就猜默认值的投影器，正是要删掉的手填数。
#   2. 每条 `fixed` 规则的值都必须与 values.yaml 今天写的一致——规则不是投影器的
#      私有看法，是把那一处数读回它的来源；不一致就红，直到迁移完成。
# red-case: 叶子没有来源 / 某条 fixed 规则与 values.yaml 不一致 → 拒绝生成并点名
set -uo pipefail
root=$(git rev-parse --show-toplevel)
script="$root/deploy/scripts/project-values.py"
values="$root/deploy/helm/cogneva/values.yaml"
fail=0
ok() { printf 'ok   %s\n' "$1"; }
bad() { printf 'FAIL %s\n' "$1" >&2; fail=1; }

out=$(python3 "$script" --check --values "$values" 2>&1)
rc=$?
if grep -q "leaf/leaves have no source" <<<"$out"; then
  # 迁移未完成：退出码必须是 2，且清单非空。
  if [ "$rc" -eq 2 ] && grep -qE "^  [a-zA-Z]" <<<"$out"; then
    ok "unmapped leaves are refused and named"
  else
    bad "unmapped leaves: rc=$rc, output=$out"
  fi
elif [ "$rc" -eq 0 ]; then
  ok "the projection matches the file"
else
  bad "projection check failed: rc=$rc, output=$out"
fi

python3 - "$script" "$values" <<'PY'
import importlib.util, sys
import yaml

script, values = sys.argv[1], sys.argv[2]
spec = importlib.util.spec_from_file_location("project_values", script)
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)

data = yaml.safe_load(open(values).read())
bad = []
for path, rule in mod.RULES.items():
    node = data
    try:
        for part in path.split("."):
            node = node[part]
    except (KeyError, TypeError):
        bad.append(f"{path}: not in {values}")
        continue
    try:
        projected = mod.value_of(rule)
    except SystemExit as e:
        bad.append(f"{path}: cannot project: {e}")
        continue
    if str(node) != str(projected):
        bad.append(f"{path}: values has {node!r}, rule says {projected!r}")

# 换输入 ⇒ 值跟着变：render 是规则的纯函数，改一条规则的值就改一行输出。
tree = mod.build_tree()
before = "\n".join(mod.render(tree))
path = next(p for p, r in mod.RULES.items() if r[0] == mod.FIXED)
old = mod.RULES[path]
leaf = path.split(".")[-1]
mod.RULES[path] = mod.fixed("9999", old[2], old[3])
changed = "\n".join(mod.render(mod.build_tree()))
mod.RULES[path] = old
if before == changed:
    bad.append("changing a fixed rule did not change the projection")
elif '"9999"' not in changed:
    bad.append("the changed value is not the one rendered")

# 一处改名要同时移动跟着它的那一处：`storage.retain` 是同一个类的另一个名字。
name_path = "storage.localRetainClass.name"
old_name = mod.RULES[name_path]
mod.RULES[name_path] = mod.fixed("other-class", old_name[2], old_name[3])
moved = "\n".join(mod.render(mod.build_tree()))
mod.RULES[name_path] = old_name
if moved.count('"other-class"') < 2:
    bad.append("renaming the retained class did not move every claim that names it")

if bad:
    print("FAIL project-values rules:\n  " + "\n  ".join(bad), file=sys.stderr)
    sys.exit(1)
print("ok   every fixed rule agrees with the file and follows its input")
PY
[ $? -eq 0 ] || fail=1

exit "$fail"
