#!/usr/bin/env bash
# reading: producer=nvme_wear
# reading: series=cogneva_host_nvme_critical_warning=verdict,cogneva_host_nvme_devices,cogneva_host_nvme_lead_days,cogneva_host_nvme_media_errors_total=verdict,cogneva_host_nvme_percentage_used,cogneva_host_nvme_readable,cogneva_host_nvme_replacements_total,cogneva_host_nvme_wear_headroom_pct=verdict,cogneva_host_nvme_wear_rate_pct_per_day,cogneva_host_nvme_written_bytes_total,cogneva_host_nvme_written_bytes_per_day
# reading: note=资源管理面：宿主 NVMe 还能用多久、有没有已经在掉块。资源账其余每一格问「用掉多少」，只有这一格问「还剩多少寿命」——盘磨到 100% 之前会先变只读、再 I/O 错误、然后所有卷一起坏，而磨损没有任何补救动作，只能提前换。2026-10-22 实读 `percentage_used=8%`、`Data Units Written=40.58 TB`、`power_on_hours=779`，按平均 1.25 TB/天约 370 天到额定。node-exporter 的 nvme collector 只发容量与设备状态、不导出磨损（SMART log 要 ioctl 到控制器），所以这一格只能由宿主侧读。判词：cogneva_host_nvme_wear_headroom_pct（磨到自己导出的界就该排期换盘；界 = 100 − 提前期天数 × 日磨损速率，随这块盘与 `COGNEVA_HOST_NVME_LEAD_DAYS` 动，不是写死的 80；规则一个比较就能判，不发界本身是为了不在清单里做跨序列 on(device) 连接——2026-10-23 把判词从 `percentage_used` 挪到这里：那条只有 1% 颗粒度，没有任何规则该按裸百分比判，它降级为喂这个余量的值）；cogneva_host_nvme_media_errors_total 与 cogneva_host_nvme_critical_warning（SMART 自己举手，与磨到多少无关——这一格的处置是立刻换，不是排期）；cogneva_host_nvme_readable（一块盘读不到时它在别的序列上与「盘健康」同形）；cogneva_host_nvme_percentage_used（SMART 的原始磨损百分比，是上面那个余量的被减数；没有规则直接读它——换盘记录与「换之前磨到多少」的对照要人去看，属于值）、cogneva_host_nvme_wear_rate_pct_per_day（这块盘自己的日磨损速率：是「还剩多少天」的分母）、cogneva_host_nvme_written_bytes_total 与 cogneva_host_nvme_written_bytes_per_day（控制器自己的写入字节累计与终生平均：加速判据读这两个，不读磨损百分比——后者只有 1% 的颗粒度，6 小时窗口里进一格就等于 4 %/天，一次进位就能把「变快」点着）、cogneva_host_nvme_lead_days（政策输入本身，钉太短时它自己有守卫）、cogneva_host_nvme_replacements_total（同一位次上换过几块盘，按序列号数，基线在宿主侧状态文件；读不到基线时这一格缺席而不印 0）。
# NVMe 磨损：这块盘还剩多少寿命、有没有已经在报的硬件坏块、以及它是在什么时候被换过的。
#
# 为什么需要这一面：资源账的其余每一格都在问「用掉多少」，只有这一格问「还能用多久」。
# 2026-10-22 宿主实读 `percentage_used=8%`、`Data Units Written=40.58 TB`、
# `power_on_hours=779` —— 按平均速率约 0.25 %/天，剩 92% 约 370 天。也就是说这个数是
# **会自己走到 100% 的**，而在此之前盘会先变成只读、然后是 i/o 错误、然后所有卷一起坏。
# 盘满、卷满、配额满都有读数与规则，反复删文件也能救；磨损没有任何补救动作，只能提前换。
#
# 为什么不是 node-exporter：它的 nvme collector 只发容量与设备状态
# （`node_nvme_info`、`node_nvme_namespace_{used,capacity}_bytes`），**不导出磨损百分比**——
# SMART/health log 要 ioctl 到控制器字符设备（`/dev/nvme0`），node-exporter 不做这件事。
#
# 为什么走 sudo 而不是放进集群里的 DaemonSet：读它要块设备节点与 root。`claim-store` 虽然
# 已经是每节点 root 的 DaemonSet，但它只读挂存储根、不挂 `/dev`；为一个只读的 SMART log
# 把字符设备挂进容器，是把「能读目录」扩成「能对盘下命令」，代价大于收益。这条读数因此
# 待在宿主侧、与其它宿主读数同一个聚合器，代价是一次 `sudo -n`。
#
# **界是导出的，不是拍的**：告警要回答的不是「磨到 80% 了」，而是「按这块盘自己的磨损
# 速率，剩下的寿命已经不够一个换盘提前期了」。所以界由盘自己的两个数算出来——
# `percentage_used ÷ (power_on_hours / 24)` 是这块盘的日磨损速率，留出
# `COGNEVA_HOST_NVME_LEAD_DAYS`（默认 90 天，采购与上门要的时间）之后的位置就是界：
#
#     界 = 100 − 提前期天数 × 日磨损速率（夹在 [1, 99] 之间）
#
# 一块 0.25 %/天的盘因此界在 77.5%，一块 0.05 %/天的盘界在 95.5%——同一句「还剩 90 天」
# 在两块盘上是两个不同的百分比，而这正是它该有的样子。刚上机的盘（通电不足 24 小时）
# 没有可用速率，退回 80% 那条固定线并**在 `source` 标签上说明这是退路**，不装作导出的。
# `COGNEVA_HOST_NVME_WEAR_LIMIT` 仍是覆盖位：钉了它就 `source="override"`，导出的界不出现。
#
# **两张面孔要两把尺子**：「还剩多少」用磨损百分比，**「最近写得快了没有」不能用它**。
# `percentage_used` 是 1% 的整数颗粒度：6 小时窗口里进一格，`deriv` 读出来就是约 4 %/天，
# 比这块盘一生的平均速率高一个数量级——于是「是不是变快了」被一次进位点着，而进位既不是
# 事件也不是载荷变化（2026-10-23 现网就这么响了一次：窗口读数 4.40 %/天，同一时刻按字节
# 计数器算只有它一生平均的 1.45 倍）。所以加速这一格改读控制器的写入字节计数器
# （Data Units Written，颗粒度 512 KB），窗口速率与终生平均在**同一条尺子**上比倍数；
# 磨损百分比只留给「还剩多少」那两格。
#
# **换盘是事件，不是值**：序列号变了就是换过一块盘。这件事在磨损百分比上看不出来（新旧盘
# 都是「一个数」），所以带一个状态文件数着：同一位次上的序列号变了就 +1，第一次见不算。
# 计数掉了一整块（状态文件丢了）时这一格**不出现**而不是印 0——「没读到基线」与「没换过」
# 是两件事。
#
# 序列与它的读者：
#   cogneva_host_nvme_percentage_used{device}         磨损百分比（0–100）→ CognevaHostNvmeWearHigh
#   cogneva_host_nvme_wear_rate_pct_per_day{device}   这块盘自己的日磨损速率（也是「还剩多少天」的分母）
#   cogneva_host_nvme_written_bytes_total{device}     控制器记的累计写入字节（精确到 512 KB）
#   cogneva_host_nvme_written_bytes_per_day{device}   这块盘一生的平均写入速率 → CognevaHostNvmeWearAccelerating
#   cogneva_host_nvme_wear_headroom_pct{device,source} 还剩多少余量（界 − 已用，负数即越界），source 说界从哪来 → CognevaHostNvmeWearHigh
#   cogneva_host_nvme_media_errors_total{device}      SMART 记到的介质错误 → CognevaHostNvmeHealthWarning
#   cogneva_host_nvme_critical_warning{device}        SMART 的 critical warning 位图 → 同上
#   cogneva_host_nvme_replacements_total{device}      这块位次上换过几次盘 → CognevaHostNvmeReplacementDetected
#   cogneva_host_nvme_lead_days                       提前期这个政策输入本身 → CognevaHostNvmeLeadTimeTooShort
#   cogneva_host_nvme_devices                         这一拍发现的盘数
#   cogneva_host_nvme_readable                        其中读成功的盘数 → CognevaHostNvmeUnreadable
#
# 最后两条是覆盖格：「零块盘读不到」与「一块盘都没有」在别的序列上都同形（都是没有序列），
# 而前者是这条读数坏了、后者是这台机真没有 NVMe。
#
# 只读。每行一个 `名字[{标签}] 值`（或 `--prometheus` 的暴露格式）。退出码：
#   0 读到了，没有盘越过界
#   1 读到了，有盘越过界（磨损 ≥ 它自己的界 / 介质错误 > 0 / critical warning ≠ 0）
#   3 读不到（nvme 工具不在、设备清单解析不了、一块盘都没读到）——一条序列都不印
#
# 用法：
#   cogneva-nvme-wear-reading.sh                 # key=value
#   cogneva-nvme-wear-reading.sh --prometheus    # 暴露格式（诊断走 stderr）
#   COGNEVA_HOST_NVME_LEAD_DAYS=60 cogneva-nvme-wear-reading.sh
#   COGNEVA_HOST_NVME_WEAR_LIMIT=90 cogneva-nvme-wear-reading.sh   # 覆盖位
#   COGNEVA_HOST_NVME_STATE=/path/state.json cogneva-nvme-wear-reading.sh   # 换盘计数的基线
#   COGNEVA_HOST_NVME_HELPER=/path/to/fake-nvme cogneva-nvme-wear-reading.sh   # 夹具
set -uo pipefail

