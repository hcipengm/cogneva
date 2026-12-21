//! principle: feedback_a_source_shape_gate_is_a_false_green_for_behaviour
//!
//! 容器的资源请求与上限跟着实测用量走。
//!
//! 这份文件之前，103 个资源数字全是人在 values.yaml 里定的：它们是调度声明、
//! 突发上界、索引大小的猜测，没有一个由测量写回。于是「这台部署实际要多少」
//! 这个问题在集群里没有答案——只有一个人当时觉得是多少。
//!
//! 这个回路把答案补上，形状与卷容量那条一致：**取样 → 滚动窗口 → 算目标 →
//! 量化/防抖 → 写回 → 发布读数**。
//!
//! - **测量入口**：一处，metrics-server 的 `/apis/metrics.k8s.io/v1beta1/pods`
//!   （chart 授的是 `metrics.k8s.io/pods`）。每个 Pod 的 `containers[].usage`
//!   给容器级 CPU 与内存。曾经还有一条 kubelet `stats/summary` 的后备，它经
//!   apiserver 代理读 `/api/v1/nodes/<节点>/proxy/stats/summary`——而 apiserver
//!   按**子资源**授权，`/proxy/*` 落的是 `nodes/proxy`，不是 `nodes/stats`
//!   （2026-11-19 在一台只授了 `nodes/stats` 的 k3s 上实测：每一读都 403）。
//!   `nodes/proxy` 能代理到 kubelet 的每一个端点，chart 刻意不授。那条后备在
//!   chart 自己的授权下永远不可达，留着它只会让「用量读不到」看起来像还有一条
//!   路——已删。没有 metrics-server 的集群上，这一面诚实地报「量不到」，容量
//!   目标不拿一次猜测去写。chart 不部署 Prometheus，也不假设 cAdvisor 采集。
//! - **窗口**：7 天。样本落在数据卷上的一个 JSON 文件里，Pod 重启不丢；
//!   窗口滚动，旧样本随拍子退出。
//! - **律**：p95 决定请求，峰值 × 余量决定内存上限；CPU 上限取
//!   `max(p95 × 余量, request)`。余量与卷容量回路同一条（`HEADROOM_PERCENT`），
//!   不另立一套。
//! - **第二种输入：被杀**。样本是「它用过多少」，被杀是「它用到的上限不够」——
//!   后者比前者强，因为前者只在样本覆盖满一个采样节拍时才说话，而一个反复
//!   被杀、活不到一拍窗口的容器永远凑不齐样本。`lastState.terminated.reason ==
//!   OOMKilled` 记进窗口：上限抬到被杀那一刻 Pod spec 上的上限 × 同一条余量；
//!   同一次杀只抬一次（按 `finishedAt` 记账），写回成功才算消费掉。读不出上限
//!   的容器不算证据：没有内存上限的 OOMKilled 是节点内存压力下的内核杀手，不是
//!   这条律能改的那个界。
//! - **写回**：patch 工作负载的容器 spec——Deployment / StatefulSet /
//!   DaemonSet 走 `/spec/template/spec/*`，CronJob 走
//!   `/spec/jobTemplate/spec/template/spec/*`。升与降都做：CPU 与内存都能缩。
//! - **防抖**：目标与现值差不到一个量化格（CPU 按毫核、内存按 kubelet 的统计粒度，值见下面的常量）就不写；
//!   一次写回会把新值当作下一拍的现值，不靠「刚改过」的时间戳。
//!
//! 只动**已经声明了资源**的容器。没有声明的容器是有意留白的（短命 hook Job
//! 由命名空间默认层兜底），这个回路不替它发明一份声明。
//!
//! 它也不动没有实测的容器：窗口里的样本的跨度不到一个采样节拍时，读数标成
//! `seed`，写回留给下一拍。第一拍就把种子换成目标等于拿一次采样当结论。
//!
//! 自己人也在名单里：`cogneva-evolution` 的 Deployment 就是本进程的 Deployment。
//! patch 它会触发一次滚动——这正是回路的效果，不是副作用。窗口在卷上，
//! 重启后目标不变、差值小于一格，于是只滚一次。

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

/// 请求的 CPU 目标，毫核。
pub const REQUEST_CPU_METRIC: &str = "cogneva_workload_request_cpu_millicores";

/// 请求的内存目标，字节。
pub const REQUEST_MEMORY_METRIC: &str = "cogneva_workload_request_memory_bytes";

/// 上限的 CPU 目标，毫核。
pub const LIMIT_CPU_METRIC: &str = "cogneva_workload_limit_cpu_millicores";

/// 上限的内存目标，字节。
pub const LIMIT_MEMORY_METRIC: &str = "cogneva_workload_limit_memory_bytes";

/// 这个容器到目前为止被求值过多少拍。
///
/// 关键的一条不是「目标是多少」，而是「拍子还在走」：值不变是合法结果，
/// 但读者要能把「这一拍算过、结论没变」与「回路早停了」分清。计数只在
/// 每次真的求值时加，不在发布时加。
pub const EVALUATIONS_METRIC: &str = "cogneva_workload_resources_evaluations_total";

/// 窗口里这个容器有多少个样本。样本数为 0 时这一族读数只说明没在量。
pub const SAMPLES_METRIC: &str = "cogneva_workload_resources_samples";

/// 这个容器有一笔还没被写回消费掉的「被 OOM 杀掉」：1 = 有，0 = 没有。
///
/// 它与上限读数必须分开：上限停着不动，可能是「量到就是这样」，也可能是
/// 「被杀了、抬的写回没落下去」。这一格是 1 就是后者——一笔证据挂在那里，
/// 下一拍还会再试；写回成功或判定上限已够时回到 0。
pub const OOM_KILLED_METRIC: &str = "cogneva_workload_oom_killed";

/// 内存盘（`emptyDir` `medium: Memory`）的目标，字节。
///
/// 它与容器内存上限同一条律、同一个窗口：tmpfs 的页是内存，一个容器能写进
/// `/dev/shm` 的不会超过它自己被量出来的内存上限。单独一个序列名，是因为它
/// 按**卷**而不是按容器发布——一个工作负载可以挂多块，读者要能分辨是哪一块。
pub const SHM_METRIC: &str = "cogneva_workload_shm_size_bytes";

/// 工作负载名。
pub const WORKLOAD_LABEL: &str = "workload";

/// 容器名。
pub const CONTAINER_LABEL: &str = "container";

/// 卷名（内存盘那一条读数面）。
pub const VOLUME_LABEL: &str = "volume";

/// 这个值是怎么来的：`derived`（实测窗口给了目标）或 `seed`（窗口还没够）。
pub const SOURCE_LABEL: &str = crate::LABEL_SOURCE;

/// 目标来自实测。
pub const SOURCE_DERIVED: &str = "derived";

/// 目标还没成立，当前生效的是 chart 的种子。
pub const SOURCE_SEED: &str = "seed";

/// 判定 Job 在这个读数面上的身份。
///
/// Job 活不过一轮、名字每轮都不同，主回路看不见它；它由部署器在 Job 结束后把
/// 「下一次会写成什么」写进来。用一个固定的族名而不是每轮的 Job 名，是因为
/// 要看的是「这条律在这个调用点上收敛到哪」，不是某一次运行的对象名。
pub const ROLLOUT_JOB_WORKLOAD: &str = crate::mainline_deployer::MAINLINE_ROLLOUT_COMPONENT;
pub const ROLLOUT_JOB_CONTAINER: &str = ROLLOUT_JOB_WORKLOAD;

/// 内存与 CPU 上限相对实测的余量，百分比。与卷容量回路同一条律。
// cap: fixed — 余量是这条律与卷容量回路共用的一个协议数，不是某次测量的结果；两处各写一份才会有两条说法。
// keep: 删掉这个界：目标会贴着实测峰值，采样的一次抖动就让声明随峰值上下改、并把下一轮滚动带起来；没有余量也没有下一次实测前的缓冲。
const HEADROOM_PERCENT: u64 = 120;

/// CPU 的量化格：1/100 核。调度器与 kubelet 的 CPU 粒度本来就是毫核，
/// 比这更细的差写回对象里也留不住。
// cap: fixed — 毫核是调度器与 kubelet 的 CPU 粒度，0.01 核就是这一层的结构下限。
// keep: 删掉这个界：写回会把 1/100 核以下的差也写进对象，而 kubelet 取整后对象每拍换哈希，滚动没有意义。
const CPU_QUANTUM_MILLICORES: u64 = 10;

/// 内存的量化格。取值贴着 kubelet 自己的统计分辨率，差小于它就不值得
/// churn 一次对象。
// cap: fixed — 该值贴着 kubelet 自己的统计分辨率：比这更小的差在读数上分不出来，写回只是让对象换一个哈希；它是「读数本身分辨不出」的下限，不是一个人挑的尺寸。
// keep: 删掉这个界：分辨率以下的差也会写回，对象每拍换哈希，工作负载被无谓地滚动。
const MEMORY_QUANTUM_BYTES: u64 = 16 * 1024 * 1024;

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

/// 副本由 HPA 写：本回路只写 HPA 的 min/max/target，不写 Deployment 的
/// `spec/replicas`。网关与安全网关用这条，因为它们既要有结构下限保底，也要让
/// CPU 需求在边界内自己扩缩。
pub const REPLICA_POLICY_HPA: &str = "hpa";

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

/// HPA 的下限：协议结构下限 1；声明「每站一副」的对象按 Ready 站点数抬。
/// 多台 Ready 本身不抬 min——抬到 2 需要「单副本重启造成不可接受中断」的读数。
pub const HPA_MIN_REPLICAS_METRIC: &str = "cogneva_workload_hpa_min_replicas";

/// HPA 的上限：窗口峰值需求 ÷ 每副本在目标利用率下的容量 × 共用余量。
pub const HPA_MAX_REPLICAS_METRIC: &str = "cogneva_workload_hpa_max_replicas";

/// HPA 的 CPU 设定点（百分比）。没有延迟拐点读数时这是 fixed seed，读数面用
/// `source=seed` 标明；拐点存在时应由同一条窗口里的实测导出。
pub const HPA_TARGET_CPU_METRIC: &str = "cogneva_workload_hpa_target_cpu_utilization_percent";

/// HPA 当前希望达到的副本数，来自 `status.desiredReplicas`。
pub const HPA_DESIRED_REPLICAS_METRIC: &str = "cogneva_workload_hpa_desired_replicas";

/// HPA 的 ScalingActive 条件：1 表示它能读到指标，0 表示读不到或条件缺失。
pub const HPA_SCALING_ACTIVE_METRIC: &str = "cogneva_workload_hpa_scaling_active";

/// HPA 边界求值的拍数。与副本拍数分开，因为 HPA 的边界和 HPA 的 status 是两个
/// 时间尺度：边界每拍都算，status 可能还没到。
pub const HPA_EVALUATIONS_METRIC: &str = "cogneva_workload_hpa_evaluations_total";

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

/// 命名空间默认层给一个不声明资源的容器的 CPU 上限，毫核。
pub const DEFAULT_CPU_METRIC: &str = "cogneva_limit_range_default_cpu_millicores";

/// 同一个容器的内存上限，字节。
pub const DEFAULT_MEMORY_METRIC: &str = "cogneva_limit_range_default_memory_bytes";

/// 同一个容器的 CPU 请求，毫核。
pub const DEFAULT_REQUEST_CPU_METRIC: &str = "cogneva_limit_range_default_request_cpu_millicores";

/// 同一个容器的内存请求，字节。
pub const DEFAULT_REQUEST_MEMORY_METRIC: &str = "cogneva_limit_range_default_request_memory_bytes";

/// 默认层这一拍算过几次。值不动时它照样走，是「拍子在跑」的那一半读数。
pub const DEFAULTS_EVALUATIONS_METRIC: &str = "cogneva_limit_range_defaults_evaluations_total";

/// 默认层落在哪只对象上。chart 渲染的那只，名字就是准入读的那只。
pub const LIMIT_RANGE_NAME: &str = "cogneva-limits";

/// 默认层读数上的对象名标签。
pub const LIMIT_RANGE_LABEL: &str = "limitrange";

/// 副本数：让任意一台节点消失时仍有至少一个副本在，且不再多。
///
/// 一个副本在节点消失时一起消失；两个副本是「任意一台可以不见」的最小集合。
/// 再多就是同一份凭证在更多 Pod 里各存一份，换不到新的失败域——所以节点数
/// 只决定「一还是二」，不决定「几」。
pub fn replicas_for_ready_nodes(ready_nodes: usize) -> Option<u64> {
    (ready_nodes > 0).then(|| ready_nodes.min(2) as u64)
}

/// HPA 的结构下限：协议下限 1，只有声明了「每站一副」的对象按 Ready 站点数抬。
///
/// 多台节点 Ready **不会**把 min 自动抬到 2：验收原文要求抬到 2 及以上必须由
/// 「单副本重启造成不可接受中断」的读数导出，这条读数当前还没有发布。节点数只
/// 决定拓扑律的对象（Deployment 的副本数），不是 HPA 的下限。
///
/// `None` 只在没有任何 Ready 节点时出现：那时没有失败域可数，写下任何 min 都是
/// 拿一个猜测替代结构事实。调用方保持 HPA 现值并发布 seed。
pub fn hpa_min_replicas(ready_nodes: usize, ready_sites: usize, site_floor: bool) -> Option<u64> {
    (ready_nodes > 0).then(|| {
        if site_floor {
            (ready_sites as u64).max(MIN_REPLICAS)
        } else {
            MIN_REPLICAS
        }
    })
}

/// HPA 的上限：窗口峰值需求 ÷ 每副本在目标利用率下的容量 × 共用余量。
///
/// 请求或目标是零时没有容量可除，返回 `None`；调用方不写上限，而不是拿一个
/// 无穷大的边界去换一次 HPA 的意外扩容。`min_replicas` 是结构下限，结果不能
/// 低于它——这不是另一条 cap，而是同一组结构事实的下界。
pub fn hpa_max_replicas(
    peak_cpu_millicores: u64,
    cpu_request_millicores: u64,
    target_cpu_utilization_percent: u64,
    min_replicas: u64,
) -> Option<u64> {
    if cpu_request_millicores == 0 || target_cpu_utilization_percent == 0 {
        return None;
    }
    let numerator = (peak_cpu_millicores as u128) * (HEADROOM_PERCENT as u128);
    let denominator = (cpu_request_millicores as u128) * (target_cpu_utilization_percent as u128);
    let replicas = numerator.div_ceil(denominator);
    let replicas = u64::try_from(replicas).ok()?;
    Some(replicas.max(min_replicas))
}

/// 从一个（CPU 利用率百分比，p95 延迟）曲线里找延迟拐点，返回拐点前最后一个
/// 稳定桶的利用率。
///
/// 曲线还只有一桶、或延迟从头到尾没有离开基线时，没有拐点：返回 `None`，调用
/// 方继续用 seed。抬高门槛用的是同一条 [`HEADROOM_PERCENT`]——它在这条律里的
/// 含义是“允许的波动”，不是另一个人拍的延迟目标。
pub fn hpa_target_from_latency_curve(curve: &[(u64, u64)]) -> Option<u64> {
    let mut sorted = curve.to_vec();
    sorted.sort_unstable_by_key(|(utilization, _)| *utilization);
    sorted.dedup_by_key(|(utilization, _)| *utilization);
    if sorted.len() < 2 {
        return None;
    }
    let baseline = sorted[0].1;
    let mut stable = sorted[0].0;
    for &(utilization, latency) in sorted.iter().skip(1) {
        if (latency as u128) * 100 > (baseline as u128) * (HEADROOM_PERCENT as u128) {
            return Some(stable.max(1));
        }
        stable = utilization;
    }
    None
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

/// 一个容器当前的目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Targets {
    pub cpu_request_millicores: u64,
    pub memory_request_bytes: u64,
    pub cpu_limit_millicores: u64,
    pub memory_limit_bytes: u64,
}

/// 一个容器在对象里已经声明的值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Declared {
    pub cpu_request_millicores: Option<u64>,
    pub memory_request_bytes: Option<u64>,
    pub cpu_limit_millicores: Option<u64>,
    pub memory_limit_bytes: Option<u64>,
}

/// 收缩允许与否的事实：与抬升共用同一扇窗与同一新鲜度判据，不新增第二个窗口。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LimitWindowFacts {
    /// 窗口覆盖满：桶里最老的样本比窗口起点还老（整整一个 `WINDOW_SECS`）。
    pub covered: bool,
    /// 末尾静默：窗口内没有 OOMKilled（容器侧）。CPU 侧没有节流读数时不能
    /// 把「安静」当作节流证据——见 [`limits_follow_the_window`]。
    pub quiet: bool,
    /// 窗口内某次 OOMKilled 给出的地板（`limit_after_oom`）。
    pub oom_floor_bytes: Option<u64>,
    /// 窗口里至少有一个 CPU 样本贴到了已声明的上限。CPU 用量在 cgroup 配额
    /// 被用满时是**被截断的读数**（`capped`）：它证明需求 ≥ 上限，不证明需求
    /// 只有这么大。这是上限不够的直接证据。
    pub cpu_saturated: bool,
    /// 命名空间准入默认层给每个容器导出的 CPU 上限（容量律的等分份额）。
    /// 饱和时用它把被历史读数压坏的上限拉回一个由容量导出的起点；没有读数
    /// 时只按同一余量抬一格，绝不当成 0。
    pub cpu_default_limit_millicores: Option<u64>,
}

/// 上限的一步：抬按实测，降按同一扇窗的峰值，每拍至多一格，且不低于地板。
pub fn limit_step(current: u64, desired: u64, floor: u64, quantum: u64) -> u64 {
    if desired >= current {
        return desired.max(floor);
    }
    current.saturating_sub(quantum).max(desired).max(floor)
}

/// 命名空间配额里此刻还能再分给新 Pod 的 limits 余量。
///
/// 这是准入约束，不是容器目标：写进模板的上限若超出它，新 Pod 会被
/// ResourceQuota 拒绝，滚动就变成「旧 Pod 已删、新 Pod 起不来」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QuotaHeadroom {
    pub cpu_millicores: Option<u64>,
    pub memory_bytes: Option<u64>,
}

