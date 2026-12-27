// census-keep: shapes=clocks — 界面上的提示计时（复制成功、提示消失之类）：只影响提示停留多久，不参与任何决定；删掉只是提示不自动消失或一直不消失
import type { AgentEvent, ChatFrame } from '@/types/events';
import type { ChatSandboxBoundaryWire } from '@/transport/websocket';

export interface MockStreamOptions {
  onEvent: (event: AgentEvent) => void;
  /** 聊天帧走自己那一路，与真后端一致：它们不是 agent 事件的变体。 */
  onChatFrame?: (frame: ChatFrame) => void;
  /** 边界读数同理：它是部署的读数，不是这一轮说出来的话。 */
  onChatSandboxBoundary?: (boundary: ChatSandboxBoundaryWire) => void;
  onStatusChange?: (status: 'connecting' | 'open' | 'closed' | 'error') => void;
}

/**
 * 没有后端时的演示流。
 *
 * 帧的形状与服务端一致（`agent_id` ＋ `message`／`assistant_event`），否则
 * 演示能跑通、接上真后端就哑了——模拟器编一套形状、服务端另一套，两边都
 * 只验证了自己那一半。
 */
export class MockEventStreamClient {
  private options: MockStreamOptions;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private connected = false;

  private static readonly AGENT = 'demo-agent';

  constructor(options: MockStreamOptions) {
    this.options = options;
  }

  connect(): void {
    this.connected = true;
    this.options.onStatusChange?.('open');
  }

  disconnect(): void {
    this.connected = false;
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    this.options.onStatusChange?.('closed');
  }

  /**
   * 演示流不往服务端送东西，除了一个停止：那一帧在这里要真的应验，否则演示里
   * 的停止按钮就是一个按下去什么都不发生的按钮——而它与真后端上的那个长得一样。
   */
  /** 演示流不连网关：外部读数在这里没有来源，不发请求也不编一份。 */
  requestReadings(_ids?: string[]): void {}

  /** 演示流不连网关：派生投影帧没有来源，不编一份。 */
  requestProjection(_projection: string, _limit?: number, _hours?: number, _params?: Record<string, unknown>): void {}
  requestBlob(_key: string): void {}

  send(message: unknown): void {
    const type = (message as { type?: string | null } | null)?.type;
    if (type === 'chat_cancel') this.cancelStream();
    if (type === 'chat_sandbox_boundary') this.reportBoundary();
  }

  /**
   * 演示流里的边界：这里一条命令都不跑，所以四行全是「不设界」。这不是占位，
   * 是演示的真实处境——把它答成一份「已隔离」的读数，演示就会替真部署说话。
   */
  private reportBoundary(): void {
    this.options.onChatSandboxBoundary?.({
      session_id: this.sessionId,
      boundary: {
        kind: 'demo',
        isolated: false,
        workdir: null,
        lines: [
          { dimension: '可写路径', state: 'none', detail: '演示流不跑命令：没有执行器，也没有文件' },
          { dimension: '网络', state: 'none', detail: '演示流不跑命令：没有出口' },
          { dimension: '资源', state: 'none', detail: '演示流不跑命令：没有可量的容器' },
          { dimension: '超时', state: 'none', detail: '演示流不跑命令：没有要停的东西' },
        ],
      },
      reason: null,
    });
  }

  /** 正在流的那一条。停止要停的是它，不是随便哪一条。 */
  private streamingMid: string | null = null;

  private cancelStream(): void {
    if (!this.streamingMid) return;
    const mid = this.streamingMid;
    this.streamingMid = null;
    if (this.timer) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    // 与服务端同序：先说「停了」，再说「这一轮结束了」。
    this.chat('cancelled', mid);
    this.chat('end', mid);
    this.emit('state_change', { from: 'thinking', to: 'idle' });
    this.emit('agent_end', { messages: [] });
  }

  simulateUserMessage(text: string): void {
    // 与服务端同形：先回声用户那一句（三帧），再流助手的。
    const userMid = `user-${Math.random().toString(36).slice(2, 10)}`;
    this.chat('start', userMid, { role: 'user' });
    this.chat('text_delta', userMid, { delta: text });
    this.chat('end', userMid);

    this.timer = setTimeout(() => {
      this.simulateAssistantReply();
    }, 400);
  }

