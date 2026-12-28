import { useEffect } from 'react';
import { useServices } from '@/shell/context';
import { useGovernanceStore } from '@/store/governanceStore';
import { useKindTickedRefresh } from '@/hooks/useStreamDrivenRefresh';
import { Note } from '@/ui/Note';
import { BarList } from '@/ui/plots';
import { Empty, Loading, Moment, ReadError, Reading, Readings, Table, ViewFrame } from '@/ui/primitives';

/** 治理面：原则语料被判成了什么（面与漂移的读面已随治理面一起删除）。 */
export function GovernanceView() {
  const { clientRef } = useServices();
  const loaded = useGovernanceStore();
  const reload = () => {
    clientRef.current?.requestProjection('governance_principles');
  };
  useEffect(() => {
    reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clientRef]);
  useKindTickedRefresh(['tasks'], [reload]);
  const meta = {
    error: null as string | null,
    loading: false,
    refresh: reload,
    at: null as string | null,
    pollMs: 0,
  };
  const principles = { ...meta, data: loaded.principles, loading: loaded.principles === null, what: '原则语料（同源派生投影）' };

  return (
    <ViewFrame title="治理" meta="按 60 秒重读">
      {principles.data && (
        <Readings from={principles} source="同源派生投影 state@cursor(governance_principles) 的 census 一栏">
          <div className="flex flex-wrap border-b border-[var(--line)] py-2">
            <Reading
              label="原则已强制"
              from={principles}
              source="同源派生投影 state@cursor(governance_principles) 的 census 一栏"
              caveat="三个数是语料自己数的：强制、未强制、从未判读，相加是语料条数，不是面数。"
              value={principles.data.census.enforced}
              tone="ok"
            />
            <Reading label="未强制" from={principles} source="同源派生投影 state@cursor(governance_principles) 的 census 一栏" value={principles.data.census.unenforced} />
            <Reading
              label="从未判读"
              from={principles}
              source="同源派生投影 state@cursor(governance_principles) 的 census 一栏"
              value={principles.data.census.unmeasured}
              tone={principles.data.census.unmeasured ? 'warn' : 'plain'}
            />
          </div>
        </Readings>
      )}
      {principles.error ? (
        <ReadError what="原则语料" error={principles.error} onRetry={principles.refresh} />
      ) : !principles.data && principles.loading ? (
        <Loading what="原则语料" />
      ) : !principles.data ? (
        <Empty>这个部署还没有原则语料。</Empty>
      ) : (
        <section className="border-t border-[var(--line)]">
          <h2 className="px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">
            原则语料
          </h2>
          <p className="px-4 pb-2 text-[11px] text-[var(--muted)]">
            检查档位：形状 {principles.data.check_kinds.shape} · 树 {principles.data.check_kinds.tree} · 现场{' '}
            {principles.data.check_kinds.live} · 人判 {principles.data.check_kinds.judgement} · 未声明{' '}
            {principles.data.check_kinds.undeclared}。「人判」是本来就不该有机器的门，
            「未声明」是还没人说过该怎么查——两件事，别加在一起。
          </p>
          <p className="px-4 pb-2 text-[11px] text-[var(--muted)]">
            被拒过的原则 {principles.data.refused_principles} 条，累计拒绝{' '}
            {principles.data.refusals_total} 次。下表是次数最多的几条，两个总数是全集口径。
          </p>
          {principles.data.refused.length > 0 && (
            <>
              <BarList
                label="被拒次数最多的原则"
                note="表里是节选；两个总数是全集口径"
                rows={principles.data.refused.map((r) => ({
                  id: r.slug,
                  label: r.lead ?? r.slug,
                  value: r.refusals,
                  note: `${r.refusals} 次`,
                  detail: r.where_red ?? undefined,
                }))}
              />
              <Table
              columns={[
                { key: 'slug', title: '原则', width: '260px', render: (r) => (
                  <Note className="text-[12px]" text={r.slug}>
                    {r.lead ?? r.slug}
                  </Note>
                ) },
                { key: 'state', title: '判读', width: '100px', render: (r) => (
                  <span className="text-[11px]" style={{ color: stateColor(r.state) }}>
                    {r.state ?? '从未判读'}
                  </span>
                ) },
                { key: 'where', title: '会在哪儿红', width: '230px', render: (r) => (
                  <Note className="mono text-[10px] text-[var(--muted)]" text={r.where_red ?? ''}>
                    {r.where_red ?? '还没人说过'}
                  </Note>
                ) },
                { key: 'gate', title: '门', width: '200px', render: (r) => (
                  <span className="mono text-[10px] text-[var(--muted)]">
                    {[r.host_gate, r.platform_gate].filter(Boolean).join(' · ') || '—'}
                  </span>
                ) },
                { key: 'carrier', title: '载体', width: '230px', render: (r) => (
                  <Note className="mono text-[10px] text-[var(--muted)]" text={r.carrier_path ?? ''}>
                    {r.carrier_path ?? '—'}
                  </Note>
                ) },
                { key: 'n', title: '拒绝', width: '70px', render: (r) => (
                  <span className="mono text-[11px]">{r.refusals}</span>
                ) },
                { key: 'at', title: '最近一次', width: '110px', render: (r) => <Moment iso={r.last_refused_at} /> },
              ]}
                rows={principles.data.refused}
                rowKey={(r) => r.slug}
              />
            </>
          )}
        </section>
      )}
    </ViewFrame>
  );
}


/** 判读状态的颜色：已强制是好的，未强制要人看，退役只是历史。 */
function stateColor(state: string | null | undefined): string {
  switch (state) {
    case 'enforced':
      return 'var(--ok)';
    case 'unenforced':
      return 'var(--warn)';
    default:
      return 'var(--muted)';
  }
}
