import { useEffect, useState } from 'react';
import { getTokenUsage, type ActorUsage, type LlmPaceView } from '@/api/client';
import { useNow } from '@/hooks/useNow';
import { useResource } from '@/hooks/useResource';
import { useServices } from '@/shell/context';
import { useTokenStore } from '@/store/tokenStore';
import { useKindTickedRefresh } from '@/hooks/useStreamDrivenRefresh';
import { resourceKey } from '@/store/frameTick';
import { SpendBars } from '@/observability/SpendBars';
import { DimensionCounts } from '@/observability/DimensionCounts';
import { OutcomeBreakdown } from '@/observability/OutcomeBreakdown';
import { SpendAccount } from '@/observability/SpendAccount';
import { SpendLedger } from '@/observability/SpendLedger';
import { ActorTable } from '@/observability/ActorTable';
import {
  cacheBase,
  cacheWrite,
  cacheWriteLanding,
  cacheWriteNote,
  cacheWriteValue,
  compact,
  styleCells,
} from '@/observability/usageRows';
import { Empty, Loading, Moment, ReadError, Reading, Readings, ViewFrame } from '@/ui/primitives';
import { localZoneLabel, percentOf } from '@/topology/format';

/**
 * Token 面：模型花销这一本账的几个粒度，放在同一页上。
 *
 * 页面分三层，每层的时刻不是同一个：**额度窗**是当刻读数（上游配额窗此刻允许多
 * 少、还剩多少），**累计**是整本折叠账（这账号一共花过多少），下面一整组**按窗口**
 * ——花销、零花销、谁在花。窗口按钮因此长在组头上，而不是页头：它变的是下面那三
 * 块，上面两节各有各的时刻，罩在同一个按钮下会让人以为它们也跟着变。
 *
 * 组里第一块读折叠账按窗口分行的那一面，答「什么时候烧的」；第三块读同一本账按
 * 执行者合并的那一面，答「谁烧的」。两问都要从折叠表来，不能合成一个读数：合计
 * 抹掉尖峰，逐窗口看不出总量。
 *
 * 中间那块答「为什么一分没花」，而它的三种成因来自三个不同的源：逐笔账本的结局
 * （试过、被挡回来）、省下账（决定不发）、判定账（该花却停了）。三者在每个花销
 * 读数上都是同一个零，只有这三块能把它们分开；三块的单位也不同（尝试 / 决定 /
 * 窗口），所以并成一节但不合并成一个数。
 *
 * 这一面故意不给「预算用了多少」那根进度条：平台里逐用户的每日额度账没有
 * 写者（网关不再由任何中间件扣减它），画出来会是一个永远是 0 的「今日已用」。
 * 花销的真账只有右边这条——网关计量后落进 `gateway_llm_usage`、再由整点折叠
 * 由 `llm_call` 事件流直接聚合读出。
 *
 * 「额度窗」那一节不是那根进度条，别把两者混为一谈。它记的是**上游配额窗**
 * 自己的账：上游不公布额度，网关能算的是「上一个窗烧穿之前它服务了多少」，
 * 把那份实测容量按窗长摊平就是此刻允许的量。花销面只答「花了多少」，答不出
 * 「这一窗允许多少、还剩多少、什么时候换窗」——而订阅制的上游没有单价可乘，
 * 这三格就是成本读数本身。没有量过整窗时它显式说「没有读数」，绝不是零额度。
 */
