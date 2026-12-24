import { useState } from 'react';
import {
  pauseSupervisorGate,
  resumeSupervisorGate,
  type ClusterOverview,
} from '@/api/client';
import { type Resource } from '@/hooks/useResource';
import {
  useClusterConsoleLoader,
  useClusterConsoleSection,
} from '@/hooks/useOpsConsole';
import { useKindTickedRefresh } from '@/hooks/useStreamDrivenRefresh';
import { resourceKey } from '@/store/frameTick';
import { EventsBoard } from '@/observability/EventsBoard';
import { GrafanaFrame } from '@/observability/GrafanaFrame';
import { LogsBoard } from '@/observability/LogsBoard';
import { MetricsBoard } from '@/observability/MetricsBoard';
import { ProbesBoard } from '@/observability/ProbesBoard';
import { ReadingsBoard } from '@/observability/ReadingsBoard';
import { TracesBoard } from '@/observability/TracesBoard';
import { ClusterTopology } from '@/topology/ClusterTopology';
import { useShell } from '@/shell/store';
import { Note } from '@/ui/Note';
import { Button, Empty, Loading, ReadError, Reading, Readings, Status, Table, ViewFrame } from '@/ui/primitives';
import { BarList, Strip } from '@/ui/plots';

/**
 * 观测面：一排工具板，不是一张大表。
 *
 * 每块板回答一种问题，各有自己的读面与刷新节奏：概况（现在怎么样）、拓扑（东西在
 * 哪儿）、指标（平台自己数的数）、日志（盘上有什么可读）、trace（跑过的轨迹）、
 * 事件回放（最近一天发生过什么）、探测（谁通了）。
 *
 * 它们刻意不合成为一个健康分：后端挂了、监管者停了、模型池没快照、任务全失败，
 * 是四种不同的处置，加权成一个数字之后读者还得再拆一次。
 */
type BoardId =
  | 'overview'
  | 'readings'
  | 'topology'
  | 'metrics'
  | 'logs'
  | 'traces'
  | 'events'
  | 'probes'
  | 'grafana';

const BOARDS: { id: BoardId; label: string; what: string }[] = [
  { id: 'overview', label: '概况', what: '集群判词、监管者、工作负载' },
  { id: 'readings', label: '读数', what: '要动手的数，分段：平台交付链 · 基础设施，各带来源' },
  { id: 'topology', label: '拓扑', what: '集群 → 节点 → Pod → 容器；卷与事件并列在 Pod 上' },
  { id: 'metrics', label: '指标', what: '平台自己登记的累计计数' },
  { id: 'logs', label: '日志', what: '归档索引（正文在存储面）' },
  { id: 'traces', label: 'trace', what: '执行轨迹的形状' },
  { id: 'events', label: '事件回放', what: '最近 24 小时的历史事件' },
  { id: 'probes', label: '探测', what: '后端健康矩阵' },
  { id: 'grafana', label: '图形', what: '判词板与大屏：数怎么随时间变，由 Grafana 渲染，嵌在同一页' },
];

export function ObservabilityView() {
  const [board, setBoard] = useState<BoardId>('overview');
  useClusterConsoleLoader();
  const overview = useClusterConsoleSection(
    '集群概况（同源派生投影）',
    (page) => page.overview
  );
  // 这一面的数（在岗智能体、活动任务、失败数）全是总线上那几种帧算出来的：执行者
  // 一起来、一停，任务一换状态，告警一越线，这里就该变。只靠 20 秒一拍，把间隔
  // 调成十分钟后，屏幕上「在岗 3」会一直是 3，而平台早就换了一拨人。
  //
  // 帧只是触发器：重读的是服务端现算的那一份，不是拿帧去改数。
  useKindTickedRefresh(
    ['tasks', 'agents', 'alerts', resourceKey('cluster')],
    overview.refresh
  );
  const o = overview.data;

  return (
    <ViewFrame
      title="观测"
      meta={
        o
          ? `集群判词 ${o.cluster_health} · ${new Date(o.timestamp).toLocaleTimeString('zh-CN')}`
          : '按 20 秒重读'
      }
    >
      <nav className="flex flex-wrap items-stretch border-b border-[var(--line)]" aria-label="观测工具板">
        {BOARDS.map((entry) => {
          const active = entry.id === board;
          return (
            <Note
              as="button"
              key={entry.id}
              type="button"
              onClick={() => setBoard(entry.id)}
              text={entry.what}
              aria-pressed={active}
              className="border-r border-[var(--line)] px-4 py-2 text-[11px] transition-colors hover:bg-[var(--ink-700)] hover:text-[var(--paper)]"
              style={{
                color: active ? 'var(--paper)' : 'var(--muted)',
                background: active ? 'var(--ink-800)' : 'transparent',
                boxShadow: active ? 'inset 0 -2px 0 var(--brass)' : undefined,
              }}
            >
              {entry.label}
            </Note>
          );
        })}
      </nav>

      {board === 'overview' && <OverviewBoard overview={overview} />}
      {board === 'readings' && <ReadingsBoard />}
      {board === 'topology' && <ClusterTopology />}
      {board === 'metrics' && <MetricsBoard />}
      {board === 'logs' && <LogsBoard />}
      {board === 'traces' && <TracesBoard />}
      {board === 'events' && <EventsBoard />}
      {board === 'probes' && <ProbesBoard />}
      {board === 'grafana' && (
        <GrafanaFrame title="判词板（由注册表生成）" uid="cogneva-readings" height={720} />
      )}
    </ViewFrame>
  );
}

