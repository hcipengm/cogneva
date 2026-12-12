#!/usr/bin/env bash
# lane: web
# deps: node,tsc
# red-case: hook_event 被折成状态变化 / 重放把状态倒回 / 归属不看 project / 一览不折叠 / 选中行被折掉 / 画面没标来路 → 门必须红
# `check-web-live-projects.sh` 的夹具：任务状态折叠模块 + 一览折叠模块 + 分派点 + 画面接线，
# 按六种坏法各剪一处。项目面的失败是「屏幕比真相旧 / 四张屏被几千行推走」，所以两块纯函数都要真跑。
set -uo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
gate="${here}/../check-web-live-projects.sh"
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
    cp "${gate}" "${dir}/deploy/scripts/check-web-live-projects.sh"
    ln -s "${node_modules}" "${dir}/web/node_modules"
    cat >"${dir}/web/src/store/liveProjects.ts" <<'TS'
type Frame = { taskId: string; status: string; at: string };
type Row = { taskId: string; status: string; firstAt: string; lastAt: string; frames: number };

export function taskStatusFrame(event: any): Frame | null {
  if (!event || event.type !== 'task_status_change') return null;
  const p = event.payload ?? {};
  if (!p.task_id || !p.status || p.status === 'hook_event') return null;
  return { taskId: p.task_id, status: p.status, at: event.timestamp };
}

export function foldTaskFrame(prev: Row | undefined, frame: Frame | null): Row | null {
  if (frame === null) return prev ?? null;
  if (!prev) {
    return { taskId: frame.taskId, status: frame.status, firstAt: frame.at, lastAt: frame.at, frames: 1 };
  }
  if (frame.at <= prev.lastAt) return prev;
  return { ...prev, status: frame.status, lastAt: frame.at, frames: prev.frames + 1 };
}

export function pruneTasks(rows: Record<string, Row>, limit: number): Record<string, Row> {
  const kept = Object.entries(rows).sort((a, b) => (a[1].lastAt < b[1].lastAt ? 1 : -1));
  return Object.fromEntries(kept.slice(0, limit));
}

export function rowsForProject(project: string, owned: Record<string, string>, rows: Record<string, Row>): Row[] {
  return Object.values(rows).filter((row) => owned[row.taskId] === project);
}

export function projectRevision(project: string, owned: Record<string, string>, rows: Record<string, Row>): number {
  const mine = rowsForProject(project, owned, rows);
  return mine.reduce((max, row) => Math.max(max, Date.parse(row.lastAt)), 0);
}

export function changedSinceSnapshot(snapshotAt: string | null, rows: Row[]): Row[] {
  const all = [...rows].sort((a, b) => (a.lastAt < b.lastAt ? 1 : -1));
  if (snapshotAt === null) return all;
  const parsed = Date.parse(snapshotAt);
  if (Number.isNaN(parsed)) return all;
  return all.filter((row) => Date.parse(row.lastAt) > parsed);
}
TS
    cat >"${dir}/web/src/views/projectStrip.ts" <<'TS'
export const STRIP_CAP = 8;

export function visibleProjects(
  rows: Array<{ id: string }>,
  options: { selected?: string | null; query?: string; expanded?: boolean },
) {
  if (options.query !== undefined) {
    const needle = options.query.trim().toLowerCase();
    const matched = rows.filter((row) => row.id.toLowerCase().includes(needle));
    return { shown: matched, hidden: 0, filteredOut: rows.length - matched.length };
  }
  if (options.expanded) return { shown: rows, hidden: 0, filteredOut: 0 };
  const shown = rows.slice(0, STRIP_CAP);
  const selected = options.selected ?? null;
  if (selected !== null && rows.some((row) => row.id === selected) && !shown.some((row) => row.id === selected)) {
    shown.push(rows.find((row) => row.id === selected)!);
  }
  return { shown, hidden: rows.length - shown.length, filteredOut: 0 };
}
TS
    cat >"${dir}/web/src/hooks/useEventStream.ts" <<'TS'
import { taskStatusFrame } from '@/store/liveProjects';

export function useEventStream(event: unknown, noteProjectTaskFrame: (f: unknown) => void) {
  const liveProjectTask = taskStatusFrame(event);
  if (liveProjectTask) noteProjectTaskFrame(liveProjectTask);
  return liveProjectTask;
}
TS
    cat >"${dir}/web/src/views/ProjectsView.tsx" <<'TSX'
