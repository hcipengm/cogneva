#!/usr/bin/env bash
# reading: producer=e2e_ten_rings
# reading: series=e2e_ten_rings,e2e_ten_rings_failed,e2e_ten_rings_failed_settled=verdict,e2e_ten_rings_unchecked=verdict,e2e_ten_rings_unread=verdict,e2e_ten_rings_yes,e2e_landing_crates_commits,e2e_landing_trailered,e2e_landing_claimed,e2e_landing_unaccounted
# reading: note=从主线到用户之间的十环各自走到哪、断在第几环。判词：`e2e_ten_rings_failed_settled`（有判据而不 ok、且不是构建或部署还在路上：扣掉第 3、4、6 环——2026-10-22 实测 `failed=2` 全部来自 `ring_03` 缺 `tag=main-<rev>` 与 `ring_04` 部署器落后，同一拍 `failed_settled=0`；给原值 `e2e_ten_rings_failed` 立 `> 0` 会从第一天常红，而「六小时什么都没落地」这条界已由 `live_image_too_old` 持有）；`e2e_ten_rings_unread`（有判据但这一拍读不到输入：修那一环读的东西）；`e2e_ten_rings_unchecked`（压根没有判据：补判据）。**不标判词**（理由：值二义——同一个 0 表示两种修法；这个决定现在由扣掉第 3、4、6 环的 `e2e_ten_rings_failed_settled` 持有）：逐环的 `e2e_ten_rings{ring=…}`——按 HELP，它的 0 同时是「判了没过」与「这一拍读不到」，一条规则读一个二义值会把两种修法混成一种。它此前被标成判词，而唯一「读到」它的地方是一条告警的 description（原文还在写「别按它判」）——读者只认被求值的表达式之后这一格立刻现形，见 `scripts/host/cogneva-verdict-readers-reading.sh`
# 读「端到端演练」：一笔变更从被提出到用户真的用上它，十环现在各走到哪一环、断在第几环。
#
# 为什么需要：这一面此前没有任何生产者，`first_reading=e2e_ten_rings` 一直是 absent。
# 更要紧的是**每一环单独看都是绿的**也说明不了链通：2026-10-20 实测，主线没有对应镜像
# （第 3 环断了），而滚动 Job 全 Complete、Pod 全就绪、工作负载镜像一致——第 4 到第 7 环
# 拿各自的尺子量都合格，只是量的全是上一版。逐环绿而整链死，正是这个面要报的形状。
#
# 十环与判据：
#   1 变更被提出、对应到主线这一笔  —— 两处**独立**读数对得上：主线最近 N 笔里最新的一笔提交
#                                      正文带落地 trailer（点名一条变更），且账本投递面把某一行
#                                      `delivered_rev` 记成那一笔。trailer 由落地方写在提交里，
#                                      `delivered_rev` 由账本自己解析回写；只在一边有，就是入口到
#                                      入账之间断了。账本的 `measured_rev` 不能顶替：它记的是
#                                      「量的时候树在哪」，与「这笔提交是哪条变更」不是同一件事
#   2 主线头读得到                —— git rev-parse main
#
# 第 1 环旁边还有一格，**不是环**：同一个提交窗口里，动过 `crates/` 的提交有几个、
# 其中几个在正文里点名了变更（落地 trailer）、几个账上已经有行（投递面回的 `delivered_rev`
# 或「管道外的落地」那条生产者按提交声明的 `git:<sha>` 行）。四个数分开印，**不折成一个
# 比率**：比率的分子分母各自都在动，折起来之后「这周没新增」与「窗口里老提交占多数」
# 读起来一样。
#   - 只看 `crates/`：文档、部署清单、另一棵树上的脚本本来就不该有一条变更账行，
#     混进来这个数就没法解释。
#   - **不判词**：一个非零的「无账」有两义——历史存量（管道建成之前的提交）与正在发生的
#     旁路（今天的提交绕过账本落地）。所以连同「最新那条无账提交是哪一笔、哪天」一起印，
#     两义靠那一格分开：日期是今天，就是旁路现在还开着。
#   - 这一格不参与 `ring_yes`／退出码：它是读数，不是那一面的判据。
#   - 平台自己也数同一个窗口的「动过 crates/ 的提交 / 点了名的提交」（账本 loop 每轮
#     读同一份提交日志，指标 `cogneva_change_dispatch_readouts{readout="commits_*"}`）。
#     两处都留，是因为它们问的不是同一件事：平台那一对问「提交有没有回答账本」，这一格
#     多问一句「账本听说过这一笔没有」（`delivered_rev` 与 `sources` 里的 `git:<sha>`），
#     那是只有从库外面才读得到的半边。两个读数对不上，就是其中一处的读法坏了。
#   3 这个 rev 有镜像             —— 仓库 tag 列表里有 main-<主线头>
#   4 部署器认了这一版            —— 状态文件 last_good_rev == 主线头
#   5 这一版的滚动 Job 跑完        —— job/cogneva-mainline-<rev> 的 Complete
#   6 工作负载全换成这一版         —— 各 Deployment 的镜像全等于 main-<rev>；或全在浮动签
#                                      `:local` 上且该签的内容构建自 <rev>（读 registry 的
#                                      revision 标签，与部署器判收敛同一处）

