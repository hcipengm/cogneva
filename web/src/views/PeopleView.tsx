// 画面：员工名册与每位员工的当前状态、对话入口以卡片/徽标呈现，不是一张表。
import { useCallback, useEffect, useMemo, useState } from 'react';
import { hireEmployee, type AgentSummary, type PersonSummary } from '@/api/client';
import { ConversationPane } from '@/conversation/ConversationPane';
import { useAgentsStore } from '@/store/agentsStore';
import { useChatStore } from '@/store/chatStore';
import { useKindTickedRefresh } from '@/hooks/useStreamDrivenRefresh';
import { resourceKey } from '@/store/frameTick';
import { useServices } from '@/shell/context';
import { EmployeeRoster } from '@/views/AgentsView';
import { EmployeeAvatar } from '@/components/EmployeeAvatar';
import { Button, Empty, Loading, ReadError, ViewFrame } from '@/ui/primitives';
import { Note } from '@/ui/Note';
import { USE_MOCK } from '@/runtime';

/**
 * 人这一维：名册上的每一位数字员工，和他们自己的对话框。
 *
 * 名单读注册表，状态读名册；说话走同一段按员工 id 绑定的会话。会话 id 由后端
 * 的 `agent:<员工 id>` 约定派生，已说过话的人沿用名册上记着的那个 session_id，
 * 这样刷新之后接着说的还是同一段。
 *
 * 左侧默认只看在岗、可对话的员工；休息中与离职的人留在另外两个筛法里，搜索可
 * 按工号、姓名、身份与会话 id 找人。任务临时起的执行者没有对话，不应混进员工
 * 列表里——它们仍在「名册」标签里可见。
 */

const SELECTED_KEY = 'cogneva.people.selectedAgent';
const LIST_PAGE = 80;

type Status = 'active' | 'rest' | 'retired';

interface ChatTarget {
  person: PersonSummary;
  agent: AgentSummary | null;
  sessionId: string;
  chatReady: boolean;
  lastSeen: number;
}

const sessionFor = (agentId: string) => `agent:${agentId}`;

function statusOf(person: PersonSummary): Status {
  if (person.retired) return 'retired';
  return person.live ? 'active' : 'rest';
}

function statusLabel(status: Status): string {
  switch (status) {
    case 'active':
      return '在岗';
    case 'rest':
      return '休息中';
    case 'retired':
      return '离职';
  }
}

function statusColor(status: Status): string {
  switch (status) {
    case 'active':
      return 'var(--ok)';
    case 'rest':
      return 'var(--muted)';
    case 'retired':
      return 'var(--paper-dim)';
  }
}

function readSelected(): string | null {
  try {
    return window.localStorage.getItem(SELECTED_KEY);
  } catch {
    return null;
  }
}

/** 老网关不返回 `people` 时，按身份字段把座位收成人，行为与名册接口一致。 */
function peopleFromAgents(agents: AgentSummary[]): PersonSummary[] {
  const groups = new Map<string, PersonSummary>();
  for (const agent of agents) {
    const personId = agent.person_id;
    if (!personId) continue;
    const found = groups.get(personId);
    if (found) {
      found.live = found.live || agent.live !== false;
      found.retired = found.retired && agent.retired === true;
      if (!found.roles.includes(agent.role)) found.roles.push(agent.role);
      if (!found.agent_ids.includes(agent.agent_id)) found.agent_ids.push(agent.agent_id);
      found.number ??= agent.number ?? null;
      continue;
    }
    groups.set(personId, {
      person_id: personId,
      display_name: agent.display_name,
      number: agent.number ?? null,
      live: agent.live !== false,
      retired: agent.retired === true,
      roles: [agent.role],
      agent_ids: [agent.agent_id],
    });
  }
  return [...groups.values()];
}

