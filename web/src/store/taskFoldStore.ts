import { create } from 'zustand';

/** 本地派生缓存（可丢弃、可从事件流重建）：只存折叠态的起点和游标，不是事实源。 */
const CACHE_KEY = 'cogneva.taskFold.v1';
import type { TaskGraph, TaskRow, VenueReading, VenueVerdict, VenuesReading } from '@/api/client';
import {
  EMPTY_TASK_FOLD,
  countsOf,
  foldFact,
  stateFromRows,
  type FactEnvelope,
  type TaskFoldCounts,
  type TaskFoldState,
} from '@/store/eventFold';

/**
 * 任务面这一次会话的折叠态：从游标起分页重放 task 族事实直到追平，之后实时事实逐条
 * 折进来。面里的每个读数都从这里现算，不再定时重读 REST，也没有第二份快照形状。
 */
export interface TaskFoldStore extends TaskFoldState {
  /** 重放页已经追平流头顶（`more=false`）——空流也算追平。 */
  streamReady: boolean;
  /** 最近一次边界拒绝/读失败的文字；读到了东西就清掉。 */
  error: string | null;
  applyFact: (fact: FactEnvelope) => void;
  applyState: (rows: unknown[], cursor: string | null, at: string | null) => void;
  markStreamReady: () => void;
  setError: (message: string | null) => void;
}

function loadCachedFold(): Partial<TaskFoldState> {
  try {
    const raw = window.localStorage.getItem(CACHE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as Partial<TaskFoldState>;
    if (!parsed || typeof parsed !== 'object') return {};
    if (!parsed.rows || typeof parsed.rows !== 'object') return {};
    if (!parsed.revs || typeof parsed.revs !== 'object') return {};
    return {
      rows: parsed.rows,
      revs: parsed.revs,
      cursor: typeof parsed.cursor === 'string' ? parsed.cursor : null,
      at: typeof parsed.at === 'string' ? parsed.at : null,
      factsFolded: typeof parsed.factsFolded === 'number' ? parsed.factsFolded : 0,
    };
  } catch {
    return {};
  }
}

function saveCachedFold(state: TaskFoldState): void {
  try {
    window.localStorage.setItem(
      CACHE_KEY,
      JSON.stringify({
        rows: state.rows,
        revs: state.revs,
        cursor: state.cursor,
        at: state.at,
        factsFolded: state.factsFolded,
      })
    );
  } catch {
    // 写不进本地缓存只影响下次首屏快慢，不影响当前读数。
  }
}

/** 上次落下的游标：连上后从它续读；缓存坏了就从开头重放。 */
export function persistedTaskCursor(): string | null {
  return loadCachedFold().cursor ?? null;
}

export const useTaskFoldStore = create<TaskFoldStore>((set) => ({
  ...EMPTY_TASK_FOLD,
  ...loadCachedFold(),
  streamReady: false,
  error: null,
  applyFact: (fact) =>
    set((state) => {
      const next = { ...foldFact(state, fact), error: null };
      saveCachedFold(next);
      return next;
    }),
  applyState: (rows, cursor, at) =>
    set(() => {
      const next = { ...stateFromRows(rows, cursor, at), error: null };
      saveCachedFold(next);
      return next;
    }),
  markStreamReady: () => set({ streamReady: true }),
  setError: (message) => set({ error: message }),
}));

/** 任务面订阅的 kind 闭集：都是当前 KINDS 里的词（旧词只作为历史行的读侧别名在折叠里认）。 */
export const TASK_FACT_KINDS = [
  'task.defined',
  'task.transitioned',
  'task.leased',
  'task.attempted',
  'task.terminal_revised',
];

export function taskRowsOf(state: TaskFoldState): TaskRow[] {
  return Object.values(state.rows).sort((a, b) =>
    (b.updated_at ?? '').localeCompare(a.updated_at ?? '')
  );
}

/** 按列表上的过滤词筛行：过滤词与服务端 `TaskFilter` 用同一套词。 */
export function filteredTasks(rows: TaskRow[], filter: string): TaskRow[] {
  if (filter === '全部') return rows;
  if (filter === 'ready') {
    const byId = new Map(rows.map((row) => [row.id, row]));
    const done = (id: string) => byId.get(id)?.status === 'completed';
    return rows.filter(
      (row) =>
        (row.status === 'pending' || row.status === 'scheduled') &&
        (row.blocked_by ?? []).every(done)
    );
  }
  return rows.filter((row) => row.status === filter);
}

/** 图投影：节点就是这些行，边是 blocked_by 的反向边（依赖 → 被依赖）。 */
export function taskGraphOf(rows: TaskRow[]): TaskGraph {
  const ids = new Set(rows.map((row) => row.id));
  const edges: [string, string][] = [];
  for (const row of rows) {
    for (const dep of row.blocked_by ?? []) {
      if (ids.has(dep)) edges.push([dep, row.id]);
    }
  }
  return { nodes: rows, edges };
}

export type { TaskFoldCounts };
export { countsOf };


/** 写回量的窗口：与服务端 `WRITE_BACK_WINDOW` 同一条固定约定（场地按天在动）。 */
export const VENUE_WRITE_BACK_WINDOW_SECS = 24 * 3600;

/** 场地读数：同一条任务折叠态按 `venue` 标签分组现算，不再轮询场地 REST。 */
export function venuesOf(rows: TaskRow[], now: number): VenuesReading {
  const since = now - VENUE_WRITE_BACK_WINDOW_SECS * 1000;
  const byVenue = new Map<string, VenueReading>();
  const encoder = new TextEncoder();
  for (const row of rows) {
    const venue = row.venue;
    if (!venue) continue;
    let entry = byVenue.get(venue);
    if (!entry) {
      entry = { venue, open: 0, tasks: 0, written_back_bytes: 0 };
      byVenue.set(venue, entry);
    }
    entry.tasks += 1;
    if (row.status === 'completed' || row.status === 'failed' || row.status === 'cancelled') {
      const at = row.updated_at;
      if (!entry.latest || at > entry.latest.at) {
        entry.latest = { task_id: row.id, outcome: row.status, at } as VenueVerdict;
      }
      if (row.status === 'completed' && Date.parse(at) >= since && row.result != null) {
        try {
          entry.written_back_bytes += encoder.encode(JSON.stringify(row.result)).length;
        } catch {
          // 结果不可序列化时不计字节，不编一个数。
        }
      }
    } else {
      entry.open += 1;
    }
  }
  return {
    generated_at: new Date(now).toISOString(),
    write_back_window_secs: VENUE_WRITE_BACK_WINDOW_SECS,
    venues: [...byVenue.values()].sort((a, b) => a.venue.localeCompare(b.venue)),
  };
}
