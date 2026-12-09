#!/usr/bin/env bash
# 宿主侧读数的一个共同出口：一个进程、一个端口、一张登记表，把各面自己的生产者并起来。
#
# 为什么不再一面一根线：这些读数的生产者都只能待在宿主上（它们读的正是「镜像有没有换上来」，
# 做进镜像就等于让它等它自己报告的那次滚动），而每多一面就多一个 systemd 单元、一个端口、
# 一条 ScrapeConfig、一次节点打标的维护面。端口是这台机器上最稀缺的资源，十四面 absent 时
# 按面各占一个，撞端口只是时间问题（2026-10-20 已经撞了一次：9465 同时被两面点名）。
#
# 但**不能简单合成一个端点就完**：合成之后 `up{job=...}` 只答「这个聚合器还活着」，某一面
# 的生产者死掉时它的序列会停在最后一次的值上，看上去仍然新鲜——那正是「落地≠生效」那个
# 面自己的病。所以每拍对每个生产者单独判活，并把它落成序列：
#   host_reading_producer_up{producer="…"}         1 跑完了 / 0 没跑成（超时、崩了、脚本不在）
#   host_reading_producer_unreadable{producer="…"} 1 跑了但它的输入读不到（生产者自己退 3）
# 生产者自己退 3 时**一条序列都不印**（不是印 0）：没量到与量到 0 必须不同形，这条规矩
# 在每个生产者内部成立，聚合器不许把它抹平。
#
# 名册：每个生产者脚本头里的三行自声明（`cogneva-readings-declared.sh` 扫出来），一行一个
# `${名字}<TAB>${脚本路径}<TAB>${说明}<TAB>${它发哪些序列}`。
# 加一面＝加一行，不再加端口、不再加单元、不再加 ScrapeConfig。
#
# 第四列是这条链最前面的那本**账**，也是聚合器唯一替别人下的一句话：
# **端点上的每一条序列，都必须能在账本里找到自己那一行**。写法是逗号分隔的族名，
# 判词后面缀 `=verdict`。每拍收集时逐生产者比对「它真的印了什么」与「账本说它会印什么」，
# 印出来却没在账本里登记的 ⇒ `host_reading_series_undeclared > 0`。
#
# 为什么这一步必须在这一层做：只有聚合器同时握着「一个个生产者的完整输出」。另起一个生产者
# 去比对，它得先抓 9464——而 9464 正是它自己这一拍要拼出来的东西（`--serve` 期间生产者
# 是同步跑的），那是一条把自己挂死的边；改成读快照又会把「上一小时有、这一小时没有」
# 洗成新鲜读数。放在这里，账本与读数在同一拍、同一份字节上对账。
#
# 三个数分开印，因为它们不是同一种事：
#   host_reading_series_total                这一拍端点上一共有几条序列（分母）
#   host_reading_series_undeclared           印了但账本没登记的（判词：账本漏了，或者有人
#                                            悄悄加了序列——这两种都要有人补一行）
#   host_reading_series_declared_not_emitted 登记了但这一拍没印的（**值不是判词**：只在
#                                            坏事件才创建的序列本来就该缺席；但它得印出来，
#                                            否则「改名了」与「条件没触发」逐字同形）
#   host_reading_series_vanished             登记了、这一拍的生产者**也跑成了**（退 0/1），
#                                            却没印出来的那几条（判词）。上一条里混着两种东西，
#                                            分不开就只能当值看：账本把只在坏事件才印的序列标
#                                            `=error`，剩下的缺席就是生产者改名、分支漏了或
#                                            换了模式。生产者退 3 的拍不算——「读不到」已经有
#                                            `host_reading_producer_unreadable` 这一条。
#
# `=conditional:<在场序列>` 是第三档：这一拍**没有数据**，所以那一族一条也不印。它与
# 「分支被改坏了」在输出面上逐字同形，区别只在同一条登记行里有没有印出那条在场序列
# （例如没有判过用例时 `eval_bench_cases 0` 仍然印）。在场序列印了 ⇒ 缺席是数据空，不计；
# 在场序列自己也没印 ⇒ 这一段根本没跑，照旧算消失。
# 见证还可以点到**一组标签**：`name{label="value"}` 要求那一族以这组标签在场。只有族名时
# 见证只能证明「这一段印过东西」，对一条总在印的判词（`state{state=…}`）等于没有约束；
# 点标签才分得出「这一拍没有数据」与「出事了」（见 `refusal_redispatch` 的登记行）。
#
# 三个后缀可以**叠**：`disk_trend_days_to_trigger_margin=verdict=conditional:disk_trend_trigger_line_readable`
# 说的是「它是判词（有规则在读它），而且这一拍只有触发线读得出来时才印」。判词与
# 「这一拍没有数据」是两件独立的事，不是互斥的两档；把它写成互斥，一条健康的盘就会让
# 一条被规则读着的判词每拍报自己消失——2026-10-26 端点上 `host_reading_series_vanished 3`
# 就是这么来的，而报警器的静音正是这么积累的。
#
# **生产者契约**（加一行的人要遵守的三条）：
#   1. 脚本支持 `--prometheus`，按文本暴露格式打印；退出码 0 绿 / 1 红 / 3 读不到。
#   2. 退 3 时**一条序列都不印**，连 `# HELP` 也不印：缺席要长得像缺席，不能像 0。
#   3. 非注释行必须是 `<序列名>[{标签}] <数>`。聚合器**逐段自检**这一条再拼——不是拼完
#      整体检查：整体检查能发现整张表解析不了，却指不出是哪一段写坏的。
#      最典型的破法是拼接本身：命令替换吃掉段尾换行，上一段最后一个数与下一段的
#      `# HELP` 粘成 `1#`，Prometheus 把整条抓取判 down（实测
#      `strconv.ParseFloat: parsing "1#": invalid syntax`）。这是「两个正确的片段拼出
#      一个错误整体」，只在有合成端点时才会出现。
#
# 用法：
#   bash scripts/host/cogneva-host-readings.sh                 # 跑一拍，key=value
#   bash scripts/host/cogneva-host-readings.sh --prometheus    # 跑一拍，文本暴露格式
#   bash scripts/host/cogneva-host-readings.sh --serve 0.0.0.0:9464
#   bash scripts/host/cogneva-host-readings.sh --roster      # 只印树上的自声明（四列），不跑生产者
# 退出码：0 每个生产者都跑成了 / 1 至少一个没跑成 / 3 一个都没跑成（端口回 503）；
#        `--roster` 下 3 表示这棵树上一条自声明都没有
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="${COGNEVA_HOST_READINGS_ROOT:-$(cd "$HERE/../.." && pwd)}"
# 名册的**文件**来源只留给夹具与离线复跑（`COGNEVA_HOST_READINGS_TABLE` 指向一份表）。
# 生产上不设这个变量，就没有这份来源：名册只有「树上自声明」与「图里那本账」两种。
# 从前那份手写的 `scripts/data/host-readings.tsv` 2026-10-29 退役——它让一条读数在
# 两个地方各存在一次，而两边分家的样子在读数面上是「某个生产者不见了」。
TABLE="${COGNEVA_HOST_READINGS_TABLE:-}"
# 名册正本的读法：进程外的一支脚本，进 Pod 读图，印回与 TABLE 相同的四列。
ROSTER_READER="${COGNEVA_READINGS_ROSTER_READER:-$HERE/cogneva-readings-roster.sh}"
# 树上的自声明怎么扫：也是进程外的一支（唯一的扫法），别的读者共用同一个答案。
DECLARED_READER="${COGNEVA_READINGS_DECLARED_READER:-$HERE/cogneva-readings-declared.sh}"
# 会跑读数的树不止这一棵：评测那几条留在公开仓里（跑法是能力，不是私有知识），它们的
# 脚本头同样自声明。名册只扫本树时，一次搬家就把一条读数从名册上摘掉，而症状是两个面
# 的首读数印 `absent`、没有任何一格说「生产者搬走了」——2026-11-04 实测：`eval-evidence-
# reading.sh` 随公开仓那一笔搬走之后，`eval_judged_cases`／`eval_bench_cases` 从 00:49Z
# 起再没有样本，连两条告警的在场证明（`host_reading_producer_up{producer="eval_evidence"}`）
# 一起变成空集，于是所有评测告警同时静音。
#
# 生产者可能落在别的检出里（私有仓、邻仓）。**额外根由安装器在单元里显式给出**
# （`COGNEVA_HOST_READINGS_EXTRA_ROOTS`，冒号/逗号/空白分隔），不查任何登记表：
# 「这台机器上还有哪些克隆」不是这条读数能自己知道的，写进一张表只会让它漂。
# `COGNEVA_HOST_READINGS_REPO` 是单值的兼容写法。只在根下真有 `scripts/` 时才算一棵。
extra_roots() {
    local raw r
    raw="${COGNEVA_HOST_READINGS_EXTRA_ROOTS:-${COGNEVA_HOST_READINGS_REPO:-}}"
    for r in ${raw//[:,]/ }; do
        [ -n "$r" ] || continue
        [ "$r" = "$ROOT" ] && continue
        [ -d "$r/scripts" ] || continue
        printf '%s\n' "$r"
    done
}

# 生产者脚本可能落在本树或任一额外根里，名册第二列记的是**相对它自己那棵树的根**的路径。
# 先本树、再按给定顺序找额外根；都没有才是 `missing`——把「搬走了」与「没落地」分开。
script_path() { # <相对路径> → 绝对路径；都找不到时退 1
    local p="$1" r
    if [ -f "$ROOT/$p" ]; then printf '%s\n' "$ROOT/$p"; return 0; fi
    while IFS= read -r r; do
        [ -n "$r" ] || continue
        if [ -f "$r/$p" ]; then printf '%s\n' "$r/$p"; return 0; fi
    done < <(extra_roots)
    return 1
}
ADDR="${COGNEVA_HOST_READINGS_ADDR:-0.0.0.0:9464}"
INTERVAL="${COGNEVA_HOST_READINGS_INTERVAL:-60}"
# 一拍里同时跑几个生产者，**由这一格自己的读数导出**：每个生产者最近一次跑完的耗时
# 加起来，除以这一拍的周期，向上取整就是「一拍要在周期内跑完多少个」。实测 2026-10-30
# 五十个生产者串行 2 分 14 秒、周期 60 秒 ⇒ 3；机器更慢或生产者更多时它自己跟着涨。
# 一次都还没跑完（冷启动）时并发数＝名册条数（一次全派出去），并标 `unmeasured`——
# 「量不到」与「量到就是这么小」在读数面上必须分得开。按 1 跑不行：`wait -n` 的槽会被
# 第一个卡住的生产者占死，那一拍就不动了。
# 上限是名册里的生产者个数：并发数超过它没有意义。

# `=conditional:` 的见证在不在。只写族名时看族名（与从前一样）；带了标签选择器就要求
# 那一族**以这组标签**印出来——`state{state="idle_no_runs"}` 在场才说明「这一拍没数据」，
# 换成 `state="not_wired"` 在场就是另一件事（有人接错了线），那时见证不成立、照旧算消失。
companion_present() { # <见证>；读 collect 的 locals：names（族名）与 keys（族名＋标签）
    local c="$1" esc
    if ! printf '%s' "$c" | grep -q '{'; then
        printf '%s\n' "$names" | grep -qxF -- "$c"
        return
    fi
    esc="$(printf '%s' "$c" | sed 's/[].[\*^$()+?{}|]/\\&/g')"
    printf '%s\n' "$keys" | grep -qE -- "^${esc}($|[,}])"
}

# 图名册：一拍一读，单飞、不等。上一次跑完的 (正文, 退出码) 是这一拍能用的那一份；
# 还没有就先发一份、这一拍记 `pending`，下一拍起用它的结果。读图这一步此前是唯一
# 还带 `timeout` 的地方——它挡在 collect 的最前头，一跳住整拍就停。改成同样的形状：
# 不再有人等它，卡住的那一份只让这一格停在旧值上，归因看 `roster_*` 那几行。
roster_graph_read() { # <state dir>；结果放 ROSTER_GRAPH_OUT / ROSTER_GRAPH_RC
    local dir="$1/roster" pid
    ROSTER_GRAPH_OUT=""; ROSTER_GRAPH_RC=125
    mkdir -p "$dir" 2>/dev/null || return 0
    pid="$(cat "$dir/pid" 2>/dev/null)"
    if [ -z "$pid" ] || ! kill -0 "$pid" 2>/dev/null; then
        (
            bash "$ROSTER_READER" >"$dir/out.tmp" 2>/dev/null
            rc=$?
            mv -f "$dir/out.tmp" "$dir/out" 2>/dev/null
            printf '%s\n' "$rc" >"$dir/rc.tmp" && mv -f "$dir/rc.tmp" "$dir/rc" 2>/dev/null
        ) >/dev/null 2>&1 &
        printf '%s\n' "$!" >"$dir/pid"
    fi
    ROSTER_GRAPH_OUT="$(cat "$dir/out" 2>/dev/null)"
    ROSTER_GRAPH_RC="$(cat "$dir/rc" 2>/dev/null)"
    case "$ROSTER_GRAPH_RC" in ''|*[!0-9]*) ROSTER_GRAPH_RC=125 ;; esac
    return 0
}