export function TokenView() {
  const [hours, setHours] = useState(24);
  const [showCumulative, setShowCumulative] = useState(false);
  const { overview, clientRef } = useServices();
  const tokenPage = useTokenStore((s) => s.page);
  const tokenError = useTokenStore((s) => s.error);
  const reload = () => clientRef.current?.requestProjection('token_console', undefined, hours);
  useEffect(() => {
    reload();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [clientRef, hours]);
  // 花销、逐窗口、结局、决定不花、累计都是同一事件流上的同源派生投影：
  // 帧到就重取，不再定时轮询 REST。
  useKindTickedRefresh(
    ['usage', resourceKey('observability')],
    [reload, overview.refresh]
  );
  // 累计是整本折叠账的全史扫描，首屏不读；展开时才发请求，随后按 5 分钟重读。
  const cumulative = useResource(
    '累计花销（整本折叠账）',
    () => getTokenUsage(0),
    300_000,
    showCumulative
  );
  const meta = {
    error: tokenError,
    loading: tokenPage === null && tokenError === null,
    refresh: reload,
    at: null as string | null,
    pollMs: 0,
  };
  // 页面在但某一块没随帧回来时，别把它留在「正在读」：直接说缺哪一面。最常见的是
  // 滚动升级里新前端碰上还没升级的后端（旧后端只回 series，没有 windows）。
  const missingField = (key: 'windows' | 'usage' | 'outcomes' | 'account') =>
    tokenPage !== null && tokenPage[key] == null
      ? `当前后端没有返回 ${key}（前后端版本不一致？请刷新或确认服务已升级）`
      : null;
  const windows = {
    ...meta,
    error: tokenError ?? missingField('windows'),
    data: tokenPage?.windows ?? null,
    what: `令牌花销（${hours} 小时·同源派生投影）`,
  };
  const usage = {
    ...meta,
    error: tokenError ?? missingField('usage'),
    data: tokenPage?.usage ?? null,
    what: `模型用量（${hours} 小时·同源派生投影）`,
  };
  const outcomes = {
    ...meta,
    error: tokenError ?? missingField('outcomes'),
    data: tokenPage?.outcomes ?? null,
    what: `调用结局（${hours} 小时·同源派生投影）`,
  };
  const account = {
    ...meta,
    error: tokenError ?? missingField('account'),
    data: tokenPage?.account ?? null,
    what: `决定不花（${hours} 小时·同源派生投影）`,
  };

  const rows = windows.data?.rows ?? [];
  const actors = usage.data?.actors ?? [];
  const sum = (pick: (row: (typeof rows)[number]) => number) => rows.reduce((total, row) => total + pick(row), 0);
  const failed = sum((row) => row.failed_calls);
  // 折叠账按行记「调用了几次、其中几次失败」，所以成功是两者之差而不是另一列。
  // 这一格必须单独露出来：一段窗口里 token 合计为 0 有两个完全不同的原因——
  // 没人用模型，和每一次尝试都被挡在门外——而失败数在同一排里，读者要自己减
  // 一次才知道是后者。
  const succeeded = sum((row) => row.calls) - failed;
  // 命中率的分母是两个面共用的那一条：记账时 `prompt_tokens` 已经减去命中量再记，
  // 所以 `input` 只装没被缓存服务的那部分，`input + cached` 就是整段 prompt。仍然
  // 分协议列出，是因为「哪个面问的」本身是读数，不是因为它换了分母。
  const byStyle = styleCells(actors);
  // 「下一次可能进账」不是这一页的预测，是池子当刻快照里的两个时刻：上游自述
  // 复位与我方下次探测。写死日期会在过期后变成假读数，且没有任何东西会红。
  const now = useNow(30_000);
  const pool = overview.data?.llm_pool ?? null;
  const writeLanding =
    actors.length > 0 && cacheWrite(actors) === null ? cacheWriteLanding(pool, now) : null;
  const cumulativeActors = cumulative.data?.actors ?? [];
  const cumulativeSum = (pick: (actor: ActorUsage) => number) =>
    cumulativeActors.reduce((total, actor) => total + pick(actor), 0);
  const cumulativeByStyle = styleCells(cumulativeActors);

  return (
    <ViewFrame
      title="Token"
      meta={`随事件流重读 · 页面时刻为本地 ${localZoneLabel()}`}
    >
      <AllowanceWindow />

      {/* 钱这一面单独一节，且放在累计之前：上面那条额度窗答「这一窗还能摊多少」，
          下面那一组答「过去几个整点谁在花」，而这一节答的是唯一一个问题——**花了
          多少钱**。它必须直读逐笔账本：折叠表里没有钱这一列，且最新一个数按构造是
          一小时前的。区间由读者自己选，上限跟着保留期走。 */}
      <section className="border-b border-[var(--line)]">
        <h2 className="px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">
          花了多少钱
          <span className="ml-2 normal-case tracking-normal opacity-70">
            逐笔账本 · 任意起止 · 金额在落账时按当时那版价目折算
          </span>
        </h2>
        <SpendLedger />
      </section>

      <section className="border-b border-[var(--line)]">
        <h2 className="flex flex-wrap items-center gap-2 px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">
          <span>累计</span>
          <span className="normal-case tracking-normal opacity-70">
            整本折叠账，不随下面的窗口变。全史扫描较慢，展开时才读取
          </span>
          <button
            type="button"
            onClick={() => setShowCumulative((shown) => !shown)}
            className="ml-auto rounded border border-[var(--line)] px-2 py-0.5 text-[11px] normal-case tracking-normal text-[var(--paper-dim)] transition-colors hover:text-[var(--paper)]"
          >
            {showCumulative ? '收起累计' : '查看累计'}
          </button>
        </h2>
        {!showCumulative ? null : cumulative.error ? (
          <ReadError what="累计花销" error={cumulative.error} onRetry={cumulative.refresh} />
        ) : !cumulative.data ? (
          <Loading what="累计花销" />
        ) : (
          <Readings
            from={cumulative}
            source="GET /api/v1/observability/token-usage?hours=0"
            caveat="`hours=0` 是「整本折叠账」，端点报出的覆盖起点就是这本账的第一格。聚合面每个执行者一行，所以问全史也不会把整本账拉过来；逐窗口那一面没有这个读法。命中率的分母是 `input + cached`（记账面归一之后 `input` 只装没被缓存服务的那部分）；这本账里更早的行是旧口径、`input` 已经含命中，所以跨过那次变更的合计会把两种口径加起来，比例偏低。"
          >
            <div className="flex flex-wrap py-2">
              <Reading
                label="输入 token · 未命中缓存"
                value={cumulativeSum((actor) => actor.tokens_input).toLocaleString()}
                note="记的是没被缓存服务的那部分；整段 prompt 是这一格加上「缓存命中」"
              />
              <Reading label="输出 token" value={cumulativeSum((actor) => actor.tokens_output).toLocaleString()} />
              <Reading label="缓存命中输入" value={cumulativeSum((actor) => actor.tokens_cached).toLocaleString()} />
              <Reading
                label="缓存写入"
                value={cacheWriteValue(cumulativeActors)}
                note={cacheWriteNote(cumulativeActors)}
              />
              {[...cumulativeByStyle.entries()].map(([style, cell]) => {
                const base = cacheBase(cell.input, cell.cached);
                return (
                  <Reading
                    key={`total-hit-${style}`}
                    label={`命中率 · ${style}`}
                    value={percentOf(cell.cached, base)}
                    note={`缓存 ${compact(cell.cached)} / 分母 ${compact(base)}（整段 prompt = 未命中 + 命中）`}
                  />
                );
              })}
              <Reading
                label="调用次数"
                value={cumulativeSum((actor) => actor.calls).toLocaleString()}
                note="尝试次数，含被熔断挡下的那些"
              />
              <Reading
                label="成功"
                value={cumulativeSum((actor) => actor.calls - actor.failed_calls).toLocaleString()}
                note="与「花销」那一段同一口径：成功的那几次才带回 token"
              />
              <Reading
                label="起始"
                value={
                  cumulative.data.covered_since ? <Moment iso={cumulative.data.covered_since} /> : '无折叠行'
                }
                note="这本账最早折过的那一格，不是平台上线时刻"
              />
              <Reading
                label="截至"
                value={
                  cumulative.data.covered_until ? <Moment iso={cumulative.data.covered_until} /> : '—'
                }
                note="折叠只折已收口的整点，最近那一小时不算在内"
              />
            </div>
          </Readings>
        )}
      </section>

      {/* 窗口是这一组三块的属性，不是整个页面的属性：上面两节各有各的时刻——额度窗是
          当刻读数、累计是全史——把它们也罩在按钮下面，读的人会以为按下 6 小时它们也变。
          组头写清「下面哪几块跟、上面哪几块不跟」，是这排按钮唯一的读法。 */}
      <section>
        <div className="flex flex-wrap items-center gap-x-2 gap-y-1 border-b border-[var(--line)] bg-[var(--ink-800)] px-4 py-2">
          <span className="mr-1 text-[11px] uppercase tracking-wider text-[var(--muted)]">按窗口</span>
          {WINDOWS.map((option) => {
            const active = option.hours === hours;
            return (
              <button
                key={option.hours}
                type="button"
                onClick={() => setHours(option.hours)}
                className="mono px-2 py-0.5 text-[11px] transition-colors"
                style={{
                  color: active ? 'var(--ink-1000)' : 'var(--paper-dim)',
                  background: active ? 'var(--brass)' : 'transparent',
                  border: `1px solid ${active ? 'var(--brass)' : 'var(--line)'}`,
                }}
              >
                {option.label}
              </button>
            );
          })}
          <span className="ml-2 text-[11px] text-[var(--paper-dim)]">
            最近 {hours} 小时 · 以下明细跟着它变，上方「额度窗 / 花了多少钱 / 累计」不跟它变
          </span>
          <span className="ml-auto text-[11px] text-[var(--muted)]">
            最多 7 天，仅统计已收口的整点窗口
          </span>
        </div>
        <div className="border-l-2 border-[var(--brass-dim)]">
          <div className="border-b border-[var(--line)]">
            <h3 className="px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">
              Token 用量
              <span className="ml-2 normal-case tracking-normal opacity-70">
                调用次数、输入 / 输出 token 与缓存命中
              </span>
            </h3>
            {windows.error ? (
              <ReadError what="令牌花销" error={windows.error} onRetry={windows.refresh} />
            ) : !windows.data ? (
              <Loading what="令牌花销" />
            ) : (
              <>
                <Readings
                  from={windows}
                  source={`同源派生投影 state@cursor(token_console).windows?hours=${hours}`}
                  caveat="端点给的是折叠读实际覆盖到的窗口，不是请求的区间：最近那一小时通常还没折，所以它不在覆盖里。覆盖里的一格没有行，才是「那一格真的没花」。"
                >
                  <div className="flex flex-wrap py-2">
                    <Reading
                      label="输入 token（未命中缓存）"
                      value={sum((row) => row.tokens_input).toLocaleString()}
                      note="记的是没被缓存服务的那部分；整段 prompt 是这一格加上「缓存命中」"
                    />
                    <Reading label="输出 token" value={sum((row) => row.tokens_output).toLocaleString()} />
                    <Reading
                      label="缓存命中输入"
                      value={sum((row) => row.tokens_cached).toLocaleString()}
                      note="被缓存服务的那部分输入；与「输入 token」相加是整段 prompt"
                    />
                    <Reading
                      label="缓存写入"
                      value={cacheWriteValue(actors)}
                      note={cacheWriteNote(actors)}
                    />
                    {/* 这一半空着的时候，读者要知道的下一件事是「什么时候才可能有数」。
                        时刻取自池子快照，不写死：配额窗复位是上游自己说的、随时会变。 */}
                    {writeLanding && (
                      <Reading
                        label="缓存写入下次进账"
                        value={
                          writeLanding.at ? <Moment iso={writeLanding.at} /> : '没有时刻可报'
                        }
                        note={`${writeLanding.basis}。${writeLanding.note}`}
                      />
                    )}
                    {[...byStyle.entries()].map(([style, cell]) => {
                      const base = cacheBase(cell.input, cell.cached);
                      return (
                        <Reading
                          key={`hit-${style}`}
                          label={`命中率 · ${style}`}
                          value={percentOf(cell.cached, base)}
                          note={
                            base > 0
                              ? `缓存 ${compact(cell.cached)} / 分母 ${compact(base)}（整段 prompt = 未命中 + 命中）`
                              : '这段没有输入 token'
                          }
                        />
                      );
                    })}
                    <Reading
                      label="调用次数"
                      value={sum((row) => row.calls).toLocaleString()}
                      note="尝试次数，含被熔断挡下的那些"
                    />
                    <Reading
                      label="成功"
                      value={succeeded.toLocaleString()}
                      tone={succeeded === 0 && failed > 0 ? 'warn' : 'plain'}
                      note={
                        succeeded === 0 && failed > 0
                          ? '一次也没成：上面的 token 合计因此是 0，原因看下面「零花销」'
                          : '只有成功的那些才带回 token'
                      }
                    />
                    <Reading
                      label="失败"
                      value={failed.toLocaleString()}
                      tone={failed > 0 ? 'warn' : 'plain'}
                      note="失败行不产 token，靠这个数分开"
                    />
                    <Reading
                      label="数据覆盖到"
                      value={windows.data.covered_until ? <Moment iso={windows.data.covered_until} /> : '无折叠行'}
                      note={
                        windows.data.covered_since
                          ? `自 ${new Date(windows.data.covered_since).toLocaleString('zh-CN')}`
                          : '这段区间一格都没折过'
                      }
                    />
                    <Reading
                      label="窗口格数"
                      value={rows.length}
                      note={`每格是一个已收口的整点；${actors.length} 个「执行者 · 上游 · 协议」组合`}
                    />
                  </div>
                </Readings>
                <SpendBars
                  rows={rows}
                  since={windows.data.covered_since}
                  until={windows.data.covered_until}
                />
              </>
            )}
          </div>

          {/* 三块说的是同一件事——一分没花——的三种成因，所以合成一节；但它们**不是
              同一种单位**：结局数是尝试次数、省下账数是决定次数、判定账数是窗口个数。
              把它们加成一个「零花销总数」，等于把三种东西加起来。标题里写清三种成因，
              是因为少了任何一块，剩下的两种就会读成同一件事。 */}
          <div className="border-b border-[var(--line)]">
            <h3 className="px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">
              零花销
              <span className="ml-2 normal-case tracking-normal opacity-70">
                一分没花的三种成因：试过被挡回来 · 决定不发 · 该花却停了
              </span>
            </h3>
            <p className="px-4 pb-2 text-[11px] text-[var(--muted)]">
              三段读数各答一种，单位不同，不能相加：第一段数的是**尝试**（被熔断或配速挡回来的也算一次
              尝试，只是没发出去），后两本账一本按**决定**记、一本按**窗口**记。同一个零出现在三段上
              是同一件事的三个侧面，不是三份花销。
            </p>

            <h4 className="px-4 pb-1 pt-2 text-[11px] text-[var(--paper-dim)]">
              试过、被挡回来（逐笔账本的尝试）
            </h4>
            {outcomes.error ? (
              <ReadError what="调用结局" error={outcomes.error} onRetry={outcomes.refresh} />
            ) : !outcomes.data ? (
              <Loading what="调用结局" />
            ) : (
              <Readings
                from={outcomes}
                source={`同源派生投影 state@cursor(token_console).outcomes?hours=${hours}`}
                caveat="这一读取逐笔账本，不是折叠表：折叠只留「失败了几次」，说不出被谁挡下来。区间是它实际读的那一段，不是请求的那一段。同一读还答一件事：成功的调用里有多少次上游真的报了用量——没报的那些 token 记成 0，和真的没花钱在账上是同一行，所以上面的花销合计是下界还是测量，看这一格。"
              >
                <OutcomeBreakdown data={outcomes.data} />
              </Readings>
            )}

            <h4 className="px-4 pb-1 pt-2 text-[11px] text-[var(--paper-dim)]">
              根本没发起（省下账按决定记，判定账按窗口记）
            </h4>
            {account.error ? (
              <ReadError what="决定不花" error={account.error} onRetry={account.refresh} />
            ) : !account.data ? (
              <Loading what="决定不花" />
            ) : (
              <Readings
                from={account}
                source={`同源派生投影 state@cursor(token_console).account?hours=${hours}`}
                caveat="省下账与判定账是两本账，写的东西不一样：省下账一次决定一行（阶段 + 理由），判定账一个调用点一小时一行（被判成什么）。前者的计数单位是「决定」、后者是「窗口」，两栏各说各的，加起来没有意义。这两本账也是唯一说得出「根本没发起」与「本来在花、现在停了」的读数。"
              >
                <SpendAccount data={account.data} />
              </Readings>
            )}
          </div>

          <div>
            <h3 className="px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">谁在花</h3>
            {usage.error ? (
              <ReadError what="模型用量" error={usage.error} onRetry={usage.refresh} />
            ) : !usage.data ? (
              <Loading what="模型用量" />
            ) : actors.length === 0 ? (
              <Empty>
                这段覆盖里没有花销行。看上面「覆盖」那一格：它答的是这段区间折过没有，
                这一格答的是折过的窗口里有没有人用模型。
              </Empty>
            ) : (
              <>
                <Readings
                  from={usage}
                  source={`同源派生投影 state@cursor(token_console).usage?hours=${hours}`}
                  caveat="和上面的柱是同源两次读：两次之间正好折了一个窗口，就会只出现在一边。这里是把窗口加起来，所以它答不出尖峰。上游、协议、环境三个计数点得开，个数就是清单长度——它们来自同一批行，不会一个说十几个、一个只列得出十个。执行者那一个不点开：它的清单就是紧跟着的那张表，带表头、能一路追问到「哪个环境、哪条上游、哪种协议」，在这里再画一遍只会多出一份没有表头的名单。"
                >
                  <DimensionCounts actors={actors} />
                </Readings>
                <ActorTable actors={actors} />
              </>
            )}
          </div>
        </div>
      </section>
    </ViewFrame>
  );
}

const WINDOWS: { hours: number; label: string }[] = [
  { hours: 6, label: '6 小时' },
  { hours: 24, label: '24 小时' },
  { hours: 72, label: '3 天' },
  { hours: 168, label: '7 天' },
  // 「整本折叠账」不在这排按钮里：上面两读里有一读是逐窗口的，按钮选它就会让
  // 60 秒轮询把整本折过的账拉一次（五周就五万多行），而累计那个数只需要按执行者
  // 求和的那一面——它全史也只有几十行。累计在页顶单独一格、单独一条读。
];






/** 秒数说成人话：窗长常常是 30 天，写成 2592000 秒没人会去换算。 */
function spanOf(secs: number): string {
  if (secs <= 0) return '未报';
  if (secs % 86_400 === 0) return `${secs / 86_400} 天`;
  if (secs % 3_600 === 0) return `${secs / 3_600} 小时`;
  if (secs % 60 === 0) return `${secs / 60} 分钟`;
  return `${secs} 秒`;
}

/**
 * 上游配额窗的账：这一窗允许多少、花出去多少、什么时候换窗、池子此刻能不能供。
 *
 * 这一节读的是集群概况里的池快照，不是花销三读的那本折叠账：额度不是花销的
 * 另一种画法，它是花销的上界，而那个上界只存在于持有凭证的网关的内存里，按
 * TTL 发布到共享键值面。四种状态要分得开，界面上各有一句话：
 *
 * - 没有快照：写者没发布过，不能说池子健康；
 * - 有快照但没配速：还没有上游在一个窗里被拒过，没有容量可算，不是额度为 0；
 * - 有配速：允许量、已花、差额、一个整活的预留、窗长与窗尾；
 * - 有配速但各家窗不一样长：允许量照印（它是各家摊平量之和），窗起止三格改说
 *   「没有共同的窗」——取最早起点配最长窗长会印出一个谁都不在的窗尾；
 * - 池不可用：带上游自己说的复位时刻，以及我方下一次去探测的时刻。
 *
 * 允许量是**摊平**后的量，不是官方剩余额度：上游不公布额度，这个数是「上个窗
 * 烧穿前它服务了多少 token」按窗长线性摊到此刻。差额为负不是错误，它表示这一段
 * 花得比摊平位置快，池子会把新的整活压到下一窗再发。
 */
function AllowanceWindow() {
  const { overview } = useServices();
  // 这两格印的是绝对时刻，而「现在」一直在走：已经到过的时刻照原样印成排期，读的
  // 人就会一直等一件不会发生的事。页面只报「它已经过去了」，不猜为什么会过去。
  const now = useNow(30_000);
  const pool = overview.data?.llm_pool ?? null;
  const passed = (iso: string | null): boolean => iso !== null && Date.parse(iso) < now;
  const pace: LlmPaceView | null = pool?.pace ?? null;
  const remaining = pace ? pace.allowance_tokens - pace.spent_tokens : 0;
  // 各家窗不一样长时，快照不报窗（`window_secs` 与起点都为零）：允许量是各家
  // 摊平量之和，窗却不是任何东西的和——「最早起点 + 最长窗长」拼出来的那份窗，
  // 一条上游都不在里面。这种时候不印起止，把读者指到池那一行的复位时刻。
  const mixedWindows = pace !== null && pace.allowance_tokens > 0 && pace.window_secs === 0;
  const windowEnd =
    pace?.window_start_at && pace.window_secs > 0
      ? new Date(new Date(pace.window_start_at).getTime() + pace.window_secs * 1000).toISOString()
      : null;
  const windowExpired = windowEnd !== null && passed(windowEnd);
  // 上游拒绝本窗后，快照把这一窗的 allowance 计为 0、spent 照实报。此时差额
  // 不是「欠了 2.7M 额度」，而是「本窗已经关闭、剩余可用为 0」。
  const windowExhausted =
    pace !== null && pace.allowance_tokens === 0 && pace.spent_tokens > 0;
  const usableRemaining = windowExhausted ? 0 : remaining;

  return (
    <section className="border-b border-[var(--line)]">
      <h2 className="px-4 py-2 text-[11px] uppercase tracking-wider text-[var(--muted)]">
        模型额度窗
        <span className="ml-2 normal-case tracking-normal opacity-70">
          当前窗口读数，不随下方时间范围变化
        </span>
      </h2>
      {overview.error ? (
        <ReadError what="上游池快照" error={overview.error} onRetry={overview.refresh} />
      ) : !overview.data ? (
        <Loading what="上游池快照" />
      ) : !pool ? (
        <p className="px-4 pb-3 text-[11px] text-[var(--warn)]">
          网关没有发布上游池快照——这是「没有读数」，不是「池子健康」：写者可能没起、
          没配共享键值面，或发布的那条键已过 TTL。
        </p>
      ) : (
        <Readings
          from={overview}
          source="同源派生投影 state@cursor(cluster_console).overview → llm_pool"
          caveat="额度窗读的是持有凭证的网关发布的那份快照，不是折叠账。允许量是实测容量按窗长摊平到此刻，不是上游公布的剩余额度——上游不公布。"
        >
          <div className="flex flex-wrap py-2">
            <Reading
              label="模型池"
              value={pool.available ? '可用' : '不可用'}
              tone={pool.available ? 'ok' : 'danger'}
              note={`${pool.pool_size - pool.unavailable_count} / ${pool.pool_size} 条此刻可供${
                pool.min_healthy !== null ? `，声明下限 ${pool.min_healthy}` : '，未声明下限'
              }`}
            />
            {pace ? (
              <>
                <Reading
                  label="本窗状态"
                  value={
                    windowExhausted
                      ? '已用尽'
                      : !pool.available
                        ? '池不可用'
                        : windowExpired
                          ? '快照窗已结束'
                          : '进行中'
                  }
                  tone={windowExhausted ? 'danger' : !pool.available || windowExpired ? 'warn' : 'ok'}
                  note={
                    windowExhausted
                      ? '上游已在当前窗口拒绝配额。允许量按 0 计表示这一窗已关闭，不是实测容量为 0；下一窗开始后重新摊平'
                      : !pool.available
                        ? '池此刻无法服务；即使额度还有余量，新的调用也发不出去'
                        : windowExpired
                          ? '快照里的窗口已经结束，等待下一次发布更新'
                          : '当前窗口仍在放行，额度按实测容量摊到此刻'
                  }
                />
                <Reading
                  label="本窗可用额度"
                  value={pace.allowance_tokens.toLocaleString()}
                  note={
                    windowExhausted
                      ? '上游已拒绝本窗，这一窗不再放行新调用'
                      : windowExpired
                        ? '这一窗已经结束，等待下一窗重新计算'
                        : `实测容量按 ${spanOf(pace.window_secs)} 摊平到此刻`
                  }
                />
                <Reading
                  label="本窗已用"
                  value={pace.spent_tokens.toLocaleString()}
                  tone={remaining < 0 || windowExhausted ? 'warn' : 'plain'}
                  note={windowExpired ? '上一窗内的用量，取自台账' : '同一窗内，取自台账'}
                />
                <Reading
                  label="剩余额度"
                  value={`${usableRemaining < 0 ? '−' : ''}${Math.abs(usableRemaining).toLocaleString()}`}
                  tone={usableRemaining < 0 || windowExhausted || !pool.available ? 'warn' : 'plain'}
                  note={
                    windowExhausted
                      ? '本窗已被上游拒绝，剩余额度按 0 计；不是欠了额度，等下一窗重新摊平'
                      : !pool.available
                        ? '池此刻不可用：额度再宽裕也发不出去，看「模型池」与「上游预计恢复」'
                        : remaining < 0
                          ? '已超过本窗摊平位置：新的任务会被压到下一窗再发'
                          : '本窗摊平位置还剩这么多'
                  }
                />
                <Reading
                  label="单次任务预留"
                  value={pace.reserve_tokens.toLocaleString()}
                  note={
                    pace.reserve_population > 0
                      ? `测自 ${pace.reserve_population} 个已完成的任务`
                      : '最近没有可测的任务，预留量按 0 算'
                  }
                />
                <Reading
                  label="额度窗长度"
                  value={mixedWindows ? '没有共同的窗' : spanOf(pace.window_secs)}
                  tone={mixedWindows ? 'warn' : 'plain'}
                  note={
                    mixedWindows
                      ? `${pace.measured_upstreams} 条上游各量各的窗，长度不同：额度是各家摊平量相加的报表，不是某一家的剩余额度`
                      : `${pace.measured_upstreams} 条上游的实测窗合成这一读`
                  }
                />
                <Reading
                  label="本窗开始"
                  value={
                    mixedWindows ? (
                      '没有共同起点'
                    ) : pace.window_start_at ? (
                      <Moment iso={pace.window_start_at} />
                    ) : (
                      '未报'
                    )
                  }
                  tone={mixedWindows ? 'warn' : 'plain'}
                />
                <Reading
                  label="本窗结束"
                  value={mixedWindows ? '算不出来' : windowEnd ? <Moment iso={windowEnd} /> : '未报'}
                  tone={mixedWindows || windowExpired ? 'warn' : 'plain'}
                  note={
                    mixedWindows
                      ? '各家复位时刻见「上游预计恢复」——用最早起点加最长窗长会得到一个谁都不在的日期'
                      : windowExpired
                        ? '这一窗已经结束，等待下一窗重新摊平'
                        : '本窗结束时间，也是下一窗的开始'
                  }
                />
              </>
            ) : (
              <Reading
                label="额度"
                value="还没有量过整窗"
                tone="warn"
                note="上游第一次以「这一窗用完了」拒绝之前没有容量可算——这不是额度为 0"
              />
            )}
            <Reading
              label="上游预计恢复"
              value={pool.recovery_at ? <Moment iso={pool.recovery_at} /> : '上游没说'}
              tone={passed(pool.recovery_at) ? 'warn' : 'plain'}
              note={
                passed(pool.recovery_at)
                  ? `这个时刻已经过去：它现在是一个已经到过的时刻，不是「什么时候恢复」${pool.quota_window_secs > 0 ? `（嫌疑上游声明的窗长 ${spanOf(pool.quota_window_secs)}）` : ''}`
                  : pool.quota_window_secs > 0
                    ? `嫌疑上游声明的窗长 ${spanOf(pool.quota_window_secs)}`
                    : undefined
              }
            />
            <Reading
              label="下次重试探测"
              value={pool.next_attempt_at ? <Moment iso={pool.next_attempt_at} /> : '无嫌疑上游'}
              tone={passed(pool.next_attempt_at) ? 'warn' : 'plain'}
              note={
                passed(pool.next_attempt_at)
                  ? '这个时刻已经过去：它现在不是排期，是一个已经到过的时刻'
                  : '我方重试的节拍，不是上游的承诺'
              }
            />
            <Reading
              label="最近一次成功调用"
              value={pool.last_served_at ? <Moment iso={pool.last_served_at} /> : '这代进程没见过'}
              note="写快照的进程最后一次真的拿到上游的回应——发出却失败的不算，探测通了也不算；它空了是「这代进程还没成功过」，不是「一件活都没送」"
            />
          </div>
        </Readings>
      )}
    </section>
  );
}
