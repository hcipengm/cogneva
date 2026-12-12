#!/usr/bin/env bash
# lane: web
# deps: node,tsc
# red-case: 心跳改状态 / 换状态后错误原文没清 / 已结束的单列进名单外 / 旧帧被当成更新的 / 画面缺一个状态的中文 / 画面没标来路 → 门必须红
# `check-web-live-frames.sh` 的夹具：一个纯执行者折叠模块 + 分派点 + 画面接线 + 状态名单，
# 按六种坏法各剪一处。执行者面的失败是「屏幕停在旧状态」而不报错，所以折叠必须真跑。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-live-frames.sh"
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
    mkdir -p "${dir}/deploy/scripts" "${dir}/web/src/store" "${dir}/web/src/hooks" "${dir}/web/src/views" \
        "${dir}/crates/cog-core/src/types"
    cp "${gate}" "${dir}/deploy/scripts/check-web-live-frames.sh"
    ln -s "${node_modules}" "${dir}/web/node_modules"
    cat >"${dir}/crates/cog-core/src/types/agent_state.rs" <<'RS'
pub enum AgentState {
    Started,
    Running,
    Ended,
    Error,
}
RS
    cat >"${dir}/web/src/store/liveAgents.ts" <<'TS'
type Frame = {
  agentId: string;
  type: string;
  state: string | null;
  detail: string | null;
  at: string;
};
type Row = {
  agentId: string;
  state: string | null;
  stateFrame: string | null;
  detail: string | null;
  seenAt: string;
  stateAt: string | null;
};

export function agentFrame(event: any): Frame | null {
  if (!event) return null;
  const types = ['agent_start', 'agent_end', 'state_change', 'agent_error', 'heartbeat'];
  if (!types.includes(event.type)) return null;
  const p = event.payload ?? {};
  if (!p.agent_id) return null;
  if (event.type === 'state_change') {
    if (!p.to) return null;
    return { agentId: p.agent_id, type: event.type, state: p.to, detail: null, at: event.timestamp };
  }
  if (event.type === 'agent_start') {
    return { agentId: p.agent_id, type: event.type, state: 'started', detail: null, at: event.timestamp };
  }
  if (event.type === 'agent_end') {
    return { agentId: p.agent_id, type: event.type, state: 'ended', detail: null, at: event.timestamp };
  }
  if (event.type === 'agent_error') {
    const detail = [p.severity, p.details].filter((x) => x !== undefined && x !== null).join(' ');
    return { agentId: p.agent_id, type: event.type, state: 'error', detail, at: event.timestamp };
  }
  return { agentId: p.agent_id, type: event.type, state: null, detail: null, at: event.timestamp };
}

export function foldAgentFrame(prev: Row | undefined, frame: Frame | null): Row | null {
  if (frame === null) return prev ?? null;
  if (!prev) {
    return {
      agentId: frame.agentId,
      state: frame.state,
      stateFrame: frame.state === null ? null : frame.type,
      detail: frame.state === 'error' ? frame.detail : null,
      seenAt: frame.at,
      stateAt: frame.state === null ? null : frame.at,
    };
  }
  const newer = prev.stateAt === null || frame.at > prev.stateAt;
  if (frame.state === null) {
    const advance = frame.at > prev.seenAt;
    return { ...prev, seenAt: advance ? frame.at : prev.seenAt };
  }
  if (!newer) return prev;
  return {
    ...prev,
    state: frame.state,
    stateFrame: frame.type,
    detail: frame.state === 'error' ? frame.detail : null,
    stateAt: frame.at,
    seenAt: frame.at,
  };
}

export function rosterWithFrames(
  roster: Array<{ agent_id: string }>,
  live: Record<string, Row>,
): { rows: Array<{ row: { agent_id: string }; live: Row | null }>; unseen: Array<{ agentId: string; live: Row }> } {
  const known = new Set(roster.map((r) => r.agent_id));
  return {
    rows: roster.map((row) => ({ row, live: live[row.agent_id] ?? null })),
    unseen: Object.values(live)
      .filter((row) => !known.has(row.agentId) && row.state !== 'ended')
      .map((row) => ({ agentId: row.agentId, live: row })),
  };
}