# 树与图不一致时把树灌进图：同样单飞、不等——灌的结果下一拍在 `roster_sync` 里看得到。
roster_graph_import() { # <state dir>；stdin = 树名册
    local dir="$1/roster/import" pid
    mkdir -p "$dir" 2>/dev/null || return 0
    pid="$(cat "$dir/pid" 2>/dev/null)"
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
        return 0
    fi
    (
        cat >"$dir/in.tmp" 2>/dev/null
        mv -f "$dir/in.tmp" "$dir/in" 2>/dev/null
        bash "$ROSTER_READER" --import <"$dir/in" >/dev/null 2>&1
        printf '%s\n' "$?" >"$dir/rc.tmp" && mv -f "$dir/rc.tmp" "$dir/rc" 2>/dev/null
    ) >/dev/null 2>&1 &
    printf '%s\n' "$!" >"$dir/pid"
    return 0
}

# 一拍要发多少个生产者：最近一次跑完的耗时之和 ÷ 周期，向上取整，夹在 [1, 生产者数]。
# 输出「<并发数> <measured|unmeasured>」。耗时读每个生产者状态目录里的 `secs`（那一跑
# 真跑完才会写）；一个都读不到时按 1 跑，并如实标 unmeasured。
beat_parallelism() { # <state dir> <周期秒> <名册>；输出 "<par> <source>"
    local dir="$1" interval="$2" roster="$3"
    local name rest slug secs total="0" count=0 measured=0 seen=" "
    # keep: 删掉这个界，间隔缺失/非法时会按 0 去算并发并除零；60 是一拍的约定起点
    case "$interval" in ''|*[!0-9]*|0) interval=60 ;; esac
    while IFS=$'\t' read -r name rest; do
        case "$name" in ''|'#'*) continue ;; esac
        case "$seen" in *" $name "*) continue ;; esac
        seen="$seen$name "
        count=$((count + 1))
        slug="$(printf '%s' "$name" | tr -c 'A-Za-z0-9_.-' '_')"
        secs="$(cat "$dir/runs/$slug/secs" 2>/dev/null)"
        if printf '%s' "$secs" | grep -Eq '^[0-9]+([.][0-9]+)?$'; then
            total="$(LC_ALL=C awk -v a="$total" -v b="$secs" 'BEGIN{printf "%.6f", a+b}')"
            measured=$((measured + 1))
        fi
    done <<<"$roster"
    if [ "$count" -eq 0 ]; then
        printf '1 unmeasured'
        return 0
    fi
    if [ "$measured" -eq 0 ]; then
        # 冷启动：一次都还没跑完，没有耗时可导。这一拍把它们**一次全部派出去**（并发数
        # ＝名册条数），并在读数里标 unmeasured——「量不到」与「量到就是这么小」必须
        # 分得开。按 1 跑不行：`wait -n` 的槽会被第一个卡住的生产者占死，整拍就不动了，
        # 而那正是 N58 要保住的不变量（卡住不挡别人）。
        printf '%s unmeasured' "$count"
        return 0
    fi
    printf '%s measured' "$(LC_ALL=C awk -v t="$total" -v i="$interval" -v n="$count" \
        'BEGIN{ p = int(t / i); if (p * i < t) p++; if (p < 1) p = 1; if (p > n) p = n; print p }')"
}

