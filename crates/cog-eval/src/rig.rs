//! principle: feedback_without_a_per_case_timeout_a_slow_case_and_a_hung_case_read_the_same
//!
//! 运行器与报表：把「基准 × 外壳 × 种子」跑成主表的一格。
//!
//! 一格 ＝ 一个基准 × 一个外壳 × 3 个独立种子，报**均值 ± 标准差**。三个种子是
//! 三个独立运行，不是一个数的三次采样——同一格外壳得真跑三遍。
//!
//! 这个文件是评测台。它认识 [`AgentScaffold`] 这一个接口，不认识任何一个具体外壳：
//! 外壳是注册进来的 `Arc<dyn AgentScaffold>`，加一行只加一个注册，这里一行不改。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cog_core::{
    AssistantMessageEventStream, ChatOptions, ChatResponse, CompleteOptions, LlmClient, Message,
    SFResult,
};
use tokio::sync::Semaphore;

use crate::backoff::{BackoffLlm, BackoffReading, RefusalBackoff, ATTEMPTS_PER_MINUTE};
use crate::bench::Benchmark;
use crate::dataset::EvalCase;
use crate::scaffold::{AgentScaffold, SolveContext};
use crate::subset::CaseSubset;

/// 数据根目录从哪个环境变量取。
///
/// 名字只写在这一个地方：取数脚本写进哪个目录、跑表的人把哪个目录指过来，靠的是
/// 同一个变量。各写一份拼写，就会有两份能互相不一致的说法。
pub const DATA_ROOT_ENV: &str = "COG_EVAL_DATA_ROOT";

/// 跳过的原因之一：这一跑的骨干看不见图。写死成常量，因为报表与测试都要逐字比它。
pub const SKIP_NEEDS_VISION: &str =
    "the backbone cannot see images, so the case would be a blind guess";

/// 看门狗多久看一次「这一例还在不在动」。
///
/// 这是**读取周期**，不是判据：判据是实测的静默窗口（`cog_core::declared_wall::stall`），
/// 这一拍只决定多久去看一眼，只能让判词晚到，不会让它变宽或变窄。所以它不必与
/// 任何实测量对齐。
// cap: fixed — 读取周期钉在这里，不是界；界是 cog_core::progress 按实测步间隔算出来的窗口
// keep: 删掉后停滞判据没有采样节奏，读不到步间隔；由「界由 progress 按实测步间隔算」兜住
const STALL_POLL: Duration = Duration::from_secs(1);

/// 一次实验的配置。
#[derive(Debug, Clone)]
pub struct RunConfig {
    /// 数据集根目录，取数脚本的 `--dest` 落点。
    ///
    /// **没有默认值**，也不从环境变量偷偷取：给了默认值，「复现」就会变成「在作者
    /// 那台机器上复现」，而失败时读起来像基准本身有问题。
    pub data_root: PathBuf,
    /// 同一格的独立运行数。主表规格是 3。
    pub seeds: Vec<u64>,
    /// 同时放行几个 case 的**静态名额**。基准的环境是有重量的（容器、compose），不是纯 IO，
    /// 所以这个数由调用方给，没有默认值——一个默认名额会在给了闸门时把闸门的界悄悄压住
    /// （有效并发取小），看起来却像没人设过上限。
    ///
    /// 它与闸门**不是二选一**：有效并发 ＝ min(这一列的隔离上界, 闸门此刻的界, 这个名额)。
    /// 三个都给了就取小；静态名额与闸门**至少要给一个**，一个都不给这次跑失败——没有界就
    /// 没有并发，等于把一台与集群同机的宿主当成无主的。
    pub max_concurrency: Option<usize>,
    /// 只跑存档点名的那几道题；`None` ＝全量。
    ///
    /// 子集是**读进来的**，不是跑的时候现抽的：现抽的话，题面数据换一版、抽取实现改一行，
    /// 同一个开关在不同时候跑的就不是同一批题，两次迭代的分差随之失去意义。
    pub subset: Option<Arc<CaseSubset>>,
    /// 逐例检查点：跑过的例落在这里，重跑时从这里接。`None` ＝不落、不接。
    ///
    /// 它是「暂停」能成立的前提，不是它的后续：不能从断点接的话，停下来的那次实验只能整份
    /// 丢掉，那就不叫暂停。续的**粒度是例**，不是例内——一道题跑到一半的现场在它自己的
    /// 容器里，没有落盘面，被打断的例按没跑过重跑。
    pub checkpoint: Option<Checkpoint>,
    /// 准入闸门。`None` ＝这次跑不看宿主压力，只受静态名额与每一列自己的隔离上界限制。
    ///
    /// 它与 `max_concurrency` **都算数**，取小：闸门管的是宿主这一刻还能不能再放，静态名额
    /// 管的是这一次跑自己允许多少个并行。缺了闸门，读的人从表上看到的分不出「宿主当时有余量」
    /// 与「没人看过宿主」——所以报表在闸门缺席时会明说这一次没有闸门。闸门自己的下界上界在
    /// 它自己的配置里。
    pub admission: Option<Arc<crate::admission::Admission>>,
    /// 这一跑的骨干能不能看图。`false` ＝ 带图的题**不跑**，记进 `skipped`，不进分母。
    ///
    /// 为什么不是「照跑、算没过」：模型看不到图时，判 false 记的是「题面被摘掉了」，不是
    /// 「模型答不对」——两者在 `resolved` 那一列同形，而前者根本不是这一行的读数。也不能
    /// 把 base64 塞进题面顶上：那不是喂图，是把一段模型读不了的字节每一步重发一次
    /// （2026-10-19 实测，七道带图题吃掉整张表 91.5% 的 token）。
    pub vision: bool,
}

/// 检查点的落点与它的身份。
///
/// 身份与记录写在一起：接的时候先比它，**同一次实验才接**（不是从头再来）。两次实验的例
/// 混进同一张表，比丢掉一次重跑贵得多，而且从表上根本看不出来。
///
/// 但「同一次实验」不等于「同一串摘要」：身份材料里有一行是**这一跑的软件版本**，而它换得
/// 比什么都勤——一次部署换一次。按整个摘要比，等于每换一版镜像就把这张表从第一例重新开始；
/// 2026-11-05 实测到的就是这个形状：臂判到 33/198 之后，每次滚动都让它归零，于是它永远
/// 画不出第二行（见 `memory/feedback_a_checkpoint_is_keyed_on_the_software_rev_so_an_image_change_starts_over.md`）。
///
/// 所以判据取在**材料原文**上：逐行比，跳过 `software` 那一行。软件版本不是丢掉，而是移到
/// **每一行**上做来源戳（`CheckpointLine::Case::software`）——一张跨了几版软件的表现在把
/// 这件事写在脸上，而不是靠「拒绝续跑」这一种手段回避它。
///
/// **记哪些例，只此一条判据**：判分器给出过判词的才记。起不来环境、上游拒了这些**不记**，
/// 续跑时重跑它们——它们是这一格之外的原因，记下来就等于把一次上游抖动钉成这一格的分数。
/// 反过来说，记录里没有的例在格子里按**没过**计（分母不缩水），只是不该被当成「已经有
/// 结论」而跳过：一句话，记的是结论，不是「跑过」。
#[derive(Debug, Clone)]
pub struct Checkpoint {
    pub path: PathBuf,
    /// 这次实验的身份。由调用方从它的 pins 导出（数据 rev 与 sha、骨干与裁判的模型名与
    /// 版本、种子表、子集文件、外壳清单、软件版本）——评测台不认识 pins，只负责把这一串
    /// 原样带着走。它是材料的 sha256，写进表头做「这份记录是谁起的」。
    pub run_id: String,
    /// 身份材料的原文。续跑要的是**逐行比**它（见上），摘要比不了——
    /// 摘要不相等分不出「换了软件」与「换了骨干」。
    pub material: String,
}

/// 检查点里的一行。头一行记这次实验的身份，其余每行是**一个例**的坐标与结果。
///
/// 坐标是四个：基准、外壳、种子、例 id。三个种子是三个独立运行，少一个坐标就会把
/// 「第 2 个种子的第 7 题」读成「第 1 个种子的第 7 题」——那会让一张表看起来是三次
/// 运行，其实是同一个数当了三份。
#[derive(serde::Serialize, serde::Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum CheckpointLine {
    Header {
        run_id: String,
        /// 写这一行那一跑的 `material` 原文。
        ///
        /// 存原文而不是只存摘要，因为续跑要比的是**它的每一行**（跳过 `software` 那行）：
        /// 摘要不相等分不出「换了软件」与「换了骨干」，而这两件事的处置正相反。
        /// 2026-11-05 之前写下的记录没有这一格——那时只存摘要，于是任何一次换版本都只能
        /// 拒接；读回来是 `None`，按「没有可比的材料」处理。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        material: Option<String>,
    },
    Case {
        benchmark: String,
        scaffold: String,
        seed: u64,
        case_id: String,
        verdict: crate::bench::Verdict,
        errored: bool,
        tokens: u64,
        steps: u64,
        /// 这一例里外壳向上游问了几次。
        ///
        /// `tokens` 解释不了零值：usage 帧缺失、上游换了一个、答复本来就是空的，三种
        /// 在表上都读作 0。请求次数是另一根轴，直接回答「这一例有没有问过模型」。
        /// 旧记录没有这一格，读回来是 `None`——那是「当时没量」，不是「问了零次」。
        #[serde(default)]
        requests: Option<u64>,
        /// 判这一例的是哪一版软件（写进材料的那个 `software` 值）。
        ///
        /// 这一格是「换镜像不重来」的另一半：续跑不再按软件版本拒绝，代价是同一张表里
        /// 可能同时躺着几版软件判出来的例。来源戳在每一行上，报表按它数出「这张表是几版
        /// 拼的」（`Table::checkpoint_provenance`）——两张表混在一起看不清，是这个字段
        /// 要防的；它防的方式是**说出来**，不是**拒接**。
        ///
        /// 旧记录没有这一格，读回来是 `None`：那是「当时没记」，不是「不是这次跑的」。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        software: Option<String>,
    },
}

/// 两份身份材料说的是不是同一次实验：**逐行比，跳过 `software` 那一行**。
///
/// 为什么跳过的是它而不是别的：身份里其余每一行（pins、骨干、裁判、工具臂、视觉臂、基准、
/// 外壳、种子、子集）换掉任何一项，旧判词的含义就变了——同一道题的同一个坐标会指向另一份
/// 内容，接上去就是把两次实验并成一张表。软件版本不在这一列：它换的是跑它的那台机器的
/// 代码，而这张表要量的东西不随部署滚动。
fn same_experiment(a: &str, b: &str) -> bool {
    fn lines(s: &str) -> Vec<&str> {
        s.lines().filter(|l| !l.starts_with("software\t")).collect()
    }
    lines(a) == lines(b)
}

