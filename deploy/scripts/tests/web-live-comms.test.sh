#!/usr/bin/env bash
# lane: web
# deps: node,tsc
# red-case: 失败帧折成交接边 / hook 没用 commsFrame(event) / 画面没标来路 / 重放把最近时刻拉回去 / 裁剪留最旧的 → 门必须红
# `check-web-live-comms.sh` 的夹具：一个纯折叠模块 + 分派点 + 画面接线，按五种坏法各剪
# 一处。这一面的失败是「图比真相旧」而不报错，所以折叠语义必须编译出来真跑。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-live-comms.sh"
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
    mkdir -p "${dir}/deploy/scripts" "${dir}/web/src/store" "${dir}/web/src/hooks" "${dir}/web/src/views"
    cp "${gate}" "${dir}/deploy/scripts/check-web-live-comms.sh"
    ln -s "${node_modules}" "${dir}/web/node_modules"
    cat >"${dir}/web/src/store/liveComms.ts" <<'TS'
type Frame = { key: string; edge: string; agentId: string | null; at: string };
type Row = Frame & { firstAt: string; lastAt: string; frames: number };

export function commsFrame(event: any): Frame | null {
  if (!event || event.type !== 'task_status_change') return null;
  const p = event.payload ?? {};
  if (!p.task_id || p.status === 'hook_event') return null;
  if (p.status !== 'completed' && p.status !== 'failed') return null;
  return {
    key: `${p.task_id}::${p.status}`,
    edge: p.status === 'completed' ? 'handoff' : 'retry_or_dead_letter',
    agentId: p.agent_id ?? null,
    at: event.timestamp,
  };
}

export function foldCommsFrame(prev: Row | undefined, frame: Frame | null): Row | null {
  if (frame === null) return prev ?? null;
  if (!prev) {
    return { ...frame, firstAt: frame.at, lastAt: frame.at, frames: 1 };
  }
  const later = frame.at > prev.lastAt;
  return {
    ...prev,
    agentId: frame.agentId ?? prev.agentId,
    lastAt: later ? frame.at : prev.lastAt,
    frames: later ? prev.frames + 1 : prev.frames,
  };
}

export function pruneComms(rows: Record<string, Row>, limit: number): Record<string, Row> {
  const kept = Object.entries(rows).sort((a, b) => (a[1].lastAt < b[1].lastAt ? 1 : -1));
  return Object.fromEntries(kept.slice(0, limit));
}

export function outcomesSinceSnapshot(snapshotAt: string | null, rows: Record<string, Row>): Row[] {
  const all = Object.entries(rows)
    .sort((a, b) => (a[1].lastAt < b[1].lastAt ? 1 : -1))
    .map(([, row]) => row);
  if (snapshotAt === null) return all;
  const parsed = Date.parse(snapshotAt);
  if (Number.isNaN(parsed)) return all;
  return all.filter((row) => Date.parse(row.lastAt) > parsed);
}
TS
    cat >"${dir}/web/src/hooks/useEventStream.ts" <<'TS'
import { commsFrame, foldCommsFrame } from '@/store/liveComms';

export function useEventStream(event: unknown, noteCommsFrame: (f: unknown) => void) {
  const liveComms = commsFrame(event);
  if (liveComms) noteCommsFrame(liveComms);
  return liveComms;
}
TS
    cat >"${dir}/web/src/views/CommsView.tsx" <<'TSX'
export function CommsView({ graph }: { graph: { at: string } }) {
  const rows = useLiveCommsStore((state) => state.rows);
  const fresh = outcomesSinceSnapshot(graph.at, rows);
  return (
    <div>
      <p>下面这几个结局比这张图更晚，图还没画</p>
      <FreshOutcomes rows={fresh} />
    </div>
  );
}
TSX
}

run_gate() { # <dir>
    bash "${1}/deploy/scripts/check-web-live-comms.sh" "$1" 2>&1
}

# 1) 整条链接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整条链接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 失败帧折成交接边 ⇒ 红。
tree="${work}/edge"
mk_tree "${tree}"
sed -i "s/edge: p.status === 'completed' ? 'handoff' : 'retry_or_dead_letter',/edge: 'handoff',/" \
    "${tree}/web/src/store/liveComms.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '失败该带出重试/死信边' <<<"${out}" &&
    ok "失败折错边 ⇒ 红并点名" ||
    fail "失败折错边没有判红或没点名（rc=${rc}）：${out}"

# 3) hook 没用 commsFrame(event) ⇒ 红。
tree="${work}/hook"
mk_tree "${tree}"
sed -i 's/const liveComms = commsFrame(event);/const liveComms = foldCommsFrame(undefined, commsFrame(event));/' \
    "${tree}/web/src/hooks/useEventStream.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '折的是别的什么东西' <<<"${out}" &&
    ok "hook 折错 ⇒ 红并点名" ||
    fail "hook 折错没有判红或没点名（rc=${rc}）：${out}"

# 4) 画面没标来路 ⇒ 红。
tree="${work}/provenance"
mk_tree "${tree}"
sed -i 's/<p>下面这几个结局比这张图更晚，图还没画<\/p>//' "${tree}/web/src/views/CommsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有标来路' <<<"${out}" &&
    ok "没标来路 ⇒ 红并点名" ||
    fail "没标来路没有判红或没点名（rc=${rc}）：${out}"

# 5) 重放把最近时刻拉回去 ⇒ 红。
tree="${work}/replay"
mk_tree "${tree}"
sed -i 's/lastAt: later ? frame.at : prev.lastAt,/lastAt: frame.at,/' "${tree}/web/src/store/liveComms.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '旧帧把「最近一次」' <<<"${out}" &&
    ok "重放拉回 ⇒ 红并点名" ||
    fail "重放拉回没有判红或没点名（rc=${rc}）：${out}"

# 6) 裁剪留最旧的 ⇒ 红。
tree="${work}/prune"
mk_tree "${tree}"
sed -i 's/return Object.fromEntries(kept.slice(0, limit));/return Object.fromEntries(kept.slice(-limit));/' \
    "${tree}/web/src/store/liveComms.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '裁掉的不是最旧' <<<"${out}" &&
    ok "裁剪留旧 ⇒ 红并点名" ||
    fail "裁剪留旧没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-live-comms.test: all checks passed"