# 扫树自声明：与读图同一个形状——单飞、不等。上一次扫完的结果是这一拍用的那一份；
# 还没有（冷启动）就等这一拍自己发起的那一次，一次而已。之后扫树卡住只让这一格停在
# 旧名册上，归因看 `roster_scan=` 那一格，不拖任何一拍。
roster_tree_read() { # <state dir>；结果放 ROSTER_TREE_OUT / ROSTER_TREE_RC / ROSTER_TREE_STUCK
    local dir="$1/roster-tree" pid started scan_pid
    ROSTER_TREE_OUT=""; ROSTER_TREE_RC=125; ROSTER_TREE_STUCK=""
    mkdir -p "$dir" 2>/dev/null || return 0
    pid="$(cat "$dir/pid" 2>/dev/null)"
    if [ -z "$pid" ] || ! kill -0 "$pid" 2>/dev/null; then
        date +%s >"$dir/started"
        (
            bash "$0" --scan-roster >"$dir/out.tmp" 2>/dev/null
            rc_scan=$?
            mv -f "$dir/out.tmp" "$dir/out" 2>/dev/null
            printf '%s\n' "$rc_scan" >"$dir/rc.tmp" && mv -f "$dir/rc.tmp" "$dir/rc" 2>/dev/null
        ) >/dev/null 2>&1 &
        scan_pid="$!"
        printf '%s\n' "$scan_pid" >"$dir/pid"
        if [ ! -f "$dir/out" ]; then
            # 冷启动：这一拍没有上一份可用的名册，等自己发起的那一次（名册是派发的输入，
            # 没有它这一拍无事可做）。这一次等完，往后每一拍都只读结果。
            wait "$scan_pid" 2>/dev/null || true
        fi
    else
        started="$(cat "$dir/started" 2>/dev/null)"
        case "$started" in
            ''|*[!0-9]*) ROSTER_TREE_STUCK=0 ;;
            *) ROSTER_TREE_STUCK=$(( $(date +%s) - started )) ;;
        esac
    fi
    ROSTER_TREE_OUT="$(cat "$dir/out" 2>/dev/null)"
    ROSTER_TREE_RC="$(cat "$dir/rc" 2>/dev/null)"
    case "$ROSTER_TREE_RC" in ''|*[!0-9]*) ROSTER_TREE_RC=125 ;; esac
    return 0
}

# 名册的第三种来源，也是唯一不需要人再写第二遍的那种：**生产者自己声明自己**。
# 一个脚本在头几行里写 `# reading: producer=<名字>`（可再加 `note=`、`series=`），它就是一
# 条读数——加一条读数等于加一个脚本，没有第二份表要同步。头几行之外的同形状注释不算，
# 否则脚本正文里提一句就会多出一条名册行。
#
# 扫法本身不在这一支里：`cogneva-readings-declared.sh` 是**唯一的读法**，别的要问「树上有
# 哪些读数」的地方（判词读者那一面、面首读数消费者那一面、门）都调它。两处各写一遍扫法，
# 下一次改口径（比如声明窗口从 40 行变成显式结束标记）就只会改到其中一处，而分家的样子
# 是「同一个问题两个答案」。
discover_roster() {
    local out extra r
    out="$(COGNEVA_READINGS_DECLARED_ROOT="$ROOT" bash "$DECLARED_READER" 2>/dev/null)" || out=""
    # 额外根（私有仓等）的自声明并进来。它读不到时**不**影响本树那一份：那只是少了一棵
    # 可选来源，与本树一条声明都没有是两件事，后者才该走图里的账。
    while IFS= read -r r; do
        [ -n "$r" ] || continue
        extra="$(COGNEVA_READINGS_DECLARED_ROOT="$r" bash "$DECLARED_READER" 2>/dev/null)" || extra=""
        # 命令替换吃掉了两段的段尾换行，直接相接会把本树最后一行与另一棵第一行粘成
        # 一行（实测粘出一个叫 `…window_dayseval_evidence` 的生产者）。补一个分隔。
        if [ -n "$extra" ]; then
            if [ -n "$out" ]; then out="$out"$'\n'"$extra"; else out="$extra"; fi
        fi
    done < <(extra_roots)
    # 空=没声明：交个空行出去会让调用方把它读成「有一行，只是这一行什么都没有」。
    [ -n "$out" ] || return 0
    printf '%s\n' "$out"
}

# 两本账差几行（集合差，按行排序后比）。0 才是同一本账。
roster_difference() { # <甲的正文> <乙的正文>
    local a="$1" b="$2" n
    n="$(diff \
        <(printf '%s\n' "$a" | sed '/^[[:space:]]*#/d;/^[[:space:]]*$/d' | sort) \
        <(printf '%s\n' "$b" | sed '/^[[:space:]]*#/d;/^[[:space:]]*$/d' | sort) \
        | grep -c '^[<>]')"
    case "$n" in ''|*[!0-9]*) n=0 ;; esac
    printf '%s' "$n"
}

# 每个生产者单飞、这一拍不等它；卡住不靠界杀掉，靠归因。
#
# 每个生产者在 `~/.local/state/cogneva/host-readings/runs/<名字>/` 里有一份自己的状态：
# `pid`（还在跑的那一跑）、`started`（它从何时开始）、`path`（卡在哪个脚本上——归因）、
# 以及最近一次跑完的 `out`/`rc`/`secs`。
#
# 一拍的动作只有两件：上一跑已经结束的生产者，重新发一份；还在跑的，跳过（单飞）。
# 记账时用每个生产者**最近一次跑完**的产物，并对还在跑的那一格印
# `host_reading_producer_stuck_seconds` 与一条 `# stuck producer=… cmd=…` 的归因行。
#
# 子进程的 stdout/stderr 也接走（`>/dev/null 2>&1`）：不接的话它继承调用方的管道，
# 一个卡住的生产者会让 `$( ... )` 迟迟等不到 EOF——那正是「卡住拖住整拍」从这里又长回来
# （2026-11-27 实测：离线测试在 `sleep 600` 的夹具上卡满 5 分钟）。
#
# 没有按生产者算的时间界：不杀。一个卡住的生产者占住的是它自己那一份单飞槽，别的照常；
# 它的序列变旧、卡了多久与卡在什么命令上都看得见，下一次它退出后自动接上。
host_readings_state_dir() {
    printf '%s' "${COGNEVA_HOST_READINGS_STATE_DIR:-${XDG_STATE_HOME:-$HOME/.local/state}/cogneva/host-readings}"
}

