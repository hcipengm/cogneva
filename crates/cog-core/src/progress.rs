// census-keep: shapes=clocks — 这里只按归因停（/proc 说 Spin 才杀，读 I/O、等锁、读不到一律放行），删掉会让空转进程永久占住构建槽与共享 target 锁；由 BuildSlot 生命周期与 verification_budget.record_stopped 兜住
//! Whether a running attempt is *moving*, as a fact its supervisor can read.
//!
//! Before this module the only question a supervisor could ask about a running
//! task was how long it had been running, and the answer it acted on was a
//! declared budget: the task was killed the moment elapsed time passed it. That
//! predicate measures the clock, not the work — a run that was streaming tokens
//! the whole way and one that wedged in its first second are the same reading to
//! it. The cost was measurable: on 2026-11-08 every failed task in three days
//! carried the same sentence, `degenerate_loop: task ran its whole Ns budget
//! without producing a result`, and the budget was the p99 of *completed*
//! durations — so the runs it killed never entered the sample it was computed
//! from, and the loss was invisible from both ends.
//!
//! The replacement asks the question that separates those two runs: when did
//! this attempt last do something? A step that produces output records a beat;
//! silence past a window derived from measured gaps is what stops an attempt.
//! Elapsed time is not part of the decision, so a slow run that keeps working is
//! never cut, and a run that stops moving is cut without waiting for a budget to
//! expire.
//!
//! Process-local on purpose. A beat is evidence that *this* process is driving
//! the attempt; a supervisor in another process reads the lease, which is the
//! fact that survives a process going away. Persisting beats would turn a
//! liveness check into write traffic proportional to tokens.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The quantile of measured inter-beat gaps that the *reading* is taken at.
///
/// This is an alerting line, not a judgement line: an attempt past it has been
/// quiet longer than 999 steps in 1000, which is worth a log line and a
/// dashboard, and is also what a few live attempts a day look like. Nothing is
/// stopped here — [`crate::declared_wall::stall`] acts at the extreme instead, because a false stop
/// costs the whole attempt and a late stop costs only the time it was late.
///
/// It is also what the sample floor is derived from (see [`SAMPLE_FLOOR`]), so
/// moving this one number moves both, and neither can drift from the other.
// cap: fixed — 误判预算是拍定的：窗口取在这里，随手停摆回收约千分之一次仍在干活的尝试，这就是选它的全部理由；没有一条测量能把它调到别处
// keep: 删掉后误判预算不再是千分之一，回收会带走仍在干活的尝试；由「窗口取在这里就是选它的全部理由」兜住
pub const SILENCE_QUANTILE: f64 = 0.999;

/// How many gap samples a window needs before it is a reading at all.
///
/// One sample per quantile point: an estimate of the q-quantile carries no
/// information about the tail until there is at least one observation beyond it.
/// Derived from [`SILENCE_QUANTILE`] rather than picked, so the two cannot
/// disagree — a floor that stayed at 100 while the quantile moved to 0.9999
/// would report a window from a sample that cannot support it.
// cap: fixed — 1 / (1 - SILENCE_QUANTILE)：估 0.999 分位要至少有一个落在它之外的点
// keep: 删掉后回到「1 / (1 - SILENCE_QUANTILE)：估 0.999 分位要至少有一个落在它之外的点」所描述的情形；由这条约定兜住
pub const SAMPLE_FLOOR: usize = 1000;

fn beacons() -> &'static Mutex<HashMap<String, Instant>> {
    static B: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    B.get_or_init(|| Mutex::new(HashMap::new()))
}

fn gaps() -> &'static Mutex<GapSamples> {
    static G: OnceLock<Mutex<GapSamples>> = OnceLock::new();
    G.get_or_init(|| Mutex::new(GapSamples::default()))
}

/// A bounded reservoir of measured inter-beat gaps.
///
/// Bounded because the window it feeds is a quantile of recent behaviour, not of
/// all behaviour ever: an unbounded vector would answer with the slowest month
/// this deployment ever had, and a window that only widens is the same defect as
/// a constant — it stops being derived from what is happening.
#[derive(Default)]
struct GapSamples {
    seen: u64,
    ring: Vec<Duration>,
    next: usize,
    /// The window as of the last sample. Cached because the readers are hot and
    /// the writer is not: every watchdog poll, every reclaim sweep and every
    /// scrape asks for it, while a sample arrives once per step. Re-sorting the
    /// reservoir on each read would put a 10 000-element sort on the read path
    /// for a number that only changes when a step completes.
    window: Option<Duration>,
    /// The longest gap currently held — the line a *judgement* is drawn at.
    ///
    /// Cached for the same reason, and kept apart from `window` on purpose: two
    /// errors here are not the same size. Letting a stopped attempt run another
    /// minute costs a minute; stopping one that was working costs the whole
    /// attempt and its spend. So the reading that drives a kill is the extreme
    /// of the population, not its p99.9: silence longer than any gap a moving
    /// attempt has ever shown on this deployment. See [`crate::declared_wall::stall`].
    longest: Option<Duration>,
    /// 这一跑**自己**量到的最长一次间隔，只增不减，不受水库淘汰影响。
    ///
    /// 水库按条数淘汰，而高频率的进度拍（每搬一块数据一拍）能在几秒内把水库灌满，
    /// 把早先那些真正长的间隔挤出去——于是「这一跑量到的极值」会缩成几毫秒，写回
    /// 持久面的界跟着缩，下一趟开工就用一个不存在的窄界去判停。极值不能住在会被
    /// 高频样本冲掉的容器里，所以它单独记一份；它跟着这一跑的生死走，每跑重新量，
    /// 不会像常量那样永远停在一个数上。
    run_longest: Option<Duration>,
    /// 上一次运行留下的实测极值（[`adopt_longest_gap`]）。
    ///
    /// 一个刚起的进程没有任何间隔样本，若只看自己的水库，那么每一趟都只能回答
    /// 「量不到」——判据于是要么永远不成立，要么退回一个挑出来的数。带上它，这一跑
    /// 从开工起就有一个**别人量过的**界，而且它仍然是一个读数，不是常量。
    adopted: Option<Duration>,
}

impl GapSamples {
    /// Ten windows' worth is enough for a p99.9 without holding a day of samples:
    /// the reservoir is sized from the floor, which is itself derived from the
    /// quantile, so there is no second number to keep in step.
    fn capacity() -> usize {
        SAMPLE_FLOOR * 10
    }

    fn push(&mut self, gap: Duration) {
        self.seen = self.seen.saturating_add(1);
        self.run_longest = Some(match self.run_longest {
            Some(previous) => previous.max(gap),
            None => gap,
        });
        if self.ring.len() < Self::capacity() {
            self.ring.push(gap);
        } else {
            self.ring[self.next] = gap;
        }
        self.next = (self.next + 1) % Self::capacity();
        self.window = self.compute_quantile(SILENCE_QUANTILE);
        self.longest = self.compute_longest();
    }

