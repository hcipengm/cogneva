import type { TaskRow } from '@/api/client';

/**
 * 事件流的客户端折叠：界面此刻显示的任务态，是「快照水位＋其后到达的每一帧事实」
 * 这一份流折出来的，不再靠定时重读 REST 快照。
 *
 * 折的是信封里的载荷（`attributes` 是 JSON 文本），与原子的字段一一对应；这里
 * 不做第二套字段解释——载荷字段目录在服务端（`PAYLOAD_CATALOG`），这个文件只读
 * 它已经写出来的那几个键。
 */
export interface FactEnvelope {
  event_id: string;
  at: string;
  kind: string;
  step: string;
  payload_version: number;
  agent_id: string;
  task_id?: string | null;
  causation_id?: string | null;
  idempotency_key: string;
  session?: string | null;
  workspace?: string | null;
  writer: string;
  attributes: string;
}

export interface TaskFoldState {
  /** 任务投影：id → 当前这一行。 */
  rows: Record<string, TaskRow>;
  /** 每条任务已折进去的定义版本；旧版本晚到时不回退。 */
  revs: Record<string, number>;
  /** 流的水位：快照带来的游标，或已折进去的最后一帧的 event_id。 */
  cursor: string | null;
  /** 最后一份读数的时刻（快照到达或最后一帧事实的时刻）。 */
  at: string | null;
  /** 折过的事实帧数，用来区分「还没有事实」与「事实全折进去了」。 */
  factsFolded: number;
}

export const EMPTY_TASK_FOLD: TaskFoldState = {
  rows: {},
  revs: {},
  cursor: null,
  at: null,
  factsFolded: 0,
};

/** 服务端快照里的 Task 行补齐成 TaskRow 的必填格：缺字段补默认值，不拿 undefined 画表。 */
export function normalizeTaskRow(raw: unknown, fallbackId?: string): TaskRow | null {
  if (!raw || typeof raw !== 'object') return null;
  const source = raw as Record<string, unknown>;
  const id = typeof source.id === 'string' ? source.id : fallbackId;
  if (!id) return null;
  return {
    ...(source as unknown as TaskRow),
    id,
    task_type: typeof source.task_type === 'string' ? source.task_type : '',
    status: typeof source.status === 'string' ? source.status : 'pending',
    agent_id: typeof source.agent_id === 'string' ? source.agent_id : null,
    event_id: typeof source.event_id === 'string' ? source.event_id : null,
    error: typeof source.error === 'string' ? source.error : null,
    created_at: typeof source.created_at === 'string' ? source.created_at : '',
    updated_at: typeof source.updated_at === 'string' ? source.updated_at : '',
    input:
      source.input && typeof source.input === 'object'
        ? (source.input as Record<string, unknown>)
        : {},
    blocked_by: Array.isArray(source.blocked_by) ? (source.blocked_by as string[]) : [],
    blocks: Array.isArray(source.blocks) ? (source.blocks as string[]) : [],
  };
}

/** 派生投影帧 `state@cursor`：同一投影结构在游标上的起点，之后事实帧继续折进来。 */
export function stateFromRows(
  rows: unknown[],
  cursor: string | null,
  at: string | null
): TaskFoldState {
  const byId: Record<string, TaskRow> = {};
  for (const raw of rows) {
    const row = normalizeTaskRow(raw);
    if (row) byId[row.id] = row;
  }
  return { rows: byId, revs: {}, cursor, at, factsFolded: 0 };
}

function parseAttributes(raw: string): Record<string, unknown> {
  try {
    const parsed = JSON.parse(raw) as unknown;
    return parsed && typeof parsed === 'object' ? (parsed as Record<string, unknown>) : {};
  } catch {
    return {};
  }
}

function str(value: unknown): string | undefined {
  return typeof value === 'string' && value.length > 0 ? value : undefined;
}

function recordFrom(value: unknown): Record<string, unknown> | null {
  if (value && typeof value === 'object' && !Array.isArray(value)) {
    return value as Record<string, unknown>;
  }
  if (typeof value === 'string') {
    try {
      const parsed = JSON.parse(value) as unknown;
      return parsed && typeof parsed === 'object' && !Array.isArray(parsed)
        ? (parsed as Record<string, unknown>)
        : null;
    } catch {
      return null;
    }
  }
  return null;
}

