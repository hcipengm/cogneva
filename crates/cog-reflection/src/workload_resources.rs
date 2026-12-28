//! principle: feedback_a_source_shape_gate_is_a_false_green_for_behaviour
//!
//! 资源实测只作观测与放置/准入读数；节点 `allocatable`（经 kubelet QoS 预留）
//! 是唯一物理硬界。容器不写 requests/limits，`/dev/shm` 不写 sizeLimit。旧对象上
//! 遗留的容器资源声明由本回路的 patch 以 `null` 清掉，之后不再维护。
//!
//! - **测量入口**：metrics-server 的 `/apis/metrics.k8s.io/v1beta1/pods`；每个 Pod
//!   的 `containers[].usage` 给容器级 CPU 与内存。读不到时诚实报「量不到」，不猜。
//! - **窗口**：7 天滚动样本落在数据卷上的一个 JSON 文件里，Pod 重启不丢。
//! - **读数**：窗口保存实测样本与样本计数，供放置求解器读取；对象上的容器资源
//!   声明写回路径与 HPA 固定上下界路径都已删除。
//! - **副本律**：拓扑/队列副本读数保留；最终副本数与节点绑定由分层放置求解器
//!   按实测需求导出。

/// 节点上标着「这台属于哪个站点」的那一格标签。
///
/// 站点数、副本地板、资源分派几处读数都按它分组：各处各拼一遍时，改一处不会让
/// 另一处红，而读到的会是一族空向量——「没有站点标签」与「标签名拼错了」同形。
/// 名字里不带 LABEL：这是**节点的标签键**（`cogneva.site`），与指标上那一格叫
/// `site` 的标签不是同一个词。
pub const NODE_SITE_KEY: &str = "cogneva.site";

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use cog_core::observability::{DimensionSpec, Observable, RawMetric, TraceFragment};
use cog_core::{SFResult, ShutdownSignal};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tracing::{debug, info, warn};

/// 这个容器到目前为止被求值过多少拍。
///
/// 值不变是合法结果；读者要能把「这一拍算过」与「回路早停了」分清。计数只在
/// 每次真的求值时加，不在发布时加。
pub const EVALUATIONS_METRIC: &str = "cogneva_workload_resources_evaluations_total";

/// 窗口里这个容器有多少个样本。样本数为 0 时这一族读数只说明没在量。
pub const SAMPLES_METRIC: &str = "cogneva_workload_resources_samples";

/// 工作负载名。
pub const WORKLOAD_LABEL: &str = "workload";

/// 容器名。
pub const CONTAINER_LABEL: &str = "container";

/// 这个值是怎么来的：`derived`（实测窗口给了读数）或 `seed`（窗口还没够）。
pub const SOURCE_LABEL: &str = crate::LABEL_SOURCE;

/// 读数来自实测。
pub const SOURCE_DERIVED: &str = "derived";

/// 测量还没成立，当前生效的是种子。
pub const SOURCE_SEED: &str = "seed";

/// 启动失败预算相对实测启动时长的余量，百分比。
// cap: fixed — 余量是这条律与卷容量回路共用的一个协议数，不是某次测量的结果；两处各写一份才会有两条说法。
// keep: 删掉这个界：启动预算会贴着实测最长启动，采样的一次抖动就会让探针预算随峰值上下改。
const HEADROOM_PERCENT: u64 = 120;

/// 滚动窗口的长度：7 天。
///
/// 窗口不是采样节拍，是「多旧的用量还算数」。7 天盖住一个完整的周周期
/// （批量任务、备份、人工活动），又不至于让一次已修掉的旧尖峰永远决定今天
/// 的请求。
// cap: fixed — 一周是这条窗口的协议值：盖住一个完整周周期，又不让旧尖峰过冬。
// keep: 删掉这个界：已经修掉的旧尖峰还留在窗口里，继续决定今天的请求；缩短窗口则一个完整周周期都盖不住。
const WINDOW_SECS: u64 = 7 * 24 * 60 * 60;

/// 默认采样节拍（秒）。
// cap: fixed — 五分钟一拍是这份部署的采样约定；再密只是重复读同一段窗口。
// keep: 删掉这个界：没有环境变量时这条回路没有节拍，根本不会跑。
const DEFAULT_INTERVAL_SECS: u64 = 300;

/// 节拍下限（秒）。再密就只是在重复读同一段窗口里的数。
// cap: fixed — 一分钟是这条回路允许的最密拍子，防止部署方把它配成忙等。
// keep: 删掉这个界：部署方可以把它配成每秒一拍，重复读同一段窗口，变成忙等。
const MIN_INTERVAL_SECS: u64 = 60;

/// 窗口文件的落点，相对于 `COGNEVA_DATA_DIR`。
const WINDOW_FILE: &str = "workload-resources/window.json";

/// 窗口文件的覆盖点，测试与宿主安装用。
const WINDOW_PATH_ENV: &str = "COGNEVA_WORKLOAD_RESOURCES_WINDOW";

/// 节拍的覆盖点。
const INTERVAL_ENV: &str = "COGNEVA_WORKLOAD_RESOURCES_INTERVAL_SECS";

/// 本回路在 `cogneva_loop_tick_age_seconds{loop=...}` 里的名字。
pub const LOOP: &str = "workload_resources";

/// 工作负载选择「副本由什么决定」这件事的标记。由 chart 写在对象上，值是下面
/// 三条律之一；没有这个标记的对象，副本数是它自己的结构事实（单写者、单卷），
/// 本回路不动。
pub const REPLICA_POLICY_ANNOTATION: &str = "cogneva.io/replica-policy";

/// 副本跟集群节点数走：一副副本落一个失败域。需要按失败域铺开的非 HPA 对象用这条。
pub const REPLICA_POLICY_TOPOLOGY: &str = "topology";

/// 副本跟执行器自报的编译队走：几位子、谁占着、谁在等。沙箱执行器用这条。
pub const REPLICA_POLICY_QUEUE: &str = "queue";

/// 副本下限：让队列驱动的负载在每个站至少留一副副本。
///
/// 队列律本身只回答「多少工作在等、一副能跑几个」，它对「哪几个站」没有意见。
/// 但一台空闲的 worker 站上没有任何副本，就等于这个站没有弹性容量：工作要先
/// 跨站到 server 站再排队，`cogneva.site=worker` 的读数永远为零。这个标记把
/// 「每个站一副」写成结构下限（与 HPA 的 min 同类），队列需求在它之上继续涨。
pub const SITE_FLOOR_ANNOTATION: &str = "cogneva.io/site-floor";

/// [`SITE_FLOOR_ANNOTATION`] 的唯一取值：每个有就绪节点的站一副。
pub const SITE_FLOOR_ONE_PER_SITE: &str = "one-per-site";

/// 工作负载选择「启动预算跟实测启动时长走」这件事的标记。只有带它的工作负载
/// 的 startupProbe.failureThreshold 会被改写：其余探针的预算是探针契约。
pub const STARTUP_POLICY_ANNOTATION: &str = "cogneva.io/startup-policy";

/// 副本目标。没有节点（或读不到）时没有答案。
pub const REPLICAS_METRIC: &str = "cogneva_workload_replicas";

/// 副本目标的求值次数。值不变是合法结果，拍子停没停靠这个数分辨。
pub const REPLICAS_EVALUATIONS_METRIC: &str = "cogneva_workload_replicas_evaluations_total";

/// 这一拍问到了几副副本的队。0 是「没量到」，不是「没有人用这个执行面」。
///
/// 它与 [`REPLICAS_METRIC`] 一起读：目标停在种子上，可能是队真的空了，也可能是
/// 一副副本都没答上话；没有这个数，两件事在读数面上一模一样。
pub const REPLICA_LANE_READINGS_METRIC: &str = "cogneva_workload_replica_lane_readings";

/// 问到的这些副本上一共几个人在等位子。
pub const LANE_WAITING_METRIC: &str = "cogneva_workload_lane_waiting";

/// 问到的这些副本上一共几个人占着位子。
pub const LANE_HOLDING_METRIC: &str = "cogneva_workload_lane_holding";

/// 答上话的这几副副本一共几位子——此刻真能同时跑几份工作。
///
/// 与 [`REPLICA_LANE_READINGS_METRIC`] 一起读：那位是 0 时这条不发，因为「一副都
/// 没答」与「答了，位子是零」在页面上必须是两个样子，而不是同一个零。
pub const LANE_SLOTS_METRIC: &str = "cogneva_workload_lane_slots";

/// 承载量：一副副本实测的位子数乘目标副本数。
///
/// 它是扩缩律算出来的那个数，不是另一处算的：目标副本数正是按「在跑 + 在等」除以
/// 每副位数取整得来的，所以 `capacity ≥ holding + waiting` 是一条能从读数面直接判
/// 的式子，不需要读者去翻代码或估一份配置。
pub const LANE_CAPACITY_METRIC: &str = "cogneva_workload_lane_capacity";

/// 启动探针的失败预算（次数）。
pub const STARTUP_THRESHOLD_METRIC: &str = "cogneva_workload_startup_failure_threshold";

/// 启动预算的求值次数。
pub const STARTUP_EVALUATIONS_METRIC: &str =
    "cogneva_workload_startup_failure_threshold_evaluations_total";

/// 副本数：让任意一台节点消失时仍有至少一个副本在，且不再多。
///
/// 一个副本在节点消失时一起消失；两个副本是「任意一台可以不见」的最小集合。
/// 再多就是同一份凭证在更多 Pod 里各存一份，换不到新的失败域——所以节点数
/// 只决定「一还是二」，不决定「几」。
pub fn replicas_for_ready_nodes(ready_nodes: usize) -> Option<u64> {
    (ready_nodes > 0).then(|| ready_nodes.min(2) as u64)
}

/// 一副副本自报的队：几位子、几个人占着、几个人在等。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LaneQueue {
    /// `None` 是「说不出几位子」，与「位子是零」是两件事：说不出的副本进不了除数。
    pub lanes: Option<usize>,
    pub holding: usize,
    pub waiting: usize,
}

/// 队列这条律这一拍读到的东西，以及由此算出的目标。
///
/// 读到的东西与目标分开摆：`answered` 是 0 而 `waiting` 也是 0 时，读者要能看出
/// 这一条律根本没读到队，而不是读到一个空队；`replicas: None` 同义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueReading {
    /// 这一拍答得上话（说得出位子数）的副本数。
    pub answered: usize,
    pub holding: usize,
    pub waiting: usize,
    /// 目标副本数；一副副本都说不出位子数时为 `None`。
    pub replicas: Option<u64>,
    /// 答上话的这几副一共几位子：此刻真能同时跑几份工作。
    ///
    /// 它按副本逐个相加，而不按除数相乘——一副报 4 条、另一副报 8 条时，此刻
    /// 的容量是 12，不是 16。没有一副答得上话时它是 0，但那条读数不发零：
    /// 见 [`LANE_SLOTS_METRIC`]。
    pub slots: usize,
    /// 扩缩用的除数：一副副本最多能同时跑几条。答不上话时为 `None`。
    pub lanes_per_replica: Option<usize>,
}