export function ProjectsView({ project, owned }: Props) {
  const rowMap = useLiveProjectStore((s) => s.rows);
  const rows = Object.values(rowMap);
  const frameFed = useFrameFedFace(project, projectRevision(project.id, owned, rowMap));
  const fresh = changedSinceSnapshot(project.at, rowsForProject(project.id, owned, rowMap));
  const view = visibleProjects(rows, { selected: project.selected });
  const ownIds = own(project.id, owned);
  return (
    <section>
      <p>总线上比这张快照更晚的几条</p>
      <ProjectStrip rows={rows} />
      <FreshNodeChanges rows={fresh} />
      <ul>{view.shown.map((row) => <li key={row.id}>{row.id}</li>)}</ul>
      <span>{frameFed + ownIds.length}</span>
    </section>
  );
}
TSX
}

run_gate() { # <dir>
    bash "${1}/deploy/scripts/check-web-live-projects.sh" "$1" 2>&1
}

# 1) 整条链接好 ⇒ 绿。
tree="${work}/green"
mk_tree "${tree}"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 0 ] && ok "整条链接好 ⇒ 绿" || fail "该绿的跑红了（rc=${rc}）：${out}"

# 2) hook_event 被折成状态变化 ⇒ 红。
tree="${work}/hook-event"
mk_tree "${tree}"
sed -i "s/  if (!p.task_id || !p.status || p.status === 'hook_event') return null;/  if (!p.task_id || !p.status) return null;/" \
    "${tree}/web/src/store/liveProjects.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q 'hook_event 被折成' <<<"${out}" &&
    ok "hook_event 被折 ⇒ 红并点名" ||
    fail "hook_event 被折没有判红或没点名（rc=${rc}）：${out}"

# 3) 重放把状态倒回 ⇒ 红。
tree="${work}/replay"
mk_tree "${tree}"
sed -i 's/  if (frame.at <= prev.lastAt) return prev;/  if (false) return prev;/' \
    "${tree}/web/src/store/liveProjects.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '旧帧把状态倒回了' <<<"${out}" &&
    ok "重放倒回 ⇒ 红并点名" ||
    fail "重放倒回没有判红或没点名（rc=${rc}）：${out}"

# 4) 归属不看 project ⇒ 红。
tree="${work}/ownership"
mk_tree "${tree}"
sed -i 's/  return Object.values(rows).filter((row) => owned\[row.taskId\] === project);/  return Object.values(rows);/' \
    "${tree}/web/src/store/liveProjects.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '不属于本项目的帧' <<<"${out}" &&
    ok "归属不判 ⇒ 红并点名" ||
    fail "归属不判没有判红或没点名（rc=${rc}）：${out}"

# 5) 一览不折叠 ⇒ 红。
tree="${work}/no-cap"
mk_tree "${tree}"
sed -i 's/  const shown = rows.slice(0, STRIP_CAP);/  const shown = [...rows];/' \
    "${tree}/web/src/views/projectStrip.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '应只有' <<<"${out}" &&
    ok "不折叠 ⇒ 红并点名" ||
    fail "不折叠没有判红或没点名（rc=${rc}）：${out}"

# 6) 选中行被折掉 ⇒ 红。
tree="${work}/selected"
mk_tree "${tree}"
sed -i 's/  if (selected !== null && rows.some((row) => row.id === selected) && !shown.some((row) => row.id === selected)) {/  if (false) {/' \
    "${tree}/web/src/views/projectStrip.ts"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '选中的项目被折叠掉了' <<<"${out}" &&
    ok "选中被折 ⇒ 红并点名" ||
    fail "选中被折没有判红或没点名（rc=${rc}）：${out}"

# 7) 画面没标来路 ⇒ 红。
tree="${work}/provenance"
mk_tree "${tree}"
sed -i 's/<p>总线上比这张快照更晚的几条<\/p>//' "${tree}/web/src/views/ProjectsView.tsx"
out="$(run_gate "${tree}")" && rc=0 || rc=$?
[ "${rc}" = 1 ] && grep -q '没有标来路' <<<"${out}" &&
    ok "没标来路 ⇒ 红并点名" ||
    fail "没标来路没有判红或没点名（rc=${rc}）：${out}"

if [ "${failures}" -gt 0 ]; then
    printf '%d 条不满足\n' "${failures}" >&2
    exit 1
fi
echo "web-live-projects.test: all checks passed"