    /// The extreme of the reservoir, or `None` under the same floor as the
    /// quantile: a maximum taken from three samples is not evidence about a
    /// tail, and acting on it would kill attempts on a number nobody measured.
    fn compute_longest(&self) -> Option<Duration> {
        (self.ring.len() >= SAMPLE_FLOOR).then(|| {
            self.ring
                .iter()
                .copied()
                .max()
                .expect("a non-empty reservoir has a maximum")
        })
    }

    /// The q-quantile of what is held, or `None` when the sample cannot support
    /// it. Reporting a window from too few samples would put a number on a
    /// population nobody has looked at yet — the same mistake the wall made,
    /// wearing the clothes of a measurement.
    fn compute_quantile(&self, q: f64) -> Option<Duration> {
        if self.ring.len() < SAMPLE_FLOOR {
            return None;
        }
        let mut sorted = self.ring.clone();
        sorted.sort_unstable();
        // Nearest-rank: the first observation at or beyond the quantile. No
        // interpolation, because the quantity being read is "how long did a
        // real gap last", and an average of two neighbours is a duration no run
        // ever had.
        let rank = ((q * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len());
        Some(sorted[rank - 1])
    }
}

/// Record that this attempt just did something.
///
/// Called from the places where work actually advances — a streamed event, a
/// completed tool call, an iteration boundary — not from a timer, because a
/// timer would report the process is alive (which the lease already says) rather
/// than that the attempt is progressing.
pub fn beat(task_id: &str) {
    if task_id.is_empty() {
        return;
    }
    let mut map = beacons().lock().unwrap_or_else(|p| p.into_inner());
    let now = Instant::now();
    if let Some(previous) = map.insert(task_id.to_string(), now) {
        let gap = now.saturating_duration_since(previous);
        drop(map);
        gaps().lock().unwrap_or_else(|p| p.into_inner()).push(gap);
    }
    // 同一拍也是这一跑对容器外说的话：这一步刚刚过去。容器里的读者（看门狗）读内存，
    // 容器外的读者（kubelet 探针）只能读这个文件。
    publish_progress(false);
}

/// 记一条**实测到的静默**：一段「什么也没动」的时间，而那一段最后**正常结束了**。
///
/// 与 [`beat`] 记的是同一个量（两次动之间隔了多久），来源不同：这一条来自一次从头到尾
/// 没动过的命令——它没有「下一次 beat」把它记成一个间隔，所以样本群里本来只有
/// 「动过、又停下」的那些。只有那些样本，量出来的界偏向「一动就说明它还活着」，
/// 而网络等待（`git fetch`、一次远端握手）恰好整段不动：它在两个读数上都看不见，
/// 于是被判成停住，而它其实在正常干活。这一条就是给那种形态一个进样本群的路。
///
/// 只收**正常结束**的那一段：被判停的那一段是异常，不是「干活时能有多安静」的样本。
pub fn record_measured_silence(silent: Duration) {
    if silent.is_zero() {
        return;
    }
    gaps()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push(silent);
}

/// When this attempt last did something, or `None` when nothing ever recorded it.
///
/// `None` is a different fact from "a long time ago" and the caller must not
/// fold the two: an attempt whose executor emits no beats is unmeasurable, and
/// treating unmeasurable as silence would cut every task of that kind on its
/// first check.
pub fn last_beat(task_id: &str) -> Option<Instant> {
    beacons()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(task_id)
        .copied()
}

/// Drop an attempt's beacon. Called when the attempt ends, so a long-lived
/// process does not carry a map entry per task it has ever run.
pub fn forget(task_id: &str) {
    beacons()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .remove(task_id);
}

/// The silence window, measured: the [`SILENCE_QUANTILE`] quantile of observed
/// inter-beat gaps.
///
/// `None` until [`SAMPLE_FLOOR`] gaps have been seen. A caller that gets `None`
/// has no window and must say so rather than substituting one; the reading is
/// "this deployment has not run enough steps to know", which is not the same as
/// "nothing is stuck" or "everything is stuck".
pub fn silence_window() -> Option<Duration> {
    gaps().lock().unwrap_or_else(|p| p.into_inner()).window
}

/// The longest inter-beat gap this deployment has recently seen, or `None`
/// under the same sample floor as [`silence_window`].
///
/// This is the line a *judgement* is drawn at. Every sample in it came from two
/// beats of an attempt that was still working, so it answers "how quiet does
/// this deployment's work get while it is still moving" — and silence past it
/// is a shape that has not once been observed on an attempt that was working.
pub fn longest_gap() -> Option<Duration> {
    let gaps = gaps().lock().unwrap_or_else(|p| p.into_inner());
    // 水库的极值还要跟这一跑自己的极值取大：水库按条数淘汰，密集的拍能在几小时里把
    // 早先那些真正长的间隔全挤出去，于是「这套部署干活时最多静默过多久」缩成一个窄数，
    // 而判停线一窄就是误杀。`run_longest` 不过期，但它也不在样本到量之前单独成立——
    // 三个样本的最大值不是关于尾巴的证据，这一条与 `compute_longest` 同一个门槛。
    let measured = match (gaps.longest, gaps.run_longest) {
        (Some(recent), Some(run)) => Some(recent.max(run)),
        (recent, _) => recent,
    };
    match (measured, gaps.adopted) {
        (Some(measured), Some(adopted)) => Some(measured.max(adopted)),
        (measured, adopted) => measured.or(adopted),
    }
}

/// 采纳上一次运行量到的极值，让这一跑从开工起就有一个别人量过的界。
///
/// 传进来的必须是一个**量出来的**数（`observed_longest_gap` 的返回），不是谁挑的。
/// 多次采纳取最大：两个来源都成立时，往宽松那一侧走是误杀成本更低的那一边。
pub fn adopt_longest_gap(gap: Duration) {
    let mut gaps = gaps().lock().unwrap_or_else(|p| p.into_inner());
    gaps.adopted = Some(match gaps.adopted {
        Some(previous) => previous.max(gap),
        None => gap,
    });
}

/// 这一次运行**自己**量到的最长间隔，不受 [`SAMPLE_FLOOR`] 限制，也不含采纳值。
///
/// 这是写回持久面的那个数：一个作业类每一趟只走几十步，凑不满量分位所需的样本，
/// 而「这个作业类成功跑里最长的一次间隔」是一个极值问题，不是分位问题——极值从两个
/// 样本起就是一条事实，只是它有多可靠要跟样本数一起说。
pub fn observed_longest_gap() -> Option<Duration> {
    // 读 `run_longest` 而不是对水库取最大：水库按条数淘汰，而一次高频率进度（每搬一块
    // 数据一拍）能把水库灌满，把早先那些真正长的间隔挤出窗口——`max()` 于是返回这一阵
    // 的毫秒级间隔，写回持久面就成了下一趟判停用的窄界。极值必须住在不会被冲掉的容器里。
    gaps().lock().unwrap_or_else(|p| p.into_inner()).run_longest
}

/// Has this attempt been quiet long enough to be *worth looking at*?
///
/// A reading, not a judgement: it fires at the p99.9 of step gaps, which on a
/// busy fleet is a few attempts a day that are still perfectly alive. Nothing
/// must stop a run on this — stopping one that was working costs the whole
/// attempt, while letting a stopped one run another minute costs a minute.
/// Alerting and log lines read it; [`crate::declared_wall::stall`] is what a
/// supervisor acts on.
pub fn quiet_longer_than_usual(task_id: &str) -> Option<(Duration, Duration)> {
    let last = last_beat(task_id)?;
    let window = silence_window()?;
    let silent = last.elapsed();
    (silent > window).then_some((silent, window))
}

/// 记一条「别人还在干活」的证据：更新这一拍，但**不产生一个间隔样本**。
///
/// 与 [`beat`] 的区别是这条证据不是我们这一步完成了一个单位，而是对面报告它还在
/// 执行。它同样要被容器外的探针看见，所以也发布进度文件；但它不该进入间隔水库——
/// 对端每秒报一次活，会把水库填满一秒的间隔，把实测极值压低，最后又把误杀拉回来。
pub fn mark(task_id: &str) {
    if task_id.is_empty() {
        return;
    }
    beacons()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(task_id.to_string(), Instant::now());
    publish_progress(false);
}

/// How many gap samples have been observed, for a reader that has to say whether
/// the window is a measurement yet.
pub fn gap_sample_count() -> usize {
    gaps().lock().unwrap_or_else(|p| p.into_inner()).ring.len()
}

/// 进程把「我刚推进了一步」发布到哪个文件，好让**容器之外**的人看得见。
///
/// 有些判停的读者不在本进程里：kubelet 的 exec 探针只读得到一个文件，读不到这里的
/// 内存。所以每推进一步，进程把那一刻写进这个路径；文件内容是「静默多少秒算停」，
/// 由写的一方决定——窗口是这个进程量出来的（[`longest_gap`]），探针只负责拿
/// `now - mtime` 跟它比。窗口写进文件而不是写进探针，是因为探针里的数一旦写死，
/// 下次窗口变了它不会跟着变，而它读起来还是「这条窗口」。
pub const PROGRESS_FILE_ENV: &str = "COGNEVA_PROGRESS_FILE";

/// 进度文件里「还没有实测窗口」时写的那个词。
///
/// 「量不到」与「量到就是这个值」必须是两个读数（见 [`longest_gap`]），而文件里只能写
/// 一个值。写一个数进去会把「我们还没量过」伪装成「界就是这个数」——一个没人量过、
/// 却会被容器外的人当判据用的数，正是这个仓里明令禁止的硬编码。所以没有实测时就写
/// 这个词，探针读到它只报读数、不判停：等它自己结束，比拿一个挑出来的数杀掉它便宜。
pub const PROGRESS_FILE_UNBOUNDED: &str = "unbounded";

/// 写进度文件的最小间隔：一拍输出就写一次盘，写盘量会跟着 token 走。
///
/// 它不改判据，只改这条读数自己的开销；一秒一次足够让探针读到「它还活着」，而
/// `mtime` 的精度也就是秒。
// cap: fixed — 写盘频率是钉住的节奏，不是界；界是文件里那个窗口
// keep: 删掉后写盘没有节奏，每次进度都落一次盘；由「写盘频率是节奏、界是文件里那个窗口」兜住
const PROGRESS_FILE_WRITE_TICK: Duration = Duration::from_secs(1);

/// kubelet 的 exec 探针在容器里跑的那一条命令。
///
/// 读的正是 [`PROGRESS_FILE_ENV`] 指向的文件：没有文件＝这一跑还没发布过任何一步，
/// 静默超过文件里写的窗口＝它不再动。窗口与被测的静默都来自容器自己，所以探针里
/// 不含任何可调的界——它只把两个数读出来再比。
///
/// 文件里写的是 [`PROGRESS_FILE_UNBOUNDED`] 时（这个作业类还没有一条实测），探针只报
/// 读数、不判停。拿一个挑出来的数去杀一件没人量过的事，正是这个仓要拆掉的那种钟。
pub const PROGRESS_PROBE_COMMAND: &str = r#"f="$COGNEVA_PROGRESS_FILE"; if [ -z "$f" ] || [ ! -f "$f" ]; then echo "no progress file (COGNEVA_PROGRESS_FILE='$f')"; exit 1; fi; age=$(( $(date +%s) - $(date -r "$f" +%s) )); win=$(cat "$f"); echo "quiet ${age}s, window ${win}"; if [ "$win" = "unbounded" ]; then exit 0; fi; [ "$age" -le "$win" ]"#;

/// 探针多久读一次。
///
/// 这只是判词最晚多久出现，不是判据：判据是文件里那个窗口，探针的节奏只决定
/// 「停住」最多晚几分钟被说出来。
// cap: fixed — 读取周期钉在这里，不是判据；判据是文件里的实测窗口
// keep: 删掉后读进度没有周期，判据拿不到新的实测窗口；由「读取周期钉在这里、判据是文件里的窗口」兜住
pub const PROBE_PERIOD_SECS: u64 = 30;

/// 连续几次读数超窗才判死。窗口本身已经是「这套部署从没在干活时静默过这么久」，
/// 再要几次连续读数，是为了不让一次读盘抖动变成一次重启。
// cap: fixed — 连续读数次数钉在这里，不是界；界是实测窗口，它只防一次抖动
// keep: 删掉后一次读失败就被读成停摆，抖动回收在干活的尝试；由「只防一次抖动」兜住
pub const PROBE_FAILURE_THRESHOLD: u32 = 3;

/// 容器起来之后先给多久再开始探。进程开工第一件事就是建这个文件
/// （[`start_progress_file`]），这段时间只是留给拉镜像与解压的。
// cap: fixed — 开工宽限钉在这里，不是判据；它只留拉镜像与解压的时间
// keep: 删掉后开工宽限消失，拉镜像与解压中的 Pod 被读成停摆；由「只留拉镜像与解压的时间」兜住
pub const PROBE_INITIAL_DELAY_SECS: u64 = 120;

fn last_progress_write() -> &'static Mutex<Option<Instant>> {
    static L: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(None))
}