/// 一副副本：「这个面开着」的最小集合。
// cap: fixed — 「至少有一副」这句话本身；零副不是一条扩容结论，是把执行面关掉（`sandboxExecutor.enabled`），那件事不该由一次队列读数决定。
// keep: 删掉这个界：「至少有一副」这句话本身；零副不是一条扩容结论，是把执行面关掉（`sandboxExecutor.enabled`），那件事不该由一次队列读数决定。
const MIN_REPLICAS: u64 = 1;

/// 一拍最多收几副。
// cap: fixed — 收缩按步走：一次把四副收回去，会让每一阵浪的尾巴都变成一次滚动换 Pod，而下一阵浪又要重新起。
// keep: 删掉这个界：收缩按步走：一次把四副收回去，会让每一阵浪的尾巴都变成一次滚动换 Pod，而下一阵浪又要重新起。
const SHRINK_STEP_REPLICAS: u64 = 1;

/// 副本目标：让在跑和在等的每一份工作都落到一条位子上。
///
/// 需求是所有副本的「占着 + 在等」，除数是一副副本最多能同时跑几条（所以它按副本
/// 算，不按集群算）。涨是即时的——队排起来就是现在需要；收是一拍一步
/// （[`SHRINK_STEP_REPLICAS`]），下限是 [`MIN_REPLICAS`]。
///
/// 下限不是种子：种子是安装时写下的那个数，之后这个数由队回答。写回把新值放回
/// 对象上，下一拍读到的「现值」就是它，所以拿现值当下限会让副本数只增不减。
///
/// `replicas` 为 `None` 是「这一拍没有答案」：一副副本都没答、或者答不出位子数。
/// 那时任何目标都是编的，写回留给下一拍，读数把现值标成种子——「量不到」与「量到
/// 零」必须分得开，两者在页面上不能是同一个数。
pub fn replicas_for_the_queue(readings: &[LaneQueue], declared: u64) -> QueueReading {
    replicas_for_the_queue_with_floor(readings, declared, MIN_REPLICAS)
}

/// The same law with a structural floor: a workload that must keep one replica
/// per site passes the site count here, and the queue grows the count above it.
/// The floor is a lower bound, not a target — an idle multi-site cluster keeps
/// one per site, and a busy one still follows the queue.
pub fn replicas_for_the_queue_with_floor(
    readings: &[LaneQueue],
    declared: u64,
    floor: u64,
) -> QueueReading {
    let floor = floor.max(MIN_REPLICAS);
    let lanes_per_replica = readings
        .iter()
        .filter_map(|reading| reading.lanes)
        .filter(|lanes| *lanes > 0)
        .max();
    let answered = readings
        .iter()
        .filter(|reading| reading.lanes.is_some_and(|lanes| lanes > 0))
        .count();
    let holding = readings
        .iter()
        .fold(0usize, |sum, reading| sum.saturating_add(reading.holding));
    let waiting = readings
        .iter()
        .fold(0usize, |sum, reading| sum.saturating_add(reading.waiting));
    let slots = readings
        .iter()
        .filter_map(|reading| reading.lanes)
        .filter(|lanes| *lanes > 0)
        .fold(0usize, |sum, lanes| sum.saturating_add(lanes));
    let replicas = lanes_per_replica.map(|lanes| {
        let total = (holding as u128) + (waiting as u128);
        let wanted = u64::try_from(total.div_ceil(lanes as u128))
            .unwrap_or(u64::MAX)
            .max(floor);
        if wanted >= declared {
            wanted
        } else {
            wanted.max(declared.saturating_sub(SHRINK_STEP_REPLICAS))
        }
    });
    QueueReading {
        answered,
        holding,
        waiting,
        replicas,
        slots,
        lanes_per_replica,
    }
}

/// 启动探针的失败预算：最长的实测成功启动 × 余量，除以探针周期。
///
/// 预算按次数算，所以分母是 periodSeconds：一次启动占掉的尝试次数就是它
/// 需要覆盖的预算。种子是下限而不是起点——能观测到的只有「成功走到 Ready」
/// 的那几次启动，把预算缩到比它们还短只会制造一次观测不到的失败启动；只有
/// 更慢的启动可以把它抬高。
pub fn startup_failure_threshold(longest_start_secs: u64, period_secs: u64, seed: u64) -> u64 {
    if period_secs == 0 {
        return seed;
    }
    let with_headroom = (longest_start_secs as u128) * (HEADROOM_PERCENT as u128);
    let denominator = (period_secs as u128) * 100;
    let attempts = with_headroom.div_ceil(denominator);
    u64::try_from(attempts).unwrap_or(u64::MAX).max(seed)
}

/// 一个容器在一拍里的用量。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sample {
    /// 取样的时刻（Unix 秒）。
    pub at: u64,
    pub cpu_millicores: u64,
    pub memory_bytes: u64,
}

/// 百分位。`percent` 取 0–100；空切片没有答案。
pub fn percentile(sorted: &[u64], percent: u64) -> Option<u64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = ((sorted.len() as u128) * (percent as u128))
        .div_ceil(100)
        .max(1);
    // 上面已把 rank 夹到 `sorted.len() as u128` 以内，乘除后的值不可能超过 usize；
    // 这里直接收窄而不是给一个失败时的默认值——那个默认值会把算法错误藏起来。
    let rank = rank.min(sorted.len() as u128) as usize;
    sorted.get(rank - 1).copied()
}

/// 样本的滚动窗口，按 `kind/name/container` 分桶。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Window {
    #[serde(default)]
    entries: BTreeMap<String, VecDeque<Sample>>,
    /// 每次观测到的成功启动时长，按工作负载/容器分桶。与用量同一份文件、
    /// 同一条窗口：两者都是「这份部署最近实际是什么样」的样本。
    #[serde(default)]
    startups: BTreeMap<String, VecDeque<StartupSample>>,
}

/// 一次成功启动：从 Pod 被创建到它第一次 Ready。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupSample {
    pub at: u64,
    pub secs: u64,
}

impl Window {
    /// 记一个样本，并把窗口里已经过期的样本丢掉。
    pub fn push(&mut self, key: &str, sample: Sample, now: u64) {
        let bucket = self.entries.entry(key.to_string()).or_default();
        bucket.push_back(sample);
        let oldest = now.saturating_sub(WINDOW_SECS);
        while bucket.front().is_some_and(|s| s.at < oldest) {
            bucket.pop_front();
        }
    }

    /// 这一桶现在有几个样本。
    pub fn samples(&self, key: &str) -> usize {
        self.entries.get(key).map(VecDeque::len).unwrap_or(0)
    }

    /// 记一次成功启动的时长。
    ///
    /// 同一个值只留一份：一个活着的 Pod 每一拍都会被再看到一次，而这条律只
    /// 问「最长的一次是多少」；按值去重让窗口随启动形态变化增长，不随拍子数
    /// 增长。
    pub fn push_startup(&mut self, key: &str, secs: u64, now: u64) {
        let bucket = self.startups.entry(key.to_string()).or_default();
        if bucket.iter().any(|s| s.secs == secs) {
            return;
        }
        bucket.push_back(StartupSample { at: now, secs });
        let oldest = now.saturating_sub(WINDOW_SECS);
        while bucket.front().is_some_and(|s| s.at < oldest) {
            bucket.pop_front();
        }
    }

    /// 这条工作负载/容器在这条窗口里最长的一次成功启动。一次就够：预算要
    /// 盖住的是最慢的合法启动，而不是平均启动。
    pub fn longest_startup(&self, key: &str) -> Option<u64> {
        self.startups.get(key)?.iter().map(|s| s.secs).max()
    }

    /// 丢掉窗口里所有已经过期的样本；没有样本的桶整桶消失。
    pub fn prune(&mut self, now: u64) {
        let oldest = now.saturating_sub(WINDOW_SECS);
        self.entries.retain(|_, bucket| {
            while bucket.front().is_some_and(|s| s.at < oldest) {
                bucket.pop_front();
            }
            !bucket.is_empty()
        });
        self.startups.retain(|_, bucket| {
            while bucket.front().is_some_and(|s| s.at < oldest) {
                bucket.pop_front();
            }
            !bucket.is_empty()
        });
    }

    fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{\"entries\":{}}".to_string())
    }

    fn from_json(text: &str) -> Self {
        serde_json::from_str(text).unwrap_or_default()
    }

    /// 从磁盘读回窗口；文件不存在或读不懂都是「这一拍从头开始」。
    pub fn load(path: &Path) -> Self {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::from_json(&text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(e) => {
                warn!(path = %path.display(), error = %e, "workload resources: the sample window could not be read; starting empty");
                Self::default()
            }
        }
    }

    /// 写回磁盘。整份替换走 `cog_core::atomic_write`：读的一方永远看不到半个文件，
    /// 而临时名、权限与目录 fsync 只有那一份实现——抄一遍就等于让两处各自漂。
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        crate::atomic_write::write_bytes(
            path,
            self.to_json().as_bytes(),
            crate::atomic_write::Durability::SameKernel,
        )
        .map_err(|e| std::io::Error::other(e.to_string()))
    }
}

/// 窗口文件的落点。
pub fn window_path() -> PathBuf {
    std::env::var(WINDOW_PATH_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| cog_core::paths::data_path(WINDOW_FILE))
}

/// 一个容器在工作负载对象里的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerSpec {
    pub name: String,
    /// init 容器与普通容器是两棵树，patch 的路径不同。
    pub init: bool,
    /// 对象上是否还带着旧版容器 resources 声明，需要清理为 null。
    pub declares_resources: bool,
    /// 对象里声明的 startupProbe 的周期与失败预算。只有带启动探针的容器
    /// 才有；没有探针就没有次数可写。
    pub startup_probe: Option<StartupProbe>,
}

/// 一个容器声明的启动探针的两个数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartupProbe {
    pub period_secs: u64,
    /// 当前声明的失败预算，也是这条律的下限。
    pub failure_threshold: u64,
}

/// 副本数由哪条律决定（见 [`REPLICA_POLICY_ANNOTATION`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicaPolicy {
    /// 一副副本落一个失败域，节点的数决定它。
    Topology,
    /// 一副副本落一条编译队，队里的人数决定它。
    Queue,
}

/// 一个可 patch 的工作负载对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkloadSpec {
    pub kind: String,
    pub name: String,
    pub containers: Vec<ContainerSpec>,
    /// 内存介质、仍带着旧版 `sizeLimit` 的卷。清理时把 `sizeLimit` 写成 null。
    pub shm: Vec<ShmVolume>,
    /// 当前声明的副本数。DaemonSet/CronJob 没有这个数。
    pub replicas: Option<u64>,
    /// 这个对象的副本数跟什么走。没有标记就是没有律：副本数是它自己的结构事实。
    pub replica_policy: Option<ReplicaPolicy>,
    /// 这个对象的启动预算由实测启动时长决定（见 [`STARTUP_POLICY_ANNOTATION`]）。
    pub startup_policy: bool,
    /// 这个对象的副本下限是「每个站一副」（见 [`SITE_FLOOR_ANNOTATION`]）。
    pub site_floor: bool,
}