#   7 Pod 就绪                    —— 非 Completed 的 Pod 全 Ready（重启增长这一拍不判）
#   8 迁移到该版本要求的 schema    —— 部署那一版树里的 up 迁移全部出现在库的 schema_migrations 里
#                                      （比的是「该版本要求的」而不是「树最新的」：部署器落后时，
#                                      拿 main 头去比会把「还没轮到你」读成 schema 断了）
#   9 对外入口可用                —— 经 Service 打网关 /health/live 得 200
#  10 用户可见功能真的能用         —— 同一条受保护端点上两个结局都看得见：不带凭证被拒（401）
#                                      与带会话被服务（2xx）。两个都读应用自己数的
#                                      `http_requests_total`（method/endpoint/status），所以
#                                      读数面零带外凭证：401 那条谁都能造，2xx 那条是登录后
#                                      真读过一次留下的。2xx 还要新鲜——这一环问的是「现在
#                                      还能用」，不是「曾经用过」
#
# 环的状态只有四种，且刻意分开：
#   ok       判据成立
#   fail     判据不成立
#   no_check **这一环没有判据**：不是 0、不是缺席，是这一环本身的问题
#   unread   有判据但这一拍的输入读不到（与 fail 不同：没量到不等于断了）
# 把 no_check 折叠进 ok 就是这一面最该防的假绿；折叠进 fail 会让「补判据」与「修链路」
# 这两件不同的活读起来一样。
#
# 用法：
#   bash scripts/host/cogneva-e2e-rings-reading.sh                 # key=value
#   bash scripts/host/cogneva-e2e-rings-reading.sh --prometheus    # 文本暴露格式
#
# **这里刻意没有 `--serve`**：暴露给 Prometheus 的活儿由聚合器
# （`cogneva-host-readings.sh`）统一个端口做。每个生产者自带一个端口时，端口就成了每加
# 一面都要抢一次的稀缺资源——2026-10-20 实测 9465 被两面同时点名，9464 又被这一面的
# 兄弟脚本当成默认值。要读这一面，在这份脚本头里写一行自声明。
# 退出码：0 有判据的环全 ok 且无缺判据环 / 1 有环不 ok 或存在缺判据环 / 3 读不到主线（整条链没有目标）
#
# 注入（只替掉「从哪儿读」，不替掉任何一条判据；测试与离线复跑用它）：
#   COGNEVA_E2E_MAIN_REV        主线头
#   COGNEVA_E2E_DEPLOYER_REV    部署器状态里的 last_good_rev
#   COGNEVA_E2E_IMAGES          每行一个镜像引用
#   COGNEVA_E2E_FLOATING_REV    浮动签 `:local` 的内容构建自哪个 rev（原文可带 `-dirty` 后缀）
#   COGNEVA_E2E_FLOATING_TAG    浮动签的 tag 名，默认 local
#   COGNEVA_E2E_TAGS            每行一个镜像 tag
#   COGNEVA_E2E_JOBS            每行「<job 名> <True|False>」
#   COGNEVA_E2E_PODS            每行「<pod 名> <就绪份数/总数> <阶段>」
#   COGNEVA_E2E_ENTRY_CODE      入口 HTTP 状态码；写 unread 表示读不到
#   COGNEVA_E2E_MIGRATIONS      该版本要求的迁移版本号（每行一个）
#   COGNEVA_E2E_APPLIED         库里已应用的版本号（每行一个）
#   COGNEVA_E2E_LANDING_TRAILERS 每行「<rev>\t<变更 id>」，新的在前（第 1 环）
#   COGNEVA_E2E_DELIVERED_REVS  账本 delivered_rev 一列的取值（每行一个）
#   COGNEVA_E2E_CRATES_COMMITS  第 1 环旁边那一格：同一窗口里动过 `crates/` 的提交，
#                               每行「<rev> <提交日期>」，新的在前
#   COGNEVA_E2E_CLAIMED_REVS    账上已经有行的提交 rev（每行一个）：`delivered_rev` 与
#                               `sources` 里 `git:<sha>` 两类声明的并集
#   COGNEVA_E2E_HTTP_COUNTER    第 10 环：每行「<端点>\t<2xx 条数>\t<401 条数>\t<最近一次 2xx 在>\t<true|false>」；
#                               写 unread 表示读不到
#   COGNEVA_E2E_HTTP_AUTH_MAX_AGE_DAYS  第 10 环把「最近一次 2xx」算新鲜的天数（默认 7）
#   COGNEVA_E2E_PG_POD/USER/DB  读 schema_migrations 的位置（默认 postgres-0/cog_user/cogneva）
#   COGNEVA_GIT_DIR             bare 仓库路径
set -uo pipefail

NS="${COGNEVA_NS:-cogneva}"
KUBECTL="${COGNEVA_KUBECTL:-sudo -n kubectl}"
GIT_DIR="${COGNEVA_GIT_DIR-}"
BRANCH="${COGNEVA_MAINLINE_BRANCH:-main}"
STATE_PATH="${COGNEVA_MAINLINE_STATE:-/opt/cogneva/sandbox/mainline/state.json}"
REGISTRY="${COGNEVA_REGISTRY:-http://127.0.0.1:30500}"
REPO="${COGNEVA_REGISTRY_REPO:-cogneva}"
# 静态清单与集群内 GitOps apply 写进四个 Deployment 的那个浮动签：它不带 rev。
FLOATING_TAG="${COGNEVA_E2E_FLOATING_TAG:-local}"
ENTRY_SVC="${COGNEVA_ENTRY_SERVICE:-cogneva-security-gateway}"
ENTRY_PORT="${COGNEVA_ENTRY_PORT:-8080}"
ENTRY_PATH="${COGNEVA_ENTRY_PATH:-/health/live}"
PG_POD="${COGNEVA_E2E_PG_POD:-postgres-0}"
PG_USER="${COGNEVA_E2E_PG_USER:-cog_user}"
PG_DB="${COGNEVA_E2E_PG_DB:-cogneva}"
# 第 1 环往回看多少笔提交找 trailer。与账本自己读投递面的窗口同一量级：落地机器一天写
# 不了几笔，这个界只是防止一个几年历史的仓把一次读变成长跑。
LANDING_LOG_COMMITS="${COGNEVA_E2E_LANDING_LOG_COMMITS:-2000}"
# 第 10 环：「最近一次带会话的真读」多久以内算新鲜。太短会随没人登录而红，太长就退化成
# 「曾经有过」——这一环要答的是此刻还能不能用。
HTTP_AUTH_MAX_AGE_DAYS="${COGNEVA_E2E_HTTP_AUTH_MAX_AGE_DAYS:-7}"
case "$HTTP_AUTH_MAX_AGE_DAYS" in '' | *[!0-9]*)
    echo "cogneva-e2e-rings-reading: COGNEVA_E2E_HTTP_AUTH_MAX_AGE_DAYS 要一个正整数，给的是 \`$HTTP_AUTH_MAX_AGE_DAYS\`" >&2
    exit 3
    ;;
esac

short() { printf '%s' "${1:0:12}"; }

# 数一个列表（每行首个字段是 rev）里有多少条落在另一个集合里。两边都按 12 位比：
# 账本与提交正文给出的 rev 长短不一，按整串比会把同一笔读成两笔。
count_revs_in() {
    awk -v set="$2" '
        BEGIN { n = split(set, a, "\n"); for (i = 1; i <= n; i++) if (a[i] != "") have[substr(a[i], 1, 12)] = 1 }
        { rev = substr($1, 1, 12); if (rev != "" && (rev in have)) c++ }
        END { print c + 0 }' <<<"$1"
}

# 动过 crates/ 却既没在正文里点名变更、账上也没有行的提交：第一行是条数，第二行是其中
# 最新那一笔「<rev> <日期>」（没有就印 `-`）。最新那一笔单列，是因为条数本身两义——
# 历史存量与正在发生的旁路；日期是今天，就是旁路现在还开着。
unaccounted_commits() { # $1 提交列表（rev 日期） $2 带 trailer 的 rev $3 账上已收下的 rev
    awk -v t="$2" -v c="$3" '
        BEGIN {
            n = split(t, a, "\n"); for (i = 1; i <= n; i++) if (a[i] != "") have[substr(a[i], 1, 12)] = 1
            n = split(c, a, "\n"); for (i = 1; i <= n; i++) if (a[i] != "") have[substr(a[i], 1, 12)] = 1
        }
        {
            rev = substr($1, 1, 12); if (rev == "") next
            if (rev in have) next
            k++; if (k == 1) newest = rev (($2 == "") ? "" : " " substr($2, 1, 10))
        }
        END { print k + 0; print (newest == "" ? "-" : newest) }' <<<"$1"
}

