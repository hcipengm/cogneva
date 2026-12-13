#!/usr/bin/env bash
# lane: static
# red-case: 调用点没传齐筛选参数 / ActivityId 与 VIEW_TITLES 少 audit / 活动栏没有那一格 / registry 没有 case / 服务端丢一个筛选参数 / 页面出现写调用 → 门必须红
# `check-web-audit-panel.sh` 的离线夹具：一棵从入口可达的最小前端树 + 网关的两份文件，
# 整条链接好是绿的，按六种坏法各剪一处。审计面的坏法全是「文件在、界面打不开/请求永远
# 全量/页面能写」，所以门的「看得见」必须被证明。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-audit-panel.sh"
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
    mkdir -p "${dir}/web/src/views" "${dir}/web/src/api" "${dir}/web/src/shell" \
        "${dir}/crates/cog-gateway/src"
    cat >"${dir}/web/src/api/client.ts" <<'TS'
const ROUTE = "/api/v1/audit/events";

export async function listAuditEvents(query: AuditQuery) {
  return api.get(ROUTE, query);
}
TS
    cat >"${dir}/web/src/main.tsx" <<'TSX'
import { App } from './App';

export function bootstrap() {
  return <App />;
}
TSX
    cat >"${dir}/web/src/App.tsx" <<'TSX'
import { ViewFor } from './views/registry';

export function App() {
  return <ViewFor id="audit" />;
}
TSX
    cat >"${dir}/web/src/views/AuditView.tsx" <<'TSX'
import { listAuditEvents } from '@/api/client';

export function AuditView() {
  const [trigger, setTrigger] = useState('');
  const rows = listAuditEvents({ trigger_type: trigger, agent_id: '', since: '' });
  return <ul>{rows.length}</ul>;
}
TSX
    cat >"${dir}/web/src/views/registry.tsx" <<'TSX'
import { AuditView } from './AuditView';

export function ViewFor({ id }: { id: string }) {
  switch (id) {
    case 'audit':
      return <AuditView />;
    default:
      return null;
  }
}
TSX
    cat >"${dir}/web/src/shell/store.ts" <<'TS'
export type ActivityId = 'chat' | 'audit';
export const VIEW_TITLES = {
  chat: 'Chat',
  audit: 'Audit',
};
TS
    cat >"${dir}/web/src/shell/ActivityBar.tsx" <<'TSX'
const ITEMS = [{ id: 'chat' }, { id: 'audit' }];

export function ActivityBar() {
  return <nav>{ITEMS.map((item) => <button key={item.id}>{item.id}</button>)}</nav>;
}
TSX
    cat >"${dir}/crates/cog-gateway/src/lib.rs" <<'RS'
const AUDIT_ROUTE: &str = "/api/v1/audit/events";
RS
    cat >"${dir}/crates/cog-gateway/src/audit.rs" <<'RS'
pub async fn list_audit_events_handler(State(s): State<App>, Query(query): Query<AuditQuery>) -> Json<Rows> {
    let rows = s.archive
        .list(query.trigger_type, query.agent_id, query.since)
        .await;
    Json(rows)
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

# 2) 调用点没传齐筛选参数 ⇒ 红（筛选框在、请求永远全量）。
tree="${work}/filters"
mk_tree "${tree}"
sed -i "s/{ trigger_type: trigger, agent_id: '', since: '' }/{ trigger_type: trigger }/" \
    "${tree}/web/src/views/AuditView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '却没收齐' <<<"${out}" &&
    ok "筛选不全 ⇒ 红并点名" ||
    fail "筛选不全没有判红或没点名（rc=${rc}）：${out}"

# 3) ActivityId 少 'audit' ⇒ 红。
tree="${work}/no-activity"
mk_tree "${tree}"
sed -i "s/export type ActivityId = 'chat' | 'audit';/export type ActivityId = 'chat';/" \
    "${tree}/web/src/shell/store.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'ActivityId 里没有' <<<"${out}" &&
    ok "少身份 ⇒ 红并点名" ||
    fail "少身份没有判红或没点名（rc=${rc}）：${out}"

# 4) 活动栏没有那一格 ⇒ 红。
tree="${work}/no-bar"
mk_tree "${tree}"
sed -i "s/, { id: 'audit' }//" "${tree}/web/src/shell/ActivityBar.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '活动栏里没有 audit' <<<"${out}" &&
    ok "活动栏缺格 ⇒ 红并点名" ||
    fail "活动栏缺格没有判红或没点名（rc=${rc}）：${out}"

# 5) registry 没有 case ⇒ 红。
tree="${work}/no-case"
mk_tree "${tree}"
sed -i "s/    case 'audit':/    case 'other':/" "${tree}/web/src/views/registry.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q "case 'audit'" <<<"${out}" &&
    ok "registry 缺 case ⇒ 红并点名" ||
    fail "registry 缺 case 没有判红或没点名（rc=${rc}）：${out}"

# 6) 服务端丢一个筛选参数 ⇒ 红。
tree="${work}/handler"
mk_tree "${tree}"
sed -i 's/query.trigger_type, query.agent_id, query.since/query.trigger_type, query.agent_id/' \
    "${tree}/crates/cog-gateway/src/audit.rs"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'query.since' <<<"${out}" &&
    ok "服务端丢参数 ⇒ 红并点名" ||
    fail "服务端丢参数没有判红或没点名（rc=${rc}）：${out}"

# 7) 审计页出现写调用 ⇒ 红。
tree="${work}/writes"
mk_tree "${tree}"
sed -i 's|  return <ul>{rows.length}</ul>;|  api.post("/api/v1/audit/events", {});\n  return <ul>{rows.length}</ul>;|' \
    "${tree}/web/src/views/AuditView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '写调用' <<<"${out}" &&
    ok "页面可写 ⇒ 红并点名" ||
    fail "页面可写没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-audit-panel.test: all checks passed"