mode=keyvalue
case "${1:-}" in
    '' | --key-value) ;;
    --prometheus) mode=prometheus ;;
    -h | --help) awk 'NR > 1 && /^set -uo pipefail/{exit} NR > 1' "${BASH_SOURCE[0]}"; exit 0 ;;
    *) printf 'cogneva-nvme-wear-reading: 不认识的参数 %s\n' "$1" >&2; exit 2 ;;
esac
# 两条通道一套判据：正文写 fd 3，诊断写 stderr。裸跑时 fd 3 就是 stdout，所以两种模式
# 正文逐字相同；暴露模式下任何一行诊断混进正文都会让整条抓取判 down。
exec 3>&1
if [ "$mode" = prometheus ]; then exec 1>&2; fi

helper="${COGNEVA_HOST_NVME_HELPER:-nvme}"
# smart-log 要控制器设备，普通用户读不到；`sudo -n` 装不出来就显式读不到（退 3），
# 不静默回落成「没有盘」。测试把它置空，helper 自己扮演 root。
as_root="${COGNEVA_HOST_NVME_SUDO-sudo -n}"
override="${COGNEVA_HOST_NVME_WEAR_LIMIT:-}"
# 空 = 不钉界、按盘导出；钉了就必须是个正整数，写错是用法错（退 2），不是红。
if [ -n "$override" ]; then
    case "$override" in *[!0-9]*|0) printf 'cogneva-nvme-wear-reading: 磨损界不是正整数：%s\n' "$override" >&2; exit 2 ;; esac
