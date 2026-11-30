#!/usr/bin/env bash
# reading: producer=tasks_publishers_agree
# reading: series=tasks_graph_present,tasks_publishers,tasks_publishers_agree=verdict,tasks_rows_by_status=conditional:tasks_graph_present
# reading: note=任务管理面：按状态的分布、没主的行数与最久没动过的那一行（「谁手上」由应用自己的两个旁切面回答）、几个发布者在报、它们是否一致（行数本身由应用自己的 readout 发，这一路不再重复发）。判词：tasks_publishers_agree——「一致」判总数与终态（completed/failed/cancelled）相同，不判逐格相同：两个发布者在不同时刻读同一份账，pending/scheduled/running 之间每次调度都会搬家，逐格比等于把两拍的相位差读成「读的不是同一份账」
# 任务管理面（`faces.tsv` 第 10 列 `tasks_rows_read`）的首读数：**读得出来的任务账**。
#
# 为什么这条读数是这一面的事：这个面判的是「任务账还可不可信」，而它欠的那条读数
# `tasks_rows_read` 一直是 `absent`——也就是「有主在办，但没有一个可读的数」。
# 一条能读的数要回答的最小问题：**此刻账里有几行、各在什么状态、是谁报的**。
#
# 读哪一面，为什么是这一面：任务图的正本是 `cog_dag_tasks`，但它的 HTTP 读口
# （`/api/v1/tasks`）要凭据——本机直连会被应用自己拒成 401/「You must be logged in」。
# 现网**无凭据可读**的同一份事实是应用自己发布的 `cogneva_tasks_current{status}`
# （`cog-orchestrator/src/observable.rs`，两个 Pod 各报一份）。所以这条读数读它。
#
# 「各在谁手上」不是另一份数据，是同一份快照的另一个切面：应用还发布
# `cogneva_task_unowned_rows{status}`（还动得了却没有主的行数）与
# `cogneva_task_oldest_untouched_seconds{agent}`（某个 agent 名下最久没动过的那些等了多久）。
# 这条读数此前只查 `cogneva_tasks_current`，于是印出 `tasks_owner_label=absent`，
# 把「问不到」与「没有这个量」混成一句——2026-10-24 实测量一直在（pending 2041 全无主，
# 最久 4.2 天），缺的是消费者。现在一次查询把三条一起取回（`or` 在同一条表达式里，
# 仍是同一个抓取瞬间），按 `__name__` 拆开分别印。
#
# 三个 0 不许混成一句（这一族读数共同的毛病）：
#   查询没取回来 ⇒ `unread`、退出码 3，不印任何一个 0；
#   取回来了但没有序列 ⇒ `tasks_rows_read=absent`（账是空的或生产者没了，两者同形，
#     所以同时印 `tasks_publishers=0`）；
#   取回来且序列在 ⇒ 印数值，0 就是一个真的 0。
#
# 用法：
#   cogneva-tasks-face-reading.sh                 只读任务面
#   cogneva-tasks-face-reading.sh --deployed-since <epoch|ISO8601>
#                                                 顺带回答「这之后有多少个修订真滚上去过」：
#                                                 数主应用 Deployment 的 ReplicaSet 里
#                                                 创建时刻 ≥ 该时刻的个数，并印现网修订名。
# 环境：COGNEVA_KUBECTL（默认 kubectl，必要时自动加 sudo -n）、COGNEVA_PROM（直连 URL）
# 退出码：0 读到了；3 一点都没读到（查询失败或 kubectl 不可用）。
set -uo pipefail

DEPLOYMENT="${COGNEVA_TASKS_DEPLOYMENT:-cogneva}"
NAMESPACE="${COGNEVA_NAMESPACE:-cogneva}"
PROM_SVC="${COGNEVA_PROM_SERVICE:-cog-observability-prometheus:9090}"
cutoff=""
prom_mode=0

while [ $# -gt 0 ]; do
    case "$1" in
        --deployed-since) cutoff="${2:-}"; shift 2 ;;
        --prometheus) prom_mode=1; shift ;;
        -h|--help) sed -n '2,30p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "cogneva-tasks-face-reading: 不认识的参数 $1" >&2; exit 2 ;;
    esac
done

kubectl_bin="${COGNEVA_KUBECTL:-kubectl}"
kube() {
    if "$kubectl_bin" "$@" 2>/dev/null; then return 0; fi
    sudo -n "$kubectl_bin" "$@" 2>/dev/null
}

