#!/usr/bin/env bash
# lane: static
# red-case: 少了「没有凭证」或「整库数据」那句 / 仍保留口令框 / 设置面没渲染那一格 / 导出按钮不按 running 禁用 / 四个动作少一个 → 门必须红
# `check-web-backup-export-panel.sh` 的离线夹具：一棵三文件的最小前端树（入口→设置面→
# 取数面），整屏接好是绿的，按五种坏法各剪一处。这一屏的失败全是「页面少一句/少一格」，
# 所以门的「看得见」必须被证明过。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-backup-export-panel.sh"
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
    mkdir -p "${dir}/web/src/views" "${dir}/web/src/api"
    cat >"${dir}/web/src/main.tsx" <<'TSX'
import { SettingsView } from './views/SettingsView';

export function App() {
  return <SettingsView />;
}
TSX
    cat >"${dir}/web/src/api/client.ts" <<'TS'
const EXPORT_ROUTE = "/api/v1/admin/backup/export";
const LIST_ROUTE = "/api/v1/admin/backup/packages";
const ONE_ROUTE = "/api/v1/admin/backup/packages/${encodeURIComponent(name)}";

export async function listBackupPackages() {}
export async function startBackupExport() {}
export async function deleteBackupPackage() {}
export async function downloadBackupPackage() {}
TS
    cat >"${dir}/web/src/views/SettingsView.tsx" <<'TSX'
function BackupExportSection() {
  const [running, setRunning] = useState(false);
  const packages = useResource(listBackupPackages);
  return (
    <section>
      <p>包里没有凭证，但装着整库数据。</p>
      <button disabled={running} onClick={() => startBackupExport()}>export</button>
      <button onClick={() => downloadBackupPackage()}>download</button>
      <button onClick={() => deleteBackupPackage()}>delete</button>
      <ul>{packages.length}</ul>
    </section>
  );
}

export function SettingsView() {
  return (
    <section>
      <BackupExportSection />
    </section>
  );
}
TSX
}

run_gate() { # <dir>
    bash "${gate}" "$1" 2>&1
}

# 1) 整屏接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整屏接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 少了「整库数据」那句 ⇒ 红并点名。
tree="${work}/no-plaintext"
mk_tree "${tree}"
sed -i 's/包里没有凭证，但装着整库数据。/包里没有凭证。/' \
    "${tree}/web/src/views/SettingsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '整库数据' <<<"${out}" &&
    ok "少整库数据那句 ⇒ 红并点名" ||
    fail "少整库数据那句没有判红或没点名（rc=${rc}）：${out}"

# 2b) 少了「没有凭证」那句 ⇒ 红并点名。
tree="${work}/no-credential-warning"
mk_tree "${tree}"
sed -i 's/包里没有凭证，但装着整库数据。/包里装着整库数据。/' \
    "${tree}/web/src/views/SettingsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有凭证' <<<"${out}" &&
    ok "少没有凭证那句 ⇒ 红并点名" ||
    fail "少没有凭证那句没有判红或没点名（rc=${rc}）：${out}"

# 3) 设置面没渲染那一格 ⇒ 红。
tree="${work}/not-rendered"
mk_tree "${tree}"
sed -i 's|      <BackupExportSection />||' "${tree}/web/src/views/SettingsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有渲染 <BackupExportSection />' <<<"${out}" &&
    ok "没渲染 ⇒ 红并点名" ||
    fail "没渲染没有判红或没点名（rc=${rc}）：${out}"

# 4) 导出按钮不按 running 禁用 ⇒ 红。
tree="${work}/not-disabled"
mk_tree "${tree}"
sed -i 's/disabled={running} //' "${tree}/web/src/views/SettingsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有按 running 禁用' <<<"${out}" &&
    ok "不禁用 ⇒ 红并点名" ||
    fail "不禁用没有判红或没点名（rc=${rc}）：${out}"

# 5) 取数面少一个导出的函数 ⇒ 红。
tree="${work}/missing-fn"
mk_tree "${tree}"
sed -i '/export async function deleteBackupPackage/d' "${tree}/web/src/api/client.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有导出 deleteBackupPackage' <<<"${out}" &&
    ok "少取数函数 ⇒ 红并点名" ||
    fail "少取数函数没有判红或没点名（rc=${rc}）：${out}"

# 6) 仍保留口令框 ⇒ 红并点名。
tree="${work}/passphrase-back"
mk_tree "${tree}"
sed -i 's|<p>包里没有凭证|<input type="password" /><p>包里没有凭证|' \
    "${tree}/web/src/views/SettingsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '仍保留口令' <<<"${out}" &&
    ok "口令框回流 ⇒ 红并点名" ||
    fail "口令框回流没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-backup-export-panel.test: all checks passed"