fn publish_progress(force: bool) {
    let Ok(path) = std::env::var(PROGRESS_FILE_ENV) else {
        return;
    };
    let path = path.trim();
    if path.is_empty() {
        return;
    }
    {
        let mut last = last_progress_write()
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if !force && last.is_some_and(|t| t.elapsed() < PROGRESS_FILE_WRITE_TICK) {
            return;
        }
        *last = Some(Instant::now());
    }
    let window = "unbounded".to_string();
    // 整份替换交给 `atomic_write`：`std::fs::write` 会先截断再写，探针正好落在
    // 中间那一瞬就会读到一个空文件，而空文件在探针里不是「没有界」，是一次解析
    // 失败——那是判死。改名在同一文件系统上是原子的，读者要么看到上一格，要么看
    // 到这一格。耐用性只要同内核：这个文件随时可以重写，断电之后重写一次就是。
    let body = format!("{window}\n");
    let written = crate::atomic_write::write_bytes(
        std::path::Path::new(path),
        body.as_bytes(),
        crate::atomic_write::Durability::SameKernel,
    );
    if let Err(e) = written {
        // 写不成就没有进度面，而「文件不动」与「根本没有文件」在集群面上同形——
        // 后者会让这一跑在自己的窗口上被杀掉。所以这一条不是噪音。临时文件由
        // `atomic_write` 自己收拾，这里只管报。
        tracing::warn!(path, error = %e, "progress file could not be written");
    }
}