# 一拍跑完所有生产者，把结果分成两类：要印的正文，和每拍都得印的判活序列。
# 一个生产者失败只影响它自己那一段，别的照常印——这与「整族缺席」是两件事。
collect() {
    local name path _note series rc out bad_line full body="" up_gauge="" unread_gauge="" kv=""
    local stuck_gauge="" stuck_cmd_kv="" duration_gauge="" stuck_seconds=-1
    # 这一拍自己有多长：外部只能看「两次抓取的间隔」，而那读不出「一拍占了多少」，
    # 也读不出「它已经超了自己声明的周期」。在函数入口起表，出口落数。
    local beat_start="${EPOCHREALTIME:-}" beat_seconds=""
    # 撞上限的那一格与崩了的那一格在 `producer_up 0` 里同形，修法相反，所以单成一格。
    local elapsed=-1
    local sname names keys declared undeclared_list not_emitted_list conditional_pairs companion
    local ran=0 failed=0 unreadable=0 any_body=0 missing=0
    # 「脚本不在这一棵树上」与「生产者跑挂了」在 up=0 那一格逐字同形，而两者的修法相反
    # （一个是那一笔还没落，一个是它坏了）。所以缺脚本单独一格印，不是替 up 换值。
    local missing_gauge=""
    # 账本对账的累加器：all_names 是这一拍真的印出来的全部族名（去重后才算分母），
    # undeclared_n / not_emitted_n 是两个方向的计数，series_kv 是给人看的名册。
    local all_names="" undeclared_n=0 not_emitted_n=0 vanished_n=0 series_kv=""
    # 同一张表里同名两行是**已经坏了的账**：它会印出两条同名不同值的判活序列，
    # Prometheus 读成重复样本、整条抓取判 down，而那读起来像「聚合器坏了」。
    # 记账的人撞在同一条路径上是常态，所以这里逐行拦，并把它算进「账本对不上」那一个数。
    local seen_names="" dup_rows=0
    # 名册的来处，按「谁在自维护」排：
    #   1. **树上的自声明**（`# reading: producer=…`）：本地、便宜，加一条读数就是加一个脚本，
    #      没有第二份文件能跟它分家。
    #   2. 图里那本账：它是别人读的正本，由这一拍在「树说的」与「账上写的」不同时灌一次，
    #      所以它不是输入，而是投影——灌完之后图与树同一批行，谁读都一样。
    #   3. 文件：只留给还没有自声明的老树，或者连图都读不到的时候。
    #   生产上只有前两种；第三种是夹具/离线复跑显式注入的一份表（`COGNEVA_HOST_READINGS_TABLE`），
    #   手写的那份表已经退役。
    # 来源都要在读数里说得出来（`roster_source`），否则一次静默降级会让人以为自己在看正本。
    local roster="" roster_source="" roster_wouldbe="" roster_sync="" roster_drift=""
    local graph_roster="" grc=0
    # 扫树自声明走单飞缓存：这一拍用上一跑的结果；冷启动那一拍等自己发起的那一次。
    # 名册是派发的输入，卡住时这一格停在旧名册上并印出卡了多久（`roster_scan=`），
    # 不靠任何秒数去砍它。
    local roster_scan="done"
    if [ -f "$DECLARED_READER" ]; then
        roster_tree_read "$(host_readings_state_dir)"
        roster="$ROSTER_TREE_OUT"
        if [ -n "$ROSTER_TREE_STUCK" ]; then
            roster_scan="stuck:${ROSTER_TREE_STUCK}s"
        elif [ "$ROSTER_TREE_RC" -eq 125 ]; then
            roster_scan=pending
        fi
    else
        roster_scan=no_reader
    fi
    if [ -f "$ROSTER_READER" ]; then
        roster_graph_read "$(host_readings_state_dir)"
        graph_roster="$ROSTER_GRAPH_OUT"; grc="$ROSTER_GRAPH_RC"
    fi
    if [ -n "$roster" ]; then
        roster_source=tree
        if [ ! -f "$ROSTER_READER" ]; then
            roster_sync=no_reader
        elif [ "$grc" -eq 125 ]; then
            # 还没有一次跑完的读图结果：这一拍先记 pending，下一拍起用它。
            roster_sync=pending
        elif [ "$grc" -eq 0 ]; then
            # 差几行在**灌之前**量：灌完之后按构造相等，那时再量只会印个 0 假装对过账。
            roster_drift="$(roster_difference "$roster" "$graph_roster")"
            if [ "$roster_drift" = 0 ]; then
                roster_sync=same
            else
                printf '%s' "$roster" | roster_graph_import "$(host_readings_state_dir)"
                roster_sync=import_pending
            fi
        else
            roster_sync=import_failed
        fi
    else
        roster_wouldbe=no_declaration
        if [ -f "$ROSTER_READER" ] && [ "$grc" -eq 0 ] && [ -n "$graph_roster" ]; then
            roster="$graph_roster"
            roster_source=graph
        else
            roster_wouldbe="rc=$grc"
            # 树上一个自声明都没有、图也还没有跑出结果 ⇒ 这一拍**没有名册**。这不是
            # 「空名册」：用零个生产者算出来的「全都跑成了」与「一条都没配」逐字同形，
            # 修法相反。
            if [ -z "$TABLE" ] || [ ! -f "$TABLE" ]; then
                echo "unreadable=no_declaration"
                return 3
            fi
            roster="$(cat "$TABLE")"
            roster_source="file"
        fi
    fi
    # 生产者**并发跑**，串行只用来记账。
    #
    # 为什么必须并发：这一拍里有五十个生产者，串行跑一拍实测 2 分 14 秒（2026-10-30
    # 12:46，负载 18–34），而拉起它的定时器按 60 秒一拍。并发不改变任何一格的语义，
    # 只把「谁排在哪一行」之外的等待去掉；同时在飞的个数仍由 `PAR` 夹住（见下）。
    #
    # 并发不改变任何一格的语义：每个生产者写自己的两个文件（正文与退出码），**记账仍
    # 在下面按名册顺序单线程做**——所以「谁排在哪一行」决定的东西（重复名字只跑第一
    # 行、名册顺序、合计行）与串行时逐字相同。上限是 `COGNEVA_HOST_READINGS_PAR`
    # （默认 8）：不是越多越好，这些生产者自己还会打 API server 与网关。
    # 生产者**并发跑，但这一拍不等它们**。卡住的那个不靠界杀掉：它被归因——印出卡了多久、
    # 卡在哪条命令上——然后下一拍在它退出后接着跑。每个生产者**单飞**（上一跑还在就不再发
    # 一份），所以卡住最多占它自己那一个进程，不叠、也不挡别人。
    #
    # 这一拍发布的是每个生产者**最近一次跑完**的产物，连同它有多旧（`producer_duration_seconds`
    # 是那一跑的耗时；还在跑的那一格另印 `producer_stuck_seconds`）。以前那套「给每一格算一个
    # 时限、到点砍掉」的写法连同它的分位/余量/默认值一起删掉了：一次卡住的解法是查出它卡在
    # 什么上，而不是替它挑一个秒数。
    local state_dir run_seen="" idx=0 slug rdir pid started par par_source
    local prod_pids=() jp inflight=0
    state_dir="$(host_readings_state_dir)"
    mkdir -p "$state_dir/runs" 2>/dev/null || { echo "unreadable=no_state_dir"; return 3; }
    run_seen=""
    read -r par par_source <<<"$(beat_parallelism "$state_dir" "$INTERVAL" "$roster")"
    while IFS=$'\t' read -r name path _note series; do
        case "$name" in ''|'#'*) continue ;; esac
        idx=$((idx + 1))
        case " $run_seen " in
            *" $name "*) continue ;;
        esac
        run_seen="$run_seen $name"
        slug="$(printf '%s' "$name" | tr -c 'A-Za-z0-9_.-' '_')"
        rdir="$state_dir/runs/$slug"
        mkdir -p "$rdir" 2>/dev/null || continue
        if ! full="$(script_path "$path")"; then
            printf '127\n' >"$rdir/rc"
            : >"$rdir/out"
            : >"$rdir/pid"
            continue
        fi
        pid="$(cat "$rdir/pid" 2>/dev/null)"
        if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
            continue
        fi
        printf '%s\n' "$full" >"$rdir/path"
        date +%s >"$rdir/started"
        (
            t0="${EPOCHREALTIME:-0}"
            bash "$full" --prometheus >"$rdir/out.tmp" 2>/dev/null
            rc_run=$?
            t1="${EPOCHREALTIME:-0}"
            mv -f "$rdir/out.tmp" "$rdir/out" 2>/dev/null
            printf '%s\n' "$rc_run" >"$rdir/rc.tmp" && mv -f "$rdir/rc.tmp" "$rdir/rc" 2>/dev/null
            LC_ALL=C awk -v a="$t0" -v b="$t1" 'BEGIN{ if (a+0 <= 0 || b+0 <= 0) { print -1; exit } printf "%.3f", b-a }' \
                >"$rdir/secs.tmp" && mv -f "$rdir/secs.tmp" "$rdir/secs" 2>/dev/null
        ) >/dev/null 2>&1 &
        printf '%s\n' "$!" >"$rdir/pid"
        # 同时在飞的生产者数仍要有个上限：五十来个一起打 kubectl/psql，压的是 API server
        # 与库，不是这台机器。上限的存在理由是明确的；它的**值**今天是拍的（8），来源
        # 还没由「一拍要在周期内发完多少个」导出——这一格记在台账 N58 的差距里。
        # 队列只数**生产者**的并发：`jobs -rp` 会把后台的扫树/读图那几支也数进来，
        # 它们卡住时这一拍就排在它们后面等——那正是单飞缓存要拆掉的那一挡。
        prod_pids+=("$!")
        while :; do
            inflight=0
            for jp in "${prod_pids[@]}"; do
                kill -0 "$jp" 2>/dev/null && inflight=$((inflight + 1))
            done
            [ "$inflight" -lt "$par" ] && break
            wait -n 2>/dev/null || break
        done
    done <<<"$roster"

    idx=0
    while IFS=$'\t' read -r name path _note series; do
        case "$name" in ''|'#'*) continue ;; esac
        idx=$((idx + 1))
        # 第二行起跳过：只跑第一行。跳过的是**重复的那个名字**，不是这个生产者——
        # 它的序列第一行已经印过了，再跑一遍只会得到第二条同名样本。
        case " $seen_names " in
            *" $name "*)
                dup_rows=$((dup_rows + 1))
                series_kv="$series_kv"$'duplicate\t'"$name"$'\t'"$path"$'\n'
                continue
                ;;
        esac
        seen_names="$seen_names $name"
        ran=$((ran + 1))
        if ! script_path "$path" >/dev/null; then
            rc=127
            missing=$((missing + 1))
            missing_gauge="$missing_gauge$name 1"$'\n'
        else
            missing_gauge="$missing_gauge$name 0"$'\n'
            # 这一格用这个生产者**最近一次跑完**的产物；它现在还在跑的话，产物是旧的，
            # 另印它卡了多久与卡在哪条命令上。
            out=""
            rc=125
            elapsed=-1
            slug="$(printf '%s' "$name" | tr -c 'A-Za-z0-9_.-' '_')"
            rdir="$state_dir/runs/$slug"
            pid="$(cat "$rdir/pid" 2>/dev/null)"
            if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
                started="$(cat "$rdir/started" 2>/dev/null)"
                case "$started" in
                    ''|*[!0-9]*) stuck_seconds=0 ;;
                    *) stuck_seconds=$(( $(date +%s) - started )) ;;
                esac
                stuck_gauge="$stuck_gauge$name $stuck_seconds"$'\n'
                stuck_cmd_kv="$stuck_cmd_kv$name $(cat "$rdir/path" 2>/dev/null)"$'\n'
            fi
            [ -f "$rdir/out" ] && out="$(cat -- "$rdir/out")"
            [ -f "$rdir/rc" ] && rc="$(tr -d '[:space:]' <"$rdir/rc")"
            [ -f "$rdir/secs" ] && elapsed="$(tr -d '[:space:]' <"$rdir/secs")"
        fi

        case "$rc" in
            0|1)
                # 0/1 都是「判出来了」：生产者自己在退出码里区分绿与红，聚合器不重判。
                #
                # **每段先自检再拼**，而不是拼完整体检查一遍：整体检查能发现「整张表解析
                # 不了」，但指不出是哪一段写坏的。自检逐行做：非注释行必须是
                # `<序列名>[{标签}] <数>` 这一种形状；不这么查的话，`this is not
                # exposition` 也会被当成一条样本蒙混过去（首 token 恰好长得像名字）。
                #
                # 另一条：命令替换会吃掉正文末尾的换行，这里补回来。不补，上一段最后一个
                # 数与下一段的第一行会粘成 `1#`，Prometheus 把整条抓取判 down
                # （2026-10-20 实测 `strconv.ParseFloat: parsing "1#": invalid syntax`）。
                bad_line="$(printf '%s\n' "$out" \
                    | grep -vE '^[[:space:]]*#' \
                    | grep -vE '^[a-zA-Z_:][a-zA-Z0-9_:]*(\{[^}]*\})? [^ ]+$' \
                    | head -1)"
                if [ -n "$bad_line" ]; then
                    failed=$((failed + 1))
                    up_gauge="$up_gauge$name 0"$'\n'
                    unread_gauge="$unread_gauge$name 0"$'\n'
                    kv="$kv$name state=bad_body rc=$rc line=$bad_line"$'\n'
                    continue
                fi
                body="$body$out"$'\n'
                [ -n "$out" ] && any_body=1
                # 账本对账。名字在这一关之后是可信的（每一行都过了上面那条形状检查），
                # 所以可以按列切；账本里的 `=verdict` 标记是给判词读者那一面用的，
                # 这里只切族名。
                names="$(printf '%s\n' "$out" | grep -vE '^[[:space:]]*#' \
                    | sed -nE 's/^([a-zA-Z_:][a-zA-Z0-9_:]*)(\{[^}]*\})? .*/\1/p' | sort -u)"
                # 同一批样本连着标签一起留一份：`=conditional:` 的见证可以点到**某一组标签**
                # （见下），只留族名就分不出 `state="idle_no_runs"` 与 `state="not_wired"`。
                keys="$(printf '%s\n' "$out" | grep -vE '^[[:space:]]*#' \
                    | sed -nE 's/^([a-zA-Z_:][a-zA-Z0-9_:]*(\{[^}]*\})?) .*/\1/p' | sort -u)"
                # `printf '%s\n'` 而不是 `'%s'`：没有末尾换行时 `read` 在 EOF 上返回非零，
                # 循环体一次都不跑，于是整张账本读成空、每一条序列都报「未登记」。
                declared="$(printf '%s\n' "$series" | tr ',' '\n' | tr -d ' ' \
                    | while IFS= read -r entry; do
                          [ -z "$entry" ] && continue
                          # 后缀是**可以叠的**：一条序列既能是判词、又能这一拍没有数据。
                          # 按固定顺序剥一次不够——`name=verdict=conditional:witness` 先用
                          # `=verdict$` 剥不动（标记不在末尾），再用 `=conditional:.*$` 剥出
                          # 来的名字是 `name=verdict`，于是同一族同时被报成「未登记」与
                          # 「消失」，而它两条都不是。剥到没有标记可剥为止。
                          while :; do
                              case "$entry" in
                                  *=verdict) entry="${entry%=verdict}" ;;
                                  *=error) entry="${entry%=error}" ;;
                                  *=conditional:*) entry="${entry%=conditional:*}" ;;
                                  *) break ;;
                              esac
                          done
                          [ -n "$entry" ] && printf '%s\n' "$entry"
                      done | sort -u)"
                # `=error` 那几条缺席是设计（只在坏事件才印）。单独留一份，好让「跑成了
                # 却没印」只数剩下那些——混在一起数，值就永远比判词大，判词也就不用写了。
                by_design="$(printf '%s' "$series" | tr ',' '\n' | tr -d ' ' \
                    | sed 's/=conditional:.*$//' | sed -n 's/=error$//p' \
                    | sed '/^$/d' | sort -u)"
                # `=conditional:<在场序列>` 是第三种缺席：不是坏事件，是**这一拍没有数据**
                # （按基准的分值在没有判过用例时就一条也没有）。它与「分支被改坏了一条也不印」
                # 在输出面上逐字同形，区别全在同族的在场序列有没有印出来——所以这档必须点名
                # 那条证明，当着它印了才允许缺席；证明自己也没印，照旧算消失。
                #
                # 标记前允许一个前置标记（`=verdict` / `=error`）：判词与「这一拍没有数据」
                # 是两件事，不是互斥的两档，而判词读者那一面必须认得出这条序列。
                # 见证可以点到**某一组标签**：`name{label="value"}` 只在那一族以这组标签印出来
                # 时才算在场。有了它，「这一段没数据」与「这一段出事了」才分得开——只写族名
                # 时，一条总是印着的判词（例如 `state{state=…}`）会把**任何**缺席都豁免掉，
                # 于是见证退化成「这一族存在过」的同义反复。标签选择器里不许有逗号：整张
                # 表按逗号切，逗号会把一个条目切成两半。
                conditional_pairs="$(printf '%s' "$series" | tr ',' '\n' | tr -d ' ' \
                    | sed -n 's/^\([A-Za-z_:][A-Za-z0-9_:]*\)\(=[A-Za-z][A-Za-z0-9_]*\)\?=conditional:\([A-Za-z_:][A-Za-z0-9_:]*\({[^}]*}\)\?\)$/\1\t\3/p')"
                all_names="$all_names$names"$'\n'
                undeclared_list="$(comm -23 <(printf '%s\n' "$names" | sed '/^$/d') \
                    <(printf '%s\n' "$declared" | sed '/^$/d'))"
                while IFS= read -r sname; do
                    [ -z "$sname" ] && continue
                    undeclared_n=$((undeclared_n + 1))
                    series_kv="$series_kv"$'undeclared\t'"$name"$'\t'"$sname"$'\n'
                done <<<"$undeclared_list"
                not_emitted_list="$(comm -13 <(printf '%s\n' "$names" | sed '/^$/d') \
                    <(printf '%s\n' "$declared" | sed '/^$/d'))"
                while IFS= read -r sname; do
                    [ -z "$sname" ] && continue
                    not_emitted_n=$((not_emitted_n + 1))
                    series_kv="$series_kv"$'not_emitted\t'"$name"$'\t'"$sname"$'\n'
                    printf '%s\n' "$by_design" | grep -qxF -- "$sname" && continue
                    companion="$(printf '%s\n' "$conditional_pairs" \
                        | awk -F'\t' -v n="$sname" '$1 == n { print $2; exit }')"
                    if [ -n "$companion" ] && companion_present "$companion"; then
                        continue
                    fi
                    vanished_n=$((vanished_n + 1))
                    series_kv="$series_kv"$'vanished\t'"$name"$'\t'"$sname"$'\n'
                done <<<"$not_emitted_list"
                up_gauge="$up_gauge$name 1"$'\n'
                unread_gauge="$unread_gauge$name 0"$'\n'
                kv="$kv$name state=ok rc=$rc"$'\n'
                ;;
            3)
                unreadable=$((unreadable + 1))
                up_gauge="$up_gauge$name 1"$'\n'
                unread_gauge="$unread_gauge$name 1"$'\n'
                kv="$kv$name state=unreadable rc=3"$'\n'
                ;;
            *)
                failed=$((failed + 1))
                up_gauge="$up_gauge$name 0"$'\n'
                unread_gauge="$unread_gauge$name 0"$'\n'
                kv="$kv$name state=failed rc=$rc"$'\n'
                ;;
        esac
        # 这一格最近一次跑完用了多久（还在跑的用上一跑的值，另由 stuck 那两格说明）。
        case "${elapsed:-}" in ''|*[!0-9.-]*) elapsed=-1 ;; esac
        if [ "$elapsed" != "-1" ] && [ "${elapsed#-}" = "$elapsed" ]; then
            duration_gauge="$duration_gauge$name $elapsed"$'\n'
        fi
    done <<<"$roster"

    if [ "$ran" -eq 0 ]; then
        echo "unreadable=empty_table"
        return 3
    fi
    # 一个都没跑成时端口回 503（与单个生产者「读不到」同一种表态）：整条通道死了，
    # 不该继续回一张只有判活序列的空表让人以为「各面都没问题」。
    if [ "$failed" -eq "$ran" ]; then
        echo "unreadable=all_failed"
        return 3
    fi

    printf '%s\n' "$kv" | sed '/^$/d'
    # 合计行放在第一段（各段之前），否则它会落进最后一段、被当成一条判活序列印出去。
    # 一拍的实际长度与它自报的周期并排印：规则拿这两格相比就能说出「这条通道按比它
    # 声明的更慢的节奏发数」，而不必在规则里写死 60（写死的那一份会在有人改周期时静默过期）。
    beat_seconds="$(LC_ALL=C awk -v a="$beat_start" -v b="${EPOCHREALTIME:-0}" 'BEGIN{ if (a+0 <= 0 || b+0 <= 0) { print -1; exit } printf "%.3f", b-a }')"
    echo "producers=$ran failed=$failed unreadable=$unreadable missing=$missing any_body=$any_body"
    echo "beat_seconds=$beat_seconds beat_period_seconds=$INTERVAL"
    echo "beat_parallelism=$par_source:$par"
    # 名册是从哪来的。退回文件时把原因一起印出来：只写 file 会让人以为是配置选择，
    # 而不是「正本这一拍读不到」。
    case "$roster_source" in
        tree) echo "roster_source=tree roster_drift=${roster_drift:-unknown} roster_sync=${roster_sync:-none} roster_scan=${roster_scan:-done}" ;;
        graph) echo "roster_source=graph" ;;
        *) echo "roster_source=file why=${roster_wouldbe:-unset}" ;;
    esac
    echo "---"
    printf '%s\n' "$body"
    echo "---"
    printf '%s\n' "$up_gauge" | sed '/^$/d'
    echo "---"
    printf '%s\n' "$unread_gauge" | sed '/^$/d'
    echo "---"
    # 账本对账：分母与两个方向一行说完，名册逐条跟在后面（`undeclared` / `not_emitted`）。
    # 重复的行算进「账本对不上」那一个数：它既不是印了没登记、也不是登记了没印，
    # 但它同样是这本账少说了一件事，而且它的后果（整条抓取判 down）比前两种都重。
    printf 'series_total=%s undeclared=%s not_emitted=%s vanished=%s duplicate=%s\n' \
        "$(printf '%s' "$all_names" | sed '/^$/d' | sort -u | wc -l | tr -d ' ')" \
        "$((undeclared_n + dup_rows))" "$not_emitted_n" "$vanished_n" "$dup_rows"
    printf '%s' "$series_kv"
    echo "---"
    printf '%s' "$missing_gauge"
    echo "---"
    printf '%s' "$stuck_gauge"
    echo "---"
    printf '%s' "$stuck_cmd_kv"
    echo "---"
    printf '%s' "$duration_gauge"
}

