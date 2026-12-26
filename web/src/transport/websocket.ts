// census-keep: shapes=clocks — 界面上的提示计时（复制成功、提示消失之类）：只影响提示停留多久，不参与任何决定；删掉只是提示不自动消失或一直不消失
import {
  isEventType,
  normalizeChatFrame,
  type AgentEvent,
  type ChatFrame,
  type PermissionDiff,
} from '@/types/events';
import type { NotificationItem } from '@/api/client';

export type ConnectionStatus = 'connecting' | 'open' | 'closed' | 'error';

/**
 * 服务端那一帧「要不要动手」按线路上的样子。
 *
 * 只声明会读的那几格：服务端还带着 `mode`，这一页用它显示「这一问是在哪一格下
 * 发生的」；其余字段不声明，免得在这里长出一份与 Rust 侧悄悄分家的字段表。
 */
/** 服务端递回来的一条规则，五格都照原样读，见 `permissionStore`。 */
export interface PermissionRuleWire {
  id?: string;
  tool?: string;
  subject?: string;
  allow?: boolean;
  scope?: string;
}

export interface PermissionRulesWire {
  session_id?: string;
  rules?: PermissionRuleWire[];
}

/** 服务端递回来的一句约定：号与原文，见 `memoryStore`。 */
export interface OwnerMemoryEntryWire {
  id?: string;
  text?: string;
}

export interface OwnerMemoryWire {
  entries?: OwnerMemoryEntryWire[];
}

/**
 * 一段对话现在说到哪儿了：服务端在重连时发来的快照。
 *
 * 语义是替换：按 `message_id` 把这一条消息的正文与思考整段换成这里的样子，之后
 * 到的增量接着往上写。所以重连几次都不会把同一句话叠两遍。
 */
export interface ResumedMessageWire {
  message_id?: string;
  role?: string;
  text?: string;
  thinking?: string;
  attachment?: unknown;
  ended?: boolean;
}

export interface ChatResumeWire {
  session_id?: string;
  messages?: ResumedMessageWire[];
}

/**
 * 服务端答回来的「这一段用哪只模型、还能选哪些」。
 *
 * `model` 缺省是「没选过」（走上游配置的那一只），不是一只默认型号；`models` 为空
 * 时 `reason` 说明为什么——界面要画的是那句话，不是一个空下拉框。
 */
export interface ChatModelWire {
  session_id?: string;
  model?: string | null;
  models?: string[];
  configured?: boolean;
  reason?: string | null;
}

/**
 * 这一段对话的检查点：一份清单，或者一次退回的结局。
 *
 * `rows` 与 `rewind` 不会同时有东西；`reason` 有值时前两格都空——那是「做不了」
 * 的那一句话，不是「没有」。把它画成一张空列表，人分不清该再跑一轮还是去换部署。
 */
export interface ChatCheckpointWire {
  session_id?: string;
  rows?: CheckpointRowWire[];
  hidden?: number;
  rewind?: RewindReportWire | null;
  reason?: string | null;
}

export interface CheckpointRowWire {
  key?: string;
  turn?: number;
  at?: string;
}

export interface RewindReportWire {
  turn?: number;
  target?: number;
  applied?: boolean;
  files?: { path?: string; change?: string }[];
  truncated?: boolean;
}

/**
 * 命令跑在什么样的环境里：一条边界一行。
 *
 * `state` 是三个词：`enforced` 这一层真的会拒、`declared` 部署声明了边界而这一层
 * 读不到它执行与否、`none` 这一层不设边界、`unknown` 这一层答不出来。界面按这四个
 * 词分别说话——把 `declared` 画成 `enforced`，人就会以为越界已经有人拦了。
 */
export interface ChatSandboxBoundaryWire {
  session_id?: string;
  boundary?: SandboxBoundaryWire | null;
  reason?: string | null;
}

export interface SandboxBoundaryWire {
  kind?: string;
  isolated?: boolean;
  workdir?: string | null;
  lines?: { dimension?: string; state?: string; detail?: string }[];
}