/// 进程开工：先把进度文件建出来。
///
/// 不建的话，探针在第一步完成之前读到的都是「没有文件」，而它对这一读法的正确答案
/// 只能是「还没开始」——一直读不到就是一直被当成还没开始。开工那一拍是这一跑唯一
/// 一次不需要证据就能说「我在」的时刻。
pub fn start_progress_file() {
    publish_progress(true);
}

/// 容器 spec 里的 `livenessProbe` 那一格。
///
/// 一个生产者：执行 Job 的清单与 chart 里的两个 CronJob 读的是同一条命令、同一组
/// 读数节奏，谁也没有自己的一份。
pub fn liveness_probe() -> serde_json::Value {
    serde_json::json!({
        "exec": { "command": ["sh", "-c", PROGRESS_PROBE_COMMAND] },
        "periodSeconds": PROBE_PERIOD_SECS,
        "failureThreshold": PROBE_FAILURE_THRESHOLD,
        "initialDelaySeconds": PROBE_INITIAL_DELAY_SECS,
    })
}

/// 看门狗的读取节奏：多久去看一眼「它还在不在动」。
///
/// 这是**读取周期，不是判据**：判据是 [`crate::declared_wall::stall`] 那条实测窗口，
/// 这一拍只决定判词
/// 最晚多久出现，不会让它变宽或变窄。所以它不参与任何「多少秒算停」的决定。
// cap: fixed — 读取周期钉在这里，不是界；界是实测的步间隔窗口
// keep: 删掉后读步间隔没有周期，界的输入不再刷新；由「界是实测的步间隔窗口」兜住
pub const WATCH_TICK: Duration = Duration::from_secs(1);

/// 判据与生产者共同的那一段：子进程被杀的原因是**它不再动**，不是它跑够了钟点。
///
/// 生产者在看门狗判停时用它写判词，判据（部署器把这类错误读成「本轮没有观测」
/// 而不是「这一版坏了」）按同一个常量认它。两边各写一句，改一处措辞的那天，判据里
/// 那一类错误就悄悄消失，消失的方向正好是把一次抖动读成缺陷。
pub const WENT_SILENT: &str = "went silent for";

/// `cmdline` 在 `silent` 里没有新产出、而这段静默已经超过实测窗口 `window` 时，
/// 写给它下游的那句话。
pub fn went_silent(cmdline: &str, silent: Duration, window: Duration) -> String {
    format!(
        "{cmdline} {WENT_SILENT} {silent:?}, longer than the {window:?} this deployment has measured"
    )
}

/// 一个被看门狗看着的子进程的结局。
#[derive(Debug)]
pub enum ChildOutcome {
    /// 进程自己退出了。`output` 是它的 stdout/stderr 与退出码。
    Exited(std::process::Output),
}

/// 跑一个子进程，按**它还在不在产出**判它停没停——不按一个声明的钟。
///
/// 进程每写出一段 stdout/stderr 就是一拍，所以「慢但一直在印」的不会被判，「一声
/// 不响」的会。判据与编排侧的回收、执行路由的守护读的是同一条（[`crate::declared_wall::stall`]），因此
/// 三处的判词不会漂移。**量不到窗口时它不判**（这一套部署还没跑够步数去量），
/// 那一刻没有证据，进程继续跑——「量不到」与「停住」在这里同样是两件事。
///
/// 这和 `tokio::time::timeout(cmd.wait_with_output())` 的差别不是宽严，是判据：
/// 后者看见的只有一个数——跑了多久——于是一个流式输出了一小时的进程与一个第一秒
/// 就卡死的进程在它眼里是同一个读数。
/// 一个进程此刻停在哪，以及这份停法该怎么处置。
///
/// 静默不杀的代价是「得有人解释它」，这份结构就是那个解释：`/proc` 读得到的
/// 状态、它在等的对象，以及由这两样算出的**动作**。动作只有三种——
/// 继续等（正常的等待，例如等对端的字节）、点名持锁者（在等一把锁，成因可见）、
/// 报缺陷（在空转：没有任何对象可等，却是热的）。读不到时是「判不了」，不猜。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SilenceCause {
    /// `/proc/<pid>/status` 的 `State:` 那一行，原样。
    pub state: String,
    /// `/proc/<pid>/wchan`，它此刻睡在哪个内核函数里。
    pub wchan: String,
    /// 由上面两样算出的处置。
    pub action: SilenceAction,
    /// 等锁时点名到的那几个持锁进程。空 = 没点出来（不是「没有人持锁」：
    /// 内核 futex 那一类读不出持锁者，见 [`file_lock_holders`]）。
    pub holders: Vec<u32>,
    /// 这个进程此刻有几条线程（`/proc/<pid>/task` 的条数）。0 = 没读到。
    ///
    /// futex 那一类持锁者点不出名字时的第二条读数：等的是**这个进程自己**的多线程
    /// 内部工作，还是所有线程都睡死在一把锁上，这两种要做的处置不同，而只看
    /// 「在等锁」一格分不出来。
    pub threads: usize,
    /// 其中处于可运行状态（`R`）的线程数。0 = 没读到，或者全都在睡。
    pub runnable_threads: usize,
}

/// 一份静默的处置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SilenceAction {
    /// 在等一个对象（I/O、锁、子进程）：继续跑，把「在等谁」写进读数。
    Wait,
    /// 在等一把锁：继续跑，但点名它等的那把锁，让读的人知道该找谁。
    WaitOnLock,
    /// 是热的却没有对象可等：空转，按缺陷报出来。
    Spin,
    /// 读不到：判不了，不猜。
    Unknown,
}