# 迁移版本号在仓库里是 `069`、在库里是整数 `69`：两边都折成同一个形状再比，
# 否则「同一版两种写法」会被读成缺一条。
norm_versions() { tr -d ' \r' | sed '/^$/d' | sed 's/^0*//' | sed '/^$/d' | sort -n -u; }

resolve_git_dir() {
    local p
    if [ -n "$GIT_DIR" ]; then printf '%s' "$GIT_DIR"; return 0; fi
    if [ -d /host-git/refs ]; then printf '%s' /host-git; return 0; fi
    p="$($KUBECTL -n "$NS" get deploy cogneva-evolution \
        -o jsonpath='{.spec.template.spec.volumes[?(@.name=="git-remote")].hostPath.path}' 2>/dev/null)"
    if [ -n "$p" ] && [ -d "$p" ]; then printf '%s' "$p"; return 0; fi
    return 1
}
GIT="$(resolve_git_dir)" || GIT=""

read_main_rev() {
    if [ -n "${COGNEVA_E2E_MAIN_REV+x}" ]; then printf '%s' "$COGNEVA_E2E_MAIN_REV"; return 0; fi
    [ -n "$GIT" ] || return 1
    git --git-dir "$GIT" rev-parse "$BRANCH" 2>/dev/null
}

read_deployer_rev() {
    if [ -n "${COGNEVA_E2E_DEPLOYER_REV+x}" ]; then printf '%s' "$COGNEVA_E2E_DEPLOYER_REV"; return 0; fi
    $KUBECTL -n "$NS" exec deploy/cogneva-evolution -- cat "$STATE_PATH" 2>/dev/null \
        | python3 -c '
import json, sys
try:
    state = json.load(sys.stdin)
except ValueError:
    sys.exit(1)
rev = state.get("last_good_rev")
print(rev if isinstance(rev, str) else "")
'
}

read_images() {
    if [ -n "${COGNEVA_E2E_IMAGES+x}" ]; then printf '%s\n' "$COGNEVA_E2E_IMAGES"; return 0; fi
    $KUBECTL -n "$NS" get deploy -o jsonpath='{range .items[*]}{.spec.template.spec.containers[0].image}{"\n"}{end}' 2>/dev/null
}

# 浮动签 `<registry>/<repo>:local` 构建自哪个 rev。
#
# 静态清单与集群内 GitOps apply 把四个部署 pin 到浮动签 `:local`（清单里写死的就是它），
# 而部署器认这种形态：`:local` 只在滚动收敛后才前移，所以「部署在 :local 上」本身不等于
# 「部署在上一版上」——tag 一个字都不说，内容说的才算数。内容说在哪，只有 registry 的
# config blob 标签知道（`org.opencontainers.image.revision`），部署器判收敛读的也是这一处。
# 读不到就回空：那是**没量到**，与「量到了、不是这一版」不是一句话。
read_floating_rev() {
    if [ -n "${COGNEVA_E2E_FLOATING_REV+x}" ]; then printf '%s' "$COGNEVA_E2E_FLOATING_REV"; return 0; fi
    python3 -c '
import json, re, sys, urllib.request

base, repo, tag = sys.argv[1].rstrip("/"), sys.argv[2], sys.argv[3]
accept = ", ".join([
    "application/vnd.oci.image.manifest.v1+json",
    "application/vnd.docker.distribution.manifest.v2+json",
    "application/vnd.oci.image.index.v1+json",
    "application/vnd.docker.distribution.manifest.list.v2+json",
])

def get(path, accept):
    req = urllib.request.Request(base + path, headers={"Accept": accept})
    with urllib.request.urlopen(req, timeout=8) as response:
        return json.loads(response.read())

try:
    manifest = get("/v2/%s/manifests/%s" % (repo, tag), accept)
    # 多平台 index：config 取第一个子 manifest 的（同一次构建各平台一致）。
    if isinstance(manifest, dict) and manifest.get("manifests"):
        manifest = get("/v2/%s/manifests/%s" % (repo, manifest["manifests"][0]["digest"]), accept)
    config = get("/v2/%s/blobs/%s" % (repo, manifest["config"]["digest"]), accept)
except Exception:
    sys.exit(1)
labels = (config.get("config") or {}).get("Labels") or {}
rev = labels.get("org.opencontainers.image.revision") or ""
# 标签可能带后缀（构建时树是脏的会写 `<rev>-dirty`）：rev 是头一段十六进制。
match = re.match(r"[0-9a-f]+", rev)
print(match.group(0)[:12] if match else "")
' "$REGISTRY" "$REPO" "$FLOATING_TAG" 2>/dev/null
}

read_tags() {
    if [ -n "${COGNEVA_E2E_TAGS+x}" ]; then printf '%s\n' "$COGNEVA_E2E_TAGS"; return 0; fi
    curl -sf "$REGISTRY/v2/$REPO/tags/list" 2>/dev/null \
        | python3 -c '
import json, sys
try:
    print("\n".join(json.load(sys.stdin).get("tags") or []))
except ValueError:
    sys.exit(1)
'
}

read_jobs() {
    if [ -n "${COGNEVA_E2E_JOBS+x}" ]; then printf '%s\n' "$COGNEVA_E2E_JOBS"; return 0; fi
    $KUBECTL -n "$NS" get jobs --no-headers \
        -o custom-columns='NAME:.metadata.name,COMPLETE:.status.conditions[?(@.type=="Complete")].status' 2>/dev/null
}

read_pods() {
    if [ -n "${COGNEVA_E2E_PODS+x}" ]; then printf '%s\n' "$COGNEVA_E2E_PODS"; return 0; fi
    # 取名字、属主、各容器就绪标记、阶段，不取 RESTARTS：它在「重启过」时会印成
    # `1 (25d ago)`，按空白的第几列取会整列错位。
    #
    # 属主一起取是因为**跑完的历史 Job Pod 不该进这一环**：命名空间里躺着几个 Failed 的
    # 演练/备份 Pod，它们不是工作负载、也不会再就绪，拿它们判「Pod 就绪」会让这一环永远红。
    # 重启**增长**要两拍才看得出，这一拍只判就绪，读数名里不写「重启」。
    $KUBECTL -n "$NS" get pods --no-headers -o custom-columns='NAME:.metadata.name,OWNER:.metadata.ownerReferences[0].kind,READY:.status.containerStatuses[*].ready,PHASE:.status.phase' 2>/dev/null
}