fi
lead_days="${COGNEVA_HOST_NVME_LEAD_DAYS:-90}"
case "$lead_days" in ''|*[!0-9]*|0) printf 'cogneva-nvme-wear-reading: 提前期不是正整数：%s\n' "$lead_days" >&2; exit 2 ;; esac
state="${COGNEVA_HOST_NVME_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/cogneva/nvme-wear.json}"

unreadable() { printf 'cogneva-nvme-wear-reading: %s\n' "$1" >&2; exit 3; }

command -v "$helper" >/dev/null 2>&1 || unreadable "找不到 nvme 工具：$helper"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

"$helper" list -o json >"$work/list.json" 2>"$work/list.err" ||
    unreadable "设备清单读不出来：$(head -1 "$work/list.err" 2>/dev/null)"

# 设备清单 → 每行 `<设备路径>\t<序列号>`。序列号决定「这块位次上是不是换过盘」，
# 没有它的清单条目照样读磨损，只是不参与换盘计数。解析不了与「没有盘」是两件事，前者退 3。
python3 -I - "$work/list.json" >"$work/devs.tsv" <<'PY' || unreadable "设备清单解析不了"
import json, sys
try:
    data = json.load(open(sys.argv[1]))
except Exception:
    sys.exit(1)
devices = data.get("Devices")
if not isinstance(devices, list):
    sys.exit(1)