/// 材料里那一行 `software` 的值，用作每一例的来源戳。
fn software_of(material: &str) -> Option<String> {
    material
        .lines()
        .find_map(|line| line.strip_prefix("software\t"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 判据材料的旁注文件：`<checkpoint>.identity`，内容是材料原文。
///
/// 为什么不写进记录本身：记录里只有两种行——表头与用例，而**所有数已判例数的读者**
/// （跑臂脚本的 `judged()`、报表、值守）都是「非表头的行就是用例」。多一种行会让那几处
/// 计数整体多一行，那是把另一个面的读数改坏来修这一面。
///
/// 它只在**旧格式记录**（表头里没有材料原文）第一次被接上时写一次。没有它，那份记录以后
/// 每一次续跑都只能走「没有可比的材料 ⇒ 认下」那条路——于是它永远不会再拒绝任何一次
/// 换了骨干的重跑，而那正是这份记录存在时要防的事。
fn basis_path(path: &std::path::Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".identity");
    path.with_file_name(name)
}

/// 记下这份记录下次续跑要比的材料。写临时文件再改名：读的一侧永远看到完整的一份，
/// 不会读到写了一半的材料（那会让下一次续跑误判成「另一份实验」）。
fn remember_basis(path: &std::path::Path, material: &str) -> anyhow::Result<()> {
    let target = basis_path(path);
    // 整份替换走共享的那一条：自己拼临时名再 rename，是树里已经收拢过五遍的规则，
    // 第二份里改对的（fsync 目录、带写者身份、同目录）不会回到第一份。
    // 这一份不能重算——记录的头里已经没有材料原文了——所以要求掉电后仍成立。
    cog_core::atomic_write::write_bytes(
        &target,
        material.as_bytes(),
        cog_core::atomic_write::Durability::SurvivesPowerLoss,
    )
    .map_err(|e| anyhow::anyhow!("cannot rewrite the identity note {}: {e}", target.display()))?;
    Ok(())
}

/// 已经在跑的那份检查点：接的时候读它，跑完一例追加一行。
struct CheckpointLog {
    file: std::sync::Mutex<std::fs::File>,
    /// 已经跑完的例：坐标 → 它当时的结果。
    done: std::collections::HashMap<(String, String, u64, String), CaseOutcome>,
    /// 这一跑的来源戳（写进它追加的每一例）。
    software: Option<String>,
    /// 记录里每一例是哪一版软件判的：软件版本 → 例数，键 `-` 是旧记录里没有来源戳的那些。
    /// 读回来时按行数，写出去时跟着加一——报表靠它说出「这张表是几版拼的」。
    provenance: std::sync::Mutex<std::collections::BTreeMap<String, usize>>,
}

impl CheckpointLog {
    /// 打开（必要时新建）检查点，读回已经跑完的那些例，并**占住这一份记录**。
    ///
    /// 五种情形分开处理，因为它们在文件系统上长得一样、处理却完全不同：
    /// - 还不存在：新建，写头一行。
    /// - 头一行的材料与这一跑**除软件版本以外逐行相同**、连软件版本也相同：接着跑。
    /// - 头一行的材料**除软件版本以外逐行相同**、软件版本不同：**照样接着跑**，新记的例
    ///   带上这一版软件的来源戳。一次部署换一次版本，按版本拒接等于让这张表永远停在
    ///   第一次部署判到的地方。
    /// - 头一行的材料在**别的行**上不同（换骨干、换裁判、换子集、换工具臂……）：拒绝。
    ///   旧判词的坐标于是指向另一份内容，接上去就是把两次实验并成一张表——表上完全看不
    ///   出来，而它的读数会被当成一次完整实验读（这正是「id 已被占用」与「工作还在手上」
    ///   是两件事的那一族）。后面一条例都没有时改为按旧身份归档、从表头重开：没有例可混。
    /// - 头一行是旧格式（只存摘要、没有材料原文）：摘要里卷着当时的软件版本，而那一版
    ///   已经不在手上，没有可比的材料。**承载着例就认下**——那些例是现在唯一能接的东西，
    ///   并算进来源统计的 `-` 那一档（「当时没记」）；一条例都没有就按旧身份归档、重开。
    ///   认下的同时把这一份材料写进旁注（`basis_path`），**从下一次起它重新受判据约束**：
    ///   不写的话，这一份记录会永远接任何重跑（包括换了骨干的），而那正是它要防的事。
    /// - 末行残缺：一次崩在追加中途留下的。截到最后一个换行，那一例按没跑过重跑——
    ///   半行 JSON 留在文件里的话，下次接会在中间那一行炸掉，把整份记录变成不可读。
    ///
    /// 同时把这一份记录**独占**下来：两个驱动往同一个检查点里追加，两边的行会交错，
    /// 而表上依然像是「跑完了」。
    fn open(cp: &Checkpoint) -> anyhow::Result<Self> {
        use std::io::{Read, Seek, SeekFrom, Write};

        let mut bytes = Vec::new();
        if cp.path.exists() {
            std::fs::File::open(&cp.path)
                .and_then(|mut f| f.read_to_end(&mut bytes))
                .map_err(|e| {
                    anyhow::anyhow!("cannot read the checkpoint {}: {e}", cp.path.display())
                })?;
        }
        let mut usable = bytes
            .iter()
            .rposition(|b| *b == b'\n')
            .map(|at| at + 1)
            .unwrap_or(0);

        let mut done = std::collections::HashMap::new();
        let mut provenance: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        // 这一份记录下次续跑要比的材料：表头里写了就用它，没写就用旁注文件（旧格式第一次
        // 被接上时留下），两处都没有才是「没有可比的材料」。
        let mut basis_written = std::fs::read_to_string(basis_path(&cp.path)).ok();
        let text = String::from_utf8_lossy(&bytes[..usable]);
        let mut lines = text.lines();
        if let Some(first) = lines.next() {
            let mut restart = false;
            match serde_json::from_str::<CheckpointLine>(first) {
                Ok(CheckpointLine::Header { run_id, material }) => {
                    // 一条例都没承载的记录里没有可混的东西。先算它，因为旧格式那一路要用。
                    let carried = lines.clone().any(|line| !line.trim().is_empty());
                    // 旧格式（只存摘要）：摘要里卷着当时的软件版本，而那一版已经不在手上。
                    // 没有可比的材料时，**承载着例就认下**——那些例是现在唯一能接的东西，
                    // 而拒接的代价是把它们全部重跑一遍（2026-11-05 之前每换一次镜像都要付
                    // 一次）。它们没有来源戳，落进 `-` 那一档：那是「当时没记」，不是
                    // 「另一版软件」。一条例都没有就没有可丢的，按旧身份归档、重开。
                    let basis = material.or_else(|| basis_written.clone());
                    let same = match &basis {
                        Some(written) => same_experiment(written, &cp.material),
                        None => carried,
                    };
                    if !same {
                        // 另一份实验的记录，而且里面还有例：人得决定怎么处置它（并档还是
                        // 另起），所以拒绝。它守的是「两份实验的例别混进一张表」——一条例
                        // 都没承载的记录里没有可混的东西，按旧身份归了档、从表头重开。
                        if carried {
                            anyhow::bail!(
                                "the checkpoint {} belongs to a different run ({} vs {}): resuming \
                                 it would put two experiments' cases in one table, so this run \
                                 refuses to continue -- move the file aside to start the new \
                                 experiment",
                                cp.path.display(),
                                run_id,
                                cp.run_id
                            );
                        }
                        let archived = archive_name(&cp.path, &run_id);
                        std::fs::rename(&cp.path, &archived).map_err(|e| {
                            anyhow::anyhow!(
                                "the checkpoint {} is a header from another run and cannot be \
                                 moved aside to {}: {e}",
                                cp.path.display(),
                                archived.display()
                            )
                        })?;
                        // 归档之后这一份记录从表头重新开始：下面那段按 `usable` 判要不要写头。
                        usable = 0;
                        restart = true;
                    } else {
                        // 认下了、而记录自己没有留下可比的材料（旧格式、且没有旁注）：
                        // 把这一份材料记到旁注里，从下一次起它就重新受判据约束——
                        // 否则这一份记录**永远**接任何重跑，那正是它要防的事。
                        if basis.is_none() {
                            remember_basis(&cp.path, &cp.material)?;
                            basis_written = Some(cp.material.clone());
                        }
                        if run_id != cp.run_id {
                            // 同一次实验、换了一版软件：接着跑。来源戳会把这件事说出来，
                            // 所以这里只需要留一条日志，让人从 pod 的日志能看出发生过换版。
                            tracing::info!(
                                checkpoint = %cp.path.display(),
                                started_by = %&run_id[..run_id.len().min(12)],
                                now = %&cp.run_id[..cp.run_id.len().min(12)],
                                "resuming a checkpoint written by another software revision"
                            );
                        }
                    }
                }
                _ => anyhow::bail!(
                    "the checkpoint {} does not start with a run header: it is either not a \
                     checkpoint or it was written by something else",
                    cp.path.display()
                ),
            }
            for (n, line) in lines.enumerate() {
                // 已经归档的那一份不是这次实验的记录，它的行一行都不该读回来。
                if restart {
                    break;
                }
                let parsed: CheckpointLine = serde_json::from_str(line).map_err(|e| {
                    anyhow::anyhow!(
                        "the checkpoint {}: line {} is unreadable ({e}); only the last line of a \
                         checkpoint may be incomplete",
                        cp.path.display(),
                        n + 2
                    )
                })?;
                match parsed {
                    CheckpointLine::Case {
                        benchmark,
                        scaffold,
                        seed,
                        case_id,
                        verdict,
                        errored,
                        tokens,
                        steps,
                        requests,
                        software,
                    } => {
                        *provenance
                            .entry(software.unwrap_or_else(|| "-".to_string()))
                            .or_insert(0) += 1;
                        done.insert(
                            (benchmark, scaffold, seed, case_id.clone()),
                            CaseOutcome {
                                case_id,
                                verdict,
                                errored,
                                tokens,
                                steps,
                                requests,
                            },
                        );
                    }
                    CheckpointLine::Header { .. } => anyhow::bail!(
                        "the checkpoint {}: line {} is a second header",
                        cp.path.display(),
                        n + 2
                    ),
                }
            }
        }

        // 不截断：长度由 `usable` 那一处说了算，这里只把写指针放到那儿。
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&cp.path)
            .map_err(|e| {
                anyhow::anyhow!("cannot open the checkpoint {}: {e}", cp.path.display())
            })?;
        // 一份记录只能有一个写者。两个驱动同时往里添，两次实验的例会交错着落进同一份
        // 记录，而表上仍然读作一张跑完的表——所以拿不到独占权就不跑，不是排队等。
        // 进程崩掉时由内核放开，正是续跑要能接上的场合。
        let mut file = exclusive(file).map_err(|e| {
            anyhow::anyhow!(
                "another driver holds the checkpoint {}: two of them appending to one record \
                 interleave their cases and the table still reads as finished ({e})",
                cp.path.display()
            )
        })?;
        if file.metadata()?.len() != usable as u64 {
            file.set_len(usable as u64)?;
        }
        file.seek(SeekFrom::Start(usable as u64))?;
        if usable == 0 {
            writeln!(
                file,
                "{}",
                serde_json::to_string(&CheckpointLine::Header {
                    run_id: cp.run_id.clone(),
                    material: Some(cp.material.clone()),
                })?
            )?;
            file.flush()?;
            // 记录是新起的（第一次、或刚把上一份归档）：旁注跟着换成这一份的材料。
            // 不换的话，上一份记录留下的旁注会拿旧骨干去比这一份。
            if basis_written.as_deref() != Some(cp.material.as_str()) {
                remember_basis(&cp.path, &cp.material)?;
            }
        }
        Ok(Self {
            file: std::sync::Mutex::new(file),
            done,
            software: software_of(&cp.material),
            provenance: std::sync::Mutex::new(provenance),
        })
    }

    /// 记录里每一例是哪一版软件判的，按键排序。报表按它说出「这张表是几版拼的」。
    fn provenance(&self) -> Vec<(String, usize)> {
        self.provenance
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(software, cases)| (software.clone(), *cases))
            .collect()
    }

    fn get(
        &self,
        benchmark: &str,
        scaffold: &str,
        seed: u64,
        case_id: &str,
    ) -> Option<CaseOutcome> {
        self.done
            .get(&(
                benchmark.to_string(),
                scaffold.to_string(),
                seed,
                case_id.to_string(),
            ))
            .cloned()
    }

    /// 记下跑完的一例。写在判分之后——判词是这一行的一半。
    ///
    /// 来源戳在这里补上，不由调用方传：判这一例的是哪一版软件，是这份记录自己的事实，
    /// 调用方（`run_seed`）拿不到，也不该为它多穿一个参数。
    fn record(&self, line: &CheckpointLine) -> anyhow::Result<()> {
        use std::io::Write;
        let mut line = line.clone();
        let mut written = String::from("-");
        if let CheckpointLine::Case { software, .. } = &mut line {
            *software = self.software.clone();
            if let Some(s) = software {
                written = s.clone();
            }
        }
        let mut file = self.file.lock().unwrap();
        writeln!(file, "{}", serde_json::to_string(&line)?)?;
        file.flush()?;
        drop(file);
        *self
            .provenance
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .entry(written)
            .or_insert(0) += 1;
        Ok(())
    }
}

/// 归档名：旧身份（前 12 位）＋归档时刻。
///
/// 两截缺一不可：只有时间戳，事后说不出挪走的是哪一次实验的记录；只有身份，同一次
/// 实验连着归档两次（第一次没落地就崩了）会第二次顶掉第一次那份文件。
fn archive_name(path: &std::path::Path, run_id: &str) -> std::path::PathBuf {
    let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
    let short = run_id.get(..12).unwrap_or(run_id);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".pre-{short}-{stamp}"));
    path.with_file_name(name)
}

/// 拿一份记录的独占权。第二个驱动拿不到就当场失败，不排队等：它等的是另一份可能
/// 要跑几个钟头的跑次，而两个驱动本来就不该同时驱动同一份记录。
#[cfg(unix)]
fn exclusive(file: std::fs::File) -> std::io::Result<std::fs::File> {
    use std::os::unix::io::AsRawFd;
    // SAFETY: flock 只碰本进程这张描述符表里、由本作用域持有的这一个描述符，
    // EWOULDBLOCK 是预期答案，没有内存上的义务。
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        Ok(file)
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// 没有 flock 的平台没办法把「只有一个写者」做实，那就不假装有：这次跑宁可不带
/// 检查点，也不留一份可能把两次实验摞在一起的记录。
#[cfg(not(unix))]
fn exclusive(_file: std::fs::File) -> std::io::Result<std::fs::File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "this platform has no exclusive-lock primitive",
    ))
}

impl RunConfig {
    /// 主表规格：三个种子。
    pub fn new(data_root: impl Into<PathBuf>) -> Self {
        Self {
            data_root: data_root.into(),
            seeds: vec![0, 1, 2],
            // 静态名额不给默认值：调用方要么自己给一个，要么给闸门，两个都不给就是这次
            // 跑失败。默认一个数会让「界是谁定的」这件事从配置里消失。
            max_concurrency: None,
            subset: None,
            checkpoint: None,
            admission: None,
            // 默认看不见图：今天组合根上没有任何一条把题面里的图交给模型的路径，默认成
            // `true` 就等于替一台跑不了的机器声明它能跑。
            vision: false,
            // 与上面那个 `None` 不同，这里给一个默认值不是「替调用方定界」而是**兜底**：
            // 少一个上界会让「一例卡住」在报表上与「一例在算」同形，而没有哪个值会宽到
            // 让这件事重新变得可读。要更紧的界就在命令行上写，报表会照着写。
        }
    }