print_kv() {
    # key=value 模式只报通道自身的状态：各面的读数由各自的脚本印，聚合器不替它们转述。
    printf '%s\n' "$RESULT" | sed -n '1,/^---$/p' | sed '$d'
    # 账本对账那一节跟出来：它是聚合器替全表下的**唯一**一句话，人查「谁没登记」时
    # 要的正是这份名册。
    printf '%s\n' "$RESULT" | awk 'BEGIN{n=0} /^---$/{n++; next} n==4{print}'
}

print_prom() {
    case "$RESULT" in
        unreadable=*) return 3 ;;
    esac
    local body up unread ledger missing stuck stuck_cmd durations
    # 按 `---` 切成六段：0 通道自身的 key=value、1 各生产者的正文、2/3/5 三条判活序列
    # （跑成没有 / 脚本在不在 / 是不是撞了自己的上限）、4 账本对账、6 撞上限的那一格。
    # 新段一律**追加在末尾**：插在中间会把后面每一段的号都挪一位，而所有读者都是按号取的。
    body="$(printf '%s\n' "$RESULT" | awk 'BEGIN{n=0} /^---$/{n++; next} n==1{print}')"
    up="$(printf '%s\n' "$RESULT" | awk 'BEGIN{n=0} /^---$/{n++; next} n==2{print}')"
    unread="$(printf '%s\n' "$RESULT" | awk 'BEGIN{n=0} /^---$/{n++; next} n==3{print}')"
    ledger="$(printf '%s\n' "$RESULT" | awk 'BEGIN{n=0} /^---$/{n++; next} n==4{print}')"
    missing="$(printf '%s\n' "$RESULT" | awk 'BEGIN{n=0} /^---$/{n++; next} n==5{print}')"
    stuck="$(printf '%s\n' "$RESULT" | awk 'BEGIN{n=0} /^---$/{n++; next} n==6{print}')"
    stuck_cmd="$(printf '%s\n' "$RESULT" | awk 'BEGIN{n=0} /^---$/{n++; next} n==7{print}')"
    durations="$(printf '%s\n' "$RESULT" | awk 'BEGIN{n=0} /^---$/{n++; next} n==8{print}')"

    # 这一拍的名册是从图上读的还是退回文件读的。回退本身不红（通道还在跑），但它是
    # 「正本读不到」的唯一读数：不回退通道就整条死，回退而没人看见就等于永远在读手抄表。
    local src
    src="$(printf '%s\n' "$RESULT" | sed -n 's/^roster_source=\([a-z]*\).*/\1/p' | head -n 1)"  # keep: RESULT 全量仍在，这里取第一条字段；答案取第一处，由 RESULT 全量兜住
    case "$src" in tree|graph|file) ;; *) src=unknown ;; esac
    printf '# HELP host_reading_roster_source Where this beat took the producer roster from: `tree` = the declarations the producer scripts carry themselves, `graph` = the task graph (the account every other reader sees, kept in step by importing the tree), `file` = the old hand-written table, only for a tree that declares nothing yet.\n'
    printf '# TYPE host_reading_roster_source gauge\n'
    printf 'host_reading_roster_source{source="%s"} 1\n' "$src"
    # 图上的名册与仓里那份声明（播种输入）差几行。文件留着当声明就得有人证明它没漂：
    # 两者都被人手改过的时候，读哪一份都合理，分歧只有等到某一行在图上没了、文件里还在
    # 的时候，才以「某个生产者脚本不见了」的形式露面——那时要问的问题已经问错了。
    # 只在真读了图的那一拍印：回退到文件时两者按构造相同，印个 0 会假装对过账。
    case "$src" in
        tree|graph)
            local drift
            drift="$(printf '%s\n' "$RESULT" | sed -n 's/.*roster_drift=\([0-9][0-9]*\).*/\1/p' | head -n 1)"  # keep: 同上：RESULT 全量保留，只取第一处 drift 字段
            # 读不到图的那一拍没有比较，就不印这一格——0 在这里是「比过、一样」，
            # 拿它代表「没比成」会让漂移永远看不见。
            if [ -n "$drift" ]; then
                printf '# HELP host_reading_roster_drift Roster rows the tree declaration and the graph account disagree on (0 = same set). Printed only on beats that could compare the two.\n'
                printf '# TYPE host_reading_roster_drift gauge\n'
                printf 'host_reading_roster_drift %s\n' "$drift"
            fi
            ;;
    esac
    # 「树说的」与「账上写的」此刻一不一致：same 是一致，imported 是这一拍刚灌平，
    # import_failed 是图读不到或写不进去。它不是判词（通道照跑），但它是「图还跟不跟得上」
    # 唯一的一格读数。
    local sync
    sync="$(printf '%s\n' "$RESULT" | sed -n 's/.*roster_sync=\([a-z_]*\).*/\1/p' | head -n 1)"  # keep: RESULT 全量保留，这里只取第一处字段
    if [ -n "$sync" ]; then
        printf '# HELP host_reading_roster_sync Whether the graph account matches the tree this beat: same / imported (this beat wrote it) / import_failed. Empty label = the beat had no declarations to compare.\n'
        printf '# TYPE host_reading_roster_sync gauge\n'
        printf 'host_reading_roster_sync{state="%s"} 1\n' "$sync"
    fi
    printf '# HELP host_reading_producer_up Whether each host-side reading produced a verdict this beat (0 = timed out, crashed, or its script is gone).\n'
    printf '# TYPE host_reading_producer_up gauge\n'
    printf '%s\n' "$up" | sed '/^$/d' | awk '{printf "host_reading_producer_up{producer=\"%s\"} %s\n", $1, $2}'
    # 「这一行点名的脚本不在树上」与「生产者跑挂了」在 `producer_up 0` 那一格里逐字同形，
    # 而它们修法相反（那一笔还没落 vs 它坏了）。单成一格，不替 up 换值：两条都要有人能读到。
    printf '# HELP host_reading_producer_missing Whether the script a roster row names is absent from the tree the aggregator runs out of (0 = present). A script that was never landed and a producer that crashed both read as producer_up 0, and they are fixed in opposite directions, so they are counted apart.\n'
    printf '# TYPE host_reading_producer_missing gauge\n'
    printf '%s\n' "$missing" | sed '/^$/d' | awk '{printf "host_reading_producer_missing{producer=\"%s\"} %s\n", $1, $2}'
    # 这一拍的长度与它自报的周期。规则要判的是「比它自己声明的慢」而不是「比 60 秒慢」：
    # 周期是这条通道的配置，写死在规则里的那一份改配置时不会跟着改，然后静默变成错的。
    local bs bp
    bs="$(printf '%s\n' "$RESULT" | sed -n 's/^beat_seconds=\([-0-9.]*\).*/\1/p' | head -n 1)"  # keep: RESULT 全量保留，字段取第一处；非数值由下一行折成 -1
    bp="$(printf '%s\n' "$RESULT" | sed -n 's/.*beat_period_seconds=\([0-9][0-9]*\).*/\1/p' | head -n 1)"  # keep: 同上：取第一处周期字段，全量在 RESULT
    case "$bs" in ''|*[!0-9.-]*) bs=-1 ;; esac
    if [ "$bs" != "-1" ]; then
        printf '# HELP host_reading_beat_seconds How long this beat took end to end (all producers, run concurrently). Compare against host_reading_beat_period_seconds: a beat longer than its own period means the channel publishes on a slower cadence than it declares.\n'
        printf '# TYPE host_reading_beat_seconds gauge\n'
        printf 'host_reading_beat_seconds %s\n' "$bs"
    fi
    if [ -n "$bp" ]; then
        printf '# HELP host_reading_beat_period_seconds The period this channel is configured to beat at. It is printed rather than assumed so the rule that compares the two cannot go stale when the period changes.\n'
        printf '# TYPE host_reading_beat_period_seconds gauge\n'
        printf 'host_reading_beat_period_seconds %s\n' "$bp"
    fi
    # 这一拍每格的上限，以及这个上限背后有没有实测样本。分两条印，是因为它们回答两个
    # 问题：上限是多少（值），和「这是量出来的还是退回默认的」（来源）。没有样本时仍印
    # 一个上限（否则这一格无从读起），但 `measured 0` 让「量不到」与「量到就是这个数」
    # 在读数面上分得开。
    printf '# HELP host_reading_producer_stuck_seconds How long a producer that has not finished its current run has been running. A stuck producer is not killed: its last completed output is served, this number grows, and the comment beside it names the command it is stuck in so the cause can be fixed.\n'
    printf '# TYPE host_reading_producer_stuck_seconds gauge\n'
    printf '%s\n' "$stuck" | sed '/^$/d' | awk '{printf "host_reading_producer_stuck_seconds{producer=\"%s\"} %s\n", $1, $2}'
    printf '%s\n' "$stuck_cmd" | sed '/^$/d' | awk '{printf "# stuck producer=%s cmd=%s\n", $1, $2}'
    printf '# HELP host_reading_producer_duration_seconds How long each producer'"'"'s most recent completed run took. A rising value with a growing stuck_seconds beside it is how a producer that is slowing down is seen before anyone decides it is hung.\n'
    printf '# TYPE host_reading_producer_duration_seconds gauge\n'
    printf '%s\n' "$durations" | sed '/^$/d' | awk '{printf "host_reading_producer_duration_seconds{producer=\"%s\"} %s\n", $1, $2}'
    printf '# HELP host_reading_producer_unreadable Whether the reading ran but could not read its input (it then emits no series at all).\n'
    printf '# TYPE host_reading_producer_unreadable gauge\n'
    printf '%s\n' "$unread" | sed '/^$/d' | awk '{printf "host_reading_producer_unreadable{producer=\"%s\"} %s\n", $1, $2}'
    # 账本对账三个数。名册走注释：它是给查的人的定位线索，不是序列——把它做成带标签的
    # 序列，端点就会为「哪几条没登记」再长出 N 条序列，而那正好是这本账要挡的事。
    local tot und notem van
    tot="$(printf '%s\n' "$ledger" | sed -n 's/^series_total=\([0-9]*\).*/\1/p' | head -n 1)"  # keep: ledger 全量保留，字段取第一处；空值按 0（没登记）处理，由 ledger 全量兜住
    und="$(printf '%s\n' "$ledger" | sed -n 's/.*undeclared=\([0-9]*\).*/\1/p' | head -n 1)"  # keep: 取第一处 undeclared 字段，由 ledger 全量兜住
    notem="$(printf '%s\n' "$ledger" | sed -n 's/.*not_emitted=\([0-9]*\).*/\1/p' | head -n 1)"  # keep: 取第一处 not_emitted 字段，由 ledger 全量兜住
    van="$(printf '%s\n' "$ledger" | sed -n 's/.*vanished=\([0-9]*\).*/\1/p' | head -n 1)"  # keep: 取第一处 vanished 字段，由 ledger 全量兜住
    case "$tot" in ''|*[!0-9]*) tot=0 ;; esac
    case "$und" in ''|*[!0-9]*) und=0 ;; esac
    case "$notem" in ''|*[!0-9]*) notem=0 ;; esac
    case "$van" in ''|*[!0-9]*) van=0 ;; esac
    printf '# HELP host_reading_series_total Series families the host endpoint carried this beat (the denominator of the ledger check).\n'
    printf '# TYPE host_reading_series_total gauge\n'
    printf 'host_reading_series_total %s\n' "$tot"
    printf '# HELP host_reading_series_undeclared Series the ledger does not account for: printed by a producer whose row does not declare it, or a producer named twice (which would make the whole scrape duplicate).\n'
    printf '# TYPE host_reading_series_undeclared gauge\n'
    printf 'host_reading_series_undeclared %s\n' "$und"
    printf '# HELP host_reading_series_declared_not_emitted Series a ledger row declares that this beat did not print (a value, not a verdict: an error-only series is absent by design).\n'
    printf '# TYPE host_reading_series_declared_not_emitted gauge\n'
    printf 'host_reading_series_declared_not_emitted %s\n' "$notem"
    printf '# HELP host_reading_series_vanished A series the ledger promises on every successful beat that the producer did not print, although it ran (exit 0 or 1). Rows mark their error-only series `=error`; those are absent by design and are not counted here.\n'
    printf '# TYPE host_reading_series_vanished gauge\n'
    printf 'host_reading_series_vanished %s\n' "$van"
    printf '%s\n' "$ledger" | grep -E '^(undeclared|not_emitted|vanished|duplicate)'$'\t' \
        | awk -F'\t' '$1 == "duplicate" { printf "# duplicate producer=%s path=%s\n", $2, $3; next }
                       { printf "# %s producer=%s series=%s\n", $1, $2, $3 }'
    printf '%s\n' "$body"
}

