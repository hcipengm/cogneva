#!/usr/bin/env bash
# reading: producer=face_four_rings
# reading: series=face_four_rings,face_four_rings_faces,face_four_rings_judged,face_four_rings_complete,face_four_rings_unread_rings,face_four_rings_off_roster,face_four_rings_measured
# reading: note=面打通了没有·四环合流：每一面的**生产者 / 取值 / 判据 / 消费者**四个 0/1 印在一处（此前四环分散在四份输出里，「这一面打通了没有」没有一处答得了，得手工按面名 join，而手 join 每次都不一样、被 join 的四份每天都在动）。**它不重算任何一环**：四个比特各自从它的正主取（`reading_witness_face_resolved`／读面的 `first_reading` 与 `first_reading_fail`／`face_first_reading_consumer`），这里只做按面名的合流——在这里自己判一遍就是第二份正本，分叉的那天两面都绿两面都错。**三态**：1 在这一环、0 不在、`?` 没量到；`?` 既不算缺口也不算齐，合计行因此分三个数印（齐的 `complete`、四环全量到的 `judged`、分母 `faces`）再加 `unread_rings`——只印 complete/faces 时「12/13 缺一环」与「12/13 有一环没量到」同形。分母＝名册里第 2 列 `face` 的行（横切线是 `cross`，不进分母也不算名册外）。**`consumer` 那一环的 1 是上界**（其余三环是定论）：它的判法分不出真读者与发它的生产者自己，所以 `complete=N` 的准确读法是「没有一面是确定断的」。不判红：缺一环是欠账不是回归，写成退出码会常红，常红的结局是被跳过。
# 四环表：每一面的**生产者 / 取值 / 判据 / 消费者**四个 0/1 一起印。
#
# 为什么要有这一条：四环原先分散在四份输出里——生产者看 `reading_witness_face_resolved`、
# 取值看读面的 `first_reading`、判据看同一行的 `first_reading_fail`、消费者看
# `face_first_reading_consumer`——于是「这一面打通了没有」这个问题没有一处答得了，得把四份
# 输出按面名手工 join 一遍。手 join 的结果每次都不一样，而被 join 的四份每天都在动。这条
# 读数就是那次 join，只有这一个地方做。
#
# **它不重算任何一环**：四个比特各自从它的正主那里取（下面「四环各自的出处」），这里只做
# 按面名的合流。理由是「第二份正本」：任何一环如果在这里自己判一遍，判法就会与正主分叉，
# 而分叉的那一天，两面都绿、两面都错。正主读不到时这里印 `?`（不印 0），也不替它猜。
#
# 四环各自的出处（`**` 那一行是这一环的判据，不是它的值）：
#   producer   `cogneva-reading-witness-reading.sh --prometheus`
#              → `reading_witness_face_resolved{face}`：面表第 10 列那个名字在生产侧接上没有
#   reading    `cogneva-governance-face-reading.sh --json`
#              → `faces[].first_reading`：`<名字>=<值>` 为取到值、`absent` 为取不到
#   criterion  同一份 json 的 `faces[].first_reading_fail`：`hold`／`clear`／`unread` 都是
#              **写了判据**（`unread` 是写了但这一拍没取回来），只有 `-` 是没写
#   consumer   `cogneva-face-first-reading-consumers-reading.sh --prometheus`
#              → `face_first_reading_consumer{face}`：这条序列在公开仓与宿主侧点不点得到名
#
# 三态，不是两态：`1` 在这一环、`0` 不在、`?` 没量到。**`?` 既不算缺口也不算齐**——
# 把没量到读成 0 会让「读面今天没跑起来」长得像「十三面全都断环」；读成 1 更糟，那等于
# 替没跑的读面签发健康证明。所以合计行分三个数印：齐的（`complete`）、四环全量到的
# （`judged`）、分母（`faces`），再加一个没量到的环数（`unread_rings`）。只印 `complete/faces`
# 时，「12/13 缺一环」与「12/13 有一环没量到」同形。
#
# 分母＝面表里的面（平台投影 faces.tsv 第二列 `face` 的行；五条横切线不算面）。
# 与消费者那一环、与 `reading_witness` 同一份名册：四环共用一份分母，否则四个 0/1 相加时
# 分母不同，合计就成了把两把尺子的读数加起来。读面自己报的面**不在名册上**时单独计数
# （`off_roster`）——那是名册与正本不一致，不该被这条读数悄悄吸收掉。
#
# 缺口（`gap>`）与没量到（`?`）分开印，混在一格里会让读者以为缺口是被量出来的。
#
# 缺口（`gap`）与没量到（`?`）分开印，混在一格里会让读者以为缺口是被量出来的。
#
# **`consumer` 那一环的 `1` 是上界**（其余三环的 `1` 是定论）：消费者那一环的判法是「这个
# 名字在树里点不点得到」，它分不出「真读者」与「发它的生产者自己」。所以 `complete=N` 的
# 准确读法是「**没有一面是确定断的**」，`consumer=0` 才是可以据以说「这一面没人服务」的那
# 一半。这条不对称继承自那一环的正主，不在这里再判一次——重判就是第二份正本。
#
# 序列（宿主端点，聚合器补 `producer` 标签）：
#   face_four_rings{face,ring}     逐面逐环 0/1，`ring` ∈ producer|reading|criterion|consumer；
#                                  **没量到的环不印样点**——缺席就是它，不是 0
#   face_four_rings_faces          分母（名册里的面数）
#   face_four_rings_judged         四环全量到的面数
#   face_four_rings_complete       四环全在的面数
#   face_four_rings_unread_rings   没量到的环数（分母是 faces×4）
#   face_four_rings_off_roster     读面报了、名册里没有的面数
#   face_four_rings_measured       这一拍跑成没跑成（1＝跑成）
#
# 为什么不判红：四环缺一环是欠账，不是一次回归。写成退出码它就常红（今天第 13 面就缺
# 消费者），常红的结局是被跳过；欠账该进告警界（读 `complete` 与 `faces` 的差），不进退出码。
#
# 用法：
#   bash scripts/host/cogneva-face-four-rings-reading.sh              # key=value
#   bash scripts/host/cogneva-face-four-rings-reading.sh --prometheus
#
# 退出码：0 量到了（有没有缺口都算量到了）/ 2 用法不对 / 3 读不到（名册读不到，或四环一处都
# 取不回来——那时一条序列都不印，因为印 0 会被读成「十三面全断环」）。
#
# 注入（测试与离线复跑用它，只替掉「从哪儿读」，不替掉任何一条判据）：
#   COGNEVA_FOUR_RINGS_FACES       面表路径（默认走 `scripts/faces-table.sh` 的平台投影）
#   COGNEVA_FOUR_RINGS_GOVERNANCE  读面脚本（默认同目录的 cogneva-governance-face-reading.sh）
#   COGNEVA_FOUR_RINGS_WITNESS     生产者那一环（默认同目录的 cogneva-reading-witness-reading.sh）
#   COGNEVA_FOUR_RINGS_CONSUMER    消费者那一环（默认同目录的 cogneva-face-first-reading-consumers-reading.sh）
set -uo pipefail

