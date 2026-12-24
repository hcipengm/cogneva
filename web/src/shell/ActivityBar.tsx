import { useEffect, useMemo, useState, type DragEvent as ReactDragEvent } from 'react';
import { useServices } from '@/shell/context';
import { Icon, type IconName } from '@/shell/icons';
import { mergeActivityOrder, moveActivity, useShell, type ActivityId } from '@/shell/store';
import { Note } from '@/ui/Note';

/**
 * 最左侧的一条：每一格是一面。
 *
 * 这里声明的顺序是**默认顺序**，按「出事时先看谁」排，不按字母也不按重要度：
 * 工作台是常态，收件箱与告警是有人找你，任务与变更是流水线在跑，治理与观测是
 * 回头看。读者拖过之后，他自己的先后存在 store 里，叠在这份名单上——名单是全集
 * （决定谁存在），拖出来的先后只决定谁在前。
 */
const ITEMS: { id: ActivityId; label: string; icon: IconName }[] = [
  { id: 'workspace', label: '工作台', icon: 'workspace' },
  { id: 'people', label: '员工', icon: 'agents' },
  { id: 'venues', label: '场地', icon: 'workspace' },
  { id: 'files', label: '文件', icon: 'folder' },
  { id: 'scm', label: '源代码管理', icon: 'scm' },
  { id: 'inbox', label: '收件箱', icon: 'inbox' },
  { id: 'alerts', label: '告警', icon: 'alerts' },
  { id: 'tasks', label: '任务', icon: 'tasks' },
  { id: 'projects', label: '项目', icon: 'projects' },
  { id: 'flow', label: '流程', icon: 'flow' },
  { id: 'comms', label: '通信', icon: 'comms' },
  { id: 'progress', label: '进度', icon: 'platform' },
  { id: 'changes', label: '变更', icon: 'changes' },
  // 产出独立一面，不挂在变更上：变更记的是过程，产出记的是离开系统的结果，
  // 一条变更可以走完全程而什么都没交出来。
  { id: 'output', label: '产出', icon: 'output' },
  // 能力挨着治理：工作台那格点进来就是这里，而从这一面读到的是「会什么」，
  // 不是「谁批准」——两件事在名单上摆在一起，但不相邻的两格会被当成同一件事。
  { id: 'capabilities', label: '能力', icon: 'capabilities' },
  { id: 'governance', label: '治理', icon: 'governance' },
  { id: 'observability', label: '观测', icon: 'observability' },
  { id: 'token', label: 'Token', icon: 'token' },
  { id: 'keys', label: '密钥', icon: 'governance' },
  { id: 'resources', label: '资源', icon: 'resources' },
  { id: 'storage', label: '存储', icon: 'storage' },
  { id: 'hooks', label: '钩子', icon: 'governance' },
  { id: 'plugins', label: '插件', icon: 'capabilities' },
  { id: 'workspaces', label: '工作区', icon: 'projects' },
  { id: 'action-plan', label: '动作计划', icon: 'flow' },
  { id: 'datasets', label: '数据集', icon: 'eval' },
  { id: 'snapshots', label: '快照', icon: 'storage' },
  { id: 'wiki', label: '知识', icon: 'wiki' },
  { id: 'eval', label: '评测', icon: 'eval' },
  { id: 'timeline', label: '时间轴', icon: 'timeline' },
  { id: 'delivery', label: '构建与部署', icon: 'delivery' },
  { id: 'audit', label: '审计', icon: 'audit' },
];