read_entry_code() {
    if [ -n "${COGNEVA_E2E_ENTRY_CODE+x}" ]; then printf '%s' "$COGNEVA_E2E_ENTRY_CODE"; return 0; fi
    local ip
    ip="$($KUBECTL -n "$NS" get svc "$ENTRY_SVC" -o jsonpath='{.spec.clusterIP}' 2>/dev/null)"
    [ -n "$ip" ] || return 1
    curl -s -o /dev/null -w '%{http_code}' \
        "http://${ip}:${ENTRY_PORT}${ENTRY_PATH}" 2>/dev/null
}

# 8. 该版本要求哪些迁移：部署那一版的树里的 up 迁移文件名（`069_xxx.up.sql` → `69`）。
# 版本号按数值比，不按字符串：`069` 与 `69` 是同一版，库里存的是整数。
read_expected_migrations() {
    if [ -n "${COGNEVA_E2E_MIGRATIONS+x}" ]; then printf '%s\n' "$COGNEVA_E2E_MIGRATIONS" | norm_versions; return 0; fi
    [ -n "$GIT" ] && [ -n "$1" ] || return 1
    git --git-dir "$GIT" ls-tree -r --name-only "$1" -- crates/cog-storage/migrations/postgres/ 2>/dev/null \
        | sed -n 's|.*/\([0-9][0-9]*\)_[^/]*\.up\.sql$|\1|p' | norm_versions
}

# 1. 落地 trailer：落地方在提交正文里点名的变更 id，新的在前。
#
# 两种形态都认：现在写的是 `Landing change <id>`，更早的生产者代只写 `Change-Id: <id>`，
# 与账本自己读投递面同一处口径。不认旧形态会把已有历史读成「一条都没落地」——那是把
# 那个 trailer 想防的反转原样做一遍。
read_landing_trailers() {
    if [ -n "${COGNEVA_E2E_LANDING_TRAILERS+x}" ]; then printf '%s\n' "$COGNEVA_E2E_LANDING_TRAILERS"; return 0; fi
    [ -n "$GIT" ] || return 1
    git --git-dir "$GIT" log -n "$LANDING_LOG_COMMITS" --format='%H%x1f%B%x1e' "$BRANCH" 2>/dev/null \
        | python3 -c '
import sys
for record in sys.stdin.read().split("\x1e"):
    rev, sep, body = record.partition("\x1f")
    rev = rev.strip()
    if not sep or not rev:
        continue
    for line in body.splitlines():
        line = line.strip()
        ident = None
        for prefix in ("Landing change ", "Change-Id: "):
            if line.startswith(prefix):
                ident = line[len(prefix):].split()
                break
        if ident:
            print(rev + "\t" + ident[0])
            break
'
}

# 1. 账本投递面回写的 `delivered_rev`：哪些提交被认成「落了某条变更」的那一笔。
# 这一列由账本自己按同一份 trailer 解析回写，所以第 1 环比的是**两处独立读数**是否对得上，
# 不是拿一种读法给自己作证。
read_delivered_revs() {
    if [ -n "${COGNEVA_E2E_DELIVERED_REVS+x}" ]; then printf '%s\n' "$COGNEVA_E2E_DELIVERED_REVS"; return 0; fi
    $KUBECTL -n "$NS" exec "$PG_POD" -- psql -U "$PG_USER" -d "$PG_DB" -tAc \
        'select delivered_rev from change_ledger where delivered_rev is not null' 2>/dev/null \
        | tr -d ' \r' | sed '/^$/d'
}

# 1c. 同一窗口里动过 `crates/` 的提交，新的在前，每行「<rev> <提交日期>」。
# 窗口与第 1 环读 trailer 的那一次一致：两格问的是同一段历史，窗口不同就没法互相解释。
read_crates_commits() {
    if [ -n "${COGNEVA_E2E_CRATES_COMMITS+x}" ]; then printf '%s\n' "$COGNEVA_E2E_CRATES_COMMITS"; return 0; fi
    [ -n "$GIT" ] || return 1
    git --git-dir "$GIT" log -n "$LANDING_LOG_COMMITS" --format='%H %cI' "$BRANCH" -- crates/ 2>/dev/null
}

# 1c. 账上已经有行的提交：投递面回的 `delivered_rev`，加上「管道外的落地」那条生产者
# 按提交声明的行（`sources` 里 `doc: git:<sha>`）。两类都算「账本听说过这一笔」——
# 只看 delivered_rev 会把声明过的那一半读成旁路，反过来则会把管道落地读成没入账。
read_claimed_revs() {
    if [ -n "${COGNEVA_E2E_CLAIMED_REVS+x}" ]; then printf '%s\n' "$COGNEVA_E2E_CLAIMED_REVS"; return 0; fi
    $KUBECTL -n "$NS" exec "$PG_POD" -- psql -U "$PG_USER" -d "$PG_DB" -tAc \
        "select distinct delivered_rev from change_ledger where delivered_rev is not null
         union
         select distinct substr(s->>'doc', 5)
           from change_ledger,
                jsonb_array_elements(case when jsonb_typeof(sources) = 'array' then sources else '[]'::jsonb end) s
          where s->>'doc' like 'git:%'" 2>/dev/null \
        | tr -d ' \r' | sed '/^$/d'
}

# 10. 应用自己数的请求：`http_requests_total` 的每一格带 method/endpoint/status，所以
# 「不带凭证被拒」与「带会话被服务」是同一张表里的两种结局，读它们不需要任何凭证。
# 只取 /api/v1/ 下、且排除 /api/v1/auth/（那是登录本身，不是受保护的业务面）。
read_http_counter() {
    if [ -n "${COGNEVA_E2E_HTTP_COUNTER+x}" ]; then
        [ "$COGNEVA_E2E_HTTP_COUNTER" = unread ] && return 1
        printf '%s\n' "$COGNEVA_E2E_HTTP_COUNTER"; return 0
    fi
    local raw sql have
    # 侧表在不在决定读法：迁移 139 起 `metric_labels` 把被按键读的标签键拆成行，
    # 读的人按 (name, labels, key) 联结而不是每拍解析 labels 文本。表不在的实例
    # （迁移还没跑到）退回文本读法——那是同一问题的旧读法，不是终态。
    have="$($KUBECTL -n "$NS" exec "$PG_POD" -- psql -U "$PG_USER" -d "$PG_DB" -tA -c \
        "select to_regclass('public.metric_labels') is not null" 2>/dev/null | tr -d ' \r')"
    case "$have" in
      t) sql="
