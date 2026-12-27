import { useCallback, type PointerEvent as ReactPointerEvent, type ReactNode } from 'react';
import { FileTree } from '@/files/FileTree';
import { SearchPanel } from '@/files/SearchPanel';
import { WorkspaceUsage } from '@/files/WorkspaceUsage';
import { useServices } from '@/shell/context';
import { Icon, type IconName } from '@/shell/icons';
import { SIDEBAR_DEFAULT_WIDTH, useShell, type ActivityId } from '@/shell/store';
import { useStreamStore } from '@/store/streamStore';
import { Moment } from '@/ui/primitives';
import { Note as NoteTip } from '@/ui/Note';

/**
 * 左栏：每一面的目录与现在正在发生的事。
 *
 * 它不重复编辑器里那些端点。同一份读数在两个地方各轮询一次，除了双倍流量，
 * 还会在某一刻给出两个不同的数——读者没法判断哪个是真的。这里只放已经由
 * 工作台共享的那几份（告警、收件箱、集群概况）与跳转。
 */
export function SideBar() {
  const activity = useShell((s) => s.activity);
  const visible = useShell((s) => s.sidebarVisible);
  const toggleSidebar = useShell((s) => s.toggleSidebar);
  const width = useShell((s) => s.sidebarWidth);
  const setWidth = useShell((s) => s.setSidebarWidth);

  /**
   * 拖右沿改宽。
   *
   * 位移按「按下时的宽度 + 指针移动了多少」算，而不是按「指针现在在哪儿」算：
   * 侧栏左边不是屏幕左边（还有一条活动栏），拿绝对坐标会让第一下跳动。
   * 指针移出侧栏之后事件还在 window 上，是因为拖拽一旦开始就该跟着指针走完，
   * 而不是在边界处断掉。
   */
  const startDrag = useCallback(
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      const fromX = event.clientX;
      const fromWidth = width;
      const previousCursor = document.body.style.cursor;
      const previousSelect = document.body.style.userSelect;
      document.body.style.cursor = 'col-resize';
      document.body.style.userSelect = 'none';

      const move = (e: PointerEvent) => setWidth(fromWidth + (e.clientX - fromX));
      const stop = () => {
        window.removeEventListener('pointermove', move);
        window.removeEventListener('pointerup', stop);
        document.body.style.cursor = previousCursor;
        document.body.style.userSelect = previousSelect;
      };
      window.addEventListener('pointermove', move);
      window.addEventListener('pointerup', stop);
    },
    [setWidth, width]
  );

  if (!visible) return null;

  return (
    <aside
      className="group/resizer relative flex h-full shrink-0 flex-col border-r border-[var(--line)] bg-[var(--ink-800)]"
      style={{ width }}
    >
      <header className="flex h-9 shrink-0 items-center border-b border-[var(--line)] px-3">
        <span className="text-[11px] uppercase tracking-[0.14em] text-[var(--muted)]">
          {TITLES[activity]}
        </span>
        <NoteTip
          as="button"
          type="button"
          onClick={toggleSidebar}
          text="收起侧栏（⌘B）"
          className="ml-auto text-[var(--muted)] transition-colors hover:text-[var(--paper)]"
        >
          <Icon name="sidebar" size={15} />
        </NoteTip>
      </header>
      <div className="min-h-0 flex-1 overflow-y-auto py-1">
        <ActivityPanel activity={activity} />
      </div>
      {/* 抓的是这条 6px 的窄带而不是一像素的边框：边框太细，按不中就等于没有。
          窄带压在侧栏右沿内侧，不占主区的宽度。 */}
      <NoteTip
        as="div"
        role="separator"
        aria-orientation="vertical"
        aria-label="拖拽调整侧栏宽度"
        onPointerDown={startDrag}
        onDoubleClick={() => setWidth(SIDEBAR_DEFAULT_WIDTH)}
        text="拖拽调整宽度，双击回到默认"
        className="absolute right-0 top-0 z-10 h-full w-[6px] cursor-col-resize transition-colors hover:bg-[var(--line-strong)] group-hover/resizer:bg-[var(--line)]"
        data-sidebar-resizer="true"
      />
    </aside>
  );
}