function buildTargets(agents: AgentSummary[], people: PersonSummary[]): ChatTarget[] {
  const byId = new Map(agents.map((agent) => [agent.agent_id, agent]));
  return people.flatMap((person) => {
    const personId = person.person_id;
    if (!personId) return [];
    const rows = person.agent_ids
      .map((id) => byId.get(id))
      .filter((agent): agent is AgentSummary => Boolean(agent));
    // 名册里同一个人可能同时占着座位、旧会话与员工地址。优先沿用已有会话，
    // 其次才挑员工地址；没有会话时不能随便拿一个任务座位去开新对话。
    const sessionRow =
      rows.find((agent) => agent.live !== false && Boolean(agent.session_id?.trim())) ??
      rows.find((agent) => Boolean(agent.session_id?.trim()));
    const employeeRow = rows.find((agent) => agent.role === 'employee');
    const primary = sessionRow ?? employeeRow ?? rows[0] ?? null;
    const hasSession = Boolean(sessionRow);
    const isEmployee = rows.some((agent) => agent.role === 'employee');
    const chatReady = hasSession || (isEmployee && !person.retired);
    const sessionId =
      primary?.session_id?.trim() || (primary ? sessionFor(primary.agent_id) : '');
    const lastSeen = rows.reduce((latest, agent) => {
      const at = Date.parse(agent.last_heartbeat);
      return Number.isFinite(at) && at > latest ? at : latest;
    }, 0);
    return [{ person, agent: primary, sessionId, chatReady, lastSeen }];
  });
}

function matchesQuery(target: ChatTarget, query: string): boolean {
  if (!query) return true;
  const { person, agent } = target;
  const haystack = [
    person.display_name,
    person.person_id,
    person.number,
    ...person.roles,
    ...person.agent_ids,
    agent?.agent_id,
    agent?.session_id,
    agent?.workspace_id,
    agent?.platform,
  ]
    .filter(Boolean)
    .join(' ')
    .toLowerCase();
  return haystack.includes(query);
}

function ChatLane({ target }: { target: ChatTarget }) {
  const { clientRef } = useServices();
  const openSession = useChatStore((state) => state.openSession);
  const session = useChatStore((state) => state.sessions[target.sessionId]);
  const status = statusOf(target.person);

  useEffect(() => {
    openSession(target.sessionId);
  }, [openSession, target.sessionId]);

  return (
    <section
      className="flex min-h-0 min-w-0 flex-1 flex-col"
      aria-label={`与 ${target.person.display_name} 对话`}
    >
      <div className="flex shrink-0 flex-wrap items-center gap-2 border-b border-[var(--line)] px-4 py-2 text-[11px]">
        <EmployeeAvatar
          employeeId={target.person.number ?? target.person.person_id ?? target.person.display_name}
          name={target.person.display_name}
          size={24}
        />
        <span className="text-[12px] text-[var(--paper)]">{target.person.display_name}</span>
        <span style={{ color: statusColor(status) }}>{statusLabel(status)}</span>
        {!session && <span className="text-[var(--muted)]">正在打开会话…</span>}
        <Note
          className="mono ml-auto max-w-[42%] truncate text-[10px] text-[var(--muted)]"
          text={`这一段对话的会话 id：${target.sessionId}`}
        >
          {target.sessionId}
        </Note>
      </div>
      <ConversationPane
        key={target.sessionId}
        sessionId={target.sessionId}
        name={target.person.display_name}
        active
        onFocus={() => {}}
        onClose={() => {}}
        closable={false}
        historyEnabled={!USE_MOCK}
        clientRef={clientRef}
      />
    </section>
  );
}