serve() {
    python3 - "$ADDR" "$INTERVAL" "$0" <<'PY'
import http.server, socketserver, subprocess, sys, threading, time

addr, interval, script = sys.argv[1], float(sys.argv[2]), sys.argv[3]
host, _, port = addr.rpartition(":")
cache = {"body": b"", "code": 503, "done_at": None}
lock = threading.Lock()

def refresh():
    while True:
        started = time.monotonic()
        # 一拍里的异常不许把刷新线程带走：线程一死，服务还在——它会把最后那份表
        # 一直发下去，只有 `host_reading_served_age_seconds` 在涨（2026-11-27 现场：
        # 表龄 2.9 小时、抓取按一行坏样本判死，而进程看起来「在跑」）。所以这里
        # 接住异常、印到 journal、保住上一份表，然后照常睡到下一拍再试。
        try:
            out = subprocess.run(["bash", script, "--prometheus"], capture_output=True)
        except Exception as error:  # noqa: BLE001 - 线程不能死，原因要留痕
            print(f"host readings: beat failed: {error}", file=sys.stderr, flush=True)
            # keep: 删掉这个下界，一拍跑超周期后 sleep 会变成负数（忙等）
            time.sleep(max(1.0, interval - (time.monotonic() - started)))
            continue
        with lock:
            cache["body"] = out.stdout
            cache["code"] = 200 if out.returncode != 3 else 503
            cache["done_at"] = time.monotonic()
        # 睡到**下一个整拍**，不是跑完再睡一个周期。后者的实际周期是「周期＋一拍耗时」，
        # 而抓取侧看不出这个差：它每一拍都拿到一份完整、合法、只是更旧的表——读数变慢
        # 与读数准时在面上逐字同形。2026-10-30 实测一拍 2 分 14 秒、周期 60 秒，于是这条
        # 通道按三分半的节奏发数。一拍自己就超了周期时不补睡（会变成积压），但留一秒
        # 让出去：那正是机器最忙的时刻，不该再多一个空转的循环。
        # keep: 删掉这个下界，一拍跑超周期后 sleep 会变成负数（忙等）
        time.sleep(max(1.0, interval - (time.monotonic() - started)))

threading.Thread(target=refresh, daemon=True).start()

class Handler(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path.rstrip("/") not in ("/metrics", ""):
            self.send_response(404)
            self.end_headers()
            return
        with lock:
            body, code = cache["body"], cache["code"]
            done_at = cache["done_at"]
            age = None if done_at is None else time.monotonic() - done_at
        # 表龄在**抓取时刻**算，不在刷新时刻算。刷新线程卡住时表不会再变，它自己记的
        # 「这一拍多慢」也停在最后一次好读数上——那时唯一还在往前走的就是这个差。
        if code == 200 and age is not None:
            if body and not body.endswith(b"\n"):
                body += b"\n"
            body += (b"# HELP host_reading_served_age_seconds Seconds since the served table finished its beat, measured at scrape time. It keeps growing when the refresh thread hangs, which host_reading_beat_seconds cannot show: that one freezes at its last healthy value.\n"
                     b"# TYPE host_reading_served_age_seconds gauge\n")
            body += ("host_reading_served_age_seconds %.3f\n" % age).encode()
        self.send_response(code)
        self.send_header("Content-Type", "text/plain; version=0.0.4")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)
    def log_message(self, *args):
        pass

socketserver.TCPServer.allow_reuse_address = True
with socketserver.TCPServer((host, int(port)), Handler) as httpd:
    httpd.serve_forever()
PY
}

