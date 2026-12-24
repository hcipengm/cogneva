import { useEffect } from 'react';
import { useServices } from '@/shell/context';
import { ExplainDrawer } from '@/shell/ExplainDrawer';
import { TitleBar } from '@/shell/TitleBar';
import { useShell, type ActivityId } from '@/shell/store';
import { ViewFor } from '@/views/registry';

/**
 * 客户工作台外壳：同一套组件与同一条事件流，只换入口、导航清单与可见面。
 *
 * 没有运营控制台的编辑器底栏、状态灯和命令面板：这里的读者是 workspace 成员，
 * 导航由服务端按角色与租户声明（`GET /api/v1/navigation`），这里只渲染清单。
 */
export function CustomerShell() {
  const { navigation } = useServices();
  const activity = useShell((s) => s.activity);
  const setActivity = useShell((s) => s.setActivity);
  const surfaces = navigation.data?.surfaces ?? [];
  const allowed = new Set(surfaces.map((surface) => surface.id));

  useEffect(() => {
    if (surfaces.length > 0 && !allowed.has(activity)) setActivity('workspace');
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activity, navigation.data, setActivity]);

  return (
    <div className="shell-root relative flex h-full w-full flex-col overflow-hidden">
      <TitleBar />
      <div className="flex min-h-0 flex-1">
        <nav
          aria-label="客户工作台导航"
          className="flex h-full w-44 shrink-0 flex-col gap-0.5 overflow-y-auto border-r border-[var(--line)] bg-[var(--ink-800)] p-1.5"
        >
          {surfaces.map((surface) => {
            const active = activity === surface.id;
            return (
              <button
                key={surface.id}
                type="button"
                onClick={() => setActivity(surface.id as ActivityId)}
                aria-current={active ? 'page' : undefined}
                className={`flex h-8 items-center border-l-2 px-2 text-left text-[12px] transition-colors ${
                  active
                    ? 'border-[var(--brass)] text-[var(--paper)]'
                    : 'border-transparent text-[var(--muted)] hover:text-[var(--paper)]'
                }`}
              >
                {surface.title}
              </button>
            );
          })}
        </nav>
        <main className="flex min-w-0 flex-1 flex-col">
          <div className="relative min-h-0 flex-1 overflow-hidden">
            <ViewFor view={activity} />
          </div>
        </main>
      </div>
      <ExplainDrawer />
    </div>
  );
}