export interface PermissionAskWire {
  request_id?: string;
  session_id?: string;
  tool?: string;
  summary?: string;
  mode?: string;
  /** 待批准的计划正文，只有 plan 模式那一问带它。 */
  plan?: string;
  /** 这一次要做的那个改动；改动类工具才带它（见 `PermissionDiff`）。 */
  diff?: PermissionDiff | null;
}

/** 一页事实重放的回执：游标、流头顶与「还有没有更早的页要补」。 */
export interface FactSubscribedInfo {
  cursor: string | null;
  head: string | null;
  more: boolean;
  count: number;
}

export interface WebSocketOptions {
  url: string;
  channels?: string[];
  reconnectIntervalMs?: number;
  maxReconnectAttempts?: number;
  onEvent: (event: AgentEvent) => void;
  /**
   * 服务端推来的通知。它不走 `onEvent`：通知没有 `type` 字段，是另一种
   * 信封——塞进 `normalizeAgentEvent` 会被当成不认识的事件静默丢掉，
   * 而它恰恰是站内通信唯一的实时到达路径。
   */
  onNotification?: (notification: NotificationItem) => void;
  /**
   * 聊天帧。它不经过 `onEvent`：聊天流的名字自成一族，混进 agent 事件的
   * 分派里只会被当成不认识的事件丢掉。
   */
  onChatFrame?: (frame: ChatFrame) => void;
  /**
   * 一次「要不要动手」的询问。它不经过 `onEvent`：这不是循环吐出来的事件，而是
   * 一个正卡在那里等人回答的调用——丢进事件流里，屏幕上就只剩下一行日志，而
   * 那一轮会一直等到连接断掉才被拒绝。
   */
  onPermissionRequest?: (ask: PermissionAskWire) => void;
  /**
   * 留下来的规则名单。它不走 `onChatFrame`：规则不是这一轮吐出来的东西，而是
   * 一个人设过一次之后留在平台上的设置——混进聊天流会被当成一句助手说的话。
   */
  onPermissionRules?: (rules: PermissionRuleWire[]) => void;
  /**
   * 这个人写下的约定。与规则同一个理由：它是设置，不是这一轮的产出，混进聊天流
   * 会被当成一句助手说的话。
   */
  onOwnerMemory?: (entries: OwnerMemoryEntryWire[]) => void;
  /**
   * 一段对话的续流快照。它不走 `onChatFrame`：那一族是这一轮吐出来的每一帧，
   * 而这是「刚才没看着的那一段现在是什么样」——按消息整段替换，不是增量。
   */
  onChatResume?: (resume: ChatResumeWire) => void;
  /**
   * 这一段对话的模型选择与可选项。它是设置，不是这一轮的产出：混进聊天流会被
   * 当成一句助手说的话。
   */
  onChatModel?: (catalogue: ChatModelWire) => void;
  /**
   * 这一段对话的检查点：清单，或者一次退回的结局。与模型选择同一个理由——它是
   * 这一段的状态，不是这一轮吐出来的产出，混进聊天流会被当成一句助手说的话。
   */
  onChatCheckpoint?: (checkpoint: ChatCheckpointWire) => void;
  /**
   * 这一段对话里的命令跑在什么样的环境里。与检查点同一个理由——它是部署的读数，
   * 不是这一轮说的话。
   */
  onChatSandboxBoundary?: (boundary: ChatSandboxBoundaryWire) => void;
  /**
   * 每一次连上（含重连）之后叫一声。
   *
   * 重连之后，这一页需要第一件事就是把「我正在看的那一段」重新接上——不然那一轮
   * 还在说，而屏幕上再也不会有下文。
   */
  /** 订哪些事实 kind；设了就连上从当前游标重放这条流，直到追平再收实时帧。 */
  factKinds?: string[];
  /** 上次留下的游标（可丢弃缓存）；没有就从流的开头重放。 */
  initialFactCursor?: string | null;
  /** 一条事实帧：重放的历史与实时帧是同一个形状。 */
  onFact?: (fact: import('@/store/eventFold').FactEnvelope) => void;
  /** 一页重放的回执（游标与是否已追平）。 */
  onFactSubscribed?: (info: FactSubscribedInfo) => void;
  /** 派生投影帧 state@cursor（大族冷启动起点）。 */
  onState?: (frame: { projection: string; cursor: string | null; rows: unknown[]; count: number }) => void;
  /** 外部读数帧（readings op 的回执，带出处与时刻）。 */
  onReadings?: (frame: { source: string; readings: unknown[]; as_of: string }) => void;
  /** 一份正文/附件字节（blob op 的回执，按指针）。 */
  onBlob?: (frame: {
    key: string;
    namespace: string;
    id: string;
    content_type: string;
    size: number;
    encoding: string;
    payload: string;
  }) => void;
  /** 一条边界拒绝或未接（稳定 code）。 */
  onOpError?: (code: string, message: string, projection?: string) => void;
  onOpen?: () => void;
  onStatusChange?: (status: ConnectionStatus) => void;
  onError?: (error: Error) => void;
}

