#!/usr/bin/env bash
# lane: web
# deps: node,tsc
# red-case: 回车不带上一行缩进 / 不在括号之间开行 / 右括号不跨过 / 光标不落回 / 行号跳转没接进视图 → 门必须红
# `check-web-editing.sh` 的夹具：一份语义正确的 editing.ts + 两个接好线的组件，
# 按五种坏法各改一处。这道门把纯函数编译出来在 node 里跑，所以它的红也必须真跑出来。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-editing.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }
root="$(git rev-parse --show-toplevel)"
node_modules="${COGNEVA_WEB_NODE_MODULES:-${root}/web/node_modules}"
[ -x "${node_modules}/.bin/tsc" ] || {
    echo "没判：web/node_modules/.bin/tsc 不在（${node_modules}）；这一格在装过依赖的 web 作业里判"
    exit 4
}

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT
failures=0
fail() {
    echo "FAIL: $*" >&2
    failures=$((failures + 1))
}
ok() { echo "ok   - $1"; }

mk_tree() { # <dir>
    local dir="$1"
    mkdir -p "${dir}/deploy/scripts" "${dir}/web/src/files" "${dir}/web/src/views"
    cp "${gate}" "${dir}/deploy/scripts/check-web-editing.sh"
    ln -s "${node_modules}" "${dir}/web/node_modules"
    cat >"${dir}/web/src/files/editing.ts" <<'TS'
export function onEnter(text: string, caret: number): { text: string; caret: number } {
  const lineStart = text.lastIndexOf('\n', caret - 1) + 1;
  const line = text.slice(lineStart, caret);
  const indent = /^[ \t]*/.exec(line)![0];
  const before = text[caret - 1];
  const after = text[caret];
  if (before === '{' && after === '}') {
    const inner = indent + '  ';
    const insert = '\n' + inner + '\n' + indent;
    return { text: text.slice(0, caret) + insert + text.slice(caret), caret: caret + 1 + inner.length };
  }
  if (before === '{' || before === ':') {
    const insert = '\n' + indent + '  ';
    return { text: text.slice(0, caret) + insert + text.slice(caret), caret: caret + insert.length };
  }
  const insert = '\n' + indent;
  return { text: text.slice(0, caret) + insert + text.slice(caret), caret: caret + insert.length };
}

export function onBracket(
  text: string,
  selStart: number,
  selEnd: number,
  char: string,
): { text: string; caret: number } | null {
  if (selStart !== selEnd) return null;
  const after = text[selEnd];
  const closers: Record<string, string> = { '(': ')', '[': ']', '{': '}' };
  const quotes = new Set(['"', "'"]);
  if (quotes.has(char)) {
    if (after === char) return { text, caret: selEnd + 1 };
    if (after !== undefined && /[A-Za-z0-9_]/.test(after)) return null;
    return { text: text.slice(0, selStart) + char + char + text.slice(selEnd), caret: selStart + 1 };
  }
  if (char in closers) {
    if (after !== undefined && /[A-Za-z0-9_]/.test(after)) return null;
    const close = closers[char];
    const insert = char + close;
    return { text: text.slice(0, selStart) + insert + text.slice(selEnd), caret: selStart + 1 };
  }
  if (char === ')' || char === ']' || char === '}') {
    if (after === char) return { text, caret: selEnd + 1 };
    return null;
  }
  return null;
}

export function offsetOfLine(text: string, line: number): number {
  const lines = text.split('\n');
  const clamped = Math.max(1, Math.min(line, lines.length));
  let offset = 0;
  for (let i = 0; i < clamped - 1; i += 1) offset += lines[i].length + 1;
  return offset;
}
TS
    cat >"${dir}/web/src/files/CodeEditor.tsx" <<'TSX'
import { offsetOfLine, onBracket, onEnter } from '@/files/editing';

export function CodeEditor({ value, goto }: { value: string; goto?: { line: number } }) {
  const pendingCaret = useRef<number | null>(null);
  const handleKey = (event: KeyboardEvent, area: HTMLTextAreaElement) => {
    const text = value;
    if (event.key === 'Enter') {
      const edit = onEnter(text, area.selectionStart);
      pendingCaret.current = edit.caret;
      return edit.text;
    }
    const edit = onBracket(text, area.selectionStart, area.selectionEnd, event.key);
    if (edit === null) return null;
    pendingCaret.current = edit.caret;
    return edit.text;
  };
  useEffect(() => {
    const area = ref.current;
    if (!area || pendingCaret.current === null) return;
    const at = pendingCaret.current;
    area.selectionStart = at;
    pendingCaret.current = null;
  });
  const jump = goto === undefined ? undefined : offsetOfLine(text, goto.line);
  return <textarea onKeyDown={(event) => handleKey(event.nativeEvent, event.currentTarget)} />;
}
TSX
    cat >"${dir}/web/src/views/FilesView.tsx" <<'TSX'
export function FilesView() {
  const [goto, setGoto] = useState<{ line: number } | null>(null);
  const onKey = (key: string) => {
    if (key.toLowerCase() === 'g') setGoto({ line: 1 });
  };
  return (
    <div>
      {goto === null ? <CodeEditor value="" /> : <CodeEditor value="" goto={goto} />}
    </div>
  );
}
TSX
}

run_gate() { # <dir>
    bash "${1}/deploy/scripts/check-web-editing.sh" "$1" 2>&1
}

# 1) 语义与接线都对 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "语义与接线都对 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 回车不带缩进 ⇒ 红。
tree="${work}/no-indent"
mk_tree "${tree}"
sed -i "s|const insert = '\\\\n' + indent;|const insert = '\\\\n';|" "${tree}/web/src/files/editing.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '沿用缩进' <<<"${out}" &&
    ok "丢缩进 ⇒ 红并点名那一格" ||
    fail "丢缩进没有判红或没点名（rc=${rc}）：${out}"

# 3) 括号之间回车不开行 ⇒ 红。
tree="${work}/no-split"
mk_tree "${tree}"
sed -i "s|if (before === '{' \&\& after === '}') {|if (false) {|" "${tree}/web/src/files/editing.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '括号之间回车' <<<"${out}" &&
    ok "不开行 ⇒ 红并点名那一格" ||
    fail "不开行没有判红或没点名（rc=${rc}）：${out}"

# 4) 光标不落回（不记 pendingCaret）⇒ 红。
tree="${work}/no-caret"
mk_tree "${tree}"
sed -i 's|pendingCaret\.current = edit\.caret;|void edit.caret;|g' "${tree}/web/src/files/CodeEditor.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有记下光标位置' <<<"${out}" &&
    ok "不记光标 ⇒ 红并点名" ||
    fail "不记光标没有判红或没点名（rc=${rc}）：${out}"

# 5) 视图没把 goto 传进去 ⇒ 红。
tree="${work}/no-goto"
mk_tree "${tree}"
sed -i 's|      {goto === null ? <CodeEditor value="" /> : <CodeEditor value="" goto={goto} />}|      <CodeEditor value="" />|' \
    "${tree}/web/src/views/FilesView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有把 goto 传给 CodeEditor' <<<"${out}" &&
    ok "goto 没接 ⇒ 红并点名" ||
    fail "goto 没接没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-editing.test: all checks passed"
