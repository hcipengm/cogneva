#!/usr/bin/env bash
# lane: static
# red-case: 传输层把 notification 走 onEvent / 没有那一支 / 没有一格渲染的组件接 items 与 unreadCount / 取数函数没调用 / 推送没接消费者 → 门必须红
# `check-web-notification-panel.sh` 的离线夹具：一棵从入口可达的最小前端树，整条链接好是
# 绿的，按五种坏法各剪一处（剪在可达图里、不剪死文件）。这一屏的失败是「推送被静默丢掉、
# 面板整块消失」，所以门必须被证明看得见。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-notification-panel.sh"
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
    mkdir -p "${dir}/web/src/views" "${dir}/web/src/api" "${dir}/web/src/transport" "${dir}/web/src/hooks"
    cat >"${dir}/web/src/api/client.ts" <<'TS'
const ROUTE = "/api/v1/notifications";

export async function markNotificationRead(id: string) {
  return id;
}
export async function markAllNotificationsRead() {
  return true;
}
TS
    cat >"${dir}/web/src/hooks/useNotifications.ts" <<'TS'
export function useNotifications(client: { requestProjection: (p: string) => void }) {
  client.requestProjection('notifications');
  return { items: [] as unknown[], unreadCount: 0 };
}
TS
    cat >"${dir}/web/src/main.tsx" <<'TSX'
import { App } from './App';

export function bootstrap() {
  return <App />;
}
TSX
    cat >"${dir}/web/src/App.tsx" <<'TSX'
import { NotificationsView } from './views/NotificationsView';
import { useEventStream } from './hooks/useEventStream';
import { handleMessage } from './transport/websocket';

export function App() {
  const handleNotification = (n: unknown) => n;
  const onWire = handleMessage;
  useEventStream({ onNotification: handleNotification, onWire });
  return <NotificationsView />;
}
TSX
    cat >"${dir}/web/src/views/NotificationsView.tsx" <<'TSX'
import { markAllNotificationsRead, markNotificationRead } from '@/api/client';
import { useNotifications } from '../hooks/useNotifications';
import { NotificationsPanel } from './NotificationsPanel';

export function NotificationsView() {
  const { items, unreadCount } = useNotifications({ requestProjection: () => {} });
  return (
    <NotificationsPanel
      items={items}
      unreadCount={unreadCount}
      onRead={(id: string) => markNotificationRead(id)}
      onReadAll={() => markAllNotificationsRead()}
    />
  );
}
TSX
    cat >"${dir}/web/src/views/NotificationsPanel.tsx" <<'TSX'
export function NotificationsPanel({ items, unreadCount }: Props) {
  return <ul data-unread={unreadCount}>{items.length}</ul>;
}
TSX
    cat >"${dir}/web/src/transport/websocket.ts" <<'TS'
export function handleMessage(message: unknown, onEvent: Fn, onNotification: Fn) {
  if (message.type === 'notification') {
    onNotification(message);
    return;
  }
  onEvent(message);
}
TS
    cat >"${dir}/web/src/hooks/useEventStream.ts" <<'TS'
export function useEventStream(options: { onNotification?: Fn }) {
  return options.onNotification;
}
TS
}

run_gate() { # <dir>
    bash "${gate}" "$1" 2>&1
}

# 1) 整条链接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整条链接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 传输层把 notification 也走 onEvent ⇒ 红（静默丢掉的那种形状）。
tree="${work}/on-event"
mk_tree "${tree}"
python3 - "${tree}/web/src/transport/websocket.ts" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("    onNotification(message);", "    onNotification(message);\n    onEvent(message);")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '还在走 onEvent' <<<"${out}" &&
    ok "通知走 onEvent ⇒ 红并点名" ||
    fail "走 onEvent 没有判红或没点名（rc=${rc}）：${out}"

# 3) 传输层没有那一支 ⇒ 红。
tree="${work}/no-branch"
mk_tree "${tree}"
python3 - "${tree}/web/src/transport/websocket.ts" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
start = s.index("  if (message.type")
end = s.index("  }\n", start) + 4
s = s[:start] + s[end:]
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q "没有 \`message.type === 'notification'\`" <<<"${out}" &&
    ok "缺分支 ⇒ 红并点名" ||
    fail "缺分支没有判红或没点名（rc=${rc}）：${out}"

# 4) 没有一格渲染的组件同时接 items 与 unreadCount ⇒ 红。
tree="${work}/not-handed"
mk_tree "${tree}"
sed -i '/items={items}/d; /unreadCount={unreadCount}/d' "${tree}/web/src/views/NotificationsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'items 与 unreadCount' <<<"${out}" &&
    ok "不交列表 ⇒ 红并点名" ||
    fail "不交列表没有判红或没点名（rc=${rc}）：${out}"

# 5) 有个取数函数没有可达调用点 ⇒ 红。
tree="${work}/no-caller"
mk_tree "${tree}"
python3 - "${tree}/web/src/views/NotificationsView.tsx" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("      onReadAll={() => markAllNotificationsRead()}\n", "")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有任何一处调用 markAllNotificationsRead' <<<"${out}" &&
    ok "少调用点 ⇒ 红并点名" ||
    fail "少调用点没有判红或没点名（rc=${rc}）：${out}"

# 6) 推送没接消费者（除传输层与 hook 外没人提 onNotification）⇒ 红。
tree="${work}/not-wired"
mk_tree "${tree}"
python3 - "${tree}/web/src/App.tsx" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("  useEventStream({ onNotification: handleNotification, onWire });", "  useEventStream({});")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有任何一处引用 onNotification' <<<"${out}" &&
    ok "推送没接 ⇒ 红并点名" ||
    fail "推送没接没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-notification-panel.test: all checks passed"