/**
 * 折进一帧事实。不认识 kind 的帧原样放回：它不属于这份投影，不改行也不改水位。
 */
export function foldFact(state: TaskFoldState, fact: FactEnvelope): TaskFoldState {
  const attrs = parseAttributes(fact.attributes);
  const taskId =
    str(fact.task_id) ??
    str(attrs.task_id) ??
    (attrs.task && typeof attrs.task === 'object'
      ? str((attrs.task as Record<string, unknown>).id)
      : undefined);
  if (!taskId) return state;
  const advance = (patch: Partial<TaskFoldState>): TaskFoldState => ({
    ...state,
    cursor: fact.event_id,
    at: fact.at,
    factsFolded: state.factsFolded + 1,
    ...patch,
  });
  const updateRow = (patch: Partial<TaskRow>): TaskFoldState => {
    const current = state.rows[taskId];
    if (!current) {
      return advance({});
    }
    return advance({
      rows: { ...state.rows, [taskId]: { ...current, ...patch, updated_at: fact.at } },
    });
  };

  switch (fact.kind) {
    case 'task.defined':
    case 'task_defined': {
      const rev = typeof attrs.rev === 'number' ? attrs.rev : 0;
      const known = state.revs[taskId];
      if (known !== undefined && rev <= known) return state;
      const row = normalizeTaskRow(attrs.task, taskId);
      if (!row) return state;
      // 定义只带定义格；运行时状态只由 transition 事实携带，
      // 旧事件快照里夹带的 running 不能覆盖当前行。
      const current = state.rows[taskId];
      const runtime = current ?? {
        status: 'pending',
        result: null,
        error: null,
        error_cause: null,
        started_at: null,
        updated_at: fact.at,
      };
      const merged: TaskRow = {
        ...row,
        status: runtime.status,
        result: runtime.result,
        error: runtime.error,
        error_cause: runtime.error_cause,
        started_at: runtime.started_at ?? null,
        updated_at: runtime.updated_at,
        ...(current?.cells ? { cells: current.cells } : {}),
      };
      return advance({
        rows: { ...state.rows, [taskId]: merged },
        revs: { ...state.revs, [taskId]: rev },
      });
    }
    case 'task.transitioned':
    case 'task_transition': {
      const status = str(attrs.to);
      if (!status) return state;
      const patch: Partial<TaskRow> = {
        status,
        result: recordFrom(attrs.result),
        error: status === 'failed' || status === 'cancelled' ? str(attrs.detail) ?? null : null,
        error_cause: str(attrs.error_cause) ?? null,
      };
      if (status === 'running') {
        patch.started_at = fact.at;
      }
      return updateRow(patch);
    }
    case 'task.terminal_revised': {
      const terminal = str(attrs.terminal);
      if (!terminal) return state;
      const current = state.rows[taskId];
      if (!current) return advance({});
      const cells = current.cells
        ? { ...current.cells, terminal, gap: current.cells.gap ?? '' }
        : undefined;
      return advance({
        rows: {
          ...state.rows,
          [taskId]: { ...current, updated_at: fact.at, ...(cells ? { cells } : {}) },
        },
      });
    }
    default:
      return state;
  }
}

/** 把一页事实按到达顺序折进去。 */
export function foldFacts(state: TaskFoldState, facts: FactEnvelope[]): TaskFoldState {
  return facts.reduce(foldFact, state);
}

export interface TaskFoldCounts {
  total: number;
  ready: number;
  running: number;
  completed: number;
  failed: number;
  all_completed: boolean;
}

/** 由折叠出来的行现算表头五个数：不再问服务端要一份独立汇总。 */
export function countsOf(rows: TaskRow[]): TaskFoldCounts {
  const byId = new Map(rows.map((row) => [row.id, row]));
  const done = (id: string) => byId.get(id)?.status === 'completed';
  let ready = 0;
  let running = 0;
  let completed = 0;
  let failed = 0;
  for (const row of rows) {
    if (row.status === 'running') running += 1;
    else if (row.status === 'completed') completed += 1;
    else if (row.status === 'failed') failed += 1;
    else if (
      (row.status === 'pending' || row.status === 'scheduled') &&
      (row.blocked_by ?? []).every(done)
    ) {
      ready += 1;
    }
  }
  const total = rows.length;
  return { total, ready, running, completed, failed, all_completed: total > 0 && completed === total };
}