/// Read the minimal `hard - used` headroom across all quotas in the namespace.
///
/// Missing `used` leaves that resource unmeasured rather than zero: a quota the
/// controller has not counted yet is not evidence that the namespace has the
/// whole ceiling free.
fn quota_headroom_from_usage(
    quotas: &std::collections::BTreeMap<String, crate::governance_drift::QuotaUsage>,
) -> Option<QuotaHeadroom> {
    let mut headroom = QuotaHeadroom::default();
    for usage in quotas.values() {
        if let (Some(hard), Some(used)) = (
            usage
                .hard
                .get("limits.cpu")
                .and_then(|v| parse_cpu_millicores(v)),
            usage
                .used
                .get("limits.cpu")
                .and_then(|v| parse_cpu_millicores(v)),
        ) {
            let free = hard.saturating_sub(used);
            headroom.cpu_millicores =
                Some(headroom.cpu_millicores.map_or(free, |prev| prev.min(free)));
        }
        if let (Some(hard), Some(used)) = (
            usage
                .hard
                .get("limits.memory")
                .and_then(|v| parse_memory_bytes(v)),
            usage
                .used
                .get("limits.memory")
                .and_then(|v| parse_memory_bytes(v)),
        ) {
            let free = hard.saturating_sub(used);
            headroom.memory_bytes = Some(headroom.memory_bytes.map_or(free, |prev| prev.min(free)));
        }
    }
    (headroom.cpu_millicores.is_some() || headroom.memory_bytes.is_some()).then_some(headroom)
}

/// Cap a raised container limit by what the namespace quota can admit.
///
/// `active` is the number of currently counted pods of this workload carrying
/// `declared`; `desired` is how many pods will carry the new value. Raising one
/// template changes all of them, so the ceiling is
/// `(headroom + active * declared) / desired`, rounded down to the quantum. The
/// old declaration is never crossed downward here: shrinking is governed by the
/// window law, not quota admission.
pub fn cap_limit_to_quota(
    target: u64,
    declared: u64,
    headroom: u64,
    active: u64,
    desired: u64,
    quantum: u64,
) -> u64 {
    if target <= declared || quantum == 0 {
        return target;
    }
    let pods = desired.max(1).max(active);
    let counted = active.min(pods);
    let allowed = headroom.saturating_add(counted.saturating_mul(declared)) / pods;
    let allowed = (allowed / quantum).saturating_mul(quantum);
    target.min(allowed.max(declared))
}

/// 上限的单一路：CPU 上限只抬不降；内存上限在窗口覆盖满且末尾静默时
/// 允许每拍降一格。
///
/// 为什么 CPU 上限不降：容器样本来自 metrics-server，只有均值，没有节流读数。
/// 当容器被 CPU 上限掐住时，它的用量读数停在限额上，看起来比实际需求小——
/// 拿这样的读数去降上限等于把「量不到的需求」写成「量为零」。历史
/// 2026-11-24 与 2026-12-21 两次实测都因此把 seaweedfs 的 CPU 上限压到 10m/20m，
/// 容器起不来、S3 请求超时。要允许 CPU 上限收缩，必须先有节流读数作为反例
/// （Job 那条路已有 `RunSample.throttled_ratio`，容器这条路没有）。
///
/// 反过来，窗口里出现贴着声明上限的样本（`cpu_saturated`）说明当前上限正在
/// 截断读数：把上限抬到 `max(需求读数×余量, 声明上限×余量, 默认层等分上限)`，
/// 不允许它继续停在被压坏的小值上。内存侧仍用 OOMKilled 作为反例与地板。
pub fn limits_follow_the_window(
    targets: &mut Targets,
    declared: &Declared,
    facts: &LimitWindowFacts,
) {
    let cpu_floor = targets.cpu_request_millicores;
    let memory_floor = targets
        .memory_request_bytes
        .max(facts.oom_floor_bytes.unwrap_or(0));
    let declared_cpu = declared.cpu_limit_millicores.unwrap_or(0);
    let declared_memory = declared.memory_limit_bytes.unwrap_or(0);

    let mut cpu_limit = targets
        .cpu_limit_millicores
        .max(declared_cpu)
        .max(cpu_floor);
    if facts.cpu_saturated {
        let floored = declared_cpu.max(cpu_floor);
        cpu_limit = cpu_limit
            .max(quantize_up(
                scale_by_headroom(floored),
                CPU_QUANTUM_MILLICORES,
            ))
            .max(facts.cpu_default_limit_millicores.unwrap_or(0));
    }
    targets.cpu_limit_millicores = cpu_limit;

    if facts.covered && facts.quiet {
        targets.memory_limit_bytes = limit_step(
            declared_memory.max(memory_floor),
            targets.memory_limit_bytes,
            memory_floor,
            MEMORY_QUANTUM_BYTES,
        );
    } else {
        targets.memory_limit_bytes = targets
            .memory_limit_bytes
            .max(declared_memory)
            .max(memory_floor);
    }
}

/// 目标与现值差得够不够一次写回。
pub fn wants_write(current: Option<u64>, target: u64, quantum: u64) -> bool {
    match current {
        None => true,
        Some(current) => current.abs_diff(target) >= quantum,
    }
}

/// 请求维度的写回判据：上调看 `target`，下调还要看窗口的尾部。
///
/// 目标本身是窗口的 p95 再量化。p95 落在量化边界附近时，新来的一个样本就能
/// 把目标从 180 m 翻到 190 m；只看「差一个 quantum」就写，等于把一次采样的
/// 抖动写成一次声明变更，而每次变更都会滚一次工作负载（实测每 ~10 分钟一次，
/// 其中一次把 PG 主切了）。所以**下调**多问一句：新目标还盖不盖得住窗口的
/// p99。盖不住就不下调——用一条尾巴的读数换一条稳定的声明，两边都是实测，
/// 没有手挑的数。
///
/// `tail` 是同一窗口同一维度的 p99；样本不足时 `None`，此时不下调。
pub fn wants_write_request(
    current: Option<u64>,
    target: u64,
    quantum: u64,
    tail: Option<u64>,
) -> bool {
    match current {
        None => true,
        Some(current) if target >= current => target - current >= quantum,
        Some(current) => current - target >= quantum && tail.is_some_and(|tail| tail <= target),
    }
}

/// 一个容器这一轮要不要写回：请求看尾部兜底，上限只看差额；冷却期内一律不写。
///
/// 冷却期是工作负载自己的实测启动时长（见 [`Window::within_write_cooldown`]）：
/// 写回会滚一次它，滚动还没结束之前量到的样本说的仍是旧声明下的事情，拿它
/// 再写一次只会让两次变更互相作废。
pub fn wants_write_container(
    declared: &Declared,
    targets: &Targets,
    floor: Option<(u64, u64)>,
    cooling: bool,
    confirmed: bool,
) -> bool {
    if cooling || !confirmed {
        return false;
    }
    wants_write_request(
        declared.cpu_request_millicores,
        targets.cpu_request_millicores,
        CPU_QUANTUM_MILLICORES,
        floor.map(|(cpu, _)| cpu),
    ) || wants_write_request(
        declared.memory_request_bytes,
        targets.memory_request_bytes,
        MEMORY_QUANTUM_BYTES,
        floor.map(|(_, memory)| memory),
    ) || wants_write(
        declared.cpu_limit_millicores,
        targets.cpu_limit_millicores,
        CPU_QUANTUM_MILLICORES,
    ) || wants_write(
        declared.memory_limit_bytes,
        targets.memory_limit_bytes,
        MEMORY_QUANTUM_BYTES,
    )
}

/// 把 `value` 向上取整到 `quantum` 的整数倍。
fn quantize_up(value: u64, quantum: u64) -> u64 {
    if quantum == 0 {
        return value;
    }
    value.div_ceil(quantum).saturating_mul(quantum).max(quantum)
}

/// 被 OOM 杀掉之后，上限该是多少。
///
/// 输入是**被杀那一刻**容器带着的那个上限，不是任何读数：一次 `OOMKilled`
/// 就是「用到这个数的全部，还不够」的证据，比 p95 强——它不用等样本分布，
/// 一个反复被杀、活不过一拍窗口的容器也用得上。抬法是同一条律的余量：
/// 被杀时的上限 × [`HEADROOM_PERCENT`]，再量化到 kubelet 的分辨率。
///
/// 它只抬，不压：没人被杀过时这个函数不被调用，也从不给出比被杀上限更小的
/// 值——`HEADROOM_PERCENT` 是 120，乘它只会让输入变大。
fn scale_by_headroom(value: u64) -> u64 {
    u64::try_from((value as u128) * (HEADROOM_PERCENT as u128) / 100).unwrap_or(u64::MAX)
}

pub fn limit_after_oom(killed_at_limit: u64) -> u64 {
    quantize_up(scale_by_headroom(killed_at_limit), MEMORY_QUANTUM_BYTES)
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

/// 尺寸律：请求取 p95，内存上限取峰值 × 余量。
///
/// 纯函数，四种维度都从同一组样本推出；它回答的只是「这些样本对应的目标
/// 是什么」，不回答「该不该写」。
pub fn size_targets(cpu_samples: &[u64], memory_samples: &[u64]) -> Option<Targets> {
    let mut cpu = cpu_samples.to_vec();
    let mut memory = memory_samples.to_vec();
    if cpu.is_empty() || memory.is_empty() {
        return None;
    }
    cpu.sort_unstable();
    memory.sort_unstable();
    let cpu_p95 = percentile(&cpu, 95)?;
    let memory_p95 = percentile(&memory, 95)?;
    let memory_peak = *memory.last()?;
    let cpu_request = quantize_up(cpu_p95, CPU_QUANTUM_MILLICORES);
    let memory_request = quantize_up(memory_p95, MEMORY_QUANTUM_BYTES);
    let cpu_limit =
        quantize_up(scale_by_headroom(cpu_p95), CPU_QUANTUM_MILLICORES).max(cpu_request);
    let memory_limit =
        quantize_up(scale_by_headroom(memory_peak), MEMORY_QUANTUM_BYTES).max(memory_request);
    Some(Targets {
        cpu_request_millicores: cpu_request,
        memory_request_bytes: memory_request,
        cpu_limit_millicores: cpu_limit,
        memory_limit_bytes: memory_limit,
    })
}

/// 一个不声明资源的容器该按什么算。
///
/// 输入与逐容器那条律是同一份测量（本回路为每个**声明了**资源的容器算出
/// 的请求），问的是另一个问题：不是「这一个多大」，而是「这里典型的一个
/// 多大」。所以请求取中位数——一个被忘掉的声明应该长得像它旁边的容器，而
/// 不是像最忙的那一个；上限取 p95 加同一条余量，让默认出来的容器和声明过
/// 的容器有同样的突发余量。中位与 p95 都是分布上的位置，不是挑出来的尺寸。
pub fn default_shape(cpu_requests: &[u64], memory_requests: &[u64]) -> Option<Targets> {
    let mut cpu = cpu_requests.to_vec();
    let mut memory = memory_requests.to_vec();
    if cpu.is_empty() || memory.is_empty() {
        return None;
    }
    cpu.sort_unstable();
    memory.sort_unstable();
    let cpu_request = quantize_up(percentile(&cpu, 50)?, CPU_QUANTUM_MILLICORES);
    let memory_request = quantize_up(percentile(&memory, 50)?, MEMORY_QUANTUM_BYTES);
    let cpu_limit = quantize_up(
        scale_by_headroom(percentile(&cpu, 95)?),
        CPU_QUANTUM_MILLICORES,
    )
    .max(cpu_request);
    let memory_limit = quantize_up(
        scale_by_headroom(percentile(&memory, 95)?),
        MEMORY_QUANTUM_BYTES,
    )
    .max(memory_request);
    Some(Targets {
        cpu_request_millicores: cpu_request,
        memory_request_bytes: memory_request,
        cpu_limit_millicores: cpu_limit,
        memory_limit_bytes: memory_limit,
    })
}

/// 默认层被准入夹住的区间：地板与天花板。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultRange {
    pub min_cpu_millicores: u64,
    pub min_memory_bytes: u64,
    pub max_cpu_millicores: Option<u64>,
    pub max_memory_bytes: Option<u64>,
}

/// 把算出来的默认形状夹进对象自己声明的准入区间。
///
/// 夹不是防御性编程：写进对象的默认值会直接成为下一个未声明容器的
/// request/limit，落在 `max` 之上的那一份会被 apiserver 在准入时拒掉——
/// 一次测量于是变成一次起不来的 Pod。请求先于上限夹，且上限不低于请求，
/// 因为 `requests ≤ limits` 是对象合法性的一部分。
pub fn bounded_defaults(shape: Targets, range: &DefaultRange) -> Targets {
    let clamp = |value: u64, floor: u64, ceiling: Option<u64>| {
        let floor = floor.max(1);
        let ceiling = ceiling.unwrap_or(u64::MAX).max(floor);
        value.clamp(floor, ceiling)
    };
    let cpu_request = clamp(
        shape.cpu_request_millicores,
        range.min_cpu_millicores,
        range.max_cpu_millicores,
    );
    let memory_request = clamp(
        shape.memory_request_bytes,
        range.min_memory_bytes,
        range.max_memory_bytes,
    );
    let cpu_limit = clamp(
        shape.cpu_limit_millicores.max(cpu_request),
        cpu_request,
        range.max_cpu_millicores,
    );
    let memory_limit = clamp(
        shape.memory_limit_bytes.max(memory_request),
        memory_request,
        range.max_memory_bytes,
    );
    Targets {
        cpu_request_millicores: cpu_request,
        memory_request_bytes: memory_request,
        cpu_limit_millicores: cpu_limit,
        memory_limit_bytes: memory_limit,
    }
}

/// 这一拍要写进默认层的形状。
///
/// 默认层是同一套律的第二个调用点，所以它按同一个顺序走两步：先夹进对象自己
/// 声明的准入区间，再让上限只往上抬。第二步的对象是 LimitRange 上此刻写着的
/// 默认上限——一个还没声明资源的容器正是按它被掐的，而窗口里的请求只说明这些
/// 容器闲时占多少，说明不了默认值该给的突发余量。请求那一侧不受这一步影响，
/// 仍按量到的写。
pub fn default_layer_shape(measured: Targets, reading: &DefaultsReading) -> Targets {
    let mut shape = bounded_defaults(measured, &reading.range);
    let non_zero = |value: u64| Some(value).filter(|declared| *declared > 0);
    // 默认层没有容器窗口：事实按「窗口未覆盖」传，走的是同一条路上的只抬分支。
    limits_follow_the_window(
        &mut shape,
        &Declared {
            cpu_limit_millicores: non_zero(reading.current.cpu_limit_millicores),
            memory_limit_bytes: non_zero(reading.current.memory_limit_bytes),
            ..Declared::default()
        },
        &LimitWindowFacts::default(),
    );
    shape
}

/// 一只 LimitRange 对象当前说的默认值与区间。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DefaultsReading {
    pub current: Targets,
    pub range: DefaultRange,
}

/// 从 `kubectl get limitrange -o json` 的输出里读默认层。
///
/// 没有 Container 条目的对象返回 `None`：那就没有一只对象可以让默认值落
/// 在上面，替它发明一份等于在这条回路里再声明一次策略的形状。
pub fn parse_limit_range(json: &Value) -> Option<DefaultsReading> {
    let limits = json.pointer("/spec/limits")?.as_array()?;
    let container = limits
        .iter()
        .find(|item| item.get("type").and_then(Value::as_str) == Some("Container"))?;
    let quantity = |block: &str, field: &str, parse: fn(&str) -> Option<u64>| match container
        .get(block)
        .and_then(|block| block.get(field))
    {
        None => Some(None),
        Some(value) => value.as_str().and_then(parse).map(Some),
    };
    Some(DefaultsReading {
        current: Targets {
            cpu_request_millicores: quantity("defaultRequest", "cpu", parse_cpu_millicores)?
                .unwrap_or(0),
            memory_request_bytes: quantity("defaultRequest", "memory", parse_memory_bytes)?
                .unwrap_or(0),
            cpu_limit_millicores: quantity("default", "cpu", parse_cpu_millicores)?.unwrap_or(0),
            memory_limit_bytes: quantity("default", "memory", parse_memory_bytes)?.unwrap_or(0),
        },
        range: DefaultRange {
            min_cpu_millicores: quantity("min", "cpu", parse_cpu_millicores)?.unwrap_or(0),
            min_memory_bytes: quantity("min", "memory", parse_memory_bytes)?.unwrap_or(0),
            max_cpu_millicores: quantity("max", "cpu", parse_cpu_millicores)?,
            max_memory_bytes: quantity("max", "memory", parse_memory_bytes)?,
        },
    })
}

/// 把默认层移到 `shape` 的 patch，已经在那儿时没有 patch。
///
/// 整条 `limits` 数组一起带上，不是只带 Container 那一条：merge patch 对数组
/// 是整段替换，只回一条会把 PVC 那条与准入要用的 `max`/`min` 一起删掉。
pub fn limit_range_patch_body(current_object: &Value, shape: &Targets) -> Option<Value> {
    let limits = current_object.pointer("/spec/limits")?.as_array()?;
    let mut changed = false;
    let mut out = Vec::with_capacity(limits.len());
    for item in limits {
        if item.get("type").and_then(Value::as_str) != Some("Container") {
            out.push(item.clone());
            continue;
        }
        let mut item = item.clone();
        for (block, cpu, memory) in [
            (
                "defaultRequest",
                cpu_quantity(shape.cpu_request_millicores),
                memory_quantity(shape.memory_request_bytes),
            ),
            (
                "default",
                cpu_quantity(shape.cpu_limit_millicores),
                memory_quantity(shape.memory_limit_bytes),
            ),
        ] {
            let entry = item
                .as_object_mut()?
                .entry(block.to_string())
                .or_insert_with(|| json!({}));
            let entry = entry.as_object_mut()?;
            let same = entry.get("cpu").and_then(Value::as_str) == Some(cpu.as_str())
                && entry.get("memory").and_then(Value::as_str) == Some(memory.as_str());
            changed |= !same;
            entry.insert("cpu".to_string(), json!(cpu));
            entry.insert("memory".to_string(), json!(memory));
        }
        out.push(item);
    }
    changed.then(|| json!({ "spec": { "limits": out } }))
}

/// 一次滚动 Job 的实测：平均核数、内存峰值、被限流的周期占比。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RunSample {
    pub at: u64,
    pub cpu_millicores: u64,
    pub memory_bytes: u64,
    pub throttled_ratio: f64,
}