    /// 从 [`DATA_ROOT_ENV`] 取数据根目录。
    ///
    /// 变量没设、或设成空串都是错误，不回落：一条默认路径会把「数据根指错了」这条
    /// 症状藏起来，而它读起来正好像是「基准读不出题」。
    pub fn from_env() -> anyhow::Result<Self> {
        let raw = std::env::var(DATA_ROOT_ENV).map_err(|_| {
            anyhow::anyhow!(
                "{DATA_ROOT_ENV} is not set: the rig does not guess where the benchmark data \
                 lives -- point it at the directory the fetch script wrote to"
            )
        })?;
        if raw.trim().is_empty() {
            anyhow::bail!(
                "{DATA_ROOT_ENV} is empty: an empty data root reads as a benchmark with no cases"
            );
        }
        Ok(Self::new(raw))
    }
}

/// 一个种子跑完整个基准之后的一行读数。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SeedScore {
    pub seed: u64,
    pub resolved: usize,
    /// 参与计分的题数（＝这个基准的全部题）。跑不动的题按**没过**计，不从这里扣掉。
    pub total: usize,
    /// 外壳或环境出错、没能给出答案的题数。
    ///
    /// 它按没过计分，但必须单独看得见：「上游挂了」与「答错了」算出来都是 0 分，
    /// 而前者说明这一格不是这一行的数，是上游的。少了这一列，两者在表里同形。
    pub errored: usize,
    /// 没过的题的判词（case id → 为什么）。低分要能归因到某一题。
    pub failures: Vec<(String, String)>,
    /// 这一格里有多少题是**从检查点接回来的**（没经过这一轮的外壳与判分器）。
    ///
    /// 它不影响分数，但必须看得见：接回来的题用的是当时那份外壳、那次上游，与这一轮
    /// 跑出来的那些不是同一个条件。少了这一列，「这一格是这一轮的读数」与「这一格是
    /// 两轮拼起来的」在表上同形。
    #[serde(default)]
    pub resumed: usize,
    pub tokens: u64,
    pub steps: u64,
    /// 这一格里外壳向上游问了几次，按题累加。
    ///
    /// `tokens` 与 `steps` 解释不了零值：usage 帧缺失、上游换了一个、答复本来就是空的，
    /// 三种在表上都读作 0。这两个数直接回答「这些题到底问没问过模型」。
    #[serde(default)]
    pub requests: u64,
    /// 这一格里有多少题**没量到**请求次数（从旧检查点接回来的、或环境/工具面就没建起来）。
    ///
    /// 单独数，不并进 `requests`：并进去就把「没量」读成「问了零次」，而这两件事
    /// 恰好是这一列要分开的。
    #[serde(default)]
    pub requests_unmeasured: usize,
    /// 没跑的题数：这一跑的骨干不具备它们要的能力。**不进分母**，也不按没过计。
    ///
    /// 与 `errored` 分开：出错是「本来该跑」，跳过是「本来就不该在这一臂里跑」。把跳过
    /// 算成 0 分会让这一格的分数取决于「这台能不能看图」，那是拿一个与能力无关的环境事实
    /// 改分数。
    #[serde(default)]
    pub skipped: usize,
    /// 跳过的题与原因（case id → 为什么）。表尾与逐格两处都要能说出跳过了什么。
    #[serde(default)]
    pub skipped_cases: Vec<(String, String)>,
    pub duration_ms: u64,
}

impl SeedScore {
    /// 这个种子上的得分。分母是全部题，出错的也算在里面。
    pub fn rate(&self) -> f64 {
        if self.total == 0 {
            return 0.0;
        }
        self.resolved as f64 / self.total as f64
    }
}

/// 均值 ± 标准差。
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct CellStat {
    pub mean: f64,
    /// 样本标准差（除以 n-1）。
    ///
    /// `n == 1` 时没有标准差可言，这里记 0 并同时记 `n = 1`——把 0 读成「很稳」
    /// 就是把「只跑了一次」读成了「三次都一样」。
    pub std: f64,
    pub n: usize,
}

impl CellStat {
    pub fn of(rates: &[f64]) -> Self {
        let n = rates.len();
        if n == 0 {
            return Self {
                mean: 0.0,
                std: 0.0,
                n: 0,
            };
        }
        let mean = rates.iter().sum::<f64>() / n as f64;
        let std = if n < 2 {
            0.0
        } else {
            let var = rates.iter().map(|r| (r - mean).powi(2)).sum::<f64>() / (n - 1) as f64;
            var.sqrt()
        };
        Self { mean, std, n }
    }

    /// 表里那一格的写法。`n` 不足主表规格时标出来，不做四舍五入以外的事。
    pub fn cell_text(&self, wanted_n: usize) -> String {
        let body = format!("{:.1}±{:.1}", self.mean * 100.0, self.std * 100.0);
        if self.n == 0 {
            return "—".into();
        }
        if self.n < wanted_n {
            return format!("{body} (n={})", self.n);
        }
        body
    }
}

/// 一格：一个基准 × 一个外壳。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Cell {
    pub benchmark: String,
    pub metric: String,
    pub scaffold: String,
    pub per_seed: Vec<SeedScore>,
}

impl Cell {
    pub fn stat(&self) -> CellStat {
        let rates: Vec<f64> = self.per_seed.iter().map(|s| s.rate()).collect();
        CellStat::of(&rates)
    }

    pub fn errored(&self) -> usize {
        self.per_seed.iter().map(|s| s.errored).sum()
    }

    /// 这一格里有几题是从检查点接回来的。
    pub fn resumed(&self) -> usize {
        self.per_seed.iter().map(|s| s.resumed).sum()
    }
}

/// 主表。行＝外壳，列＝基准（＋均值）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Table {
    pub rows: Vec<String>,
    pub cols: Vec<String>,
    pub cells: Vec<Cell>,
    /// 这次要求的种子数。写进表里，免得读的人以为每格都是三个数。
    pub wanted_seeds: usize,
    /// 哪个基准的题没能拿到，以及为什么（基准名，原因）。
    ///
    /// 它不参与计分，但报表里那句「缺了什么」要能说出**因**：读不出数据与子集点名的题
    /// 不在这一版数据里，都表现为一整列题数为 0，而追查的方向完全不同。
    #[serde(default)]
    pub unreadable: Vec<(String, String)>,
    /// 这次跑的时候闸门是什么样：界、上下界、上一刻的压力、为什么动、挡了多少例。
    ///
    /// 它是**随表一起出**的：分数与「当时放进来几个」出自同一次运行，分开存就会出现
    /// 一张分数配一份别的时刻的闸门读数。没有闸门时是 `None`，与「闸门开着但一动不动」
    /// 分得开。
    #[serde(default)]
    pub gate: Option<crate::admission::GateReading>,
    /// 调用侧的退避界，以及它在这一跑里咬合了多少次。
    ///
    /// 与 `gate` 同理，随表一起出：读的人要能从同一份产物里看到「这一跑有没有在拒绝
    /// 之后立刻重试」，而不是从别处的常量猜。`None` ＝这条表不是 [`crate::rig::Rig`]
    /// 跑的（旧检查点、或别处构造的表）。
    #[serde(default)]
    pub backoff: Option<crate::backoff::BackoffReading>,
    /// 每一列的隔离上界（基准名，上界）。`None` ＝这一列的例环境彼此隔离，这一列自己不设上界。
    ///
    /// 有效并发是三个因子取小，其中闸门的界与静态名额都在报表里单列着，只有这一项长在
    /// **列**上（它是一份环境实现自己的事实：例共不共享一个 postgres／容器）。不随表出，
    /// 读的人就只能看到两个因子，「这一次放进来几个」还差一个数。
    #[serde(default)]
    pub column_ceilings: Vec<(String, Option<usize>)>,
    /// 检查点里每一例是哪一版软件判的（软件版本 → 例数），`-` 是旧记录里没记来源的那些。
    ///
    /// 续跑不按软件版本拒绝，代价是同一张表可能由几版软件的例拼成。这件事必须在产物上
    /// 说得出来：不说的话，「这一格是这一版跑出来的」与「这一格是几版拼的」在表上同形，
    /// 而后者要读成一份合并读数之前，先得知道它混了几版。空 ＝ 这次跑没接检查点。
    #[serde(default)]
    pub checkpoint_provenance: Vec<(String, usize)>,
}

impl Table {
    pub fn cell(&self, scaffold: &str, benchmark: &str) -> Option<&Cell> {
        self.cells
            .iter()
            .find(|c| c.scaffold == scaffold && c.benchmark == benchmark)
    }

    /// 一行在所有列上的对等平均。
    ///
    /// 「对等」是字面的：三个基准各算一份，不按题数加权——按题数加权的话，题多的
    /// 那个基准事实上就是这一列的分数了。缺的列不参与平均，但会在表里留一个「—」。
    pub fn average(&self, scaffold: &str) -> Option<CellStat> {
        let rates: Vec<f64> = self
            .cols
            .iter()
            .filter_map(|b| self.cell(scaffold, b))
            .map(|c| c.stat().mean)
            .collect();
        if rates.is_empty() {
            return None;
        }
        Some(CellStat {
            mean: rates.iter().sum::<f64>() / rates.len() as f64,
            std: CellStat::of(&rates).std,
            n: rates.len(),
        })
    }

    /// 主表本体。每格是「均值±标准差」，格里的 n 不足规格时标出来。
    pub fn to_markdown(&self) -> String {
        let mut md = String::new();
        md.push_str("| Scaffold |");
        for col in &self.cols {
            md.push_str(&format!(" {col} |"));
        }
        md.push_str(" Avg |\n");
        md.push_str("|---|");
        for _ in &self.cols {
            md.push_str("---|");
        }
        md.push_str("---|\n");
        for row in &self.rows {
            md.push_str(&format!("| **{row}** |"));
            for col in &self.cols {
                match self.cell(row, col) {
                    Some(cell) => {
                        md.push_str(&format!(" {} |", cell.stat().cell_text(self.wanted_seeds)))
                    }
                    None => md.push_str(" — |"),
                }
            }
            match self.average(row) {
                Some(avg) => md.push_str(&format!(" {:.1} |\n", avg.mean * 100.0)),
                None => md.push_str(" — |\n"),
            }
        }
        md.push_str(&format!(
            "\n_每格 = 均值±标准差(%)，取 {} 个独立种子；n 不足者随格标出。_\n",
            self.wanted_seeds
        ));
        md
    }
}

/// 一格拿到的那张票：静态名额的那一半与闸门的那一半，各可能缺席，但至少有一半。
///
/// 有效并发是三个因子取小，所以两个界都给了的时候两半都要拿到才算放行——只拿一半就等于
/// 静默地把另一个界放在一边，而报表上是看不出来的。
///
/// 两个字段都**只为了 `Drop` 而存在**，谁也不会去读它——所以这里明说一句，免得下一个人
/// 把「没读」当成「可以换成 ()」。
#[allow(dead_code)]
struct Ticket {
    slot: Option<tokio::sync::OwnedSemaphorePermit>,
    gate: Option<crate::admission::Permit>,
}

/// 运行器。
pub struct Rig {
    llm: Arc<dyn LlmClient>,
    /// 调用侧的退避。外壳内部每一次上游调用都过它——调用点在外面看不到那些调用，
    /// 只有在客户端这一层才能让「拒绝之后的下一次」真的等到上游说的时刻。
    backoff: Arc<RefusalBackoff>,
    scaffolds: Vec<Arc<dyn AgentScaffold>>,
    config: RunConfig,
}

impl Rig {
    pub fn new(llm: Arc<dyn LlmClient>, config: RunConfig) -> Self {
        let backoff = Arc::new(RefusalBackoff::new(ATTEMPTS_PER_MINUTE));
        let llm: Arc<dyn LlmClient> = Arc::new(BackoffLlm::new(llm, backoff.clone()));
        Self {
            llm,
            backoff,
            scaffolds: Vec::new(),
            config,
        }
    }

    /// 换掉「肯为一次拒绝坐等多久」这条界（`None` ＝上游说多久就等多久）。
    ///
    /// 就地换而不是重建：重建会把已经记下的拒绝与配额一起丢掉，而这几个数是报表
    /// 那一行 `refusal-backoff` 的读数。
    pub fn with_refusal_wait_cap(self, cap: Option<std::time::Duration>) -> Self {
        self.backoff.set_wait_cap(cap);
        self
    }

    /// 注册一个外壳。同名重复注册是错误——两行同名会让表里出现两个一样的行，
    /// 读的人分不出哪个是哪个。
    pub fn with_scaffold(mut self, scaffold: Arc<dyn AgentScaffold>) -> Self {
        let name = scaffold.name().to_string();
        if self.scaffolds.iter().any(|s| s.name() == name) {
            panic!("two scaffolds registered under the name `{name}`");
        }
        self.scaffolds.push(scaffold);
        self
    }

    pub fn data_root(&self) -> &std::path::Path {
        &self.config.data_root
    }

    /// 这一跑的调用侧退避界与咬合次数。报表与 `## wiring` 用它把「当时装了什么」写进产物。
    pub fn backoff_reading(&self) -> BackoffReading {
        self.backoff.reading()
    }

