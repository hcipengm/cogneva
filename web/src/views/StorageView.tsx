// census-keep: shapes=clocks — 界面上的提示计时（复制成功、提示消失之类）：只影响提示停留多久，不参与任何决定；删掉只是提示不自动消失或一直不消失
import { useEffect, useState } from 'react';
import { useServices, useWorkspace } from '@/shell/context';
import { useStorageStore } from '@/store/storageStore';
import { useBlobStore, type BlobFrame } from '@/store/blobStore';
import {
  searchMemory,
  type MemoryMetrics,
  type MemorySearchHit,
  type RawLogEntry,
  type RawMetadata,
} from '@/api/client';
import { useKindTickedRefresh } from '@/hooks/useStreamDrivenRefresh';
import { resourceKey } from '@/store/frameTick';
import { Button, Empty, Loading, Moment, ReadError, Reading, Readings, Table, ViewFrame } from '@/ui/primitives';
import { BarList } from '@/ui/plots';

import { Note } from '@/ui/Note';
const PAGE = 50;
const PREVIEW_CHARS = 4000;

function bytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KiB`;
  return `${(n / (1024 * 1024)).toFixed(1)} MiB`;
}

/** base64 正文按 UTF-8 能否读出文本分两种编码显示，与旧读面同一判法。 */
function decodeBlob(frame: BlobFrame): { encoding: 'utf8' | 'base64'; payload: string } {
  try {
    const binary = atob(frame.payload);
    const bytes = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) bytes[i] = binary.charCodeAt(i);
    const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
    return { encoding: 'utf8', payload: text };
  } catch {
    return { encoding: 'base64', payload: frame.payload };
  }
}

/**
 * 一份原始来源的字节，点开才取：走固定 op `blob`，按 `artifact://<namespace>/<id>`
 * 指针取，不解析语义。画前一段——把几十兆的工具输出整段塞进 DOM，页面会先卡死，
 * 读者也就读不到它。
 */
function RawPreview({ item, onClose }: { item: RawMetadata; onClose: () => void }) {
  const { clientRef } = useServices();
  const workspace = useWorkspace() ?? 'default';
  const key = `artifact://${workspace}/${item.id}`;
  const entry = useBlobStore((s) => s.blobs[key]);
  useEffect(() => {
    if (entry) return;
    useBlobStore.getState().begin(key);
    clientRef.current?.requestBlob(key);
  }, [clientRef, entry, key]);
  const data = entry?.data ?? null;
  const error = entry?.error ?? null;
  const decoded = data ? decodeBlob(data) : null;

  return (
    <section className="border-b border-[var(--line)]">
      <div className="flex items-baseline gap-3 px-4 py-2">
        <Note className="mono truncate text-[11px] text-[var(--paper-dim)]" text={item.id}>
          {item.id}
        </Note>
        <span className="text-[11px] text-[var(--muted)]">
          {item.content_type} · {bytes(item.payload_length)}
        </span>
        <button
          onClick={onClose}
          className="ml-auto text-[11px] text-[var(--muted)] hover:text-[var(--paper)]"
        >
          收起
        </button>
      </div>
      {error ? (
        <ReadError what="原始来源" error={error} onRetry={() => {
          useBlobStore.getState().begin(key);
          clientRef.current?.requestBlob(key);
        }} />
      ) : !data ? (
        <Loading what="原始来源" />
      ) : decoded ? (
        <>
          <div className="px-4 pb-2 text-[11px] text-[var(--muted)]">
            命名空间 <span className="mono text-[var(--paper-dim)]">{data.namespace || workspace}</span> · 编码{' '}
            <span className="mono text-[var(--paper-dim)]">{decoded.encoding}</span> · 存于{' '}
            <Moment iso={item.created_at} />
          </div>
          <pre className="mono mx-4 mb-3 max-h-64 overflow-auto border border-[var(--line)] p-2 text-[11px] text-[var(--paper-dim)]">
            {decoded.payload.length > PREVIEW_CHARS
              ? `${decoded.payload.slice(0, PREVIEW_CHARS)}\n… 只显示前 ${PREVIEW_CHARS} 个字符`
              : decoded.payload}
          </pre>
        </>
      ) : null}
    </section>
  );
}