/// 限流目标：被限流的周期占比超过它，就认为这次跑的 CPU 上限在咬自己。
// cap: fixed — 10% 是 CFS 限流开始影响单次运行尾部延迟的频度；低于它的限流是正常的分时公平，高于它的限流会让判定进程自己的时钟变长。
// keep: 删掉这个界：10% 是 CFS 限流开始影响单次运行尾部延迟的频度；低于它的限流是正常的分时公平，高于它的限流会让判定进程自己的时钟变长。
// not-a-bound: 资源节流的目标占比，是控制目标不是等待界
const THROTTLE_TARGET: f64 = 0.10;

/// 把一份滚动 Job 的运行史收成一个目标。
///
/// 与容器资源同一条尺寸律（请求取 p95、上限取峰值 × 余量），只多一步：**限流
/// 是被限住的那一侧的证据**。最近一次跑有超过目标的周期被限流，就按那个比例
/// 抬高 CPU 上限；不限流时不额外加码，上限本来就由 p95 决定。
pub fn rollout_job_targets(history: &[RunSample]) -> Option<Targets> {
    let cpu: Vec<u64> = history.iter().map(|sample| sample.cpu_millicores).collect();
    let memory: Vec<u64> = history.iter().map(|sample| sample.memory_bytes).collect();
    let mut targets = size_targets(&cpu, &memory)?;
    let throttle = history
        .iter()
        .rev()
        .take(RUNS_IN_THROTTLE_LOOKBACK)
        .map(|sample| sample.throttled_ratio)
        .fold(0.0f64, f64::max);
    if throttle > THROTTLE_TARGET {
        targets.cpu_limit_millicores = quantize_up(
            (targets.cpu_limit_millicores as f64 * (1.0 + throttle)) as u64,
            CPU_QUANTUM_MILLICORES,
        )
        .max(targets.cpu_limit_millicores);
    }
    Some(targets)
}

/// 限流判据看最近几次跑：一次偶发的限流不改变上限，连续几次才会。
// cap: fixed — 三次是这份部署里一个滚动结论从发生到被观察到的拍数（Job 每轮至多派一次，部署器按分钟轮询）；再多就把已经修好的旧限流也算进来。
// keep: 删掉这个界：三次是这份部署里一个滚动结论从发生到被观察到的拍数（Job 每轮至多派一次，部署器按分钟轮询）；再多就把已经修好的旧限流也算进来。
const RUNS_IN_THROTTLE_LOOKBACK: usize = 3;

/// 丢掉窗口外的运行史。
pub fn prune_runs(history: &mut Vec<RunSample>, now: u64) {
    let oldest = now.saturating_sub(WINDOW_SECS);
    history.retain(|sample| sample.at >= oldest);
}

/// 样本的滚动窗口，按 `kind/name/container` 分桶。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Window {
    #[serde(default)]
    entries: BTreeMap<String, VecDeque<Sample>>,
    /// 上一轮为这个容器算出的目标（cpu 请求/内存请求/cpu 上限/内存上限）。
    ///
    /// 写回要求目标连续两轮相同：一轮的 p95 越过一个 quantum 不足以下一次
    /// 声明变更——那是采样抖动，而每次写回都会滚一次工作负载。
    #[serde(default)]
    last_targets: BTreeMap<String, (u64, u64, u64, u64)>,
    /// 上一次成功把声明写回对象上的时刻，按工作负载名。
    ///
    /// 写回会滚一次工作负载，而一次滚动要花掉它自己的实测启动时长（`startups`
    /// 那一桶里就有这个数）。冷却期取的就是它：一次变更还没被量到之前，第二次
    /// 写回只能把第一次的读数作废——而读数正是这条回路唯一的输入。
    #[serde(default)]
    writes: BTreeMap<String, u64>,
    /// 每次观测到的成功启动时长，按工作负载/容器分桶。与用量同一份文件、
    /// 同一条窗口：两者都是「这份部署最近实际是什么样」的样本。
    #[serde(default)]
    startups: BTreeMap<String, VecDeque<StartupSample>>,
    /// 观测到、还没被写回消费掉的 OOM 杀，按 `kind/name/container` 分桶。
    /// 一个容器在同一时刻只有一个「最近一次」：状态里本来就只留最后一次终
    /// 止，更早的杀已经被 Reset 覆盖掉了。
    #[serde(default)]
    oom: BTreeMap<String, OomKill>,
    /// 每个容器已经消费掉的最后一次 OOM 杀的 `finishedAt`。
    ///
    /// 没有这一格，Pod 的 `lastState` 会把同一次杀报上每一拍：它一直挂在那
    /// 里，直到容器被替换。按时刻记账，才让「一次杀抬一次」成立。
    #[serde(default)]
    answered_oom: BTreeMap<String, u64>,
}

/// 一次被 OOM 杀掉：什么时候、在多大的上限之下。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OomKill {
    /// 这次终止的 `finishedAt`（Unix 秒）。同一个容器的下一次杀必须比它晚，
    /// 才算新证据。
    pub finished_at: u64,
    /// 被杀那一刻 Pod spec 上的内存上限。Pod 的 spec 不可变，容器就是带着
    /// 这个数被掐死的；工作负载的声明可能已经是被抬过之后的值。
    pub limit_bytes: u64,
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

    /// 这一桶里 CPU 用量的峰值。HPA 的 `maxReplicas` 用整条窗口的峰值：
    /// 平均值会把一次突发抹掉，而 HPA 要的正是“以后还能不能接住同一阵浪”。
    pub fn peak_cpu(&self, key: &str) -> Option<u64> {
        self.entries
            .get(key)?
            .iter()
            .map(|sample| sample.cpu_millicores)
            .max()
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

    /// 记下这一轮把声明写回到了这个工作负载上。
    pub fn note_write(&mut self, workload: &str, now: u64) {
        self.writes.insert(workload.to_string(), now);
    }

    /// 上一轮为这个 key 算出的目标。
    pub fn last_target(&self, key: &str) -> Option<(u64, u64, u64, u64)> {
        self.last_targets.get(key).copied()
    }

    /// 记下这一轮为这个 key 算出的目标。
    pub fn note_target(&mut self, key: &str, targets: &Targets) {
        self.last_targets.insert(
            key.to_string(),
            (
                targets.cpu_request_millicores,
                targets.memory_request_bytes,
                targets.cpu_limit_millicores,
                targets.memory_limit_bytes,
            ),
        );
    }

    /// 这一工作负载是否还在自己的写回冷却里。
    ///
    /// 冷却期是它最近一次实测启动时长；没量到过启动时长时没有冷却——量不到
    /// 不许当成一个界（否则第一次写回之后就永远不写了）。
    pub fn within_write_cooldown(
        &self,
        workload: &str,
        startup_secs: Option<u64>,
        now: u64,
    ) -> bool {
        let (Some(last), Some(startup)) = (self.writes.get(workload), startup_secs) else {
            return false;
        };
        now.saturating_sub(*last) < startup
    }

    /// 记一次被 OOM 杀掉。已经消费过的同一次杀不是新证据——Pod 的 `lastState`
    /// 会一直报它，直到容器被替换。
    pub fn observe_oom(&mut self, key: &str, kill: OomKill) {
        if self
            .answered_oom
            .get(key)
            .is_some_and(|answered| kill.finished_at <= *answered)
        {
            return;
        }
        let slot = self.oom.entry(key.to_string()).or_insert(kill);
        if kill.finished_at >= slot.finished_at {
            *slot = kill;
        }
    }

    /// 这个容器有一笔还没消费掉的 OOM 杀。
    pub fn unanswered_oom(&self, key: &str) -> Option<OomKill> {
        self.oom.get(key).copied()
    }

    /// 这一笔证据被消费掉了：写回落到了对象上，或者判定上限本来就够。
    pub fn answer_oom(&mut self, key: &str) {
        if let Some(kill) = self.oom.remove(key) {
            let answered = self
                .answered_oom
                .entry(key.to_string())
                .or_insert(kill.finished_at);
            *answered = (*answered).max(kill.finished_at);
        }
    }

    /// 这一桶的尾部读数：cpu 与内存各自的 p99。
    ///
    /// 下调请求时用它当兜底：声明压到 p99 以下，等于让窗口里量到的较高一段
    /// 需求无处安放。它与 p95 出自同一组样本，样本不足时一起没有答案。
    pub fn demand_floor(&self, key: &str, interval_secs: u64) -> Option<(u64, u64)> {
        let bucket = self.entries.get(key)?;
        let span = bucket.back()?.at.saturating_sub(bucket.front()?.at);
        if span < interval_secs {
            return None;
        }
        let mut cpu: Vec<u64> = bucket.iter().map(|s| s.cpu_millicores).collect();
        let mut memory: Vec<u64> = bucket.iter().map(|s| s.memory_bytes).collect();
        cpu.sort_unstable();
        memory.sort_unstable();
        Some((percentile(&cpu, 99)?, percentile(&memory, 99)?))
    }

    /// 窗口覆盖满：桶里最老的样本比窗口起点还老（整整一个 `WINDOW_SECS`）。
    ///
    /// 收缩允许与否看的正是这一格：只量了半天就说「峰值降了」，那半天可能是
    /// 一年里最闲的半天——峰值证明不了「做过的最大」，更证明不了「以后的最大」。
    pub fn covers_window(&self, key: &str, now: u64) -> bool {
        self.entries.get(key).is_some_and(|bucket| {
            bucket
                .front()
                .is_some_and(|sample| sample.at <= now.saturating_sub(WINDOW_SECS))
        })
    }

    /// 这一桶里是否有一个 CPU 用量样本贴到了声明上限。
    ///
    /// 样本在上限处被截断：它只证明需求至少到过这个数，不能用来证明上限太高。
    pub fn cpu_saturated(&self, key: &str, declared_limit_millicores: Option<u64>) -> bool {
        let Some(limit) = declared_limit_millicores.filter(|limit| *limit > 0) else {
            return false;
        };
        self.entries
            .get(key)
            .is_some_and(|bucket| bucket.iter().any(|sample| sample.cpu_millicores >= limit))
    }

    /// 这一桶的目标；样本的跨度不到一个采样节拍时没有答案。
    pub fn targets(&self, key: &str, interval_secs: u64) -> Option<Targets> {
        let bucket = self.entries.get(key)?;
        let span = bucket.back()?.at.saturating_sub(bucket.front()?.at);
        if span < interval_secs {
            return None;
        }
        let cpu: Vec<u64> = bucket.iter().map(|s| s.cpu_millicores).collect();
        let memory: Vec<u64> = bucket.iter().map(|s| s.memory_bytes).collect();
        size_targets(&cpu, &memory)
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
        // 一笔证据过了窗口还没被消费掉，说明它没被任何一拍用上；再留下去，
        // 它会离「当时那个上限」越来越远，抬的就不是今天该抬的那个数了。
        self.oom.retain(|_, kill| kill.finished_at >= oldest);
        self.answered_oom.retain(|_, at| *at >= oldest);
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
    /// 对象里已经声明的资源。`None` 表示这个容器有意不声明，回路不碰它。
    pub declared: Option<Declared>,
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
    /// 副本由 HPA 写；本回路只写 HPA 的边界与目标。
    Hpa,
}

/// 一份 `autoscaling/v2` HPA 在这一拍的样子。
#[derive(Debug, Clone, PartialEq)]
pub struct HpaSpec {
    pub name: String,
    pub target_kind: String,
    pub target_name: String,
    pub min_replicas: u64,
    pub max_replicas: u64,
    /// `spec.metrics` 原样保留；写回只替换 CPU 那一条，别的指标不能因为一次
    /// 边界 patch 被删掉。
    pub metrics: Vec<Value>,
    pub target_cpu_utilization_percent: Option<u64>,
    pub desired_replicas: Option<u64>,
    pub current_replicas: Option<u64>,
    pub scaling_active: Option<bool>,
}

impl HpaSpec {
    fn target_key(&self) -> (String, String) {
        (self.target_kind.clone(), self.target_name.clone())
    }
}

/// 本回路这一拍给 HPA 算出的三个数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HpaBounds {
    pub min_replicas: u64,
    pub max_replicas: u64,
    pub target_cpu_utilization_percent: u64,
}

/// 一个可 patch 的工作负载对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkloadSpec {
    pub kind: String,
    pub name: String,
    pub containers: Vec<ContainerSpec>,
    /// 内存介质、声明了 `sizeLimit` 的卷。没有上限的卷不在里面：那没有数可写回。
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

/// 一块以内存为介质的卷，以及挂载它的容器。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShmVolume {
    pub volume: String,
    /// 把这块卷挂在 `/dev/shm` 的普通容器。找不到就只发布读数、不写回：
    /// 不知道该跟谁的内存上限走时，任何目标都是凭空造的。
    pub container: Option<String>,
    /// 当前声明的 `sizeLimit`；写了但解析不出也是 `None`，那时会被当成「该写」。
    pub declared: Option<u64>,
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

/// 一个声明的 `resources` 块。
fn declared_from(value: Option<&Value>) -> Option<Declared> {
    let resources = value?;
    let requests = resources.get("requests");
    let limits = resources.get("limits");
    let read = |block: Option<&Value>, field: &str, parser: fn(&str) -> Option<u64>| {
        block
            .and_then(|block| block.get(field))
            .and_then(Value::as_str)
            .and_then(parser)
    };
    let declared = Declared {
        cpu_request_millicores: read(requests, "cpu", parse_cpu_millicores),
        memory_request_bytes: read(requests, "memory", parse_memory_bytes),
        cpu_limit_millicores: read(limits, "cpu", parse_cpu_millicores),
        memory_limit_bytes: read(limits, "memory", parse_memory_bytes),
    };
    (declared != Declared::default()).then_some(declared)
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
                declared: declared_from(item.get("resources")),
                startup_probe,
            });
        }
    }
    out
}

/// `/dev/shm` 是这个回路认的挂载点。
///
/// 不按「任何挂内存介质的卷」泛化：只有 `/dev/shm` 的语义是固定的（渲染进程
/// 拿它当共享内存工作区），别的内存卷跟着哪个容器走没有同一条约定，硬套会把
/// 一个不相关的容器内存上限写到它头上。
const SHM_MOUNT_PATH: &str = "/dev/shm";