    /// 跑整张表。
    ///
    /// 落错检查点是**拒绝**而不是继续：`Err` 只在配置了检查点、而它接不上时出现
    /// （身份不同、或另一个驱动正占着它）。不配检查点这条路不会因为文件而失败。
    pub async fn run(&self, benchmarks: &[Benchmark]) -> anyhow::Result<Table> {
        // 两个界至少要给一个，且给了的不能是零：没有界就没有并发，等于把一台与集群同机的
        // 宿主当成无主的；而 0 个名额／一条也不放行的闸门是「停下来的跑次顶着界的名字」。
        // 放在最前面：一次跑要在花掉任何一次环境启动之前就知道自己没有界。
        match (self.config.max_concurrency, self.config.admission.is_some()) {
            (None, false) => anyhow::bail!(
                "this run has no concurrency bound: give either a static slot \
                 (RunConfig::max_concurrency) or an admission gate -- a run with neither would use \
                 as much of this host as it can, and this host also runs the cluster"
            ),
            (Some(0), _) => anyhow::bail!(
                "a static slot of 0 admits nothing: that is a stopped run wearing the slot's name"
            ),
            _ => {}
        }
        let log = match &self.config.checkpoint {
            Some(cp) => Some(Arc::new(CheckpointLog::open(cp)?)),
            None => None,
        };
        let mut cells = Vec::new();
        let mut unreadable: Vec<(String, String)> = Vec::new();
        for bench in benchmarks {
            let cases = match bench.cases.cases(&self.config.data_root) {
                Ok(cases) => match &self.config.subset {
                    Some(subset) => match subset.select(&bench.name, cases) {
                        Ok(cases) => cases,
                        // 子集选不出题与数据读不出来，在表里都表现为一整列题数为 0，
                        // 所以这里把原因也带出去给报表用。
                        Err(e) => {
                            tracing::error!(benchmark = %bench.name, error = %e, "cannot apply the case subset");
                            unreadable.push((bench.name.clone(), e.to_string()));
                            Vec::new()
                        }
                    },
                    None => cases,
                },
                Err(e) => {
                    // 读不出数据不是「分数低」：是这一次实验没跑成。留一格带判词的
                    // 空读数，比静默少一列好——静默少一列会被读成「这个基准没过」。
                    tracing::error!(benchmark = %bench.name, error = %e, "cannot read the benchmark's cases");
                    unreadable.push((
                        bench.name.clone(),
                        format!("the case source could not read its cases: {e}"),
                    ));
                    Vec::new()
                }
            };
            for scaffold in &self.scaffolds {
                // 这一行在哪些列上有定义由行自己说。不在定义域里的**不建格子**：建了就只能
                // 用「跑一次、报一个错」来表达「这一列本来就没有这一行」，而那个错的形状
                // （`errored`）读起来是「这一格有缺陷」。
                if !scaffold.applies_to(&bench.name) {
                    continue;
                }
                let mut per_seed = Vec::new();
                for seed in &self.config.seeds {
                    per_seed.push(
                        self.run_seed(bench, &cases, scaffold.clone(), *seed, log.clone())
                            .await?,
                    );
                }
                cells.push(Cell {
                    benchmark: bench.name.clone(),
                    metric: bench.metric.clone(),
                    scaffold: scaffold.name().to_string(),
                    per_seed,
                });
            }
        }
        let mut rows: Vec<String> = self
            .scaffolds
            .iter()
            .map(|s| s.name().to_string())
            .collect();
        rows.sort();
        Ok(Table {
            rows,
            cols: benchmarks.iter().map(|b| b.name.clone()).collect(),
            cells,
            wanted_seeds: self.config.seeds.len(),
            unreadable,
            gate: self.config.admission.as_ref().map(|g| g.reading()),
            backoff: Some(self.backoff_reading()),
            column_ceilings: benchmarks
                .iter()
                .map(|b| (b.name.clone(), b.column_ceiling))
                .collect(),
            checkpoint_provenance: log.as_ref().map(|log| log.provenance()).unwrap_or_default(),
        })
    }

    /// 一个种子跑完一个基准。
    async fn run_seed(
        &self,
        bench: &Benchmark,
        cases: &[EvalCase],
        scaffold: Arc<dyn AgentScaffold>,
        seed: u64,
        log: Option<Arc<CheckpointLog>>,
    ) -> anyhow::Result<SeedScore> {
        let started = Instant::now();
        // 有效并发 ＝ min(列的隔离上界, 闸门此刻的界, 静态名额)：两个界都给就都要拿到票。
        // 名单个半区各自可能缺席，`run` 已经保证不会两个都缺席。
        let admission = self.config.admission.clone();
        let slots = self
            .config
            .max_concurrency
            .map(|n| Arc::new(Semaphore::new(n)));
        let mut handles = Vec::new();
        // 上一次跑过的例：不建环境、不调上游、不判分——它那一格已经定了，重跑只会把
        // 一个非确定的读数换成另一个。
        let mut resumed: Vec<CaseOutcome> = Vec::new();
        // 这一跑跑不了的题：不建环境、不问上游、不进分母，但在表上点名。
        let mut skipped: Vec<(String, String)> = Vec::new();

        for case in cases {
            if case.needs_vision() && !self.config.vision {
                skipped.push((case.id.clone(), SKIP_NEEDS_VISION.to_string()));
                continue;
            }
            if let Some(log) = &log {
                if let Some(prior) = log.get(&bench.name, scaffold.name(), seed, &case.id) {
                    resumed.push(prior);
                    continue;
                }
            }
            // 先占静态名额，再要闸门的票：票上的持有时间于是就是这一例真正在跑的时间
            // （先要票再等名额会把排队时间记进闸门的延迟读数），而「被闸门挡住多少例」也
            // 数得准——每一道走到闸门前的题都已经握着一个名额，它等就是这台宿主在挡。
            let slot = match &slots {
                Some(sem) => Some(
                    sem.clone()
                        .acquire_owned()
                        .await
                        .expect("the slot semaphore outlives the run"),
                ),
                None => None,
            };
            let gate = match &admission {
                Some(gate) => Some(gate.acquire(&bench.name, bench.column_ceiling).await),
                None => None,
            };
            let permit = Ticket { slot, gate };
            let case = case.clone();
            // 每例一个自己的计数器，不读共享的那个：同一列的例子是并发跑的，
            // 前后取全局差值会把邻例的请求算进这一例。
            let calls = Arc::new(AtomicU64::new(0));
            let llm: Arc<dyn LlmClient> = Arc::new(CountingLlm::new(
                self.llm.clone(),
                calls.clone(),
                case.id.clone(),
            ));
            let env_provider = bench.env.clone();
            let toolkit = bench.tools.clone();
            let judge = bench.judge.clone();
            let budget = bench.budget;
            let scaffold = scaffold.clone();
            let log = log.clone();
            let bench_name = bench.name.clone();
            handles.push(tokio::spawn(async move {
                let _permit = permit;
                let env = match env_provider.acquire(&case).await {
                    Ok(env) => env,
                    Err(e) => {
                        return CaseOutcome::errored(&case, format!("cannot acquire env: {e}"));
                    }
                };
                let base = match toolkit.toolset(&case, &env) {
                    Ok(tools) => tools,
                    Err(e) => {
                        env.teardown().await;
                        return CaseOutcome::errored(&case, format!("cannot build toolset: {e}"));
                    }
                };
                // 有效工具面 = (基准工具面 ∩ 臂) ∪ 外壳动作空间。臂由 toolkit 定（无工具臂
                // 交回空面）；动作空间那半在这里并进来——它不参与消融，两臂都拿得到，所以
                // 外壳拿到的这个面里读不出自己在哪一臂。
                let tools = match toolkit.action_tools(&case, &env, scaffold.action_space()) {
                    Ok(action) => base.union(action),
                    Err(e) => {
                        env.teardown().await;
                        return CaseOutcome::errored(
                            &case,
                            format!("cannot build action tools: {e}"),
                        );
                    }
                };
                let ctx = SolveContext {
                    llm,
                    tools: Arc::new(tools),
                    env: env.clone(),
                    budget,
                    seed,
                    benchmark: bench_name.clone(),
                    scaffold: scaffold.name().to_string(),
                };
                // 交到外壳手上的只有题面：答案键与评测台的旋钮在 `shell_view` 里就没了，
                // 判分读的仍是**原来那一份**。
                //
                // 外壳与判分一起套在这个上界里：只框住外壳，判分卡住时那一例仍然不结束，
                // 而报表会说「这一例在跑」——上界的作用正在于让这句话不可能无限期成立。
                // 回收在界**外面**：界一到就把环境拆掉，容器与工作目录不会因为这个上界漏掉。
                let solved_and_judged = async {
                    let solved = scaffold.solve(&case.shell_view(), &ctx).await;
                    match solved {
                        Err(e) => CaseOutcome::errored(&case, format!("scaffold failed: {e}")),
                        Ok(output) => match judge.judge(&case, &env, &output).await {
                            Ok(verdict) => CaseOutcome {
                                case_id: case.id.clone(),
                                verdict,
                                errored: false,
                                tokens: output.tokens.total_tokens as u64,
                                steps: output.trace.len() as u64,
                                requests: None,
                            },
                            Err(e) => CaseOutcome::errored(&case, format!("judge failed: {e}")),
                        },
                    }
                };
                // 一例的结局由它**自己的进展**决定，不由钟决定（2026-11-10 删掉
                // `case_timeout`）。判据读的是 `cog_core::declared_wall::stall`：上一次动是
                // 什么时候，以及这份部署实测过的最长步间隔是多少。两者都有才判——
                // 量不到窗口时它返回 `None`，于是不判：「这一跑还没跑够步数去量」与
                // 「这一例停住了」在判据上分开，而不是折成一个没人量过的秒数。
                //
                // 一拍在哪里算：外壳每发一次上游请求就是一次 `beat`（见 `CountingLlm`），
                // 起跑那一刻也记一次。所以「一直很慢但在问模型」的例不会被判，
                // 「问完就不再动」的例会。
                cog_core::progress::beat(&case.id);
                let mut solved = std::pin::pin!(solved_and_judged);
                let mut outcome = loop {
                    tokio::select! {
                        outcome = &mut solved => break outcome,
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = tokio::time::sleep(STALL_POLL) => {
                            if let Some((silent, window)) = cog_core::declared_wall::stall(&case.id) {
                                break CaseOutcome::errored(
                                    &case,
                                    format!(
                                        "the case stopped moving: no step for {:?}, and this \
                                         deployment has ever seen between steps is {:?}",
                                        silent, window
                                    ),
                                );
                            }
                        }
                    }
                };
                cog_core::progress::forget(&case.id);
                outcome.requests = Some(calls.load(Ordering::Relaxed));
                // 判分读完之后才回收：回收早了判分就没有现场了。
                env.teardown().await;
                // 落的只有**判分器给出判词**的那些。「起不来环境」「上游拒了」不进检查点：
                // 它们是这一格之外的原因，写进去了，续跑就会把一次上游抖动当成这一行的
                // 分数，而 `errored` 这一列的全部用意就是让这两种事分得开。
                if !outcome.errored {
                    if let Some(log) = &log {
                        let line = CheckpointLine::Case {
                            benchmark: bench_name,
                            scaffold: scaffold.name().to_string(),
                            seed,
                            case_id: outcome.case_id.clone(),
                            verdict: outcome.verdict.clone(),
                            errored: false,
                            tokens: outcome.tokens,
                            steps: outcome.steps,
                            requests: outcome.requests,
                            // 由 `CheckpointLog::record` 填上这一跑的软件版本。
                            software: None,
                        };
                        if let Err(e) = log.record(&line) {
                            tracing::warn!(case = %outcome.case_id, error = %e, "cannot append to the checkpoint: this case will be re-run next time");
                        }
                    }
                }
                outcome
            }));
        }

        let mut score = SeedScore {
            seed,
            resolved: 0,
            // 分母是**跑得动的**那些题：跳过的题不进分母，所以这个数与 `cases.len()`
            // 之差恰是 `skipped`，两处读得出同一件事。
            total: cases.len() - skipped.len(),
            errored: 0,
            failures: Vec::new(),
            resumed: resumed.len(),
            tokens: 0,
            steps: 0,
            requests: 0,
            requests_unmeasured: 0,
            skipped: skipped.len(),
            skipped_cases: skipped,
            duration_ms: 0,
        };
        // 接回来的那些先记：它们和刚跑完的那些走同一套计数，所以「这格的分数是三次
        // 运行」在这条路上也成立——不因为它们是从盘上读回来的就少算一题。
        for outcome in &resumed {
            fold(&mut score, outcome);
        }
        for handle in handles {
            let outcome = match handle.await {
                Ok(outcome) => outcome,
                Err(e) => {
                    // 任务 panic：这一题没结果，但**不能丢**——丢一道题的静默失败
                    // 会让分母也跟着小，分数于是偏高。
                    score.errored += 1;
                    score.failures.push(("<panicked>".into(), e.to_string()));
                    continue;
                }
            };
            fold(&mut score, &outcome);
        }
        score.duration_ms = started.elapsed().as_millis() as u64;
        Ok(score)
    }
}

#[derive(Clone)]
struct CaseOutcome {
    case_id: String,
    verdict: crate::bench::Verdict,
    errored: bool,
    tokens: u64,
    steps: u64,
    /// 外壳向上游问了几次。`None` ＝这一例没走到问模型那一步（环境/工具面就没建起来），
    /// 或者它是从一份没记这一格的旧检查点接回来的。
    requests: Option<u64>,
}