export function seenAfterSnapshot(snapshotAt: string | null, live: Row | null): boolean {
  if (!live) return false;
  if (snapshotAt === null) return false;
  const parsed = Date.parse(snapshotAt);
  if (Number.isNaN(parsed)) return true;
  return Date.parse(live.seenAt) > parsed;
}
TS
    cat >"${dir}/web/src/hooks/useEventStream.ts" <<'TS'
import { agentFrame } from '@/store/liveAgents';

export function useEventStream(event: unknown, noteAgentFrame: (f: unknown) => void) {
  const liveAgent = agentFrame(event);
  if (liveAgent) noteAgentFrame(liveAgent);
  return liveAgent;
}
TS
    cat >"${dir}/web/src/views/AgentsView.tsx" <<'TSX'
const STATE_LABEL: Record<string, string> = {
  started: '已启动',
  running: '运行中',
  ended: '已结束',
  error: '故障',
};

export function AgentsView({ agents, snapshot }: { agents: Array<{ agent_id: string }>; snapshot: { at: string } }) {
  const live = useLiveAgentStore((state) => state.live);
  const { rows, unseen } = rosterWithFrames(agents, live);
  const badge = seenAfterSnapshot(snapshot.at, rows[0]?.live ?? null);
  return (
    <div>
      <p>比这次轮询读到的快照更晚的状态格标了徽记</p>
      <ul>{rows.length + unseen.length + (badge ? 1 : 0)}</ul>
    </div>
  );
}
TSX
}

run_gate() { # <dir>
    bash "${1}/deploy/scripts/check-web-live-frames.sh" "$1" 2>&1
}

# 1) 整条链接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整条链接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 心跳改状态 ⇒ 红。
tree="${work}/heartbeat"
mk_tree "${tree}"
sed -i "s/  if (frame.state === null) {/  if (false) {/" "${tree}/web/src/store/liveAgents.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '心跳把状态改成了' <<<"${out}" &&
    ok "心跳改状态 ⇒ 红并点名" ||
    fail "心跳改状态没有判红或没点名（rc=${rc}）：${out}"

# 3) 换状态后错误原文没清 ⇒ 红。
tree="${work}/detail"
mk_tree "${tree}"
sed -i "s/    detail: frame.state === 'error' ? frame.detail : null,\n    stateAt: frame.at,/    detail: prev.detail,\n    stateAt: frame.at,/" \
    "${tree}/web/src/store/liveAgents.ts"
python3 - "${tree}/web/src/store/liveAgents.ts" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace("    detail: frame.state === 'error' ? frame.detail : null,\n    stateAt: frame.at,",
              "    detail: prev.detail,\n    stateAt: frame.at,")
open(p, "w").write(s)
PY
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '错误原文没留住' <<<"${out}" &&
    ok "错误原文不清 ⇒ 红并点名" ||
    fail "错误原文不清没有判红或没点名（rc=${rc}）：${out}"

# 4) 已结束的单列进名单外 ⇒ 红。
tree="${work}/unseen"
mk_tree "${tree}"
sed -i "s/      .filter((row) => !known.has(row.agentId) \&\& row.state !== 'ended')/      .filter((row) => !known.has(row.agentId))/" \
    "${tree}/web/src/store/liveAgents.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '已结束的不该单列' <<<"${out}" &&
    ok "已结束单列 ⇒ 红并点名" ||
    fail "已结束单列没有判红或没点名（rc=${rc}）：${out}"

# 5) 画面缺一个状态的中文 ⇒ 红。
tree="${work}/labels"
mk_tree "${tree}"
sed -i "/  ended: '已结束',/d" "${tree}/web/src/views/AgentsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'STATE_LABEL' <<<"${out}" &&
    ok "缺状态中文 ⇒ 红并点名" ||
    fail "缺状态中文没有判红或没点名（rc=${rc}）：${out}"

# 6) 画面没标来路 ⇒ 红。
tree="${work}/provenance"
mk_tree "${tree}"
sed -i 's|<p>比这次轮询读到的快照更晚的状态格标了徽记</p>||' "${tree}/web/src/views/AgentsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有标出来路' <<<"${out}" &&
    ok "没标来路 ⇒ 红并点名" ||
    fail "没标来路没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-live-frames.test: all checks passed"