for d in devices:
    if not isinstance(d, dict):
        continue
    path = d.get("DevicePath")
    if not (isinstance(path, str) and path.startswith("/dev/")):
        continue
    serial = d.get("SerialNumber")
    if not isinstance(serial, str):
        serial = ""
    print("%s\t%s" % (path, serial.strip()))
PY

mapfile -t devs <"$work/devs.tsv"
[ "${#devs[@]}" -gt 0 ] || unreadable "设备清单里一块 NVMe 都没有（清单读到了，但它是空的）"

# 每块盘的 SMART 各读一次；读不到的那块不计入 readable，也不发它的序列——缺席要长得像缺席，
# 不许拿上一拍的值或 0 顶上。
readable=0
rows=""      # <控制器> <序列号> <磨损> <介质错误> <critical warning> <通电小时|->
serials=""   # <控制器>\t<序列号>，交给换盘计数
for entry in "${devs[@]}"; do
    dev="${entry%%$'\t'*}"
    serial="${entry#*$'\t'}"
    if [ -n "$as_root" ]; then
        # shellcheck disable=SC2086
        $as_root "$helper" smart-log "$dev" -o json >"$work/smart.json" 2>"$work/smart.err"
    else
        "$helper" smart-log "$dev" -o json >"$work/smart.json" 2>"$work/smart.err"
    fi
    if [ $? -ne 0 ]; then
        printf 'cogneva-nvme-wear-reading: %s 的 SMART 读不出来：%s\n' \
            "$dev" "$(head -1 "$work/smart.err" 2>/dev/null)" >&2
        continue
    fi
    line="$(python3 -I - "$dev" "$work/smart.json" <<'PY' 2>/dev/null
import json, re, sys
dev, path = sys.argv[1], sys.argv[2]
try:
    d = json.load(open(path))
except Exception:
    sys.exit(1)
# nvme-cli 的字段名在两个大版本之间改过（percent_used / percentage_used），两个都认。
used = d.get("percent_used", d.get("percentage_used"))
media = d.get("media_errors", 0)
crit = d.get("critical_warning", 0)
if not isinstance(used, int) or not isinstance(media, int) or not isinstance(crit, int):
    sys.exit(1)
# 通电小时数决定速率能不能算（不足一天的盘算出来是个噪声）。缺席就是一格 `-`，
# 不拿 0 顶上——0 小时会算出「无穷大的速率」，那会把界压到 1%，天天告警。
poh = d.get("power_on_hours", d.get("Power On Hours"))
poh = poh if isinstance(poh, int) and poh >= 0 else None
# Data Units Written 是控制器自己的写入计数器，一格 1000 × 512 字节。它比 percentage_used
# 精确得多（后者只有 1% 的颗粒度），所以「最近写得快了没有」由它来答：按百分比算，6 小时
# 窗口里进位一格就等于 4 %/天，任何阈值都压在颗粒度之下，一次进位就够点着。
units = d.get("data_units_written")
units = units if isinstance(units, int) and units >= 0 else None
base = dev.rsplit("/", 1)[-1]
m = re.match(r"(nvme\d+)", base)
ctrl = m.group(1) if m else base
print(ctrl, used, media, crit, "-" if poh is None else poh,
      "-" if units is None else units * 512000)