  /** 一帧聊天。名字带点，与 `crates/cog-gateway/src/chat.rs` 发的一致。 */
  private chat(
    kind: 'start' | 'text_delta' | 'end' | 'cancelled' | 'identity',
    messageId: string,
    fields: Record<string, unknown> = {}
  ): void {
    if (!this.connected) return;
    this.options.onChatFrame?.({
      id: `chat-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
      sessionId: this.sessionId,
      messageId,
      kind,
      role: (fields.role as 'user' | 'assistant' | null) ?? null,
      delta: (fields.delta as string | null) ?? null,
      eventId: (fields.eventId as string | null) ?? null,
      // 假流也不翻账：变更身份只从真服务的工具返回里来，这里没有就是没有。
      changeId: (fields.changeId as string | null) ?? null,
      // 假流不扮身份：没有人脸要报，就没有这一格。字段必填是为了让真流里
      // 「这一轮是谁在说」不会静默缺一帧；空值在这里就是「假流不报」。
      agentId: (fields.agentId as string | null) ?? null,
      // 假流不记账：token 与轮次只有真的跑过一轮才量得到，这里不编一个数。
      usage: null,
      // 假流不压缩：演示的对话永远装得下，没有裁剪这回事。
      compaction: null,
      // 假流不读约定：演示里没有谁写过一句要跨轮生效的话。
      memory: null,
      // 假流不挂外部服务：演示里的工具表就是这个进程里那一张。
      mcp: null,
      // 假流不配钩子：演示里没有属主写在配置文件里的判定与通知。
      hooks: null,
      // 假流不落文件：演示里的每一句都远在窗口之内，没有附件这回事。
      attachment: null,
      // 假流不跟同事说话：演示里没有第二个账号，也没有共享任务图。
      colleague: null,
      tasks: null,
      // 假流不进后台：演示里的命令都是当场跑完的，没有要回来报的那一条。
      background: null,
      timestamp: new Date().toISOString(),
    });
  }

  /** 演示流只服务一段对话；多段由界面自己开，连上真后端时才有各自的流。 */
  setSession(sessionId: string): void {
    this.sessionId = sessionId;
  }

  private sessionId = 'main';

  private emit(type: AgentEvent['type'], fields: Record<string, unknown>): void {
    if (!this.connected) return;
    this.options.onEvent({
      id: `${type}-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
      type,
      timestamp: new Date().toISOString(),
      payload: { agent_id: MockEventStreamClient.AGENT, ...fields },
    });
  }

  private simulateAssistantReply(): void {
    const replyText =
      'Cogneva 已收到你的意图。正在通过 Agent Event Stream 协调多个子代理处理：\n\n1. 分析 /health 接口当前延迟瓶颈\n2. 生成性能优化建议\n3. 应用并验证补丁\n\n所有进展都会以事件流形式实时投影到当前 UI。';

    this.emit('agent_start', {});
    this.emit('state_change', { from: 'idle', to: 'thinking' });
    const replyMid = `assistant-${Math.random().toString(36).slice(2, 10)}`;
    // 与服务端同形：先报「这一轮是谁」，再流正文。没有这一帧，下面那次工具调用
    // 就归不到这段对话下面，演示流里也是「只有一问一答」。
    this.chat('identity', replyMid, { agentId: MockEventStreamClient.AGENT });
    this.chat('start', replyMid, { role: 'assistant' });

    let index = 0;
    this.streamingMid = replyMid;
    const stream = () => {
      if (!this.connected) return;
      if (index >= replyText.length) {
        this.streamingMid = null;
        this.chat('end', replyMid);
        // 回话之后调一次工具：活动面板要能看见「读了哪个文件」，而不是只有
        // 一段文字流过去。
        this.emit('tool_execution_start', {
          tool_call_id: 'demo-call-1',
          tool_name: 'read_file',
          args: { path: 'crates/cog-gateway/src/lib.rs' },
        });
        this.timer = setTimeout(() => {
          this.emit('tool_execution_end', {
            tool_call_id: 'demo-call-1',
            result: { bytes: 18422 },
            is_error: false,
          });
          this.emit('state_change', { from: 'thinking', to: 'idle' });
          this.emit('agent_end', { messages: [] });
        }, 600);
        return;
      }

      const chunkSize = Math.floor(Math.random() * 4) + 1;
      const chunk = replyText.slice(index, index + chunkSize);
      this.chat('text_delta', replyMid, { delta: chunk });
      index += chunkSize;
      this.timer = setTimeout(stream, 30);
    };

    stream();
  }
}
