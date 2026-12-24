#!/usr/bin/env bash
# 「帧到了，读快照的那几面会重读」——观测面对事件流的消费者门禁。
#
# 坏起来完全没有症状：观测面照样读得到，数字照样自洽，只是每一格都停在上一拍。
# 把轮询间隔调成十分钟，屏幕上「在岗 3」就一直是 3，而平台早就换了一拨人——帧
# 一直在总线上走，这一面一件事都不做。读者据此得出的是「平台没变」，不是「这一面
# 没接上总线」。
#
# 三种接法里两种坏：
#   - 每来一帧就重读：忙时一秒三帧，同一份字节连取几十遍，构建与集群同机，被拖慢
#     的是自己的门禁。
#   - 纯尾随去抖（每来一帧把定时器往后推）：常忙时帧不停，定时器永远到不了点，
#     这一面比纯轮询还旧——「帧驱动」做成了「帧饿死」。
#   - 前沿 + 地板：能立刻读就立刻读，两读之间至少隔 `MIN_GAP_MS`，间隔内的帧合并
#     成到期那一刻的一次读。忙时读的频次有上界，闲时第一帧就见效。
#
# 判据：
#   1. 判断是纯的：`store/frameTick.ts` 没有 import，能单文件编译（第 4 段在 node 里
#      按判据实跑）。
#   2. 总线真的报到：`hooks/useEventStream.ts` 在**心跳与正文增量的提前返回之后**
#      调用 `noteFaceTick()`，且只由「平台状态变过」那一位置位——那两种帧每个 token
#      一帧，让它们触发重读等于把轮询换成一种更密的轮询。
#   3. 画面真的接上：`views/ObservabilityView.tsx` 用 `useStreamDrivenRefresh(...)`
#      把概况与监管者/工作负载的 `refresh` 交出去。
#   4. 调度按判据跑：第一帧立刻读、间隔内合并、到点读、在途不重排、时钟回拨不许
#      把这一面静默停住；连打十秒 100 毫秒一帧的突发，既不许一次不读（饿死），也
#      不许按帧数读（风暴）。
#   5. 同一个画面的几份快照一起重读：任务面的行由帧直接改写，表头的计数与图上的
#      节点却来自各自的快照——只刷列表，表头就会在接下来十几秒里说「运行 3」而
#      下面三行都已经是完成。三份必须同一次重读。
#   6. 幅面之外的那块「图上还没有的边」也要收：通信面把比快照新的边单独列出来，
#      靠的是重读很快把它们并进图里。没有触发重读，这块就成了常驻——轮询一调长，
#      一条已经进了图的交接会在这一块里一直写着「图上还没有」。
#   7. 只有一套调度：项目面按「属于本项目的帧」重读，用的是与其余各面同一个
#      `planRefresh`，不是自己那份尾随去抖。去抖在连续的帧下会被一次次推后，
#      忙的时候这一面反而最旧——同一棵树里两套间隔策略，长的那个就是错的。
#
# 用法：bash deploy/scripts/check-web-stream-driven-refresh.sh [仓库根目录]
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
[ "${1:-}" = "" ] || ROOT="$1"
cd "$ROOT"

command -v python3 >/dev/null || { echo "缺少依赖：python3" >&2; exit 2; }
# node 只给第 4 段用（把 `frameTick.ts` 编出来实跑调度）。它的检查放在文本那半之后：
# 这半段的判据全是读文本，一台没有 node 的机器今天仍然判得出「哪个面没接帧」，而
# 放在最前面时，一条依赖缺失会把**所有**文本判词换成同一句「缺少依赖」，夹具判据
# 也就跟着看不到自己的判词了。

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

python3 - "$ROOT" <<'PYEOF'
import glob, os, re, sys

ROOT = sys.argv[1]
WEB = os.path.join(ROOT, "web/src")

def read(rel):
    path = os.path.join(WEB, rel)
    if not os.path.isfile(path):
        sys.exit(f"读不到 web/src/{rel}")
    return open(path, encoding="utf-8").read()

pure = read("store/frameTick.ts")
if re.search(r"^\s*import\b", pure, re.M):
    sys.exit("store/frameTick.ts 有 import：它必须能单文件编译，否则第 4 段的判据跑不起来")