case "${1:-}" in
"" | --key-value | --prometheus) ;;
*)
    echo "usage: $0 [--key-value|--prometheus]" >&2
    exit 2
    ;;
esac

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
MODE="${1:-}"
if [ -n "${COGNEVA_FOUR_RINGS_FACES:-}" ]; then
    FACES="$COGNEVA_FOUR_RINGS_FACES"
else
    # shellcheck source=../faces-table.sh
    # shellcheck source=../faces-table.sh
    source "$HERE/../faces-table.sh"
    faces_table_resolve
    FACES="$FACE_TABLE_PATH"
fi
GOVERNANCE="${COGNEVA_FOUR_RINGS_GOVERNANCE:-$HERE/cogneva-governance-face-reading.sh}"
WITNESS="${COGNEVA_FOUR_RINGS_WITNESS:-$HERE/cogneva-reading-witness-reading.sh}"
CONSUMER="${COGNEVA_FOUR_RINGS_CONSUMER:-$HERE/cogneva-face-first-reading-consumers-reading.sh}"

unreadable() {
    [ "$MODE" = "--prometheus" ] || printf 'face_four_rings_measured=0\n'
    printf 'face-four-rings reading: %s (faces=%s)\n' "$*" "$FACES" >&2
    exit 3
}

[ -r "$FACES" ] || unreadable "the roster is not readable"
command -v python3 >/dev/null 2>&1 || unreadable "python3 is not on PATH"

