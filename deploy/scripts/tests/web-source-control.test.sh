#!/usr/bin/env bash
# lane: web
# deps: node,tsc
# red-case: diff 的「看哪一侧」写成常量 / ActivityId 少 scm / registry 少 diff 页 / 网关没关钩子 / pairHunk 把多出的删除并进同一行 / 有取数函数没人调用 → 门必须红
# `check-web-source-control.sh` 的夹具：七条路由的接线 + 网关两份文件 + 一个真跑的
# pairHunk，按六种坏法各剪一处。对齐算法读代码看不出错位，所以必须编译出来实跑。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-source-control.sh"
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
    mkdir -p "${dir}/web/src/views" "${dir}/web/src/api" "${dir}/web/src/shell" "${dir}/web/src/files" \
        "${dir}/deploy/scripts" "${dir}/crates/cog-gateway/src"
    cp "${gate}" "${dir}/deploy/scripts/check-web-source-control.sh"
    ln -s "${node_modules}" "${dir}/web/node_modules"
    cat >"${dir}/web/src/api/client.ts" <<'TS'
const STATUS = "/api/v1/ide/git/status";
const LOG = "/api/v1/ide/git/log";
const DIFF = "/api/v1/ide/git/diff";
const INIT = "/api/v1/ide/git/init";
const STAGE = "/api/v1/ide/git/stage";
const UNSTAGE = "/api/v1/ide/git/unstage";
const COMMIT = "/api/v1/ide/git/commit";

export async function getScmStatus() {}
export async function getScmLog() {}
export async function getScmDiff(path: string, side: string) {}
export async function initWorkspaceRepo() {}
export async function stagePaths() {}
export async function unstagePaths() {}
export async function commitStaged() {}
TS
    cat >"${dir}/web/src/main.tsx" <<'TSX'
import { App } from './App';

export function bootstrap() {
  return <App />;
}
TSX
    cat >"${dir}/web/src/App.tsx" <<'TSX'
import { SourceControlView } from './views/SourceControlView';

export function App() {
  return <SourceControlView />;
}
TSX
    cat >"${dir}/web/src/views/SourceControlView.tsx" <<'TSX'
import {
  commitStaged,
  getScmDiff,
  getScmLog,
  getScmStatus,
  initWorkspaceRepo,
  stagePaths,
  unstagePaths,
} from '@/api/client';

export function SourceControlView() {
  const status = getScmStatus();
  const log = getScmLog();
  const open = (path: string, side: string) => ({
    view: 'diff',
    id: `diff:${path}`,
    load: () => getScmDiff(path, side),
  });
  return (
    <div>
      <button onClick={() => initWorkspaceRepo()}>init</button>
      <button onClick={() => stagePaths()}>stage</button>
      <button onClick={() => unstagePaths()}>unstage</button>
      <button onClick={() => commitStaged()}>commit</button>
      <ul>{status.length + log.length}</ul>
    </div>
  );
}
TSX
    cat >"${dir}/web/src/views/registry.tsx" <<'TSX'
import { DiffView } from './DiffView';
import { SourceControlView } from './SourceControlView';

export function ViewFor({ id }: { id: string }) {
  switch (id) {
    case 'scm':
      return <SourceControlView />;
    case 'diff':
      return <DiffView />;
    default:
      return null;
  }
}
TSX
    cat >"${dir}/web/src/views/DiffView.tsx" <<'TSX'
export function DiffView() {
  return null;
}
TSX
    cat >"${dir}/web/src/shell/store.ts" <<'TS'
export type ActivityId = 'chat' | 'scm';
export const VIEW_TITLES = {
  chat: 'Chat',
  scm: 'Source control',
};
TS
    cat >"${dir}/web/src/shell/ActivityBar.tsx" <<'TSX'
const ITEMS = [{ id: 'chat' }, { id: 'scm' }];

export function ActivityBar() {
  return <nav>{ITEMS.map((item) => <button key={item.id}>{item.id}</button>)}</nav>;
}
TSX
    cat >"${dir}/web/src/files/diff.ts" <<'TS'
export type DiffLine = {
  kind: 'context' | 'del' | 'add';
  old_no: number | null;
  new_no: number | null;
  text: string;
};

export function pairHunk(input: { lines: DiffLine[] }): Array<{ left: DiffLine | null; right: DiffLine | null }> {
  const rows: Array<{ left: DiffLine | null; right: DiffLine | null }> = [];
  let dels: DiffLine[] = [];
  let adds: DiffLine[] = [];
  const flush = () => {
    const count = Math.max(dels.length, adds.length);
    for (let i = 0; i < count; i += 1) rows.push({ left: dels[i] ?? null, right: adds[i] ?? null });
    dels = [];
    adds = [];
  };
  for (const line of input.lines) {
    if (line.kind === 'del') {
      dels.push(line);
      continue;
    }
    if (line.kind === 'add') {
      adds.push(line);
      continue;
    }
    flush();
    rows.push({ left: line, right: line });
  }
  flush();
  return rows;
}
TS
    cat >"${dir}/crates/cog-gateway/src/lib.rs" <<'RS'