if not re.search(r"export function planRefresh\(", pure):
    sys.exit("store/frameTick.ts 没有 planRefresh：调度判断不是一段能单独跑的东西，第 4 段无从验")

hook_src = read("hooks/useStreamDrivenRefresh.ts")
if not re.search(r"planRefresh\(", hook_src):
    sys.exit(
        "hooks/useStreamDrivenRefresh.ts 没有调 planRefresh：这一面自己另判一套间隔，"
        "第 4 段验的就不是它真正用的那段判断了"
    )
if re.search(r"return\s*\(\)\s*=>\s*window\.clearTimeout\(pending\.current\)", hook_src):
    sys.exit(
        "hooks/useStreamDrivenRefresh.ts 在每次帧到达时都撤掉排在路上的那一发："
        "常忙时帧不停、定时器永远到不了点——「帧驱动」被做成了「帧饿死」，"
        "这一面会比纯轮询还旧"
    )

hook = read("hooks/useEventStream.ts")
# 上报的是**面**，不是一个布尔。一个布尔只能告诉所有人「有东西变了」，于是配额、
# 花销、设置这些与任务无关的面也被 task_status_change 拖着每两秒重读一次——那不是
# 事件驱动，是换了个说法的轮询。
if re.search(r"changedPolledFace", hook):
    sys.exit(
        "hooks/useEventStream.ts 又出现了 `changedPolledFace`：所有面共用一个布尔，"
        "叫醒一个面要连带另外十几面重读，帧的种类就白分了"
    )
if not re.search(r"const touched: string\[\] = \[\];", hook):
    sys.exit("hooks/useEventStream.ts 没有 `touched` 这张面名表：这一帧改动了哪几面无从记起")
for kind, why in (
    ("agents", "执行者换态、起来、走了"),
    ("alerts", "告警越线"),
    ("comms", "交接推进"),
    ("projects", "项目面那四条边"),
    ("tasks", "任务换状态"),
):
    if f"touched.push('{kind}')" not in hook:
        sys.exit(f"hooks/useEventStream.ts 没有记下 `{kind}`：{why}之后，订了它的那一面不会重读")
# REST 侧那族帧：设置、文件、存储这些面在编排器帧里根本没有对应的事。
if "event.type === 'resource_changed'" not in hook or "touched.push(resourceKey(domain))" not in hook:
    sys.exit(
        "hooks/useEventStream.ts 没有折 `resource_changed`：设置、文件、存储、变更账"
        "这些面只由一次写改动，而写的那一帧没人接，它们就只能等轮询"
    )
bump = re.search(r"for \(const kind of touched\) noteFaceTick\(kind\);", hook)
if not bump:
    sys.exit(
        "hooks/useEventStream.ts 没有 `for (const kind of touched) noteFaceTick(kind);`："
        "记下了哪几面变了却不告诉它们，等于没记"
    )
quiet = re.search(
    r"if\s*\(event\.type === 'message_update' \|\| event\.type === 'heartbeat'\)", hook
)
if not quiet:
    sys.exit(
        "hooks/useEventStream.ts 里找不到「心跳与正文增量不入账」那句："
        "这个门禁判断不了上报点是不是在它之后"
    )
if bump.start() < quiet.start():
    sys.exit(
        "hooks/useEventStream.ts 的上报在提前返回之前：心跳与正文增量每个 token 一帧，"
        "它们会把重读打成一种更密的轮询"
    )

view = read("views/ObservabilityView.tsx")
for pattern, why in (
    (
        r"useKindTickedRefresh\(\s*\[\s*'tasks', 'agents', 'alerts', resourceKey\('cluster'\)\s*\]",
        "观测面的概况没订任务/执行者/告警/集群那几族帧：只靠 20 秒一拍，调成十分钟后这一面就不动了",
    ),
    (
        r"useKindTickedRefresh\(\s*\[\s*'tasks', 'agents', 'alerts', 'usage', resourceKey\('cluster'\),\s*resourceKey\('supervisor'\)\s*\]",
        "监管者与工作负载那一屏没订帧，或没把两次读一起接上：分两次读，画面会先变一半再变另一半",
    ),
):
    if not re.search(pattern, view, re.S):
        sys.exit(f"views/ObservabilityView.tsx 缺 {pattern}：{why}")