select l_endpoint.value,
       coalesce(sum(t.value) filter (where l_status.value like '2%'), 0),
       coalesce(sum(t.value) filter (where l_status.value = '401'), 0),
       coalesce(to_char(max(case when l_status.value like '2%' then t.updated_at end) at time zone 'UTC', 'MM-DD HH24:MI'), '-'),
       coalesce((now() - max(case when l_status.value like '2%' then t.updated_at end) < interval '${HTTP_AUTH_MAX_AGE_DAYS} days')::text, 'false')
  from cog_metric_counter_totals t
  join metric_labels l_endpoint
    on l_endpoint.name = t.name and l_endpoint.labels = t.labels and l_endpoint.key = 'endpoint'
  left join metric_labels l_status
    on l_status.name = t.name and l_status.labels = t.labels and l_status.key = 'status'
 where t.name = 'http_requests_total'
   and l_endpoint.value like '/api/v1/%'
   and l_endpoint.value not like '/api/v1/auth/%'
 group by 1
 order by 1" ;;
      f) sql="
select labels::jsonb->>'endpoint',
       coalesce(sum(value) filter (where labels::jsonb->>'status' like '2%'), 0),
       coalesce(sum(value) filter (where labels::jsonb->>'status' = '401'), 0),
       coalesce(to_char(max(case when labels::jsonb->>'status' like '2%' then updated_at end) at time zone 'UTC', 'MM-DD HH24:MI'), '-'),
       coalesce((now() - max(case when labels::jsonb->>'status' like '2%' then updated_at end) < interval '${HTTP_AUTH_MAX_AGE_DAYS} days')::text, 'false')
  from cog_metric_counter_totals
 where name = 'http_requests_total'
   and labels::jsonb->>'endpoint' like '/api/v1/%'
   and labels::jsonb->>'endpoint' not like '/api/v1/auth/%'
 group by 1
 order by 1" ;;
      *) return 1 ;;   # 探针没答上来：不猜读法，这一环读作 unread
    esac
    raw="$($KUBECTL -n "$NS" exec "$PG_POD" -- psql -U "$PG_USER" -d "$PG_DB" -tA -F $'\t' -c "$sql" 2>/dev/null)" || return 1
    printf '%s\n' "$raw" | sed '/^[[:space:]]*$/d'
}

read_applied_migrations() {
    if [ -n "${COGNEVA_E2E_APPLIED+x}" ]; then printf '%s\n' "$COGNEVA_E2E_APPLIED" | norm_versions; return 0; fi
    $KUBECTL -n "$NS" exec "$PG_POD" -- psql -U "$PG_USER" -d "$PG_DB" -tAc \
        'select version from schema_migrations' 2>/dev/null | norm_versions
}