/// 一块还带着旧版 `sizeLimit` 的内存盘；清理时把这一格写成 null。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShmVolume {
    pub volume: String,
}

impl WorkloadSpec {
    fn key(&self, container: &ContainerSpec) -> String {
        format!("{}/{}/{}", self.kind, self.name, container.name)
    }
}

/// 解析一个数量字符串成 CPU 毫核。
///
/// `500m`、`2`、`0.5` 是 chart 里出现过的三种写法；`u`/`n` 也收，因为
/// Kubernetes 的数量格式允许它们，量出来的数不该因为换了单位就成 0。
pub fn parse_cpu_millicores(text: &str) -> Option<u64> {
    let text = text.trim();
    let (number, factor) = if let Some(value) = text.strip_suffix('n') {
        (value, 1.0 / 1_000_000.0)
    } else if let Some(value) = text.strip_suffix('u') {
        (value, 1.0 / 1_000.0)
    } else if let Some(value) = text.strip_suffix('m') {
        (value, 1.0)
    } else {
        (text, 1000.0)
    };
    let value: f64 = number.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scaled = (value * factor).round();
    (scaled.is_finite() && scaled < u64::MAX as f64).then_some(scaled as u64)
}

/// 解析一个数量字符串成字节。
pub fn parse_memory_bytes(text: &str) -> Option<u64> {
    let text = text.trim();
    const BINARY: [(&str, u64); 4] = [
        ("Ki", 1024),
        ("Mi", 1024 * 1024),
        ("Gi", 1024 * 1024 * 1024),
        ("Ti", 1024 * 1024 * 1024 * 1024),
    ];
    const DECIMAL: [(&str, u64); 4] = [
        ("k", 1_000),
        ("M", 1_000_000),
        ("G", 1_000_000_000),
        ("T", 1_000_000_000_000),
    ];
    let mut suffix_factor = 1u64;
    let mut number = text;
    for (suffix, factor) in BINARY.iter().chain(DECIMAL.iter()) {
        if let Some(stripped) = text.strip_suffix(suffix) {
            number = stripped;
            suffix_factor = *factor;
            break;
        }
    }
    let value: f64 = number.parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let scaled = (value * suffix_factor as f64).round();
    (scaled.is_finite() && scaled < u64::MAX as f64).then_some(scaled as u64)
}

/// 一个 pod spec 里的容器。
fn containers_from(spec: &Value) -> Vec<ContainerSpec> {
    let mut out = Vec::new();
    for (field, init) in [("containers", false), ("initContainers", true)] {
        let Some(items) = spec.get(field).and_then(Value::as_array) else {
            continue;
        };
        for item in items {
            let Some(name) = item.get("name").and_then(Value::as_str) else {
                continue;
            };
            let startup_probe = item.get("startupProbe").and_then(|probe| {
                let period_secs = probe.get("periodSeconds").and_then(Value::as_u64)?;
                let failure_threshold = probe.get("failureThreshold").and_then(Value::as_u64)?;
                (period_secs > 0 && failure_threshold > 0).then_some(StartupProbe {
                    period_secs,
                    failure_threshold,
                })
            });
            out.push(ContainerSpec {
                name: name.to_string(),
                init,
                declares_resources: item
                    .get("resources")
                    .and_then(Value::as_object)
                    .is_some_and(|resources| !resources.is_empty()),
                startup_probe,
            });
        }
    }
    out
}

/// 一个 pod spec 里还带着旧版 `sizeLimit` 的内存盘。
fn shm_from(spec: &Value) -> Vec<ShmVolume> {
    let Some(volumes) = spec.get("volumes").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for volume in volumes {
        if volume.pointer("/emptyDir/medium").and_then(Value::as_str) != Some("Memory") {
            continue;
        }
        if volume.pointer("/emptyDir/sizeLimit").is_none() {
            continue;
        }
        let Some(name) = volume.get("name").and_then(Value::as_str) else {
            continue;
        };
        out.push(ShmVolume {
            volume: name.to_string(),
        });
    }
    out
}

/// 从 `kubectl get deployments,statefulsets,daemonsets,cronjobs -o json` 的
/// 输出里读出可 patch 的对象。
pub fn parse_workloads(list: &Value) -> Vec<WorkloadSpec> {
    let Some(items) = list.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        let kind = item
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let Some(name) = item
            .pointer("/metadata/name")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        if item.pointer("/metadata/deletionTimestamp").is_some() {
            continue;
        }
        let spec = match kind.as_str() {
            "CronJob" => item.pointer(cog_core::contract::env_supersede::CRONJOB_POD_TEMPLATE),
            "Deployment" | "StatefulSet" | "DaemonSet" => {
                item.pointer(cog_core::contract::env_supersede::POD_TEMPLATE)
            }
            _ => None,
        };
        let Some(spec) = spec else { continue };
        let containers = containers_from(spec);
        if containers.is_empty() {
            continue;
        }
        let annotated = |key: &str, wanted: &str| {
            item.pointer("/metadata/annotations")
                .and_then(|annotations| annotations.get(key))
                .and_then(Value::as_str)
                == Some(wanted)
        };
        let replicas = match kind.as_str() {
            "Deployment" | "StatefulSet" => item.pointer("/spec/replicas").and_then(Value::as_u64),
            _ => None,
        };
        // 标记说的是「哪条律」，不是一个布尔：两种副本律的输入完全不同（节点数
        // 对队列深度），把第二种塞进同一个布尔里只能靠另外再加一个布尔。
        let replica_policy = if annotated(REPLICA_POLICY_ANNOTATION, REPLICA_POLICY_TOPOLOGY) {
            Some(ReplicaPolicy::Topology)
        } else if annotated(REPLICA_POLICY_ANNOTATION, REPLICA_POLICY_QUEUE) {
            Some(ReplicaPolicy::Queue)
        } else {
            None
        };
        out.push(WorkloadSpec {
            kind,
            name,
            containers,
            shm: shm_from(spec),
            replicas,
            replica_policy,
            startup_policy: annotated(STARTUP_POLICY_ANNOTATION, "measured"),
            site_floor: annotated(SITE_FLOOR_ANNOTATION, SITE_FLOOR_ONE_PER_SITE),
        });
    }
    out
}

/// Pod 是谁的：直接归属的工作负载，解析不到就是 `None`。
pub fn pod_workload(
    pod: &Value,
    replicasets: &HashMap<String, String>,
    jobs: &HashMap<String, String>,
) -> Option<(String, String)> {
    let owner = pod
        .pointer("/metadata/ownerReferences/0")
        .or_else(|| pod.pointer("/metadata/ownerReferences"))?;
    let kind = owner.get("kind").and_then(Value::as_str)?;
    let name = owner.get("name").and_then(Value::as_str)?;
    match kind {
        "StatefulSet" | "DaemonSet" => Some((kind.to_string(), name.to_string())),
        "ReplicaSet" => replicasets
            .get(name)
            .map(|deployment| ("Deployment".to_string(), deployment.clone())),
        "Job" => jobs
            .get(name)
            .map(|cronjob| ("CronJob".to_string(), cronjob.clone())),
        _ => None,
    }
}

/// `kind/name → 上一级 owner 名`。只收能解析到工作负载的那一级。
pub fn owner_map(list: &Value, owner_kind: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Some(items) = list.get("items").and_then(Value::as_array) else {
        return out;
    };
    for item in items {
        let Some(name) = item.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let Some(owner) = item.pointer("/metadata/ownerReferences/0") else {
            continue;
        };
        if owner.get("kind").and_then(Value::as_str) != Some(owner_kind) {
            continue;
        }
        let Some(owner_name) = owner.get("name").and_then(Value::as_str) else {
            continue;
        };
        out.insert(name.to_string(), owner_name.to_string());
    }
    out
}

/// metrics-server 的 Pod 用量列表（`/apis/metrics.k8s.io/v1beta1/pods`）。
///
/// 这是用量唯一的来源。kubelet summary 那条路（`/api/v1/nodes/<节点>/proxy/stats/summary`）
/// 在 apiserver 那里要的是 `nodes/proxy`，而 apiserver 按**子资源**授权，`/proxy/*`
/// 落的就是它，不是 `nodes/stats`。2026-11-19 在一台只授了 `nodes/stats` 的 k3s 上实测：
/// 每一读都 403，回路第一句就 `no container usage was readable` 返回，容量读数一格也
/// 没发出去。`nodes/proxy` 能代理到 kubelet 的每一个端点，chart 刻意不授——所以这一面
/// 只认 metrics-server。
///
/// 内存为 0 的样本跳过：它不是「空闲」，是这一刻没读到。
pub fn parse_metrics_pods(
    list: &Value,
    namespace: &str,
) -> HashMap<String, HashMap<String, Sample>> {
    let mut out = HashMap::new();
    let Some(pods) = list.get("items").and_then(Value::as_array) else {
        return out;
    };
    for pod in pods {
        if pod.pointer("/metadata/namespace").and_then(Value::as_str) != Some(namespace) {
            continue;
        }
        let Some(name) = pod.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let mut containers = HashMap::new();
        for container in pod
            .get("containers")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
        {
            let Some(container_name) = container.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(cpu) = container
                .pointer("/usage/cpu")
                .and_then(Value::as_str)
                .and_then(parse_cpu_millicores)
            else {
                continue;
            };
            let Some(memory) = container
                .pointer("/usage/memory")
                .and_then(Value::as_str)
                .and_then(parse_memory_bytes)
            else {
                continue;
            };
            if memory == 0 {
                continue;
            }
            containers.insert(
                container_name.to_string(),
                Sample {
                    at: 0,
                    cpu_millicores: cpu,
                    memory_bytes: memory,
                },
            );
        }
        out.insert(name.to_string(), containers);
    }
    out
}