PY
)"
    if [ -z "$line" ]; then
        printf 'cogneva-nvme-wear-reading: %s 的 SMART 响应里没有磨损字段\n' "$dev" >&2
        continue
    fi
    ctrl="${line%% *}"
    rows+="$line"$'\n'
    serials+="$ctrl"$'\t'"$serial"$'\n'
    readable=$((readable + 1))
done

[ "$readable" -gt 0 ] || unreadable "一块盘的 SMART 都读不到（${#devs[@]} 块）"

printf 'cogneva_host_nvme_devices %s\n' "${#devs[@]}" >&3
printf 'cogneva_host_nvme_readable %s\n' "$readable" >&3
# 提前期这个政策输入本身也发：界是多少人可以由 `wear_headroom_pct` 加上已用算出来，但「凭什么这么早」
# 只有它说得清。没有标签——它是一台机上一个数，不是每块盘各一个。
printf 'cogneva_host_nvme_lead_days %s\n' "$lead_days" >&3

# 换盘计数。状态文件读不回来时**不发**这一格（不拿 0 顶上），但读数本身照常。
# 计数只增不减：同一位次上序列号变了 +1，第一次见记 0，盘从此消失时保留旧的计数
# （拔掉再插回来还是同一块盘，不该被算成换过）。
printf '%s' "$serials" >"$work/serials.tsv"
replacements="$(python3 -I - "$state" "$work/serials.tsv" <<'PY' 2>"$work/state.err"
import json, os, sys, tempfile
path = sys.argv[1]
try:
    st = json.load(open(path))
    if not isinstance(st, dict):
        st = {}
except FileNotFoundError:
    st = {}
except Exception:
    # 读不懂的状态文件不能当成「没有基线」——那会把下一次换盘静默吞掉。
    sys.exit(1)
out, seen = [], set()
for line in open(sys.argv[2]).read().splitlines():
    if not line.strip():
        continue
    dev, _, serial = line.partition("\t")
    prev = st.get(dev) if isinstance(st.get(dev), dict) else {}
    count = prev.get("replacements", 0)
    count = count if isinstance(count, int) and count >= 0 else 0
    old = prev.get("serial", "")
    old = old if isinstance(old, str) else ""
    if old and serial and old != serial:
        count += 1
    st[dev] = {"serial": serial or old, "replacements": count}
    seen.add(dev)
    out.append("%s %d" % (dev, count))
try:
    d = os.path.dirname(path) or "."
    os.makedirs(d, exist_ok=True)
    fd, tmp = tempfile.mkstemp(dir=d)
    with os.fdopen(fd, "w") as f:
        json.dump(st, f, sort_keys=True)
    os.replace(tmp, path)
except Exception as e:
    sys.stderr.write("state write failed: %s\n" % e)
    sys.exit(1)
print("\n".join(out))
PY
)" || { printf 'cogneva-nvme-wear-reading: 换盘计数读不了/写不了（%s）：%s\n' \
        "$state" "$(head -1 "$work/state.err" 2>/dev/null)" >&2; replacements=""; }

red=0
red_detail=""
while read -r ctrl used media crit poh written; do
    [ -n "${ctrl:-}" ] || continue
    printf 'cogneva_host_nvme_percentage_used{device="%s"} %s\n' "$ctrl" "$used" >&3
    printf 'cogneva_host_nvme_media_errors_total{device="%s"} %s\n' "$ctrl" "$media" >&3
    printf 'cogneva_host_nvme_critical_warning{device="%s"} %s\n' "$ctrl" "$crit" >&3
    # 界与速率：三态来源各印各的，`source` 就是「这个界从哪来」。速率与界是两件事——
    # 钉了覆盖位之后速率照样要发，否则「磨得突然变快」在钉了界的机器上就看不见了。
    limit="$(python3 -I - "$used" "$poh" "$lead_days" "$override" <<'PY'