/**
 * 存储面：平台自己的记忆后端里到底存了什么。
 *
 * 与资源面分开：资源面读的是盘上的容量与配额（还有多少余量），这一面读的是内容
 * （存了哪些东西、多大、什么时候进来的）。两者不能互相推出来——盘还有空不等于有东西
 * 存进去过，存了很多也不等于盘快满了。
 */
export function StorageView() {
  const [prefix, setPrefix] = useState('');
  const [picked, setPicked] = useState<RawMetadata | null>(null);
  // 窗口是这次查询的一部分，不是一份新的事实：换窗口就重读，不留一份旧窗口的数
  // 在旁边让人以为是同一段时间的。
  const [windowSecs, setWindowSecs] = useState(60);

  const { clientRef } = useServices();
  const stored = useStorageStore((s) => s.page);
  const reload = () =>
    clientRef.current?.requestProjection('storage_console', PAGE, undefined, {
      prefix: prefix || undefined,
      window_secs: windowSecs,
    });
  useEffect(() => {
    reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clientRef, prefix, windowSecs]);
  // 六份读数是同一事件流上的同源派生投影：存储/日志帧到就一起重取。
  useKindTickedRefresh(
    [resourceKey('memory'), resourceKey('raw_logs')],
    [reload]
  );
  const meta = {
    error: null as string | null,
    loading: stored === null,
    refresh: reload,
    at: null as string | null,
    pollMs: 0,
  };
  const raw = { ...meta, data: stored?.raw ?? null, what: prefix ? `原始来源（前缀 ${prefix}）` : '原始来源' };
  const stats = { ...meta, data: stored?.stats ?? null, what: '归档计数' };
  const timeline = { ...meta, data: stored?.timeline ?? null, what: `记忆操作时序（${windowSecs}s）` };
  const logs = { ...meta, data: stored?.logs ?? null, what: '日志索引' };
  const schema = { ...meta, data: stored?.schema?.results ?? null, what: '结构化记忆' };
  const summary = { ...meta, data: stored?.summary?.results ?? null, what: '摘要记忆' };

  const listing = raw.data;
  const items = listing?.items ?? [];
  const logEntries = logs.data?.entries ?? [];
  const logBytes = logEntries.reduce((sum, e) => sum + e.size_bytes, 0);
  const logEvents = logEntries.reduce((sum, e) => sum + e.event_count, 0);

  return (
    <ViewFrame
      title="存储"
      meta={
        listing
          ? `列到 ${items.length} 条${listing.total !== undefined ? ` / 共 ${listing.total} 条` : '（这次列全了）'}`
          : '记忆后端里存了什么 · 按 60 秒重读'
      }
    >
      {stats.data && (
        <Readings
          from={stats}
          source="同源派生投影 state@cursor(storage_console).stats"
          caveat="这六个数是网关进程自己的计数器：从进程启动算起，重启归零；它们数的是动作，不是存量。"
        >
        <div className="flex flex-wrap border-b border-[var(--line)] py-2">
          <Reading label="归档过的来源" value={stats.data.raw_archived} />
          <Reading label="被读回来的次数" value={stats.data.raw_retrieved} />
          <Reading label="写入的 schema" value={stats.data.schema_stored} />
          <Reading label="schema 查询" value={stats.data.schema_searched} />
          <Reading label="写入的摘要" value={stats.data.summary_stored} />
          <Reading label="摘要查询" value={stats.data.summary_searched} />
        </div>
        </Readings>
      )}
      {stats.data && (
        <p className="px-4 pb-3 text-[11px] text-[var(--muted)]">
          这六个数是从网关这个进程启动算起的，重启归零——它们说的是「发生过多少次」，
          不是「现在存着多少」。现在存着多少看下面两张表，那是盘上的东西。
        </p>
      )}
      {/* 六个计数器并排成六格时，读不出「写入比读回多出多少」这种失衡。按长短排开，
          哪一类动作在重复发生就一眼看见——它回答的是动作，不是存量。 */}
      {stats.data && (
        <div className="border-b border-[var(--line)]">
          <BarList
            label="这六类动作各发生过几次"
            note="进程启动算起的累计次数（同源派生投影 storage_console），重启归零"
            rows={[
              { label: '归档来源', value: stats.data.raw_archived },
              { label: '读回原始来源', value: stats.data.raw_retrieved },
              { label: '写 schema', value: stats.data.schema_stored },
              { label: '查 schema', value: stats.data.schema_searched },
              { label: '写摘要', value: stats.data.summary_stored },
              { label: '查摘要', value: stats.data.summary_searched },
            ].sort((a, b) => b.value - a.value)}
          />
        </div>
      )}
      <MemoryTimeline timeline={timeline} windowSecs={windowSecs} setWindowSecs={setWindowSecs} />
      <MemorySearch />
      <section className="border-b border-[var(--line)]">
        <div className="flex items-baseline gap-2 px-4 py-2">
          <h2 className="text-[11px] uppercase tracking-wider text-[var(--muted)]">原始来源</h2>
          <input
            value={prefix}
            onChange={(e) => setPrefix(e.target.value)}
            placeholder="按内容类型前缀筛（留空看全部）"
            className="mono ml-auto w-64 border border-[var(--line)] bg-transparent px-2 py-1 text-[11px] text-[var(--paper-dim)] outline-none focus:border-[var(--line-strong)]"
          />
        </div>
        {raw.error ? (
          <ReadError what="原始来源" error={raw.error} onRetry={raw.refresh} />
        ) : !listing && raw.loading ? (
          <Loading what="原始来源" />
        ) : items.length === 0 ? (
          <Empty>
            {prefix ? `没有内容类型以「${prefix}」开头的来源。` : '这个命名空间里还没有归档过任何来源。'}
          </Empty>
        ) : (
          <Table
            columns={[
              { key: 'id', title: '来源', width: '320px', render: (r) => (
                <Note
                  as="button"
                  onClick={() => setPicked(picked?.id === r.id ? null : r)}
                  className="mono block w-full truncate text-left text-[11px] text-[var(--paper-dim)] underline-offset-2 hover:underline"
                  text={r.id}
                >
                  {r.id}
                </Note>
              ) },
              { key: 'type', title: '内容类型', width: '160px', render: (r) => (
                <span className="mono text-[11px]">{r.content_type}</span>
              ) },
              { key: 'size', title: '大小', width: '90px', render: (r) => (
                <span className="mono text-[11px]">{bytes(r.payload_length)}</span>
              ) },
              { key: 'at', title: '存于', width: '110px', render: (r) => <Moment iso={r.created_at} /> },
            ]}
            rows={items}
            rowKey={(r) => r.id}
          />
        )}
        {listing?.total !== undefined && (
          <p className="px-4 pb-3 pt-2 text-[11px] text-[var(--warn)]">
            这一页是前缀：后端共 {listing.total} 条，这里只列了最近 {items.length} 条。
          </p>
        )}
        {listing && listing.total === undefined && items.length > 0 && (
          <p className="px-4 pb-3 pt-2 text-[11px] text-[var(--muted)]">
            这一次列全了：没有截断，{items.length} 条就是全部。
          </p>
        )}
      </section>
      {picked && <RawPreview item={picked} onClose={() => setPicked(null)} />}
      <section className="border-b border-[var(--line)]">
        <h2 className="px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">
          日志归档索引
        </h2>
        {logs.error ? (
          <ReadError what="日志索引" error={logs.error} onRetry={logs.refresh} />
        ) : !logs.data && logs.loading ? (
          <Loading what="日志索引" />
        ) : logEntries.length === 0 ? (
          <Empty>
            索引里没有文件。读不到这张索引与它为空是两件事：这一屏能画出表头，说明读是通的；
            空着只有一种解释——还没人往归档里写过。
          </Empty>
        ) : (
          <>
            <Readings
              from={logs}
              source="同源派生投影 storage_console.logs 返回的这一页"
              caveat="三个数只覆盖这一页：翻页、换过滤之后它们各自重算，不是全仓的总量。"
            >
            <div className="flex flex-wrap py-2">
              <Reading label="这一页的文件" value={logEntries.length} />
              <Reading label="这一页的字节" value={bytes(logBytes)} />
              <Reading label="这一页的事件" value={logEvents} />
            </div>
            </Readings>
            <Table
              columns={[
                { key: 'stream', title: '流', width: '150px', render: (e: RawLogEntry) => (
                  <span className="mono text-[11px]">{e.stream_name}</span>
                ) },
                { key: 'date', title: '日期', width: '110px', render: (e) => (
                  <span className="mono text-[11px]">{e.log_date}</span>
                ) },
                { key: 'hour', title: '小时', width: '60px', render: (e) => (
                  <span className="mono text-[11px]">{String(e.hour).padStart(2, '0')}</span>
                ) },
                { key: 'tier', title: '档', width: '80px', render: (e) => (
                  <span className="mono text-[11px]">{e.tier}</span>
                ) },
                { key: 'events', title: '事件', width: '90px', render: (e) => (
                  <span className="mono text-[11px]">{e.event_count}</span>
                ) },
                { key: 'size', title: '字节', width: '90px', render: (e) => (
                  <span className="mono text-[11px]">{bytes(e.size_bytes)}</span>
                ) },
                { key: 'path', title: '文件', render: (e) => (
                  <Note className="mono truncate text-[11px] text-[var(--paper-dim)]" text={e.file_path}>
                    {e.file_path}
                  </Note>
                ) },
              ]}
              rows={logEntries}
              rowKey={(e) => `${e.stream_name}:${e.log_date}:${e.hour}:${e.format}:${e.file_path}`}
            />
            <BarList
              label="这一页里每个流各占多少字节"
              note="按这一页的 size_bytes 汇总（同源派生投影 storage_console），不是整个归档的合计"
              rows={[...logEntries
                .reduce((byStream, entry) => {
                  byStream.set(entry.stream_name, (byStream.get(entry.stream_name) ?? 0) + entry.size_bytes);
                  return byStream;
                }, new Map<string, number>())
                .entries()]
                .sort((a, b) => b[1] - a[1])
                .map(([stream, size]) => ({ id: stream, label: stream, value: size, note: bytes(size) }))}
            />
            <p className="px-4 pb-3 pt-2 text-[11px] text-[var(--muted)]">
              上面三个数只算这一页：它不是整个归档的合计，别拿它当总量。
            </p>
          </>
        )}
      </section>
      <section>
        <h2 className="px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">
          结构化记忆的层数
        </h2>
        <div className="flex flex-wrap py-2">
          <Reading
            label="schema 条数"
            value={schema.data ? schema.data.length : schema.error ? '读不到' : '…'}
            note="全量列举，后端不分页"
          />
          <Reading
            label="summary 条数"
            value={summary.data ? summary.data.length : summary.error ? '读不到' : '…'}
            note="全量列举，后端不分页"
          />
        </div>
        {(schema.error || summary.error) && (
          <ReadError
            what="结构化记忆"
            error={schema.error ?? summary.error ?? ''}
            onRetry={() => {
              schema.refresh();
              summary.refresh();
            }}
          />
        )}
        <p className="px-4 pb-4 text-[11px] text-[var(--muted)]">
          这两层各自整份读回来再数：后端没有「只给条数」的读面，所以条目多的时候这一屏会慢。
          慢不是坏，它只是这条读面的成本。
        </p>
      </section>
    </ViewFrame>
  );
}