/// 一次 patch 的请求体。
///
/// `cleanup_containers` 与 `cleanup_shm` 点名要清理的旧版资源声明；
/// `startup_changes` 按容器名给启动失败预算；`replicas` 是副本目标。没有任何
/// 变更时返回 `None`——一次没有内容的 patch 只会让对象换一个版本号。
pub fn patch_body(
    workload: &WorkloadSpec,
    cleanup_containers: &std::collections::BTreeSet<String>,
    cleanup_shm: &std::collections::BTreeSet<String>,
    startup_changes: &BTreeMap<String, u64>,
    replicas: Option<u64>,
) -> Option<Value> {
    let mut regular = Vec::new();
    let mut init = Vec::new();
    for container in &workload.containers {
        let cleanup = cleanup_containers.contains(&container.name);
        let startup = startup_changes.get(&container.name);
        if !cleanup && startup.is_none() {
            continue;
        }
        let mut entry = serde_json::Map::new();
        entry.insert("name".to_string(), json!(container.name));
        if cleanup {
            // Strategic merge patch 用 null 删掉整个 resources 映射，不留下任何
            // 容器资源声明。
            entry.insert("resources".to_string(), Value::Null);
        }
        if let Some(threshold) = startup {
            entry.insert(
                "startupProbe".to_string(),
                json!({ "failureThreshold": threshold }),
            );
        }
        let entry = Value::Object(entry);
        if container.init {
            init.push(entry);
        } else {
            regular.push(entry);
        }
    }
    let volumes: Vec<Value> = workload
        .shm
        .iter()
        .filter_map(|volume| {
            cleanup_shm.contains(&volume.volume).then(|| {
                json!({
                    "name": volume.volume,
                    "emptyDir": { "sizeLimit": Value::Null },
                })
            })
        })
        .collect();
    if regular.is_empty() && init.is_empty() && volumes.is_empty() && replicas.is_none() {
        return None;
    }
    let mut pod = serde_json::Map::new();
    if !regular.is_empty() {
        pod.insert("containers".to_string(), Value::Array(regular));
    }
    if !init.is_empty() {
        pod.insert("initContainers".to_string(), Value::Array(init));
    }
    if !volumes.is_empty() {
        pod.insert("volumes".to_string(), Value::Array(volumes));
    }
    let pod_changed = !pod.is_empty();
    let pod_spec = json!({ "spec": pod });
    match workload.kind.as_str() {
        "CronJob" => Some(json!({
            "spec": { "jobTemplate": { "spec": { "template": pod_spec } } }
        })),
        _ => {
            let mut spec = serde_json::Map::new();
            if let Some(replicas) = replicas {
                spec.insert("replicas".to_string(), json!(replicas));
            }
            // `template` is only added when the pod itself changed: a replica
            // scale must not send an empty pod template into a strategic merge,
            // where it would be indistinguishable from a template replacement.
            if pod_changed {
                spec.insert("template".to_string(), pod_spec);
            }
            Some(json!({ "spec": spec }))
        }
    }
}

/// patch 用的小写资源名，取自工作负载表。
///
/// 这里曾经是一份自己的 `match`，兜底写 `deployment`：表里没有的 kind 会被
/// 静默地当成 Deployment，按这个名字去 patch——打中的是同名的另一个对象，
/// 而 kubectl 不报错。词只有一处权威（`WORKLOAD_KINDS`），别的面照它取。
fn kind_arg(kind: &str) -> &'static str {
    crate::mainline_rollout::workload_resource(kind)
}

/// 这个回路发布出去的读数。
#[derive(Debug, Default)]
pub struct WorkloadResourcesReadings {
    rows: Mutex<BTreeMap<String, Row>>,
    replicas: Mutex<BTreeMap<String, ReplicaRow>>,
    startups: Mutex<BTreeMap<String, StartupRow>>,
}

/// 一个工作负载的副本目标。
#[derive(Debug, Clone)]
struct ReplicaRow {
    workload: String,
    replicas: u64,
    source: &'static str,
    evaluations: u64,
    /// 队列这条律这一拍读到了什么。拓扑那条律没有这一格：它读的是节点，不是队。
    queue: Option<QueueReading>,
}

/// 一个容器的启动失败预算。
#[derive(Debug, Clone)]
struct StartupRow {
    workload: String,
    container: String,
    threshold: u64,
    source: &'static str,
    evaluations: u64,
}

#[derive(Debug, Clone)]
struct Row {
    workload: String,
    container: String,
    samples: usize,
    evaluations: u64,
}

impl WorkloadResourcesReadings {
    pub fn new() -> Self {
        Self::default()
    }

    /// 这一拍对这个容器求过值。计数在发布之前就加：读者要看到的是「拍子」，
    /// 不是「结果」。
    pub fn note_evaluated(&self, workload: &str, container: &str) {
        let mut rows = self.rows.lock().unwrap();
        let row = rows
            .entry(format!("{workload}/{container}"))
            .or_insert_with(|| Row {
                workload: workload.to_string(),
                container: container.to_string(),
                samples: 0,
                evaluations: 0,
            });
        row.evaluations = row.evaluations.saturating_add(1);
    }

    /// 这一拍窗口里给这个容器存的样本数。
    pub fn observe_samples(&self, workload: &str, container: &str, samples: usize) {
        let mut rows = self.rows.lock().unwrap();
        let row = rows
            .entry(format!("{workload}/{container}"))
            .or_insert_with(|| Row {
                workload: workload.to_string(),
                container: container.to_string(),
                samples,
                evaluations: 0,
            });
        row.samples = samples;
    }

    /// 这一个容器的求值次数。
    pub fn evaluations(&self, workload: &str, container: &str) -> u64 {
        self.rows
            .lock()
            .unwrap()
            .get(&format!("{workload}/{container}"))
            .map(|row| row.evaluations)
            .unwrap_or(0)
    }

    /// 这一拍对某个工作负载的副本数求过值。
    pub fn note_replicas_evaluated(&self, workload: &str) {
        let mut rows = self.replicas.lock().unwrap();
        let row = rows
            .entry(workload.to_string())
            .or_insert_with(|| ReplicaRow {
                workload: workload.to_string(),
                replicas: 0,
                source: SOURCE_SEED,
                evaluations: 0,
                queue: None,
            });
        row.evaluations = row.evaluations.saturating_add(1);
    }

    /// 这一拍的副本目标。
    pub fn observe_replicas(&self, workload: &str, replicas: u64, source: &'static str) {
        let mut rows = self.replicas.lock().unwrap();
        let row = rows
            .entry(workload.to_string())
            .or_insert_with(|| ReplicaRow {
                workload: workload.to_string(),
                replicas,
                source,
                evaluations: 0,
                queue: None,
            });
        row.replicas = replicas;
        row.source = source;
    }

    /// 这一拍从队里读到的数。目标由 [`replicas_for_the_queue`] 算，这里只把
    /// 「读到了什么」摆到读数面上：目标停着时，是队空了还是没人答，靠它分辨。
    pub fn observe_queue(&self, workload: &str, reading: QueueReading) {
        let mut rows = self.replicas.lock().unwrap();
        let row = rows
            .entry(workload.to_string())
            .or_insert_with(|| ReplicaRow {
                workload: workload.to_string(),
                replicas: reading.replicas.unwrap_or(0),
                source: SOURCE_SEED,
                evaluations: 0,
                queue: None,
            });
        row.queue = Some(reading);
    }

    /// 这一拍对某个容器的启动预算求过值。
    pub fn note_startup_evaluated(&self, workload: &str, container: &str) {
        let mut rows = self.startups.lock().unwrap();
        let row = rows
            .entry(format!("{workload}/{container}"))
            .or_insert_with(|| StartupRow {
                workload: workload.to_string(),
                container: container.to_string(),
                threshold: 0,
                source: SOURCE_SEED,
                evaluations: 0,
            });
        row.evaluations = row.evaluations.saturating_add(1);
    }

    /// 这一拍的启动失败预算。
    pub fn observe_startup(
        &self,
        workload: &str,
        container: &str,
        threshold: u64,
        source: &'static str,
    ) {
        let mut rows = self.startups.lock().unwrap();
        let row = rows
            .entry(format!("{workload}/{container}"))
            .or_insert_with(|| StartupRow {
                workload: workload.to_string(),
                container: container.to_string(),
                threshold,
                source,
                evaluations: 0,
            });
        row.threshold = threshold;
        row.source = source;
    }

    /// 这个工作负载的副本求值次数。
    pub fn replica_evaluations(&self, workload: &str) -> u64 {
        self.replicas
            .lock()
            .unwrap()
            .get(workload)
            .map(|row| row.evaluations)
            .unwrap_or(0)
    }

    /// 这个容器的启动预算求值次数。
    pub fn startup_evaluations(&self, workload: &str, container: &str) -> u64 {
        self.startups
            .lock()
            .unwrap()
            .get(&format!("{workload}/{container}"))
            .map(|row| row.evaluations)
            .unwrap_or(0)
    }
}

#[async_trait]
impl Observable for WorkloadResourcesReadings {
    async fn collect_metrics(&self, _dimension: &str) -> SFResult<Vec<RawMetric>> {
        let rows = self.rows.lock().unwrap();
        let mut out = Vec::new();
        for row in rows.values() {
            for (metric, value) in [
                (SAMPLES_METRIC, row.samples as u64),
                (EVALUATIONS_METRIC, row.evaluations),
            ] {
                out.push(
                    RawMetric::new(metric, value as f64)
                        .with_label(WORKLOAD_LABEL, row.workload.clone())
                        .with_label(CONTAINER_LABEL, row.container.clone()),
                );
            }
        }
        for row in self.replicas.lock().unwrap().values() {
            for (metric, value) in [
                (REPLICAS_METRIC, row.replicas),
                (REPLICAS_EVALUATIONS_METRIC, row.evaluations),
            ] {
                out.push(
                    RawMetric::new(metric, value as f64)
                        .with_label(WORKLOAD_LABEL, row.workload.clone())
                        .with_label(SOURCE_LABEL, row.source),
                );
            }
            // 队这条律读到的三个数只在有队的那条律上发布：给拓扑那条律写三个零，
            // 读起来会像「读到了，没人在等」，而它根本没有读过队。
            if let Some(queue) = row.queue {
                for (metric, value) in [
                    (REPLICA_LANE_READINGS_METRIC, queue.answered as u64),
                    (LANE_WAITING_METRIC, queue.waiting as u64),
                    (LANE_HOLDING_METRIC, queue.holding as u64),
                ] {
                    out.push(
                        RawMetric::new(metric, value as f64)
                            .with_label(WORKLOAD_LABEL, row.workload.clone()),
                    );
                }
                // 一副都没答上话时这两条不发：一个零会被读成「容量是 0」，而这一拍
                // 的事实是「没有人量过」。读者靠上面那条 answered = 0 分辨。
                if queue.answered > 0 {
                    out.push(
                        RawMetric::new(LANE_SLOTS_METRIC, queue.slots as f64)
                            .with_label(WORKLOAD_LABEL, row.workload.clone()),
                    );
                }
                if let (Some(lanes), Some(target)) = (queue.lanes_per_replica, queue.replicas) {
                    out.push(
                        RawMetric::new(
                            LANE_CAPACITY_METRIC,
                            (lanes as u64).saturating_mul(target) as f64,
                        )
                        .with_label(WORKLOAD_LABEL, row.workload.clone()),
                    );
                }
            }
        }
        for row in self.startups.lock().unwrap().values() {
            for (metric, value) in [
                (STARTUP_THRESHOLD_METRIC, row.threshold),
                (STARTUP_EVALUATIONS_METRIC, row.evaluations),
            ] {
                out.push(
                    RawMetric::new(metric, value as f64)
                        .with_label(WORKLOAD_LABEL, row.workload.clone())
                        .with_label(CONTAINER_LABEL, row.container.clone())
                        .with_label(SOURCE_LABEL, row.source),
                );
            }
        }
        Ok(out)
    }