impl SilenceCause {
    /// 一句话写清：状态、等待对象、处置，以及（点得出来时）持锁的是谁。
    pub fn describe(&self) -> String {
        let action = match self.action {
            SilenceAction::Wait => "waiting on an object; keep running",
            SilenceAction::WaitOnLock => {
                if self.holders.is_empty() {
                    if self.threads > 0 {
                        // 点不出持锁者时至少把「这个进程自己是什么样」说出来：有线程在跑，
                        // 等的是内部工作；一条都不跑，才是死在一把锁上。
                        "waiting on a lock; keep running; the holder is not namable from /proc \
                         (a kernel futex does not name it), and this process has its own threads \
                         to check"
                    } else {
                        "waiting on a lock; keep running, and the holder is not readable from /proc \
                         (a kernel futex does not name it)"
                    }
                } else {
                    "waiting on a lock; keep running and ask the holder"
                }
            }
            SilenceAction::Spin => "running with no movement; this is a defect, not a wait",
            SilenceAction::Unknown => "unreadable; not guessed",
        };
        if self.holders.is_empty() {
            if matches!(self.action, SilenceAction::WaitOnLock) && self.threads > 0 {
                format!(
                    "{}; in {}; {action}; this process has {} threads, {} of them runnable",
                    self.state, self.wchan, self.threads, self.runnable_threads
                )
            } else {
                format!("{}; in {}; {action}", self.state, self.wchan)
            }
        } else {
            let who: Vec<String> = self.holders.iter().map(|p| format!("pid {p}")).collect();
            format!(
                "{}; in {}; {action}: held by {}",
                self.state,
                self.wchan,
                who.join(", ")
            )
        }
    }
}

/// 等文件锁时点名持锁者：拿它自己打开的普通文件去 `/proc/locks` 里对上同一把锁。
///
/// 只有文件锁点得出——`flock` 与 `fcntl` 的记录在 `/proc/locks` 里，带着持锁的 pid，
/// 而一个等锁的进程手里通常握着那把锁的文件（打开之后才加锁）。内核 futex 那一类
/// 读不出持锁者：那需要一个内核里没有的名字，所以这里返回空，`describe` 照实说
/// 「读不出」，而不是编一个 pid。
pub fn file_lock_holders(pid: u32) -> Vec<u32> {
    #[cfg(not(unix))]
    {
        // 这一支只在非 unix 上编译，参数也只在那一边用得到。`let _ = pid` 是「有意不用」，
        // 不借 `ignore_lost!`——那个宏收的是一个 Result（2026-11-29 Windows 引导检查：
        // `expected u32, found Result`）。
        let _ = pid;
        Vec::new()
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // 内核的 dev_t 编码：major = (dev & 0xfff00) >> 8；minor 是低字节加上高位的后 12 位。
        let split = |dev: u64| ((dev & 0xfff00) >> 8, (dev & 0xff) | ((dev >> 12) & 0xfff00));
        let mut wanted: Vec<(u64, u64, u64)> = Vec::new();
        if let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) {
            for entry in entries.flatten() {
                let Ok(target) = std::fs::read_link(entry.path()) else {
                    continue;
                };
                let Ok(meta) = std::fs::metadata(&target) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let (major, minor) = split(meta.dev());
                wanted.push((major, minor, meta.ino()));
            }
        }
        if wanted.is_empty() {
            return Vec::new();
        }
        let Ok(locks) = std::fs::read_to_string("/proc/locks") else {
            return Vec::new();
        };
        let mut holders: Vec<u32> = Vec::new();
        for line in locks.lines() {
            // `1: FLOCK  ADVISORY  WRITE 1234 08:01:1234567 0 EOF`
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 6 {
                continue;
            }
            let Ok(holder) = fields[4].parse::<u32>() else {
                continue;
            };
            let mut parts = fields[5].split(':');
            let (Some(major), Some(minor), Some(inode)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            // `/proc/locks` 里的 `major:minor` 是**十六进制**（`fc:00` 就是 252:0），
            // 而 inode 是十进制——两段不同的底数写在同一个字段里。按十进制读主次设备号
            // 会在 `fc` 上解析失败，于是「一个持锁者都没有」，与「没人持锁」同形。
            let (Ok(major), Ok(minor), Ok(inode)) = (
                u64::from_str_radix(major, 16),
                u64::from_str_radix(minor, 16),
                inode.parse::<u64>(),
            ) else {
                continue;
            };
            if wanted.contains(&(major, minor, inode)) && !holders.contains(&holder) {
                holders.push(holder);
            }
        }
        holders
    }
}

/// 一个进程此刻停在哪：`/proc` 能读到的状态与它在等的对象，加上由这两样算出的处置。
///
/// 静默不杀之后，这份归因就是那条读数：说得出「在 S 状态、睡在 fifo_wait」，
/// 与「不知道它为什么不动」是两件事——前者能让人去补那把锁或那条输入，后者只能再杀一次。
pub fn describe_silence(pid: u32) -> SilenceCause {
    let read = |path: String| std::fs::read_to_string(path).ok();
    let state = read(format!("/proc/{pid}/status"))
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("State:"))
                .map(|l| l.trim().to_string())
        })
        .unwrap_or_else(|| "State: unreadable".to_string());
    let wchan = read(format!("/proc/{pid}/wchan"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unreadable".to_string());
    let action = classify_silence(&state, &wchan);
    // 点名持锁者只在「在等锁」这一档做：别的等待没有一把可以点名的锁，
    // 而读 `/proc/locks` 是一个要遍历自己的 fd 的动作，不该给每一种静默都付。
    let holders = if action == SilenceAction::WaitOnLock {
        file_lock_holders(pid)
    } else {
        Vec::new()
    };
    // futex 那一类点不出持锁者，于是多读一格：这个进程自己有几条线程、几条还在跑。
    // 读不到（进程已退出、没有 procfs）时留 0——「量不到」不是「一条线程都没有」。
    let (threads, runnable_threads) = if action == SilenceAction::WaitOnLock && holders.is_empty() {
        thread_census(pid)
    } else {
        (0, 0)
    };
    SilenceCause {
        state,
        wchan,
        action,
        holders,
        threads,
        runnable_threads,
    }
}

/// 一个进程此刻的线程数，以及其中处于 `R` 的条数。读不到时是 `(0, 0)`。
pub fn thread_census(pid: u32) -> (usize, usize) {
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
        return (0, 0);
    };
    let mut threads = 0usize;
    let mut runnable = 0usize;
    for entry in entries.flatten() {
        threads += 1;
        let stat = std::fs::read_to_string(entry.path().join("stat"))
            .map_err(|e| e.to_string())
            .unwrap_or_else(|e| {
                tracing::warn!(error = %e, "读取不到这一进程的 stat，按空文本继续");
                String::new()
            });
        // stat 的第 3 个字段是状态；第 2 个是带括号的线程名，可能含空格，从最后一个
        // `)` 之后开始切。
        if let Some(rest) = stat.rsplit(')').next() {
            if rest.split_whitespace().next() == Some("R") {
                runnable += 1;
            }
        }
    }
    (threads, runnable)
}