/// 把一题的结果记进它那一格的计数。接回来的与刚跑完的走同一条路：两处的规则只此一份，
/// 免得「从盘上读回来的少算一题」这类偏差在两条路上各长一遍。
fn fold(score: &mut SeedScore, outcome: &CaseOutcome) {
    score.tokens += outcome.tokens;
    score.steps += outcome.steps;
    match outcome.requests {
        Some(n) => score.requests += n,
        None => score.requests_unmeasured += 1,
    }
    if outcome.errored {
        score.errored += 1;
    }
    if outcome.verdict.resolved {
        score.resolved += 1;
    } else {
        score
            .failures
            .push((outcome.case_id.clone(), outcome.verdict.detail.clone()));
    }
}

impl CaseOutcome {
    /// 跑不动的一题：判词记**没过**（分母不缩水），并且标成出错。
    fn errored(case: &EvalCase, detail: String) -> Self {
        Self {
            case_id: case.id.clone(),
            verdict: crate::bench::Verdict::fail(detail),
            errored: true,
            tokens: 0,
            steps: 0,
            requests: None,
        }
    }
}

/// 数一例里外壳向上游问了几次。
///
/// 包在**交给这一例外壳的那份客户端**上，而不是在 rig 里前后取全局差值：同一列的例子是
/// 并发跑的，全局差值会把邻例的请求算进这一例。判分器的调用不经过这里——它问的是另一件事，
/// 混进来会让「这一例问过模型几次」多算一次。
struct CountingLlm {
    inner: Arc<dyn LlmClient>,
    calls: Arc<AtomicU64>,
    case_id: String,
}

impl CountingLlm {
    fn new(inner: Arc<dyn LlmClient>, calls: Arc<AtomicU64>, case_id: String) -> Self {
        Self {
            inner,
            calls,
            case_id,
        }
    }

    /// 数的是**发出去的请求**，不是内容：外壳自己决定问几次、带什么，这里只记次数。
    ///
    /// 每一次请求同时也是这一例「还在动」的一拍：看门狗读的静默窗口只认这个信号。
    /// 没有这一拍，删掉逐例的钟之后就没有任何东西能分开「慢题」与「挂住」——
    /// 而那是这一条判据存在的全部理由。
    fn counted(&self) {
        self.calls.fetch_add(1, Ordering::Relaxed);
        cog_core::progress::beat(&self.case_id);
    }
}

#[async_trait::async_trait]
impl LlmClient for CountingLlm {
    async fn chat_stream(
        &self,
        messages: &[Message],
        options: &ChatOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        self.counted();
        self.inner.chat_stream(messages, options).await
    }

    async fn complete_stream(
        &self,
        prompt: &str,
        options: &CompleteOptions,
    ) -> SFResult<AssistantMessageEventStream> {
        self.counted();
        self.inner.complete_stream(prompt, options).await
    }

    async fn chat(&self, messages: &[Message], options: &ChatOptions) -> SFResult<ChatResponse> {
        self.counted();
        self.inner.chat(messages, options).await
    }

    async fn health_check(&self) -> bool {
        // 健康检查不是「问模型」：它存在的理由就是在不打扰上游的前提下问一句「在不在」。
        self.inner.health_check().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::{CaseJudge, CaseSource, EnvProvider, Toolkit, Verdict};
    use crate::dataset::EvalCase;
    use crate::scaffold::{AgentOutput, Budget, CaseEnv, FinishReason, NoEnv, ToolSet};
    use async_trait::async_trait;
    use cog_core::{ChatOptions, ChatResponse, Message, SFResult};

    /// 只用来占位：这几条路径都不该碰到上游。
    struct NeverCalled;

    #[async_trait]
    impl LlmClient for NeverCalled {
        async fn chat_stream(
            &self,
            _m: &[Message],
            _o: &ChatOptions,
        ) -> SFResult<cog_core::AssistantMessageEventStream> {
            unreachable!()
        }
        async fn complete_stream(
            &self,
            _p: &str,
            _o: &cog_core::CompleteOptions,
        ) -> SFResult<cog_core::AssistantMessageEventStream> {
            unreachable!()
        }
        async fn chat(&self, _m: &[Message], _o: &ChatOptions) -> SFResult<ChatResponse> {
            unreachable!()
        }
        async fn health_check(&self) -> bool {
            false
        }
    }

    fn cases() -> Vec<EvalCase> {
        ["a", "b"]
            .iter()
            .map(|id| EvalCase {
                id: (*id).into(),
                name: (*id).into(),
                input: serde_json::json!(id),
                expected_output: Some(serde_json::json!("ok")),
                expected_tools: None,
                tags: vec![],
                metrics: vec![],
                metadata: Default::default(),
            })
            .collect()
    }

    struct MemorySource(Vec<EvalCase>);
    #[async_trait]
    impl CaseSource for MemorySource {
        fn cases(&self, _root: &std::path::Path) -> anyhow::Result<Vec<EvalCase>> {
            Ok(self.0.clone())
        }
    }

    struct OkEnv;
    #[async_trait]
    impl EnvProvider for OkEnv {
        async fn acquire(&self, _case: &EvalCase) -> anyhow::Result<Arc<dyn CaseEnv>> {
            Ok(Arc::new(NoEnv))
        }
    }

    /// 环境起不起来是另一条路径：这里的基准有一半起不来。
    struct HalfBrokenEnv;
    #[async_trait]
    impl EnvProvider for HalfBrokenEnv {
        async fn acquire(&self, case: &EvalCase) -> anyhow::Result<Arc<dyn CaseEnv>> {
            if case.id == "b" {
                anyhow::bail!("container image missing")
            }
            Ok(Arc::new(NoEnv))
        }
    }

    struct NoTools;
    impl Toolkit for NoTools {
        fn toolset(&self, _c: &EvalCase, _e: &Arc<dyn CaseEnv>) -> anyhow::Result<ToolSet> {
            Ok(ToolSet::empty())
        }
    }

    /// 判分器：答案等于 "ok" 才算过。它不认识外壳，只看交回来的东西。
    struct OkJudge;
    #[async_trait]
    impl CaseJudge for OkJudge {
        async fn judge(
            &self,
            _case: &EvalCase,
            _env: &Arc<dyn CaseEnv>,
            output: &AgentOutput,
        ) -> anyhow::Result<Verdict> {
            Ok(if output.final_answer == "ok" {
                Verdict::pass("matches")
            } else {
                Verdict::fail(format!("got `{}`", output.final_answer))
            })
        }
    }

    fn bench(name: &str, env: Arc<dyn EnvProvider>) -> Benchmark {
        bench_named(name, cases(), env)
    }

    fn bench_named(name: &str, cases: Vec<EvalCase>, env: Arc<dyn EnvProvider>) -> Benchmark {
        Benchmark {
            name: name.into(),
            metric: "pass@1".into(),
            cases: Arc::new(MemorySource(cases)),
            env,
            tools: Arc::new(NoTools),
            judge: Arc::new(OkJudge),
            budget: Budget::default(),
            column_ceiling: None,
        }
    }

    /// 全对的壳。
    struct AlwaysRight;
    #[async_trait]
    impl AgentScaffold for AlwaysRight {
        fn name(&self) -> &str {
            "always-right"
        }
        async fn solve(&self, _c: &EvalCase, _ctx: &SolveContext) -> anyhow::Result<AgentOutput> {
            Ok(AgentOutput {
                final_answer: "ok".into(),
                trace: vec![],
                tokens: Default::default(),
                finish: FinishReason::Answered,
            })
        }
    }

    /// 一半对的壳：这就是主表里 0.5 那种行。
    struct HalfRight;
    #[async_trait]
    impl AgentScaffold for HalfRight {
        fn name(&self) -> &str {
            "half-right"
        }
        async fn solve(&self, case: &EvalCase, _ctx: &SolveContext) -> anyhow::Result<AgentOutput> {
            Ok(AgentOutput {
                final_answer: if case.id == "a" { "ok" } else { "no" }.into(),
                trace: vec![],
                tokens: Default::default(),
                finish: FinishReason::Answered,
            })
        }
    }

    /// 一个永远不回来的壳：它模拟的是「挂在上游的一次不返回」，与「算得慢」在读数上同形。
    struct NeverReturns;
    #[async_trait]
    impl AgentScaffold for NeverReturns {
        fn name(&self) -> &str {
            "never-returns"
        }
        async fn solve(&self, _c: &EvalCase, _ctx: &SolveContext) -> anyhow::Result<AgentOutput> {
            std::future::pending::<()>().await;
            unreachable!("pending never yields")
        }
    }

    /// 报错的壳：它交不出答案，但**不许**被当成答错。
    struct Broken;
    #[async_trait]
    impl AgentScaffold for Broken {
        fn name(&self) -> &str {
            "broken"
        }
        async fn solve(&self, _c: &EvalCase, _ctx: &SolveContext) -> anyhow::Result<AgentOutput> {
            anyhow::bail!("upstream refused")
        }
    }

    /// 记下它收到的那份 case，供「外壳看不到答案」这条判据读。
    type Seen = Arc<std::sync::Mutex<Option<EvalCase>>>;

    struct RecordingScaffold(Seen);
    #[async_trait]
    impl AgentScaffold for RecordingScaffold {
        fn name(&self) -> &str {
            "recording"
        }
        async fn solve(&self, case: &EvalCase, _ctx: &SolveContext) -> anyhow::Result<AgentOutput> {
            *self.0.lock().unwrap() = Some(case.clone());
            Ok(AgentOutput {
                final_answer: "ok".into(),
                trace: vec![],
                tokens: Default::default(),
                finish: FinishReason::Answered,
            })
        }
    }

    /// 判分器看到的那一份，用它证明收窄只发生在外壳那一侧。
    struct RecordingJudge(Seen);
    #[async_trait]
    impl CaseJudge for RecordingJudge {
        async fn judge(
            &self,
            case: &EvalCase,
            _env: &Arc<dyn CaseEnv>,
            _output: &AgentOutput,
        ) -> anyhow::Result<Verdict> {
            *self.0.lock().unwrap() = Some(case.clone());
            Ok(Verdict::pass("recorded"))
        }
    }

    fn rig() -> Rig {
        Rig::new(
            Arc::new(NeverCalled),
            RunConfig {
                data_root: "/nonexistent".into(),
                seeds: vec![7, 8, 9],
                max_concurrency: Some(4),
                subset: None,
                checkpoint: None,
                admission: None,
                vision: false,
            },
        )
    }

    /// 命令行上的那一截要真的落到打上游的那一层，并且**当场可读**回来：
    /// 只把它存进配置、读数仍是默认 600，这一跑照旧会睡掉上游说的小时数。
    #[test]
    fn the_wait_cap_handed_to_the_rig_is_the_one_the_caller_side_uses() {
        assert_eq!(
            rig().backoff_reading().wait_cap_secs,
            Some(crate::backoff::DEFAULT_REFUSAL_WAIT_CAP.as_secs()),
            "a rig built without saying anything keeps the default bound"
        );
        assert_eq!(
            rig()
                .with_refusal_wait_cap(None)
                .backoff_reading()
                .wait_cap_secs,
            None,
            "`0` on the command line has to reach the caller side as «no bound»"
        );
        assert_eq!(
            rig()
                .with_refusal_wait_cap(Some(std::time::Duration::from_secs(90)))
                .backoff_reading()
                .wait_cap_secs,
            Some(90),
        );
    }

    /// 把一份存档写到临时文件里再读回来——跑表走的就是这条路。
    fn archived(text: &str) -> Arc<CaseSubset> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("subset.tsv");
        std::fs::write(&path, text).unwrap();
        Arc::new(CaseSubset::load(&path).unwrap())
    }

    fn rig_on(subset: Arc<CaseSubset>) -> Rig {
        Rig::new(
            Arc::new(NeverCalled),
            RunConfig {
                data_root: "/nonexistent".into(),
                seeds: vec![7],
                max_concurrency: Some(4),
                subset: Some(subset),
                checkpoint: None,
                admission: None,
                vision: false,
            },
        )
    }

    /// 带图的题在没有视觉骨干的那一臂里**不跑**：不进分母、不问模型，但要点名。
    ///
    /// 照跑会得到什么，2026-10-19 量过：模型看不见图，判词记的是「题面被摘掉了」，
    /// 而 base64 塞进题面又让每一步都重发它——七道题吃掉整张表 91.5% 的 token。
    #[tokio::test]
    async fn a_case_that_needs_vision_is_skipped_rather_than_answered_blind() {
        let mut with_image = cases();
        let mut image = with_image[0].clone();
        image.id = "img".into();
        image.name = "img".into();
        image
            .metadata
            .insert(crate::dataset::METADATA_HAS_IMAGE.into(), "true".into());
        with_image.push(image);

        let run = |vision: bool| {
            let cases = with_image.clone();
            async move {
                Rig::new(
                    Arc::new(NeverCalled),
                    RunConfig {
                        data_root: "/nonexistent".into(),
                        seeds: vec![0],
                        max_concurrency: Some(1),
                        subset: None,
                        checkpoint: None,
                        admission: None,
                        vision,
                    },
                )
                .with_scaffold(Arc::new(AlwaysRight))
                .run(&[bench_named("hle", cases, Arc::new(OkEnv))])
                .await
                .unwrap()
            }
        };

        let blind = run(false).await;
        let cell = blind.cell("always-right", "hle").unwrap();
        let seed = &cell.per_seed[0];
        assert_eq!(seed.skipped, 1, "带图的那一题被点名跳过");
        assert_eq!(seed.total, 2, "跳过的题不进分母");
        assert_eq!(seed.resolved, 2, "其余两题照跑");
        assert_eq!(seed.skipped_cases[0].0, "img");
        assert!(seed.skipped_cases[0].1.contains("cannot see images"));

        let seeing = run(true).await;
        let seed = &seeing.cell("always-right", "hle").unwrap().per_seed[0];
        assert_eq!(seed.skipped, 0, "看得见图就照跑");
        assert_eq!(seed.total, 3);
    }