# 令牌面：花销那几读订了 `usage`，额度窗读的是池子此刻的账（允许多少、花出去多少、
# 最后一次成功在何时），而这三样恰好是一件活刚跑完才变的。它若只靠 30 秒的兜底，
# 屏幕上就会出现「账往前走了一笔、额度窗还停在上一笔」——同一屏两份事实。
token = read("views/TokenView.tsx")
if not re.search(r"requestProjection\(\s*['\"]token_console['\"]", token):
    sys.exit(
        "views/TokenView.tsx 没有 requestProjection('token_console')："
        "花销这一屏不再从同源派生投影取数"
    )
if not re.search(
    r"useKindTickedRefresh\(\s*\[\s*'usage', resourceKey\('observability'\)\s*\],\s*"
    r"\[reload,\s*overview\.refresh\]",
    token,
    re.S,
):
    sys.exit(
        "views/TokenView.tsx 没把池子的那份读数跟花销几读一起交给 `usage` 帧："
        "额度窗会落在上一笔账上，和下面三块各说一个时刻"
    )

# 任务面：行、计数与图都由同一条事件流折叠态现算，不能再退回 REST 轮询。
tasks = read("views/TasksView.tsx")
if "useTaskFoldStore" not in tasks or "taskRowsOf" not in tasks:
    sys.exit(
        "views/TasksView.tsx 没有读 useTaskFoldStore / taskRowsOf："
        "任务面必须从事件流折叠态现算，不能另有一份快照形状"
    )
if "useResource(" in tasks:
    sys.exit(
        "views/TasksView.tsx 又用 useResource 轮询任务快照："
        "同一屏两份事实，行跟着帧改、计数和图上却停在旧快照"
    )

# 通信面：比快照新的边单独列着，等重读把它们并进图。重读没人触发，这块就是常驻。
comms = read("views/CommsView.tsx")
if not re.search(
    r"useKindTickedRefresh\(\s*\[\s*'comms', 'tasks', resourceKey\('collaboration'\), resourceKey\('tasks'\)\s*\]",
    comms,
    re.S,
):
    sys.exit(
        "views/CommsView.tsx 没把交接图与任务归属交给帧：那一块「图上还没有的边」"
        "只有在下一次轮询才收得掉，轮询一调长，已经在图里的交接会一直挂在那里"
    )

# 项目面按自己的信号重读，但用的必须是同一套调度，且要算上 REST 侧的写。
projects = read("views/ProjectsView.tsx")
if not re.search(r"useFrameDrivenRefresh\(revision \+ written, refresh\)", projects):
    sys.exit(
        "views/ProjectsView.tsx 没有把「任务帧」与「REST 侧的写」合成一个信号交给共用调度："
        "只数任务帧，别处对这一面的改要等下一拍才看得见"
    )
for path in ("views/ProjectsView.tsx", "hooks/useStreamDrivenRefresh.ts"):
    src = read(path)
    if re.search(r"window\.setTimeout\(\s*refresh\s*,", src) or re.search(
        r"window\.setTimeout\(\s*\(\s*\)\s*=>\s*\{?\s*refresh\(", src
    ):
        sys.exit(
            f"web/src/{path} 里又出现了一发「尾随去抖式」的重读：每来一条信号就把它"
            "往后推，连续的信号会让它永远到不了点——忙的时候这一面比轮询还旧"
        )

# 每一个读 REST 的面都要动在帧上，而不是动在自己那个定时器上。这一条是这张门禁
# 的全部意义：不是六个面做到了，是**所有**面都做到。按「有值导入 api/client」认面
# ——只导类型的那几个面不直接读服务端，它们读的是 shell 里那几份共用读数，接线在
# 那几个 hook 里。
#
# 一类面不在此列，判据不是名字而是它的读法：**每一次读都由人触发、时限为 0**。
# 那种面没有会变旧的东西——屏幕上是上一次查询的答案，只要人不问，它就还是那个
# 问题在那个时刻的答案；替它订阅反而会在人眼前换掉正文（搜索结果、打开的文档）。
# 一个面只要还有一份带时限的读，它就又有了「帧到了却不重读」的那块，必须订。
SUBSCRIBE = re.compile(r"useKindTickedRefresh\(|useStreamDrivenRefresh\(|useFrameDrivenRefresh\(")

