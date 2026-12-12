#!/usr/bin/env bash
# lane: web
# deps: node,tsc
# red-case: 替换从前往后拼（连续命中错位）/ 搜索大小写敏感 / 替换结果不写草稿 / 直接写盘 / 少一个入口 → 门必须红
# `check-web-replace-semantics.sh` 的夹具：一份可单文件编译的 highlight.ts + 一条视图接线，
# 按五种坏法各改一处。这道门本身就是「把函数编译出来在 node 里跑」，所以它的红也必须真跑出来。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-replace-semantics.sh"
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

mk_tree() { # <dir> — 门、可编译的函数、接好的视图、指向真依赖的 node_modules
    local dir="$1"
    mkdir -p "${dir}/deploy/scripts" "${dir}/web/src/files" "${dir}/web/src/views"
    cp "${gate}" "${dir}/deploy/scripts/check-web-replace-semantics.sh"
    ln -s "${node_modules}" "${dir}/web/node_modules"
    cat >"${dir}/web/src/files/highlight.ts" <<'TS'
export function replaceMatches(
  text: string,
  query: string,
  replacement: string,
  only?: number,
): { text: string; replaced: number } {
  if (!query) return { text, replaced: 0 };
  const lower = text.toLowerCase();
  const needle = query.toLowerCase();
  const hits: number[] = [];
  let from = 0;
  for (;;) {
    const at = lower.indexOf(needle, from);
    if (at < 0) break;
    hits.push(at);
    from = at + needle.length;
  }
  const chosen = only === undefined ? hits : hits[only] === undefined ? [] : [hits[only]];
  let out = '';
  let cursor = 0;
  for (const at of chosen) {
    out += text.slice(cursor, at) + replacement;
    cursor = at + query.length;
  }
  out += text.slice(cursor);
  return { text: out, replaced: chosen.length };
}
TS
    cat >"${dir}/web/src/views/FilesView.tsx" <<'TSX'
export function FilesView() {
  const [draft, setDraft] = useState('');
  const replace = (all: boolean) => {
    const out = replaceMatches(draft, query, replacement, all ? undefined : 0);
    setDraft(out.text);
  };
  return (
    <div>
      <button onClick={() => replace(true)}>all</button>
      <button onClick={() => replace(false)}>one</button>
    </div>
  );
}
TSX
}

run_gate() { # <dir>
    bash "${1}/deploy/scripts/check-web-replace-semantics.sh" "$1" 2>&1
}

# 1) 语义与接线都对 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "语义与视图接线都对 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 替换用 replaceAll（大小写敏感、且不认只替换一处）⇒ 红。
tree="${work}/naive"
mk_tree "${tree}"
cat >"${tree}/web/src/files/highlight.ts" <<'TS'
export function replaceMatches(text: string, query: string, replacement: string, _only?: number) {
  const out = text.split(query).join(replacement);
  return { text: out, replaced: 1 };
}
TS
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '替换语义不对' <<<"${out}" &&
    ok "朴素替换 ⇒ 红" ||
    fail "朴素替换没有判红（rc=${rc}）：${out}"

# 3) 结果不写草稿 ⇒ 红。
tree="${work}/no-draft"
mk_tree "${tree}"
sed -i 's/    setDraft(out.text);/    void out;/' "${tree}/web/src/views/FilesView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有写进草稿' <<<"${out}" &&
    ok "不写草稿 ⇒ 红并点名" ||
    fail "不写草稿没有判红或没点名（rc=${rc}）：${out}"

# 4) 替换直接写盘 ⇒ 红。
tree="${work}/writes-disk"
mk_tree "${tree}"
sed -i 's/    setDraft(out.text);/    setDraft(out.text);\n    saveWorkspaceFile(path, out.text);/' \
    "${tree}/web/src/views/FilesView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '直接写了盘' <<<"${out}" &&
    ok "直接写盘 ⇒ 红并点名" ||
    fail "直接写盘没有判红或没点名（rc=${rc}）：${out}"

# 5) 少一个入口（只留全部替换）⇒ 红。
tree="${work}/one-entry"
mk_tree "${tree}"
sed -i 's|onClick={() => replace(false)}|onClick={() => replace(true)}|' \
    "${tree}/web/src/views/FilesView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有各接一个入口' <<<"${out}" &&
    ok "少入口 ⇒ 红并点名" ||
    fail "少入口没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-replace-semantics.test: all checks passed"