# 一次取数，两个输出模式共用：分别取一次会让「印出来的」与「暴露出去的」各算一遍。
collect() {
    local main_rev deployer_rev images tags jobs pods entry trailers delivered counter
    local crates_commits claimed
    main_rev="$(short "$(read_main_rev)")"
    if [ -z "$main_rev" ]; then
        echo "unreadable=main"
        return 3
    fi
    local deployer_raw
    deployer_raw="$(read_deployer_rev)"
    deployer_rev="$(short "$deployer_raw")"
    images="$(read_images)"
    tags="$(read_tags)"
    jobs="$(read_jobs)"
    pods="$(read_pods)"
    entry="$(read_entry_code)"; entry_rc=$?
    trailers="$(read_landing_trailers)"; trailers_rc=$?
    delivered="$(read_delivered_revs)"; delivered_rc=$?
    crates_commits="$(read_crates_commits)"; crates_rc=$?
    claimed="$(read_claimed_revs)"; claimed_rc=$?
    counter="$(read_http_counter)"; counter_rc=$?

    # 命名空间里的 Deployment 不全是本平台的：registry、meilisearch、nats 之类各有各的
    # 镜像，它们的 tag 与主线无关。只取本仓那几张（`…/<repo>:<tag>`），否则「全在浮动签上」
    # 这个判据永远不成立——隔壁一个是 `registry:2`。
    local own_images image_revs
    own_images="$(printf '%s\n' "$images" | sed '/^$/d' | grep -E "/${REPO//./\\.}:[^/]*$")"
    image_revs="$(printf '%s\n' "$own_images" | sed -n 's/.*:main-\([0-9a-f]\{12\}\).*/\1/p' | sed '/^$/d' | sort -u)"

    # 2. 主线头：读得到就是这一环的判据（「走没走」由第 3 环的镜像与后面的环一起答）。
    local r2=ok r2d="main=$main_rev"

    # 3. 这个 rev 有镜像。仓库问不到是 unread，问得到而没这个 tag 才是 fail。
    local r3 r3d
    if [ -z "$tags" ]; then
        r3=unread; r3d="registry=$REGISTRY 读不到"
    elif printf '%s\n' "$tags" | grep -qx "main-${main_rev}"; then
        r3=ok; r3d="tag=main-${main_rev}"
    else
        r3=fail; r3d="没有 tag=main-${main_rev}"
    fi

    # 4. 部署器认了这一版。
    local r4 r4d
    if [ -z "$deployer_rev" ]; then
        r4=unread; r4d="部署器状态读不到"
    elif [ "$deployer_rev" = "$main_rev" ]; then
        r4=ok; r4d="last_good_rev=${deployer_rev}"
    else
        r4=fail; r4d="last_good_rev=${deployer_rev} != main=${main_rev}"
    fi

    # 5. 这一版的滚动 Job 跑完。Job 名带的是部署器追的那一版，所以拿它去查。
    local r5 r5d
    if [ -z "$deployer_rev" ]; then
        r5=unread; r5d="不知道要查哪一版的 Job"
    elif [ -z "$jobs" ]; then
        r5=unread; r5d="job 列表读不到"
    elif printf '%s\n' "$jobs" | awk -v n="cogneva-mainline-${deployer_rev}" '$1==n && $2=="True"' | grep -q .; then
        r5=ok; r5d="cogneva-mainline-${deployer_rev}=Complete"
    else
        r5=fail; r5d="没有跑完的 cogneva-mainline-${deployer_rev}"
    fi

    # 6. 工作负载全换成这一版：版本集合必须恰好一版且等于部署器那一版。
    #
    # 两种 pin 形态都要认：
    #   - 不可变签 `main-<rev>`：rev 就在 tag 里，直接比；
    #   - 浮动签 `:local`：tag 一个字都不说，得问 registry 这个签的内容构建自哪个 rev
    #     （部署器判「浮动签是否承载主线」读的是同一处标签）。认不出这一形态时它会读成
    #     `workload_revs=0`——把「以浮动签形态收敛了」报成「一个版本都没有」，2026-10-21
    #     实测就是这样：四个部署都在 `:local` 上、内容正是当前主线，读数却判红。
    local n_revs r6 r6d on_floating=0 floating_rev=""
    n_revs="$(printf '%s\n' "$image_revs" | sed '/^$/d' | wc -l | tr -d ' ')"
    if [ -n "$own_images" ] && [ "$n_revs" = "0" ]; then
        local image_tags
        image_tags="$(printf '%s\n' "$own_images" | sed '/^$/d' | sed 's/.*://' | sort -u)"
        if [ "$image_tags" = "$FLOATING_TAG" ]; then
            on_floating=1
            floating_rev="$(read_floating_rev)"
        fi
    fi
    if [ -z "$images" ]; then
        r6=unread; r6d="工作负载镜像读不到"
    elif [ -z "$deployer_rev" ]; then
        r6=unread; r6d="没有可比的部署器版本"
    elif [ "$on_floating" = "1" ]; then
        if [ -z "$floating_rev" ]; then
            r6=unread; r6d="四个部署都在浮动签 :${FLOATING_TAG} 上，而 registry 里这签的内容读不出构建自哪个 rev"
        elif [ "$floating_rev" = "$deployer_rev" ]; then
            r6=ok; r6d="workload_revs=1 rev=${floating_rev}（浮动签 :${FLOATING_TAG}，按 registry 内容判）"
        else
            r6=fail; r6d="浮动签 :${FLOATING_TAG} 构建自 ${floating_rev} != 部署器=${deployer_rev}"
        fi
    elif [ "$n_revs" = "1" ] && [ "$(printf '%s\n' "$image_revs" | head -1)" = "$deployer_rev" ]; then
        r6=ok; r6d="workload_revs=1 rev=${deployer_rev}"
    else
        r6=fail; r6d="workload_revs=${n_revs} revs=$(printf '%s' "$image_revs" | tr '\n' ',' | sed 's/,$//') deployer=${deployer_rev}"
    fi

    # 7. Pod 就绪。Completed 的是跑完的 Job Pod，不在这一环；重启**增长**要两拍才看得出，
    #    这一拍只判就绪——读数名里不写「重启」，免得它被当成判过。
    local r7 r7d not_ready
    if [ -z "$pods" ]; then
        r7=unread; r7d="pod 列表读不到"
    else
        not_ready="$(printf '%s\n' "$pods" | awk '
            $2 == "Deployment" || $2 == "ReplicaSet" || $2 == "StatefulSet" || $2 == "DaemonSet" {
                n = split($3, ready, ",")
                if (n == 0) { print $1; next }
                for (i = 1; i <= n; i++) if (ready[i] != "true") { print $1; next }
            }' | sed '/^$/d')"
        if [ -z "$not_ready" ]; then
            r7=ok; r7d="全部就绪"
        else
            r7=fail; r7d="未就绪=$(printf '%s' "$not_ready" | tr '\n' ',' | sed 's/,$//')"
        fi
    fi

    # 8. 库里的 schema 到没到这一版要求的。要求取部署器认的那一版的树，不取 main：
    #    部署器落后时 main 上的新迁移「还没轮到」，拿它比会把「还没走」读成「断在第 8 环」。
    #    多出来的（库比这一版新）不算这一环断：滚动回退会让库停在新迁移上，
    #    那要另有一条尺子量「旧二进制跑在新 schema 上」，不在这里折叠。
    local r8 r8d
    local expected_m applied_m ne na missing
    expected_m="$(read_expected_migrations "$deployer_raw")"; exp_rc=$?
    applied_m="$(read_applied_migrations)"; app_rc=$?
    if [ -z "$deployer_rev" ]; then
        r8=unread; r8d="不知道要比哪一版要求的 schema"
    elif [ "$exp_rc" -ne 0 ] || [ -z "$expected_m" ]; then
        r8=unread; r8d="读不到 ${deployer_rev} 这一版的迁移清单"
    elif [ "$app_rc" -ne 0 ] || [ -z "$applied_m" ]; then
        r8=unread; r8d="schema_migrations 读不到"
    else
        ne="$(printf '%s\n' "$expected_m" | sed '/^$/d' | wc -l | tr -d ' ')"
        na="$(printf '%s\n' "$applied_m" | sed '/^$/d' | wc -l | tr -d ' ')"
        missing="$(awk 'NR==FNR { if ($0 != "") have[$0] = 1; next }
                        $0 != "" && !($0 in have) { print $0 }' \
                        <(printf '%s\n' "$applied_m") <(printf '%s\n' "$expected_m"))"
        extra=""
        if [ -z "$missing" ]; then
            extra="$(awk 'NR==FNR { if ($0 != "") req[$0] = 1; next }
                          $0 != "" && !($0 in req) { print $0 }' \
                          <(printf '%s\n' "$expected_m") <(printf '%s\n' "$applied_m") \
                      | tr '\n' ',' | sed 's/,$//')"
            r8=ok; r8d="required=${ne} applied=${na} 全部到位${extra:+ (库多出 ${extra})}"
        else
            r8=fail; r8d="required=${ne} applied=${na} 缺=$(printf '%s' "$missing" | tr '\n' ',' | sed 's/,$//')"
        fi
    fi

    # 1. 变更被提出、对应到主线这一笔：两处独立读数要对得上——主线最近的一笔落地 trailer
    #    点名的变更，与账本投递面记成「由这一笔落地」的行。只在一边有就是入口到入账断了。
    local r1 r1d newest_rev newest_id since
    if [ "$trailers_rc" -ne 0 ]; then
        r1=unread; r1d="提交日志读不到"
    elif [ -z "$trailers" ]; then
        r1=fail; r1d="最近 ${LANDING_LOG_COMMITS} 笔提交没有落地 trailer：入口这一段一次也没被走过"
    else
        newest_rev="$(printf '%s\n' "$trailers" | head -1 | cut -f1)"
        newest_id="$(printf '%s\n' "$trailers" | head -1 | cut -f2)"
        # 主线头离最近一笔落地有多远：这一环不判它（它说的是「谁最近推的」，不是链通不通），
        # 但只印「某一笔对得上」会让读者以为主线头就是那一笔。
        since=""
        if [ -n "$GIT" ]; then
            since="$(git --git-dir "$GIT" rev-list --count "${newest_rev}..${BRANCH}" 2>/dev/null)"
        fi
        if [ "$delivered_rc" -ne 0 ] || [ -z "$delivered" ]; then
            r1=unread; r1d="账本的 delivered_rev 一列读不到（最近一笔落地=${newest_id}）"
        elif printf '%s\n' "$delivered" | cut -c1-12 | grep -qx "$(short "$newest_rev")"; then
            r1=ok
            r1d="最近一笔落地=${newest_id} rev=$(short "$newest_rev")，账本也把它记成那一行交付的那笔${since:+（主线头在它之后 ${since} 笔）}"
        else
            r1=fail
            r1d="落地 trailer 点的是 ${newest_id}（rev=$(short "$newest_rev")），账本没有把任何一行记成由它交付${since:+（主线头在它之后 ${since} 笔）}"
        fi
    fi

    # 1c. 第 1 环旁边那一格（不是环，不进 ring_yes／退出码）：同一个窗口里动过 crates/ 的
    #     提交，有几个点名了变更、几个账上有行、几个两边都没有。四个数分开印。
    #     每一格读不到时印 `-` 而不是 0：把「没读到」印成 0 就是在说「一笔旁路都没有」。
    local lc_total lc_tra lc_claim lc_unacc lc_newest lcd
    lc_total="$(printf '%s\n' "$crates_commits" | sed '/^[[:space:]]*$/d' | wc -l | tr -d ' ')"
    lc_tra=-; lc_claim=-; lc_unacc=-; lc_newest=-
    if [ "$crates_rc" -ne 0 ] || [ "$lc_total" = "0" ]; then
        # 空有两种来历：真的没有提交动过 crates/，或这一拍没读到。分不开，就不印 0——
        # 印 0 是在说「一笔旁路都没有」。
        lc_total=-; lcd="提交日志读成空或读不到：整格没量到（空要么是真没有，要么是没读到）"
    else
        if [ "$trailers_rc" -eq 0 ]; then
            lc_tra="$(count_revs_in "$crates_commits" "$(printf '%s\n' "$trailers" | sed '/^$/d' | cut -f1)")"
        fi
        # 空集合在这里有两种来历：账本真的一行都没有，或这一拍没读到（psql 的失败被管道
        # 吃掉了，只剩空输出）。分不开，就不把空算成 0。
        if [ "$claimed_rc" -eq 0 ] && [ -n "$claimed" ]; then
            lc_claim="$(count_revs_in "$crates_commits" "$claimed")"
        fi
        if [ "$lc_tra" != "-" ] && [ "$lc_claim" != "-" ]; then
            lc_unacc="$(unaccounted_commits "$crates_commits" \
                "$(printf '%s\n' "$trailers" | sed '/^$/d' | cut -f1)" "$claimed" | head -1)"
            lc_newest="$(unaccounted_commits "$crates_commits" \
                "$(printf '%s\n' "$trailers" | sed '/^$/d' | cut -f1)" "$claimed" | sed -n '2p')"
            lc_newest="${lc_newest:--}"
        fi
        lcd="窗口=${LANDING_LOG_COMMITS} 笔"
        [ "$lc_claim" = "-" ] && lcd="$lcd；账本已收下的提交这一拍读成空——可能真的一行都没有，也可能没读到（两义的「无账」见文件头）"
    fi

    # 10. 用户可见功能真的能用：同一条受保护端点上两个结局都看得见——不带凭证被拒（401）、
    #     带会话被服务（2xx），且那次 2xx 还新鲜。只看得见 2xx，判不出它是认证挡出来的
    #     还是一条第谁也不拦的路；只看得见 401，说明还没有一次真读。
    local r10 r10d served denied paired fresh_paired newest_paired
    if [ "$counter_rc" -ne 0 ]; then
        r10=unread; r10d="请求计数读不到（cog_metric_counter_totals）"
    elif [ -z "$counter" ]; then
        r10=fail; r10d="/api/v1/ 下一条计数都没有：这一面还没被请求过（不是读不到，是没有）"
    else
        served="$(printf '%s\n' "$counter" | awk -F'\t' '$2+0>0 {print; exit}')"
        denied="$(printf '%s\n' "$counter" | awk -F'\t' '$3+0>0 {print; exit}')"
        paired="$(printf '%s\n' "$counter" | awk -F'\t' '$2+0>0 && $3+0>0')"
        # 这一环判的是「有没有一条面此刻真的能用」：所以在一堆候选里找**满足的那一条**，
        # 而不是抓第一行下判——端点按字母排，第一个带两种结局的面可能正是早就没人碰过的
        # 那条，那样「有一条新鲜的」会被读成红。
        fresh_paired="$(printf '%s\n' "$paired" | awk -F'\t' '$5 == "true" {print; exit}')"
        newest_paired="$(printf '%s\n' "$paired" | head -1)"
        if [ -n "$fresh_paired" ]; then
            r10=ok
            r10d="$(printf '%s' "$fresh_paired" | cut -f1) 上 2xx $(printf '%s' "$fresh_paired" | cut -f2) 条、401 $(printf '%s' "$fresh_paired" | cut -f3) 条，最近一次 2xx 在 $(printf '%s' "$fresh_paired" | cut -f4)"
        elif [ -n "$paired" ]; then
            r10=fail
            r10d="有 $(printf '%s\n' "$paired" | wc -l | tr -d ' ') 条受保护端点的两种结局都看得见，但没有一条的 2xx 落在 ${HTTP_AUTH_MAX_AGE_DAYS} 天内（最近的是 $(printf '%s' "$newest_paired" | cut -f1) 在 $(printf '%s' "$newest_paired" | cut -f4)）——这一环问的是现在还能不能用"
        elif [ -n "$served" ]; then
            r10=fail
            r10d="$(printf '%s' "$served" | cut -f1) 上有 2xx 计数，但同一面没有 401：判不出这是认证挡出来的，还是一条谁都能走的路"
        else
            r10=fail
            r10d="没有一次带会话的业务读：/api/v1/ 下没有 2xx 计数${denied:+（401 计数在 $(printf '%s' "$denied" | cut -f1)）}"
        fi
    fi

    # 9. 对外入口。
    local r9 r9d
    if [ "$entry_rc" -ne 0 ] && [ -z "$entry" ] || [ "$entry" = "unread" ]; then
        r9=unread; r9d="入口地址读不到"
    elif [ "$entry" = "200" ]; then
        r9=ok; r9d="GET ${ENTRY_PATH} = 200"
    else
        r9=fail; r9d="GET ${ENTRY_PATH} = ${entry:-无响应}"
    fi

    local unchecked=0 failed=0 unread=0 yes=1 s
    # 「链断了几环」要把**追赶中的环**拿掉再数。第 3、4、6 环问的都是「主线头有没有被
    # 送上线」：只要构建或部署在飞，它们就红，而这件事本身已经有 `live_image_too_old`
    # （连续六小时没有新东西上线）在判——同一个界两个信使，这边喊得还勤。
    # 扣掉之后剩下的才是「链上真有东西坏了」：作业没跑成、Pod 不就绪、迁移没到位、
    # 入口不进 200、业务读不到。
    local failed_settled=0 i=0
    for s in "$r1" "$r2" "$r3" "$r4" "$r5" "$r6" "$r7" "$r8" "$r9" "$r10"; do
        i=$((i + 1))
        case "$s" in
            no_check) unchecked=$((unchecked + 1)) ;;
            fail)
                failed=$((failed + 1))
                case "$i" in
                    3|4|6) ;;
                    *) failed_settled=$((failed_settled + 1)) ;;
                esac ;;
            unread) unread=$((unread + 1)) ;;
        esac
    done
    [ "$failed" -eq 0 ] && [ "$unread" -eq 0 ] || yes=0

    printf 'ring_1=%s\nring_2=%s\nring_3=%s\nring_4=%s\nring_5=%s\nring_6=%s\nring_7=%s\nring_8=%s\nring_9=%s\nring_10=%s\n' \
        "$r1" "$r2" "$r3" "$r4" "$r5" "$r6" "$r7" "$r8" "$r9" "$r10"
    printf 'detail_1=%s\ndetail_2=%s\ndetail_3=%s\ndetail_4=%s\ndetail_5=%s\ndetail_6=%s\ndetail_7=%s\ndetail_8=%s\ndetail_9=%s\ndetail_10=%s\n' \
        "$r1d" "$r2d" "$r3d" "$r4d" "$r5d" "$r6d" "$r7d" "$r8d" "$r9d" "$r10d"
    printf 'main_rev=%s\ndeployer_rev=%s\nring_yes=%s\nring_failed=%s\nring_failed_settled=%s\nring_unread=%s\nring_unchecked=%s\n' \
        "$main_rev" "${deployer_rev:-<none>}" "$yes" "$failed" "$failed_settled" "$unread" "$unchecked"
    # 第 1 环旁边那一格：四个数分开印，不折比率。`-` 是「这一格没量到」，不是 0。
    printf 'landing_crates_commits=%s\nlanding_trailered=%s\nlanding_claimed=%s\nlanding_unaccounted=%s\n' \
        "$lc_total" "$lc_tra" "$lc_claim" "$lc_unacc"
    printf 'landing_unaccounted_newest=%s\nlanding_detail=%s\n' "$lc_newest" "$lcd"
}