exec python3 -I - "$MODE" "$FACES" "$GOVERNANCE" "$WITNESS" "$CONSUMER" <<'PY'
import concurrent.futures, json, os, re, subprocess, sys, tempfile

mode, faces_path, governance, witness, consumer = sys.argv[1:6]
prom = mode == "--prometheus"
RINGS = ("producer", "reading", "criterion", "consumer")


def die(msg):
    # 一条序列都不印：印 0 会被读成「每一面每一环都断」，那是另一个结论。
    if not prom:
        print("face_four_rings_measured=0")
    print("face-four-rings reading: %s" % msg, file=sys.stderr)
    sys.exit(3)


# 名册：第 2 列是 `face` 的行才算面（五条横切线也在这张表里，第 2 列是 `cross`——它们不是
# 面，不进分母，但它们**在名册上**，所以读面报它们时不算「名册外」）。
roster = []
roster_all = set()
try:
    with open(faces_path, encoding="utf-8") as fh:
        for line in fh:
            if line.startswith("#") or not line.strip():
                continue
            cells = line.rstrip("\n").split("\t")
            if len(cells) < 2 or not cells[0].strip():
                continue
            name = cells[0].strip()
            roster_all.add(name)
            if cells[1] == "face":
                roster.append(name)
except OSError as exc:
    die("cannot read the roster: %s" % exc)
if not roster:
    die("the roster has no face rows")


def run(cmd, args, env_extra=None):
    """跑一个正主，取它的 stdout。

    **只有退 3（或空输出）算读不到**，退 1／2 不是：四个正主的退出码各有各的语义——
    读面用 1 说「这一拍有面判红」、2 说「连续红拍到线」，那两件事都发生在**读到了之后**，
    把它们当读不到，就会把「有面在红」读成「读数没跑起来」，于是四环里两环凭空变成 `?`。
    2026-10-28 第一版正是这么写的，13 面各缺两环、缺口被读成了没量到。

    **不设内层超时**：聚合器已经不再按钟杀生产者（那一格改成进程自己写进度的声明壁），
    内层再钉一个 22 秒就是留下一个没有出处的数，而且它会杀掉一个还在干活的环。三个调用
    之间**能并行的并行**，整条读数由聚合器的声明壁兜住。
    """
    argv = [sys.executable, "-I", cmd] if cmd.endswith(".py") else ["bash", cmd]
    env = None
    if env_extra:
        env = dict(os.environ)
        env.update(env_extra)
    try:
        proc = subprocess.run(argv + args, capture_output=True, text=True,
                              env=env)
    except (OSError, subprocess.SubprocessError):
        return None
    if proc.returncode == 3 or not proc.stdout.strip():
        return None
    return proc.stdout


LABEL = re.compile(r'(\w+)="([^"]*)"')
SAMPLE = re.compile(r'^([A-Za-z_:][A-Za-z0-9_:]*)\{(.*)\}\s+(\S+)$')


def label_bits(text, metric, label):
    """把 `<metric>{<label>="X",…} v` 收成 {X: 0/1}；非 0/1 的值不收（那是第三态）。"""
    out = {}
    if text is None:
        return None
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        m = SAMPLE.match(line)
        if not m or m.group(1) != metric:
            continue
        labels = dict(LABEL.findall(m.group(2)))
        key = labels.get(label)
        if key is None:
            continue
        try:
            bit = int(float(m.group(3)))
        except ValueError:
            continue
        if bit in (0, 1):
            out[key] = bit
    return out


# 读面与消费者两臂互不相干，**并行跑**：串行是 20s + 8s，并行是 max(20s, 8s)。这不是省毫秒，
# 是把它压进聚合器那 30 秒的窗口里（见 `run()` 的超时预算那一节）。

with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
    gov_fut = pool.submit(run, governance, ["--json"])
    con_fut = pool.submit(run, consumer, ["--prometheus"])
    gov_out = gov_fut.result()
    consumer_bits = label_bits(con_fut.result(), "face_first_reading_consumer", "face")