# Prometheus 查询：直连优先，否则走 apiserver 代理。**失败与空结果必须分开**：
# 前者返回非零，调用方据此印 unread 而不是 0。
prom_query() { # $1 = 已编码的 query
    local out="$1.json"
    rm -f "$out"
    if [ -n "${COGNEVA_PROM:-}" ]; then
        curl -sf "${COGNEVA_PROM}/api/v1/query?query=$2" -o "$out" || { rm -f "$out"; return 1; }
    else
        kube get --raw "/api/v1/namespaces/monitoring/services/${PROM_SVC}/proxy/api/v1/query?query=$2" >"$out" || { rm -f "$out"; return 1; }
    fi
    [ -s "$out" ] || { rm -f "$out"; return 1; }
    printf '%s\n' "$out"
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# 一条表达式取回三个切面，但**不能写成裸 `or`**：集合运算按「除指标名以外的全部标签」
# 匹配，而 `cogneva_task_unowned_rows{status="pending"}` 与 `cogneva_tasks_current{status="pending"}`
# 的其余标签逐字相同，于是右边那条被判成「左边已有」而静默丢掉——2026-10-24 实测：裸 `or`
# 取回来只有行数与最久未动两个族，未主那一族一条都没有，而单独查它是有数据的。
# `label_replace` 给右边每条加一个只有它自己有值的标签，集合不再相等，三族都留下。
enc=$(python3 -I -c 'import sys,urllib.parse;print(urllib.parse.quote(sys.argv[1],safe=""))' \
    'cogneva_tasks_current or label_replace(cogneva_task_unowned_rows, "reading_family", "unowned", "", "") or label_replace(cogneva_task_oldest_untouched_seconds, "reading_family", "oldest", "", "")')

if ! json=$(prom_query "$work/tasks" "$enc"); then
    [ "$prom_mode" = 1 ] && exit 3   # 文本暴露格式下读不到就一条序列都不印（与别的生产者同一套约定）
    echo "tasks_rows_read=unread"
    echo "tasks_reading_verdict=unread (Prometheus 查询没取回来)"
    exit 3
fi

python3 -I - "$json" "$prom_mode" <<'PY' || exit 3
import json, sys

# 同一份账会被多个 Pod 各报一份（今天实测 `cogneva` 与 `cogneva-evolution` 两份，
# 数值完全相同）。按 status 取最大值：**加总会把一份账数成两份**，而取最大只在
# 「发布者之间真的不一致」时才会选一个——那种情况单独印出来，不掩盖。
PROM = sys.argv[2] == "1"
doc = json.load(open(sys.argv[1], encoding="utf-8"))
if doc.get("status") != "success":
    if PROM:
        sys.exit(3)
    print("tasks_rows_read=unread")
    print("tasks_reading_verdict=unread (Prometheus 返回 status=%s)" % doc.get("status"))
    sys.exit(3)

series = doc.get("data", {}).get("result", [])
if not series:
    # 序列在、账是空的：这是「量到了一个 0」还是「生产者没了」，两者在 Prometheus 里同形，
    # 所以**不印 `tasks_rows_read 0`**——那一行会被读成后者。印 `tasks_graph_present 0`
    # 让消费面知道生产者跑过，而面格仍然读到 absent，这是诚实的形状。
    if PROM:
        print("# TYPE tasks_graph_present gauge")
        print("tasks_graph_present 0")
    else:
        print("tasks_rows_read=absent")
        print("tasks_publishers=0")
        print("tasks_reading_verdict=absent (序列在，账里没有任何一行；生产者没了与账是空的同形)")
    sys.exit(0)

per_publisher = {}   # instance -> {status: value}
# 同一份快照的另外两个切面（应用发布，这里只读不再发）。按 `__name__` 拆开：
# 一条表达式 `A or B or C` 取回来的是一个混合向量，不按名字分会把「没主的行数」
# 当成「总行数」加进去——那正是这条读数过去答不出「谁手上」的代价换来的教训。
unowned = {}         # instance -> {status: value}
oldest = []          # (agent, instance, seconds)
for s in series:
    inst = s["metric"].get("instance") or s["metric"].get("pod") or "?"
    name = s["metric"].get("__name__") or "cogneva_tasks_current"
    try:
        val = float(s["value"][1])
    except (KeyError, IndexError, ValueError):
        continue
    if name == "cogneva_task_unowned_rows":
        unowned.setdefault(inst, {})[s["metric"].get("status", "-")] = val
        continue
    if name == "cogneva_task_oldest_untouched_seconds":
        oldest.append((s["metric"].get("agent", "-"), inst, val))
        continue
    per_publisher.setdefault(inst, {})[s["metric"].get("status", "-")] = val

if not per_publisher:
    # 只有旁的两个切面、没有行数：账的骨架读不到，仍是 absent（不许拿切面冒充总数）。
    if PROM:
        print("# TYPE tasks_graph_present gauge")
        print("tasks_graph_present 0")
    else:
        print("tasks_rows_read=absent")
        print("tasks_publishers=0")
        print("tasks_reading_verdict=absent (序列在，账里没有任何一行；生产者没了与账是空的同形)")
    sys.exit(0)

# 每个发布者报的是**整份快照**，所以「一份账」的单位是发布者，不是状态格。
# 按状态取最大会让分歧变成加总：A 说 pending 2037/running 1、B 说 2038/0 时，
# 真实总数只有一个（2038，任务从 pending 转 running），按格取最大却合出 2039。
# 取「各发布者总数里最大的那个」的整份快照，分歧靠下面的逐个印暴露，不靠加总。
per_publisher_total = {inst: sum(s.values()) for inst, s in per_publisher.items()}
top = max(per_publisher_total, key=lambda i: per_publisher_total[i])
by_status = dict(per_publisher[top])
# 「一致」判的是**总数**与**不会再动的状态**，不是逐格相等。
#
# 两个发布者读的是同一份账、在不同的时刻读：pending / scheduled / running 这三种
# 状态之间每次调度都会互相搬家，两个快照自然对不齐。2026-11-02 实测：一边
# pending=2007 scheduled=1519，另一边 pending=2003 scheduled=1523——**两边总数都是
# 3675**，差的四行只是在两次读之间换了个状态格。逐格相等于是把一次快照错位读成
# 「两个发布者在读不同的账」，而这张图一直在跑，这条读数就一直红：一个只回答
# 「两拍的相位差」的判据，在恒红的读数里等于没有判据。
#
# 真的读错了账会在这两处露出来：总数不同（少了几行或多了一片），或者终态
# （completed / failed / cancelled）不同——终态只在一次完成时变化，两个快照看见的
# 是同一份账，除了一次完成恰好落在两次读之间。那一次由告警自身的 `for:` 滤掉，
# 不在这里放宽容差：容差会连带放过真的少一行的发布者。
MOVABLE = {"pending", "scheduled", "running"}


def _settled(stats):
    total = sum(stats.values())
    terminal = tuple(sorted((k, v) for k, v in stats.items() if k not in MOVABLE))
    return (total, terminal)


agree = len({_settled(s) for s in per_publisher.values()}) == 1
total = per_publisher_total[top]

if PROM:
    # The row count itself is deliberately not republished here any more. The
    # application publishes `cogneva_tasks_readings{readout="tasks_rows_read"}`
    # from the same snapshot it builds the status vector from, so a second series
    # for that number would leave two writers behind one quantity: when they
    # differ, nothing says which one is stale. What stays is what the application
    # does not publish -- the per-status split, the publisher count, and whether
    # the publishers agree -- because those exist only in this reading.
    print("# TYPE tasks_rows_by_status gauge")
    for st, v in sorted(by_status.items()):
        print('tasks_rows_by_status{status="%s"} %d' % (st, int(v)))
    print("# TYPE tasks_publishers gauge")
    print("tasks_publishers %d" % len(per_publisher))
    print("# TYPE tasks_publishers_agree gauge")
    print("tasks_publishers_agree %d" % (1 if agree else 0))
    print("# TYPE tasks_graph_present gauge")
    print("tasks_graph_present 1")
    sys.exit(0)

print("tasks_publisher_of_record=%s (总数取它的整份快照)" % top)
print("tasks_rows_read=%d" % total)
print("tasks_status " + " ".join("%s=%d" % (k, int(v)) for k, v in sorted(by_status.items())))
print("tasks_publishers=%d tasks_publishers_agree=%s" % (len(per_publisher), "yes" if agree else "NO"))
# 两个发布者不一致时，最大值把差的那份盖掉了——所以逐个印。同形于「取最大不掩盖」：
# 取最大本身是必须的（否则一份账被数成两份），但取完要留下原始分布。
for inst in sorted(per_publisher):
    stats = per_publisher[inst]
    print("tasks_publisher %s %s" % (inst, " ".join("%s=%d" % (k, int(v)) for k, v in sorted(stats.items()))))
# 「各在谁手上」由应用发布的那两个切面回答；这里只读、不再发一份（同一个量两条
# 序列时，两者不一致就没有人说得清哪一条是旧的）。切面不在时仍必须说清是**没取到**
# 而不是「没有这个量」——两者对读者是同一个空白，对修法却是两件事。
if unowned:
    u = unowned[top] if top in unowned else next(iter(unowned.values()))
    print("tasks_unowned " + " ".join("%s=%d" % (k, int(v)) for k, v in sorted(u.items())))
else:
    print("tasks_unowned=absent (cogneva_task_unowned_rows 这一拍没有序列)")
if oldest:
    for agent, inst, secs in sorted(oldest):
        print("tasks_oldest_untouched agent=%s %ds (instance=%s)" % (agent, int(secs), inst))
else:
    print("tasks_oldest_untouched=absent (cogneva_task_oldest_untouched_seconds 这一拍没有序列)")
print("tasks_owner_label=%s (由 cogneva_task_unowned_rows 与 cogneva_task_oldest_untouched_seconds 回答)"
      % ("unowned_by_status" if (unowned or oldest) else "absent"))
print("tasks_reading_source=prometheus:cogneva_tasks_current")
PY
rc=$?
[ "$rc" = 0 ] || exit "$rc"

if [ -n "$cutoff" ]; then
    since=$(python3 -I - "$cutoff" <<'PY'
import sys, datetime
raw = sys.argv[1]
try:
    print(int(float(raw)))
except ValueError:
    dt = datetime.datetime.fromisoformat(raw.replace("Z", "+00:00"))
    if dt.tzinfo is None:
        dt = dt.replace(tzinfo=datetime.timezone.utc)
    print(int(dt.timestamp()))
PY
) || { echo "deployed_since=unread (时刻读不懂：$cutoff)"; exit 0; }

    if ! kube get rs -n "$NAMESPACE" -o json >"$work/rs.json"; then
        echo "deployed_since=unread (ReplicaSet 读不回来)"
        exit 0
    fi
    kube get deploy -n "$NAMESPACE" "$DEPLOYMENT" -o json >"$work/deploy.json" 2>/dev/null

    python3 -I - "$work/rs.json" "$work/deploy.json" "$DEPLOYMENT" "$since" <<'PY'
import json, sys, datetime

rs_doc = json.load(open(sys.argv[1], encoding="utf-8"))
deploy_path, name, since = sys.argv[2], sys.argv[3], int(sys.argv[4])

def ts(s):
    return datetime.datetime.fromisoformat(s.replace("Z", "+00:00")).timestamp()

rollouts = []
for it in rs_doc.get("items", []):
    m = it["metadata"]
    ann = m.get("annotations", {})
    owner = [o for o in m.get("ownerReferences", []) if o.get("kind") == "Deployment"]
    if not owner or owner[0].get("name") != name:
        continue
    if "deployment.kubernetes.io/revision" not in ann:
        continue
    imgs = [c["image"].split(":")[-1] for c in it["spec"]["template"]["spec"]["containers"]
            if "cogneva" in c.get("image", "")]
    rollouts.append((ts(m["creationTimestamp"]), m["creationTimestamp"], ann["deployment.kubernetes.io/revision"], imgs[0] if imgs else "-"))

rollouts.sort()
after = [r for r in rollouts if r[0] >= since]
print("deployed_since=%d deployment=%s since=%s" % (len(after), name, datetime.datetime.fromtimestamp(since, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")))
for started, created, rev, img in after:
    print("deployed_rev rev=%s at=%s image=%s" % (rev, created, img))

try:
    dep = json.load(open(deploy_path, encoding="utf-8"))
    imgs = [c["image"] for c in dep["spec"]["template"]["spec"]["containers"]]
    live = [i.split(":")[-1] for i in imgs if "cogneva" in i]
    print("live_rev=%s" % (live[0] if live else "-"))
except (OSError, KeyError, IndexError, ValueError):
    print("live_rev=unread")
PY
fi

exit 0