    async fn collect_trace(&self, _task_id: &str) -> SFResult<Vec<TraceFragment>> {
        Ok(Vec::new())
    }

    fn available_dimensions(&self) -> Vec<DimensionSpec> {
        Vec::new()
    }
}

async fn kubectl(args: &[&str]) -> Result<String, String> {
    let cmdline = format!("kubectl {args:?}");
    let mut cmd = tokio::process::Command::new("kubectl");
    cmd.args(args).kill_on_drop(true);
    // 判停只归因，动手由归因决定：等 I/O、等锁的那几档继续等，空转的那一档收掉。
    let outcome = cog_core::progress::run_child_watched_with_pid(cmd, &cmdline, |_pid| {})
        .await
        .map_err(|e| format!("{cmdline} could not run: {e}"))?;
    let cog_core::progress::ChildOutcome::Exited(out) = outcome;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "kubectl {args:?} exited {}: {}",
            out.status.code().unwrap_or(-1),
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn namespace() -> String {
    cog_core::topology::namespace()
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// How many nodes are Ready. A node that will not take pods is not a failure
/// domain, and counting it would size availability against a machine that is
/// gone.
pub fn ready_node_count(nodes: &Value) -> usize {
    nodes
        .get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter(|node| {
                    node.pointer("/status/conditions")
                        .and_then(Value::as_array)
                        .is_some_and(|conditions| {
                            conditions.iter().any(|condition| {
                                condition.get("type").and_then(Value::as_str) == Some("Ready")
                                    && condition.get("status").and_then(Value::as_str)
                                        == Some("True")
                            })
                        })
                })
                .count()
        })
        .unwrap_or(0)
}

/// How many distinct sites have at least one Ready node.
///
/// The site is the node's `cogneva.site` label; a cluster whose nodes carry no
/// such label is one site, which is the same floor a single-site install has.
/// The count is of sites, not nodes: two Ready nodes in one site are one failure
/// domain for this purpose.
pub fn ready_site_count(nodes: &Value) -> usize {
    use std::collections::BTreeSet;
    let mut sites = BTreeSet::new();
    let mut any_ready = false;
    for node in nodes
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let ready = node
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .is_some_and(|conditions| {
                conditions.iter().any(|condition| {
                    condition.get("type").and_then(Value::as_str) == Some("Ready")
                        && condition.get("status").and_then(Value::as_str) == Some("True")
                })
            });
        if !ready {
            continue;
        }
        any_ready = true;
        let site = node
            .pointer("/metadata/labels")
            .and_then(Value::as_object)
            .and_then(|labels| labels.get(NODE_SITE_KEY))
            .and_then(Value::as_str)
            .filter(|site| !site.is_empty());
        if let Some(site) = site {
            sites.insert(site.to_string());
        }
    }
    // No site label anywhere: the cluster is one site. A node set with no Ready
    // node has no failure domain either; the floor stays at one so the law does
    // not invent a second replica out of an empty reading.
    if sites.is_empty() {
        if any_ready {
            1
        } else {
            0
        }
    } else {
        sites.len()
    }
}

/// Seconds from a pod being started to it first reporting Ready. `None` for a
/// pod that has never been Ready: a start that did not finish is not a
/// measurement of how long a start takes.
pub fn pod_ready_secs(pod: &Value) -> Option<u64> {
    let start = pod.pointer("/status/startTime").and_then(Value::as_str)?;
    let ready = pod
        .pointer("/status/conditions")
        .and_then(Value::as_array)?
        .iter()
        .find(|condition| {
            condition.get("type").and_then(Value::as_str) == Some("Ready")
                && condition.get("status").and_then(Value::as_str) == Some("True")
        })?
        .get("lastTransitionTime")
        .and_then(Value::as_str)?;
    let start = chrono::DateTime::parse_from_rfc3339(start).ok()?;
    let ready = chrono::DateTime::parse_from_rfc3339(ready).ok()?;
    ready
        .signed_duration_since(start)
        .num_seconds()
        .try_into()
        .ok()
}

/// Pod 的这一副副本此刻能接活。
fn pod_is_ready(pod: &Value) -> bool {
    pod.pointer("/status/conditions")
        .and_then(Value::as_array)
        .is_some_and(|conditions| {
            conditions.iter().any(|condition| {
                condition.get("type").and_then(Value::as_str) == Some("Ready")
                    && condition.get("status").and_then(Value::as_str) == Some("True")
            })
        })
}

/// 一副副本的 `/lane` 地址，从就绪 Pod 自己的 IP 与它声明的容器端口拼出来。
///
/// 地址不取自配置：配置说的是「这份部署该有几副副本」，这里要问的是「哪一个进程
/// 现在在跑、它自己说几位子」。所以读的是 Pod 而不是 Service——Service 会把四副
/// 副本的队负载均衡成一副的回答，而除数要的正是单副的位子数。
fn lane_address(pod: &Value) -> Option<String> {
    if !pod_is_ready(pod) {
        return None;
    }
    let ip = pod.pointer("/status/podIP").and_then(Value::as_str)?;
    let mut port = None;
    for container in pod
        .pointer("/spec/containers")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for entry in container
            .get("ports")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(number) = entry.get("containerPort").and_then(Value::as_u64) {
                port = Some(number);
                break;
            }
        }
        if port.is_some() {
            break;
        }
    }
    Some(format!("http://{ip}:{}/lane", port?))
}

/// 问一副副本的队。读不到就是读不到：`None`，不拿一个空队顶替——空队会让这一副
/// 副本看起来闲着，而它可能只是没答上话。
///
/// 走进程里发布的那一个出站客户端：超时、连接池、代理是进程的设置，这里只在请求
/// 上把期限调短（`HttpRequest::timeout` 只能下调），因为读一副副本的队不该把一拍
/// 拖到进程级期限那么久。
async fn read_lane(http: &dyn cog_core::HttpClient, address: &str) -> Option<LaneQueue> {
    // 期限用进程级的出站客户端设置，这里不再压一个自己的数。
    let request = cog_core::HttpRequest::get(address);
    let response = http.execute(request).await.ok()?;
    if !response.is_success() {
        return None;
    }
    let reading: cog_core::BuildLaneReading = response.json().ok()?;
    Some(lane_queue(&reading))
}

/// 一副副本自报的读数变成扩缩用的队：编译位子上的和在内存余量上的都要算。
///
/// 只数编译位子，一副命令全在等余量的副本就会看着闲着——它把工作挡住了，而
/// 挡住了正是「需要更多副本」的读数，不是「没事做」。旧一版执行器不报余量这
/// 一格（`None`），那就只数编译位子，不把没报读成零。
fn lane_queue(reading: &cog_core::BuildLaneReading) -> LaneQueue {
    let room = reading.room.unwrap_or_default();
    LaneQueue {
        lanes: reading.capacity,
        holding: reading.holding.len() + room.running,
        waiting: reading.waiting.len() + room.waiting,
    }
}

/// 一拍的工作。
pub struct RoundSummary {
    pub evaluated: usize,
    pub patched: usize,
}