/// 由状态与等待对象算处置。
///
/// 判据只看两样：内核说它在等什么（`wchan`），以及它是不是可中断地睡着。
/// 名字里带 `lock`／`mutex`／`futex` 的是锁；带 `pipe`／`fifo`／`sock`／`tcp`
/// 的是 I/O；`running` 而没有对象可等，是空转；其余一律按「在等一个对象」——
/// 宁可把它当成正常的等待，也不把一段没读懂的内核函数名当成缺陷。
pub fn classify_silence(state: &str, wchan: &str) -> SilenceAction {
    if state.ends_with("unreadable") || wchan == "unreadable" {
        return SilenceAction::Unknown;
    }
    let w = wchan.to_ascii_lowercase();
    if w.contains("lock") || w.contains("mutex") || w.contains("futex") {
        return SilenceAction::WaitOnLock;
    }
    if w.contains("pipe")
        || w.contains("fifo")
        || w.contains("sock")
        || w.contains("tcp")
        || w.contains("wait")
    {
        return SilenceAction::Wait;
    }
    if state.contains('R') {
        return SilenceAction::Spin;
    }
    SilenceAction::Wait
}

/// 跑一个子进程，按**它还在不在产出**判它停没停——不按一个声明的钟。
///
/// 进程每写出一段 stdout/stderr 就是一拍，所以「慢但一直在印」的不会被判，「一声
/// 不响」的会。判据与编排侧的回收、执行路由的守护读的是同一条（[`crate::declared_wall::stall`]），因此
/// 三处的判词不会漂移。**量不到窗口时它不判**（这一套部署还没跑够步数去量），
/// 那一刻没有证据，进程继续跑——「量不到」与「停住」在这里同样是两件事。
///
/// 这和 `tokio::time::timeout(cmd.wait_with_output())` 的差别不是宽严，是判据：
/// 后者看见的只有一个数——跑了多久——于是一个流式输出了一小时的进程与一个第一秒
/// 就卡死的进程在它眼里是同一个读数。
pub async fn run_child_watched(
    cmd: tokio::process::Command,
    id: &str,
) -> std::io::Result<ChildOutcome> {
    run_child_watched_with_pid(cmd, id, |_pid| {}).await
}

/// Same, handing the caller the child's pid as soon as it exists.
///
/// A caller that samples the process (memory, threads) needs the pid before the
/// process ends, and there is no way to learn it from a call that only returns
/// once the child is gone.
pub async fn run_child_watched_with_pid<F>(
    cmd: tokio::process::Command,
    id: &str,
    on_spawn: F,
) -> std::io::Result<ChildOutcome>
where
    F: FnOnce(u32),
{
    run_child_watched_observed(cmd, id, on_spawn, None).await
}

/// Same, and every beat this child produces is also handed to `also`.
///
/// A caller that is itself watched (the mainline deployer's loop) has a heartbeat
/// of its own, and a step of several minutes' work sits between two of its own
/// beats. Without this, that loop's declared work bound has to cover the whole
/// step — which is exactly the wall this module removes. Handing it each beat
/// instead makes the two readings describe the same movement: the step is
/// moving, so the loop is moving.
pub async fn run_child_watched_with_pid_and_observer<F, G>(
    cmd: tokio::process::Command,
    id: &str,
    on_spawn: F,
    also: G,
) -> std::io::Result<ChildOutcome>
where
    F: FnOnce(u32),
    G: Fn() + Send + Sync + 'static,
{
    run_child_watched_observed(cmd, id, on_spawn, Some(std::sync::Arc::new(also))).await
}

/// 「子进程起来之后做一下」的回调：单个函数指针形状由它自己的签名说清。
type SpawnObserver = std::sync::Arc<dyn Fn() + Send + Sync>;

async fn run_child_watched_observed<F>(
    mut cmd: tokio::process::Command,
    id: &str,
    on_spawn: F,
    also: Option<SpawnObserver>,
) -> std::io::Result<ChildOutcome>
where
    F: FnOnce(u32),
{
    use std::process::Stdio;
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    // 自己的进程组：`sh -c "cargo build"`、`docker exec …` 都不是一个进程。只杀
    // 领头的那一个，它启动的编译器还活着、还占着共享构建目录的锁——集群上实测过
    // 这一幕：外壳被砍了，cargo 继续攥着锁，后面每一轮都在自己的墙前编译了零个文件。
    //
    // 进程组是 unix 的概念，`process_group` 也只有 unix 上有：三平台都要编得过，
    // 所以这一步按平台门控；收进程本身（`start_kill`）三平台同一句。
    #[cfg(unix)]
    cmd.process_group(0);
    let mut child = cmd.spawn()?;
    if let Some(pid) = child.id() {
        on_spawn(pid);
    }
    beat(id);
    watch_child_observed(&mut child, id, also).await
}

/// 看着一个**已经起来**的子进程，判据与 [`run_child_watched`] 是同一条。
///
/// 存在的理由只有一个：有的调用方在它起来之后还要把东西写进 stdin（`kubectl
/// apply -f -` 的清单体），而 [`run_child_watched`] 从 `Command` 一路管到结束，
/// 中间没有交出句柄的缝。调用方自己起进程、把要读的那几条管子接成 `piped()`，
/// 再把句柄交过来——判停的线仍然只有这一条，不会因为多了一个入口就多出一条。
pub async fn watch_child(
    child: &mut tokio::process::Child,
    id: &str,
    also: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
) -> std::io::Result<ChildOutcome> {
    watch_child_observed(child, id, also).await
}

