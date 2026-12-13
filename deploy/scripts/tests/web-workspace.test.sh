#!/usr/bin/env bash
# lane: static
# red-case: 搜索不跳符号链接 / 保存不收底稿指纹 / 文件页不处理 409 / 工作台又画对话 / 员工页写死段数上限 / 上传不过容量 → 门必须红
# `check-web-workspace.sh` 的离线夹具：一棵从入口可达的最小前端树 + 网关 ide.rs 的函数体，
# 按六种坏法各剪一处。工作区的坏法全是「搜索看不见、落点不消费、覆盖不问、上限只画不问」，
# 所以门的「看得见」必须被证明。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-workspace.sh"
[ -f "${gate}" ] || { echo "FAIL: 门不在：${gate}" >&2; exit 1; }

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
    mkdir -p "${dir}/web/src/views" "${dir}/web/src/api" "${dir}/crates/cog-gateway/src"
    cat >"${dir}/web/src/api/client.ts" <<'TS'
const SEARCH = "/api/v1/ide/search";
const USAGE = "/api/v1/ide/usage";

export async function searchWorkspace(q: string) {
  return api.get(SEARCH, { q });
}
export async function getWorkspaceUsage() {
  return api.get(USAGE);
}
export async function saveWorkspaceFile(path: string, text: string, expectHash: string) {
  return api.put(path, { text, expect_hash: expectHash });
}
TS
    cat >"${dir}/web/src/main.tsx" <<'TSX'
import { App } from './App';

export function bootstrap() {
  return <App />;
}
TSX
    cat >"${dir}/web/src/App.tsx" <<'TSX'
import { FilesView } from './views/FilesView';
import { PeopleView } from './views/PeopleView';
import { SearchPanel } from './views/SearchPanel';
import { WorkspaceUsage } from './views/WorkspaceUsage';

export function App() {
  return (
    <div>
      <SearchPanel />
      <FilesView />
      <PeopleView />
      <WorkspaceUsage />
    </div>
  );
}
TSX
    cat >"${dir}/web/src/views/SearchPanel.tsx" <<'TSX'
import { searchWorkspace } from '@/api/client';

export function SearchPanel() {
  const run = (q: string) => {
    const hits = searchWorkspace(q);
    openTab(hits[0].path);
    setReveal({ path: hits[0].path, line: hits[0].line });
  };
  return <input onChange={(e) => run(e.target.value)} />;
}
TSX
    cat >"${dir}/web/src/views/FilesView.tsx" <<'TSX'
import { saveWorkspaceFile } from '@/api/client';

export function FilesView() {
  const [conflict, setConflict] = useState(false);
  const save = async (text: string, hash: string) => {
    if (reveal.path) {
      openTab(reveal.path);
      setReveal(null);
    }
    try {
      await saveWorkspaceFile(path, text, hash);
    } catch (e) {
      if (e.status === 409) setConflict(true);
    }
  };
  return <pre>{String(conflict)}</pre>;
}
TSX
    cat >"${dir}/web/src/views/PeopleView.tsx" <<'TSX'
export function PeopleView() {
  const [selected, setSelected] = useState('p1');
  return <ConversationPane sessionId={selected} />;
}
TSX
    cat >"${dir}/web/src/views/WorkspaceUsage.tsx" <<'TSX'
import { getWorkspaceUsage } from '@/api/client';

export function WorkspaceUsage() {
  const usage = getWorkspaceUsage();
  return <span>{usage.used}</span>;
}
TSX
    cat >"${dir}/crates/cog-gateway/src/lib.rs" <<'RS'
const SEARCH: &str = "/api/v1/ide/search";
const USAGE: &str = "/api/v1/ide/usage";
RS
    cat >"${dir}/crates/cog-gateway/src/ide.rs" <<'RS'
fn search_workspace() {
    let entries = walk().filter(|e| !e.path().is_symlink());
    let q = "non-empty q";
}

fn measure_usage() {}

fn ensure_unchanged() {}

struct WriteBody {
    text: String,
    expect_hash: String,
}

pub async fn write_handler() {
    check_capacity().await;
    ensure_unchanged().await;
}

pub async fn upload_handler() {
    check_capacity().await;
}
RS
}

run_gate() { # <dir>
    bash "${gate}" "$1" 2>&1
}

# 1) 整条链接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整条链接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 搜索不跳符号链接 ⇒ 红。
tree="${work}/symlink"
mk_tree "${tree}"
sed -i 's/!e.path().is_symlink()/true/' "${tree}/crates/cog-gateway/src/ide.rs"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '符号链接' <<<"${out}" &&
    ok "不跳符号链接 ⇒ 红并点名" ||
    fail "不跳符号链接没有判红或没点名（rc=${rc}）：${out}"

# 3) 保存不收底稿指纹 ⇒ 红。
tree="${work}/no-hash"
mk_tree "${tree}"
sed -i 's/export async function saveWorkspaceFile(path: string, text: string, expectHash: string) {/export async function saveWorkspaceFile(path: string, text: string) {/' \
    "${tree}/web/src/api/client.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '不收底稿指纹' <<<"${out}" &&
    ok "不收指纹 ⇒ 红并点名" ||
    fail "不收指纹没有判红或没点名（rc=${rc}）：${out}"

# 4) 文件页不处理 409 ⇒ 红。
tree="${work}/no-409"
mk_tree "${tree}"
sed -i 's/      if (e.status === 409) setConflict(true);/      void e;/' \
    "${tree}/web/src/views/FilesView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有处理 409' <<<"${out}" &&
    ok "不处理 409 ⇒ 红并点名" ||
    fail "不处理 409 没有判红或没点名（rc=${rc}）：${out}"

# 5) 工作台又画对话 ⇒ 红。
tree="${work}/workbench"
mk_tree "${tree}"
printf 'export function WorkbenchView() { return <ConversationPane sessionId="x" />; }\n' \
    >"${tree}/web/src/views/WorkbenchView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '工作台是四格读数' <<<"${out}" &&
    ok "工作台画对话 ⇒ 红并点名" ||
    fail "工作台画对话没有判红或没点名（rc=${rc}）：${out}"

# 6) 员工页写死段数上限 ⇒ 红。
tree="${work}/max"
mk_tree "${tree}"
sed -i 's/  const \[selected, setSelected\] = useState(.p1.);/  const MAX_SESSIONS = 3;\n  const [selected, setSelected] = useState("p1");/' \
    "${tree}/web/src/views/PeopleView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '写死的段数上限' <<<"${out}" &&
    ok "写死上限 ⇒ 红并点名" ||
    fail "写死上限没有判红或没点名（rc=${rc}）：${out}"

# 7) 上传不过容量 ⇒ 红。
tree="${work}/upload"
mk_tree "${tree}"
python3 - "${tree}/crates/cog-gateway/src/ide.rs" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("pub async fn upload_handler() {\n    check_capacity().await;\n}", "pub async fn upload_handler() {}")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'upload_handler 落盘前没有过 check_capacity' <<<"${out}" &&
    ok "上传不过容量 ⇒ 红并点名" ||
    fail "上传不过容量没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-workspace.test: all checks passed"