export function ActivityBar() {
  const activity = useShell((s) => s.activity);
  const setActivity = useShell((s) => s.setActivity);
  const savedOrder = useShell((s) => s.activityOrder);
  const setActivityOrder = useShell((s) => s.setActivityOrder);
  const { alerts, notifications, signOut, username, navigation } = useServices();
  const [dragging, setDragging] = useState<ActivityId | null>(null);

  // 服务端按角色与 workspace 声明的可用面；还没读到时不裁（一次读取失败不该
  // 把导航清空成零项）。
  const allowed = useMemo(
    () =>
      navigation.data
        ? new Set(navigation.data.surfaces.map((surface) => surface.id))
        : null,
    [navigation.data]
  );

  // 客户工作台不该停在运营面：清单到达或变化后，当前面不在清单里就落回工作台。
  useEffect(() => {
    if (allowed && !allowed.has(activity)) setActivity('workspace');
  }, [allowed, activity, setActivity]);

  // 拖出来的先后叠在声明名单上：名单里新加的一面会出现在末尾，删掉的那一格不会
  // 因为读者三周前拖过一次就留在屏幕上。
  const items = useMemo(() => {
    const order = mergeActivityOrder(
      savedOrder,
      ITEMS.map((item) => item.id)
    );
    const byId = new Map(ITEMS.map((item) => [item.id, item]));
    return order
      .map((id) => byId.get(id))
      .filter((item): item is (typeof ITEMS)[number] => Boolean(item))
      .filter((item) => !allowed || allowed.has(item.id));
  }, [savedOrder, allowed]);

  const firing = alerts.alerts?.count ?? 0;
  const unread = notifications.unreadCount;

  const badge = (id: ActivityId): string | null => {
    if (id === 'alerts') {
      if (alerts.error) return '?';
      return firing > 0 ? (firing > 99 ? '99+' : String(firing)) : null;
    }
    if (id === 'inbox') {
      if (notifications.error) return '?';
      return unread > 0 ? (unread > 99 ? '99+' : String(unread)) : null;
    }
    return null;
  };

  return (
    <nav
      aria-label="活动栏"
      className="flex h-full w-[104px] shrink-0 flex-col overflow-y-auto border-r border-[var(--line)] bg-[var(--ink-800)] py-1"
    >
      {items.map((item) => {
        const active = activity === item.id;
        const mark = badge(item.id);
        return (
          <Note
            as="button"
            key={item.id}
            type="button"
            onClick={() => setActivity(item.id)}
            text={item.label}
            aria-current={active ? 'page' : undefined}
            // 拖拽换序：按下哪一格、落在哪一格前面，就是这一格新的位置。用原生
            // 拖拽而不是自己接指针：它自带「正在拖什么」的指针样式与取消语义。
            draggable
            onDragStart={(event: ReactDragEvent) => {
              setDragging(item.id);
              event.dataTransfer?.setData('text/plain', item.id);
            }}
            onDragOver={(event: ReactDragEvent) => {
              // 不 preventDefault 就没有「可以放」的信号，drop 也不会来。
              if (!dragging || dragging === item.id) return;
              event.preventDefault();
            }}
            onDrop={(event: ReactDragEvent) => {
              event.preventDefault();
              if (dragging && dragging !== item.id) {
                const order = mergeActivityOrder(
                  savedOrder,
                  ITEMS.map((entry) => entry.id)
                );
                setActivityOrder(moveActivity(order, dragging, item.id));
              }
              setDragging(null);
            }}
            onDragEnd={() => setDragging(null)}
            className={`relative flex h-9 w-full shrink-0 items-center gap-2 pl-3 pr-2 text-left transition-colors ${
              dragging === item.id ? 'opacity-40' : ''
            }`}
            style={{ color: active ? 'var(--paper)' : 'var(--muted)' }}
          >
            {active && (
              <span
                className="absolute inset-y-1.5 left-0 w-[2px]"
                style={{ background: 'var(--brass)' }}
              />
            )}
            <Icon name={item.icon} size={16} />
            {/* 名字写出来，不藏在悬停提示里：图标只有形状，新读者认不出哪一格是
                「员工」、哪一格是「场地」，认不出就等于这一面不存在。 */}
            <span className="min-w-0 flex-1 truncate text-[11px]">{item.label}</span>
            {mark && (
              <span
                className="mono min-w-[15px] shrink-0 px-[3px] text-center text-[9px] leading-[14px]"
                style={{
                  background: mark === '?' ? 'var(--warn)' : 'var(--danger)',
                  color: 'var(--ink-1000)',
                }}
              >
                {mark}
              </span>
            )}
          </Note>
        );
      })}

      <div className="mt-auto flex flex-col">
        <Note
          as="button"
          type="button"
          onClick={() => setActivity('settings')}
          text="设置"
          aria-current={activity === 'settings' ? 'page' : undefined}
          className="relative flex h-9 w-full items-center gap-2 pl-3 pr-2 text-left transition-colors"
          style={{ color: activity === 'settings' ? 'var(--paper)' : 'var(--muted)' }}
        >
          {activity === 'settings' && (
            <span className="absolute inset-y-1.5 left-0 w-[2px]" style={{ background: 'var(--brass)' }} />
          )}
          <Icon name="settings" size={16} />
          <span className="min-w-0 flex-1 truncate text-[11px]">设置</span>
        </Note>
        <Note
          as="button"
          type="button"
          onClick={signOut}
          text={username ? `退出（${username}）` : '退出登录'}
          className="flex h-9 w-full items-center gap-2 pl-3 pr-2 text-left text-[var(--muted)] transition-colors hover:text-[var(--danger)]"
        >
          <Icon name="signout" size={16} />
          <span className="min-w-0 flex-1 truncate text-[11px]">退出</span>
        </Note>
      </div>
    </nav>
  );
}
