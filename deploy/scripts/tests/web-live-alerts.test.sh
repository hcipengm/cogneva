#!/usr/bin/env bash
# lane: web
# deps: node,tsc
# red-case: 缺实测值的帧也折 / 重放把数值倒回 / 画面没标来路 / 裁剪留最旧的 / hook 折错东西 → 门必须红
# `check-web-live-alerts.sh` 的夹具：一个纯越界折叠模块 + 分派点 + 画面接线，按五种坏法
# 各剪一处。告警面的失败是「屏幕比真相旧」而不报错，所以折叠语义必须真跑。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-live-alerts.sh"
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
    cp "${gate}" "${dir}/deploy/scripts/check-web-live-alerts.sh"
    ln -s "${node_modules}" "${dir}/web/node_modules"
    cat >"${dir}/web/src/store/liveAlerts.ts" <<'TS'
type Frame = {
  key: string;
  threshold: number;
  current: number;
  crewId: string | null;
  at: string;
};
type Row = Frame & { firstAt: string; lastAt: string; frames: number };

export function alertFrame(event: any): Frame | null {
  if (!event || event.type !== 'resource_alert') return null;
  const p = event.payload ?? {};
  if (!p.agent_id || !p.metric) return null;
  if (typeof p.threshold !== 'number' || typeof p.current !== 'number') return null;
  return {
    key: `${p.agent_id}::${p.metric}`,
    threshold: p.threshold,
    current: p.current,
    crewId: p.crew_id ?? null,
    at: event.timestamp,
  };
}

export function foldAlertFrame(prev: Row | undefined, frame: Frame | null): Row | null {
  if (frame === null) return prev ?? null;
  if (!prev) {
    return { ...frame, firstAt: frame.at, lastAt: frame.at, frames: 1 };
  }
  const later = frame.at > prev.lastAt;
  return {
    ...prev,
    crewId: frame.crewId ?? prev.crewId,
    current: later ? frame.current : prev.current,
    lastAt: later ? frame.at : prev.lastAt,
    frames: later ? prev.frames + 1 : prev.frames,
  };
}

export function pruneAlerts(rows: Record<string, Row>, limit: number): Record<string, Row> {
  const kept = Object.entries(rows).sort((a, b) => (a[1].lastAt < b[1].lastAt ? 1 : -1));
  return Object.fromEntries(kept.slice(0, limit));
}

export function breachesSinceSnapshot(snapshotAt: string | null, rows: Record<string, Row>): Row[] {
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
import { alertFrame, foldAlertFrame } from '@/store/liveAlerts';

export function useEventStream(event: unknown, noteAlertFrame: (f: unknown) => void) {
  const liveAlert = alertFrame(event);
  if (liveAlert) noteAlertFrame(liveAlert);
  return liveAlert;
}
TS
    cat >"${dir}/web/src/views/AlertsView.tsx" <<'TSX'
export function AlertsView({ reader }: { reader: { at: string } }) {
  const rows = useLiveAlertStore((state) => state.rows);
  const fresh = breachesSinceSnapshot(reader.at, rows);
  return (
    <div>
      <p>这几次比这张表更晚，表里还读不到</p>
      <FreshBreaches rows={fresh} />
    </div>
  );
}
TSX
}

run_gate() { # <dir>
    bash "${1}/deploy/scripts/check-web-live-alerts.sh" "$1" 2>&1
}

# 1) 整条链接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整条链接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) 缺实测值的帧也折 ⇒ 红。
tree="${work}/no-current"
mk_tree "${tree}"
sed -i 's/  if (typeof p.threshold !== .number. || typeof p.current !== .number.) return null;/  if (typeof p.threshold !== "number") return null;\n  p.current = p.current ?? 0;/' \
    "${tree}/web/src/store/liveAlerts.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有实测值的帧不该折' <<<"${out}" &&
    ok "缺实测值也折 ⇒ 红并点名" ||
    fail "缺实测值没有判红或没点名（rc=${rc}）：${out}"

# 3) 重放把数值倒回 ⇒ 红。
tree="${work}/replay"
mk_tree "${tree}"
sed -i 's/current: later ? frame.current : prev.current,/current: frame.current,/' \
    "${tree}/web/src/store/liveAlerts.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '倒回' <<<"${out}" &&
    ok "重放倒回 ⇒ 红并点名" ||
    fail "重放倒回没有判红或没点名（rc=${rc}）：${out}"

# 4) 画面没标来路 ⇒ 红。
tree="${work}/provenance"
mk_tree "${tree}"
sed -i 's/<p>这几次比这张表更晚，表里还读不到<\/p>//' "${tree}/web/src/views/AlertsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有标来路' <<<"${out}" &&
    ok "没标来路 ⇒ 红并点名" ||
    fail "没标来路没有判红或没点名（rc=${rc}）：${out}"

# 5) 裁剪留最旧的 ⇒ 红。
tree="${work}/prune"
mk_tree "${tree}"
sed -i 's/return Object.fromEntries(kept.slice(0, limit));/return Object.fromEntries(kept.slice(-limit));/' \
    "${tree}/web/src/store/liveAlerts.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '裁掉的不是最旧' <<<"${out}" &&
    ok "裁剪留旧 ⇒ 红并点名" ||
    fail "裁剪留旧没有判红或没点名（rc=${rc}）：${out}"

# 6) hook 折错东西 ⇒ 红。
tree="${work}/hook"
mk_tree "${tree}"
sed -i 's/const liveAlert = alertFrame(event);/const liveAlert = foldAlertFrame(undefined, alertFrame(event));/' \
    "${tree}/web/src/hooks/useEventStream.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '折的是别的什么东西' <<<"${out}" &&
    ok "hook 折错 ⇒ 红并点名" ||
    fail "hook 折错没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-live-alerts.test: all checks passed"