kv() { printf '%s\n' "$RESULT" | sed -n "s/^$1=//p"; }

print_kv() {
    local i
    printf '%s\n' "$RESULT" | grep -vE '^(detail_|ring_[0-9]+=)'
    for i in 1 2 3 4 5 6 7 8 9 10; do
        printf 'ring_%s  %-9s %s\n' "$i" "$(kv "ring_${i}")" "$(kv "detail_${i}")"
    done
    printf 'landing  crates=%s trailered=%s claimed=%s unaccounted=%s newest=%s  %s\n' \
        "$(kv landing_crates_commits)" "$(kv landing_trailered)" "$(kv landing_claimed)" \
        "$(kv landing_unaccounted)" "$(kv landing_unaccounted_newest)" "$(kv landing_detail)"
}

print_prom() {
    case "$RESULT" in
        unreadable=*) return 3 ;;
    esac
    local i state
    printf '# HELP e2e_ten_rings State of one ring of the end-to-end drill (1=ok, 0=fail or read failure, -1=no check exists).\n'
    printf '# TYPE e2e_ten_rings gauge\n'
    for i in 1 2 3 4 5 6 7 8 9 10; do
        state="$(kv "ring_${i}")"
        case "$state" in
            ok) state=1 ;;
            fail) state=0 ;;
            unread) state=0 ;;
            no_check) state=-1 ;;
        esac
        printf 'e2e_ten_rings{ring="%02d"} %s\n' "$i" "$state"
    done
    printf '# HELP e2e_ten_rings_yes Whether every ring that has a check is ok.\n'
    printf '# TYPE e2e_ten_rings_yes gauge\n'
    printf 'e2e_ten_rings_yes{main_rev="%s",deployer_rev="%s"} %s\n' \
        "$(kv main_rev)" "$(kv deployer_rev)" "$(kv ring_yes)"
    printf '# HELP e2e_ten_rings_unchecked How many rings have no executable check at all.\n'
    printf '# TYPE e2e_ten_rings_unchecked gauge\n'
    printf 'e2e_ten_rings_unchecked %s\n' "$(kv ring_unchecked)"
    printf '# HELP e2e_ten_rings_failed How many rings have a check and it does not hold.\n'
    printf '# TYPE e2e_ten_rings_failed gauge\n'
    printf '# HELP e2e_ten_rings_failed_settled Rings that fail for a reason other than a build or a deploy still catching up (rings 3, 4 and 6 excluded).\n'
    printf '# TYPE e2e_ten_rings_failed_settled gauge\n'
    printf 'e2e_ten_rings_failed_settled %s\n' "$(kv ring_failed_settled)"
    printf 'e2e_ten_rings_failed %s\n' "$(kv ring_failed)"
    printf '# HELP e2e_ten_rings_unread How many rings have a check whose input could not be read this beat.\n'
    printf '# TYPE e2e_ten_rings_unread gauge\n'
    printf 'e2e_ten_rings_unread %s\n' "$(kv ring_unread)"
    # 第 1 环旁边那一格。`-`（这一拍没量到）时**一条也不印**：印 0 就是把「没读到」
    # 读成「一笔旁路都没有」，而序列缺席在面板上是另一种形状，不会被看成一个读数。
    local n v
    for n in crates_commits trailered claimed unaccounted; do
        v="$(kv "landing_${n}")"
        case "$v" in ''|-) continue ;; esac
        case "$n" in
            crates_commits) printf '# HELP e2e_landing_crates_commits Commits in the landing window that touched crates/.\n' ;;
            trailered)      printf '# HELP e2e_landing_trailered Of those, how many name a change in their landing trailer.\n' ;;
            claimed)        printf '# HELP e2e_landing_claimed Of those, how many the change ledger already carries a row for.\n' ;;
            unaccounted)    printf '# HELP e2e_landing_unaccounted Of those, how many are in neither the trailer nor the ledger (a count, not a verdict: it mixes history with a live bypass).\n' ;;
        esac
        printf '# TYPE e2e_landing_%s gauge\n' "$n"
        printf 'e2e_landing_%s %s\n' "$n" "$v"
    done
}

case "${1:-}" in
    ""|--key-value|--prometheus) ;;
    *) echo "usage: $0 [--key-value|--prometheus]" >&2; exit 2 ;;
esac

RESULT="$(collect)"; collect_rc=$?

if [ "$collect_rc" -ne 0 ]; then
    # 主线读不到：整条链没有目标，十环都无从谈起。印一行说清是哪一格，不印半张表。
    if [ "${1:-}" = "--prometheus" ]; then exit 3; fi
    printf '%s\n' "$RESULT"
    exit 3
fi

if [ "${1:-}" = "--prometheus" ]; then
    print_prom
else
    print_kv
fi

# 判词：有判据的环全 ok 且不存在缺判据的环才算绿。三环没有判据时把这一面读成绿，
# 就是这一面最该防的假绿——「没量」与「量过没问题」必须不同形。
if [ "$(kv ring_yes)" = "1" ] && [ "$(kv ring_unchecked)" = "0" ]; then
    exit 0
fi
exit 1