/// 跑一拍：读工作负载与用量、喂窗口、清旧声明、按副本律写回、发布读数。
///
/// 所有集群读都是这一拍自己的；读失败就不写回。用量窗口只保存观测样本，
/// 不把历史实测写成对象上的静态资源界。
pub async fn round(
    window: &mut Window,
    readings: &WorkloadResourcesReadings,
    ns: &str,
    now: u64,
    interval_secs: u64,
    lane_http: Option<&dyn cog_core::HttpClient>,
) -> Result<RoundSummary, String> {
    let workload_list: Value = serde_json::from_str(
        &kubectl(&[
            "get",
            "deployments,statefulsets,daemonsets,cronjobs",
            "-n",
            ns,
            "-o",
            "json",
        ])
        .await?,
    )
    .map_err(|e| format!("workloads: {e}"))?;
    let workloads = parse_workloads(&workload_list);
    let known: std::collections::BTreeSet<String> =
        workloads.iter().map(|w| w.name.clone()).collect();

    let pods: Value =
        serde_json::from_str(&kubectl(&["get", "pods", "-n", ns, "-o", "json"]).await?)
            .map_err(|e| format!("pods: {e}"))?;
    let replicasets: Value =
        serde_json::from_str(&kubectl(&["get", "replicasets", "-n", ns, "-o", "json"]).await?)
            .map_err(|e| format!("replicasets: {e}"))?;
    let jobs: Value =
        serde_json::from_str(&kubectl(&["get", "jobs", "-n", ns, "-o", "json"]).await?)
            .map_err(|e| format!("jobs: {e}"))?;
    let replicasets = owner_map(&replicasets, "Deployment");
    let jobs = owner_map(&jobs, "CronJob");

    let nodes: Value = serde_json::from_str(&kubectl(&["get", "nodes", "-o", "json"]).await?)
        .map_err(|e| format!("nodes: {e}"))?;
    let ready_nodes = ready_node_count(&nodes);
    let by_name: HashMap<String, usize> = workloads
        .iter()
        .enumerate()
        .map(|(index, workload)| (workload.name.clone(), index))
        .collect();
    let mut usage: HashMap<String, HashMap<String, Sample>> = HashMap::new();
    // 用量只问 metrics-server：它读的是 `metrics.k8s.io/pods`，chart 授了。
    // 读不到时 usage 留空，round 末尾按「这一拍量不到」返回。
    if let Ok(body) = kubectl(&["get", "--raw", "/apis/metrics.k8s.io/v1beta1/pods"]).await {
        if let Ok(list) = serde_json::from_str::<Value>(&body) {
            usage = parse_metrics_pods(&list, ns);
        }
    }

    // 把这一拍的用量按 Pod 归属喂进窗口。
    let mut fed = 0usize;
    for pod in pods
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
    {
        let Some(pod_name) = pod.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let Some((kind, workload)) = pod_workload(&pod, &replicasets, &jobs) else {
            continue;
        };
        if !known.contains(&workload) {
            continue;
        }
        // A pod that reached Ready carries the only measurement of how long a
        // start takes. The duration is attributed to every container of that
        // workload that declares a startup probe.
        if let (Some(secs), Some(index)) = (pod_ready_secs(&pod), by_name.get(&workload)) {
            let spec = &workloads[*index];
            if spec.startup_policy {
                for container in spec.containers.iter().filter(|c| c.startup_probe.is_some()) {
                    window.push_startup(&spec.key(container), secs, now);
                }
            }
        }
        let Some(containers) = usage.get(pod_name) else {
            continue;
        };
        for (container, sample) in containers {
            let key = format!("{kind}/{workload}/{container}");
            window.push(&key, Sample { at: now, ..*sample }, now);
            fed += 1;
        }
    }
    window.prune(now);
    let usage_unreadable = fed == 0;
    let _ = interval_secs;

    // 队列这条律要问的地址：按工作负载归组，只收就绪的 Pod。地址在这一拍开始时
    // 定下，后面每个对象的判断读同一份——同一拍里读两次 Pods 会看到两份名单。
    let mut lane_addresses: HashMap<String, Vec<String>> = HashMap::new();
    for pod in pods
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some((_, workload)) = pod_workload(pod, &replicasets, &jobs) else {
            continue;
        };
        let Some(spec) = workloads.iter().find(|spec| spec.name == workload) else {
            continue;
        };
        if spec.replica_policy != Some(ReplicaPolicy::Queue) {
            continue;
        }
        if let Some(address) = lane_address(pod) {
            lane_addresses.entry(workload).or_default().push(address);
        }
    }
    let mut evaluated = 0usize;
    let mut patched = 0usize;
    for workload in &workloads {
        let mut replica_change = None;
        match workload.replica_policy {
            Some(ReplicaPolicy::Topology) => {
                readings.note_replicas_evaluated(&workload.name);
                match replicas_for_ready_nodes(ready_nodes) {
                    Some(target) => {
                        readings.observe_replicas(&workload.name, target, SOURCE_DERIVED);
                        if workload.replicas != Some(target) {
                            replica_change = Some(target);
                        }
                    }
                    None => {
                        if let Some(declared) = workload.replicas {
                            readings.observe_replicas(&workload.name, declared, SOURCE_SEED);
                        }
                    }
                }
            }
            // 队列这条律的输入是每副副本自己报的队，不是集群的节点数。
            Some(ReplicaPolicy::Queue) => {
                readings.note_replicas_evaluated(&workload.name);
                let mut queues = Vec::new();
                if let Some(http) = lane_http {
                    for address in lane_addresses.get(&workload.name).into_iter().flatten() {
                        if let Some(queue) = read_lane(http, address).await {
                            queues.push(queue);
                        }
                    }
                }
                let declared = workload.replicas.unwrap_or(MIN_REPLICAS);
                let floor = if workload.site_floor {
                    (ready_site_count(&nodes) as u64).max(MIN_REPLICAS)
                } else {
                    MIN_REPLICAS
                };
                let reading = replicas_for_the_queue_with_floor(&queues, declared, floor);
                readings.observe_queue(&workload.name, reading);
                match reading.replicas {
                    Some(target) => {
                        readings.observe_replicas(&workload.name, target, SOURCE_DERIVED);
                        if workload.replicas != Some(target) {
                            replica_change = Some(target);
                        }
                    }
                    None => readings.observe_replicas(&workload.name, declared, SOURCE_SEED),
                }
            }
            None => {}
        }
        // Startup budgets follow the longest successful start in the window,
        // never below the budget already declared.
        let mut startup_changes = BTreeMap::new();
        if workload.startup_policy {
            for container in &workload.containers {
                let Some(probe) = container.startup_probe else {
                    continue;
                };
                readings.note_startup_evaluated(&workload.name, &container.name);
                match window.longest_startup(&workload.key(container)) {
                    Some(secs) => {
                        let target = startup_failure_threshold(
                            secs,
                            probe.period_secs,
                            probe.failure_threshold,
                        );
                        readings.observe_startup(
                            &workload.name,
                            &container.name,
                            target,
                            SOURCE_DERIVED,
                        );
                        if target != probe.failure_threshold {
                            startup_changes.insert(container.name.clone(), target);
                        }
                    }
                    None => readings.observe_startup(
                        &workload.name,
                        &container.name,
                        probe.failure_threshold,
                        SOURCE_SEED,
                    ),
                }
            }
        }
        // 旧对象上遗留的容器资源声明与内存盘 sizeLimit 一律清理为 null；
        // 新渲染的对象没有这些字段，这里就什么都不做。
        let mut cleanup_containers = std::collections::BTreeSet::new();
        for container in &workload.containers {
            let key = workload.key(container);
            evaluated += 1;
            readings.note_evaluated(&workload.name, &container.name);
            readings.observe_samples(&workload.name, &container.name, window.samples(&key));
            if container.declares_resources {
                cleanup_containers.insert(container.name.clone());
            }
        }
        let mut cleanup_shm = std::collections::BTreeSet::new();
        for volume in &workload.shm {
            evaluated += 1;
            cleanup_shm.insert(volume.volume.clone());
        }
        let Some(body) = patch_body(
            workload,
            &cleanup_containers,
            &cleanup_shm,
            &startup_changes,
            replica_change,
        ) else {
            continue;
        };
        let body = body.to_string();
        match kubectl(&[
            "patch",
            kind_arg(&workload.kind),
            &workload.name,
            "-n",
            ns,
            "--type",
            // 必须是 strategic：JSON merge patch 会把 `containers` 整个数组换掉，
            // 一次清理就会连镜像、命令、探针一起抹掉。strategic 按 `name` 合并。
            "strategic",
            "-p",
            &body,
        ])
        .await
        {
            Ok(_) => {
                patched += cleanup_containers.len()
                    + cleanup_shm.len()
                    + startup_changes.len()
                    + usize::from(replica_change.is_some());
                debug!(
                    kind = %workload.kind,
                    workload = %workload.name,
                    containers = cleanup_containers.len(),
                    volumes = cleanup_shm.len(),
                    "workload resources: patched"
                );
            }
            Err(e) => {
                warn!(
                    kind = %workload.kind,
                    workload = %workload.name,
                    error = %e,
                    "workload resources: the patch was refused; the declaration is left as it was"
                );
            }
        }
    }

    if usage_unreadable {
        return Err(
            "no container usage was readable this round; usage samples were left as they were"
                .to_string(),
        );
    }

    Ok(RoundSummary { evaluated, patched })
}

