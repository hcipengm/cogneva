#!/usr/bin/env bash
# lane: static
# red-case: 某个主题少一个颜色令牌 / :root 与默认主题不逐字相等 / 选择器少一个回调 / bootTheme 在 createRoot 之后 / 两个身份色几乎同色 / 顶栏不读身份色 → 门必须红
# `check-web-theme-picker.sh` 的离线夹具：6 个主题 × 全部令牌 + :root + 入口 + 选择器接线，
# 按六种坏法各剪一处。主题坏了不报错（继承上一个主题的颜色），所以门必须被证明看得见。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-theme-picker.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

theme_block() { # <id> <ink> <line>
    cat <<YML
  {
    id: '${1}',
    tokens: {
      'ink-1000': '${2}',
      line: '${3}',
      'tag-platform': '#e6194b',
      'tag-web': '#3cb44b',
      'tag-model': '#4363d8',
      'tag-alerts': '#f58231',
      'tag-inbox': '#911eb4',
    }
  },
YML
}

mk_tree() { # <dir>
    local dir="$1"
    mkdir -p "${dir}/web/src/styles" "${dir}/web/src/shell"
    {
        echo "export const THEMES = ["
        theme_block a '#111111' '#222222'
        theme_block b '#151515' '#262626'
        theme_block c '#191919' '#2a2a2a'
        theme_block d '#1d1d1d' '#2e2e2e'
        theme_block e '#212121' '#323232'
        theme_block f '#252525' '#363636'
        echo "];"
        echo "export const DEFAULT_THEME = 'a';"
    } >"${dir}/web/src/styles/themes.ts"
    cat >"${dir}/web/src/styles/tokens.css" <<'CSS'
:root {
  --ink-1000: #111111;
  --line: #222222;
  --tag-platform: #e6194b;
  --tag-web: #3cb44b;
  --tag-model: #4363d8;
  --tag-alerts: #f58231;
  --tag-inbox: #911eb4;
}
CSS
    cat >"${dir}/web/src/main.tsx" <<'TSX'
import { bootTheme } from './shell/theme';
import { App } from './App';

bootTheme();
createRoot(document.getElementById('root')!).render(<App />);
TSX
    cat >"${dir}/web/src/App.tsx" <<'TSX'
import { THEMES } from './styles/themes';

export function App() {
  const pick = (id: string) => id;
  return <ThemePicker themes={THEMES} active="a" onPick={pick} />;
}
TSX
    cat >"${dir}/web/src/shell/theme.ts" <<'TS'
const THEME_STORAGE_KEY = 'cogneva_theme';

export function applyTheme(id: string) {
  document.documentElement.dataset.theme = id;
  localStorage.setItem(THEME_STORAGE_KEY, id);
}

export function bootTheme() {
  const saved = localStorage.getItem(THEME_STORAGE_KEY);
  if (saved) applyTheme(saved);
}
TS
    cat >"${dir}/web/src/shell/TitleBar.tsx" <<'TSX'
export function TitleBar() {
  return (
    <div>
      <span style={{ color: 'var(--tag-platform)' }} />
      <span style={{ color: 'var(--tag-web)' }} />
      <span style={{ color: 'var(--tag-model)' }} />
      <span style={{ color: 'var(--tag-alerts)' }} />
      <span style={{ color: 'var(--tag-inbox)' }} />
      <span style={{ color: 'var(--ink-1000)', borderColor: 'var(--line)' }} />
    </div>
  );
}
TSX
}

run_gate() { # <dir>
    bash "${gate}" "$1" 2>&1
}

# 1) 整棵接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整棵接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 某个主题少一个令牌 ⇒ 红。
tree="${work}/missing-token"
mk_tree "${tree}"
sed -i '0,/      .tag-inbox.: .#911eb4.,/s//      /' "${tree}/web/src/styles/themes.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有定义' <<<"${out}" &&
    ok "主题缺令牌 ⇒ 红并点名" ||
    fail "缺令牌没有判红或没点名（rc=${rc}）：${out}"

# 3) :root 与默认主题不逐字相等 ⇒ 红。
tree="${work}/root-mismatch"
mk_tree "${tree}"
sed -i 's/--ink-1000: #111111;/--ink-1000: #101010;/' "${tree}/web/src/styles/tokens.css"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '首帧与渲染后的第一屏' <<<"${out}" &&
    ok ":root 不一致 ⇒ 红并点名" ||
    fail ":root 不一致没有判红或没点名（rc=${rc}）：${out}"

# 4) 选择器少一个回调 ⇒ 红。
tree="${work}/picker-prop"
mk_tree "${tree}"
sed -i 's/ onPick={pick}//' "${tree}/web/src/App.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没接 onPick=' <<<"${out}" &&
    ok "少回调 ⇒ 红并点名" ||
    fail "少回调没有判红或没点名（rc=${rc}）：${out}"

# 5) bootTheme 在 createRoot 之后 ⇒ 红。
tree="${work}/boot-order"
mk_tree "${tree}"
python3 - "${tree}/web/src/main.tsx" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("bootTheme();\ncreateRoot(", "createRoot(")
s = s.replace("createRoot(document.getElementById('root')!).render(<App />);",
              "createRoot(document.getElementById('root')!).render(<App />);\nbootTheme();")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'bootTheme() 发生在 createRoot() 之后' <<<"${out}" &&
    ok "boot 顺序反了 ⇒ 红并点名" ||
    fail "boot 顺序没有判红或没点名（rc=${rc}）：${out}"

# 6) 两个身份色几乎同色 ⇒ 红。
tree="${work}/same-color"
mk_tree "${tree}"
sed -i "s/'tag-web': '#3cb44b'/'tag-web': '#e6194b'/" "${tree}/web/src/styles/themes.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '几乎同色' <<<"${out}" &&
    ok "同色 ⇒ 红并点名" ||
    fail "同色没有判红或没点名（rc=${rc}）：${out}"

# 7) 顶栏不读身份色 ⇒ 红。
tree="${work}/title-missing"
mk_tree "${tree}"
sed -i "/var(--tag-inbox)/d" "${tree}/web/src/shell/TitleBar.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有读 --tag-inbox' <<<"${out}" &&
    ok "顶栏不读 ⇒ 红并点名" ||
    fail "顶栏不读没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-theme-picker.test: all checks passed"