# 生产者那一环交给 `reading_witness`，但**把读面这一拍那份 json 递给它**
# （`COGNEVA_READING_WITNESS_JSON` 是它自己的注入点：只替掉「从哪儿读」，不替掉判据）。
# 不递的话它会**再跑一遍同一个读面**——同一拍里同一个 20 秒的查询跑两次，而两次之间
# 集群状态可以变，于是同一份读数里「取值」与「生产者」按两拍数据回答，还多花一倍时间。
witness_env = None
witness_tmp = None
if gov_out is not None:
    try:
        witness_tmp = tempfile.NamedTemporaryFile("w", suffix=".json", delete=False,
                                                  encoding="utf-8")
        witness_tmp.write(gov_out)
        witness_tmp.close()
        witness_env = {"COGNEVA_READING_WITNESS_JSON": witness_tmp.name}
    except OSError:
        witness_tmp = None
        witness_env = None
try:
    producer_bits = label_bits(run(witness, ["--prometheus"], env_extra=witness_env),
                               "reading_witness_face_resolved", "face")
finally:
    if witness_tmp is not None:
        try:
            os.unlink(witness_tmp.name)
        except OSError:
            pass

# 读面那一份给两环：取值与判据。抬头走 stderr，stdout 上整段就是那一份 JSON。
reading_bits = criterion_bits = None
off_roster = 0
if gov_out is not None:
    # 整段都是那一份 JSON（抬头走 stderr），所以按整段解，不按第一行解：缩进过的 JSON 也是
    # 同一份文档，按第一行解会把它读成「读不到」，而那是一个假的 `?`。
    try:
        doc = json.loads(gov_out.strip())
        rows = doc.get("faces") or []
    except ValueError:
        rows = None
    if rows is not None:
        reading_bits, criterion_bits = {}, {}
        for row in rows:
            face = (row.get("face") or "").strip()
            if not face:
                continue
            if face not in roster:
                # 横切线（第 2 列 `cross`）在名册上、不是面：不进分母也不算名册外。
                if face not in roster_all:
                    off_roster += 1
                continue
            fr = (row.get("first_reading") or "").strip()
            # `<名字>=<值>`：取到值。`absent`：名字在、这一刻没有数据。`-`：面表第 10 列没写名字。
            reading_bits[face] = 1 if ("=" in fr and fr.split("=", 1)[1].strip()
                                       and fr.split("=", 1)[1].strip() not in ("absent", "-")) else 0
            fail = (row.get("first_reading_fail") or "").strip()
            # hold／clear／unread 都是「写了判据」（unread 是写了没取回来）；只有 `-` 是没写。
            criterion_bits[face] = 0 if fail in ("", "-") else 1

sources = {"producer": producer_bits, "reading": reading_bits,
           "criterion": criterion_bits, "consumer": consumer_bits}
if all(v is None for v in sources.values()):
    die("none of the four rings could be read")

rows = []
unread_rings = 0
for face in roster:
    bits = {}
    for ring in RINGS:
        table = sources[ring]
        bits[ring] = None if table is None else table.get(face)
        if bits[ring] is None:
            unread_rings += 1
    rows.append((face, bits))

judged = sum(1 for _, b in rows if all(v is not None for v in b.values()))
complete = sum(1 for _, b in rows if all(v == 1 for v in b.values()))


def cell(bit):
    return "?" if bit is None else str(bit)


if prom:
    for face, bits in rows:
        for ring in RINGS:
            if bits[ring] is None:
                continue  # 没量到就不印样点：缺席是它自己的形状
            print('face_four_rings{face="%s",ring="%s"} %d'
                  % (face.replace('"', "").replace("\\", ""), ring, bits[ring]))
    print("face_four_rings_faces %d" % len(roster))
    print("face_four_rings_judged %d" % judged)
    print("face_four_rings_complete %d" % complete)
    print("face_four_rings_unread_rings %d" % unread_rings)
    print("face_four_rings_off_roster %d" % off_roster)
    print("face_four_rings_measured 1")
else:
    print("face_four_rings_measured=1")
    for face, bits in rows:
        gap = ",".join(r for r in RINGS if bits[r] == 0) or "-"
        print("face=%s producer=%s reading=%s criterion=%s consumer=%s gap=%s"
              % (face, cell(bits["producer"]), cell(bits["reading"]),
                 cell(bits["criterion"]), cell(bits["consumer"]), gap))
    print("face_four_rings_faces=%d" % len(roster))
    print("face_four_rings_judged=%d" % judged)
    print("face_four_rings_complete=%d" % complete)
    print("face_four_rings_unread_rings=%d" % unread_rings)
    print("face_four_rings_off_roster=%d" % off_roster)
PY