/// 起这条回路。
///
/// 只在跑构建那个进程上起（与卷容量回路同一条角色前提）：它既是进程里唯一
/// 有 `kubectl` 与这套 RBAC 的那一个，也是唯一一个 patch 自己 Deployment
/// 不会把另一个人踢下去的进程。
///
/// `lane_http` 是装配层发布的那一个出站客户端：本回路要问每副执行器副本
/// 自己的 `/lane`，而「出站客户端只由一条路造」这条约束对它是同一句话。
/// 装配层没发布时队列那条法拿不到读数，回路其余部分照跑。
pub fn spawn_workload_resources_loop(
    readings: std::sync::Arc<WorkloadResourcesReadings>,
    lane_http: Option<std::sync::Arc<dyn cog_core::HttpClient>>,
    shutdown: ShutdownSignal,
) -> Option<tokio::task::JoinHandle<()>> {
    let interval = std::env::var(INTERVAL_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_INTERVAL_SECS)
        .max(MIN_INTERVAL_SECS);
    let path = window_path();
    Some(cog_core::loop_health::spawn(
        LOOP,
        cog_core::loop_health::Cadence::Periodic(Duration::from_secs(interval)),
        shutdown.clone(),
        move |beat| {
            let shutdown = shutdown.clone();
            let readings = readings.clone();
            let lane_http = lane_http.clone();
            let path = path.clone();
            async move {
                let mut window = Window::load(&path);
                let mut ticker = tokio::time::interval(Duration::from_secs(interval));
                loop {
                    beat.beat();
                    tokio::select! {
                        // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
                        _ = ticker.tick() => {}
                        _ = shutdown.wait() => break,
                    }
                    let ns = namespace();
                    let now = now_unix();
                    match round(
                        &mut window,
                        &readings,
                        &ns,
                        now,
                        interval,
                        lane_http.as_deref(),
                    )
                    .await
                    {
                        Ok(summary) => info!(
                            evaluated = summary.evaluated,
                            patched = summary.patched,
                            "workload resources: round complete"
                        ),
                        Err(e) => {
                            warn!(error = %e, "workload resources: round read nothing usable")
                        }
                    }
                    // 窗口落盘无论这一拍成败：这一拍读到的样本在下一次进程
                    // 重启后仍然算数，而一次读失败不该清空七天的历史。
                    if let Err(e) = window.save(&path) {
                        warn!(path = %path.display(), error = %e, "workload resources: the sample window could not be saved");
                    }
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(cpu: u64, memory: u64) -> Sample {
        Sample {
            at: 0,
            cpu_millicores: cpu,
            memory_bytes: memory,
        }
    }

    /// metrics-server 的读数是字符串数量（例如 `12m`、`100Mi`）。内存读作 0 的那几格
    /// 要丢掉：那是「这一刻没读到」，不是「这个容器不用内存」。
    #[test]
    fn metrics_server_usage_becomes_samples() {
        let payload = serde_json::json!({
            "items": [
                {
                    "metadata": {"name": "executor-0", "namespace": "cogneva"},
                    "containers": [
                        {"name": "sandbox-executor", "usage": {"cpu": "12m", "memory": "100Mi"}},
                        {"name": "no-workset", "usage": {"cpu": "3m", "memory": "0"}}
                    ]
                },
                {
                    "metadata": {"name": "elsewhere-0", "namespace": "other"},
                    "containers": [
                        {"name": "c", "usage": {"cpu": "1", "memory": "1Gi"}}
                    ]
                }
            ]
        });
        let usage = parse_metrics_pods(&payload, "cogneva");
        let containers = usage
            .get("executor-0")
            .expect("this namespace's pod is kept");
        assert_eq!(
            containers.get("sandbox-executor"),
            Some(&sample(12, 100 * 1024 * 1024))
        );
        assert!(
            !containers.contains_key("no-workset"),
            "内存为 0 的格子不是样本：留它会把这个容器的 p95 拉到地板"
        );
        assert!(
            !usage.contains_key("elsewhere-0"),
            "只收本命名空间的 Pod：别的命名空间的容器不归这条律管"
        );
    }

    #[test]
    fn the_window_drops_samples_older_than_seven_days() {
        let now = WINDOW_SECS + 100;
        let mut window = Window::default();
        window.push(
            "Deployment/a/c",
            Sample {
                at: 1,
                ..sample(1, 1)
            },
            1,
        );
        window.push(
            "Deployment/a/c",
            Sample {
                at: now,
                ..sample(2, 2)
            },
            now,
        );
        assert_eq!(window.samples("Deployment/a/c"), 1);
    }

    #[test]
    fn a_persisted_window_survives_a_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("window.json");
        let mut window = Window::default();
        let now = WINDOW_SECS + 1000;
        for step in 0..12u64 {
            window.push(
                "Deployment/a/c",
                Sample {
                    at: now - 100 + step * DEFAULT_INTERVAL_SECS,
                    cpu_millicores: 100,
                    memory_bytes: 64 * 1024 * 1024,
                },
                now,
            );
        }
        window.save(&path).unwrap();
        let loaded = Window::load(&path);
        assert_eq!(loaded.samples("Deployment/a/c"), 12);
    }

    /// Replicas are a function of the live failure domains: one node cannot
    /// lose a replica and still serve, so it gets one; two or more get two,
    /// because a second copy on a third node buys no new failure domain.
    #[test]
    fn a_workload_replicas_follow_the_ready_node_count() {
        assert_eq!(replicas_for_ready_nodes(0), None);
        assert_eq!(replicas_for_ready_nodes(1), Some(1));
        assert_eq!(replicas_for_ready_nodes(2), Some(2));
        assert_eq!(replicas_for_ready_nodes(9), Some(2));

        let nodes = json!({
            "items": [
                {"status": {"conditions": [{"type": "Ready", "status": "True"}]}},
                {"status": {"conditions": [{"type": "Ready", "status": "False"}]}},
            ]
        });
        assert_eq!(ready_node_count(&nodes), 1);

        let mut spec = workload("Deployment", "gateway");
        spec.replica_policy = Some(ReplicaPolicy::Topology);
        spec.replicas = Some(1);
        let body = patch_body(
            &spec,
            &std::collections::BTreeSet::new(),
            &std::collections::BTreeSet::new(),
            &BTreeMap::new(),
            Some(2),
        )
        .expect("a replica move is a patch");
        assert_eq!(body.pointer("/spec/replicas"), Some(&json!(2)));
        assert!(
            body.pointer("/spec/template").is_none(),
            "a scale must not carry an empty pod template: {body}"
        );
    }

    /// 一副副本自报的队，写成测试用的那个形状。
    fn queue(lanes: Option<usize>, holding: usize, waiting: usize) -> LaneQueue {
        LaneQueue {
            lanes,
            holding,
            waiting,
        }
    }

    // proves: sandboxExecutor.replicas
    /// 执行器的副本数跟队走：需求是一副副本一条位子，涨是即时的。
    ///
    /// 这是登记表里 `sandboxExecutor.replicas` 那条 `derived` 的判据：把队的输入
    /// 换掉，目标必须跟着换。两副副本各两条位子、各占两个人的时候一共四条位子，
    /// 四条位子上四个人正好装得下；再多两个人在等，就需要第三副。
    #[test]
    fn a_workload_replicas_follow_the_executor_queue() {
        let busy = [queue(Some(2), 2, 0), queue(Some(2), 2, 0)];
        let target = replicas_for_the_queue(&busy, 1);
        assert_eq!(target.replicas, Some(2), "四条位子四个人：两副够");
        assert_eq!(target.answered, 2);
        assert_eq!(target.holding, 4);
        assert_eq!(target.waiting, 0);

        let swamped = [queue(Some(2), 2, 2), queue(Some(2), 2, 2)];
        let target = replicas_for_the_queue(&swamped, 2);
        assert_eq!(target.replicas, Some(4), "八个人、每副两条位子：四副");
        assert_eq!(target.waiting, 4);

        // 一副副本的位子数变了，目标跟着变：同样八个人，每条三位的副本要三副。
        let wider = [queue(Some(3), 4, 4)];
        assert_eq!(replicas_for_the_queue(&wider, 1).replicas, Some(3));

        // 没有人用执行面：一副副本，不是零副——零副是把面关掉，不是扩容结论。
        let idle = [queue(Some(2), 0, 0)];
        assert_eq!(
            replicas_for_the_queue(&idle, 1).replicas,
            Some(1),
            "空队停在一副副本"
        );
    }

    /// 一副副本的对外读数里，按余量算的队与编译位子的队一样算数：只数位子，
    /// 命令全在等余量的副本就会读成闲着，而它正把工作挡住——挡住正是要加副本
    /// 的读数。旧一版执行器不报这一格时只数位子，不把没报读成零。
    #[test]
    fn commands_waiting_for_room_count_in_the_queue_the_scaler_reads() {
        let with_room = cog_core::BuildLaneReading {
            capacity: Some(2),
            holding: vec![cog_core::LaneHolder {
                agent: "builder".into(),
                held_ms: 10,
            }],
            waiting: Vec::new(),
            room: Some(cog_core::RoomQueue {
                running: 2,
                waiting: 4,
            }),
        };
        assert_eq!(
            lane_queue(&with_room),
            queue(Some(2), 3, 4),
            "编译位子上的一位与余量上的两位是同一副副本上在跑的工作"
        );
        // 七份工作、一副两条位子：四副。
        assert_eq!(
            replicas_for_the_queue(&[lane_queue(&with_room)], 1).replicas,
            Some(4)
        );

        // 同一副副本，旧一版不报余量：读出来只有一个人在跑，目标一副。
        let silent = cog_core::BuildLaneReading {
            room: None,
            ..with_room
        };
        assert_eq!(lane_queue(&silent), queue(Some(2), 1, 0));
        assert_eq!(
            replicas_for_the_queue(&[lane_queue(&silent)], 1).replicas,
            Some(1)
        );
    }

    /// 读数面上的一个系列：名字、标签里的工作负载与值。
    async fn series(readings: &WorkloadResourcesReadings, name: &str) -> Vec<(String, f64)> {
        readings
            .collect_metrics("D?")
            .await
            .expect("the replica readings are collected")
            .into_iter()
            .filter(|metric| metric.name == name)
            .map(|metric| {
                let workload = metric
                    .labels
                    .get(WORKLOAD_LABEL)
                    .cloned()
                    .unwrap_or_default();
                (workload, metric.value)
            })
            .collect()
    }

    /// 承载量是读数：每副本实测量出来的位子数乘目标副本数，扩出来盖得住这一拍的需求。
    ///
    /// 判据是「换输入，值跟着变」：同一千份活，一副八条位子与一副十六条位子读出两个
    /// 不同的承载量，而两个都不小于在跑加在等。谁把它换成一个人拍的数，这条当场红。
    #[tokio::test]
    async fn the_capacity_is_the_measured_slots_times_the_target() {
        let readings = WorkloadResourcesReadings::new();
        let narrow = replicas_for_the_queue(&[queue(Some(8), 600, 400)], 1);
        assert_eq!(narrow.replicas, Some(125), "一千份活，每副八条位子");
        readings.observe_queue("sandbox-executor", narrow);
        let published = series(&readings, LANE_CAPACITY_METRIC).await;
        assert_eq!(
            published,
            vec![("sandbox-executor".to_string(), 1_000.0)],
            "8 条位子 × 125 副"
        );
        assert!(
            published[0].1 >= (narrow.holding + narrow.waiting) as f64,
            "扩出来的承载量盖不住这一拍在跑加在等，就是把活留在了队里"
        );

        let wide = replicas_for_the_queue(&[queue(Some(16), 600, 400)], 1);
        assert_eq!(wide.replicas, Some(63), "同样的活，一副十六条位子进一位");
        readings.observe_queue("sandbox-executor", wide);
        let published = series(&readings, LANE_CAPACITY_METRIC).await;
        assert_eq!(published[0].1, 16.0 * 63.0, "16 条位子 × 63 副");
        assert!(
            published[0].1 >= (wide.holding + wide.waiting) as f64,
            "除不尽时进的那一位要出现在承载量上"
        );
    }

    /// 此刻的位子按副逐个相加；没有一副答得上话时，容量不发零。
    ///
    /// 「一份都没量到」与「量到就是零」在页面上不能是同一个数：前者靠 answered 为 0
    /// 说，后者只能在真读到零位子时说——而零位子的副本本来就不进除数。
    #[tokio::test]
    async fn slots_add_up_across_replicas_and_an_unanswered_round_publishes_no_capacity() {
        let readings = WorkloadResourcesReadings::new();
        let mixed = replicas_for_the_queue(&[queue(Some(4), 1, 0), queue(Some(8), 1, 0)], 2);
        assert_eq!(mixed.slots, 12, "4 + 8：此刻的容量是两副之和");
        assert_eq!(mixed.lanes_per_replica, Some(8), "除数是更宽的那一副");
        readings.observe_queue("sandbox-executor", mixed);
        assert_eq!(
            series(&readings, LANE_SLOTS_METRIC).await,
            vec![("sandbox-executor".to_string(), 12.0)]
        );

        let silent = replicas_for_the_queue(&[queue(None, 5, 5)], 3);
        readings.observe_queue("sandbox-executor", silent);
        assert!(
            series(&readings, LANE_CAPACITY_METRIC).await.is_empty(),
            "一副都没答上话时承载量不是一个数，更不是零"
        );
        assert!(series(&readings, LANE_SLOTS_METRIC).await.is_empty());
        assert_eq!(
            series(&readings, REPLICA_LANE_READINGS_METRIC).await,
            vec![("sandbox-executor".to_string(), 0.0)],
            "读者靠 answered = 0 看出这一拍没读到队"
        );
    }

    /// 队空了不一次收回：每一阵浪的尾巴都收一次，就是每一阵浪都滚一次 Pod。
    #[test]
    fn a_queue_that_empties_loses_one_replica_a_beat() {
        let empty = [queue(Some(2), 0, 0)];
        assert_eq!(
            replicas_for_the_queue(&empty, 4).replicas,
            Some(3),
            "四副收到一副要四拍，不是一拍"
        );
        assert_eq!(replicas_for_the_queue(&empty, 1).replicas, Some(1));
        // 涨没有同样的一拍一步：队排起来就是现在需要。
        let swamped = [queue(Some(2), 3, 9)];
        assert_eq!(replicas_for_the_queue(&swamped, 1).replicas, Some(6));
    }

    /// 一副副本都没答、或者答不出位子数：没有目标，读数里只有失败。
    #[test]
    fn a_queue_nobody_could_read_has_no_target() {
        let nothing = replicas_for_the_queue(&[], 3);
        assert_eq!(nothing.replicas, None);
        assert_eq!(nothing.answered, 0);
        let silent = replicas_for_the_queue(&[queue(None, 5, 5)], 3);
        assert_eq!(silent.replicas, None);
        assert_eq!(silent.answered, 0);
        assert_eq!(
            (silent.holding, silent.waiting),
            (5, 5),
            "答不出位子数不代表它的队不存在：读到的仍然摆出来，只是不算目标"
        );
    }

    // proves: healthProbes.appStartup.failureThreshold
    // proves: healthProbes.claimStoreStartup.failureThreshold
    /// The startup budget covers the longest start that actually reached
    /// Ready, with headroom, and never goes below what the object already
    /// declared: a start too slow for the budget cannot be observed as a
    /// sample, so shrinking is how this loop would kill its own evidence.
    #[test]
    fn the_startup_budget_follows_the_longest_measured_start() {
        // 323 s at a 5 s probe: 78 attempts with 20% headroom.
        assert_eq!(startup_failure_threshold(323, 5, 1), 78);
        // A start that grows answers a larger budget on the next beat.
        assert!(startup_failure_threshold(520, 5, 1) > 78);
        // The declared budget is a floor.
        assert_eq!(startup_failure_threshold(10, 5, 120), 120);
        // No probe period, no arithmetic to do.
        assert_eq!(startup_failure_threshold(323, 0, 120), 120);

        let mut window = Window::default();
        window.push_startup("Deployment/gateway/app", 323, 10);
        window.push_startup("Deployment/gateway/app", 323, 20);
        assert_eq!(window.longest_startup("Deployment/gateway/app"), Some(323));
        window.push_startup("Deployment/gateway/app", 520, 30);
        assert_eq!(
            window.longest_startup("Deployment/gateway/app"),
            Some(520),
            "the next beat reads the longer start"
        );

        let mut spec = workload("Deployment", "gateway");
        spec.startup_policy = true;
        spec.containers[0].startup_probe = Some(StartupProbe {
            period_secs: 5,
            failure_threshold: 120,
        });
        let body = patch_body(
            &spec,
            &std::collections::BTreeSet::new(),
            &std::collections::BTreeSet::new(),
            &BTreeMap::from([("c".to_string(), 150)]),
            None,
        )
        .expect("a startup budget move is a patch");
        assert_eq!(
            body.pointer("/spec/template/spec/containers/0/startupProbe/failureThreshold"),
            Some(&json!(150))
        );
    }

    /// A pod that never became Ready is not a measurement of how long a start
    /// takes; a Ready one is, from start to the transition that says so.
    #[test]
    fn only_a_ready_pod_measures_a_start() {
        let ready = json!({
            "status": {
                "startTime": "2026-11-13T10:00:00Z",
                "conditions": [{
                    "type": "Ready",
                    "status": "True",
                    "lastTransitionTime": "2026-11-13T10:05:23Z"
                }]
            }
        });
        assert_eq!(pod_ready_secs(&ready), Some(323));
        let not_ready = json!({
            "status": {
                "startTime": "2026-11-13T10:00:00Z",
                "conditions": [{"type": "Ready", "status": "False"}]
            }
        });
        assert_eq!(pod_ready_secs(&not_ready), None);
    }

    #[test]
    fn quantities_round_trip_through_the_wire_format() {
        assert_eq!(parse_cpu_millicores("500m"), Some(500));
        assert_eq!(parse_cpu_millicores("2"), Some(2000));
        assert_eq!(parse_cpu_millicores("0.5"), Some(500));
        assert_eq!(parse_cpu_millicores("1000000n"), Some(1));
        assert_eq!(parse_cpu_millicores("1e30"), None);
        assert_eq!(parse_memory_bytes("1e30Gi"), None);
        assert_eq!(parse_memory_bytes("512Mi"), Some(512 * 1024 * 1024));
        assert_eq!(parse_memory_bytes("1Gi"), Some(1024 * 1024 * 1024));
        assert_eq!(parse_memory_bytes("64Mi"), Some(64 * 1024 * 1024));
    }

    /// 标记上的词决定哪条律：`topology` 读节点，`queue` 读每副副本的队；没有
    /// 标记就是没有律。写错了词不会响亮失败，只会让那个对象不动。
    #[test]
    fn the_replica_policy_annotation_names_the_law() {
        let policy = |annotation: &str| {
            let list = json!({
                "items": [{
                    "kind": "StatefulSet",
                    "metadata": {
                        "name": "cogneva-sandbox-executor",
                        "annotations": {REPLICA_POLICY_ANNOTATION: annotation},
                    },
                    "spec": {
                        "replicas": 1,
                        "template": {"spec": {"containers": [{"name": "c"}]}},
                    },
                }]
            });
            parse_workloads(&list)
                .into_iter()
                .next()
                .and_then(|spec| spec.replica_policy)
        };
        assert_eq!(
            policy(REPLICA_POLICY_TOPOLOGY),
            Some(ReplicaPolicy::Topology)
        );
        assert_eq!(policy(REPLICA_POLICY_QUEUE), Some(ReplicaPolicy::Queue));
        assert_eq!(policy("something-else"), None);
    }

    fn workload(kind: &str, name: &str) -> WorkloadSpec {
        WorkloadSpec {
            kind: kind.to_string(),
            name: name.to_string(),
            containers: vec![ContainerSpec {
                name: "c".to_string(),
                init: false,
                declares_resources: true,
                startup_probe: None,
            }],
            shm: Vec::new(),
            replicas: Some(1),
            replica_policy: None,
            startup_policy: false,
            site_floor: false,
        }
    }

    #[test]
    fn a_deployment_patch_lands_under_the_pod_template() {
        let mut cleanup = std::collections::BTreeSet::new();
        cleanup.insert("c".to_string());
        let body = patch_body(
            &workload("Deployment", "gateway"),
            &cleanup,
            &std::collections::BTreeSet::new(),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        assert_eq!(
            body.pointer("/spec/template/spec/containers/0/name")
                .and_then(Value::as_str),
            Some("c")
        );
        assert_eq!(
            body.pointer("/spec/template/spec/containers/0/resources"),
            Some(&Value::Null),
            "container declarations are cleared, never written"
        );
    }

    #[test]
    fn a_cronjob_patch_lands_under_the_job_template() {
        let mut cleanup = std::collections::BTreeSet::new();
        cleanup.insert("c".to_string());
        let body = patch_body(
            &workload("CronJob", "cogneva-backup"),
            &cleanup,
            &std::collections::BTreeSet::new(),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        assert!(body
            .pointer("/spec/jobTemplate/spec/template/spec/containers/0/resources")
            .is_some());
        assert!(body.pointer("/spec/template").is_none());
    }

    #[test]
    fn the_evaluation_counter_keeps_time_when_the_target_does_not_move() {
        // 这条证明的是「拍子在走」：目标完全相同，求值计数仍然每拍加一。
        let readings = WorkloadResourcesReadings::new();
        for _ in 0..3 {
            readings.note_evaluated("gateway", "cogneva");
            readings.observe_samples("gateway", "cogneva", 24);
        }
        assert_eq!(readings.evaluations("gateway", "cogneva"), 3);
    }

    /// 节点数不变时副本目标不变，拍子仍然在走。
    #[test]
    fn the_replica_beat_counts_even_when_the_node_count_does_not_move() {
        let readings = WorkloadResourcesReadings::new();
        for expected in 1..=2 {
            readings.note_replicas_evaluated("gateway");
            readings.observe_replicas("gateway", 2, SOURCE_DERIVED);
            assert_eq!(readings.replica_evaluations("gateway"), expected);
        }
    }

    /// 最长启动时间不变时预算不变，拍子仍然在走。
    #[test]
    fn the_startup_beat_counts_even_when_the_longest_start_does_not_move() {
        let readings = WorkloadResourcesReadings::new();
        for expected in 1..=2 {
            readings.note_startup_evaluated("gateway", "cogneva");
            readings.observe_startup("gateway", "cogneva", 78, SOURCE_DERIVED);
            assert_eq!(readings.startup_evaluations("gateway", "cogneva"), expected);
        }
    }

    #[test]
    fn a_pod_resolves_through_its_replicaset_to_the_deployment() {
        let mut replicasets = HashMap::new();
        replicasets.insert("gateway-abc".to_string(), "gateway".to_string());
        let pod = json!({
            "metadata": {"ownerReferences": [{"kind": "ReplicaSet", "name": "gateway-abc"}]}
        });
        assert_eq!(
            pod_workload(&pod, &replicasets, &HashMap::new()),
            Some(("Deployment".to_string(), "gateway".to_string()))
        );
    }

    #[test]
    fn a_cronjob_pod_resolves_through_its_job() {
        let mut jobs = HashMap::new();
        jobs.insert(
            "cogneva-backup-123".to_string(),
            "cogneva-backup".to_string(),
        );
        let pod = json!({
            "metadata": {"ownerReferences": [{"kind": "Job", "name": "cogneva-backup-123"}]}
        });
        assert_eq!(
            pod_workload(&pod, &HashMap::new(), &jobs),
            Some(("CronJob".to_string(), "cogneva-backup".to_string()))
        );
    }

    #[test]
    fn legacy_shm_size_limit_is_cleaned_without_writing_a_new_bound() {
        let list = json!({"items": [{
            "kind": "Deployment",
            "metadata": {"name": "crawl4ai"},
            "spec": {"template": {"spec": {
                "containers": [{
                    "name": "crawl4ai",
                    "resources": {"limits": {"memory": "2Gi"}},
                }],
                "volumes": [{
                    "name": "shm",
                    "emptyDir": {"medium": "Memory", "sizeLimit": "1Gi"},
                }],
            }}},
        }]});
        let workload = parse_workloads(&list).remove(0);
        assert_eq!(workload.shm.len(), 1);
        assert_eq!(workload.shm[0].volume, "shm");
        let mut cleanup_shm = std::collections::BTreeSet::new();
        cleanup_shm.insert("shm".to_string());
        let body = patch_body(
            &workload,
            &std::collections::BTreeSet::new(),
            &cleanup_shm,
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        assert_eq!(
            body.pointer("/spec/template/spec/volumes/0/emptyDir/sizeLimit"),
            Some(&Value::Null),
            "the old sizeLimit is removed; the node allocatable is the only hard bound"
        );
    }

    #[test]
    fn percentile_stays_exact_on_large_values() {
        assert_eq!(percentile(&[1, 2, 3], 100), Some(3));
        assert_eq!(percentile(&[1, 2, 3], u64::MAX), Some(3));
    }

    #[test]
    fn the_site_floor_keeps_one_replica_per_ready_site() {
        let idle = [queue(Some(4), 0, 0)];
        assert_eq!(
            replicas_for_the_queue_with_floor(&idle, 1, 1).replicas,
            Some(1)
        );
        assert_eq!(
            replicas_for_the_queue_with_floor(&idle, 1, 2).replicas,
            Some(2)
        );
        let busy = [queue(Some(2), 0, 10)];
        // Ten waiting over two lanes each is five replicas; the floor of two
        // does not hold it down.
        assert_eq!(
            replicas_for_the_queue_with_floor(&busy, 1, 2).replicas,
            Some(5)
        );
        let huge = [
            LaneQueue {
                lanes: Some(1),
                holding: usize::MAX,
                waiting: usize::MAX,
            },
            LaneQueue {
                lanes: Some(1),
                holding: usize::MAX,
                waiting: usize::MAX,
            },
        ];
        let reading = replicas_for_the_queue_with_floor(&huge, 1, 1);
        assert_eq!(reading.replicas, Some(u64::MAX));
        assert_eq!(reading.slots, 2);
    }

    /// Sites are counted by label and only on Ready nodes: two nodes in one
    /// site are one failure domain, and a NotReady node's site is not a place
    /// a workload can be kept.
    #[test]
    fn the_site_count_reads_distinct_labels_of_ready_nodes() {
        let nodes = serde_json::json!({"items": [
            {"metadata": {"labels": {"cogneva.site": "server"}}, "status": {"conditions": [{"type": "Ready", "status": "True"}]}},
            {"metadata": {"labels": {"cogneva.site": "server"}}, "status": {"conditions": [{"type": "Ready", "status": "True"}]}},
            {"metadata": {"labels": {"cogneva.site": "worker"}}, "status": {"conditions": [{"type": "Ready", "status": "True"}]}},
            {"metadata": {"labels": {"cogneva.site": "worker"}}, "status": {"conditions": [{"type": "Ready", "status": "False"}]}}
        ]});
        assert_eq!(ready_site_count(&nodes), 2);
        assert_eq!(ready_site_count(&serde_json::json!({"items": []})), 0);
        let unlabelled = serde_json::json!({"items": [
            {"status": {"conditions": [{"type": "Ready", "status": "True"}]}}
        ]});
        assert_eq!(ready_site_count(&unlabelled), 1);
    }
}