# 被 source 时只定义函数：测试要单独问「这个生产者的上限是多少」而不跑一整拍。
if [ "${BASH_SOURCE[0]}" != "$0" ]; then
    return 0 2>/dev/null || true
fi

case "${1:-}" in
    --serve) serve; exit 0 ;;
    # 只报名册，不跑生产者：给对账与迁移用（「树说该有哪几条」要能单独问出来，否则它只在
    # 拍子里以差几行的形式露面，而那时已经在灌了）。
    # 单飞扫描用的自调用：只印名册，供后台那一次写进状态目录。
    --scan-roster) discover_roster; exit 0 ;;
    --roster)
        roster="$(discover_roster)"
        if [ -z "$roster" ]; then
            echo "readings: 这棵树上一条自声明都没有（没有任何脚本的头 40 行里写着 \`# reading: producer=\`）" >&2
            exit 3
        fi
        printf '%s' "$roster"
        exit 0
        ;;
    ""|--key-value|--prometheus) ;;
    *) echo "usage: $0 [--key-value|--prometheus|--serve|--roster]" >&2; exit 2 ;;
esac

RESULT="$(collect)"; collect_rc=$?

if [ "$collect_rc" -ne 0 ]; then
    if [ "${1:-}" = "--prometheus" ]; then exit 3; fi
    printf '%s\n' "$RESULT"
    exit 3
fi

if [ "${1:-}" = "--prometheus" ]; then
    print_prom
else
    print_kv
fi

# 退出码只答通道本身：所有生产者都跑成了就 0，有没跑成的就 1。各面自己的红绿在各自的
# 序列里，聚合器不替它们下判词——替它们下就会把「某一面的判据成立」与「聚合器正常」
# 混成同一个绿。
tail1="$(printf '%s\n' "$RESULT" | sed -n '/^producers=/p' | tail -1)"
case "$tail1" in
    *"failed=0"*) exit 0 ;;
    *) exit 1 ;;
esac