/**
 * 服务端信封里客户端真会读的那几格。
 *
 * 服务端的 `ServerMessage` 还带着 `server_time`、`connection_id`、`missed_events`
 * 等字段，这一页一格都不读——在这里声明它们，等于给下一个读者留一份会与 Rust 侧
 * 悄悄分家的第二份字段表。`type` 保持 `string`：判它是哪一个信封的是下面几个
 * 字面量分支，不是类型系统。
 */
export interface ServerMessage {
  type: string;
  event_id?: string;
  session_id?: string;
  payload?: Record<string, unknown>;
}

export class EventStreamClient {
  private ws: WebSocket | null = null;
  private options: WebSocketOptions;
  /** 这条连接在事实流上的游标（最后一条收到的事实 event_id）。 */
  private factCursor: string | null = null;
  /** 游标是否追平了订阅时的流头顶：追平之后实时事实才推进游标。 */
  private factCaughtUp = false;
  private reconnectAttempts = 0;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private pingTimer: ReturnType<typeof setInterval> | null = null;
  private lastPongAt = 0;
  /** Messages sent before the socket was OPEN; flushed on every successful open. */
  private sendQueue: unknown[] = [];
  /** Latest request per projection, re-sent after reconnect. */
  private lastProjectionRequests = new Map<string, Record<string, unknown>>();
  /** Identical projection request already awaiting its state frame. */
  private inFlightProjections = new Map<string, string>();

  private static readonly HEARTBEAT_INTERVAL_MS = 30000;
  /** Half-open connections: no pong within this window → close + reconnect. */
  private static readonly PONG_TIMEOUT_MS =
    EventStreamClient.HEARTBEAT_INTERVAL_MS * 2 + 5000;
  /** Slow steady-state retry cadence once fast attempts are exhausted. */
  private static readonly SLOW_RECONNECT_MS = 30000;

  constructor(options: WebSocketOptions) {
    this.options = {
      reconnectIntervalMs: 3000,
      maxReconnectAttempts: 10,
      channels: [],
      ...options,
    };
    this.factCursor = options.initialFactCursor ?? null;
  }

  connect(): void {
    this.setStatus('connecting');

    try {
      this.ws = new WebSocket(this.options.url);
    } catch (error) {
      this.handleError(error instanceof Error ? error : new Error(String(error)));
      return;
    }

    this.ws.onopen = () => {
      this.reconnectAttempts = 0;
      this.lastPongAt = Date.now();
      this.setStatus('open');
      this.subscribe();
      this.flushQueue();
      this.resendProjections();
      this.startHeartbeat();
      this.options.onOpen?.();
    };

    this.ws.onmessage = (event) => {
      this.handleMessage(event.data);
    };

    this.ws.onclose = () => {
      this.stopHeartbeat();
      this.inFlightProjections.clear();
      this.setStatus('closed');
      this.scheduleReconnect();
    };

    this.ws.onerror = () => {
      this.inFlightProjections.clear();
      this.setStatus('error');
    };
  }