import sys
used, poh, lead, override = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4]
hours = None if poh == "-" else int(poh)
# 钉了界就照钉的判——覆盖位压过导出，也压过退路：人是明确要这么判的。
if override:
    rate = "-" if hours is None or hours < 24 else "%.3f" % (float(used) * 24.0 / hours)
    limit, src = override, "override"
# 不足 24 小时的盘没有可用速率：退回 80% 那条固定线，并在 source 上说明这是退路。
elif hours is None or hours < 24:
    rate = "-"
    limit, src = "80", "default"
else:
    per_day = float(used) * 24.0 / hours
    rate = "%.3f" % per_day
    limit = "%.2f" % min(99.0, max(1.0, 100.0 - lead * per_day))
    src = "derived"
print(limit, src, rate)
PY
)"
    set -- $limit
    limit_pct="$1"
    limit_src="$2"
    rate="$3"
    # 发余量而不是界本身：告警要问的是「还够不够一个提前期」，而余量这个数一个比较就能判，
    # 不必在规则里做两个序列的 on(device) 连接——连接一旦标签集对不上就是静默空结果，
    # 而清单里的连接形状没有门在读（本仓的结构门只读进程内规则库）。
    headroom="$(python3 -I -c 'import sys; print("%.2f" % (float(sys.argv[1]) - float(sys.argv[2])))' "$limit_pct" "$used")"
    printf 'cogneva_host_nvme_wear_headroom_pct{device="%s",source="%s"} %s\n' "$ctrl" "$limit_src" "$headroom" >&3
    if [ "$rate" != "-" ]; then
        printf 'cogneva_host_nvme_wear_rate_pct_per_day{device="%s"} %s\n' "$ctrl" "$rate" >&3
    fi
    # 写入量两个数：累计值给「最近写得快了没有」（窗口速率），它自己一生的平均值给基线。
    # 两个都是字节，同一条尺子上比倍数，不经过 1% 的磨损颗粒度——那正是「加速」判据卡住
    # 的地方。累计值照发，哪怕通电小时数不足（新盘也一样有写入量，只是还没有基线）。
    if [ "$written" != "-" ]; then
        printf 'cogneva_host_nvme_written_bytes_total{device="%s"} %s\n' "$ctrl" "$written" >&3
        if [ "$poh" != "-" ] && [ "$poh" -ge 24 ]; then
            per_day="$(python3 -I -c 'import sys; print("%.0f" % (float(sys.argv[1]) * 24.0 / float(sys.argv[2])))' "$written" "$poh")"
            printf 'cogneva_host_nvme_written_bytes_per_day{device="%s"} %s\n' "$ctrl" "$per_day" >&3
        fi
    fi
    # 这里的「红」与规则里的界是同一件事的两处写法：规则负责叫醒人，退出码负责让这一拍
    # 在聚合器的生产者判活上可读（`host_reading_producer_up` 仍是 1，红在判词自己）。
    over="$(python3 -I -c 'import sys; print(1 if float(sys.argv[1]) >= float(sys.argv[2]) else 0)' "$used" "$limit_pct")"
    if [ "$over" = 1 ] || [ "$media" -gt 0 ] || [ "$crit" -ne 0 ]; then
        red=$((red + 1))
        red_detail+="${ctrl}(used=${used}%,limit=${limit_pct}(${limit_src}),media_errors=${media},critical_warning=${crit}) "
    fi
done <<<"$rows"

if [ -n "$replacements" ]; then
    while read -r dev count; do
        [ -n "${dev:-}" ] || continue
        printf 'cogneva_host_nvme_replacements_total{device="%s"} %s\n' "$dev" "$count" >&3
    done <<<"$replacements"
fi

if [ "$red" -gt 0 ]; then
    printf 'cogneva-nvme-wear-reading: %s\n' "越过界的盘：$red_detail" >&2
    exit 1
fi
exit 0