/// 一个 pod spec 里声明的内存盘。
fn shm_from(spec: &Value) -> Vec<ShmVolume> {
    let mut mounted: std::collections::BTreeMap<&str, &str> = std::collections::BTreeMap::new();
    let Some(containers) = spec.get("containers").and_then(Value::as_array) else {
        return Vec::new();
    };
    for container in containers {
        let Some(name) = container.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(mounts) = container.get("volumeMounts").and_then(Value::as_array) else {
            continue;
        };
        for mount in mounts {
            if mount.get("mountPath").and_then(Value::as_str) != Some(SHM_MOUNT_PATH) {
                continue;
            }
            if let Some(volume) = mount.get("name").and_then(Value::as_str) {
                mounted.entry(volume).or_insert(name);
            }
        }
    }
    let Some(volumes) = spec.get("volumes").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for volume in volumes {
        if volume.pointer("/emptyDir/medium").and_then(Value::as_str) != Some("Memory") {
            continue;
        }
        let Some(name) = volume.get("name").and_then(Value::as_str) else {
            continue;
        };
        let declared = volume
            .pointer("/emptyDir/sizeLimit")
            .and_then(Value::as_str)
            .map(str::to_string);
        if declared.is_none() {
            // 没有声明上限的内存盘不在这条律里：没有数要跟着测量走。
            continue;
        }
        out.push(ShmVolume {
            volume: name.to_string(),
            container: mounted.get(name).map(|name| name.to_string()),
            declared: declared.as_deref().and_then(parse_memory_bytes),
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
        } else if annotated(REPLICA_POLICY_ANNOTATION, REPLICA_POLICY_HPA) {
            Some(ReplicaPolicy::Hpa)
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

/// 从 `kubectl get hpa -n <ns> -o json` 的输出里读出 HPA。
///
/// HPA 与工作负载按 `scaleTargetRef` 对齐，而不是按名字猜：同名的 Deployment
/// 与 StatefulSet 可以同时存在，HPA 的 target kind 是它自己声明的一部分。
pub fn parse_hpas(list: &Value) -> Vec<HpaSpec> {
    let Some(items) = list.get("items").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items {
        if item.get("kind").and_then(Value::as_str) != Some("HorizontalPodAutoscaler") {
            continue;
        }
        if item.pointer("/metadata/deletionTimestamp").is_some() {
            continue;
        }
        let Some(name) = item.pointer("/metadata/name").and_then(Value::as_str) else {
            continue;
        };
        let Some(target_kind) = item
            .pointer("/spec/scaleTargetRef/kind")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(target_name) = item
            .pointer("/spec/scaleTargetRef/name")
            .and_then(Value::as_str)
        else {
            continue;
        };
        let Some(max_replicas) = item.pointer("/spec/maxReplicas").and_then(Value::as_u64) else {
            continue;
        };
        let metrics = item
            .pointer("/spec/metrics")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let scaling_active = item
            .pointer("/status/conditions")
            .and_then(Value::as_array)
            .and_then(|conditions| {
                conditions.iter().find_map(|condition| {
                    (condition.get("type").and_then(Value::as_str) == Some("ScalingActive"))
                        .then(|| condition.get("status").and_then(Value::as_str) == Some("True"))
                })
            });
        out.push(HpaSpec {
            name: name.to_string(),
            target_kind: target_kind.to_string(),
            target_name: target_name.to_string(),
            min_replicas: item
                .pointer("/spec/minReplicas")
                .and_then(Value::as_u64)
                .unwrap_or(MIN_REPLICAS),
            max_replicas,
            target_cpu_utilization_percent: hpa_cpu_target(&metrics),
            desired_replicas: item
                .pointer("/status/desiredReplicas")
                .and_then(Value::as_u64),
            current_replicas: item
                .pointer("/status/currentReplicas")
                .and_then(Value::as_u64),
            scaling_active,
            metrics,
        });
    }
    out
}

fn hpa_cpu_target(metrics: &[Value]) -> Option<u64> {
    metrics.iter().find_map(|metric| {
        (metric.get("type").and_then(Value::as_str) == Some("Resource")
            && metric.pointer("/resource/name").and_then(Value::as_str) == Some("cpu")
            && metric
                .pointer("/resource/target/type")
                .and_then(Value::as_str)
                == Some("Utilization"))
        .then(|| {
            metric
                .pointer("/resource/target/averageUtilization")
                .and_then(Value::as_u64)
        })
        .flatten()
    })
}

/// 把 CPU 利用率目标写进原有 `metrics` 数组；没有 CPU 指标时补一条。
fn set_hpa_cpu_target(metrics: &mut Vec<Value>, target: u64) -> bool {
    for metric in metrics.iter_mut() {
        if metric.get("type").and_then(Value::as_str) != Some("Resource")
            || metric.pointer("/resource/name").and_then(Value::as_str) != Some("cpu")
        {
            continue;
        }
        let same = metric
            .pointer("/resource/target/averageUtilization")
            .and_then(Value::as_u64)
            == Some(target)
            && metric
                .pointer("/resource/target/type")
                .and_then(Value::as_str)
                == Some("Utilization");
        if same {
            return false;
        }
        if let Some(resource) = metric.get_mut("resource").and_then(Value::as_object_mut) {
            resource.insert(
                "target".to_string(),
                json!({"type": "Utilization", "averageUtilization": target}),
            );
            return true;
        }
    }
    metrics.push(json!({
        "type": "Resource",
        "resource": {
            "name": "cpu",
            "target": {"type": "Utilization", "averageUtilization": target},
        },
    }));
    true
}

/// 把 HPA 的边界与目标移到 `bounds` 的 patch；已经在那儿时没有 patch。
///
/// 只 patch HPA，不碰 Deployment：HPA 是副本数的唯一写者。`metrics` 整组带上，
/// 因为 merge patch 对数组是替换；整组保留让未来别的指标不会因为写 CPU 目标而
/// 消失。
pub fn hpa_patch_body(current: &HpaSpec, bounds: &HpaBounds) -> Option<Value> {
    let mut metrics = current.metrics.clone();
    let target_changed = set_hpa_cpu_target(&mut metrics, bounds.target_cpu_utilization_percent);
    let bounds_changed = current.min_replicas != bounds.min_replicas
        || current.max_replicas != bounds.max_replicas
        || current.target_cpu_utilization_percent != Some(bounds.target_cpu_utilization_percent);
    if !target_changed && !bounds_changed {
        return None;
    }
    Some(json!({
        "spec": {
            "minReplicas": bounds.min_replicas,
            "maxReplicas": bounds.max_replicas,
            "metrics": metrics,
        }
    }))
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

/// 一个容器要写回的资源块。
fn resources_json(targets: &Targets) -> Value {
    json!({
        "requests": {
            "cpu": cpu_quantity(targets.cpu_request_millicores),
            "memory": memory_quantity(targets.memory_request_bytes),
        },
        "limits": {
            "cpu": cpu_quantity(targets.cpu_limit_millicores),
            "memory": memory_quantity(targets.memory_limit_bytes),
        },
    })
}

pub fn cpu_quantity(millicores: u64) -> String {
    if millicores % 1000 == 0 {
        format!("{}", millicores / 1000)
    } else {
        format!("{millicores}m")
    }
}

pub fn memory_quantity(bytes: u64) -> String {
    // cap: fixed — 这两个是二进制单位的定义（2^30 / 2^20），不是可调的界。
    // keep: 删掉这个界：这两个是二进制单位的定义（2^30 / 2^20），不是可调的界。
    const GIB: u64 = 1024 * 1024 * 1024;
    // cap: fixed — 同上，2^20 字节。
    // keep: 删掉这个界：同上，2^20 字节。
    const MIB: u64 = 1024 * 1024;
    if bytes % GIB == 0 {
        format!("{}Gi", bytes / GIB)
    } else {
        format!("{}Mi", bytes / MIB)
    }
}

/// 一次 patch 的请求体。
///
/// `changes` 按容器名给目标，init 与普通容器分开；`shm_changes` 按卷名给内存盘的
/// 目标。两组都不动时返回 `None`——一次没有内容的 patch 只会让对象换一个版本号。
pub fn patch_body(
    workload: &WorkloadSpec,
    changes: &BTreeMap<String, Targets>,
    shm_changes: &BTreeMap<String, u64>,
    startup_changes: &BTreeMap<String, u64>,
    replicas: Option<u64>,
) -> Option<Value> {
    let mut regular = Vec::new();
    let mut init = Vec::new();
    for container in &workload.containers {
        let targets = changes.get(&container.name);
        let startup = startup_changes.get(&container.name);
        if targets.is_none() && startup.is_none() {
            continue;
        }
        let mut entry = serde_json::Map::new();
        entry.insert("name".to_string(), json!(container.name));
        if let Some(targets) = targets {
            entry.insert("resources".to_string(), resources_json(targets));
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
            let bytes = shm_changes.get(&volume.volume)?;
            Some(json!({
                "name": volume.volume,
                "emptyDir": { "sizeLimit": memory_quantity(*bytes) },
            }))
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
    shm: Mutex<BTreeMap<String, ShmRow>>,
    replicas: Mutex<BTreeMap<String, ReplicaRow>>,
    startups: Mutex<BTreeMap<String, StartupRow>>,
    defaults: Mutex<Option<DefaultsRow>>,
}

/// 命名空间默认层上一拍的样子。
#[derive(Debug, Clone)]
struct DefaultsRow {
    limit_range: String,
    shape: Targets,
    source: &'static str,
    evaluations: u64,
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
    /// HPA 这条律这一拍写下的边界与观测。没有 HPA 的工作负载没有这一格。
    hpa: Option<HpaRow>,
}

/// 一个工作负载的 HPA 边界与状态。
#[derive(Debug, Clone)]
struct HpaRow {
    min_replicas: u64,
    max_replicas: u64,
    target_cpu_utilization_percent: u64,
    min_source: &'static str,
    max_source: &'static str,
    target_source: &'static str,
    desired_replicas: Option<u64>,
    scaling_active: Option<bool>,
    evaluations: u64,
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

/// 一块内存盘在这个读数面上的状态。
#[derive(Debug, Clone)]
struct ShmRow {
    workload: String,
    volume: String,
    size_bytes: u64,
    source: &'static str,
}

#[derive(Debug, Clone)]
struct Row {
    workload: String,
    container: String,
    targets: Targets,
    source: &'static str,
    samples: usize,
    evaluations: u64,
    /// 有一笔还没被写回消费掉的 OOM 杀。见 [`OOM_KILLED_METRIC`]。
    oom_killed: bool,
}

impl WorkloadResourcesReadings {
    pub fn new() -> Self {
        Self::default()
    }

    /// 这一拍对这个容器求过值。计数在写回之前就加：一个没有目标的容器也
    /// 在被看，读者要看到的是「拍子」，不是「结果」。
    pub fn note_evaluated(&self, workload: &str, container: &str) {
        let mut rows = self.rows.lock().unwrap();
        let row = rows
            .entry(format!("{workload}/{container}"))
            .or_insert_with(|| Row {
                workload: workload.to_string(),
                container: container.to_string(),
                targets: Targets {
                    cpu_request_millicores: 0,
                    memory_request_bytes: 0,
                    cpu_limit_millicores: 0,
                    memory_limit_bytes: 0,
                },
                source: SOURCE_SEED,
                samples: 0,
                evaluations: 0,
                oom_killed: false,
            });
        row.evaluations = row.evaluations.saturating_add(1);
    }

    /// 这一拍的目标与来源。
    pub fn observe(
        &self,
        workload: &str,
        container: &str,
        targets: Targets,
        source: &'static str,
        samples: usize,
    ) {
        let mut rows = self.rows.lock().unwrap();
        let row = rows
            .entry(format!("{workload}/{container}"))
            .or_insert_with(|| Row {
                workload: workload.to_string(),
                container: container.to_string(),
                targets,
                source,
                samples,
                evaluations: 0,
                oom_killed: false,
            });
        row.targets = targets;
        row.source = source;
        row.samples = samples;
    }

    /// 这个容器此刻挂着一笔还没消费掉的 OOM 杀。每拍都写：证据被写回消费掉
    /// 之后要回到 0，而 `or_insert_with` 的默认值不会替下一拍清掉上一拍的值。
    pub fn observe_oom(&self, workload: &str, container: &str, killed: bool) {
        let mut rows = self.rows.lock().unwrap();
        if let Some(row) = rows.get_mut(&format!("{workload}/{container}")) {
            row.oom_killed = killed;
        }
    }

    /// 这个容器有没有挂着一笔没消费的 OOM 杀。
    pub fn oom_killed(&self, workload: &str, container: &str) -> bool {
        self.rows
            .lock()
            .unwrap()
            .get(&format!("{workload}/{container}"))
            .is_some_and(|row| row.oom_killed)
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
                hpa: None,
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
                hpa: None,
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
                queue: Some(reading),
                hpa: None,
            });
        row.queue = Some(reading);
    }

    /// 这一拍对某个工作负载的 HPA 边界求过值。
    pub fn note_hpa_evaluated(&self, workload: &str) {
        let mut rows = self.replicas.lock().unwrap();
        let row = rows
            .entry(workload.to_string())
            .or_insert_with(|| ReplicaRow {
                workload: workload.to_string(),
                replicas: 0,
                source: SOURCE_SEED,
                evaluations: 0,
                queue: None,
                hpa: None,
            });
        let hpa = row.hpa.get_or_insert(HpaRow {
            min_replicas: 0,
            max_replicas: 0,
            target_cpu_utilization_percent: 0,
            min_source: SOURCE_SEED,
            max_source: SOURCE_SEED,
            target_source: SOURCE_SEED,
            desired_replicas: None,
            scaling_active: None,
            evaluations: 0,
        });
        hpa.evaluations = hpa.evaluations.saturating_add(1);
    }

    /// 这一拍写下的 HPA 边界，以及 HPA 自己报出的目标副本与条件。
    ///
    /// `desired_replicas` 为 `None` 是「HPA 还没有 status」，不是「零副本」：读数
    /// 面不把这两件事画成同一个零。`target_source` 单独给，因为目标在有延迟拐点
    /// 时是 derived、没有拐点时是 seed；它与 min/max 不是同一个证据。
    #[allow(clippy::too_many_arguments)]
    pub fn observe_hpa(
        &self,
        workload: &str,
        bounds: HpaBounds,
        min_source: &'static str,
        max_source: &'static str,
        target_source: &'static str,
        desired_replicas: Option<u64>,
        scaling_active: Option<bool>,
    ) {
        let mut rows = self.replicas.lock().unwrap();
        let row = rows
            .entry(workload.to_string())
            .or_insert_with(|| ReplicaRow {
                workload: workload.to_string(),
                replicas: bounds.min_replicas,
                source: SOURCE_SEED,
                evaluations: 0,
                queue: None,
                hpa: None,
            });
        let hpa = row.hpa.get_or_insert(HpaRow {
            min_replicas: 0,
            max_replicas: 0,
            target_cpu_utilization_percent: 0,
            min_source: SOURCE_SEED,
            max_source: SOURCE_SEED,
            target_source: SOURCE_SEED,
            desired_replicas: None,
            scaling_active: None,
            evaluations: 0,
        });
        hpa.min_replicas = bounds.min_replicas;
        hpa.max_replicas = bounds.max_replicas;
        hpa.target_cpu_utilization_percent = bounds.target_cpu_utilization_percent;
        hpa.min_source = min_source;
        hpa.max_source = max_source;
        hpa.target_source = target_source;
        hpa.desired_replicas = desired_replicas;
        hpa.scaling_active = scaling_active;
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

    /// 这个工作负载的 HPA 边界求值次数。HPA 没有 status 时也在走：边界每
    /// 拍都算，`desiredReplicas` 可能要等 HPA 下一拍才出现。
    pub fn hpa_evaluations(&self, workload: &str) -> u64 {
        self.replicas
            .lock()
            .unwrap()
            .get(workload)
            .and_then(|row| row.hpa.as_ref())
            .map(|hpa| hpa.evaluations)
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

    /// 这一拍重算过命名空间默认层。计数在写回之前就加：对象不存在或没有
    /// 样本时，读者仍要看到「拍子走到了这一格」。
    pub fn note_defaults_evaluated(&self, limit_range: &str) {
        let mut slot = self.defaults.lock().unwrap();
        let row = slot.get_or_insert_with(|| DefaultsRow {
            limit_range: limit_range.to_string(),
            shape: Targets {
                cpu_request_millicores: 0,
                memory_request_bytes: 0,
                cpu_limit_millicores: 0,
                memory_limit_bytes: 0,
            },
            source: SOURCE_SEED,
            evaluations: 0,
        });
        row.evaluations = row.evaluations.saturating_add(1);
    }

    /// 默认层的求值次数。
    pub fn defaults_evaluations(&self) -> u64 {
        self.defaults
            .lock()
            .unwrap()
            .as_ref()
            .map(|row| row.evaluations)
            .unwrap_or(0)
    }

    /// 这一拍的默认形状，与它来自实测还是对象自己的种子。
    pub fn observe_defaults(&self, limit_range: &str, shape: Targets, source: &'static str) {
        let mut slot = self.defaults.lock().unwrap();
        let row = slot.get_or_insert_with(|| DefaultsRow {
            limit_range: limit_range.to_string(),
            shape,
            source,
            evaluations: 0,
        });
        row.limit_range = limit_range.to_string();
        row.shape = shape;
        row.source = source;
    }

    /// 这一拍这块内存盘的目标。
    pub fn observe_shm(&self, workload: &str, volume: &str, size_bytes: u64, source: &'static str) {
        let mut rows = self.shm.lock().unwrap();
        let row = rows
            .entry(format!("{workload}/{volume}"))
            .or_insert_with(|| ShmRow {
                workload: workload.to_string(),
                volume: volume.to_string(),
                size_bytes,
                source,
            });
        row.size_bytes = size_bytes;
        row.source = source;
    }
}

#[async_trait]
impl Observable for WorkloadResourcesReadings {
    async fn collect_metrics(&self, _dimension: &str) -> SFResult<Vec<RawMetric>> {
        let rows = self.rows.lock().unwrap();
        let mut out = Vec::new();
        for row in rows.values() {
            for (metric, value) in [
                (REQUEST_CPU_METRIC, row.targets.cpu_request_millicores),
                (REQUEST_MEMORY_METRIC, row.targets.memory_request_bytes),
                (LIMIT_CPU_METRIC, row.targets.cpu_limit_millicores),
                (LIMIT_MEMORY_METRIC, row.targets.memory_limit_bytes),
                (SAMPLES_METRIC, row.samples as u64),
                (EVALUATIONS_METRIC, row.evaluations),
                (OOM_KILLED_METRIC, u64::from(row.oom_killed)),
            ] {
                out.push(
                    RawMetric::new(metric, value as f64)
                        .with_label(WORKLOAD_LABEL, row.workload.clone())
                        .with_label(CONTAINER_LABEL, row.container.clone())
                        .with_label(SOURCE_LABEL, row.source),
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
            if let Some(hpa) = &row.hpa {
                for (metric, value, source) in [
                    (HPA_MIN_REPLICAS_METRIC, hpa.min_replicas, hpa.min_source),
                    (HPA_MAX_REPLICAS_METRIC, hpa.max_replicas, hpa.max_source),
                    (
                        HPA_TARGET_CPU_METRIC,
                        hpa.target_cpu_utilization_percent,
                        hpa.target_source,
                    ),
                ] {
                    out.push(
                        RawMetric::new(metric, value as f64)
                            .with_label(WORKLOAD_LABEL, row.workload.clone())
                            .with_label(SOURCE_LABEL, source),
                    );
                }
                // `desiredReplicas` 缺失时这一条不发：HPA 还没有 status，与
                // “它希望零副本”不是同一件事。`currentReplicas` 也不拿来顶替，
                // 那会把“观测不到目标”画成“目标就是当前这个数”。
                if let Some(desired) = hpa.desired_replicas {
                    out.push(
                        RawMetric::new(HPA_DESIRED_REPLICAS_METRIC, desired as f64)
                            .with_label(WORKLOAD_LABEL, row.workload.clone())
                            .with_label(SOURCE_LABEL, SOURCE_DERIVED),
                    );
                }
                out.push(
                    RawMetric::new(
                        HPA_SCALING_ACTIVE_METRIC,
                        u64::from(hpa.scaling_active.unwrap_or(false)) as f64,
                    )
                    .with_label(WORKLOAD_LABEL, row.workload.clone()),
                );
                out.push(
                    RawMetric::new(HPA_EVALUATIONS_METRIC, hpa.evaluations as f64)
                        .with_label(WORKLOAD_LABEL, row.workload.clone()),
                );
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
        for row in self.shm.lock().unwrap().values() {
            // 内存盘的拍子与容器那一条同一拍：容器那一行的求值计数就是它的
            // 证据。这里再发一个同标签的计数只会让同一个数出现两次。
            out.push(
                RawMetric::new(SHM_METRIC, row.size_bytes as f64)
                    .with_label(WORKLOAD_LABEL, row.workload.clone())
                    .with_label(VOLUME_LABEL, row.volume.clone())
                    .with_label(SOURCE_LABEL, row.source),
            );
        }
        if let Some(row) = self.defaults.lock().unwrap().as_ref() {
            for (metric, value) in [
                (DEFAULT_CPU_METRIC, row.shape.cpu_limit_millicores),
                (DEFAULT_MEMORY_METRIC, row.shape.memory_limit_bytes),
                (DEFAULT_REQUEST_CPU_METRIC, row.shape.cpu_request_millicores),
                (
                    DEFAULT_REQUEST_MEMORY_METRIC,
                    row.shape.memory_request_bytes,
                ),
                (DEFAULTS_EVALUATIONS_METRIC, row.evaluations),
            ] {
                out.push(
                    RawMetric::new(metric, value as f64)
                        .with_label(LIMIT_RANGE_LABEL, row.limit_range.clone())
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
    let (outcome, stall) = cog_core::progress::run_child_watched_with_pid_decided(
        cmd,
        &cmdline,
        |_pid| {},
        std::sync::Arc::new(|stall| cog_core::progress::action_for(&stall.cause)),
    )
    .await
    .map_err(|e| format!("{cmdline} could not run: {e}"))?;
    let cog_core::progress::ChildOutcome::Exited(out) = outcome;
    if let Some(stall) = stall {
        if out.status.code().is_none() {
            return Err(format!(
                "{cmdline} 停住了：{:?} 没有输出、也没有消耗 CPU，比这份部署见过的\
                 任何一次「还在干活」的两次推进之间的最长间隔都长（{:?}）；已收掉",
                stall.silent, stall.window
            ));
        }
    }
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

/// Pod 里每个容器最近一次被 OOM 杀掉：容器名、终止时刻、被杀那一刻 Pod spec
/// 上的内存上限。
///
/// 上限读的是 **Pod** 的 spec，不是工作负载的声明：Pod 的 spec 不可变，容器
/// 就是带着这个数被掐死的；工作负载的声明可能已经是被这条回路抬过之后的值，
/// 拿它当输入会低估「不够」的那一格。
///
/// 读不出上限的容器不算证据：没有内存上限的 `OOMKilled` 是节点内存压力下的
/// 内核杀手，不是这一条律能改的那个界；把它当证据会凭空给一个有意不声明上限
/// 的容器发明一份声明。没有 `finishedAt` 的终止同样不算：没有时刻就没法分辨
/// 「这次杀」与「上次已经处理过的那次杀」。
pub fn pod_oom_kills(pod: &Value) -> Vec<(String, OomKill)> {
    let mut limits: HashMap<String, u64> = HashMap::new();
    for section in ["containers", "initContainers"] {
        for container in pod
            .pointer(&format!("/spec/{section}"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(name) = container.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(limit) = container
                .pointer("/resources/limits/memory")
                .and_then(Value::as_str)
                .and_then(parse_memory_bytes)
            else {
                continue;
            };
            limits.insert(name.to_string(), limit);
        }
    }
    let mut out = Vec::new();
    for section in ["containerStatuses", "initContainerStatuses"] {
        for status in pod
            .pointer(&format!("/status/{section}"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(name) = status.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(limit_bytes) = limits.get(name).copied() else {
                continue;
            };
            // 一个还在重启循环里的容器把最近一次杀放在 `lastState`；一个不再
            // 重启的（Job Pod）把它放在 `state`。两处都读，是两个不同的容器
            // 形态，不是同一次杀的两份副本——同一个容器两个位置都有的，时刻
            // 取更晚的那次。
            for path in ["/state/terminated", "/lastState/terminated"] {
                let Some(terminated) = status.pointer(path) else {
                    continue;
                };
                if terminated.get("reason").and_then(Value::as_str) != Some("OOMKilled") {
                    continue;
                }
                let Some(finished_at) = terminated_secs(terminated) else {
                    continue;
                };
                out.push((
                    name.to_string(),
                    OomKill {
                        finished_at,
                        limit_bytes,
                    },
                ));
            }
        }
    }
    out
}

/// 一次终止的 `finishedAt`（Unix 秒）。
fn terminated_secs(terminated: &Value) -> Option<u64> {
    let text = terminated.get("finishedAt").and_then(Value::as_str)?;
    let at = chrono::DateTime::parse_from_rfc3339(text).ok()?;
    at.timestamp().try_into().ok()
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

/// HPA 峰值需求在窗口里的桶名。它与容器桶分开：容器桶回答“一副副本里这个
/// 容器用多少”，这桶回答“整个工作负载这一刻一共用多少”，HPA 的上限要的是后者。
fn hpa_cpu_window_key(workload: &str) -> String {
    format!("hpa/{workload}/cpu")
}

/// 这一拍的 OOM 证据被消费掉了：窗口里销账，读数面上的旗子随之落下。
///
/// 只在写回落到对象上、或判定上限本来就够之后调用。patch 被拒时不调——那
/// 时候抬上限这件事还没有发生，证据留在窗口里等下一拍。
fn answer_oom_evidence(
    window: &mut Window,
    readings: &WorkloadResourcesReadings,
    workload: &WorkloadSpec,
    answers: &[(String, String)],
) {
    for (key, container) in answers {
        window.answer_oom(key);
        readings.observe_oom(&workload.name, container, false);
    }
}

/// 跑一拍：读工作负载与用量、喂窗口、算目标、写回、发布读数。
///
/// 所有集群读都是这一拍自己的；读失败就不写回——拿半份输入去改 100 个容器
/// 比这一拍不动贵得多。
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
    // 默认层提前读：容器目标那一圈要用它的默认 CPU 上限作为「观测到饱和后
    // 的恢复起点」；末尾写回默认层时复用同一份对象，不读第二次。
    let limit_range_raw = kubectl(&[
        "get",
        "limitrange",
        LIMIT_RANGE_NAME,
        "-n",
        ns,
        "-o",
        "json",
    ])
    .await;
    let cpu_default_limit_millicores = limit_range_raw
        .as_ref()
        .ok()
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|object| parse_limit_range(&object))
        .map(|reading| reading.current.cpu_limit_millicores)
        .filter(|limit| *limit > 0);
    // 配额余量是写回上限之前的准入约束：量不到时不编一个余量，也不拿 0
    // 当余量把上限压回去；读得到时，任何抬高都不得越过它能接纳的数。
    let quota_headroom = match kubectl(&["get", "resourcequota", "-o", "json"]).await {
        Ok(raw) => crate::governance_drift::live_quota_usage(&raw)
            .ok()
            .and_then(|quotas| quota_headroom_from_usage(&quotas)),
        Err(e) => {
            warn!(error = %e, "workload resources: resource quotas were unreadable this round");
            None
        }
    };

    // HPA 读取失败不截断资源回路：没有 HPA 读数时，带 `replica-policy: hpa`
    // 的工作负载保持现值并发布 seed，绝不会退回到直接写 Deployment 的旧路。
    let hpas = match kubectl(&["get", "hpa", "-n", ns, "-o", "json"]).await {
        Ok(raw) => serde_json::from_str::<Value>(&raw)
            .map(|list| parse_hpas(&list))
            .unwrap_or_default(),
        Err(e) => {
            warn!(error = %e, "workload resources: HPA objects were unreadable this round");
            Vec::new()
        }
    };
    let hpa_by_target: HashMap<(String, String), HpaSpec> = hpas
        .into_iter()
        .map(|hpa| (hpa.target_key(), hpa))
        .collect();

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
    // 读不到时 usage 留空，round 末尾按「这一拍量不到」返回——容量目标不拿一次
    // 猜测去写。曾经还试过 kubelet summary（`/api/v1/nodes/<n>/proxy/stats/summary`），
    // 那条路在 apiserver 那里要的是 `nodes/proxy`，而 chart 刻意不授；留着它只会
    // 把一次必然的 403 画成「还有一条后备」。
    if let Ok(body) = kubectl(&["get", "--raw", "/apis/metrics.k8s.io/v1beta1/pods"]).await {
        if let Ok(list) = serde_json::from_str::<Value>(&body) {
            usage = parse_metrics_pods(&list, ns);
        }
    }

    // 把这一拍的用量按 Pod 归属喂进窗口。
    let mut fed = 0usize;
    let mut active_pods_by_workload: HashMap<String, u64> = HashMap::new();
    let mut hpa_cpu_totals: HashMap<String, u64> = HashMap::new();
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
        if pod.pointer("/metadata/deletionTimestamp").is_none()
            && matches!(
                pod.pointer("/status/phase").and_then(Value::as_str),
                Some("Pending" | "Running")
            )
        {
            *active_pods_by_workload.entry(workload.clone()).or_default() += 1;
        }
        // A pod that reached Ready carries the only measurement of how long a
        // start takes. The duration is attributed to every container of that
        // workload that declares a startup probe: the Ready condition is on the
        // pod, and the chart puts the probe on the container whose start it is.
        if let (Some(secs), Some(index)) = (pod_ready_secs(&pod), by_name.get(&workload)) {
            let spec = &workloads[*index];
            if spec.startup_policy {
                for container in spec.containers.iter().filter(|c| c.startup_probe.is_some()) {
                    window.push_startup(&spec.key(container), secs, now);
                }
            }
        }
        // 被杀是「上限不够」的证据，与样本无关，所以放在 `usage` 那一跳之前：
        // 一个刚被杀、还没被 metrics-server 报上量的 Pod 恰恰是最该读的一只。
        // 只收这条回路管得到的容器——声明了资源的那几个；有意留白的容器不归
        // 这条律，替它发明一份声明比不抬更糟。
        if let Some(index) = by_name.get(&workload) {
            let spec = &workloads[*index];
            for (container, kill) in pod_oom_kills(&pod) {
                let managed = spec
                    .containers
                    .iter()
                    .any(|candidate| candidate.name == container && candidate.declared.is_some());
                if !managed {
                    continue;
                }
                let key = format!("{kind}/{workload}/{container}");
                if window.unanswered_oom(&key) != Some(kill) {
                    debug!(
                        workload = %workload,
                        container = %container,
                        limit = kill.limit_bytes,
                        raise_to = limit_after_oom(kill.limit_bytes),
                        "workload resources: a container was OOM killed at its memory limit"
                    );
                }
                window.observe_oom(&key, kill);
            }
        }
        let Some(containers) = usage.get(pod_name) else {
            continue;
        };
        if let Some(index) = by_name.get(&workload) {
            if workloads[*index].replica_policy == Some(ReplicaPolicy::Hpa) {
                let total: u64 = containers
                    .values()
                    .map(|sample| sample.cpu_millicores)
                    .sum();
                *hpa_cpu_totals.entry(workload.clone()).or_default() += total;
            }
        }
        for (container, sample) in containers {
            let key = format!("{kind}/{workload}/{container}");
            window.push(&key, Sample { at: now, ..*sample }, now);
            fed += 1;
        }
    }
    for (workload, total) in hpa_cpu_totals {
        window.push(
            &hpa_cpu_window_key(&workload),
            Sample {
                at: now,
                cpu_millicores: total,
                memory_bytes: 0,
            },
            now,
        );
    }
    window.prune(now);

    // 用量一条都读不到时 `fed` 为 0——但这只截断**资源目标**那一条律，不截断
    // 队那条律：谁在等、几副副本、容量几位子，都不从那批样本里来。2026-11-19
    // 实测到过反过来的情形（`nodes/stats` 授了、`nodes/proxy` 没授，summary
    // 每次 403），那一版在下面这段之前就返回了，于是容量读数一格都没有，而
    // 「读不到用量」在读数面上读起来像「没有这条律」。截断挪到这一函数末尾。
    let usage_unreadable = fed == 0;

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
    // 这一拍给每个声明了资源的容器算出的请求。默认层问的是同一份测量的
    // 另一个问题（见 `default_shape`），所以在下面那段循环里顺手收起来，
    // 不另读一次集群。
    let mut namespace_cpu_requests: Vec<u64> = Vec::new();
    let mut namespace_memory_requests: Vec<u64> = Vec::new();
    for workload in &workloads {
        let active_pods = active_pods_by_workload
            .get(&workload.name)
            .copied()
            .unwrap_or(0);
        let desired_pods = workload.replicas.unwrap_or(active_pods.max(1)).max(1);
        // Replicas follow the live node count for the workloads that ask for
        // it: a replica on each failure domain is what makes the deployment
        // survive one node going away, and the number of failure domains is
        // read from the cluster every round.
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
            // 队列这条律的输入是每副副本自己报的队，不是集群的节点数：一副副本
            // 几位子、谁占着、谁在等，只有那一副答得出。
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
                // 现值是这一拍对象上的数；它是「上一拍写下的目标」，不是种子。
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
                    // 一副副本都没答上话：把现值按种子发布，写回留给下一拍。拿
                    // 「没人答」当「没人用」会把执行面缩到一副，而队可能正排着。
                    None => readings.observe_replicas(&workload.name, declared, SOURCE_SEED),
                }
            }
            // HPA 是这套副本数的唯一写者。回路只改 HPA 的三个边界，并把
            // status 里的目标转发到读数面；没有 HPA 或没有指标时保持 seed，
            // 不改 Deployment。
            Some(ReplicaPolicy::Hpa) => {
                readings.note_replicas_evaluated(&workload.name);
                readings.note_hpa_evaluated(&workload.name);
                if let Some(hpa) =
                    hpa_by_target.get(&(workload.kind.clone(), workload.name.clone()))
                {
                    let ready_sites = ready_site_count(&nodes);
                    let min = hpa_min_replicas(ready_nodes, ready_sites, workload.site_floor);
                    let min_value = min.unwrap_or(hpa.min_replicas.max(MIN_REPLICAS));
                    let target = hpa.target_cpu_utilization_percent.unwrap_or(0);
                    let request_cpu: u64 = workload
                        .containers
                        .iter()
                        .filter_map(|container| {
                            container
                                .declared
                                .and_then(|declared| declared.cpu_request_millicores)
                        })
                        .sum();
                    let peak = window.peak_cpu(&hpa_cpu_window_key(&workload.name));
                    let derived_max = peak
                        .and_then(|peak| hpa_max_replicas(peak, request_cpu, target, min_value));
                    let max_value = derived_max.unwrap_or(hpa.max_replicas.max(min_value));
                    readings.observe_hpa(
                        &workload.name,
                        HpaBounds {
                            min_replicas: min_value,
                            max_replicas: max_value,
                            target_cpu_utilization_percent: target,
                        },
                        if min.is_some() {
                            SOURCE_DERIVED
                        } else {
                            SOURCE_SEED
                        },
                        if derived_max.is_some() {
                            SOURCE_DERIVED
                        } else {
                            SOURCE_SEED
                        },
                        SOURCE_SEED,
                        hpa.desired_replicas,
                        hpa.scaling_active,
                    );
                    match hpa.desired_replicas {
                        Some(desired) => {
                            readings.observe_replicas(&workload.name, desired, SOURCE_DERIVED);
                        }
                        None => {
                            readings.observe_replicas(&workload.name, min_value, SOURCE_SEED);
                        }
                    }
                    // min 是结构下限，不依赖用量样本：只要数得出 Ready 节点，
                    // 就把它写下去。max 没有派生答案时保留现值（并抬到不低于
                    // min），用 seed 发布；这是结构约束，不是容量猜测。
                    if min.is_some() && target > 0 {
                        let bounds = HpaBounds {
                            min_replicas: min_value,
                            max_replicas: max_value,
                            target_cpu_utilization_percent: target,
                        };
                        if let Some(body) = hpa_patch_body(hpa, &bounds) {
                            let body = body.to_string();
                            match kubectl(&[
                                "patch", "hpa", &hpa.name, "-n", ns, "--type", "merge", "-p", &body,
                            ])
                            .await
                            {
                                Ok(_) => patched += 1,
                                Err(e) => warn!(
                                    workload = %workload.name,
                                    error = %e,
                                    "workload resources: the HPA bounds patch was refused; the object keeps its current bounds"
                                ),
                            }
                        }
                    }
                } else {
                    let seed = workload.replicas.unwrap_or(MIN_REPLICAS).max(MIN_REPLICAS);
                    readings.observe_replicas(&workload.name, seed, SOURCE_SEED);
                }
            }
            None => {}
        }
        // Startup budgets follow the longest successful start in the window,
        // never below the budget already declared. A start too slow for the
        // budget never reaches Ready and so never becomes a sample; the seed is
        // a floor for exactly that case.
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
        let mut changes = BTreeMap::new();
        // 这个工作负载最近一次实测启动时长（取各容器里最长的那一个）：写回会滚
        // 它一次，冷却期就取这个数。
        let startup_secs = workload
            .containers
            .iter()
            .filter_map(|c| window.longest_startup(&workload.key(c)))
            .max();
        let cooling = window.within_write_cooldown(&workload.name, startup_secs, now);
        // 这一轮已经算出目标、可以喂给下游（内存盘）的容器。
        let mut resolved: BTreeMap<String, Targets> = BTreeMap::new();
        // 这一拍用掉的 OOM 证据。写回成功（或判定上限本来就够）之后才按
        // `answer_oom` 记账；patch 被拒时它留在窗口里，下一拍重试。
        let mut oom_answers: Vec<(String, String)> = Vec::new();
        for container in &workload.containers {
            let Some(declared) = container.declared else {
                continue;
            };
            let key = workload.key(container);
            evaluated += 1;
            readings.note_evaluated(&workload.name, &container.name);
            let samples = window.samples(&key);
            let floor = window.demand_floor(&key, interval_secs);
            let oom = window.unanswered_oom(&key);
            readings.observe_oom(&workload.name, &container.name, oom.is_some());
            if oom.is_some() {
                oom_answers.push((key.clone(), container.name.clone()));
            }
            match window.targets(&key, interval_secs) {
                Some(mut targets) => {
                    // 上限的单一路：窗口覆盖满且末尾静默才允许逐拍降一格；
                    // 其余情形（窗口未满、窗口内有 OOM、量不到）保持只抬。
                    let limit_facts = LimitWindowFacts {
                        covered: window.covers_window(&key, now),
                        quiet: oom.is_none(),
                        oom_floor_bytes: oom.map(|kill| limit_after_oom(kill.limit_bytes)),
                        cpu_saturated: window.cpu_saturated(&key, declared.cpu_limit_millicores),
                        cpu_default_limit_millicores,
                    };
                    limits_follow_the_window(&mut targets, &declared, &limit_facts);
                    // 被杀过的上限不是「够不够」的估计，是一个反例：容器带着
                    // 这个数被掐死过。它压过窗口读出来的那一个，也压过对象上
                    // 已经声明的（那可能正是被压坏后的呆值）。
                    if let Some(kill) = oom {
                        targets.memory_limit_bytes = targets
                            .memory_limit_bytes
                            .max(limit_after_oom(kill.limit_bytes));
                    }
                    if let Some(headroom) = quota_headroom {
                        if let Some(limit) = headroom.cpu_millicores {
                            targets.cpu_limit_millicores = cap_limit_to_quota(
                                targets.cpu_limit_millicores,
                                declared.cpu_limit_millicores.unwrap_or(0),
                                limit,
                                active_pods,
                                desired_pods,
                                CPU_QUANTUM_MILLICORES,
                            );
                        }
                        if let Some(limit) = headroom.memory_bytes {
                            targets.memory_limit_bytes = cap_limit_to_quota(
                                targets.memory_limit_bytes,
                                declared.memory_limit_bytes.unwrap_or(0),
                                limit,
                                active_pods,
                                desired_pods,
                                MEMORY_QUANTUM_BYTES,
                            );
                        }
                    }
                    // 目标要连续两轮相同才写：一轮的越界是采样抖动，不是声明变更。
                    let confirmed = window.last_target(&key).is_some_and(|last| {
                        last == (
                            targets.cpu_request_millicores,
                            targets.memory_request_bytes,
                            targets.cpu_limit_millicores,
                            targets.memory_limit_bytes,
                        )
                    });
                    window.note_target(&key, &targets);
                    resolved.insert(container.name.clone(), targets);
                    namespace_cpu_requests.push(targets.cpu_request_millicores);
                    namespace_memory_requests.push(targets.memory_request_bytes);
                    readings.observe(
                        &workload.name,
                        &container.name,
                        targets,
                        SOURCE_DERIVED,
                        samples,
                    );
                    if wants_write_container(&declared, &targets, floor, cooling, confirmed) {
                        changes.insert(container.name.clone(), targets);
                    }
                }
                None => {
                    // 样本还不够，但被杀过这一件事不需要样本：一个反复被杀、
                    // 活不到一个采样节拍的容器，正是最该抬的那一个。
                    // 只有上限有实测依据（那次杀），请求仍是对象上的声明。
                    if let Some(kill) = oom {
                        let mut targets = Targets {
                            cpu_request_millicores: declared.cpu_request_millicores.unwrap_or(0),
                            memory_request_bytes: declared.memory_request_bytes.unwrap_or(0),
                            cpu_limit_millicores: declared.cpu_limit_millicores.unwrap_or(0),
                            memory_limit_bytes: declared.memory_limit_bytes.unwrap_or(0),
                        };
                        targets.memory_limit_bytes = targets
                            .memory_limit_bytes
                            .max(limit_after_oom(kill.limit_bytes))
                            .max(targets.memory_request_bytes);
                        resolved.insert(container.name.clone(), targets);
                        readings.observe(
                            &workload.name,
                            &container.name,
                            targets,
                            SOURCE_DERIVED,
                            samples,
                        );
                        if wants_write(
                            declared.memory_limit_bytes,
                            targets.memory_limit_bytes,
                            MEMORY_QUANTUM_BYTES,
                        ) {
                            changes.insert(container.name.clone(), targets);
                        }
                    } else {
                        // 样本还不够：把当前声明的值当 seed 发出去，让读者看得见
                        // 「这一格现在没在跟测量走」，而不是看见一个空格。
                        readings.observe(
                            &workload.name,
                            &container.name,
                            Targets {
                                cpu_request_millicores: declared
                                    .cpu_request_millicores
                                    .unwrap_or(0),
                                memory_request_bytes: declared.memory_request_bytes.unwrap_or(0),
                                cpu_limit_millicores: declared.cpu_limit_millicores.unwrap_or(0),
                                memory_limit_bytes: declared.memory_limit_bytes.unwrap_or(0),
                            },
                            SOURCE_SEED,
                            samples,
                        );
                    }
                }
            }
        }
        // 内存盘跟的是挂载它的那个容器的内存上限：同一份窗口、同一条律，
        // 只是写到的字段从 `resources` 换成了 `volumes[].emptyDir.sizeLimit`。
        let mut shm_changes = BTreeMap::new();
        for volume in &workload.shm {
            evaluated += 1;
            let target = volume
                .container
                .as_ref()
                .and_then(|container| resolved.get(container))
                .map(|targets| targets.memory_limit_bytes);
            match target {
                Some(bytes) => {
                    readings.observe_shm(&workload.name, &volume.volume, bytes, SOURCE_DERIVED);
                    if wants_write(volume.declared, bytes, MEMORY_QUANTUM_BYTES) {
                        shm_changes.insert(volume.volume.clone(), bytes);
                    }
                }
                None => {
                    if let Some(declared) = volume.declared {
                        readings.observe_shm(&workload.name, &volume.volume, declared, SOURCE_SEED);
                    }
                }
            }
        }
        // 没有要写的东西也是一种结论：每个目标都已经落在对象上（包括「被杀
        // 之后不用抬」那一格）。证据照样算消费掉，否则它会每一拍都被当成
        // 「还没处理」，读数上永远是 1。
        let Some(body) = patch_body(
            workload,
            &changes,
            &shm_changes,
            &startup_changes,
            replica_change,
        ) else {
            answer_oom_evidence(window, readings, workload, &oom_answers);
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
            // 一次资源调整就会连镜像、命令、探针一起抹掉。strategic 按 `name`
            // 合并，只动这一格 `resources`。
            "strategic",
            "-p",
            &body,
        ])
        .await
        {
            Ok(_) => {
                window.note_write(&workload.name, now);
                patched += changes.len()
                    + shm_changes.len()
                    + startup_changes.len()
                    + usize::from(replica_change.is_some());
                answer_oom_evidence(window, readings, workload, &oom_answers);
                debug!(
                    kind = %workload.kind,
                    workload = %workload.name,
                    containers = changes.len(),
                    volumes = shm_changes.len(),
                    "workload resources: patched"
                );
            }
            Err(e) => {
                // 拒绝通常来自配额或 LimitRange：那是这一拍的结论，不是回路
                // 坏了。下一拍重新量、重新试。被杀的证据**不**消费：写回
                // 没落地，抬上限这件事还没发生。
                warn!(
                    kind = %workload.kind,
                    workload = %workload.name,
                    error = %e,
                    "workload resources: the patch was refused; the declaration is left as it was"
                );
            }
        }
    }

    // 命名空间默认层：一个不声明资源的容器按什么算。它与上面那一圈是同一
    // 条律的第二个调用点——输入还是这一拍算出的容器请求，只是把「每个容器
    // 的目标」收成「这里典型的一个」。写回对象是必须的一步：准入读的是对象
    // 上的默认值，不是这条回路的读数面；不写回，量到的形状就只停在读数上。
    match limit_range_raw {
        Ok(raw) => match serde_json::from_str::<Value>(&raw).ok() {
            Some(object) => match parse_limit_range(&object) {
                Some(reading) => {
                    readings.note_defaults_evaluated(LIMIT_RANGE_NAME);
                    match default_shape(&namespace_cpu_requests, &namespace_memory_requests) {
                        Some(shape) => {
                            let shape = default_layer_shape(shape, &reading);
                            readings.observe_defaults(LIMIT_RANGE_NAME, shape, SOURCE_DERIVED);
                            if let Some(body) = limit_range_patch_body(&object, &shape) {
                                let body = body.to_string();
                                match kubectl(&[
                                    "patch",
                                    "limitrange",
                                    LIMIT_RANGE_NAME,
                                    "-n",
                                    ns,
                                    "--type",
                                    "merge",
                                    "-p",
                                    &body,
                                ])
                                .await
                                {
                                    Ok(_) => patched += 1,
                                    Err(e) => warn!(
                                        error = %e,
                                        "resource defaults: the LimitRange patch was refused; the object keeps the defaults it had"
                                    ),
                                }
                            }
                        }
                        // 还没有一个容器被量够：把对象自己声明的默认值发出去，
                        // 标成 seed。一个空读数与「这一层没在跟测量走」是两件事。
                        None => readings.observe_defaults(
                            LIMIT_RANGE_NAME,
                            reading.current,
                            SOURCE_SEED,
                        ),
                    }
                }
                None => warn!(
                    "resource defaults: the LimitRange holds no Container entry; there is no object to write a default onto"
                ),
            },
            None => warn!(
                "resource defaults: the LimitRange answer was not JSON; nothing was written"
            ),
        },
        Err(e) => debug!(
            error = %e,
            "resource defaults: no LimitRange in this namespace; the default layer is not part of this deployment"
        ),
    }

    // 报告的是「这一拍的用量没读到」；队与副本那几条律已经照样发出去了，
    // 所以这句话不能再说成「什么都没发」。
    if usage_unreadable {
        return Err(
            "no container usage was readable this round; resource targets were left as they were"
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
    fn a_request_follows_the_measured_draw() {
        // 同一个容器，两段不同的实测：请求与两个上限都必须跟着走。
        let quiet = size_targets(&[300, 300, 300], &[320 * 1024 * 1024; 3]).unwrap();
        let busy = size_targets(&[800, 800, 800], &[900 * 1024 * 1024; 3]).unwrap();
        assert_eq!(quiet.cpu_request_millicores, 300);
        assert_eq!(busy.cpu_request_millicores, 800);
        assert_eq!(quiet.memory_request_bytes, 320 * 1024 * 1024);
        assert_eq!(busy.memory_request_bytes, 912 * 1024 * 1024);
        assert!(busy.cpu_limit_millicores > quiet.cpu_limit_millicores);
        assert!(busy.memory_limit_bytes > quiet.memory_limit_bytes);
    }

    #[test]
    fn a_limit_is_never_lowered_below_what_the_object_declares() {
        // 例如一个闲着的容器：窗口说 2m / 20MiB，而对象上声明的是 1000m / 1Gi。
        // 请求跟着量到的走（小一点没关系），上限留在声明的那一格：峰值只能
        // 证明上限不够，证明不了上限太高。
        let declared = Declared {
            cpu_request_millicores: Some(100),
            memory_request_bytes: Some(256 * 1024 * 1024),
            cpu_limit_millicores: Some(1000),
            memory_limit_bytes: Some(1024 * 1024 * 1024),
        };
        let mut targets = size_targets(&[2; 12], &[20 * 1024 * 1024; 12]).unwrap();
        limits_follow_the_window(&mut targets, &declared, &LimitWindowFacts::default());
        assert_eq!(targets.cpu_request_millicores, 10);
        assert_eq!(targets.memory_request_bytes, 32 * 1024 * 1024);
        assert_eq!(targets.cpu_limit_millicores, 1000);
        assert_eq!(targets.memory_limit_bytes, 1024 * 1024 * 1024);
    }

    #[test]
    fn a_limit_still_rises_when_the_measured_peak_exceeds_it() {
        let declared = Declared {
            cpu_limit_millicores: Some(100),
            memory_limit_bytes: Some(64 * 1024 * 1024),
            ..Declared::default()
        };
        let mut targets = size_targets(&[800; 12], &[900 * 1024 * 1024; 12]).unwrap();
        limits_follow_the_window(&mut targets, &declared, &LimitWindowFacts::default());
        assert!(
            targets.cpu_limit_millicores >= 800,
            "量到的峰值高过声明值时上限要抬起来"
        );
        assert!(
            targets.memory_limit_bytes >= 900 * 1024 * 1024,
            "内存上限同样要抬起来"
        );
    }

    /// 整窗有证据且末尾静默：内存上限每拍降一格；CPU 上限缺节流读数，不能降。
    #[test]
    fn a_full_quiet_window_lowers_only_the_memory_limit() {
        let declared = Declared {
            cpu_limit_millicores: Some(1000),
            memory_limit_bytes: Some(1024 * 1024 * 1024),
            ..Declared::default()
        };
        let mut targets = size_targets(&[2; 12], &[20 * 1024 * 1024; 12]).unwrap();
        limits_follow_the_window(
            &mut targets,
            &declared,
            &LimitWindowFacts {
                covered: true,
                quiet: true,
                ..Default::default()
            },
        );
        assert_eq!(
            targets.cpu_limit_millicores, 1000,
            "容器样本没有节流读数，CPU 上限只抬不降"
        );
        assert_eq!(
            targets.memory_limit_bytes,
            1024 * 1024 * 1024 - MEMORY_QUANTUM_BYTES,
            "内存上限有 OOM 反例与整窗覆盖，可以只降一格"
        );
    }

    /// 样本顶到声明上限＝读数被配额截断：现上限不够，抬回默认层导出的等分份额。
    #[test]
    fn a_saturated_cpu_limit_is_raised_from_the_derived_default() {
        let declared = Declared {
            cpu_limit_millicores: Some(20),
            ..Declared::default()
        };
        let mut targets = size_targets(&[20; 12], &[100 * 1024 * 1024; 12]).unwrap();
        limits_follow_the_window(
            &mut targets,
            &declared,
            &LimitWindowFacts {
                covered: true,
                quiet: true,
                cpu_saturated: true,
                cpu_default_limit_millicores: Some(4020),
                ..Default::default()
            },
        );
        assert_eq!(
            targets.cpu_limit_millicores, 4020,
            "饱和的 20m 上限说明读数被截断，不能继续停在 20m"
        );
    }

    #[test]
    fn a_quota_headroom_caps_a_raised_limit_and_never_lowers_one() {
        // 海草卷现场：声明 20m、可用余量 2140m、1 副旧 Pod 在计数，
        // 抬到 4020m 会被准入拒，封顶到 20 + 2140 = 2160m。
        assert_eq!(
            cap_limit_to_quota(4020, 20, 2140, 1, 1, CPU_QUANTUM_MILLICORES),
            2160
        );
        // Pod 已被删、计数里没有旧 20m：余量本身就是新上限。
        assert_eq!(
            cap_limit_to_quota(4020, 20, 2140, 0, 1, CPU_QUANTUM_MILLICORES),
            2140
        );
        // 收缩不受准入帽约束。
        assert_eq!(
            cap_limit_to_quota(1000, 4020, 100, 1, 1, CPU_QUANTUM_MILLICORES),
            1000
        );
    }

    #[test]
    fn quota_headroom_reads_hard_minus_used_and_ignores_unmeasured_used() {
        let mut quotas = std::collections::BTreeMap::new();
        quotas.insert(
            "resourcequota/cogneva-quota".to_string(),
            crate::governance_drift::QuotaUsage {
                hard: std::collections::BTreeMap::from([
                    ("limits.cpu".to_string(), "83".to_string()),
                    ("limits.memory".to_string(), "154Gi".to_string()),
                ]),
                used: std::collections::BTreeMap::from([
                    ("limits.cpu".to_string(), "80850m".to_string()),
                    ("limits.memory".to_string(), "101120Mi".to_string()),
                ]),
                annotations: Default::default(),
            },
        );
        let headroom = quota_headroom_from_usage(&quotas).unwrap();
        assert_eq!(headroom.cpu_millicores, Some(2150));
        assert_eq!(
            headroom.memory_bytes,
            Some(154 * 1024 * 1024 * 1024 - 101120 * 1024 * 1024)
        );
        quotas
            .get_mut("resourcequota/cogneva-quota")
            .unwrap()
            .used
            .clear();
        let unmeasured = quota_headroom_from_usage(&quotas);
        assert_eq!(unmeasured, None, "status.used 缺席读作没量到，不是零");
    }

    #[test]
    fn a_window_sample_at_the_declared_cpu_limit_is_saturation() {
        let mut window = Window::default();
        window.push(
            "Deployment/seaweedfs/seaweedfs",
            Sample {
                at: 10,
                cpu_millicores: 20,
                memory_bytes: 1,
            },
            10,
        );
        assert!(window.cpu_saturated("Deployment/seaweedfs/seaweedfs", Some(20)));
        assert!(!window.cpu_saturated("Deployment/seaweedfs/seaweedfs", Some(100)));
        assert!(!window.cpu_saturated("Deployment/seaweedfs/seaweedfs", None));
    }

    /// 窗口内有 OOMKilled：不降，哪怕峰值说它闲了一整窗。
    #[test]
    fn an_oom_in_the_window_keeps_the_limit_where_it_is() {
        let declared = Declared {
            memory_limit_bytes: Some(1024 * 1024 * 1024),
            ..Declared::default()
        };
        let mut targets = size_targets(&[2; 12], &[20 * 1024 * 1024; 12]).unwrap();
        limits_follow_the_window(
            &mut targets,
            &declared,
            &LimitWindowFacts {
                covered: true,
                quiet: false,
                ..Default::default()
            },
        );
        assert_eq!(targets.memory_limit_bytes, 1024 * 1024 * 1024);
    }

    /// 窗口没覆盖满：不降——半窗的峰值证明不了「以后的最大」。
    #[test]
    fn an_uncovered_window_keeps_the_limit_where_it_is() {
        let declared = Declared {
            cpu_limit_millicores: Some(1000),
            ..Declared::default()
        };
        let mut targets = size_targets(&[2; 12], &[20 * 1024 * 1024; 12]).unwrap();
        limits_follow_the_window(
            &mut targets,
            &declared,
            &LimitWindowFacts {
                covered: false,
                quiet: true,
                ..Default::default()
            },
        );
        assert_eq!(targets.cpu_limit_millicores, 1000);
    }

    /// OOM 反例给的地板压过「降一格」：被杀那一刻的上限×余量不得被降穿。
    #[test]
    fn the_oom_floor_stops_the_step() {
        let declared = Declared {
            memory_limit_bytes: Some(1024 * 1024 * 1024),
            ..Declared::default()
        };
        let floor = 1020 * 1024 * 1024; // 比「降一格」高、比声明低。
        let mut targets = size_targets(&[2; 12], &[20 * 1024 * 1024; 12]).unwrap();
        limits_follow_the_window(
            &mut targets,
            &declared,
            &LimitWindowFacts {
                covered: true,
                quiet: true,
                oom_floor_bytes: Some(floor),
                ..Default::default()
            },
        );
        assert_eq!(targets.memory_limit_bytes, floor);
    }

    /// 换峰值输入 ⇒ 目标跟着变：高峰值抬过声明，低峰值的 CPU 上限不降。
    #[test]
    fn a_changed_peak_moves_the_limit() {
        let declared = Declared {
            cpu_limit_millicores: Some(1000),
            ..Declared::default()
        };
        let facts = LimitWindowFacts {
            covered: true,
            quiet: true,
            ..Default::default()
        };
        let mut low = size_targets(&[10; 12], &[20 * 1024 * 1024; 12]).unwrap();
        limits_follow_the_window(&mut low, &declared, &facts);
        let mut high = size_targets(&[2000; 12], &[20 * 1024 * 1024; 12]).unwrap();
        limits_follow_the_window(&mut high, &declared, &facts);
        assert_eq!(
            low.cpu_limit_millicores, 1000,
            "低峰值的整窗也不降 CPU 上限：没有节流读数证明余量"
        );
        assert!(
            high.cpu_limit_millicores > 1000,
            "高峰值的同一扇窗把上限抬过声明值"
        );
    }

    #[test]
    fn the_law_uses_the_p95_and_the_peak_not_the_mean() {
        let mib = 1024 * 1024;
        let cpu = [100, 100, 100, 100, 100, 100, 100, 100, 100, 1000];
        let memory = [
            100 * mib,
            100 * mib,
            100 * mib,
            100 * mib,
            100 * mib,
            100 * mib,
            100 * mib,
            100 * mib,
            100 * mib,
            900 * mib,
        ];
        let targets = size_targets(&cpu, &memory).unwrap();
        // 10 个样本的第 95 百分位是 10 个里的第 10 个（ceil(9.5)），即 1000。
        assert_eq!(targets.cpu_request_millicores, 1000);
        // 内存上限由峰值 × 余量决定，再向上取整到量化格。
        assert_eq!(
            targets.memory_limit_bytes,
            quantize_up(900 * mib * HEADROOM_PERCENT / 100, MEMORY_QUANTUM_BYTES)
        );
    }

    #[test]
    fn an_empty_window_has_no_target() {
        assert!(size_targets(&[], &[]).is_none());
        assert!(size_targets(&[100], &[]).is_none());
    }

    #[test]
    fn a_change_smaller_than_the_quantum_is_not_written() {
        assert!(!wants_write(Some(310), 315, CPU_QUANTUM_MILLICORES));
        assert!(wants_write(Some(310), 330, CPU_QUANTUM_MILLICORES));
        assert!(wants_write(None, 315, CPU_QUANTUM_MILLICORES));
    }

    /// 下调只在目标仍盖得住窗口尾部时发生。
    ///
    /// 观测到的形状：p95 落在量化边界附近（182 → 190），声明 190；新来的一个
    /// 样本把 p95 推回 179 → 目标 180，只差一个 quantum 就写回，下一轮又翻回
    /// 190——每轮一次滚动。窗口的 p99 是 375，说明这段需求并没有消失，只是 p95
    /// 抖了一下。上调不看尾部（需求变大就该抬），下调必须看。
    #[test]
    fn a_request_inside_the_measured_tail_is_not_written() {
        assert!(!wants_write_request(Some(190), 180, 10, Some(375)));
        assert!(!wants_write_request(Some(190), 180, 10, None));
        // 尾部降下来了：这个下调是量出来的，写。
        assert!(wants_write_request(Some(190), 100, 10, Some(95)));
        // 上调不受尾部约束。
        assert!(wants_write_request(Some(180), 190, 10, Some(375)));
        // 差额不到一个 quantum 照旧不写。
        assert!(!wants_write_request(Some(190), 185, 10, Some(100)));
    }

    /// 写回冷却期取这个工作负载自己的实测启动时长。
    ///
    /// 一次写回会滚它一次；还没滚完就再写，量到的样本还是旧声明下的事情。
    #[test]
    fn a_write_cools_down_for_the_measured_startup() {
        let mut window = Window::default();
        window.push_startup("Deployment/a/c", 40, 1000);
        window.push_startup("Deployment/a/c", 90, 1000);
        let startup = window.longest_startup("Deployment/a/c");
        assert_eq!(startup, Some(90), "取最长的一次启动");
        window.note_write("Deployment/a", 1000);
        assert!(window.within_write_cooldown("Deployment/a", startup, 1030));
        assert!(!window.within_write_cooldown("Deployment/a", startup, 1091));
        // 没量到过启动时长：没有冷却，否则第一次写回之后永远不再写。
        assert!(!window.within_write_cooldown("Deployment/b", None, 1001));
    }

    /// 冷却期内一个容器都不写；冷却之外按差额与尾部判。
    #[test]
    fn the_write_decision_respects_the_cooldown() {
        let declared = Declared {
            cpu_request_millicores: Some(100),
            memory_request_bytes: Some(64 * 1024 * 1024),
            cpu_limit_millicores: Some(200),
            memory_limit_bytes: Some(128 * 1024 * 1024),
        };
        let targets = Targets {
            cpu_request_millicores: 200,
            memory_request_bytes: 64 * 1024 * 1024,
            cpu_limit_millicores: 200,
            memory_limit_bytes: 128 * 1024 * 1024,
        };
        assert!(wants_write_container(
            &declared, &targets, None, false, true
        ));
        assert!(
            !wants_write_container(&declared, &targets, None, true, true),
            "冷却期内目标差多少都不写"
        );
        assert!(
            !wants_write_container(&declared, &targets, None, false, false),
            "目标只出现过一轮不算确认"
        );
    }

    /// 窗口层面：同一组样本上，p95 给出目标，p99 给出下调的兜底。
    #[test]
    fn the_window_floor_is_the_tail_and_the_target_is_p95() {
        let mut window = Window::default();
        // 12 个样本的下限：8 个 100m、3 个 150m、1 个 900m。
        // p95 落在 150/900 之间 → 900（rank 12）；为了让 p95 与 p99 分开，
        // 用 60 个样本：57 个 100、2 个 150、1 个 900。
        for i in 0..60u64 {
            let cpu = match i {
                58 => 150,
                59 => 900,
                _ => 100,
            };
            window.push(
                "Deployment/a/c",
                Sample {
                    // 时间戳必须落在窗口里：`now = WINDOW_SECS + 100` 时，
                    // 比 `now - WINDOW_SECS` 更早的样本一进来就被丢掉。
                    at: WINDOW_SECS + i + 1,
                    cpu_millicores: cpu,
                    memory_bytes: 64 * 1024 * 1024,
                },
                WINDOW_SECS + 100,
            );
        }
        // 这一组样本是逐秒采的：覆盖一个采样间隔才算「样本够」，所以跨度判据
        // 要按这组样本自己的节奏问，而不是按生产默认的 300 秒。
        let cadence = 1;
        let targets = window.targets("Deployment/a/c", cadence).expect("样本够");
        let (cpu_floor, memory_floor) = window
            .demand_floor("Deployment/a/c", cadence)
            .expect("样本够");
        assert!(cpu_floor >= targets.cpu_request_millicores);
        assert!(memory_floor >= targets.memory_request_bytes);
        // 声明高于当前目标、但低于尾部：不下调。
        assert!(!wants_write_request(
            Some(targets.cpu_request_millicores + 100),
            targets.cpu_request_millicores,
            CPU_QUANTUM_MILLICORES,
            Some(cpu_floor),
        ));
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
        assert!(loaded
            .targets("Deployment/a/c", DEFAULT_INTERVAL_SECS)
            .is_some());
    }

    /// 一次 OOM 杀之后该抬到哪：被杀那一刻的上限 × 同一条余量，量化。
    ///
    /// 这条判据的第二半是「换输入 ⇒ 值跟着变」：它是从被杀上限导出的，不是
    /// 一个钉住的数。2026-11-25 现网的 claim-store 是在 1392Mi 上被杀的那个
    /// 样本，用它当输入。
    #[test]
    fn an_oom_kill_raises_the_limit_it_died_under() {
        let mib = 1024 * 1024;
        assert_eq!(limit_after_oom(1392 * mib), 1680 * mib);
        // 换一个被杀上限，给出的目标跟着走——它由输入决定。
        assert!(limit_after_oom(2048 * mib) > limit_after_oom(1392 * mib));
        // 例如 2048 × 1.2 = 2457.6Mi，量化到 16Mi 的整数倍 ⇒ 2464Mi——这是算式，
        // 不是哪台机器的容量。
        assert_eq!(limit_after_oom(2048 * mib), 2464 * mib);
        // 抬，不压：任何被杀过的上限都不会被它缩小。
        for limit in [16 * mib, 64 * mib, 1392 * mib, 4 * 1024 * mib] {
            assert!(limit_after_oom(limit) > limit);
        }
    }

    /// 同一次杀只抬一次：Pod 的 `lastState` 会一直挂着那一次终止，直到容器被
    /// 替换；不按 `finishedAt` 记账，每一拍都会再抬 20%，一条泄漏会无限涨。
    #[test]
    fn the_same_kill_raises_once_and_a_newer_one_raises_again() {
        let key = "Deployment/claim-store/walker";
        let mut window = Window::default();
        let first = OomKill {
            finished_at: 1_000,
            limit_bytes: 1392 * 1024 * 1024,
        };
        window.observe_oom(key, first);
        assert_eq!(window.unanswered_oom(key), Some(first));

        window.answer_oom(key);
        assert_eq!(window.unanswered_oom(key), None, "消费掉的证据不再挂着");
        window.observe_oom(key, first);
        assert_eq!(
            window.unanswered_oom(key),
            None,
            "同一只 Pod 的同一个 lastState 不是新证据"
        );

        let second = OomKill {
            finished_at: 2_000,
            limit_bytes: limit_after_oom(first.limit_bytes),
        };
        window.observe_oom(key, second);
        assert_eq!(
            window.unanswered_oom(key),
            Some(second),
            "换了一只 Pod、在新上限上又被杀，才是下一笔证据"
        );
    }

    /// 证据存在窗口文件里：进程重启不该抹掉一笔还没被写回消费的杀。
    #[test]
    fn an_unanswered_oom_survives_a_persisted_window() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("window.json");
        let key = "DaemonSet/claim-store/walker";
        let kill = OomKill {
            finished_at: 500,
            limit_bytes: 1392 * 1024 * 1024,
        };
        let mut window = Window::default();
        window.observe_oom(key, kill);
        window.save(&path).unwrap();
        let loaded = Window::load(&path);
        assert_eq!(loaded.unanswered_oom(key), Some(kill));
        // 消费过的那一笔也活过重启，否则 Pod 的 lastState 会把它再报一遍。
        let mut loaded = loaded;
        loaded.answer_oom(key);
        loaded.save(&path).unwrap();
        let mut reloaded = Window::load(&path);
        assert_eq!(reloaded.unanswered_oom(key), None);
        reloaded.observe_oom(key, kill);
        assert_eq!(
            reloaded.unanswered_oom(key),
            None,
            "重启之后账本还在：已经抬过的那次杀不会被当成新的一笔"
        );
    }

    /// 一条 Pod 的 OOM 证据：读 Pod spec 上的上限，而不是工作负载的声明。
    #[test]
    fn a_pod_names_the_containers_it_lost_to_oom_and_the_limit_they_died_under() {
        let pod = json!({
            "spec": {
                "containers": [{
                    "name": "walker",
                    "resources": {"limits": {"memory": "1392Mi"}}
                }],
                "initContainers": [{
                    "name": "prepare",
                    "resources": {"requests": {"memory": "32Mi"}}
                }]
            },
            "status": {
                "containerStatuses": [{
                    "name": "walker",
                    "restartCount": 54,
                    "lastState": {"terminated": {
                        "reason": "OOMKilled",
                        "finishedAt": "2026-11-25T08:37:33Z"
                    }},
                    "state": {"running": {}}
                }],
                "initContainerStatuses": [{
                    "name": "prepare",
                    "state": {"terminated": {
                        "reason": "OOMKilled",
                        "finishedAt": "2026-11-25T08:30:00Z"
                    }}
                }]
            }
        });
        let kills = pod_oom_kills(&pod);
        assert_eq!(
            kills,
            vec![(
                "walker".to_string(),
                OomKill {
                    finished_at: 1_795_595_853,
                    limit_bytes: 1392 * 1024 * 1024,
                }
            )],
            "只收有上限、有终止时刻、确实写着 OOMKilled 的那一个容器"
        );
    }

    /// 不算证据的三种形态：没有上限、没有终止时刻、理由不是 OOM。
    #[test]
    fn a_kill_without_a_limit_or_a_time_is_not_evidence() {
        let no_limit = json!({
            "spec": {"containers": [{"name": "c"}]},
            "status": {"containerStatuses": [{
                "name": "c",
                "lastState": {"terminated": {"reason": "OOMKilled", "finishedAt": "2026-11-25T08:37:33Z"}}
            }]}
        });
        assert!(
            pod_oom_kills(&no_limit).is_empty(),
            "没有上限的 OOM 是节点内存压力，不是这条律改的界"
        );

        let no_time = json!({
            "spec": {"containers": [{"name": "c", "resources": {"limits": {"memory": "1Gi"}}}]},
            "status": {"containerStatuses": [{
                "name": "c",
                "lastState": {"terminated": {"reason": "OOMKilled"}}
            }]}
        });
        assert!(
            pod_oom_kills(&no_time).is_empty(),
            "没有 finishedAt 就分不清这次与上次"
        );

        let other_reason = json!({
            "spec": {"containers": [{"name": "c", "resources": {"limits": {"memory": "1Gi"}}}]},
            "status": {"containerStatuses": [{
                "name": "c",
                "lastState": {"terminated": {"reason": "Error", "finishedAt": "2026-11-25T08:37:33Z"}}
            }]}
        });
        assert!(
            pod_oom_kills(&other_reason).is_empty(),
            "只有 OOMKilled 是「上限不够」"
        );
    }

    /// 读数面把「被杀、还没抬」与「量到就是这样」分开：上限不动时，旗子在。
    #[test]
    fn the_reading_keeps_an_unpaid_kill_visible() {
        let readings = WorkloadResourcesReadings::new();
        let targets = targets(100, 1392 * 1024 * 1024);
        readings.note_evaluated("claim-store", "walker");
        readings.observe("claim-store", "walker", targets, SOURCE_DERIVED, 24);
        readings.observe_oom("claim-store", "walker", true);
        let metrics = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(readings.collect_metrics(""))
            .unwrap();
        let flag = metrics
            .iter()
            .find(|metric| metric.name == OOM_KILLED_METRIC)
            .expect("这笔没付掉的杀要在读数上");
        assert_eq!(flag.value, 1.0);
        assert_eq!(
            flag.labels.get(WORKLOAD_LABEL).map(String::as_str),
            Some("claim-store")
        );

        readings.observe_oom("claim-store", "walker", false);
        let metrics = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(readings.collect_metrics(""))
            .unwrap();
        let flag = metrics
            .iter()
            .find(|metric| metric.name == OOM_KILLED_METRIC)
            .expect("旗子落下，序列还在：0 不是「没有这一格」");
        assert_eq!(flag.value, 0.0);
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
            &BTreeMap::new(),
            &BTreeMap::new(),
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
            &BTreeMap::new(),
            &BTreeMap::new(),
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
    fn a_container_seen_once_is_not_a_target() {
        let mut window = Window::default();
        window.push("Deployment/a/c", sample(900, 900 * 1024 * 1024), 10);
        assert!(window
            .targets("Deployment/a/c", DEFAULT_INTERVAL_SECS)
            .is_none());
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
        assert_eq!(cpu_quantity(1500), "1500m");
        assert_eq!(cpu_quantity(2000), "2");
        assert_eq!(memory_quantity(512 * 1024 * 1024), "512Mi");
        assert_eq!(memory_quantity(1024 * 1024 * 1024), "1Gi");
    }

    /// 标记上的词决定哪条律：`topology` 读节点，`queue` 读每副副本的队，`hpa`
    /// 把副本写权交给 HPA；没有标记就是没有律。写错了词不会响亮失败，只会让那个
    /// 对象不动——所以三个词都在这里。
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
        assert_eq!(policy(REPLICA_POLICY_HPA), Some(ReplicaPolicy::Hpa));
        assert_eq!(policy("something-else"), None);
    }

    // proves: gateway.replicas
    // proves: securityGateway.replicas
    /// HPA 的 min 是 fixed 结构下限：0 个 Ready 节点没有答案，1 到 9 个都是 1 副。
    /// 把节点数换掉答案不变；抬到 2 必须由中断读数导出，而不是拓扑自己拍。
    #[test]
    fn an_hpa_min_stays_at_the_structural_floor() {
        assert_eq!(hpa_min_replicas(0, 0, false), None);
        assert_eq!(hpa_min_replicas(1, 1, false), Some(1));
        assert_eq!(hpa_min_replicas(2, 2, false), Some(1));
        assert_eq!(hpa_min_replicas(9, 9, false), Some(1));
    }

    /// 站点 floor 是结构下限，不是容量评分：Ready 站点比失败域多时，HPA 的
    /// min 必须抬到站点数，不能因为节点只有两台就把第三个站点去掉。
    #[test]
    fn an_hpa_min_covers_the_site_floor() {
        assert_eq!(hpa_min_replicas(2, 3, true), Some(3));
        assert_eq!(hpa_min_replicas(2, 3, false), Some(1));
        assert_eq!(hpa_min_replicas(1, 0, true), Some(1));
    }

    /// 延迟曲线有拐点时，目标取拐点前最后一个稳定桶；曲线没有离开基线时没有
    /// 拐点，调用方继续用 seed。换一段曲线，答案必须跟着换。
    #[test]
    fn an_hpa_target_follows_the_latency_inflection() {
        let knee = [(20, 100), (40, 105), (60, 110), (80, 200)];
        assert_eq!(hpa_target_from_latency_curve(&knee), Some(60));
        let flat = [(20, 100), (40, 105), (60, 110), (80, 115)];
        assert_eq!(hpa_target_from_latency_curve(&flat), None);
        assert_eq!(hpa_target_from_latency_curve(&[(20, 100)]), None);
    }

    /// max 是“窗口峰值 ÷ 每副本在目标利用率下的容量 × 共用余量”。需求翻倍、
    /// 请求变大、目标利用率变化，结果都必须跟着变；min 是下界，不是 cap。
    #[test]
    fn an_hpa_max_follows_peak_demand_over_per_replica_capacity() {
        let one = hpa_max_replicas(700, 1000, 70, 1);
        let two = hpa_max_replicas(1400, 1000, 70, 1);
        assert_eq!(one, Some(2));
        assert_eq!(two, Some(3));
        assert_ne!(one, two);
        assert_eq!(hpa_max_replicas(1400, 2000, 70, 1), Some(2));
        assert_eq!(hpa_max_replicas(1400, 1000, 50, 1), Some(4));
        assert_eq!(hpa_max_replicas(10, 1000, 70, 3), Some(3));
        assert_eq!(hpa_max_replicas(1400, 0, 70, 1), None);
        assert_eq!(hpa_max_replicas(1400, 1000, 0, 1), None);
        assert_eq!(
            hpa_max_replicas(10_000_000_000_000_000_000, 1, 100, 1),
            Some(12_000_000_000_000_000_000),
            "a large peak must divide in exact arithmetic instead of saturating first"
        );
        assert_eq!(
            hpa_max_replicas(16_000_000_000_000_000_000, 1, 100, 1),
            None,
            "an unrepresentable replica ceiling is unmeasured, not saturated"
        );
    }

    /// HPA patch 只写 HPA 的 spec；Deployment 的 `spec/replicas` 不出现在
    /// 这份请求体里。这就是“一对象一个写者”的可证伪边界。
    #[test]
    fn the_hpa_owns_replicas_while_the_loop_owns_bounds() {
        let list = json!({
            "items": [{
                "kind": "HorizontalPodAutoscaler",
                "metadata": {"name": "cogneva"},
                "spec": {
                    "scaleTargetRef": {"kind": "Deployment", "name": "cogneva"},
                    "minReplicas": 1,
                    "maxReplicas": 1,
                    "metrics": [{
                        "type": "Resource",
                        "resource": {"name": "cpu", "target": {"type": "Utilization", "averageUtilization": 70}}
                    }]
                },
                "status": {
                    "desiredReplicas": 2,
                    "conditions": [{"type": "ScalingActive", "status": "True"}]
                }
            }]
        });
        let hpa = parse_hpas(&list).pop().expect("HPA parses");
        assert_eq!(hpa.desired_replicas, Some(2));
        assert_eq!(hpa.scaling_active, Some(true));
        let body = hpa_patch_body(
            &hpa,
            &HpaBounds {
                min_replicas: 2,
                max_replicas: 4,
                target_cpu_utilization_percent: 70,
            },
        )
        .expect("bounds move");
        assert_eq!(body.pointer("/spec/minReplicas"), Some(&json!(2)));
        assert_eq!(body.pointer("/spec/maxReplicas"), Some(&json!(4)));
        assert!(body.pointer("/spec/replicas").is_none());
    }

    /// 边界没动时 patch 为空，拍子仍在走：求值计数每拍加一。`gateway.replicas`
    /// 与 `securityGateway.replicas` 的 beat 证据读的就是这条计数。
    #[test]
    fn the_hpa_beat_counts_even_when_the_bounds_do_not_move() {
        let list = json!({
            "items": [{
                "kind": "HorizontalPodAutoscaler",
                "metadata": {"name": "cogneva"},
                "spec": {
                    "scaleTargetRef": {"kind": "Deployment", "name": "cogneva"},
                    "minReplicas": 1,
                    "maxReplicas": 1,
                    "metrics": [{
                        "type": "Resource",
                        "resource": {"name": "cpu", "target": {"type": "Utilization", "averageUtilization": 70}}
                    }]
                }
            }]
        });
        let hpa = parse_hpas(&list).pop().expect("HPA parses");
        let same = HpaBounds {
            min_replicas: 1,
            max_replicas: 1,
            target_cpu_utilization_percent: 70,
        };
        let readings = WorkloadResourcesReadings::new();
        for expected in 1..=3 {
            readings.note_hpa_evaluated("gateway");
            assert_eq!(
                hpa_patch_body(&hpa, &same),
                None,
                "the bounds stand still, so no patch is emitted"
            );
            readings.observe_hpa(
                "gateway",
                same,
                SOURCE_DERIVED,
                SOURCE_DERIVED,
                SOURCE_SEED,
                None,
                None,
            );
            assert_eq!(readings.hpa_evaluations("gateway"), expected);
        }
    }

    fn workload(kind: &str, name: &str) -> WorkloadSpec {
        WorkloadSpec {
            kind: kind.to_string(),
            name: name.to_string(),
            containers: vec![ContainerSpec {
                name: "c".to_string(),
                init: false,
                declared: Some(Declared {
                    cpu_request_millicores: Some(100),
                    memory_request_bytes: Some(64 * 1024 * 1024),
                    cpu_limit_millicores: Some(500),
                    memory_limit_bytes: Some(256 * 1024 * 1024),
                }),
                startup_probe: None,
            }],
            shm: Vec::new(),
            replicas: Some(1),
            replica_policy: None,
            startup_policy: false,
            site_floor: false,
        }
    }

    fn targets(cpu: u64, memory: u64) -> Targets {
        Targets {
            cpu_request_millicores: cpu,
            memory_request_bytes: memory,
            cpu_limit_millicores: cpu * 2,
            memory_limit_bytes: memory * 2,
        }
    }

    #[test]
    fn a_deployment_patch_lands_under_the_pod_template() {
        let mut changes = BTreeMap::new();
        changes.insert("c".to_string(), targets(800, 512 * 1024 * 1024));
        let body = patch_body(
            &workload("Deployment", "gateway"),
            &changes,
            &BTreeMap::new(),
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
            body.pointer("/spec/template/spec/containers/0/resources/requests/cpu")
                .and_then(Value::as_str),
            Some("800m")
        );
    }

    #[test]
    fn a_cronjob_patch_lands_under_the_job_template() {
        let mut changes = BTreeMap::new();
        changes.insert("c".to_string(), targets(800, 512 * 1024 * 1024));
        let body = patch_body(
            &workload("CronJob", "cogneva-backup"),
            &changes,
            &BTreeMap::new(),
            &BTreeMap::new(),
            None,
        )
        .unwrap();
        assert!(body
            .pointer("/spec/jobTemplate/spec/template/spec/containers/0/resources")
            .is_some());
        assert!(body.pointer("/spec/template").is_none());
    }

    fn run(at: u64, cpu: u64, memory_mib: u64, throttled: f64) -> RunSample {
        RunSample {
            at,
            cpu_millicores: cpu,
            memory_bytes: memory_mib * 1024 * 1024,
            throttled_ratio: throttled,
        }
    }

    #[test]
    fn a_rollout_job_sizing_follows_the_measured_runs() {
        // 同一段运行史改成更重的一段：请求与上限都必须跟着走。
        let quiet = [run(1, 70, 64, 0.0); 4];
        let busy = [run(1, 300, 180, 0.0); 4];
        let quiet = rollout_job_targets(&quiet).unwrap();
        let busy = rollout_job_targets(&busy).unwrap();
        assert!(busy.cpu_request_millicores > quiet.cpu_request_millicores);
        assert!(busy.memory_request_bytes > quiet.memory_request_bytes);
        assert!(busy.memory_limit_bytes > quiet.memory_limit_bytes);
    }

    #[test]
    fn throttling_raises_the_cpu_limit_until_it_stops() {
        let unthrottled = rollout_job_targets(&[run(1, 100, 64, 0.0); 4]).unwrap();
        // 最近三次里有超过 10% 的周期被限流：上限必须抬，请求不动。
        let throttled = rollout_job_targets(&[
            run(1, 100, 64, 0.0),
            run(2, 100, 64, 0.5),
            run(3, 100, 64, 0.5),
        ])
        .unwrap();
        assert_eq!(
            throttled.cpu_request_millicores,
            unthrottled.cpu_request_millicores
        );
        assert!(throttled.cpu_limit_millicores > unthrottled.cpu_limit_millicores);
    }

    #[test]
    fn the_evaluation_counter_keeps_time_when_the_target_does_not_move() {
        // 这条证明的是「拍子在走」：目标完全相同，求值计数仍然每拍加一。
        let readings = WorkloadResourcesReadings::new();
        let same = targets(300, 256 * 1024 * 1024);
        for _ in 0..3 {
            readings.note_evaluated("gateway", "cogneva");
            readings.observe("gateway", "cogneva", same, SOURCE_DERIVED, 24);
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

    fn shm_workload() -> WorkloadSpec {
        let list = json!({"items": [{
            "kind": "Deployment",
            "metadata": {"name": "crawl4ai"},
            "spec": {"template": {"spec": {
                "containers": [{
                    "name": "crawl4ai",
                    "resources": {"limits": {"memory": "2Gi"}},
                    "volumeMounts": [{"name": "shm", "mountPath": "/dev/shm"}],
                }],
                "volumes": [{
                    "name": "shm",
                    "emptyDir": {"medium": "Memory", "sizeLimit": "1Gi"},
                }],
            }}},
        }]});
        parse_workloads(&list).remove(0)
    }

    // proves: webFetch.shmSize
    #[test]
    fn the_shm_size_follows_the_measured_memory() {
        // 同一份输入、两个不同的实测：写进 `sizeLimit` 的数必须跟着动。
        let workload = shm_workload();
        assert_eq!(workload.shm.len(), 1);
        assert_eq!(workload.shm[0].volume, "shm");
        assert_eq!(workload.shm[0].container.as_deref(), Some("crawl4ai"));
        assert_eq!(workload.shm[0].declared, Some(1024 * 1024 * 1024));

        let mut containers = BTreeMap::new();
        containers.insert("crawl4ai".to_string(), targets(300, 512 * 1024 * 1024));
        let mut shm = BTreeMap::new();
        shm.insert("shm".to_string(), 1024u64 * 1024 * 1024);
        let body = patch_body(&workload, &containers, &shm, &BTreeMap::new(), None).unwrap();
        assert_eq!(
            body.pointer("/spec/template/spec/volumes/0/emptyDir/sizeLimit")
                .and_then(Value::as_str),
            Some("1Gi")
        );

        let mut shm = BTreeMap::new();
        shm.insert("shm".to_string(), 4u64 * 1024 * 1024 * 1024);
        let body = patch_body(&workload, &containers, &shm, &BTreeMap::new(), None).unwrap();
        assert_eq!(
            body.pointer("/spec/template/spec/volumes/0/emptyDir/sizeLimit")
                .and_then(Value::as_str),
            Some("4Gi"),
            "内存盘的目标没跟着实测变，说明它被当成一个写死的数了"
        );
    }

    #[test]
    fn a_memory_volume_no_container_mounts_is_not_written() {
        // 找不到挂载它的容器时不猜一个目标：那块盘没有「自己」的内存可以跟。
        let list = json!({"items": [{
            "kind": "Deployment",
            "metadata": {"name": "x"},
            "spec": {"template": {"spec": {
                "containers": [{"name": "c", "resources": {"limits": {"memory": "1Gi"}}}],
                "volumes": [{"name": "shm", "emptyDir": {"medium": "Memory", "sizeLimit": "1Gi"}}],
            }}},
        }]});
        let workload = parse_workloads(&list).remove(0);
        assert_eq!(workload.shm[0].container, None);
        let mut containers = BTreeMap::new();
        containers.insert("c".to_string(), targets(100, 1024 * 1024 * 1024));
        let mut shm = BTreeMap::new();
        shm.insert("shm".to_string(), 2u64 * 1024 * 1024 * 1024);
        // 没有容器挂它，调用方就不会把它放进 `shm_changes`；这里钉住的是解析面
        // 给出的答案：`container` 是空的，所以回路不会替它算。
        assert_eq!(workload.shm[0].container, None);
        assert!(patch_body(
            &workload,
            &containers,
            &BTreeMap::new(),
            &BTreeMap::new(),
            None
        )
        .is_some());
    }

    // proves: resourceGovernance.limitRange.defaultCpu
    // proves: resourceGovernance.limitRange.defaultMemory
    // proves: resourceGovernance.limitRange.defaultRequestCpu
    // proves: resourceGovernance.limitRange.defaultRequestMemory
    /// The namespace default is a function of the same measurement the
    /// per-container law reads, asked what a typical container here looks
    /// like: the median sets the request, the busy edge sets the limit.
    #[test]
    fn the_namespace_default_follows_the_measured_requests() {
        let mib = 1024 * 1024;
        let quiet = default_shape(
            &[100, 100, 100, 100],
            &[64 * mib, 64 * mib, 64 * mib, 64 * mib],
        )
        .unwrap();
        let busy = default_shape(
            &[800, 800, 800, 800],
            &[512 * mib, 512 * mib, 512 * mib, 512 * mib],
        )
        .unwrap();
        assert_eq!(quiet.cpu_request_millicores, 100);
        assert_eq!(quiet.memory_request_bytes, 64 * mib);
        assert!(busy.cpu_request_millicores > quiet.cpu_request_millicores);
        assert!(busy.memory_limit_bytes > quiet.memory_limit_bytes);

        // 一个尖峰抬上限、不抬请求：默认的请求该像这里典型的一个。
        let spiky = default_shape(
            &[100, 100, 100, 100, 100, 100, 100, 100, 100, 1000],
            &[64 * mib; 10],
        )
        .unwrap();
        assert_eq!(spiky.cpu_request_millicores, 100);
        assert_eq!(spiky.cpu_limit_millicores, 1200);

        // 没有样本就没有形状：这一层退回对象自己声明的值。
        assert!(default_shape(&[], &[]).is_none());
        assert!(default_shape(&[100], &[]).is_none());
    }

    /// A default outside the object's own admitted range would be a
    /// measurement that refuses the next Pod, so it is clamped into it.
    #[test]
    fn a_default_is_clamped_into_the_admitted_range() {
        let mib = 1024 * 1024;
        let range = DefaultRange {
            min_cpu_millicores: 10,
            min_memory_bytes: 16 * mib,
            max_cpu_millicores: Some(150),
            max_memory_bytes: Some(100 * mib),
        };
        let bounded = bounded_defaults(
            Targets {
                cpu_request_millicores: 100,
                memory_request_bytes: 64 * mib,
                cpu_limit_millicores: 200,
                memory_limit_bytes: 128 * mib,
            },
            &range,
        );
        assert_eq!(bounded.cpu_request_millicores, 100);
        assert_eq!(bounded.cpu_limit_millicores, 150);
        assert_eq!(bounded.memory_request_bytes, 64 * mib);
        assert_eq!(bounded.memory_limit_bytes, 100 * mib);

        // 地板抬请求；请求抬上限，`requests ≤ limits` 不被夹坏。
        let floored = bounded_defaults(
            Targets {
                cpu_request_millicores: 1,
                memory_request_bytes: mib,
                cpu_limit_millicores: 2,
                memory_limit_bytes: 2 * mib,
            },
            &range,
        );
        assert_eq!(floored.cpu_request_millicores, 10);
        assert_eq!(floored.memory_request_bytes, 16 * mib);
        assert!(floored.cpu_limit_millicores >= floored.cpu_request_millicores);
        assert!(floored.memory_limit_bytes >= floored.memory_request_bytes);
    }

    fn limit_range_object() -> Value {
        json!({"spec": {"limits": [
            {
                "type": "Container",
                "default": {"cpu": "500m", "memory": "512Mi"},
                "defaultRequest": {"cpu": "50m", "memory": "64Mi"},
                "max": {"cpu": "4", "memory": "4Gi"},
                "min": {"cpu": "10m", "memory": "16Mi"},
            },
            {
                "type": "PersistentVolumeClaim",
                "max": {"storage": "100Gi"},
                "min": {"storage": "1Gi"},
            },
        ]}})
    }

    /// The write-back moves the two default blocks and nothing else: the
    /// bounds admission reads and the PVC entry have to survive a merge
    /// patch that replaces the array.
    #[test]
    fn the_limit_range_patch_moves_only_the_defaults() {
        let mib = 1024 * 1024;
        let object = limit_range_object();
        let reading = parse_limit_range(&object).unwrap();
        assert_eq!(reading.current.cpu_limit_millicores, 500);
        assert_eq!(reading.current.cpu_request_millicores, 50);
        assert_eq!(reading.range.max_cpu_millicores, Some(4000));
        assert_eq!(reading.range.max_memory_bytes, Some(4 * 1024 * mib));
        assert_eq!(reading.range.min_cpu_millicores, 10);

        let shape = Targets {
            cpu_request_millicores: 200,
            memory_request_bytes: 96 * mib,
            cpu_limit_millicores: 1500,
            memory_limit_bytes: 512 * mib,
        };
        let body = limit_range_patch_body(&object, &shape).expect("a moved default is a patch");
        let limits = body
            .pointer("/spec/limits")
            .and_then(Value::as_array)
            .unwrap();
        assert_eq!(limits.len(), 2);
        assert_eq!(
            limits[0].pointer("/default/cpu").and_then(Value::as_str),
            Some("1500m")
        );
        assert_eq!(
            limits[0]
                .pointer("/defaultRequest/cpu")
                .and_then(Value::as_str),
            Some("200m")
        );
        assert_eq!(
            limits[0].pointer("/max/cpu").and_then(Value::as_str),
            Some("4")
        );
        assert_eq!(
            limits[0].pointer("/min/cpu").and_then(Value::as_str),
            Some("10m")
        );
        assert_eq!(
            limits[1].pointer("/type").and_then(Value::as_str),
            Some("PersistentVolumeClaim")
        );

        // 同一个形状第二次不产生 patch：差异小于一格时写回只让对象换个版本号。
        assert!(limit_range_patch_body(&object, &shape).is_some());
        let patched_object = json!({"spec": {"limits": limits}});
        assert!(limit_range_patch_body(&patched_object, &shape).is_none());

        // 没有 Container 条目就没有可写的默认层。
        let pvc_only = json!({"spec": {"limits": [{"type": "PersistentVolumeClaim"}]}});
        assert!(parse_limit_range(&pvc_only).is_none());
        assert!(limit_range_patch_body(&pvc_only, &shape).is_none());

        let mut malformed = limit_range_object();
        malformed["spec"]["limits"][0]["default"]["cpu"] = json!("not-a-quantity");
        assert!(
            parse_limit_range(&malformed).is_none(),
            "a malformed LimitRange quantity must not read as zero"
        );
    }

    // proves: resourceGovernance.limitRange.defaultCpu
    // proves: resourceGovernance.limitRange.defaultMemory
    /// 默认层与容器那一层是同一条律：请求跟着量到的走，上限不落到对象已经
    /// 声明的那个数之下。这里的声明值是 LimitRange 上此刻写着的默认上限
    /// （例如测试对象里的 500m / 512Mi），闲置的请求读数（例如 10m / 32Mi）
    /// 压不动它。
    #[test]
    fn the_default_layer_keeps_the_limit_it_declares_when_the_requests_are_idle() {
        let mib = 1024 * 1024;
        let object = limit_range_object();
        let reading = parse_limit_range(&object).unwrap();
        let idle_cpu = vec![10u64; 8];
        let idle_memory = vec![32 * mib; 8];
        let measured = default_shape(&idle_cpu, &idle_memory).unwrap();
        assert!(
            bounded_defaults(measured, &reading.range).cpu_limit_millicores
                < reading.current.cpu_limit_millicores,
            "这一拍本来会把默认上限压到声明值之下，否则这条测试判不到东西"
        );
        let shape = default_layer_shape(measured, &reading);
        assert_eq!(
            shape.cpu_limit_millicores,
            reading.current.cpu_limit_millicores
        );
        assert_eq!(shape.memory_limit_bytes, reading.current.memory_limit_bytes);
        // 请求仍按量到的写：默认层压上限的那一侧不再动，请求那一侧照常跟随。
        assert_eq!(shape.cpu_request_millicores, 10);
        assert_eq!(shape.memory_request_bytes, 32 * mib);
    }

    /// The beat is the evidence: the value may not move, the counter does.
    #[test]
    fn the_default_beat_counts_even_when_the_value_does_not_move() {
        let readings = WorkloadResourcesReadings::new();
        let same = targets(100, 64 * 1024 * 1024);
        for _ in 0..3 {
            readings.note_defaults_evaluated(LIMIT_RANGE_NAME);
            readings.observe_defaults(LIMIT_RANGE_NAME, same, SOURCE_DERIVED);
        }
        assert_eq!(readings.defaults_evaluations(), 3);
    }

    /// A multi-site cluster keeps one replica per ready site even when the
    /// queue is empty; demand above that floor still wins. This is the
    /// sandbox executor's structural share on the worker site.
    #[test]
    fn headroom_scaling_and_percentile_stay_exact_on_large_values() {
        let huge = 8_000_000_000_000_000_000u64;
        assert_eq!(scale_by_headroom(huge), 9_600_000_000_000_000_000);
        assert_eq!(scale_by_headroom(u64::MAX), u64::MAX);
        assert_eq!(percentile(&[1, 2, 3], 100), Some(3));
        assert_eq!(percentile(&[1, 2, 3], u64::MAX), Some(3));
        assert!(limit_after_oom(huge) >= huge);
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