async fn watch_child_observed(
    child: &mut tokio::process::Child,
    id: &str,
    also: Option<SpawnObserver>,
) -> std::io::Result<ChildOutcome> {
    // 两条管子各一个读端：只读一条时，另一条写满管道缓冲就会把子进程堵在那里，
    // 而那副样子在读数上与「它停了」一模一样——一个自己造出来的停住。
    //
    // 管子可能根本没接（stdout 落进文件的那类调用方）：那一侧就只靠 CPU 时间与
    // 退出码，读端不起、也不许 `expect` 崩在这里。
    let mut readers = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        let id = id.to_string();
        let also = also.clone();
        let handle =
            tokio::spawn(async move { read_beating(&mut pipe, &id, also.as_deref()).await });
        readers.push((true, handle));
    }
    if let Some(mut pipe) = child.stderr.take() {
        let id = id.to_string();
        let also = also.clone();
        let handle =
            tokio::spawn(async move { read_beating(&mut pipe, &id, also.as_deref()).await });
        readers.push((false, handle));
    }

    // 「什么算还在动」这条口径住在 `declared_wall`，与判据同处：读的是子进程的 CPU 与
    // 读写字节，动一次记一拍。写在这里而不是 `run_child_watched` 的调用方里，是因为
    // 只有这里握着那个 pid。
    let mut movement = crate::declared_wall::Movement::new();
    // 最后一次「看见动」的时刻。它只为一件事：这条子进程**正常退出**时，最后那一段
    // 静默是一次实测——一段什么也没动、最后却跑完了的时间。不收它，样本群就只剩
    // 被判停的那些，界偏向窄，而窄界会误杀下一次正常的网络等待。
    let mut last_movement = tokio::time::Instant::now();
    // 第一拍看到「它还在」不是**动**，是**在场**：那一次采样没有基线可比，把静默时钟
    // 从这一拍重起，会让一段 2.5 秒的安静只量出 1.5 秒——样本永远比实际短一拍，
    // 而界是从这些样本导出的，短一拍的界会误杀下一次正常的等待。
    let mut seen_once = false;
    let status = loop {
        tokio::select! {
            status = child.wait() => break status?,
            // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
            _ = tokio::time::sleep(WATCH_TICK) => {
                // 干活不只是印东西：编译、链接、算矩阵这一段里它一个字节都不输出，
                // 但计数一直在涨。没有这一读，一份沉默的重活会在它自己最忙的时候被判成停住。
                if let Some(pid) = child.id() {
                    if movement.sample(pid, id) {
                        if seen_once {
                            last_movement = tokio::time::Instant::now();
                        }
                        seen_once = true;
                        if let Some(also) = &also {
                            also();
                        }
                    }
                }
            }
        }
    };
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    for (is_stdout, reader) in readers {
        let side = if is_stdout { "stdout" } else { "stderr" };
        let chunk = match reader.await {
            Ok(Ok(chunk)) => chunk,
            Ok(Err(e)) => {
                forget(id);
                return Err(std::io::Error::new(
                    e.kind(),
                    format!("reading the child's {side} failed: {e}"),
                ));
            }
            Err(join) => {
                forget(id);
                return Err(std::io::Error::other(format!(
                    "the reader for the child's {side} did not finish: {join}"
                )));
            }
        };
        if is_stdout {
            stdout = chunk;
        } else {
            stderr = chunk;
        }
    }
    forget(id);

    // 正常结束：最后那一段静默是这条命令**干活时能有多安静**的一条实测。低于一拍的
    // 那一段不记——它是采样网格本身，不是关于这段活的读数。
    //
    let quiet = last_movement.elapsed();
    if quiet > WATCH_TICK {
        record_measured_silence(quiet);
    }
    Ok(ChildOutcome::Exited(std::process::Output {
        status,
        stdout,
        stderr,
    }))
}

/// 这个进程到现在为止烧掉了多少 CPU 时间（用户 + 内核，单位是内核的时钟滴答）。
///
/// 读 `/proc/<pid>/stat` 的第 14、15 个字段。读不到（进程已退出、这个平台没有 procfs）
/// 就是 `None`——那是「量不到」，不是「它没在干活」，调用方据此**不打拍**。
pub fn cpu_ticks(pid: u32) -> Option<(u64, u64)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // 第 2 个字段是带括号的进程名，里面可能含空格，所以从最后一个 `)` 之后开始切。
    let rest = stat.rsplit(')').next()?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // `rest` 从第 3 个字段（state）起，于是 utime 是它里面的第 11 个、stime 是第 12 个。
    let utime: u64 = fields.get(11)?.parse().ok()?;
    let stime: u64 = fields.get(12)?.parse().ok()?;
    Some((utime, stime))
}

/// 一个进程「还在动」的**直接**证据：它烧掉的 CPU，和它读写的字节数。
///
/// 拍是间接证据——它只证明这个尝试主动报告过一次推进。可是编译、链接、算一个矩阵、
/// 走一次大查询，这几种工作在很长时间里一个字节都不输出、也不走任何一步，而它们一直
/// 在动；只按「没有拍」判停，就是把最忙的那一段读成停住。这三项是操作系统替它记的账，
/// 不依赖它自己开口，也不受它印不印东西影响。
///
/// 字段是 `Option`：这个平台没有 `/proc/<pid>/io`（或权限不够）时，I/O 那两项是
/// **量不到**，不是零。把量不到当零，下面 [`Activity::moved_since`] 会把「读不到」读成
/// 「没动」，于是又回到「静默判死」那条老路上。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Activity {
    cpu_ticks: u64,
    read_bytes: Option<u64>,
    written_bytes: Option<u64>,
}

impl Activity {
    pub fn new(cpu_ticks: u64, read_bytes: Option<u64>, written_bytes: Option<u64>) -> Self {
        Self {
            cpu_ticks,
            read_bytes,
            written_bytes,
        }
    }

    /// 与上一读相比有没有动。只比**两次都读到了**的那几项。
    pub fn moved_since(self, older: Self) -> bool {
        let moved = |now: Option<u64>, then: Option<u64>| match (now, then) {
            (Some(a), Some(b)) => a != b,
            _ => false,
        };
        self.cpu_ticks != older.cpu_ticks
            || moved(self.read_bytes, older.read_bytes)
            || moved(self.written_bytes, older.written_bytes)
    }
}

/// 读一个进程的活动计数。进程已退出、没有 procfs、读 `stat` 没权限，都是 `None`。
/// 这个进程**和它启动的每一个进程**的读数。
///
/// 只看那一个 pid 是不够的：`cargo build` 自己的 CPU 几乎全在等 rustc 子进程，
/// 链接与代码生成的时候它能连着好几秒只做等待——于是「没有 CPU、没有输出」这条
/// 判据会把一次正在全速干活的构建判成停住。2026-11-17 实测：主线部署器的一次
/// release 构建在 3.003 秒的静默窗口上被判停，rustc 留在那里成了僵尸。
///
/// 所以这三个数按**进程树**求和：被启动的子进程烧的 CPU 也是这件事在动。
pub fn process_activity(pid: u32) -> Option<Activity> {
    // pid 0 不是一条命令：它是内核调度器，`/proc/0` 永远不存在。而且它的 ppid 关系会
    // 把一整批内核线程连进来——照着那批数会得出「读得到读数」，于是「量不到」被读成
    // 「在动」，判据会替一个根本不存在的进程说话。
    if pid == 0 {
        return None;
    }
    let tree = process_tree(pid);
    let mut cpu = 0u64;
    let mut readable = false;
    let mut read_bytes: Option<u64> = Some(0);
    let mut written_bytes: Option<u64> = Some(0);
    for pid in &tree {
        if let Some((utime, stime)) = cpu_ticks(*pid) {
            cpu = cpu.saturating_add(utime.saturating_add(stime));
            readable = true;
        }
        match std::fs::read_to_string(format!("/proc/{pid}/io")) {
            Ok(io) => {
                let field = |name: &str| -> Option<u64> {
                    io.lines()
                        .find_map(|line| line.strip_prefix(name))?
                        .trim()
                        .parse()
                        .ok()
                };
                read_bytes = read_bytes
                    .zip(field("rchar:"))
                    .map(|(total, now)| total.saturating_add(now));
                written_bytes = written_bytes
                    .zip(field("wchar:"))
                    .map(|(total, now)| total.saturating_add(now));
            }
            // 树里有一个读不到，就整列按「量不到」报——那一列是求和，缺一项就不是和。
            Err(_) => {
                read_bytes = None;
                written_bytes = None;
            }
        }
    }
    if !readable {
        return None;
    }
    Some(Activity::new(cpu, read_bytes, written_bytes))
}