export function PeopleView() {
  const { clientRef } = useServices();
  const rosterPage = useAgentsStore((state) => state.page);
  const agents = rosterPage?.agents ?? [];
  const agentsError = useAgentsStore((state) => state.error);
  const agentsLoaded = rosterPage !== null;

  const [tab, setTab] = useState<'talk' | 'roster'>('talk');
  const [status, setStatus] = useState<Status>('active');
  const [query, setQuery] = useState('');
  const [listLimit, setListLimit] = useState(LIST_PAGE);
  const [selectedId, setSelectedId] = useState<string | null>(readSelected);
  const [pendingSelect, setPendingSelect] = useState<string | null>(null);
  const [hiring, setHiring] = useState(false);
  const [hireError, setHireError] = useState<string | null>(null);

  const refreshAgents = useCallback(() => {
    clientRef.current?.requestProjection('agents');
  }, [clientRef]);

  useEffect(() => {
    refreshAgents();
    const timer = window.setInterval(refreshAgents, 15_000);
    return () => window.clearInterval(timer);
  }, [refreshAgents]);

  useKindTickedRefresh(['agents', resourceKey('agents')], refreshAgents);

  useEffect(() => {
    try {
      if (selectedId) window.localStorage.setItem(SELECTED_KEY, selectedId);
      else window.localStorage.removeItem(SELECTED_KEY);
    } catch {
      // 隐私模式下面 localStorage 会抛；这一屏仍然能选人。
    }
  }, [selectedId]);

  useEffect(() => {
    if (!pendingSelect) return;
    const timer = window.setTimeout(() => setPendingSelect(null), 5_000);
    return () => window.clearTimeout(timer);
  }, [pendingSelect]);

  const people = useMemo<PersonSummary[]>(
    () => rosterPage?.people ?? peopleFromAgents(agents),
    [agents, rosterPage?.people]
  );
  const allTargets = useMemo(() => buildTargets(agents, people), [agents, people]);
  // 只把真正可对话的人放进这一列：平台员工，或已经有会话记录的人。任务临时
  // 派生的 planner / generator 等执行者没有自己的对话框，留在名册里看。
  const chatTargets = useMemo(
    () => allTargets.filter((target) => target.chatReady),
    [allTargets]
  );
  const counts = useMemo(() => {
    const result: Record<Status, number> = { active: 0, rest: 0, retired: 0 };
    for (const target of chatTargets) result[statusOf(target.person)] += 1;
    return result;
  }, [chatTargets]);

  const normalizedQuery = query.trim().toLowerCase();
  const visibleTargets = useMemo(
    () =>
      chatTargets
        .filter((target) => statusOf(target.person) === status)
        .filter((target) => matchesQuery(target, normalizedQuery))
        .sort((a, b) => {
          if (a.person.live !== b.person.live) return a.person.live ? -1 : 1;
          if (a.lastSeen !== b.lastSeen) return b.lastSeen - a.lastSeen;
          return a.person.display_name.localeCompare(b.person.display_name, 'zh-CN');
        }),
    [chatTargets, normalizedQuery, status]
  );

  const selectedTarget =
    allTargets.find((target) => target.person.person_id === selectedId) ?? null;
  const selectedExists = selectedTarget !== null;
  const selectedVisible =
    selectedTarget !== null &&
    visibleTargets.some((target) => target.person.person_id === selectedTarget.person.person_id);

  useEffect(() => {
    if (!agentsLoaded) return;
    if (pendingSelect && selectedId === pendingSelect) {
      if (selectedExists) setPendingSelect(null);
      return;
    }
    if (selectedVisible) return;
    const first = visibleTargets[0] ?? null;
    setSelectedId(first?.person.person_id ?? null);
  }, [
    agentsLoaded,
    pendingSelect,
    selectedExists,
    selectedVisible,
    selectedId,
    visibleTargets,
  ]);

  useEffect(() => {
    setListLimit(LIST_PAGE);
  }, [normalizedQuery, status]);

  const listedTargets = useMemo(() => {
    const head = visibleTargets.slice(0, listLimit);
    if (
      selectedTarget &&
      visibleTargets.some(
        (target) => target.person.person_id === selectedTarget.person.person_id
      ) &&
      !head.some((target) => target.person.person_id === selectedTarget.person.person_id)
    ) {
      return [selectedTarget, ...head];
    }
    return head;
  }, [listLimit, selectedTarget, visibleTargets]);

  const pickFromRoster = (agentId: string) => {
    const target = allTargets.find(
      (candidate) =>
        candidate.agent?.agent_id === agentId ||
        candidate.person.person_id === agentId ||
        candidate.person.agent_ids.includes(agentId)
    );
    if (!target) return;
    setSelectedId(target.person.person_id);
    setStatus(statusOf(target.person));
    setQuery('');
    setTab('talk');
  };

  const hire = async () => {
    setHiring(true);
    setHireError(null);
    try {
      const created = await hireEmployee();
      setPendingSelect(created.agent_id);
      setSelectedId(created.agent_id);
      setStatus('active');
      setQuery('');
      setTab('talk');
      refreshAgents();
    } catch (error) {
      setHireError(error instanceof Error ? error.message : String(error));
    } finally {
      setHiring(false);
    }
  };

  const liveCount = counts.active;
  const restCount = counts.rest;
  const meta = `${liveCount} 位在岗${restCount > 0 ? ` · ${restCount} 位休息中` : ''} · 名单按 15 秒重读`;

  return (
    <ViewFrame
      title="员工"
      meta={meta}
      actions={
        <>
          <Button onClick={hire} disabled={hiring} tone="accent">
            {hiring ? '招人中…' : '招一个员工'}
          </Button>
          <Button onClick={refreshAgents}>重读名单</Button>
        </>
      }
    >
      {hireError && (
        <div className="mx-3 mb-1 border border-[var(--danger)]/40 px-2 py-1 text-[11px]" style={{ color: 'var(--danger)' }}>
          没招成：{hireError}
        </div>
      )}
      <div className="flex shrink-0 items-center gap-1 border-b border-[var(--line)] px-3 py-1">
        {(
          [
            { id: 'talk', label: '对话' },
            { id: 'roster', label: '名册' },
          ] as const
        ).map((item) => (
          <button
            key={item.id}
            type="button"
            onClick={() => setTab(item.id)}
            aria-pressed={tab === item.id}
            className={`px-2 py-0.5 text-[11px] transition-colors ${
              tab === item.id
                ? 'border-b-2 border-[var(--brass)] text-[var(--paper)]'
                : 'text-[var(--muted)] hover:text-[var(--paper)]'
            }`}
          >
            {item.label}
          </button>
        ))}
      </div>

      {tab === 'roster' ? (
        <EmployeeRoster onPick={pickFromRoster} />
      ) : agentsError ? (
        <ReadError what="员工名单" error={agentsError} onRetry={refreshAgents} />
      ) : !agentsLoaded ? (
        <Loading what="员工名单" />
      ) : (
        <div className="flex h-full min-h-0">
          <aside className="flex w-80 shrink-0 flex-col border-r border-[var(--line)]">
            <div className="shrink-0 border-b border-[var(--line)] p-2">
              <input
                type="search"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                placeholder="搜工号、姓名、员工 id 或会话 id"
                aria-label="搜索员工"
                className="w-full border border-[var(--line)] bg-[var(--ink-900)] px-2 py-1 text-[12px] outline-none focus:border-[var(--brass)]"
              />
              <div className="mt-2 flex items-center" role="tablist" aria-label="员工状态">
                {(
                  [
                    { id: 'active', label: '在岗' },
                    { id: 'rest', label: '休息中' },
                    { id: 'retired', label: '离职' },
                  ] as const
                ).map((item) => (
                  <button
                    key={item.id}
                    type="button"
                    role="tab"
                    aria-selected={status === item.id}
                    onClick={() => setStatus(item.id)}
                    className={`flex-1 border-b-2 px-1 py-1 text-[11px] transition-colors ${
                      status === item.id
                        ? 'border-[var(--brass)] text-[var(--paper)]'
                        : 'border-transparent text-[var(--muted)] hover:text-[var(--paper)]'
                    }`}
                  >
                    {item.label} {counts[item.id]}
                  </button>
                ))}
              </div>
              {rosterPage?.seats_without_a_person ? (
                <p className="mt-1 text-[10px] text-[var(--muted)]">
                  另有 {rosterPage.seats_without_a_person} 个任务座位，不是员工；在「名册」里查看。
                </p>
              ) : null}
            </div>

            <div className="min-h-0 flex-1 overflow-y-auto p-2">
              {listedTargets.length === 0 ? (
                <Empty>
                  {normalizedQuery
                    ? `「${query.trim()}」没有匹配${statusLabel(status)}员工。`
                    : `${statusLabel(status)}没有可对话的员工。`}
                </Empty>
              ) : (
                listedTargets.map((target) => {
                  const person = target.person;
                  const personStatus = statusOf(person);
                  const active = selectedId === person.person_id;
                  return (
                    <button
                      key={person.person_id}
                      type="button"
                      onClick={() => setSelectedId(person.person_id)}
                      aria-current={active ? 'true' : undefined}
                      className={`mb-1 flex w-full items-center gap-2 px-2 py-1.5 text-left transition-colors ${
                        active
                          ? 'bg-[var(--ink-700)] text-[var(--paper)]'
                          : 'text-[var(--paper-dim)] hover:bg-[var(--ink-800)]'
                      }`}
                    >
                      <EmployeeAvatar
                        employeeId={person.number ?? person.person_id ?? person.display_name}
                        name={person.display_name}
                        size={28}
                      />
                      <span className="min-w-0 flex-1">
                        <span className="flex items-baseline justify-between gap-2">
                          <span className="truncate text-[12px]">{person.display_name}</span>
                          <span
                            className="shrink-0 text-[10px]"
                            style={{ color: statusColor(personStatus) }}
                          >
                            {statusLabel(personStatus)}
                          </span>
                        </span>
                        <span className="mt-0.5 flex items-center gap-2 text-[10px] text-[var(--muted)]">
                          <span className="mono truncate">{person.person_id}</span>
                          {target.agent?.session_id && (
                            <Note
                              className="shrink-0 text-[10px]"
                              text={`已绑定会话 ${target.agent.session_id}`}
                            >
                              有会话
                            </Note>
                          )}
                        </span>
                      </span>
                    </button>
                  );
                })
              )}
              {visibleTargets.length > listedTargets.length && (
                <div className="pt-1 text-center">
                  <Button onClick={() => setListLimit((current) => current + LIST_PAGE)}>
                    再显示 {Math.min(LIST_PAGE, visibleTargets.length - listedTargets.length)} 位
                  </Button>
                </div>
              )}
            </div>
          </aside>

          {selectedTarget?.chatReady ? (
            <ChatLane target={selectedTarget} />
          ) : selectedTarget ? (
            <section className="flex min-h-0 flex-1 flex-col items-center justify-center gap-2 p-6 text-center">
              <p className="text-[13px] text-[var(--paper)]">{selectedTarget.person.display_name}</p>
              <p className="max-w-[44ch] text-[11px] leading-5 text-[var(--muted)]">
                这是任务执行者，名下还没有可以直接说话的会话。请在「名册」里选择数字员工，或回到左侧的对话列表。
              </p>
              <Button
                onClick={() => {
                  setSelectedId(chatTargets[0]?.person.person_id ?? null);
                  setTab('talk');
                }}
              >
                选一位可对话员工
              </Button>
            </section>
          ) : pendingSelect ? (
            <Loading what="新员工进名册" />
          ) : (
            <Empty>
              {chatTargets.length === 0
                ? '此刻没有可对话的员工。点右上角「招一个员工」，或到「名册」查看全部。'
                : '从左侧选一位员工开始说话。'}
            </Empty>
          )}
        </div>
      )}
    </ViewFrame>
  );
}