/**
 * 记忆操作在最近一个窗口里的时序，按操作名聚起来。
 *
 * 两个 metric 的样本语义不同，所以两张表分开算、分开说：
 * - `memory_operations_total` 的每条样本是**一次增量**，窗口内求和才是这段时间
 *   发生了几次；直接把最后一条当累计数读，会把「十秒内写了 3 次」读成「总共 3 次」。
 * - `memory_operation_latency_ms` 的每条样本是**一次观测**（毫秒），窗口内取条数、
 *   均值、最大值；这里的均值是样本均值，不是分位数。
 *
 * 空数组有两种来源：窗口内真的没有操作，或者后端把样本清掉了。它们的形状一样，
 * 所以空态不写成「什么都没发生」；能区分的那一种（后端没装配）走的是 503，
 * 落在「读不到」上，不会走到这里。
 */
function MemoryTimeline({
  timeline,
  windowSecs,
  setWindowSecs,
}: {
  timeline: {
    data: { secs: number; metrics: MemoryMetrics } | null;
    error: string | null;
    loading: boolean;
    refresh: () => void;
  };
  windowSecs: number;
  setWindowSecs: (secs: number) => void;
}) {
  // 只有当手上这份读数正是当前窗口的，才拿它画表；否则旧窗口的样本会挂在新标签下。
  const fresh = timeline.data && timeline.data.secs === windowSecs ? timeline.data.metrics : null;
  const counters = aggregate(fresh?.counters ?? []);
  const histograms = aggregate(fresh?.histograms ?? []);
  const windows = [
    { secs: 60, label: '1 分钟' },
    { secs: 300, label: '5 分钟' },
    { secs: 900, label: '15 分钟' },
  ];

  return (
    <section className="border-b border-[var(--line)]">
      <div className="flex flex-wrap items-center gap-2 px-4 py-2">
        <h2 className="text-[11px] uppercase tracking-wider text-[var(--muted)]">操作时序</h2>
        <span className="text-[11px] text-[var(--muted)]">窗口</span>
        {windows.map((w) => (
          <Button
            key={w.secs}
            tone={w.secs === windowSecs ? 'accent' : 'plain'}
            onClick={() => setWindowSecs(w.secs)}
          >
            {w.label}
          </Button>
        ))}
        <span className="mono ml-auto text-[10px] text-[var(--muted)]">同源派生投影 storage_console.metrics?seconds=</span>
      </div>
      {timeline.error ? (
        <ReadError what="操作时序" error={timeline.error} onRetry={timeline.refresh} />
      ) : !fresh ? (
        <Loading what="操作时序" />
      ) : counters.length === 0 && histograms.length === 0 ? (
        <Empty>
          这个窗口里一条记忆操作样本都没有。它可能是这段时间真的没人读写记忆，也可能是
          后端把样本清掉了——两种在这里同形。指标后端没装配时这条路由答 503，会走「读不到」，
          所以这个空不是「没配」。
        </Empty>
      ) : (
        <>
          {counters.length > 0 && (
            <Table
              columns={[
                {
                  key: 'op',
                  title: '操作',
                  render: (r) => <span className="mono text-[11px]">{r.op || '（没带 operation 标签）'}</span>,
                },
                {
                  key: 'times',
                  title: '次数',
                  width: '110px',
                  render: (r) => <span className="mono text-[11px]">{r.sum.toLocaleString('zh-CN')}</span>,
                },
                {
                  key: 'samples',
                  title: '样本',
                  width: '90px',
                  render: (r) => <span className="mono text-[11px]">{r.count}</span>,
                },
                {
                  key: 'latest',
                  title: '最后一次',
                  width: '110px',
                  render: (r) => <Moment iso={r.latest} />,
                },
              ]}
              rows={counters}
              rowKey={(r) => `counter:${r.op}`}
            />
          )}
          {histograms.length > 0 && (
            <Table
              columns={[
                {
                  key: 'op',
                  title: '操作的延迟',
                  render: (r) => <span className="mono text-[11px]">{r.op || '（没带 operation 标签）'}</span>,
                },
                {
                  key: 'n',
                  title: '观测数',
                  width: '90px',
                  render: (r) => <span className="mono text-[11px]">{r.count}</span>,
                },
                {
                  key: 'avg',
                  title: '均值',
                  width: '100px',
                  render: (r) => <span className="mono text-[11px]">{r.sum / r.count >= 100 ? Math.round(r.sum / r.count) : (r.sum / r.count).toFixed(1)} ms</span>,
                },
                {
                  key: 'max',
                  title: '最大',
                  width: '100px',
                  render: (r) => <span className="mono text-[11px]">{r.max >= 100 ? Math.round(r.max) : r.max.toFixed(1)} ms</span>,
                },
                {
                  key: 'latest',
                  title: '最后一次',
                  width: '110px',
                  render: (r) => <Moment iso={r.latest} />,
                },
              ]}
              rows={histograms}
              rowKey={(r) => `hist:${r.op}`}
            />
          )}
          <p className="px-4 pb-2 text-[11px] text-[var(--muted)]">
            次数是窗口内样本求和（每条样本是一次增量）；延迟的均值是样本均值，不是分位数。
          </p>
        </>
      )}
    </section>
  );
}