/**
 * 概况板：集群判词、监管者、工作负载三块并排。
 *
 * 模型花销不在这里再列一遍——它有自己的面（按会话、执行者、上游拆开，还带窗口），
 * 两处各算一次的话，同一段时间会读出两个数。
 */
function OverviewBoard({ overview }: { overview: Resource<ClusterOverview> }) {
  const setActivity = useShell((s) => s.setActivity);
  const supervisor = useClusterConsoleSection(
    '监管者状态（同源派生投影）',
    (page) => page.supervisor_status
  );
  const gate = useClusterConsoleSection('派发闸门（同源派生投影）', (page) => page.supervisor_gate);
  const queue = useClusterConsoleSection(
    '监管者队列（同源派生投影）',
    (page) => page.supervisor_queue
  );
  const components = useClusterConsoleSection(
    '工作负载存活（同源派生投影）',
    (page) => page.components
  );
  const refreshConsole = supervisor.refresh;
  const appendOutput = useShell((s) => s.appendOutput);
  // 三块并排，变的原因常常是同一件事（一次派发让监管者多了一批要管的、让工作负载
  // 多起一个 Pod），所以一起重读——分两次读，画面会先变一半再变另一半。
  useKindTickedRefresh(
    ['tasks', 'agents', 'alerts', 'usage', resourceKey('cluster'), resourceKey('supervisor')],
    [refreshConsole]
  );

  /**
   * 停 / 恢复派发。
   *
   * 这一下不是改一张表：闸门一合，已经就绪的任务不再被派给谁；闸门开着时按
   * 「继续」只解除「暂停」，不会把已经卡住的活重新点一遍。所以先要人确认，
   * 两种结局（真改变了 / 本来就是这个状态）都念出来。
   */
  const flipGate = async (pause: boolean) => {
    const what = pause ? '暂停派发' : '恢复派发';
    if (!window.confirm(`${what}？${pause ? '已就绪的任务将不再被派给任何人。' : '闸门打开后，就绪的任务会重新开始被派发。'}`))
      return;
    try {
      let changed: boolean;
      if (pause) {
        const result = await pauseSupervisorGate();
        changed = !result.was_already_paused;
      } else {
        const result = await resumeSupervisorGate();
        changed = result.was_paused;
      }
      appendOutput(changed ? `${what}：已生效` : `${what}：闸门本来就是这个状态，没有改变`);
      gate.refresh();
      supervisor.refresh();
    } catch (e) {
      const err = e as { status?: number; message?: string };
      appendOutput(`${what}失败（HTTP ${err.status ?? '?'}）：${err.message ?? '未知原因'}`);
    }
  };

  const o = overview.data;
  const s = supervisor.data;

  return (
    <>
      {overview.error ? (
        <ReadError what="集群概况" error={overview.error} onRetry={overview.refresh} />
      ) : !o && overview.loading ? (
        <Loading what="集群概况" />
      ) : (
        o && (
          <Readings from={overview} source="同源派生投影 state@cursor(cluster_console).overview">
            <div className="flex flex-wrap border-b border-[var(--line)] py-2">
              <Reading label="在岗智能体" value={o.active_agents ?? '—'} note={`共 ${o.total_agents ?? '?'}`} />
              <Reading label="活动任务" value={o.active_tasks ?? '—'} note={`就绪 ${o.queued_tasks ?? '?'} · 失败 ${o.failed_tasks ?? '?'}`} />
              <Reading label="平均任务时长" value={o.avg_task_duration_ms != null ? `${Math.round(o.avg_task_duration_ms / 1000)}s` : '—'} />
              <Reading
                label="模型上游池"
                value={o.llm_pool ? (o.llm_pool.available ? '可用' : '不可用') : '无快照'}
                tone={o.llm_pool ? (o.llm_pool.available ? 'ok' : 'danger') : 'warn'}
                note={o.llm_pool ? `池 ${o.llm_pool.pool_size} · 不可用 ${o.llm_pool.unavailable_count}` : '写者没发布过快照'}
              />
              <Reading label="集群判词" value={o.cluster_health} tone={o.cluster_health === 'healthy' ? 'ok' : 'warn'} />
            </div>
          </Readings>
        )
      )}

      <section className="border-b border-[var(--line)]">
        <h2 className="px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">监管者</h2>
        {supervisor.error ? (
          <ReadError what="监管者状态" error={supervisor.error} onRetry={supervisor.refresh} />
        ) : s ? (
          <Readings from={supervisor} source="同源派生投影 cluster_console.supervisor_status">
            <div className="flex flex-wrap py-2">
              <Reading label="健康" value={s.healthy_agents} tone="ok" />
              <Reading label="失联" value={s.dead_agents} tone={s.dead_agents ? 'danger' : 'plain'} />
              <Reading label="可疑" value={s.suspect_agents} tone={s.suspect_agents ? 'warn' : 'plain'} />
              <Reading label="卡住" value={s.stuck_agents} tone={s.stuck_agents ? 'warn' : 'plain'} />
              <Reading label="待交接" value={s.pending_handoffs} />
              <Reading label="调度器" value={s.scheduler_paused ? '已暂停' : '运行中'} tone={s.scheduler_paused ? 'warn' : 'ok'} />
              <Reading label="巡检轮次" value={s.cycle} note={`上次派发计划 ${s.last_plan_emitted_at ? new Date(s.last_plan_emitted_at).toLocaleTimeString('zh-CN') : '从未'}`} />
            </div>
          </Readings>
        ) : (
          <Empty>读不到监管者状态。</Empty>
        )}
        {/* 「健全的占多少」是这一屏最要紧的一句话，而它散在七个格子里的前三格里：
            三格各是一个数，读者要自己把它们加起来才知道这一池子有几成是好的。 */}
        {/* 队列读数与上面那七格不是同一份快照：上面答「这一池人各怎样」，下面答
            「还有多少活在等、有几条掉进死信、最近一次扩充建议是何时为什么」。两者
            分开读，因为它们来自不同的事实源（状态快照 vs 事件缓存），合并会把
            「没有建议」和「巡检还没跑」说成同一件事——那是 `cycle` 这一格的用处。 */}
        {queue.data ? (
          <Readings
            from={queue}
            source="同源派生投影 cluster_console.supervisor_queue"
            caveat="扩充建议记的是最近一条事件，不是「现在负载高不高」；看它是一秒前还是十分钟前的，要读 decided_at。"
          >
            <div className="flex flex-wrap border-t border-[var(--line)] py-2">
              <Reading label="待交接" value={queue.data.pending_handoffs} />
              <Reading
                label="重试中"
                value={queue.data.retry_count}
                tone={queue.data.retry_count > 0 ? 'warn' : 'plain'}
              />
              <Reading
                label="死信"
                value={queue.data.dlq_count}
                tone={queue.data.dlq_count > 0 ? 'danger' : 'plain'}
              />
              <Reading
                label="就绪任务"
                value={queue.data.ready_tasks}
                note="等待被派发的分母"
              />
              <Reading
                label="扩充建议"
                value={queue.data.scale_recommendation ? `+${queue.data.scale_recommendation.recommended_agents}` : '无'}
                tone={queue.data.scale_recommendation ? 'warn' : 'plain'}
                note={
                  queue.data.scale_recommendation
                    ? `${queue.data.scale_recommendation.reason} · ${new Date(
                        queue.data.scale_recommendation.decided_at
                      ).toLocaleTimeString('zh-CN')}`
                    : queue.data.cycle === 0
                      ? '巡检还没跑过第一拍'
                      : '巡检跑过，这次没有越线'
                }
              />
              <Reading label="巡检轮次" value={queue.data.cycle} note="与上面那一格同一份缓存" />
            </div>
          </Readings>
        ) : queue.error ? (
          <ReadError what="监管者队列" error={queue.error} onRetry={queue.refresh} />
        ) : null}
        {s && (
          <div className="flex items-center gap-2 px-4 pb-2 text-[11px]">
            <Button tone={s.scheduler_paused ? 'accent' : 'plain'} onClick={() => void flipGate(!s.scheduler_paused)}>
              {s.scheduler_paused ? '恢复派发' : '暂停派发'}
            </Button>
            <span className="text-[var(--muted)]">
              闸门 {gate.error ? '读不到（上面那一格取自监管者状态）' : gate.data?.paused ? '合着' : '开着'}
              {gate.data ? ` · 读于 ${new Date(gate.data.timestamp).toLocaleTimeString('zh-CN')}` : ''}
              · POST /supervisor/gate/pause|resume
            </span>
          </div>
        )}
        {s && (
          <Strip
            label="这一池执行者各处在什么状态"
            note="数与上面那七格同一份快照（同源派生投影 cluster_console）；卡住的人仍在池子里，所以单独一段"
            segments={[
              { label: '健康', value: s.healthy_agents, tone: 'ok' },
              { label: '可疑', value: s.suspect_agents, tone: 'warn' },
              { label: '卡住', value: s.stuck_agents, tone: 'warn' },
              { label: '失联', value: s.dead_agents, tone: 'danger' },
            ]}
          />
        )}
      </section>

      <section className="border-b border-[var(--line)]">
        <h2 className="px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">工作负载</h2>
        {/* 这一节与交付页那张全量表并存，而且都不是多余的：这一节是一份**固定的
            产品清单**——产品要发的每个工作负载各占一行，少一行就是「平台少发了一个」；
            交付页那张表读的是集群实际有什么（含监控、kube-system、Job），那边少一行
            是「集群里没有它」。两张表回答的问题不同，混成一张就两个都答不了：
            全量表会让「少发了一个」淹没在几十行里，固定清单则答不出「集群里还有什么」。 */}
        <p className="px-4 pb-1 text-[10px] text-[var(--muted)]">
          固定产品清单：产品要发的每个工作负载各一行，少一行就是平台少发了一个。
          集群里实际有什么（监控、系统组件、Job）看交付页那张全量表——那边少一行是集群里没有它。
        </p>
        {components.error ? (
          <ReadError what="工作负载存活" error={components.error} onRetry={components.refresh} />
        ) : components.data ? (
          <Table
            columns={[
              { key: 'id', title: '工作负载', width: '220px', render: (c) => <span className="mono text-[11px]">{c.id}</span> },
              { key: 'status', title: '状态', width: '110px', render: (c) => <Status value={c.status} /> },
              { key: 'replicas', title: '副本', width: '110px', render: (c) => (
                <span className="mono text-[11px]">{c.ready_replicas ?? '?'} / {c.desired_replicas ?? '?'}</span>
              ) },
            ]}
            rows={components.data.components}
            rowKey={(c) => c.id}
          />
        ) : (
          <Loading what="工作负载存活" />
        )}
        {/* 副本这一列写成「3 / 3」时读不出差多少：差 1 个和差 3 个在表里一样长。按
            期望值归一画出来，缺得多长一眼看见；够不够仍是那两列数的判据。 */}
        {components.data && (
          <BarList
            label="每个工作负载起了几个副本"
            note="长度按各自的期望副本算成百分比（同源派生投影 cluster_console）；红的是没起够的；没报齐期望/就绪的行在表里写 ?，不画成 0"
            max={100}
            rows={components.data.components
              .filter(
                (c) =>
                  c.desired_replicas != null &&
                  c.desired_replicas > 0 &&
                  c.ready_replicas != null
              )
              .map((c) => {
                const want = c.desired_replicas as number;
                const have = c.ready_replicas as number;
                const short = have < want;
                return {
                  id: c.id,
                  label: c.id,
                  value: Math.round((have / want) * 100),
                  note: `${have} / ${want}`,
                  tone: short ? ('danger' as const) : undefined,
                };
              })}
          />
        )}
      </section>

      <section className="flex items-center gap-3 px-4 py-3 text-[11px] text-[var(--muted)]">
        <span>模型花销按会话、执行者与上游拆开在 Token 面，这一面不重复算一遍。</span>
        <Button onClick={() => setActivity('token')}>去 Token 面</Button>
      </section>
    </>
  );
}