/// `pid` 以及它启动的全部后代（广度优先，按 `/proc` 里的 ppid 关系找）。
///
/// 平台没有 `/proc` 时返回的只有它自己：那不是错误，是「这一层读不到」，读数仍按
/// 它自己的那一份算。
fn process_tree(pid: u32) -> Vec<u32> {
    let mut tree = vec![pid];
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return tree;
    };
    let mut children: std::collections::HashMap<u32, Vec<u32>> = std::collections::HashMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(child) = name.to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        if let Some(parent) = parent_pid(child) {
            children.entry(parent).or_default().push(child);
        }
    }
    let mut index = 0;
    while index < tree.len() {
        if let Some(kids) = children.get(&tree[index]) {
            let kids = kids.clone();
            tree.extend(kids);
        }
        index += 1;
    }
    tree
}

/// `/proc/<pid>/stat` 里的 ppid（第 4 个字段，切过带括号的进程名之后从 state 起算）。
fn parent_pid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = stat.rsplit(')').next()?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // rest 从 state 起（整份 stat 的第 3 个字段），于是 ppid（第 4 个）是它里面的第 2 个。
    fields.get(1)?.parse().ok()
}

/// 把一条管子读到尽头，同时记拍。
///
/// 两种结尾必须分开：读到 0 字节是**管子那头关了**，交回读到的东西；读出错是
/// **这一段没读到**，把错误交给调用方。把后者折成前者，交回的是一段被截断的
/// 输出，而调用方拿它当完整结果去解析——错的那一半不会出现在任何读面上。
async fn read_beating<R>(
    reader: &mut R,
    id: &str,
    also: Option<&(dyn Fn() + Send + Sync)>,
) -> std::io::Result<Vec<u8>>
where
    R: tokio::io::AsyncRead + Unpin,
{
    use tokio::io::AsyncReadExt;
    let mut collected = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match reader.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                beat(id);
                if let Some(also) = also {
                    also();
                }
                collected.extend_from_slice(&buf[..n]);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(collected)
}

/// Test hook: record a beat that happened `age` ago.
///
/// The stall window is never narrower than the reader can resolve, so a test
/// that wants silence *now* can no longer fake it with a zero-length window —
/// it has to place the beat in the past instead. Sleeping for real would make
/// the suite slow and flaky; this puts the clock where the test needs it.
#[doc(hidden)]
pub fn beat_ago_for_tests(task_id: &str, age: Duration) {
    if task_id.is_empty() {
        return;
    }
    let when = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
    beacons()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(task_id.to_string(), when);
}

/// Test hook: plant `count` gaps of a known length, so a test can fix the
/// window instead of racing real timing. A window asserted from gaps the test
/// also produced is the only kind of window a test can compare against.
#[doc(hidden)]
pub fn seed_gaps_for_tests(gap: Duration, count: usize) {
    let mut g = gaps().lock().unwrap_or_else(|p| p.into_inner());
    for _ in 0..count {
        g.push(gap);
    }
}

/// Test hook: plant a beat that happened `age` ago.
///
/// A judgement needs silence longer than the measured window, and the window is
/// never narrower than [`crate::declared_wall::MIN_DISCERNIBLE_SILENCE`] — so a
/// test that beats now and expects a stall would have to sleep two ticks first.
/// Backdating the beacon says the same thing without the wait: this attempt last
/// moved `age` ago.
#[doc(hidden)]
pub fn seed_beat_for_tests(task_id: &str, age: Duration) {
    let when = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
    beacons()
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(task_id.to_string(), when);
}

/// The one lock the test hooks below hand out.
///
/// Tokio's rather than std's because some of the tests that need it are async:
/// a `std` guard held across an `await` is a deadlock waiting for the first
/// test that holds it while awaiting a task that wants it, and clippy refuses
/// the shape outright (`await_holding_lock`). One mutex with two doors, not two
/// mutexes — two would not exclude each other, and the races the lock exists to
/// prevent would come straight back.
fn serial() -> &'static tokio::sync::Mutex<()> {
    static L: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    L.get_or_init(|| tokio::sync::Mutex::new(()))
}

/// Test hook: hold the one lock that serialises tests sharing this state.
///
/// The beacons and the reservoir are one population per process, so two tests
/// that seed or clear them are two writers of the same measurement. Run
/// concurrently, one test's `reset` lands inside another's window and the
/// assertion then describes a population neither test set up — the failure
/// shows up as a flaky red that says nothing about the code under test.
///
/// Tests that only *beat* need not hold it: a handful of real gaps cannot reach
/// [`SAMPLE_FLOOR`], so they cannot move a window.
///
/// Blocks the thread. A test that is itself async takes it through
/// [`async_test_lock`] instead; calling this one from inside a runtime panics
/// by tokio's rule, which is the right failure — it names the wrong door rather
/// than hanging.
#[doc(hidden)]
pub fn test_lock() -> tokio::sync::MutexGuard<'static, ()> {
    serial().blocking_lock()
}

/// Test hook: the same lock, for a test that is itself async.
#[doc(hidden)]
pub async fn async_test_lock() -> tokio::sync::MutexGuard<'static, ()> {
    serial().lock().await
}

/// Test hook: clear every beacon, every sample, and any adopted bound.
///
/// Exists because this state is process-global and the tests in different
/// modules would otherwise read each other's beacons — a specimen that shares
/// the population it measures is the failure mode this module's own tests must
/// not have.
///
/// The adopted bound is cleared with the samples because it is read the same
/// way: a test that adopts 90 s leaves [`longest_gap`] at 90 s for every test
/// after it in the same binary, and an assertion like "this run measured
/// nothing yet" then describes a previous test's measurement. Widening is
/// right for a real run and wrong between specimens.
#[doc(hidden)]
pub fn reset_for_tests() {
    beacons().lock().unwrap_or_else(|p| p.into_inner()).clear();
    *gaps().lock().unwrap_or_else(|p| p.into_inner()) = GapSamples::default();
}