/**
 * 记忆检索：一次查询同时问 schema 与摘要两层。
 *
 * 两层分开画：schema 命中的是「一条结构化的判断」，摘要命中的是「一段话」；它
 * 们的身份与可比性都不一样，合成一张按得分排序的表会把两种东西当成同一种。这个
 * 入口此前只有 API，界面能看存量、不能检索。
 */
function MemorySearch() {
  const [query, setQuery] = useState('');
  const [hits, setHits] = useState<MemorySearchHit[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const run = async () => {
    const q = query.trim();
    if (!q) return;
    setBusy(true);
    setError(null);
    try {
      const res = await searchMemory(q);
      setHits(res.results);
    } catch (e) {
      const err = e as { status?: number; message?: string };
      setHits(null);
      setError(`检索失败（HTTP ${err.status ?? '?'}）：${err.message ?? '未知原因'}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className="border-b border-[var(--line)]">
      <div className="flex flex-wrap items-center gap-2 px-4 py-2">
        <h2 className="text-[11px] uppercase tracking-wider text-[var(--muted)]">检索记忆</h2>
        <input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') void run();
          }}
          placeholder="按文本检索 schema 与摘要"
          className="mono w-72 border border-[var(--line)] bg-[var(--ink-900)] px-2 py-1 text-[11px] text-[var(--paper)] outline-none focus:border-[var(--brass)]"
        />
        <Button tone="accent" disabled={busy || !query.trim()} onClick={() => void run()}>
          {busy ? '检索中…' : '检索'}
        </Button>
        <span className="mono ml-auto text-[10px] text-[var(--muted)]">POST /api/v1/memory/search</span>
      </div>
      {error && (
        <div className="px-4 pb-2 text-[11px]" style={{ color: 'var(--danger)' }}>
          {error}
        </div>
      )}
      {hits && hits.length === 0 && (
        <Empty>
          两层都没有召回。空结果不等于「记忆里没有」——它只说明这次查询没有命中；
          记忆后端没配时这条路由答 503，会走「读不到」。
        </Empty>
      )}
      {hits && hits.length > 0 && (
        <Table
          columns={[
            {
              key: 'layer',
              title: '层',
              width: '90px',
              render: (h: MemorySearchHit) => (
                <span className="mono text-[11px]">{h.kind === 'schema' ? 'schema' : '摘要'}</span>
              ),
            },
            {
              key: 'name',
              title: '是什么',
              width: '200px',
              render: (h: MemorySearchHit) =>
                h.kind === 'schema' ? (
                  <span className="mono text-[11px]">
                    {h.data.kind} · {h.data.name}
                  </span>
                ) : (
                  <span className="mono text-[10px] text-[var(--muted)]">{h.data.id}</span>
                ),
            },
            {
              key: 'body',
              title: '内容',
              render: (h: MemorySearchHit) =>
                h.kind === 'schema' ? (
                  <Note text={h.data.key} className="mono text-[11px] text-[var(--paper-dim)]">
                    <span className="line-clamp-2">{h.data.key}</span>
                  </Note>
                ) : (
                  <span className="line-clamp-2 text-[11px] text-[var(--paper-dim)]">{h.data.text}</span>
                ),
            },
            {
              key: 'confidence',
              title: '置信度',
              width: '90px',
              render: (h: MemorySearchHit) => <span className="mono text-[11px]">{h.data.confidence.toFixed(2)}</span>,
            },
            {
              key: 'score',
              title: '相关度',
              width: '90px',
              render: (h: MemorySearchHit) =>
                h.kind === 'summary' ? (
                  <span className="mono text-[11px]">{h.data.score.toFixed(3)}</span>
                ) : (
                  <span className="text-[11px] text-[var(--muted)]">—</span>
                ),
            },
          ]}
          rows={hits}
          rowKey={(h) => `${h.kind}:${h.data.id}`}
        />
      )}
    </section>
  );
}

/** 按操作名把样本聚成一格：条数、求和、最大、最后一次的时间。 */
function aggregate(samples: { operation: string; value: number; timestamp: string }[]): {
  op: string;
  count: number;
  sum: number;
  max: number;
  latest: string;
}[] {
  const byOp = new Map<string, { op: string; count: number; sum: number; max: number; latest: string }>();
  for (const s of samples) {
    const row = byOp.get(s.operation) ?? { op: s.operation, count: 0, sum: 0, max: 0, latest: s.timestamp };
    row.count += 1;
    row.sum += s.value;
    row.max = Math.max(row.max, s.value);
    if (s.timestamp > row.latest) row.latest = s.timestamp;
    byOp.set(s.operation, row);
  }
  return [...byOp.values()].sort((a, b) => b.sum - a.sum);
}