  disconnect(): void {
    this.stopHeartbeat();
    this.sendQueue = [];
    this.inFlightProjections.clear();
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.ws) {
      this.ws.onclose = null;
      this.ws.close();
      this.ws = null;
    }
  }

  send(message: unknown): void {
    if (this.ws?.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(message));
      return;
    }
    // A view effect can request its first projection before the socket opens
    // (or while a reconnect is in progress). Dropping it leaves the page on
    // "loading" forever, so keep a small ordered queue and flush it on open.
    if (this.sendQueue.length < 256) this.sendQueue.push(message);
  }

  ping(seq: number): void {
    this.send({ type: 'ping', seq, timestamp: new Date().toISOString() });
  }

  subscribe(): void {
    if (this.options.channels && this.options.channels.length > 0) {
      this.send({
        type: 'subscribe',
        channels: this.options.channels,
        timestamp: new Date().toISOString(),
      });
    }
    // 事实流没有第二份「快照」形状：从当前游标（首次为空＝从头）起分页订阅，
    // 每页回执带游标与是否已追平，追平之后同一连接继续收实时帧。
    if (this.options.factKinds && this.options.factKinds.length > 0) {
      this.subscribeFacts(this.factCursor);
    }
  }

  typing(sessionId: string, isTyping: boolean): void {
    this.send({
      type: 'typing',
      session_id: sessionId,
      is_typing: isTyping,
      timestamp: new Date().toISOString(),
    });
  }

  /** 要一份同源派生投影的 `state@cursor` 帧（工作台等聚合读）。 */
  requestProjection(
    projection: string,
    limit?: number,
    hours?: number,
    params?: Record<string, unknown>
  ): void {
    const message: Record<string, unknown> = {
      type: 'subscribe',
      kinds: [],
      projection,
      ...(limit !== undefined ? { limit } : {}),
      ...(hours !== undefined ? { hours } : {}),
      ...(params !== undefined ? { params } : {}),
      timestamp: new Date().toISOString(),
    };
    const key = JSON.stringify({
      projection,
      limit,
      hours,
      params,
    });
    this.lastProjectionRequests.set(projection, message);
    if (this.ws?.readyState !== WebSocket.OPEN) return;
    if (this.inFlightProjections.get(projection) === key) return;
    this.inFlightProjections.set(projection, key);
    this.ws.send(JSON.stringify(message));
  }

  /** 要一份外部系统读数（Prometheus 等）；回执带出处与时刻。 */
  requestReadings(ids?: string[]): void {
    this.send({
      type: 'readings',
      ...(ids && ids.length > 0 ? { ids } : {}),
      timestamp: new Date().toISOString(),
    });
  }

  /** 固定 op `append`：追加一条事实（幂等键重复投回同一条 event_id）。 */
  appendFact(input: {
    kind: string;
    step: string;
    attributes: Record<string, unknown>;
    payload_version?: number;
    task_id?: string;
    causation_id?: string;
    idempotency_key?: string;
    session?: string;
    workspace?: string;
  }): void {
    this.send({
      type: 'append',
      kind: input.kind,
      step: input.step,
      payload_version: input.payload_version,
      attributes: input.attributes,
      task_id: input.task_id,
      causation_id: input.causation_id,
      idempotency_key: input.idempotency_key,
      session: input.session,
      workspace: input.workspace,
      timestamp: new Date().toISOString(),
    });
  }

  /** 固定 op `schema`：读事实注册表（载荷形状与当前调用方能写的 kind）。 */
  requestSchema(): void {
    this.send({ type: 'schema', timestamp: new Date().toISOString() });
  }

  /** 固定 op `unsubscribe`：结束这条连接上的事实订阅。 */
  unsubscribeFacts(): void {
    this.send({ type: 'unsubscribe', timestamp: new Date().toISOString() });
  }

  /** 按 `artifact://<namespace>/<id>` 指针取正文/附件字节。 */
  requestBlob(key: string): void {
    this.send({
      type: 'blob',
      key,
      timestamp: new Date().toISOString(),
    });
  }

  private subscribeFacts(since: string | null): void {
    if (!this.options.factKinds || this.options.factKinds.length === 0) return;
    // 任务族是小事实族：从游标分页重放事实帧、客户端折叠。冷启动不再向服务端要
    // `projection: 'tasks'` 的整图派生帧——那张图是全量任务行（现网 4,584 行、
    // 十几 MB），一次 WS 帧既塞给浏览器一份它不消费的正文，也让服务端为了序列化
    // 它去跑整表读，读在客户端断开后还挂在库里。
    this.send({
      type: 'subscribe',
      kinds: this.options.factKinds,
      ...(since ? { since } : {}),
      timestamp: new Date().toISOString(),
    });
  }

  private flushQueue(): void {
    if (this.ws?.readyState !== WebSocket.OPEN) return;
    const queued = this.sendQueue.splice(0, this.sendQueue.length);
    for (const message of queued) {
      this.ws.send(JSON.stringify(message));
    }
  }

  private resendProjections(): void {
    if (this.ws?.readyState !== WebSocket.OPEN) return;
    for (const [projection, message] of this.lastProjectionRequests) {
      const key = JSON.stringify({
        projection,
        limit: message.limit,
        hours: message.hours,
        params: message.params,
      });
      this.inFlightProjections.set(projection, key);
      this.ws.send(JSON.stringify(message));
    }
  }

  private setStatus(status: ConnectionStatus): void {
    this.options.onStatusChange?.(status);
  }

  private handleMessage(data: unknown): void {
    if (typeof data !== 'string') return;

    let message: ServerMessage;
    try {
      message = JSON.parse(data) as ServerMessage;
    } catch {
      return;
    }

    if (message.type === 'pong') {
      this.lastPongAt = Date.now();
      return;
    }

    // 服务端把 agent 事件按事件自己的名字直接写在 `type` 上，没有外层信封。
    // 只认 `agent_event` 那层信封的话，工具调用、状态迁移、错误这些帧全部在
    // 这里被静默丢掉——总线上有、界面上永远没有。
    if (isEventType(message.type)) {
      this.options.onEvent({
        id: message.event_id ?? `${message.type}-${Date.now()}`,
        type: message.type,
        timestamp:
          (message as unknown as { timestamp?: string }).timestamp ??
          new Date().toISOString(),
        payload: message as unknown as Record<string, unknown>,
      });
      return;
    }

    if (message.type === 'agent_event' && message.payload) {
      // 聊天帧与 agent 事件共用这一层信封，内层的名字不同。先问聊天那一族：
      // 它的名字（`message.start`）不在 agent 事件的已知表里，交给下面那个
      // 归一函数只会被当成不认识的事件丢掉——回复于是永远上不了屏。
      const chat = normalizeChatFrame(
        message.payload,
        message.session_id,
        message.event_id ?? (message.payload.id as string)
      );
      if (chat) {
        this.options.onChatFrame?.(chat);
        return;
      }
      const event = normalizeAgentEvent(message.payload, message.event_id ?? message.payload.id as string);
      if (event) {
        this.options.onEvent(event);
      }
    } else if (message.type === 'blob') {
      const wire = message as unknown as {
        key?: string;
        namespace?: string;
        id?: string;
        content_type?: string;
        size?: number;
        encoding?: string;
        payload?: string;
      };
      if (typeof wire.key === 'string' && typeof wire.payload === 'string') {
        this.options.onBlob?.({
          key: wire.key,
          namespace: wire.namespace ?? '',
          id: wire.id ?? '',
          content_type: wire.content_type ?? '',
          size: typeof wire.size === 'number' ? wire.size : 0,
          encoding: wire.encoding ?? 'base64',
          payload: wire.payload,
        });
      }
      return;
    } else if (message.type === 'readings') {
      const wire = message as unknown as { source?: string; readings?: unknown[]; as_of?: string };
      this.options.onReadings?.({
        source: typeof wire.source === 'string' ? wire.source : '',
        readings: Array.isArray(wire.readings) ? wire.readings : [],
        as_of: typeof wire.as_of === 'string' ? wire.as_of : new Date().toISOString(),
      });
      return;
    } else if (message.type === 'state') {
      const wire = message as unknown as {
        projection?: string;
        cursor?: string | null;
        rows?: unknown[];
        count?: number;
      };
      const projection = typeof wire.projection === 'string' ? wire.projection : 'tasks';
      this.inFlightProjections.delete(projection);
      this.options.onState?.({
        projection,
        cursor: typeof wire.cursor === 'string' ? wire.cursor : null,
        rows: Array.isArray(wire.rows) ? wire.rows : [],
        count: typeof wire.count === 'number' ? wire.count : 0,
      });
      return;
    } else if (message.type === 'fact_subscribed') {
      const wire = message as unknown as {
        cursor?: string | null;
        head?: string | null;
        more?: boolean;
        count?: number;
      };
      const info: FactSubscribedInfo = {
        cursor: typeof wire.cursor === 'string' ? wire.cursor : null,
        head: typeof wire.head === 'string' ? wire.head : null,
        more: wire.more === true,
        count: typeof wire.count === 'number' ? wire.count : 0,
      };
      if (info.more && info.cursor) {
        this.factCaughtUp = false;
        this.factCursor = info.cursor;
        this.subscribeFacts(info.cursor);
      } else {
        this.factCaughtUp = true;
        if (info.cursor) this.factCursor = info.cursor;
      }
      this.options.onFactSubscribed?.(info);
      return;
    } else if (message.type === 'fact') {
      const fact = (message as unknown as { fact?: import('@/store/eventFold').FactEnvelope })
        .fact;
      if (fact && typeof fact.event_id === 'string') {
        if (this.factCaughtUp) this.factCursor = fact.event_id;
        this.options.onFact?.(fact);
      }
      return;
    } else if (message.type === 'op_error') {
      const wire = message as unknown as {
        code?: string;
        message?: string;
        projection?: string;
      };
      if (typeof wire.projection === 'string') {
        this.inFlightProjections.delete(wire.projection);
      }
      this.options.onOpError?.(
        typeof wire.code === 'string' ? wire.code : 'op_error',
        typeof wire.message === 'string' ? wire.message : '',
        typeof wire.projection === 'string' ? wire.projection : undefined
      );
      return;
    } else if (message.type === 'permission_request') {
      // 认不出请求号的帧不能落地：答案是按它回去的，没有它就等于一条永远等在
      // 那里的问题。
      const wire = message as unknown as PermissionAskWire;
      const requestId = wire.request_id;
      if (!requestId) return;
      this.options.onPermissionRequest?.(wire);
      return;
    } else if (message.type === 'permission_rules') {
      // 名单为空是真的「一条也没有」：服务端只在读到的时候发这一帧，所以收到它
      // 就等于读到了。认不出形状的那一份按空名单处理，不拿上次的名单冒充这次。
      const wire = message as unknown as PermissionRulesWire;
      this.options.onPermissionRules?.(Array.isArray(wire.rules) ? wire.rules : []);
      return;
    } else if (message.type === 'owner_memory') {
      // 名单为空是真的「一句也没写」：服务端只在读到的时候发这一帧。认不出形状
      // 的那一份按空名单处理，不拿上次的名单冒充这一次。
      const wire = message as unknown as OwnerMemoryWire;
      this.options.onOwnerMemory?.(Array.isArray(wire.entries) ? wire.entries : []);
      return;
    } else if (message.type === 'chat_resume') {
      // 认不出形状的那一份按「这一段没有话在流」处理，不拿上次的内容冒充这次。
      const wire = message as unknown as ChatResumeWire;
      this.options.onChatResume?.(
        Array.isArray(wire.messages) ? wire : { session_id: wire.session_id, messages: [] }
      );
      return;
    } else if (message.type === 'chat_model') {
      // 认不出形状的那一份按「一只都选不了」处理，不拿上次的清单冒充这次。
      const wire = message as unknown as ChatModelWire;
      this.options.onChatModel?.({
        session_id: wire.session_id,
        model: typeof wire.model === 'string' ? wire.model : null,
        models: Array.isArray(wire.models) ? wire.models : [],
        configured: wire.configured === true,
        reason: typeof wire.reason === 'string' ? wire.reason : null,
      });
      return;
    } else if (message.type === 'chat_checkpoint') {
      // 认不出形状的那一份按「读不到」处理，不拿上次的清单冒充这次：检查点不是
      // 这一轮说的话，画错一行不比少画一行安全。
      const wire = message as unknown as ChatCheckpointWire;
      this.options.onChatCheckpoint?.({
        session_id: wire.session_id,
        rows: Array.isArray(wire.rows) ? wire.rows : [],
        hidden: typeof wire.hidden === 'number' ? wire.hidden : 0,
        rewind: wire.rewind ?? null,
        reason: typeof wire.reason === 'string' ? wire.reason : null,
      });
      return;
    } else if (message.type === 'chat_sandbox_boundary') {
      // 认不出形状的那一份按「读不到」处理，不拿上一次的边界冒充这一次：边界是一份
      // 部署读数，画成旧的那一刻的读数比空着更糟。
      const wire = message as unknown as ChatSandboxBoundaryWire;
      this.options.onChatSandboxBoundary?.({
        session_id: wire.session_id,
        boundary: wire.boundary ?? null,
        reason: typeof wire.reason === 'string' ? wire.reason : null,
      });
      return;
    } else if (message.type === 'notification' && message.payload) {
      const notification = normalizeNotification(
        message.payload,
        message.event_id ?? (message.payload.id as string | undefined)
      );
      if (notification) {
        this.options.onNotification?.(notification);
      }
    }
  }

  private handleError(error: Error): void {
    this.setStatus('error');
    this.options.onError?.(error);
    this.scheduleReconnect();
  }

  private scheduleReconnect(): void {
    const { reconnectIntervalMs, maxReconnectAttempts } = this.options;
    if (!reconnectIntervalMs || !maxReconnectAttempts) return;

    this.reconnectAttempts += 1;
    // Fast exponential-ish backoff for the first maxReconnectAttempts tries,
    // then keep retrying forever at a slow fixed cadence — a long server
    // outage must not silently kill the live view.
    const delay =
      this.reconnectAttempts <= maxReconnectAttempts
        ? reconnectIntervalMs * Math.min(this.reconnectAttempts, 5)
        : EventStreamClient.SLOW_RECONNECT_MS;
    this.reconnectTimer = setTimeout(() => {
      this.connect();
    }, delay);
  }

  private startHeartbeat(): void {
    this.stopHeartbeat();
    let seq = 0;
    this.pingTimer = setInterval(() => {
      // A half-open socket never fires onclose; detect it via missing pongs
      // and close so the reconnect path takes over.
      if (Date.now() - this.lastPongAt > EventStreamClient.PONG_TIMEOUT_MS) {
        this.ws?.close();
        return;
      }
      this.ping(seq++);
    }, EventStreamClient.HEARTBEAT_INTERVAL_MS);
  }

  private stopHeartbeat(): void {
    if (this.pingTimer) {
      clearInterval(this.pingTimer);
      this.pingTimer = null;
    }
  }
}