fn routes() {
    let _ = ("/api/v1/ide/git/status", scm::status_handler);
    let _ = ("/api/v1/ide/git/log", scm::log_handler);
    let _ = ("/api/v1/ide/git/diff", scm::diff_handler);
    let _ = ("/api/v1/ide/git/init", scm::init_handler);
    let _ = ("/api/v1/ide/git/stage", scm::stage_handler);
    let _ = ("/api/v1/ide/git/unstage", scm::unstage_handler);
    let _ = ("/api/v1/ide/git/commit", scm::commit_handler);
}
RS
    cat >"${dir}/crates/cog-gateway/src/scm.rs" <<'RS'
const FLAGS: &[&str] = &["core.hooksPath=/dev/null", "commit.gpgsign=false", "--no-ext-diff", "--no-textconv"];

fn root() {}

pub async fn status_handler() {
    let p = resolve_under(&root, ".");
}
pub async fn log_handler() {}
pub async fn diff_handler() {}
pub async fn init_handler() {}
pub async fn stage_handler() {}
pub async fn unstage_handler() {}
pub async fn commit_handler() {}
RS
    cat >"${dir}/crates/cog-gateway/src/ide.rs" <<'RS'
fn is_git_dir(name: &std::ffi::OsStr) -> bool {
    name == std::ffi::OsStr::new(".git")
}

fn accept(component: std::path::Component<'_>) -> bool {
    match component {
        std::path::Component::Normal(name) if is_git_dir(name) => false,
        _ => true,
    }
}
RS
}

run_gate() { # <dir>
    bash "${1}/deploy/scripts/check-web-source-control.sh" "$1" 2>&1
}

# 1) 整棵接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整棵接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) diff 的「看哪一侧」写成常量 ⇒ 红。
tree="${work}/constant-side"
mk_tree "${tree}"
sed -i 's|load: () => getScmDiff(path, side),|load: () => getScmDiff(path, true),|' \
    "${tree}/web/src/views/SourceControlView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '看哪一侧被写成了一个常量' <<<"${out}" &&
    ok "常量侧 ⇒ 红并点名" ||
    fail "常量侧没有判红或没点名（rc=${rc}）：${out}"

# 3) ActivityId 少 scm ⇒ 红。
tree="${work}/no-activity"
mk_tree "${tree}"
sed -i "s/export type ActivityId = 'chat' | 'scm';/export type ActivityId = 'chat';/" \
    "${tree}/web/src/shell/store.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q "ActivityId 里没有 'scm'" <<<"${out}" &&
    ok "少身份 ⇒ 红并点名" ||
    fail "少身份没有判红或没点名（rc=${rc}）：${out}"

# 4) registry 少 diff 页 ⇒ 红。
tree="${work}/no-diff"
mk_tree "${tree}"
sed -i "s/    case 'diff':/    case 'other':/" "${tree}/web/src/views/registry.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q "case 'diff'" <<<"${out}" &&
    ok "少 diff 页 ⇒ 红并点名" ||
    fail "少 diff 页没有判红或没点名（rc=${rc}）：${out}"

# 5) 网关没关钩子 ⇒ 红。
tree="${work}/hooks"
mk_tree "${tree}"
sed -i 's/"core.hooksPath=\/dev\/null", //' "${tree}/crates/cog-gateway/src/scm.rs"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '钩子没关' <<<"${out}" &&
    ok "钩子没关 ⇒ 红并点名" ||
    fail "钩子没关没有判红或没点名（rc=${rc}）：${out}"

# 6) pairHunk 把多出的删除并进同一行（只配成对、多出的丢掉）⇒ 红。
tree="${work}/pairing"
mk_tree "${tree}"
python3 - "${tree}/web/src/files/diff.ts" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
start = s.index("  const flush = () => {")
end = s.index("  };", start) + 4
s = s[:start] + "  const flush = () => {}\n" + s[end:]
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '得到' <<<"${out}" &&
    ok "错位配对 ⇒ 红并报实际配对" ||
    fail "错位配对没有判红或没点名（rc=${rc}）：${out}"

# 7) 有取数函数没人调用 ⇒ 红。
tree="${work}/dead"
mk_tree "${tree}"
python3 - "${tree}/web/src/views/SourceControlView.tsx" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("  getScmLog,\n", "")
s = s.replace("  const log = getScmLog();\n", "")
s = s.replace("      <ul>{status.length + log.length}</ul>", "      <ul>{status.length}</ul>")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有人调用 getScmLog' <<<"${out}" &&
    ok "死取数函数 ⇒ 红并点名" ||
    fail "死取数函数没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-source-control.test: all checks passed"