    /// 子集跑的是子集：分母跟着子集走，不是基准的题数。
    #[tokio::test]
    async fn a_subset_run_scores_the_archived_cases_and_not_the_whole_benchmark() {
        let rig = rig_on(archived("hle\ta\n")).with_scaffold(Arc::new(HalfRight));
        let table = rig.run(&[bench("hle", Arc::new(OkEnv))]).await.unwrap();
        let cell = table.cell("half-right", "hle").unwrap();
        assert_eq!(cell.per_seed[0].total, 1, "分母＝存档里的题数");
        assert_eq!(cell.per_seed[0].resolved, 1, "只跑存档点名的 a");
        assert!(table.unreadable.is_empty(), "{:?}", table.unreadable);
    }

    /// 存档点名的题这一版数据里没有：那一列题数为 0，而**原因**要写在表里，
    /// 不能让读的人去追数据根与追存档之间猜。
    #[tokio::test]
    async fn a_subset_that_names_a_missing_case_says_so_instead_of_scoring_zero() {
        let rig = rig_on(archived("hle\tghost\n")).with_scaffold(Arc::new(AlwaysRight));
        let table = rig.run(&[bench("hle", Arc::new(OkEnv))]).await.unwrap();
        assert_eq!(
            table.cell("always-right", "hle").unwrap().per_seed[0].total,
            0
        );
        let (benchmark, why) = table.unreadable.first().expect("缺席要说出来");
        assert_eq!(benchmark, "hle");
        assert!(why.contains("ghost"), "{why}");
    }

    /// 存档没覆盖这个基准，是报错，不是「那就跑全量」。
    #[tokio::test]
    async fn a_benchmark_the_archive_does_not_cover_is_reported_not_run_in_full() {
        let rig = rig_on(archived("hle\ta\n")).with_scaffold(Arc::new(AlwaysRight));
        let table = rig
            .run(&[
                bench("hle", Arc::new(OkEnv)),
                bench("toolathlon", Arc::new(OkEnv)),
            ])
            .await
            .unwrap();
        let (benchmark, why) = table.unreadable.first().expect("缺席要说出来");
        assert_eq!(benchmark, "toolathlon");
        assert!(why.contains("hle"), "要点出存档里有什么：{why}");
        // 覆盖到的那个基准照常跑，不受影响。
        assert_eq!(
            table.cell("always-right", "hle").unwrap().per_seed[0].total,
            1
        );
    }

    #[tokio::test]
    async fn a_cell_is_three_seeds_and_reports_mean_plus_minus_std() {
        let rig = rig()
            .with_scaffold(Arc::new(AlwaysRight))
            .with_scaffold(Arc::new(HalfRight));
        let table = rig.run(&[bench("hle", Arc::new(OkEnv))]).await.unwrap();

        let right = table.cell("always-right", "hle").unwrap();
        assert_eq!(right.per_seed.len(), 3, "三个种子＝三次独立运行");
        assert_eq!(right.per_seed[0].seed, 7);
        assert_eq!(right.stat().mean, 1.0);
        assert_eq!(right.stat().std, 0.0);

        let half = table.cell("half-right", "hle").unwrap();
        assert_eq!(half.stat().mean, 0.5);
        // 三个种子都一样，标准差才是 0——不是因为只跑了一次。
        assert_eq!(half.stat().n, 3);
        assert_eq!(half.per_seed[0].failures.len(), 1);
        assert_eq!(half.per_seed[0].failures[0].0, "b");
        assert!(half.per_seed[0].failures[0].1.contains("got `no`"));

        let md = table.to_markdown();
        assert!(md.contains("| **always-right** | 100.0±0.0 |"), "{md}");
        assert!(md.contains("| **half-right** | 50.0±0.0 |"), "{md}");
        assert!(md.contains("100.0 |"), "平均列应当是 100.0：{md}");
    }

    #[tokio::test]
    async fn a_case_that_cannot_run_is_counted_as_missing_the_bar_and_stays_visible() {
        let rig = rig().with_scaffold(Arc::new(AlwaysRight));
        let table = rig
            .run(&[bench("swe", Arc::new(HalfBrokenEnv))])
            .await
            .unwrap();
        let cell = table.cell("always-right", "swe").unwrap();
        // 分母不缩水：起不来的那道题按没过算。
        assert_eq!(cell.per_seed[0].total, 2);
        assert_eq!(cell.per_seed[0].resolved, 1);
        assert_eq!(cell.per_seed[0].errored, 1);
        assert_eq!(cell.stat().mean, 0.5);
        assert!(cell.per_seed[0]
            .failures
            .iter()
            .any(|(_, d)| d.contains("container image missing")));
    }

    #[tokio::test]
    async fn a_scaffold_that_errors_is_errored_not_silently_wrong() {
        let rig = rig().with_scaffold(Arc::new(Broken));
        let table = rig.run(&[bench("hle", Arc::new(OkEnv))]).await.unwrap();
        let cell = table.cell("broken", "hle").unwrap();
        assert_eq!(cell.stat().mean, 0.0);
        assert_eq!(cell.errored(), 6, "两道题 × 三个种子都该记成出错");
        assert!(cell.per_seed[0].failures[0].1.contains("upstream refused"));
    }