/**
 * 服务端的通知信封 → 列表端点的行形状。
 *
 * 两种入口（列表端点、WebSocket 推送）必须拼成同一个 `NotificationItem`，
 * 否则同一条通知在面板里会显示两遍、或者刷新一下换了样子。服务端推的是
 * 完整的 `Notification`（多一个 `user_id`、少一层 `data`），这里把差异收在
 * 这一个函数里。
 */
function normalizeNotification(
  payload: Record<string, unknown>,
  fallbackId: string | undefined
): NotificationItem | null {
  const id = (payload.id as string | undefined) ?? fallbackId;
  if (!id) return null;
  return {
    id,
    title: (payload.title as string | undefined) ?? '',
    body: (payload.body as string | undefined) ?? '',
    is_read: (payload.is_read as boolean | undefined) ?? false,
    created_at:
      (payload.created_at as string | undefined) ?? new Date().toISOString(),
    read_at: (payload.read_at as string | undefined) ?? null,
  };
}

/**
 * 线上的一条帧 → 界面认得的形状。实时流与历史事件查询共用这一个函数：
 * 两处各写一份映射，同一帧在直播和回放里会被说成两件事（也曾经被丢过一次）。
 */
export function normalizeAgentEvent(
  payload: Record<string, unknown>,
  fallbackId: string
): AgentEvent | null {
  const type = payload.type;
  if (!isEventType(type)) return null;

  return {
    id: (payload.id as string) ?? fallbackId,
    type,
    timestamp: (payload.timestamp as string) ?? new Date().toISOString(),
    payload: (payload.payload as Record<string, unknown>) ?? payload,
  };
}
