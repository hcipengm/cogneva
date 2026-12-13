#!/usr/bin/env bash
# lane: static
# check-web-token-panel.sh 的判据：令牌花销那条路由必须有一格**从入口可达、
# 且被渲染出来**的消费者，而那一屏必须读响应的覆盖端点。
#
# 这条规则要防的坏法是**静默**的：路由在、契约测试绿、账上那行读 landed，
# 而整块面板可以消失而不让任何东西失败（那一行的字面量就是路由自己的路径串）。
# 所以夹具的形状是「一条完整的链」，然后**逐段剪断**，每剪一段必须红：
#   - 剪掉路径声明      → 前端这一侧没有声明这条读面
#   - 剪掉调用点        → 没有活的外部消费者
#   - 只 import 不渲染  → 没有一格渲染出来的组件用到它
#   - 剪掉覆盖端点      → 会把「这段没折叠」显示成「这期间没花销」
#   - 把她挪到不可达文件 → 死文件里的调用点不算消费者
# 每段改动都先确认**落到了文件上**（否则「改动没生效」与「门没抓住」不可区分）。
#
# 后三段判的是另外三件事，坏起来同样是静默的：额度窗整段消失（花销面答得出「花了
# 多少」却答不出「还够不够」）、时区名消失（本地时刻被当成 UTC 读）、执行者的名字
# 与网关的闭集各写各的（新名字被报成笔误，旧名字的读法永远不上屏）、两族的族员
# 与 `cog_core::roles` 各写各的（屏上的闭集总数比真正会调用模型的角色多出或少掉几个）。
#
# 最后一条断言是在**真树**上跑：夹具全绿而真树红，说明这条门只是在测自己。
# red-case: 剪掉路径声明 / 调用点 / 渲染 / 覆盖端点 → 每剪一段必红
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "${here}/../../.." && pwd)"
checker="${repo}/deploy/scripts/check-web-token-panel.sh"
fail() { echo "FAIL: $*"; exit 1; }

[ -x "${checker}" ] || fail "not executable: ${checker}"

work="$(mktemp -d)"
trap 'rm -rf "${work}"' EXIT