def call_args(src, call):
    """`call(` 之后那些顶层实参，按括号深度切；字符串里的括号不算。"""
    start = call.end()
    depth = 1
    quote = None
    escape = False
    args, current = [], []
    for ch in src[start:]:
        if quote is not None:
            current.append(ch)
            if escape:
                escape = False
            elif ch == "\\":
                escape = True
            elif ch == quote:
                quote = None
            continue
        if ch in "'\"`":
            quote = ch
            current.append(ch)
        elif ch in "([{":
            depth += 1
            current.append(ch)
        elif ch in ")]}":
            depth -= 1
            if depth == 0:
                args.append("".join(current))
                return args
            current.append(ch)
        elif ch == "," and depth == 1:
            args.append("".join(current))
            current = []
        else:
            current.append(ch)
    return None

def timed_reads(src):
    """这个面里带时限的读有几份（`useResource` 的第三个实参不是字面量 0）。"""
    timed = 0
    for m in re.finditer(r"useResource\(", src):
        args = call_args(src, m)
        if args is None:
            timed += 1
            continue
        args = [a.strip() for a in args if a.strip()]
        if len(args) < 3 or args[2] != "0":
            timed += 1
    return timed

faces = sorted(glob.glob(os.path.join(WEB, "views", "*.tsx")))
if not faces:
    sys.exit("找不到 web/src/views/*.tsx：这一条判据数不出面来")
unwired = []
on_demand = []
for face in faces:
    src = open(face, encoding="utf-8").read()
    m = re.search(r"import\s+(type\s+)?\{[^}]*\}\s*from\s*'@/api/client'", src, re.S)
    if not m or m.group(1):
        continue
    if SUBSCRIBE.search(src):
        continue
    if timed_reads(src) == 0:
        on_demand.append(os.path.basename(face))
        continue
    unwired.append(os.path.basename(face))
if unwired:
    sys.exit(
        "这几面读了服务端的快照却没订任何帧：" + "、".join(unwired)
        + "。它们什么时候动取决于自己那个定时器——把间隔调成十分钟，帧到了也不动"
    )
if on_demand:
    print("ok   - 只由人触发的面（每一次读时限为 0，不会在人背后变旧）：" + "、".join(on_demand))

# 服务端那一半：REST 侧一次成功的写要在总线上落一帧，否则前端订什么都等不到。
CORE = os.path.join(ROOT, "crates/cog-core/src/types/event.rs")
GW = os.path.join(ROOT, "crates/cog-gateway/src/resource_frames.rs")
LIB = os.path.join(ROOT, "crates/cog-gateway/src/lib.rs")
for path in (CORE, GW, LIB):
    if not os.path.isfile(path):
        sys.exit(f"读不到 {os.path.relpath(path, ROOT)}：REST 侧那族帧的出处不见了")
core = open(CORE, encoding="utf-8").read()
if not re.search(r"^\s*ResourceChanged \{", core, re.M):
    sys.exit("crates/cog-core 的 AgentEvent 里没有 `ResourceChanged`：一次写改了什么，总线上没有这个词")
gateway = open(GW, encoding="utf-8").read()
if "pub fn resource_domain" not in gateway:
    sys.exit("cog-gateway 没有 `resource_domain`：路径到前缀的映射不是一段能单独验的纯函数")
if "response.status().is_success()" not in gateway:
    sys.exit("cog-gateway 的上报不看响应码：一次被拒的写也会叫醒所有面重读同一份字节")
router = open(LIB, encoding="utf-8").read()
if "publish_resource_frame" not in router:
    sys.exit("cog-gateway 的路由没挂 `publish_resource_frame`：请求照收，写的那一帧不发")

print("ok   - 调度是纯的、总线按面报到、每一个读服务端的面都订了帧、服务端也真的在发这帧")
PYEOF

# 第 4 段要 node 与它编出来的那份调度：文本判词已经落地，这一段缺工具链就说缺。
command -v node >/dev/null || { echo "缺少依赖：node" >&2; exit 2; }

TSC="$ROOT/web/node_modules/.bin/tsc"
[ -x "$TSC" ] || {
    echo "缺少 web/node_modules/.bin/tsc——先在 web/ 里装依赖（npm ci）" >&2
    exit 2
}
"$TSC" "$ROOT/web/src/store/frameTick.ts" --target es2020 --module es2020 \
    --outDir "$TMP" >/dev/null 2>&1 || {
    echo "web/src/store/frameTick.ts 编译不过：调度判据无从检查" >&2
    exit 1
}
mv "$TMP/frameTick.js" "$TMP/frameTick.mjs"

