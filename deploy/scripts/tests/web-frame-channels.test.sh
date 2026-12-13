#!/usr/bin/env bash
# lane: static
# red-case: 折叠模块没登记 / 登记的帧不在模块里 / 网关缺一族 / App 少订一族 / 订阅写法变了 → 门必须红
# `check-web-frame-channels.sh` 的离线夹具：五道面的折叠模块 + 网关 event_channels 的
# match 臂 + App 的订阅列表，按五种坏法各剪一处。少订一族时四条面门禁全绿而屏幕不动，
# 所以门必须被证明看得见。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-frame-channels.sh"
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
    mkdir -p "${dir}/web/src/store" "${dir}/crates/cog-gateway/src"
    : >"${dir}/web/src/main.tsx"
    printf "export const events = ['agent_start', 'agent_end', 'state_change', 'agent_error', 'heartbeat'];\n" \
        >"${dir}/web/src/store/liveAgents.ts"
    printf "export const events = ['resource_alert'];\n" >"${dir}/web/src/store/liveAlerts.ts"
    printf "export const events = ['task_status_change'];\n" >"${dir}/web/src/store/liveComms.ts"
    printf "export const events = ['task_status_change'];\n" >"${dir}/web/src/store/liveProjects.ts"
    printf "export const fold = (frame) => frame.at;\n" >"${dir}/web/src/store/livePulse.ts"
    cat >"${dir}/web/src/App.tsx" <<'TSX'
export function App() {
  return useEventStream({
    channels: ['agent:*', 'alerts:*', 'task:*'],
  });
}
TSX
    cat >"${dir}/crates/cog-gateway/src/websocket_protocol.rs" <<'RS'
pub fn event_channels(event: &AgentEvent) -> Vec<String> {
    match event {
        AgentEvent::AgentStart
        | AgentEvent::AgentEnd
        | AgentEvent::StateChange
        | AgentEvent::AgentError
        | AgentEvent::Heartbeat => vec![format!("agent:{}", id)],
        AgentEvent::ResourceAlert => vec![format!("alerts:{}", id)],
        AgentEvent::TaskStatusChange => vec![format!("task:{}", id)],
        _ => Vec::new(),
    }
}
RS
}

run_gate() { # <dir>
    bash "${gate}" "$1" 2>&1
}

# 1) 整棵接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整棵接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 新增折叠模块没登记 ⇒ 红。
tree="${work}/unregistered"
mk_tree "${tree}"
printf "export const fold = (f) => f.id;\n" >"${tree}/web/src/store/liveExtra.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有登记' <<<"${out}" &&
    ok "未登记模块 ⇒ 红并点名" ||
    fail "未登记模块没有判红或没点名（rc=${rc}）：${out}"

# 3) 登记的帧不在模块里 ⇒ 红。
tree="${work}/stale-table"
mk_tree "${tree}"
printf "export const events = ['resource_alert'];\n" >"${tree}/web/src/store/liveAlerts.ts"
sed -i "s/'resource_alert'/'some_other_event'/" "${tree}/web/src/store/liveAlerts.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '模块里没有这串名字' <<<"${out}" &&
    ok "表过期 ⇒ 红并点名" ||
    fail "表过期没有判红或没点名（rc=${rc}）：${out}"

# 4) 网关缺一族 ⇒ 红（resource_alert 不上总线）。
tree="${work}/no-arm"
mk_tree "${tree}"
sed -i '/AgentEvent::ResourceAlert/d' "${tree}/crates/cog-gateway/src/websocket_protocol.rs"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'event_channels 里没有' <<<"${out}" &&
    ok "网关缺帧 ⇒ 红并点名" ||
    fail "网关缺帧没有判红或没点名（rc=${rc}）：${out}"

# 5) App 少订一族 ⇒ 红。
tree="${work}/not-subscribed"
mk_tree "${tree}"
sed -i "s/, 'task:\*'//" "${tree}/web/src/App.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '订阅覆盖不全' <<<"${out}" &&
    ok "少订一族 ⇒ 红并点名" ||
    fail "少订一族没有判红或没点名（rc=${rc}）：${out}"

# 6) 订阅写法变了（找不到 channels: [...]）⇒ 红。
tree="${work}/shape"
mk_tree "${tree}"
sed -i "s/channels: \['agent:\*', 'alerts:\*', 'task:\*'\],/channels,/;" "${tree}/web/src/App.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '找不到 `channels: \[...\]`' <<<"${out}" &&
    ok "订阅写法变了 ⇒ 红并点名" ||
    fail "订阅写法变了没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-frame-channels.test: all checks passed"