const TITLES: Record<ActivityId, string> = {
  search: '搜索',
  hooks: '钩子',
  plugins: '插件',
  workspaces: '工作区',
  'action-plan': '动作计划',
  datasets: '数据集',
  snapshots: '快照',
  wiki: '知识',
  workspace: '工作台',
  people: '员工',
  venues: '场地',
  files: '资源管理器',
  scm: '源代码管理',
  inbox: '收件箱',
  agents: '智能体',
  tasks: '任务',
  projects: '项目',
  flow: '流程',
  comms: '通信',
  alerts: '告警',
  progress: '进度',
  changes: '变更',
  capabilities: '能力',
  output: '产出',
  governance: '治理',
  observability: '观测',
  token: 'Token',
  keys: '密钥',
  resources: '资源',
  storage: '存储',
  eval: '评测',
  timeline: '时间轴',
  delivery: '构建与部署',
  audit: '审计',
  settings: '设置',
};

function Section({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  return (
    <section className="pb-2">
      <div className="flex items-center px-3 py-1.5">
        <h2 className="text-[10px] uppercase tracking-[0.14em] text-[var(--muted)]">{title}</h2>
        <div className="ml-auto flex items-center gap-1">{action}</div>
      </div>
      {children}
    </section>
  );
}

function Row({
  label,
  note,
  icon,
  onClick,
  tone,
}: {
  label: string;
  note?: ReactNode;
  icon?: IconName;
  onClick?: () => void;
  tone?: string;
}) {
  const body = (
    <>
      {icon && <Icon name={icon} size={13} className="mr-2 shrink-0 opacity-70" />}
      <span className="min-w-0 flex-1 truncate" style={tone ? { color: tone } : undefined}>
        {label}
      </span>
      {note && <span className="ml-2 shrink-0 text-[10px] text-[var(--muted)]">{note}</span>}
    </>
  );
  if (!onClick) {
    return <div className="flex items-center px-3 py-1 text-[12px] text-[var(--paper-dim)]">{body}</div>;
  }
  return (
    <button
      type="button"
      onClick={onClick}
      className="flex w-full items-center px-3 py-1 text-left text-[12px] text-[var(--paper-dim)] transition-colors hover:bg-[var(--ink-700)] hover:text-[var(--paper)]"
    >
      {body}
    </button>
  );
}

function Note({ children }: { children: ReactNode }) {
  return <p className="px-3 py-1 text-[11px] leading-relaxed text-[var(--muted)]">{children}</p>;
}

/** 到别的一面的跳转。每一面都有几条，「出事时下一步该看哪」。 */
function CrossLinks({ links }: { links: { id: ActivityId; label: string; note?: string }[] }) {
  const setActivity = useShell((s) => s.setActivity);
  return (
    <Section title="相关">
      {links.map((link) => (
        <Row
          key={link.id}
          label={link.label}
          note={link.note}
          icon="chevronRight"
          onClick={() => setActivity(link.id)}
        />
      ))}
    </Section>
  );
}

function ActivityPanel({ activity }: { activity: ActivityId }) {
  if (activity === 'files')
    return (
      <>
        <SearchPanel />
        <FileTree />
        <WorkspaceUsage />
      </>
    );
  const setActivity = useShell((s) => s.setActivity);
  const { alerts, notifications, overview } = useServices();
  const connectionStatus = useStreamStore((s) => s.connectionStatus);
  const activityRows = useStreamStore((s) => s.activity);

  switch (activity) {
    case 'people':
      return (
        <>
          <Section title="这一面怎么读">
            <Row label="名单" note="现在能被叫到的员工，来自注册表" />
            <Row label="状态" note="总线帧折出来的生命周期，不是轮询快照" />
            <Row label="会话说" note="话进它的收件箱，回答从同一条路回来" />
          </Section>
          <Note>
            这里不按活分人：场地是任务上的标签，不是长在身份上的职位。同一个员工明天做
            别的场地，仍是这一个人。
          </Note>
          <CrossLinks
            links={[
              { id: 'tasks', label: '任务', note: '谁在做哪件活' },
            ]}
          />
        </>
      );

    case 'venues':
      return (
        <>
          <Section title="每一栏只报三条">
            <Row label="待做" note="还没到终态的活有多少件" />
            <Row label="判据" note="最近一条到过终态的任务成没成" />
            <Row label="写回量" note="一天内交回的答案字节数" />
          </Section>
          <Note>
            场地不花 token，也不在花销榜上。花销按员工 id 记：谁花的记在谁头上，
            场地只是活上的一个标签。
          </Note>
          <CrossLinks
            links={[
              { id: 'tasks', label: '任务', note: '每条活都挂着场地与做它的人' },
              { id: 'people', label: '员工', note: '同一个人的对话框' },
            ]}
          />
        </>
      );

    case 'workspace':
      return (
        <>
          <Section title="实时流">
            <Row
              label={connectionStatus === 'open' ? '已连接' : connectionStatus}
              note={`最近 ${activityRows.length} 条事件`}
              tone={connectionStatus === 'open' ? 'var(--ok)' : 'var(--warn)'}
            />
            <Note>
              画布上画的是总线上真的来了什么。没连上时它本来就是空的——那不是「平台没干活」。
            </Note>
          </Section>
          <Section title="快捷入口">
            <Row
              label="收件箱"
              note={notifications.error ? '?' : String(notifications.unreadCount)}
              icon="inbox"
              onClick={() => setActivity('inbox')}
            />
            <Row
              label="告警"
              note={alerts.error ? '?' : String(alerts.alerts?.count ?? 0)}
              icon="alerts"
              onClick={() => setActivity('alerts')}
            />
            <Row label="任务队列" icon="tasks" onClick={() => setActivity('tasks')} />
            <Row label="员工名册" icon="agents" onClick={() => setActivity('people')} />
          </Section>
          <Section title="键盘">
            <Row label="命令面板" note="⌘K" />
            <Row label="收起/展开侧栏" note="⌘B" />
            <Row label="收起/展开面板" note="⌘J" />
          </Section>
        </>
      );

    case 'scm':
      return (
        <>
          <Section title="这一面怎么读">
            <Row label="已暂存" note="下一次提交会带走" />
            <Row label="未暂存" note="还没被选中" />
            <Row label="提交历史" note="只在这个工作区里" />
            <Note>
              历史只留在自己的工作区：没有远端，也没有推送。差异页的行号由服务端算，
              取用的那一行会先跟盘上的指纹对一次。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'files', label: '资源管理器', note: '改动落在哪个文件' },
              { id: 'changes', label: '变更', note: '平台自己的变更队列' },
            ]}
          />
        </>
      );

    case 'inbox': {
      const unread = notifications.items.filter((n) => !n.is_read);
      return (
        <>
          <Section title="读数">
            <Row label="未读" note={notifications.error ? '读不到' : String(notifications.unreadCount)} />
            <Row label="已收" note={String(notifications.items.length)} />
            {notifications.error && (
              <Note>
                这次没读到通知列表。空列表在这里不等于「没人发过」——它只说明清单没回来。
              </Note>
            )}
          </Section>
          <Section title="未读在前">
            {unread.length === 0 ? (
              <Note>没有未读通知。</Note>
            ) : (
              unread.slice(0, 8).map((n) => (
                <Row
                  key={n.id}
                  label={n.title}
                  note={<Moment iso={n.created_at} />}
                  onClick={() => setActivity('inbox')}
                />
              ))
            )}
          </Section>
        </>
      );
    }

    case 'alerts': {
      const list = alerts.alerts?.alerts ?? [];
      return (
        <>
          <Section title="读数">
            <Row
              label="正在 firing"
              note={alerts.error ? '读不到' : String(list.length)}
              tone={list.length > 0 ? 'var(--danger)' : undefined}
            />
            <Row
              label="未确认"
              note={String(list.filter((a) => !a.acknowledged_at).length)}
            />
            <Row
              label="耐久源"
              note={
                alerts.alerts
                  ? alerts.alerts.durable_alerts_read === null
                    ? '未接'
                    : alerts.alerts.durable_alerts_read
                      ? '已读到'
                      : '读失败'
                  : '—'
              }
              tone={
                alerts.alerts?.durable_alerts_read === false ? 'var(--warn)' : undefined
              }
            />
            {alerts.error && (
              <Note>告警读数没读到。列表短了不代表清掉了——它可能根本没读上来。</Note>
            )}
          </Section>
          <Section title="在 firing">
            {list.length === 0 ? (
              <Note>当前没有 firing 的告警。</Note>
            ) : (
              list.slice(0, 6).map((a) => (
                <Row
                  key={a.id}
                  label={a.message}
                  note={a.severity === 'critical' ? 'critical' : undefined}
                  tone={a.severity === 'critical' ? 'var(--danger)' : undefined}
                  onClick={() => setActivity('alerts')}
                />
              ))
            )}
          </Section>
        </>
      );
    }

    case 'projects':
      return (
        <>
          <Section title="四个视图读同一张图">
            <Row label="范围" note="按 parent_task_id 拼树；父在图外的行会被标出来" />
            <Row label="看板" note="六个状态各堆多少；上限没配就写没配" />
            <Row label="甘特" note="画的是实际起止；计划基线还没有出处" />
            <Row label="挣值" note="还没接入，接通前不给数字" />
          </Section>
          <Note>
            一个项目就是一个 goal 根连同它的后代。没有 event_id 的任务落在「未分组」这个具名桶里，
            不是被丢掉——丢掉会让所有项目加起来小于总数。
          </Note>
          <CrossLinks
            links={[
              { id: 'tasks', label: '任务', note: '逐条看状态与依赖' },
              { id: 'flow', label: '流程', note: '一次意图被拆成了哪几块' },
            ]}
          />
        </>
      );

    case 'tasks':
      return (
        <>
          <Section title="状态的读法">
            <Row label="ready" note="等执行者认领" />
            <Row label="running" note="正在执行" />
            <Row label="completed" note="有结局" />
            <Row label="failed" note="带错误收场" />
            <Note>
              停在上面的四个数之外的状态也会出现在列表里——过滤只筛服务端认的那几个词。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'people', label: '员工名册', note: '谁在领任务' },
              { id: 'changes', label: '变更队列', note: '任务产出了什么' },
            ]}
          />
        </>
      );

    // 「智能体」已经不是独立的一面：它与员工读同一份名单，合并进员工页的
    // 「名册」标签。旧链接落在这里时给的是员工面那份说明。
    case 'agents':
      return (
        <>
          <Section title="这一面怎么读">
            <Note>
              名单是「谁能被叫到」：每个条目带角色、能力、主机与最后一次心跳。心跳停在多久以前，
              比它现在写着什么更说明问题。
            </Note>
            <Row label="对话面板" icon="workspace" onClick={() => setActivity('workspace')} />
          </Section>
          <CrossLinks
            links={[
              { id: 'people', label: '员工名册', note: '同一批人，含离职' },
              { id: 'tasks', label: '任务', note: '谁在干什么' },
            ]}
          />
        </>
      );

    case 'changes':
      return (
        <>
          <Section title="两半">
            <Row label="台账" note="谁还欠一次判读" />
            <Row label="流水线队列" note="谁在等一次构建" />
            <Note>
              两半刻意不相加：一个数的是欠账，另一个数的是排队。加起来只会得到一个解释不了的总数。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'governance', label: '治理', note: '面的判词' },
              { id: 'observability', label: '观测', note: '部署有没有跟上' },
            ]}
          />
        </>
      );

    case 'capabilities':
      return (
        <>
          <Section title="这一面怎么读">
            <Row label="一件动作一行" note="能被点单的名字，不是装了几个插件" />
            <Row label="同名不同源" note="内建 / 插件 / MCP 各占一行" />
            <Row label="调用点" note="在＝按名字点单会真的跑；「只声明」点了落空" />
            <Row
              label="谁能点它"
              note="没有一个角色声明工具边界：每个角色都拿整张注册表，所以只在不设边界那一侧列名"
            />
            <Row label="要什么参数" note="schema 里声明的必填与总数；「清单没给」不是「不要参数」" />
            <Row label="跑在哪" note="进程内 / WASM 沙箱 / 远端执行器——它决定做砸了长什么样" />
            <Row label="点过几次" note="只数这一台进程，重启清零；「这一层没计数」不是 0" />
            <Row label="自报持有" note="名册里说自己会它的单位，空着就是没人这么自报" />
            <Row label="破折号" note="这一层没接上，或者这一拍读失败了" />
          </Section>
          <Note>
            来源那一层印的是条数还是破折号，决定这一屏能不能当结论读：破折号说的是缺哪一层，不是零项能力。
          </Note>
          <CrossLinks
            links={[
              { id: 'governance', label: '治理', note: '谁批准、按什么判据' },
              { id: 'people', label: '员工', note: '自报的人此刻在不在岗' },
            ]}
          />
        </>
      );

    case 'output':
      return (
        <>
          <Section title="这一面怎么读">
            <Row label="结束的活" note="这一窗走到 Completed 的任务，不是变更的结算数" />
            <Row label="带结果" note="其中交回了 result 的；减去它是「记账」" />
            <Row label="构建产物" note="本进程窗口里结局是 built 的跑次，重启清零" />
            <Row
              label="带提交落地的变更"
              note="变更账漏斗里落定带了提交的那一栏；按 UTC 天记账，不是提交条数"
            />
          </Section>
          <Note>
            完成不等于交付：一条完成但没有 result 的行只记了一次结束，明细里单独标出来。
            窗口按任务的 updated_at 划，边上可能多算进一条相邻窗口的活，不会漏。
          </Note>
          <CrossLinks
            links={[
              { id: 'changes', label: '变更', note: '过程：谁提了什么、走到哪一步' },
              { id: 'delivery', label: '构建与部署', note: '滚上去的是哪一版' },
            ]}
          />
        </>
      );

    case 'governance':
      return (
        <>
          <Section title="判词">
            <Row label="on_target" note="达标" tone="var(--ok)" />
            <Row label="红档" note="拦变更" tone="var(--danger)" />
            <Row label="黄档" note="报告不拦" tone="var(--warn)" />
            <Row label="没有实测" note="没读过" />
            <Note>
              所有者的「声明」与「实测」不一致时，表格里写的是实测那一侧，并标出这一格取自哪一侧。
            </Note>
          </Section>
          <CrossLinks links={[{ id: 'changes', label: '变更', note: '判词要求的落地' }]} />
        </>
      );

    case 'flow':
      return (
        <>
          <Section title="这一面怎么读">
            <Row label="意图" note="一个 goal 一行" />
            <Row label="被挡住" note="等前面的任务完成" />
            <Row label="就绪" note="没有依赖，等人认领" />
            <Row label="执行中" note="已经有人在做" />
            <Note>
              任务面是对象图（谁等谁），这一面是时间轴（停在哪一段）。评测与落地在各自的
              面上，不在这条线上。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'tasks', label: '任务', note: '依赖与归属的细节' },
              { id: 'people', label: '员工名册', note: '执行者自己的读数' },
            ]}
          />
        </>
      );

    case 'comms':
      return (
        <>
          <Section title="边的四种">
            <Row label="交接" note="跑完了，下游被放出来" tone="var(--paper-dim)" />
            <Row label="重试" note="失败，还会再跑一次" tone="var(--warn)" />
            <Row label="死信" note="失败，不再重试" tone="var(--danger)" />
            <Row label="重启" note="执行者被重启时手上有任务" />
            <Row label="智能体" note="交接/失败边记谁干的，重启边记谁被重启" />
            <Note>
              图在网关进程的内存里，重启即空。空图是「这个进程还没见过一次完成」，
              不是「没有过交接」。空转的执行者被重启不产生边，所以「重启」为 0 不是
              「没重启过」。智能体那一格标「现」的，是这条边没记执行者时退回任务行
              看到的归属——它答「现在归谁」，不是「当时谁干的」，点开能看到这一格的
              来路与边界。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'tasks', label: '任务', note: '依赖与结局的细节' },
              { id: 'flow', label: '流程', note: '停在哪一段' },
            ]}
          />
        </>
      );

    case 'token':
      return (
        <>
          <Section title="两个粒度">
            <Row label="柱" note="按窗口分行：什么时候烧的" />
            <Row label="表" note="按执行者合并：谁烧的" />
            <Row label="覆盖" note="折过的窗口才算" />
            <Row label="协议" note="缓存比只在同一协议内可比" />
            <Note>
              读的都是同一本折叠账，只是粒度不同：合计抹掉尖峰，逐窗口看不出总量。
              最近那一小时通常还没折，所以它不在「覆盖」里——那不是没花。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'settings', label: '设置', note: 'LLM 上游配在哪' },
              { id: 'observability', label: '观测', note: '模型池与后端健康' },
            ]}
          />
        </>
      );

    case 'resources':
      return (
        <>
          <Section title="这一面怎么读">
            <Row label="配额" note="准入前：申请会不会被拒" />
            <Row label="余量" note="调度时：还能不能再塞一个 Pod" />
            <Row label="账本" note="事后：盘上真的占了多少" />
            <Note>
              三段读的是同一个命名空间在不同时刻的账：配额在准入时决定，余量在调度时决定，
              账本事后才量得出来。混成一个「资源使用率」会让三种处置看起来一样。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'observability', label: '观测', note: '节点 / Pod 的逐层读数' },
              { id: 'delivery', label: '构建与部署', note: '谁在吃这些资源' },
            ]}
          />
        </>
      );

    case 'storage':
      return (
        <>
          <Section title="三层记忆">
            <Row label="原始来源" note="工具输出原样归档，不带字节列举" />
            <Row label="schema" note="从原始来源抽出来的结构" />
            <Row label="summary" note="压过一遍的摘要" />
            <Note>
              上面的计数从网关进程启动算起，重启归零；存着多少看下面的列表，那是盘上的。
              资源面看的是盘还剩多少空，这一面看的是盘里有什么。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'resources', label: '资源', note: '盘还有多少空' },
              { id: 'observability', label: '观测', note: '归档循环在不在跑' },
            ]}
          />
        </>
      );

    case 'eval':
      return (
        <>
          <Section title="两列">
            <Row label="数据集" note="数据目录里的输入文件" />
            <Row label="报告" note="跑完落盘的结论" />
            <Note>
              空列表说的是这个目录里没有，不是平台没跑过。只有「跑一次」是写，其余都是读；
              报告存下来才会有下一次可比的基线。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'changes', label: '变更', note: '这次改动凭什么进集群' },
              { id: 'storage', label: '存储', note: '数据目录里还有什么' },
            ]}
          />
        </>
      );

    case 'timeline':
      return (
        <>
          <Section title="这一面怎么读">
            <Row label="轨迹" note="一次执行落盘的一份" />
            <Row label="拖动" note="拖到哪一帧就是那时的样子" />
            <Note>
              这里拖的是真的记下来的帧，不是动画重演；没有补帧。刷新不丢——它来自采集器的
              存储，不是这台浏览器收到的流。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'people', label: '员工名册', note: '现在谁在跑' },
              { id: 'tasks', label: '任务', note: '这件事的结局' },
            ]}
          />
        </>
      );

    case 'delivery':
      return (
        <>
          <Section title="这一面怎么读">
            <Row label="版本" note="Deployment 的 revision 注解" />
            <Row label="就绪 / 目标" note="滚动还没走完时会差一截" />
            <Row label="条件" note="Progressing=False 是卡住" />
            <Row label="构建跑次" note="一次构建一行，同一变更重试就有多行" />
            <Row label="结局" note="built / failed / stalled / unstarted" />
            <Note>
              上半页读 apiserver：谁在跑第几版。下半页读演进进程：这轮构建过什么、每条
              怎么结束的。下半页的窗口在演进进程内存里，重启清零，所以它回答的是「这一
              轮」，不是历史；进程没挂读数时那一格写「没人报」，不写 0——两件事要做的事
              相反。
            </Note>
          </Section>
          <CrossLinks
            links={[
              { id: 'changes', label: '变更', note: '这些版本由哪些改动推上来' },
              { id: 'observability', label: '观测', note: '跑起来的副本健康' },
            ]}
          />
        </>
      );

    case 'observability':
      return (
        <>
          <Section title="集群">
            <Row
              label={overview.data ? `判词 ${overview.data.cluster_health}` : overview.error ? '读不到' : '读取中'}
              tone={
                overview.data?.cluster_health === 'healthy'
                  ? 'var(--ok)'
                  : overview.data
                    ? 'var(--warn)'
                    : undefined
              }
            />
            <Row label="在岗智能体" note={String(overview.data?.active_agents ?? '—')} />
            <Row label="活动任务" note={String(overview.data?.active_tasks ?? '—')} />
            {overview.error && <Note>集群概况读不到。下面各格可能仍有读数，它们各自独立。</Note>}
          </Section>
          <CrossLinks
            links={[
              { id: 'alerts', label: '告警', note: '健康判词的来源' },
              { id: 'tasks', label: '任务', note: '任务面的全量' },
            ]}
          />
        </>
      );

    case 'audit':
      return (
        <>
          <Section title="这一页有什么">
            <Row label="留档事件" note="只追加，读不写" />
            <Row label="过滤" note="触发类型 / 智能体 / 时间窗" />
            <Row label="展开" note="点内容那一格看整段" />
          </Section>
          <Note>
            审计只覆盖 hook 事件：没有事件不等于没有动作，只是那一种动作不进这张表。
          </Note>
          <CrossLinks
            links={[
              { id: 'observability', label: '观测', note: '现在的读数' },
              { id: 'governance', label: '治理', note: '判据与放行' },
            ]}
          />
        </>
      );

    case 'settings':
      return (
        <>
          <Section title="这一页有什么">
            <Row label="模型" note="上游配置与连通探测" />
            <Row label="额度与用量" note="按账号的剩余额度；按执行者的花销在观测页" />
            <Row label="评估集" note="可跑的评估用例" />
            <Row label="界面" note="侧栏与面板的开关" />
          </Section>
          <Note>
            模型配置保存时会在服务端做双协议探测；失败会如实写回来，不会假装存好了。
          </Note>
        </>
      );
  }
}