    /// 一例停住是**一个可读的结局**，而且判它的是一条量出来的窗口，不是一个声明的秒数。
    ///
    /// 这一格在没有这次改动时的判据不同（旧代码按 `case_timeout` 掐），但两边都要求
    /// 同一件事：这一跑必须回来，并且那一例在 `errored` 里说得清自己是被谁判的。
    /// 现在说的是「多久没动、这份部署实测过的最长步间隔是多少」——两个数都来自读数，
    /// 所以读的人能复算它，而不是只能相信一个常数。
    ///
    /// 窗口在这里由测试钉住：`seed_gaps_for_tests` 铺 1000 个 1 秒间隔 ⇒ 最长步间隔 = 1s。
    /// 造得出窗口是这条判据的前提——没有它，`stall` 一律返回 `None`，一例永远不会被判，
    /// 那正是「量不到」与「停住」必须分开的那个区别。
    // 用真实时间：静默窗口读的是 `std::time::Instant`（`cog_core::progress` 里那一个），
    // 暂停时钟只动 tokio 的定时器，不动它。窗口铺成 50ms，看门狗一拍 1s，所以这一格
    // 大约一秒多判完，外层 5 秒的兜底仍然在。
    #[tokio::test]
    async fn a_case_that_stops_moving_is_an_error_naming_the_measured_window() {
        // 窗口由这条用例自己落：水库是进程级的，不先清掉的话，跑在前面的用例留下的
        // 极值会变成这里的界，这条判据就变成在等别人的数。
        let _serial = cog_core::progress::async_test_lock().await;
        cog_core::progress::reset_for_tests();
        cog_core::progress::seed_gaps_for_tests(
            std::time::Duration::from_millis(50),
            cog_core::progress::SAMPLE_FLOOR,
        );
        let rig = Rig::new(
            Arc::new(NeverCalled),
            RunConfig {
                data_root: "/nonexistent".into(),
                seeds: vec![7],
                max_concurrency: Some(4),
                subset: None,
                checkpoint: None,
                admission: None,
                vision: false,
            },
        )
        .with_scaffold(Arc::new(NeverReturns));
        // 这一例的 id 必须是这条用例独有的：拍子按 id 记，而同一二进制里别的
        // 用例跑的就是 `cases()` 里那两个 id。共用 id 时，那边每跑一步都替这一例
        // 记一拍——两边并行时这一例永远「还在动」，于是它等不到判停、整条用例
        // 耗在外层兜底上。红的不是判据，是两边共用了同一个名字。
        let mut stalled_case = cases()[0].clone();
        stalled_case.id = "stalled-only-case".into();
        let table = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            rig.run(&[bench_named("hle", vec![stalled_case], Arc::new(OkEnv))]),
        )
        .await
        .expect("the run must come back: a case with no bound keeps it running for ever")
        .unwrap();
        cog_core::progress::reset_for_tests();
        let cell = table.cell("never-returns", "hle").unwrap();
        assert_eq!(
            cell.errored(),
            1,
            "the case that stopped moving is an error, not a verdict"
        );
        assert_eq!(cell.stat().mean, 0.0, "it counts in the denominator");
        let detail = &cell.per_seed[0].failures[0].1;
        assert!(detail.contains("stopped moving"), "{detail}");
        // 判词要带上判据用的那个窗口。这里不认死种下的 50ms：水库是进程级的，
        // 同一二进制里别的用例每推进一拍就往里记一段真实间隔，界只跟它们取大
        // （见 `longest_gap`）。认死一个字面量时，判词完全正确也会红。
        let recorded = detail
            .split("between steps is ")
            .nth(1)
            .unwrap_or_else(|| panic!("判词里没带上量出来的窗口，读的人无法复算这次判定：{detail}"))
            .trim();
        assert!(
            recorded.ends_with('s') && recorded != "0s",
            "窗口读数应当是一个正的时长，而不是没有一个数：{recorded:?}"
        );
    }

    /// 一个环境永远起不来的基准：整列都是 0。
    struct DeadEnv;
    #[async_trait]
    impl EnvProvider for DeadEnv {
        async fn acquire(&self, _case: &EvalCase) -> anyhow::Result<Arc<dyn CaseEnv>> {
            anyhow::bail!("no runtime available")
        }
    }

    #[tokio::test]
    async fn the_average_is_over_columns_not_over_cases() {
        let rig = rig().with_scaffold(Arc::new(AlwaysRight));
        // 两列的题数**不一样**（2 与 1）：按题数加权算出来是 2/3，对等平均是 1/2。
        // 这两个数不同，所以这条断言能分辨表里那一列到底是哪一种。
        let table = rig
            .run(&[
                bench("hle", Arc::new(OkEnv)),
                bench_named("swe", cases()[..1].to_vec(), Arc::new(DeadEnv)),
            ])
            .await
            .unwrap();
        assert_eq!(table.cols, vec!["hle", "swe"]);
        assert_eq!(table.cell("always-right", "hle").unwrap().stat().mean, 1.0);
        assert_eq!(table.cell("always-right", "swe").unwrap().stat().mean, 0.0);
        let avg = table.average("always-right").unwrap();
        assert_eq!(avg.mean, 0.5, "对等平均：两列各算一份，不按题数加权");
        assert_eq!(avg.n, 2);
    }

    #[test]
    fn a_single_seed_is_not_reported_as_a_steady_cell() {
        let stat = CellStat::of(&[0.5]);
        assert_eq!(stat.n, 1);
        assert_eq!(stat.cell_text(3), "50.0±0.0 (n=1)");
        assert_eq!(CellStat::of(&[0.5, 0.6, 0.7]).cell_text(3), "60.0±10.0");
        assert_eq!(CellStat::of(&[]).cell_text(3), "—");
    }

    fn python_tool() -> cog_core::Tool {
        cog_core::Tool {
            name: "python".into(),
            description: "an interpreter".into(),
            parameters: serde_json::json!({"type": "object"}),
            implementation: cog_core::ToolImplementation::Native(Arc::new(|args| {
                Box::pin(async move { Ok(args) })
            })),
        }
    }

    /// 工具面为空（无工具臂）但仍供得出外壳的动作空间：记下它被问到要哪几件。
    struct ActionToolkit(std::sync::Mutex<Vec<String>>);
    impl Toolkit for ActionToolkit {
        fn toolset(&self, _c: &EvalCase, _e: &Arc<dyn CaseEnv>) -> anyhow::Result<ToolSet> {
            // 无工具臂：基准外部工具面是空的。
            Ok(ToolSet::empty())
        }
        fn action_tools(
            &self,
            _c: &EvalCase,
            _e: &Arc<dyn CaseEnv>,
            wanted: &[&str],
        ) -> anyhow::Result<ToolSet> {
            *self.0.lock().unwrap() = wanted.iter().map(|s| (*s).to_string()).collect();
            ToolSet::new(vec![python_tool()])
        }
    }

    /// 记下它这一步看到的工具名，并声明一个动作空间。
    struct SeesTools(std::sync::Mutex<Vec<String>>);
    #[async_trait]
    impl AgentScaffold for SeesTools {
        fn name(&self) -> &str {
            "sees-tools"
        }
        fn action_space(&self) -> &'static [&'static str] {
            &["python", "bash"]
        }
        async fn solve(&self, _c: &EvalCase, ctx: &SolveContext) -> anyhow::Result<AgentOutput> {
            *self.0.lock().unwrap() = ctx
                .tools
                .definitions()
                .iter()
                .map(|d| d.name.clone())
                .collect();
            Ok(AgentOutput {
                final_answer: "ok".into(),
                trace: vec![],
                tokens: Default::default(),
                finish: FinishReason::Answered,
            })
        }
    }

    /// 动作空间由外壳声明、按名向 toolkit 要，且**不随工具面被消融**：基准工具面为空
    /// （无工具臂）时，外壳仍拿得到自己的动作空间。
    #[tokio::test]
    async fn the_action_space_is_unioned_in_and_survives_an_empty_tool_face() {
        let toolkit = Arc::new(ActionToolkit(std::sync::Mutex::new(Vec::new())));
        let seen = Arc::new(SeesTools(std::sync::Mutex::new(Vec::new())));
        let mut b = bench("hle", Arc::new(OkEnv));
        b.tools = toolkit.clone();

        let table = rig().with_scaffold(seen.clone()).run(&[b]).await.unwrap();

        // 面空了也要并进动作空间：外壳这一步看得到它的解释器。
        assert_eq!(*seen.0.lock().unwrap(), vec!["python".to_string()]);
        // 问的是**外壳声明的名字**，不是判分器或工具自己猜的。
        assert_eq!(
            *toolkit.0.lock().unwrap(),
            vec!["python".to_string(), "bash".to_string()]
        );
        assert_eq!(table.cell("sees-tools", "hle").unwrap().stat().mean, 1.0);
    }

    /// 同名、但一被叫到就报错的壳。它顶上「同一个外壳」的名字，用来证明第二遍**没有**
    /// 再叫它——叫了的话那一题就成了一笔出错，而不是接回来的那一笔。
    struct SameNameButBroken;
    #[async_trait]
    impl AgentScaffold for SameNameButBroken {
        fn name(&self) -> &str {
            "always-right"
        }
        async fn solve(&self, _c: &EvalCase, _ctx: &SolveContext) -> anyhow::Result<AgentOutput> {
            anyhow::bail!("this case should have come back from the checkpoint, not been re-run")
        }
    }

    fn rig_checkpointed(cp: Checkpoint) -> Rig {
        Rig::new(
            Arc::new(NeverCalled),
            RunConfig {
                data_root: "/nonexistent".into(),
                seeds: vec![7],
                max_concurrency: Some(4),
                subset: None,
                checkpoint: Some(cp),
                admission: None,
                vision: false,
            },
        )
    }

    /// 判据是**材料**，`run_id` 只是它的摘要戳。所以这里的材料整份从 `run_id` 派生：
    /// 测试里说「换了一次实验」，指的就是身份本身变了（骨干那一行）。
    fn checkpoint_at(path: &std::path::Path, run_id: &str) -> Checkpoint {
        Checkpoint {
            path: path.to_path_buf(),
            run_id: run_id.into(),
            material: format!("backbone\t{run_id}\n"),
        }
    }

    /// 同一份实验、换了一版软件：只有 `software` 那一行不同（连摘要也跟着不同）。
    fn checkpoint_at_rev(path: &std::path::Path, software: &str) -> Checkpoint {
        let material = format!("backbone\tmodel@1\nsoftware\t{software}\n");
        Checkpoint {
            path: path.to_path_buf(),
            run_id: format!("rev-{software}"),
            material,
        }
    }

    /// 一个环境要起一会儿，起的时候记下这一刻有几个例占着机器。
    ///
    /// 量的是「同时开着几个」：这是这一列的上界唯一看得见的形状。环境在 `acquire` 里
    /// 记账、在 `teardown` 里销账，而票比这两头都活得久——所以数出来的峰值绝不会超过真正
    /// 放行的票数。
    struct CountingEnv {
        live: Arc<std::sync::Mutex<usize>>,
        peak: Arc<std::sync::Mutex<usize>>,
    }

    impl CountingEnv {
        fn new() -> Self {
            Self {
                live: Arc::new(std::sync::Mutex::new(0)),
                peak: Arc::new(std::sync::Mutex::new(0)),
            }
        }

        fn peak(&self) -> usize {
            *self.peak.lock().unwrap()
        }
    }

    #[async_trait]
    impl EnvProvider for CountingEnv {
        async fn acquire(&self, _case: &EvalCase) -> anyhow::Result<Arc<dyn CaseEnv>> {
            {
                let mut live = self.live.lock().unwrap();
                *live += 1;
                let mut peak = self.peak.lock().unwrap();
                *peak = (*peak).max(*live);
            }
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            Ok(Arc::new(HeldEnv {
                live: self.live.clone(),
            }))
        }
    }

    struct HeldEnv {
        live: Arc<std::sync::Mutex<usize>>,
    }

    #[async_trait]
    impl CaseEnv for HeldEnv {
        fn id(&self) -> &str {
            "held"
        }
        fn executor(&self) -> Option<Arc<dyn cog_core::ToolExecutor>> {
            None
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        async fn teardown(&self) {
            let mut live = self.live.lock().unwrap();
            *live = live.saturating_sub(1);
        }
    }

    fn gated_rig(slot: Option<usize>, admission: Option<Arc<crate::admission::Admission>>) -> Rig {
        Rig::new(
            Arc::new(NeverCalled),
            RunConfig {
                data_root: "/nonexistent".into(),
                seeds: vec![0],
                max_concurrency: slot,
                subset: None,
                checkpoint: None,
                admission,
                vision: false,
            },
        )
        .with_scaffold(Arc::new(AlwaysRight))
    }

    fn column_of(ceiling: Option<usize>, env: Arc<CountingEnv>) -> Benchmark {
        let mut b = bench("toolathlon", env);
        b.column_ceiling = ceiling;
        b
    }

    /// 一列的隔离上界是**取小的那一半**：闸门开着、界是 4，但这一列自己只许同时跑一个，
    /// 那就只能跑一个。
    ///
    /// 反证是同一条判据的另一半：同一份环境、同一个题数，**不给闸门**时两个例是同时在跑
    /// 的。没有这条对照，上面那条「峰值是 1」也可能只是这两个例本来就没重叠——量具自己
    /// 不动，量出来的数没有意义。
    #[tokio::test]
    async fn a_column_ceiling_holds_even_when_the_gate_would_admit_more() {
        let env = Arc::new(CountingEnv::new());
        let dir = tempfile::tempdir().unwrap();
        let gate = crate::admission::open(&crate::admission::AdmissionConfig {
            dir: dir.path().to_path_buf(),
            // 两界都是 4：闸门这一刻就是 4 个名额，拦人的只可能是这一列自己的上界。
            floor_unmeasured: 4,
            ceiling_unmeasured: 4,
            window: std::time::Duration::from_secs(3600),
        })
        .unwrap();
        let table = gated_rig(Some(4), Some(gate.clone()))
            .run(&[column_of(Some(1), env.clone())])
            .await
            .unwrap();
        assert_eq!(env.peak(), 1, "这一列自己共享一个 postgres，只许一个在跑");
        assert_eq!(
            table
                .cell("always-right", "toolathlon")
                .unwrap()
                .stat()
                .mean,
            1.0
        );
        let reading = table.gate.expect("报表要带上闸门那一刻的读数");
        assert!(reading.blocked >= 1, "被挡住的例必须记下来：{reading:?}");

        let env = Arc::new(CountingEnv::new());
        gated_rig(Some(4), None)
            .run(&[column_of(None, env.clone())])
            .await
            .unwrap();
        assert_eq!(env.peak(), 2, "没有这一列的上界时，两题是同时在跑的");
    }

    /// 静态名额是取小的另一项：闸门这一刻许 4 个，但这一次跑自己只给一个名额，那就只能
    /// 跑一个。少了这条，闸门在场就等于把静态名额静默作废。
    #[tokio::test]
    async fn a_static_slot_smaller_than_the_gate_bounds_the_run() {
        let env = Arc::new(CountingEnv::new());
        let dir = tempfile::tempdir().unwrap();
        let gate = crate::admission::open(&crate::admission::AdmissionConfig {
            dir: dir.path().to_path_buf(),
            floor_unmeasured: 4,
            ceiling_unmeasured: 4,
            window: std::time::Duration::from_secs(3600),
        })
        .unwrap();
        let table = gated_rig(Some(1), Some(gate))
            .run(&[column_of(None, env.clone())])
            .await
            .unwrap();
        assert_eq!(env.peak(), 1, "静态名额是 1，两题就不可能同时在跑");
        // 三个因子都随表出：这一列没有自己的上界，闸门与名额各是几都要看得见。
        assert_eq!(
            table.column_ceilings,
            vec![("toolathlon".to_string(), None)]
        );
        let reading = table.gate.expect("报表要带上闸门那一刻的读数");
        assert_eq!(
            reading.bound, 4,
            "闸门这一刻放行 4 个，被名额压住的是这一次跑自己"
        );
    }

    /// 两个界一个都不给＝这次跑失败，而且要在动任何环境之前就说。
    #[tokio::test]
    async fn a_run_with_neither_a_slot_nor_a_gate_is_refused() {
        let err = gated_rig(None, None)
            .run(&[column_of(None, Arc::new(CountingEnv::new()))])
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("no concurrency bound"), "{err}");
        assert!(err.contains("static slot"), "{err}");
    }

    /// 名额 0 与「没有名额」是两件事：前者是停下来的跑次顶着界的名字，照样要拒。
    #[tokio::test]
    async fn a_zero_static_slot_is_refused_rather_than_read_as_no_slot() {
        let err = gated_rig(Some(0), None)
            .run(&[column_of(None, Arc::new(CountingEnv::new()))])
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("admits nothing"), "{err}");
    }

    /// 接回来的那半不重跑：同一份检查点跑第二遍，交给外壳的题数必须是零。
    #[tokio::test]
    async fn a_resumed_run_does_not_re_run_the_cases_it_already_has() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.cases.jsonl");

        let first = rig_checkpointed(checkpoint_at(&path, "run-1"))
            .with_scaffold(Arc::new(AlwaysRight))
            .run(&[bench("hle", Arc::new(OkEnv))])
            .await
            .unwrap();
        assert_eq!(first.cell("always-right", "hle").unwrap().stat().mean, 1.0);
        assert_eq!(first.cell("always-right", "hle").unwrap().errored(), 0);

        // 第二遍换个壳：名字一样，行为是「被叫到就炸」。这一遍的读数只能来自检查点。
        let second = rig_checkpointed(checkpoint_at(&path, "run-1"))
            .with_scaffold(Arc::new(SameNameButBroken))
            .run(&[bench("hle", Arc::new(OkEnv))])
            .await
            .unwrap();
        let cell = second.cell("always-right", "hle").unwrap();
        assert_eq!(cell.errored(), 0, "出错就说明它被重跑了，不是接回来的");
        assert_eq!(cell.stat().mean, 1.0, "接回来的判词还是原来那条");
        assert_eq!(cell.per_seed[0].total, 2, "分母仍是这一列的全部题");
        assert_eq!(
            cell.resumed(),
            2,
            "这一格两题都是从盘上接回来的，表上要看得见"
        );
    }

    /// 换了一版软件（一次部署）**不**让已经判过的例作废：接着跑，不重来。
    ///
    /// 这一条守的是一件现场连续发生过半个月的事：臂判到 33/198 之后每一次滚动都把它从
    /// 第一例重来，于是它永远画不出第二行——而「按身份拒接」在纸面上是一条保护（别把两次
    /// 实验并成一张表），在天天部署的环境里就变成「一次也接不上」。身份里换的是软件版本，
    /// 不是判词的含义：别的行一行不动时，接。
    #[tokio::test]
    async fn a_new_software_revision_resumes_the_cases_an_older_one_judged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.cases.jsonl");

        rig_checkpointed(checkpoint_at_rev(&path, "rev-a"))
            .with_scaffold(Arc::new(AlwaysRight))
            .run(&[bench("hle", Arc::new(OkEnv))])
            .await
            .unwrap();

        // 第二遍换一版软件，外壳「一叫到就炸」：读数只能来自检查点。
        let second = rig_checkpointed(checkpoint_at_rev(&path, "rev-b"))
            .with_scaffold(Arc::new(SameNameButBroken))
            .run(&[bench("hle", Arc::new(OkEnv))])
            .await
            .unwrap();
        let cell = second.cell("always-right", "hle").unwrap();
        assert_eq!(cell.errored(), 0, "出错就说明它把旧例重跑了");
        assert_eq!(cell.resumed(), 2, "两题都该从盘上接着来");

        // 表上要能说出这一格是几版软件的例拼的。
        assert_eq!(
            second.checkpoint_provenance,
            vec![("rev-a".to_string(), 2)],
            "旧例的来源戳是判它们的那一版"
        );
    }

    /// 换版本后**新记的**例带自己的那一版戳，旧行不被改写。
    #[test]
    fn a_case_written_after_a_revision_change_carries_its_own_revision() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.cases.jsonl");
        let case = |id: &str| CheckpointLine::Case {
            benchmark: "hle".into(),
            scaffold: "always-right".into(),
            seed: 0,
            case_id: id.into(),
            verdict: Verdict::pass("ok"),
            errored: false,
            tokens: 0,
            steps: 0,
            requests: None,
            software: None,
        };

        let first = CheckpointLog::open(&checkpoint_at_rev(&path, "rev-a")).unwrap();
        first.record(&case("a")).unwrap();
        drop(first);

        let second = CheckpointLog::open(&checkpoint_at_rev(&path, "rev-b")).unwrap();
        assert!(second.get("hle", "always-right", 0, "a").is_some());
        second.record(&case("b")).unwrap();
        assert_eq!(
            second.provenance(),
            vec![("rev-a".to_string(), 1), ("rev-b".to_string(), 1)],
            "两行各带自己那一版"
        );
        drop(second);

        let stamps: Vec<(String, Option<String>)> = std::fs::read_to_string(&path)
            .unwrap()
            .lines()
            .filter_map(
                |line| match serde_json::from_str::<CheckpointLine>(line).ok()? {
                    CheckpointLine::Case {
                        case_id, software, ..
                    } => Some((case_id, software)),
                    CheckpointLine::Header { .. } => None,
                },
            )
            .collect();
        assert_eq!(
            stamps,
            vec![
                ("a".to_string(), Some("rev-a".to_string())),
                ("b".to_string(), Some("rev-b".to_string())),
            ],
            "旧行不被改写，新行带这一版"
        );
    }

    /// 表头属于另一次实验、却一条例都没承载：按旧身份归档，这一次从表头重新开始。
    ///
    /// 软件身份每换一次镜像就变一次，所以这条拒绝在无人值守的续跑里会一直撞下去，
    /// 一次也落不了地——而它守的是「两份实验的例别混进一张表」，一条例都没有的记录
    /// 里没有可混的东西。归档名带旧身份，事后仍能说出挪走的是哪一次。
    #[tokio::test]
    async fn a_header_only_checkpoint_from_another_run_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.cases.jsonl");
        let mut text = serde_json::to_string(&CheckpointLine::Header {
            run_id: "run-old".into(),
            material: None,
        })
        .unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();

        let log = CheckpointLog::open(&checkpoint_at(&path, "run-new")).unwrap();
        drop(log);

        let fresh = std::fs::read_to_string(&path).unwrap();
        let first: CheckpointLine = serde_json::from_str(fresh.lines().next().unwrap()).unwrap();
        assert!(
            matches!(first, CheckpointLine::Header { ref run_id, .. } if run_id == "run-new"),
            "这一份记录从这次实验的表头重新开始，不是接上一次的：{fresh}"
        );

        let archived: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".pre-run-old-"))
            .collect();
        assert_eq!(
            archived.len(),
            1,
            "旧记录按它自己的身份归档，一份也不多：{archived:?}"
        );
    }

    /// 另一份实验的检查点**拒绝**接，不是从头再来：两次实验的例装进同一份记录，
    /// 表上完全看不出来，而它的读数会被当成一次完整实验读。
    #[tokio::test]
    async fn a_checkpoint_from_another_run_is_refused_rather_than_merged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.cases.jsonl");

        rig_checkpointed(checkpoint_at(&path, "run-1"))
            .with_scaffold(Arc::new(AlwaysRight))
            .run(&[bench("hle", Arc::new(OkEnv))])
            .await
            .unwrap();

        let err = rig_checkpointed(checkpoint_at(&path, "run-2"))
            .with_scaffold(Arc::new(AlwaysRight))
            .run(&[bench("hle", Arc::new(OkEnv))])
            .await
            .unwrap_err();
        let text = err.to_string();
        assert!(text.contains("different run"), "{text}");
        assert!(text.contains("run-1") && text.contains("run-2"), "{text}");
    }

    /// 落进检查点的只有**判分器给出判词**的那些：「起不来环境」是这一格之外的原因，
    /// 写进去了，续跑就会把一次上游抖动当成这一行的分数。
    #[tokio::test]
    async fn a_case_that_errored_is_left_out_of_the_checkpoint() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.cases.jsonl");

        let table = rig_checkpointed(checkpoint_at(&path, "run-1"))
            .with_scaffold(Arc::new(AlwaysRight))
            .run(&[bench("hle", Arc::new(HalfBrokenEnv))])
            .await
            .unwrap();
        assert_eq!(table.cell("always-right", "hle").unwrap().errored(), 1);

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "头一行 ＋ 只有跑成的那一题：{text}");
        assert!(lines[0].contains("header"), "{text}");
        assert!(lines[1].contains("\"case_id\":\"a\""), "{text}");
    }

    /// 只回答的占位上游：只用来数「问了几次」，不提供任何有内容的东西。
    struct Answering;

    #[async_trait]
    impl LlmClient for Answering {
        async fn chat_stream(
            &self,
            _m: &[Message],
            _o: &ChatOptions,
        ) -> SFResult<cog_core::AssistantMessageEventStream> {
            unimplemented!("this fixture is only called through `chat`")
        }
        async fn complete_stream(
            &self,
            _p: &str,
            _o: &cog_core::CompleteOptions,
        ) -> SFResult<cog_core::AssistantMessageEventStream> {
            unimplemented!("this fixture is only called through `chat`")
        }
        async fn chat(&self, _m: &[Message], _o: &ChatOptions) -> SFResult<ChatResponse> {
            Ok(ChatResponse::default())
        }
        async fn health_check(&self) -> bool {
            true
        }
    }

    /// 每一例问两次模型的壳。
    struct AsksTwice;

    #[async_trait]
    impl AgentScaffold for AsksTwice {
        fn name(&self) -> &str {
            "asks-twice"
        }
        async fn solve(&self, _c: &EvalCase, ctx: &SolveContext) -> anyhow::Result<AgentOutput> {
            for _ in 0..2 {
                ctx.llm.chat(&[], &ChatOptions::default()).await?;
            }
            Ok(AgentOutput {
                final_answer: "ok".into(),
                trace: vec![],
                tokens: Default::default(),
                finish: FinishReason::Answered,
            })
        }
    }

    /// 零令牌解释不了自己：这一例到底问没问过模型，得有一条直接读数。
    /// 记的是这一例**自己**的请求数，不是整跑的差值——同一列的例子并发跑，
    /// 差值会把邻例的请求算进来。
    #[tokio::test]
    async fn a_case_records_how_many_times_it_asked_the_model() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.cases.jsonl");
        let rig = Rig::new(
            Arc::new(Answering),
            RunConfig {
                data_root: "/nonexistent".into(),
                seeds: vec![7],
                max_concurrency: Some(4),
                subset: None,
                checkpoint: Some(checkpoint_at(&path, "run-1")),
                admission: None,
                vision: false,
            },
        );
        rig.with_scaffold(Arc::new(AsksTwice))
            .run(&[bench("hle", Arc::new(OkEnv))])
            .await
            .unwrap();

        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "头一行 ＋ 两题：{text}");
        for line in &lines[1..] {
            let parsed: CheckpointLine = serde_json::from_str(line).unwrap();
            match parsed {
                CheckpointLine::Case { requests, .. } => {
                    assert_eq!(requests, Some(2), "这一例问过两次，检查点要记下来：{line}")
                }
                _ => panic!("expected a case line, got {line}"),
            }
        }
    }

    /// 旧格式记录被认下之后，**下一次**换了骨干照样拒接：认下不能变成永久放行。
    ///
    /// 认下那一刻要把材料记到旁注里。不记的话，这份记录从此永远走「没有可比的材料 ⇒ 认」，
    /// 于是它再也不拒绝任何重跑——包括换骨干、换裁判、换子集的那种，而那正是
    /// 「两次实验的例别混进一张表」要防的事。
    #[tokio::test]
    async fn a_legacy_checkpoint_is_strict_again_once_it_has_been_adopted() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.cases.jsonl");
        let mut text = serde_json::to_string(&CheckpointLine::Header {
            run_id: "run-old".into(),
            material: None,
        })
        .unwrap();
        text.push('\n');
        text.push_str(
            &serde_json::to_string(&CheckpointLine::Case {
                benchmark: "hle".into(),
                scaffold: "always-right".into(),
                seed: 7,
                case_id: "a".into(),
                verdict: Verdict::pass("ok"),
                errored: false,
                tokens: 0,
                steps: 0,
                requests: None,
                software: None,
            })
            .unwrap(),
        );
        text.push('\n');
        std::fs::write(&path, text).unwrap();

        // 第一次：旧格式、承载着例 ⇒ 认下，并把材料记进旁注。
        let log = CheckpointLog::open(&checkpoint_at(&path, "run-1")).unwrap();
        assert!(log.get("hle", "always-right", 7, "a").is_some());
        drop(log);
        assert!(
            basis_path(&path).exists(),
            "认下之后要留下旁注，否则下一次又只能靠「没有可比的材料」放行"
        );

        // 第二次：换了骨干。旁注在，判据重新生效 ⇒ 拒接。
        let err = CheckpointLog::open(&checkpoint_at(&path, "run-2"))
            .err()
            .expect("换了骨干就该拒接");
        assert!(err.to_string().contains("different run"), "{err}");
    }

    /// 旧记录里没有这一格：读回来是「当时没量」，不是「问了零次」。
    #[tokio::test]
    async fn a_record_from_before_the_request_count_reads_as_unmeasured_not_zero() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.cases.jsonl");
        // 头也是旧形状：没有 `material`。这一格同时还守着「旧格式、承载着例 ⇒ 认下」。
        let mut text = serde_json::to_string(&CheckpointLine::Header {
            run_id: "run-1".into(),
            material: None,
        })
        .unwrap();
        text.push('\n');
        // 这一行是按旧形状手写的：没有 `requests` 字段。
        text.push_str(
            "{\"kind\":\"case\",\"benchmark\":\"hle\",\"scaffold\":\"always-right\",\
             \"seed\":7,\"case_id\":\"a\",\"verdict\":{\"resolved\":true,\"detail\":\"ok\"},\
             \"errored\":false,\"tokens\":0,\"steps\":0}",
        );
        text.push('\n');
        std::fs::write(&path, text).unwrap();

        let log = CheckpointLog::open(&checkpoint_at(&path, "run-1")).unwrap();
        let prior = log.get("hle", "always-right", 7, "a").unwrap();
        assert_eq!(
            prior.requests, None,
            "旧记录没量过请求数，不能读成量到了 0 次"
        );
    }

    /// 崩在追加中途留下的半行：丢掉它、接着用，不是把整份记录作废。
    #[tokio::test]
    async fn a_checkpoint_cut_off_mid_line_loses_only_that_case() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.cases.jsonl");
        let mut text = serde_json::to_string(&CheckpointLine::Header {
            run_id: "run-1".into(),
            material: Some("backbone\trun-1\n".into()),
        })
        .unwrap();
        text.push('\n');
        text.push_str(
            &serde_json::to_string(&CheckpointLine::Case {
                benchmark: "hle".into(),
                scaffold: "always-right".into(),
                seed: 7,
                case_id: "a".into(),
                verdict: Verdict::pass("ok"),
                errored: false,
                tokens: 0,
                steps: 0,
                requests: None,
                software: None,
            })
            .unwrap(),
        );
        text.push('\n');
        // 崩在给 b 追加这一行的中途：写到 case_id 就断了。
        text.push_str(
            "{\"kind\":\"case\",\"benchmark\":\"hle\",\"scaffold\":\"always-right\",\
             \"seed\":7,\"case_id\":\"b\",\"verdict\":{\"resolved\":true,\"det",
        );
        std::fs::write(&path, text).unwrap();

        // 一题从检查点接回来，另一题真跑；被截断的那半行不再留在文件里。
        let table = rig_checkpointed(checkpoint_at(&path, "run-1"))
            .with_scaffold(Arc::new(AlwaysRight))
            .run(&[bench("hle", Arc::new(OkEnv))])
            .await
            .unwrap();
        assert_eq!(table.cell("always-right", "hle").unwrap().stat().mean, 1.0);

        let after = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = after.lines().collect();
        assert_eq!(lines.len(), 3, "头一行 ＋ 两题，半行不留：{after}");
        for line in &lines {
            serde_json::from_str::<CheckpointLine>(line).expect("每一行都该读得回来");
        }
        assert!(lines[1].contains("\"case_id\":\"a\""), "{after}");
        assert!(
            lines[2].contains("\"case_id\":\"b\""),
            "被截断的那题要重跑，不是当成接回来了：{after}"
        );
    }

    /// 交到外壳手上的那份 case 里没有答案键：`expected_output` 与评测台起环境/判分用的
    /// 旋钮都不在，题面还在。判分器读的仍是**原来那一份**——收窄的是外壳的输入，
    /// 不是判分的依据。
    #[tokio::test]
    async fn the_shell_is_handed_the_case_without_the_answer_key() {
        let shell_saw: Seen = Arc::new(std::sync::Mutex::new(None));
        let judge_saw: Seen = Arc::new(std::sync::Mutex::new(None));

        let mut case = cases().remove(0);
        case.metadata
            .insert("fail_to_pass".into(), "tests::the_answer".into());

        let b = Benchmark {
            name: "hle".into(),
            metric: "pass@1".into(),
            cases: Arc::new(MemorySource(vec![case])),
            env: Arc::new(OkEnv),
            tools: Arc::new(NoTools),
            judge: Arc::new(RecordingJudge(judge_saw.clone())),
            budget: Budget::default(),
            column_ceiling: None,
        };

        rig()
            .with_scaffold(Arc::new(RecordingScaffold(shell_saw.clone())))
            .run(&[b])
            .await
            .unwrap();

        let handed = shell_saw.lock().unwrap().clone().expect("外壳被叫过");
        assert!(handed.expected_output.is_none(), "答案键不许到外壳手上");
        assert!(handed.expected_tools.is_none(), "期望工具也不许");
        assert!(handed.metadata.is_empty(), "评测台的旋钮不许到外壳手上");
        assert_eq!(handed.input, serde_json::json!("a"), "题面还是题面");
        assert_eq!(handed.id, "a", "身份还在：外壳要按它记 trace");

        let judged = judge_saw.lock().unwrap().clone().expect("判分被叫过");
        assert!(judged.expected_output.is_some(), "判分仍读得到答案键");
        assert!(
            judged.metadata.contains_key("fail_to_pass"),
            "判分仍读得到评测台的旋钮"
        );
    }
}