node --input-type=module - "$TMP/frameTick.mjs" <<'JS'
const { MIN_GAP_MS, planRefresh } = await import(process.argv[2]);
const fail = (msg) => {
  console.error(`帧触发重读的调度不对：${msg}`);
  process.exit(1);
};

if (!(MIN_GAP_MS > 0)) fail(`两读之间的地板是 ${MIN_GAP_MS} 毫秒：按帧数读就成了风暴`);
if (MIN_GAP_MS > 30_000) fail(`地板 ${MIN_GAP_MS} 毫秒太宽：闲下来之后第一帧也要等半分钟，这就不叫「帧到了画面动」`);

// 1. 第一帧：还没有过读数，立刻读
let p = planRefresh(10_000, null, false);
if (p.action !== 'now') fail(`第一帧该立刻读：${JSON.stringify(p)}`);

// 2. 地板之内：等剩下的时间，不是直接读、也不是丢掉
p = planRefresh(10_500, 10_000, false);
if (p.action !== 'wait') fail(`间隔内该等：${JSON.stringify(p)}`);
if (p.waitMs !== MIN_GAP_MS - 500) fail(`该等 ${MIN_GAP_MS - 500} 毫秒：${p.waitMs}`);

// 3. 到点：立刻读
p = planRefresh(10_000 + MIN_GAP_MS, 10_000, false);
if (p.action !== 'now') fail(`到点该读：${JSON.stringify(p)}`);

// 4. 已经有一发在路上：不许再排一发
p = planRefresh(10_000 + MIN_GAP_MS + 1, 10_000, true);
if (p.action !== 'skip') fail(`在途时该跳过，否则十秒里能排出几十个定时器一起响：${JSON.stringify(p)}`);

// 5. 时钟往回拨：立刻读，不许等一个负的间隔（那是一个永不到期的定时器）
p = planRefresh(9_000, 10_000, false);
if (p.action !== 'now') fail(`时钟回拨该立刻读：${JSON.stringify(p)}——等下去这一面会静默停住`);

// 6. 读不出上一次的时刻：按「没读过」处理
p = planRefresh(10_000, Number.NaN, false);
if (p.action !== 'now') fail(`上一次时刻读不出来时该立刻读：${JSON.stringify(p)}`);

// 7. 突发：每 100 毫秒一帧，连打十秒。既不许一次不读（饿死），也不许按帧数读（风暴）。
//    这里跑的是 hook 真正用的那段判断：now 就记一次读，wait 就排一发到点读，skip 什么都不做。
const TICK_MS = 100;
const SPAN_MS = 10_000;
let last = null;
let pendingAt = null;
let reads = 0;
for (let t = 0; t <= SPAN_MS; t += TICK_MS) {
  if (pendingAt !== null && t >= pendingAt) {
    pendingAt = null;
    last = t;
    reads += 1;
  }
  const plan = planRefresh(t, last, pendingAt !== null);
  if (plan.action === 'now') {
    last = t;
    reads += 1;
  } else if (plan.action === 'wait') {
    pendingAt = t + plan.waitMs;
  }
}
const floor = Math.floor(SPAN_MS / MIN_GAP_MS);
if (reads < 2) fail(`十秒突发只读了 ${reads} 次：帧把这一面饿死了`);
if (reads > floor + 2) fail(`十秒突发读了 ${reads} 次（地板 ${MIN_GAP_MS} 毫秒最多 ${floor} 次）：按帧数读了`);

// 8. 同一瞬间来一批帧：合并成一发
let burstReads = 0;
last = null;
pendingAt = null;
for (let i = 0; i < 50; i += 1) {
  const plan = planRefresh(5_000, last, pendingAt !== null);
  if (plan.action === 'now') {
    last = 5_000;
    burstReads += 1;
  } else if (plan.action === 'wait') {
    pendingAt = 5_000 + plan.waitMs;
  }
}
if (burstReads !== 1) fail(`同一瞬间的 50 帧该合并成 1 次读：读了 ${burstReads} 次`);

console.log('ok   - 前沿与地板、在途合并、时钟回拨、突发下的读次上界都成立');
JS

echo "check-web-stream-driven-refresh: 通过"