# ── 夹具：一条从入口到面板的链 ──
fixture() {
  rm -rf "${work}/web" "${work}/crates"
  mkdir -p "${work}/web/src/api" "${work}/web/src/hooks" "${work}/web/src/overlay" \
    "${work}/web/src/topology" "${work}/web/src/ui" "${work}/web/src/styles" \
    "${work}/web/src/observability" "${work}/crates/cog-gateway/src" \
    "${work}/crates/cog-core/src"
  # 执行者的闭集：第 7 段跨这条边界比名单，所以夹具两侧都要有。
  cat >"${work}/crates/cog-gateway/src/actor_labels.rs" <<'EOF'
pub const ACTOR_LABELS: &[&str] = &[
    "eval",
    "memory",
];

pub const ACTOR_LABEL_PREFIXES: &[&str] = &["agent:", "self_review:"];

/// Where a caller that declared no usable actor lands.
pub const UNKNOWN_ACTOR: &str = "unknown";
EOF
  # 两族的族员：`agent:<角色>` / `self_review:<角色>` 的族员是角色名，正本是
  # `cog_core::roles::ALL` 减掉 `external-worker`（那是靠心跳占位的登记角色，
  # 从不以 agent 身份调用模型）。夹具里少了这一侧，第 43 段起就没有可比的正本。
  cat >"${work}/crates/cog-core/src/roles.rs" <<'EOF'
pub const PLANNER: &str = "planner";

pub const GENERATOR: &str = "generator";

pub const EXTERNAL_WORKER: &str = "external-worker";

pub const ALL: &[&str] = &[PLANNER, GENERATOR, EXTERNAL_WORKER];
EOF
  cat >"${work}/web/src/topology/format.ts" <<'EOF'
export function localZoneLabel(): string {
  return 'UTC+8';
}
EOF
  cat >"${work}/web/src/main.tsx" <<'EOF'
import App from './App';
render(<App />);
EOF
  cat >"${work}/web/src/App.tsx" <<'EOF'
import { TokenPanel } from './overlay/TokenPanel';
export default function App() {
  return <TokenPanel />;
}
EOF
  # 这一屏的骨架与真树同形：额度窗与累计在页顶（不随窗口变），下面一整组按窗口
  # ——花销 / 零花销（结局＋两本旁账）/ 谁在花（一张两级表）。夹具要是只有一条扁平
  # 的 div，第 9~12 段就没有可判的形状。
  cat >"${work}/web/src/overlay/TokenPanel.tsx" <<'EOF'
import { useUsage, useSeries, useOutcomes, useAccount, usePool } from '@/hooks/useUsage';
import { localZoneLabel } from '@/topology/format';
import { Note } from '@/ui/Note';
import { cacheWriteLanding } from '@/observability/usageRows';
import { ActorTable } from './ActorTable';

const WINDOWS = [{ hours: 6, label: '6 小时' }];
const ACTOR_MEANINGS: Record<string, string> = {
  eval: '评测跑批',
  memory: '记忆读写',
  unknown: '没声明自己是谁',
};
export const AGENT_ROLES = ['planner', 'generator'];
export const ACTOR_FAMILY_PREFIXES = ['agent:', 'self_review:'] as const;
const UNKNOWN_ORIGIN = 'unknown';
const UNKNOWN_ACTOR_NAME = 'unknown';
const ACTOR: Dimension = {
  isPlaceholder: (value) => value === UNKNOWN_ACTOR_NAME,
};
const UPSTREAM: Dimension = {
  isPlaceholder: (value) => value === '-',
};
const API_STYLE: Dimension = {
  isPlaceholder: (value) => value === '-',
};
const ORIGIN: Dimension = {
  isPlaceholder: (value) => value === UNKNOWN_ORIGIN,
};
const DIMENSIONS = [ACTOR, UPSTREAM, API_STYLE, ORIGIN];
function registeredButAbsent(list: Member[], dim: Dimension): string[] {
  return Object.keys(dim.registry).filter(
    (value) => !seen.has(value) && !(dim.isPlaceholder?.(value) ?? false)
  );
}
function AllowanceWindow({ pool }: { pool: unknown }) {
  return <div>{String(pool)}</div>;
}
function OutcomeBreakdown() {
  return <div />;
}
function SpendAccount() {
  return <div />;
}
export function TokenPanel() {
  const { usage } = useUsage();
  const series = useSeries();
  const outcomes = useOutcomes();
  const account = useAccount();
  const pool = usePool().llm_pool ?? null;
  const pace = pool?.pace ?? null;
  const landing = cacheWriteLanding(pool);
  return (
    <div>
      <div>{counted.length}</div>
      <div>{landing.at}</div>
      <div>{usage?.covered_since}{series?.covered_until}{outcomes?.since}{outcomes?.until}{account?.since}{account?.until}</div>
      <AllowanceWindow pool={pace} />
      <h2>累计</h2>
      <section>
        <div>
          {WINDOWS.map((option) => (
            <button key={option.hours}>{option.label}</button>
          ))}
          <span>下面三块（花销 / 零花销 / 谁在花）都跟着它变，上面两节不跟</span>
        </div>
        <h3>花销</h3>
        <div>
          <h3>零花销</h3>
          <p>三段的单位不同，不能相加。</p>
          <OutcomeBreakdown />
          <SpendAccount />
        </div>
        <div>
          <h3>谁在花</h3>
          <div className="rail py-2 pr-4">{ACTOR_MEANINGS.eval}</div>
          <ActorTable actors={[]} />
          <Note text="四格合起来才是唯一的一行">?</Note>
        </div>
      </section>
      <span>{pace ?? "?"} {localZoneLabel()} {ACTOR_MEANINGS.eval}</span>
    </div>
  );
}
EOF
  cat >"${work}/web/src/ui/Note.tsx" <<'EOF'
export function Note({ text, children }: { text: string; children?: unknown }) {
  return (
    <span role="note" onMouseEnter={() => {}} onFocus={() => {}}>
      {children}
      <span className="note-panel">{text}</span>
    </span>
  );
}
EOF
  cat >"${work}/web/src/styles/tokens.css" <<'EOF'
.note-panel {
  position: fixed;
  user-select: text;
}
.rail {
  border-left: 1px solid var(--line);
  padding-left: calc(1rem - 1px);
}
.grid-table > thead > tr > th:first-child,
.grid-table > tbody > tr > td:first-child {
  padding-left: 0;
}
EOF
  cat >"${work}/web/src/observability/usageRows.ts" <<'EOF'
export function actorTotals(actors: unknown[]): unknown[] {
  return actors;
}
export function cacheFormula(style: string, input: number, cached: number): string {
  return `${style} ${input} ${cached}`;
}
export function hitRate(input: number, cached: number): string {
  return `${cached}/${input + cached}`;
}
export function cacheWrite(rows: any[]): number | null {
  if (rows.length === 0) return null;
  let total = 0;
  for (const row of rows) {
    const value = row.tokens_cache_created;
    if (value === null || value === undefined) return null;
    total += value;
  }
  return total;
}
export function cacheWriteValue(rows: any[]): string {
  const tokens = cacheWrite(rows);
  if (tokens !== null) return tokens.toLocaleString();
  return rows.every((row: any) => row.api_style !== 'anthropic') ? '这家不报' : '还没进账';
}
export function cacheWriteNote(rows: any[]): string {
  const tokens = cacheWrite(rows);
  if (tokens === null) {
    return '这一半要等一次成功调用把用量带回来才有数（现网镜像还没有这一列）';
  }
  const readBack = rows.reduce((sum, row) => sum + (row.tokens_cached ?? 0), 0);
  if (tokens === 0 && readBack > 0) {
    return '没有写过的缓存读不回来，所以这个 0 不是「这段没建过缓存」';
  }
  return '上游报的缓存写入量';
}
export function cacheWriteLanding(
  pool: any,
  now: number = Date.now()
): { at: string | null; basis: string; note: string } {
  const recovery = pool?.recovery_at ?? null;
  const probe = pool?.next_attempt_at ?? null;
  const at =
    [recovery, probe].filter((t: string | null) => t !== null && Date.parse(t) > now)[0] ?? null;
  return { at, basis: '上游自述复位', note: '这一半要等一次成功调用' };
}
EOF
  # 两级表：一张表、两级行、列宽一处定义、失败格无条件出现。
  cat >"${work}/web/src/overlay/ActorTable.tsx" <<'EOF'
import { Fragment } from 'react';
import { actorTotals, cacheFormula, cacheWriteNote, cacheWriteValue, hitRate } from '@/observability/usageRows';
import { Note } from '@/ui/Note';

const W = {
  actor: '17rem',
  share: '6.5rem',
  calls: '5.5rem',
  failed: '5rem',
  input: '7rem',
  output: '7rem',
  cached: '7rem',
  rate: '7.5rem',
  per: '7rem',
  latency: '5.5rem',
};

function registeredActorNames(): string[] {
  return ['eval', 'memory'];
}

export function ActorTable({ actors }: { actors: any[] }) {
  const groups = actorTotals(actors) as any[];
  const grand = groups.reduce((sum: number, group: any) => sum + group.input + group.output, 0);
  const spenders = groups.filter((group: any) => group.input + group.output > 0);
  const absent = registeredActorNames();
  return (
    <div>
      <div aria-hidden>
        {spenders.map((group: any) => (
          <span key={group.actor} style={{ width: `${((group.input + group.output) / grand) * 100}%` }} />
        ))}
      </div>
      <table className="grid-table">
        <thead>
          <tr>
            <th style={{ width: W.actor }}>执行者</th>
            <th style={{ width: W.share }}>占比</th>
            <th style={{ width: W.calls }}>调用</th>
            <th style={{ width: W.failed }}>失败</th>
            <th style={{ width: W.input }}>输入</th>
            <th style={{ width: W.output }}>输出</th>
            <th style={{ width: W.cached }}>缓存</th>
            <th style={{ width: W.rate }}>缓存写入</th>
            <th style={{ width: W.rate }}>缓存占比</th>
            <th style={{ width: W.per }}>每调用输入</th>
            <th style={{ width: W.latency }}>均耗</th>
          </tr>
        </thead>
        <tbody>
          {groups.map((group: any) => (
            <Fragment key={group.actor}>
              <tr>
                <td>{group.actor}</td>
                <td>{group.calls}</td>
                <td>{group.failed}</td>
                <td>
                  <Note text={cacheWriteNote(group.rows)}>{cacheWriteValue(group.rows)}</Note>
                </td>
                <td>
                  <Note text={cacheFormula(group.styles.join('、'), group.input, group.cached)}>{hitRate(group.input, group.cached)}</Note>
                </td>
                <td>
                  <Note text={perCallNote(group.input, group.calls)}>{group.calls}</Note>
                </td>
                <td>
                  <Note text={`Σ(每行均耗 × 该行调用) = ${group.latencyWeighted}`}>ms</Note>
                </td>
              </tr>
              {group.rows.map((row: any) => (
                <tr key={row.upstream}>
                  <td>{row.upstream}</td>
                </tr>
              ))}
            </Fragment>
          ))}
          {absent.map((name) => (
            <tr key={name}>
              <td>{name}</td>
              <td colSpan={10}>本窗口没有调用</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function perCallNote(tokens: number, calls: number): string {
  return `${tokens} / ${calls} 次调用`;
}
EOF
  # 环境那一维的闭集住在这份契约里：第 8 段要跨这条边界比占位符的字面量。
  mkdir -p "${work}/crates/cog-core/src/contract"
  cat >"${work}/crates/cog-core/src/contract/usage_ledger.rs" <<'EOF'
pub enum LlmOrigin {
    Unknown,
}

impl LlmOrigin {
    pub fn as_str(self) -> &'static str {
        match self {
            LlmOrigin::Unknown => "unknown",
        }
    }
}
EOF
  cat >"${work}/web/src/hooks/useUsage.ts" <<'EOF'
import { getTokenUsage, getTokenUsageSeries, getTokenOutcomes, getTokenAccount, getClusterOverview } from '@/api/client';
export function useUsage() {
  return getTokenUsage(24);
}
export function useSeries() {
  return getTokenUsageSeries(24);
}
export function useOutcomes() {
  return getTokenOutcomes(24);
}
export function useAccount() {
  return getTokenAccount(24);
}
export function usePool() {
  return getClusterOverview(24);
}
EOF
  cat >"${work}/web/src/api/client.ts" <<'EOF'
export const PATH = '/api/v1/observability/token-usage';
export const SERIES = '/api/v1/observability/token-usage/series';
export const OUTCOMES = '/api/v1/observability/token-usage/outcomes';
export const ACCOUNT = '/api/v1/observability/token-usage/account';
export async function getTokenUsage(hours: number) {
  return fetch(`${PATH}?hours=${hours}`);
}
export async function getTokenUsageSeries(hours: number) {
  return fetch(`${SERIES}?hours=${hours}`);
}
export async function getTokenOutcomes(hours: number) {
  return fetch(`${OUTCOMES}?hours=${hours}`);
}
export async function getTokenAccount(hours: number) {
  return fetch(`${ACCOUNT}?hours=${hours}`);
}
EOF
}

# 跑门禁，要求 rc==1 且判词里出现 <substr>
expect_red() {
  local name="$1" substr="$2" got=0
  bash "${checker}" "${work}" >"${work}/out" 2>&1 || got=$?
  [ "${got}" -eq 1 ] || { cat "${work}/out" >&2; fail "${name}: exit ${got}, wanted 1"; }
  grep -qF "${substr}" "${work}/out" || {
    cat "${work}/out" >&2
    fail "${name}: 判词里没有「${substr}」"
  }
}

expect_green() {
  local name="$1" got=0
  bash "${checker}" "${work}" >"${work}/out" 2>&1 || got=$?
  [ "${got}" -eq 0 ] || { cat "${work}/out" >&2; fail "${name}: exit ${got}, wanted 0"; }
}

# 改完先确认改动真的落到了文件上，再判红。
confirm() {
  grep -qF "$2" "$1" || fail "改动没落到 ${1#${work}/}：找不到「$2」"
}

# 未改动的夹具：整条链在，必须绿。
fixture
expect_green "完整链路"

# 1. 剪掉路径声明。
fixture
sed -i "s#'/api/v1/observability/token-usage'#'/api/v1/observability/usage'#" "${work}/web/src/api/client.ts"
confirm "${work}/web/src/api/client.ts" "/usage'"
expect_red "没有路径声明" "没有声明这条读面的路径"

# 2. 剪掉调用点（函数还在，没人调）。
fixture
cat >"${work}/web/src/hooks/useUsage.ts" <<'EOF'
import { getTokenUsage } from '@/api/client';
export function useUsage() {
  return { usage: null, refresh: () => {} };
}
export const unused = getTokenUsage;
EOF
confirm "${work}/web/src/hooks/useUsage.ts" "export const unused"
expect_red "没有调用点" "没有活的外部消费者"

# 3. 只 import、不渲染。
fixture
cat >"${work}/web/src/App.tsx" <<'EOF'
import { TokenPanel } from './overlay/TokenPanel';
export default function App() {
  return <div />;
}
EOF
confirm "${work}/web/src/App.tsx" "return <div />"
expect_red "只 import 不渲染" "没有一格渲染出来的组件用到它"

# 4. 剪掉区间字段（三条读面那几格都拿掉：任何一处读到它都会让这一门绿）。
fixture
sed -i 's/{usage?.covered_since}{series?.covered_until}{outcomes?.since}{outcomes?.until}{account?.since}{account?.until}/花销/' "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "花销"
expect_red "没读区间字段" "没有读它实际答出的区间"

# 5. 调用点挪到一个没人 import 的文件里：不可达的调用点不算消费者。
fixture
cat >"${work}/web/src/hooks/useUsage.ts" <<'EOF'
export function useUsage() {
  return null;
}
EOF
cat >"${work}/web/src/orphan.tsx" <<'EOF'
import { getTokenUsage } from '@/api/client';
export function Orphan() {
  getTokenUsage(24);
  return <div />;
}
EOF
confirm "${work}/web/src/orphan.tsx" "getTokenUsage(24)"
expect_red "不可达的调用点" "没有活的外部消费者"

# 6. 入口什么也不 import：可达集里只剩入口自己，消费者自然不在里面。
fixture
printf 'export const nothing = 1;\n' >"${work}/web/src/main.tsx"
confirm "${work}/web/src/main.tsx" 'export const nothing'
expect_red "入口不接任何东西" "没有活的外部消费者"

# 7. 第二条读面（按窗口分行）被剪掉，第一条还在：整块时间轴可以不留痕迹地消失，
#    而第一条读面一律绿。这一条判的是「两条各判一遍」这件事本身。
fixture
cat >"${work}/web/src/hooks/useUsage.ts" <<'EOF'
import { getTokenUsage, getTokenOutcomes, getTokenAccount } from '@/api/client';
export function useUsage() {
  return getTokenUsage(24);
}
export function useSeries() {
  return null;
}
export function useOutcomes() {
  return getTokenOutcomes(24);
}
export function useAccount() {
  return getTokenAccount(24);
}
EOF
confirm "${work}/web/src/hooks/useUsage.ts" "return null"
expect_red "只剩第一条读面" "getTokenUsageSeries"

# 8. 结局那一条读面被剪掉，另外两条还在：花销面会一直显示「没花多少」，
#    而「为什么没花」那一块可以整块消失。这一条判的是第三条读面各判一遍。
fixture
cat >"${work}/web/src/hooks/useUsage.ts" <<'EOF'
import { getTokenUsage, getTokenUsageSeries, getTokenAccount } from '@/api/client';
export function useUsage() {
  return getTokenUsage(24);
}
export function useSeries() {
  return getTokenUsageSeries(24);
}
export function useOutcomes() {
  return null;
}
export function useAccount() {
  return getTokenAccount(24);
}
EOF
confirm "${work}/web/src/hooks/useUsage.ts" "return null"
expect_red "只剩前两条读面" "getTokenOutcomes"

# 9. 省下账与判定账被剪掉，另外三条还在：「根本没发起」与「本来在花、现在停了」
#    这两句话会整块消失，而那三种零花销从此只有一种读得出来。这一条判的是
#    第四条读面各判一遍——它和前三条答的不是同一件事，所以不能由它们代判。
fixture
cat >"${work}/web/src/hooks/useUsage.ts" <<'EOF'
import { getTokenUsage, getTokenUsageSeries, getTokenOutcomes } from '@/api/client';
export function useUsage() {
  return getTokenUsage(24);
}
export function useSeries() {
  return getTokenUsageSeries(24);
}
export function useOutcomes() {
  return getTokenOutcomes(24);
}
export function useAccount() {
  return null;
}
EOF
confirm "${work}/web/src/hooks/useUsage.ts" "return null"
expect_red "只剩前三条读面" "getTokenAccount"

# 10. 额度窗整段剪掉：花销面仍答得出「花了多少」，却答不出「这一窗还剩多少、
#     什么时候换窗」——那两格在订阅制上游没有单价可乘，它们就是成本读数本身。
#     上面九条此时全绿：路由在、调用点在、区间字段也在。
fixture
sed -i 's/usePool().llm_pool ?? null/null/' "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "const pool = null;"
expect_red "没读额度窗" "没有读上游额度窗"

# 11. 只留池子、剪掉 `.pace`：快照照样读、池子照样显示「可用」，而「这一窗还剩
#     多少」无声地没了。这一条判的是那两半各判一遍，不是「读了 llm_pool 就算数」。
#     判词固定报两半（`缺 llm_pool, .pace`，不论实际缺哪一个），所以这里只认那句
#     「没有读上游额度窗」，认不到具体字段名。
fixture
sed -i 's/const pace = pool?.pace ?? null;/const pace = pool ?? null;/' "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "const pace = pool ?? null;"
expect_red "读了池子没读窗" "没有读上游额度窗"

# 12. 时区名剪掉：面板照样画柱、照样给读数，而每一个时刻都是浏览器按本地时区
#     渲染的，账本与日志是 UTC。差八小时的时候同一件事在两处写成两个时刻，读的
#     人只能得出「其中一个错了」——现场已经这样误判过一次。
fixture
sed -i 's/ {localZoneLabel()}//' "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" 'pace ?? "?"} {ACTOR_MEANINGS.eval}'
expect_red "没有时区调用点" "有定义但没有调用点"

# 13. 时区定义剪掉、调用点还在：名字从别的文件里来不了，那个调用点读的是空。
fixture
printf 'export const nothing = 1;\n' >"${work}/web/src/topology/format.ts"
confirm "${work}/web/src/topology/format.ts" 'export const nothing'
expect_red "没有时区定义" "没有地方定义 localZoneLabel()"

# 14. 闭集添了一个执行者、这一屏没有它的读法：那个名字会显示成「不在网关登记的
#     闭集里，可能是新调用方或写错了名字」——一次正常的扩词被报成一次事故。
fixture
sed -i 's/    "memory",/    "memory",\n    "wiki",/' "${work}/crates/cog-gateway/src/actor_labels.rs"
confirm "${work}/crates/cog-gateway/src/actor_labels.rs" '"wiki"'
expect_red "闭集多一个名字" "这一屏没有它的读法"

# 15. 反向：这一屏留着一个闭集里没有的名字。那段读法再也不会出现在任何一行上，
#     而它看起来仍然是对的——两份名单各写各的，谁也不会红第二遍。
fixture
sed -i "s/  unknown: '没声明自己是谁',/  unknown: '没声明自己是谁',\n  planner: '计划者',/" "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" 'planner:'
expect_red "闭集少一个名字" "里没有这个名字"

# 16. 环境那一维不再声明谁是占位符：`unknown` 会重新被数成一个环境，屏幕上
#     「环境有 N 个」里就有一个指向不存在的地方。
fixture
sed -i '/isPlaceholder: (value) => value === UNKNOWN_ORIGIN,/d' "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "const ORIGIN: Dimension = {"
expect_red "环境维没标占位符" "ORIGIN 没有声明谁是占位符"

# 17. 屏上抄的那个字面量与代码里那一臂漂开：屏幕不再认得出占位符，个数多出一个，
#     而两边各自看起来都对。
fixture
sed -i "s/const UNKNOWN_ORIGIN = 'unknown';/const UNKNOWN_ORIGIN = 'unattributed';/" \
  "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "unattributed"
expect_red "占位符字面量漂开" "两边漂开时屏幕不再认得出这个占位符"

# 18. 「登记了但本窗口没出现」那一段不剔占位符：`unknown` 会被列成「本窗口没有
#     调用」的环境，而它根本不是环境——正好把要分开的两件事合回去。
fixture
sed -i 's/(value) => !seen.has(value) \&\& !(dim.isPlaceholder?.(value) ?? false)/(value) => !seen.has(value)/' \
  "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "(value) => !seen.has(value)"
expect_red "缺席清单不剔占位符" "没有剔除占位符"

# 19. 那个数退回折叠表的每一行：占位符又被数成成员。这一条与上一条判的是两件事
#     ——一条判「清单剔了没有」，一条判「数是从哪一列来的」。
fixture
sed -i 's|<div>{counted.length}</div>|<div>{list.length}</div>|' \
  "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "<div>{list.length}</div>"
expect_red "计数退回全量" "又退回成 {list.length} 了"

# 20. DOM 元素上又出现原生 title=：提示框选不中、复制不了，而这一屏的每一句解释
#     都是要贴进工单的。组件自己的 title 参数（可见标题）不算，iframe 的无障碍
#     title 也不算——这一条判的是「提示框退回去了没有」。
fixture
sed -i 's|<span>{pace ??|<span title="读数来自折叠账">{pace ??|' "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" 'title="读数来自折叠账"'
expect_red "原生 title 回来了" "DOM 元素上又出现了原生 title="

# 21. 注释组件不再画成页面内的面板：它退回成一个只有文字的壳，选不中、复制不了。
fixture
sed -i 's/role="note"/role="tip"/' "${work}/web/src/ui/Note.tsx"
confirm "${work}/web/src/ui/Note.tsx" 'role="tip"'
expect_red "注释不再是面板" "注释组件缺"

# 22. 面板的规则丢了「能选中」：面板照样浮出来，而里面的字拖不动。
fixture
sed -i '/user-select: text/d' "${work}/web/src/styles/tokens.css"
confirm "${work}/web/src/styles/tokens.css" "position: fixed"
expect_red "面板选不中" "缺 user-select: text"

# 23. 注释组件整个删掉：下一句要解释的话只能退回成 title=。
fixture
rm "${work}/web/src/ui/Note.tsx"
[ -f "${work}/web/src/ui/Note.tsx" ] && fail "删不掉 ${work}/web/src/ui/Note.tsx"
expect_red "没有注释组件" "可达图里没有导出 Note 的组件"

# 24. 窗口按钮挪回页头（额度窗与累计之上）：那两节一个是当刻快照、一个是整本
#     折叠账，都不随窗口变；按钮罩住它们等于说它们也会变。
fixture
sed -i '/<AllowanceWindow pool={pace} \/>/d' "${work}/web/src/overlay/TokenPanel.tsx"
sed -i 's|</section>|</section><AllowanceWindow pool={pace} />|' "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" '</section><AllowanceWindow pool={pace} />'
expect_red "窗口按钮挪回页头" "窗口按钮排在了"

# 25. 组头那句话删掉：按钮还在组头上，但「下面哪几块跟、上面哪几节不跟」没有了，
#     读的人按下 6 小时只能自己猜哪些数字变了。
fixture
sed -i '/都跟着它变，上面两节不跟/d' "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "<h3>花销</h3>"
expect_red "组头没写哪几块跟" "窗口那一排没有那句话"

# 26. 两级行拆成两张表：列宽与对齐只能靠两处手抄，迟早对不上。
fixture
sed -i 's|<table className="grid-table">|<table className="grid-table"></table><table className="grid-table">|' \
  "${work}/web/src/overlay/ActorTable.tsx"
confirm "${work}/web/src/overlay/ActorTable.tsx" "</table><table"
expect_red "两张表" "两级行不在同一张表里"

# 27. 一级行点不开到四格行：同一个执行者换过几条线路，这一屏上就没有地方说了。
fixture
sed -i 's/group.rows.map(/group.rows.forEach(/' "${work}/web/src/overlay/ActorTable.tsx"
confirm "${work}/web/src/overlay/ActorTable.tsx" "group.rows.forEach("
expect_red "点不开到四格行" "一级行点不开到四格行"

# 28. 失败那一格退回成条件渲染：零失败的行走少一格，它后面的数字整体左移一列。
fixture
sed -i 's|<td>{group.failed}</td>|<td>{group.failed > 0 \&\& group.failed}</td>|' \
  "${work}/web/src/overlay/ActorTable.tsx"
confirm "${work}/web/src/overlay/ActorTable.tsx" "group.failed > 0 && group.failed"
expect_red "失败格条件渲染" "失败那一格又变成条件渲染"

# 29. 一级行的缓存占比又按协议让步：记账面已经归一，分母 `input + cached` 两个协议面
#     一样；让步说明有人把「逐协议挑分母」的旧写法写回来了。
fixture
sed -i "s|>{hitRate(group.input, group.cached)}<|>{group.styles.length === 1 ? hitRate(group.input, group.cached) : '分协议见下'}<|" \
  "${work}/web/src/overlay/ActorTable.tsx"
confirm "${work}/web/src/overlay/ActorTable.tsx" "group.styles.length === 1"
expect_red "缓存占比按协议让步" "缓存占比又按协议让步了"

# 30. 合计再算一遍：分摊条、一级行、占比的分母各算各的，迟早各说各的。
fixture
sed -i 's|  const grand = groups.reduce|  const again = actorTotals(actors);\n  const grand = groups.reduce|' \
  "${work}/web/src/overlay/ActorTable.tsx"
confirm "${work}/web/src/overlay/ActorTable.tsx" "const again = actorTotals(actors);"
expect_red "合计算两遍" "合计算了"

# 31. 判定账被挪到「谁在花」后面：同一件事的三条腿被拆成两节，少了哪一块，剩下的
#     两种零花销就会读成同一件事。
fixture
sed -i '/^          <SpendAccount \/>$/d' "${work}/web/src/overlay/TokenPanel.tsx"
sed -i 's|          <ActorTable actors={\[\]} />|          <ActorTable actors={[]} />\n          <SpendAccount />|' \
  "${work}/web/src/overlay/TokenPanel.tsx"
awk '/<SpendAccount \/>/{a=NR} /<ActorTable/{t=NR} END{exit !(a>t)}' \
  "${work}/web/src/overlay/TokenPanel.tsx" || fail "改动没落到 TokenPanel.tsx：SpendAccount 没挪到谁在花之后"
expect_red "判定账被隔开" "被「谁在花」隔到了后面"

# 32. 那句「单位不同、不能相加」删掉：尝试次数、决定次数、窗口个数并排在一起，
#     读者会把它当成一份花销去加。
fixture
sed -i '/不能相加/d' "${work}/web/src/overlay/TokenPanel.tsx"
grep -qF "不能相加" "${work}/web/src/overlay/TokenPanel.tsx" && fail "改动没落到 TokenPanel.tsx：不能相加 还在"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "<h3>零花销</h3>"
expect_red "没写不能相加" "没有写清三段的单位不同"

# 33. 缓存写入那一半不再印：命中为 0 的两种成因（压根没让上游写 / 前缀每发都变）
#     从此只有一种读得出来，而它们的修法相反。
fixture
sed -i 's/<Note text={cacheWriteNote(group.rows)}>{cacheWriteValue(group.rows)}<\/Note>/—/' \
  "${work}/web/src/overlay/ActorTable.tsx"
confirm "${work}/web/src/overlay/ActorTable.tsx" "—"
expect_red "没印缓存写入" "没有哪一屏印出缓存写入那一半"

# 34. 调用点把缺读数补成 0：屏上再也分不开「上游说它没写」与「没量过」。
fixture
sed -i 's|<Note text={cacheWriteNote(group.rows)}>|<Note text={String(group.rows[0]?.tokens_cache_created ?? 0)}>|' \
  "${work}/web/src/overlay/ActorTable.tsx"
confirm "${work}/web/src/overlay/ActorTable.tsx" "tokens_cache_created ?? 0"
expect_red "调用点补零" "补成了 0"

# 35. 聚合那一层把「没量到」判成了 0：组里有一行没报时，它会把报了的几行加起来，
#     得到一个像模像样、却只盖住半张窗的数。
fixture
sed -i 's/    if (value === null || value === undefined) return null;/    total += value ?? 0;/' \
  "${work}/web/src/observability/usageRows.ts"
confirm "${work}/web/src/observability/usageRows.ts" "total += value ?? 0;"
expect_red "聚合层补零" "cacheWrite() 没有把「没量到」判成 null"

# 36. 缺读数的说明里删掉「这一半要等一次成功调用」：整片「还没进账」读起来就像
#     采集坏了，读者会去查一条不存在的采集线，而它是账上的事实。
fixture
sed -i 's/这一半要等一次成功调用把用量带回来才有数（现网镜像还没有这一列）/这一半还没进账（现网镜像还没有这一列）/' \
  "${work}/web/src/observability/usageRows.ts"
confirm "${work}/web/src/observability/usageRows.ts" "这一半还没进账（现网镜像还没有这一列）"
expect_red "空着没说出在等什么" "没有说出「这一半要等一次成功调用才落账」"

# 37. 「下一次可能进账」那一格从屏上消失：这一半空着的时候，读者只剩「还没进账」
#     一句，答不出什么时候才可能有数。
fixture
sed -i '/<div>{landing.at}<\/div>/d' "${work}/web/src/overlay/TokenPanel.tsx"
sed -i '/cacheWriteLanding(pool)/d' "${work}/web/src/overlay/TokenPanel.tsx"
grep -qF "cacheWriteLanding(" "${work}/web/src/overlay/TokenPanel.tsx" \
  && fail "改动没落到 TokenPanel.tsx：cacheWriteLanding 的调用点还在"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "llm_pool"
expect_red "没印下次进账" "没有哪一屏把「下一次可能进账」印出来"

# 38. 把「下一次可能进账」写成常量：复位时刻是上游自己说的、随时会变，写死的那个
#     过了就成假读数，而且不会有任何东西红。
fixture
sed -i "s/return { at, basis: '上游自述复位'/return { at: '2026-11-02T15:28:00Z', basis: '上游自述复位'/" \
  "${work}/web/src/observability/usageRows.ts"
confirm "${work}/web/src/observability/usageRows.ts" "2026-11-02T15:28:00Z"
expect_red "下次进账写死日期" "写死了日期"

# 39. 快照里的时刻不跟现在比：快照能活到几小时，写它的进程停摆后「下次探测」
#     会一直停在一个过去的日子上，而屏上它还是一句排期。
fixture
sed -i 's/Date.parse(t) > now/true/' "${work}/web/src/observability/usageRows.ts"
grep -qF "Date.parse(t) > now" "${work}/web/src/observability/usageRows.ts" \
  && fail "改动没落到 usageRows.ts：时刻与现在的比较还在"
confirm "${work}/web/src/observability/usageRows.ts" "cacheWriteLanding"
expect_red "时刻没跟现在比" "没有拿快照里的时刻跟现在比"

# 40. 正文格再写一遍宽：宽度挂在表头上、正文跟着列走才是单点。正文自己再取一次
#     W，两级行就分成两套宽度——第一条长内容的行会把整列挤偏，而且两边都对、
#     只是不一样。
fixture
sed -i 's|<td>{group.actor}</td>|<td style={{ width: W.actor }}>{group.actor}</td>|' \
  "${work}/web/src/overlay/ActorTable.tsx"
confirm "${work}/web/src/overlay/ActorTable.tsx" "<td style={{ width: W.actor }}>"
expect_red "正文格写了宽" "列宽没有单点定义"

# 41. 用了 `rail` 的块又自己写一处左边距：竖线来自一处、内边距来自另一处，两块
#     差几像素——单看每一块都对，并排看就是没对齐。这正是这一屏原来的样子。
fixture
sed -i 's|<div className="rail py-2 pr-4">|<div className="rail py-2 pl-3 pr-4">|' \
  "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" 'className="rail py-2 pl-3 pr-4"'
expect_red "左轨又写一遍" "又写了"

# 42. 表首列归零那条规则删掉：格子自带的 10px 内边距叠在容器的 gutter 上，第一列
#     比它上方的标题右移一格，而屏上不会有任何东西报错。
fixture
sed -i '/grid-table > thead > tr > th:first-child/,/^}/d' \
  "${work}/web/src/styles/tokens.css"
grep -qF "td:first-child" "${work}/web/src/styles/tokens.css" \
  && fail "改动没落到 tokens.css：首列归零那条规则还在"
confirm "${work}/web/src/styles/tokens.css" ".rail {"
expect_red "表首列没归零" "没有把表首列的左边距归零"

# 43. 角色的正本少一个族员、屏上还列着它：屏上的「闭集共 N 个」比平台真正会
#     以 agent 身份调模型的角色多一个，而那个名字在表里永远「本窗口没有调用」。
fixture
sed -i 's/^pub const ALL: &\[&str\] = &\[PLANNER, GENERATOR, EXTERNAL_WORKER\];/pub const ALL: \&[\&str] = \&[PLANNER, EXTERNAL_WORKER];/' \
  "${work}/crates/cog-core/src/roles.rs"
confirm "${work}/crates/cog-core/src/roles.rs" "&[PLANNER, EXTERNAL_WORKER]"
expect_red "族员名单漂了" "族员名单漂了"

# 44. 前缀的正本少一族、屏上还画着它：那一族的每个名字都会出现在表里，而任何一次
#     调用都不会落在那组名字上——屏上多出整整一族虚构的出入口。
fixture
sed -i "s/export const ACTOR_FAMILY_PREFIXES = \['agent:', 'self_review:'\] as const;/export const ACTOR_FAMILY_PREFIXES = ['agent:'] as const;/" \
  "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" "ACTOR_FAMILY_PREFIXES = ['agent:']"
expect_red "族的个数漂了" "族的个数与名字对不上"

# 45. 角色的正本整个读不到：两族的族员没有可比的那一侧，这段比对在空转。
#     空转必须红——它绿着的时候，屏上的族员数可以是任何一个数。
fixture
rm "${work}/crates/cog-core/src/roles.rs"
[ -f "${work}/crates/cog-core/src/roles.rs" ] && fail "删不掉 roles.rs"
expect_red "没有角色的正本" "找不到 roles::ALL"

# 46. 写入报 0 时不去读同一窗的读回量：那一个 0 单看只能说「这段没建过缓存」，
#     而它也可能是「前缀每发都在变」——两种读法的修法相反，屏上却只有一种。
fixture
sed -i 's/(row.tokens_cached ?? 0)/0/' "${work}/web/src/observability/usageRows.ts"
grep -qF "tokens_cached" "${work}/web/src/observability/usageRows.ts" \
  && fail "改动没落到 usageRows.ts：读回量还在"
expect_red "没读读回量" "没有读同一窗的读回量"

# 47. 读了读回量却没把矛盾说出来：两个数并在同一句里而不断言它们互斥，读者照样
#     可以按「前缀不稳」去改一整条提示词装配路径，而问题不在这里。
fixture
sed -i 's/没有写过的缓存读不回来/上游这一格可能不逐次报/' \
  "${work}/web/src/observability/usageRows.ts"
confirm "${work}/web/src/observability/usageRows.ts" "上游这一格可能不逐次报"
expect_red "没说矛盾" "没有把「写了 0、读了 N」判成互相矛盾"

# 48. 原生 title 回来了，但前面先挂了个箭头函数：`onClick={() => {}}` 里的 `>` 是
#     箭头、不是标签结束，可旧版回退时按「中间有 `>`」提前放弃了，这一处 title=
#     于是被当成「不是属性」静静放过。判的是标签结构，不是两个位置之间的字符。
fixture
sed -i 's|<span>{pace ??|<span onClick={() => {}} title="读数来自折叠账">{pace ??|' \
  "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" 'onClick={() => {}} title='
expect_red "箭头函数挡住了 title=" "DOM 元素上又出现了原生 title="

# 49. 反向：组件自己的 title 参数跟着一个箭头函数，仍然不是提示框。门若因为多了
#     一个 `>` 就把可见标题也判红，它只会被关掉，原生 title 反而回来得更快。
fixture
sed -i 's|<Note text="四格合起来才是唯一的一行">|<Note onClick={() => {}} title="四格">|' \
  "${work}/web/src/overlay/TokenPanel.tsx"
confirm "${work}/web/src/overlay/TokenPanel.tsx" '<Note onClick={() => {}} title="四格">'
expect_green "大写标签的 title 不算提示框"

# 真树：今天必须绿，否则这条门守的是夹具、不是这棵树。
got=0
bash "${checker}" "${repo}" >"${work}/real.out" 2>&1 || got=$?
[ "${got}" -eq 0 ] || { cat "${work}/real.out" >&2; fail "真树上红了"; }

echo "web-token-panel.test: all checks passed"
