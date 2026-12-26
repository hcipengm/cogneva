//! What to do when work outlives the wall someone declared for it.
//!
//! The old answer was to kill it. That answer is wrong whenever the thing that
//! overran is still doing the work: a `buildah push` cut at 1800 seconds throws
//! away a push that was about to finish, a `cargo build` cut at its budget
//! throws away every object it had already compiled, a `cargo test` cut at its
//! budget throws away the whole run and reports nothing. The host paid for all
//! of that work; killing it at a round number refunds none of it and costs the
//! next round the whole price again.
//!
//! So a declared wall is an **expectation**, not a knife: passing it publishes
//! one line saying the work is slower than expected, and the work is waited on
//! for as long as it lives. What actually ends it is the thing itself exiting,
//! or the machine losing the process — never a number we picked in advance.
//!
//! This lives in one place because the same control law copied into a dozen
//! files drifts: one copy keeps the warning, another silently drops it, and the
//! next reader cannot tell which behaviour this system has.
//!
//! The law has two clauses, and this module is their one home. It has two
//! entries because the clauses are asked at different times with different
//! evidence:
//!
//! * **Expectation** — [`wait_past_wall`] and [`wait_past_wall_beating`] — "this
//!   is taking longer than anyone expected": publish a line and keep waiting.
//!   It never ends anything.
//! * **Evidence** — [`wait_until_stalled`], over [`stall`]/[`stall_any`], with
//!   the line drawn at a [`Bound`] — "nothing has moved". It is the only thing
//!   in the system that may end a run on a time-shaped reading, and it refuses
//!   to answer while no run has measured how quiet this deployment gets while
//!   working.
//!
//! Silence is not the same fact as "not working", and the evidence clause must
//! not confuse them. A compile, a link, a big query and a `buildah push` all
//! spend long stretches producing no step and printing nothing while moving
//! perfectly well. Two things follow. First, "still moving" is read from as many
//! direct sources as exist: [`cog_core::progress::watch_child`] reads the
//! counters the kernel keeps for the child — CPU ticks, bytes read and written —
//! and counts a counter that moved as work that moved, so a silent compile is
//! never quiet; a backup pass names channels that are each a direct piece of
//! evidence (bytes copied, peer executing, step started) rather than a promise
//! to say something. Second, "the counter could not be read" is
//! [`Bound::Unmeasured`]'s sibling, never a zero. What the verdict then claims
//! is the narrowest true statement available: nothing this system can observe
//! has moved, for longer than anything it has ever observed while working.
//!
//! The bound a run judges against is never narrower than the reading that
//! produces it can resolve ([`MIN_DISCERNIBLE_SILENCE`]: two ticks of
//! [`cog_core::progress::WATCH_TICK`]). A measured extreme below that is the
//! sampling grid itself, not a fact about the work — a deployment that recorded
//! 1.0006 s while reading once a second killed a build that had missed a single
//! tick. The raw measurement is still recorded and handed back unchanged; only
//! the window a verdict is drawn at is lifted.
//!
//! The evidence clause is a closed loop, not a constant: a run adopts the bound
//! the previous run measured ([`Bound::adopt`]), judges against it, and hands
//! back its own extreme when it ends ([`Bound::observed`]). "Not measured yet"
//! is a value of its own ([`Bound::Unmeasured`]) rather than a zero or a
//! default, and it is written with one word everywhere it is shown
//! ([`Bound::words`]) — so a caller with no measurement waits, which is the
//! cheap error.
//!
//! The samples the bound is made of live in [`cog_core::progress`], because a
//! beat is recorded from wherever work actually advances; what this module fixes
//! is the law those samples are read through.
//!
//! **Two sources feed that reservoir, and the second one is not a beat.** A beat
//! is a step that completed, so on its own the population is the work that moved
//! and then stopped. A network wait — a fetch, a remote handshake — produces no
//! output and no CPU, so it never beats, and a bound measured only from beats is
//! narrower than the work this deployment really does: the first legitimate wait
//! shaped like that gets killed by it. So a child that **ends normally** hands
//! the quiet stretch it ended with to the same reservoir
//! ([`cog_core::progress::record_measured_silence`]); a stretch that ended in a
//! kill is not handed over, because that one is the anomaly and not a reading of
//! ordinary quiet. A third copy of either clause is
//! the defect this module exists to prevent: before it existed, the backup drill
//! carried its own "silent for N seconds" watchdog with a number written into
//! the deployment, which is an expectation wearing the clothes of a judgement.

use std::future::Future;
use std::time::Duration;

use crate::progress::{
    adopt_longest_gap, last_beat, longest_gap, observed_longest_gap, PROGRESS_FILE_UNBOUNDED,
};

/// 「它还在动」——由内核替它记的那笔账，读给判据听。
///
/// 判据的输入不只是「有没有打拍」。编译、链接、算一个矩阵、搬一个几 GB 的包，这些
/// 工作可以很久不报一步、一个字节都不印，而它们一直在动；只按「没有拍」收尾，就是把
/// 最忙的那一段读成停住。所以判停之前先读一次这个进程的计数（CPU 与读写字节），动了
/// 就是动了。
///
/// 这条口径写成一个小东西，而不是每个调用点各写一遍：口径一散，一处把「读不到」当
/// 零、一处当「没动」，判据就开始互相矛盾——那正是这个模块存在要防的事。
pub struct Movement {
    previous: Option<crate::progress::Activity>,
    /// 上一次读到的那个 pid。换了 pid 就不能拿旧读数比：两个进程的计数没有可比性。
    pid: Option<u32>,
}

impl Default for Movement {
    fn default() -> Self {
        Self::new()
    }
}

impl Movement {
    pub fn new() -> Self {
        Self {
            previous: None,
            pid: None,
        }
    }

    /// 读一次 `pid` 的计数；与上一次相比动过，就 `mark(evidence)` 并回答 `true`。
    ///
    /// 用 `mark` 而不是 `beat`：这是读数，不是一个完成的单位。进了间隔水库，一秒一次的
    /// 读数会把实测极值压成采样周期，下一趟就拿着一个不存在的窄界去判停。
    ///
    /// 读不到（进程已退出、平台没有 procfs）回答 `false`：量不到不是「没在动」，这里
    /// 只主张「看到了动」，不主张它的反面。
    pub fn sample(&mut self, pid: u32, evidence: &str) -> bool {
        // 换了 pid，上一次的计数说的就是另一个进程，不能拿来比。
        let previous = if self.pid == Some(pid) {
            self.previous
        } else {
            None
        };
        let Some(now) = crate::progress::process_activity(pid) else {
            self.previous = None;
            self.pid = Some(pid);
            return false;
        };
        let moved = previous.is_none_or(|before| now.moved_since(before));
        self.previous = Some(now);
        self.pid = Some(pid);
        if moved {
            crate::progress::mark(evidence);
        }
        moved
    }
}

/// 一次「问外部状态」的回答。
///
/// 三种，缺一不可。`Moving` 是这一次读到的状态（与上一次不同才算动过）；
/// `Done` 是这件事自己说了「成了」；`Failed` 是**直接证据**说了「不成」——
/// 崩溃、拉不到镜像、平台自己声明失败。只有 `Failed` 可以结束一件还在动的活；
/// 「读了多少秒」不在这个枚举里，所以它没有一条路能把钟变成判词。
pub enum Step<T> {
    Moving(T),
    Done(T),
    Failed(String),
}

/// 反复读一个外部状态，直到它完成或者读出失败的直接证据。
///
/// 这是 [`wait_until_stalled`] 的兄弟：那条等的是「通道不再打拍」，这条等的是
/// 「读回来的状态不再变」。部署器等的正是这种东西——Pod 重建、副本就绪、
/// 滚动推进，每一步都是一个能读到的状态；一个 `kubectl rollout status --timeout`
/// 把「等了二十秒」写成了判词，而二十秒里滚动可能一直在往前走。
///
/// 两条证据各自成立、互不顶替：
///
/// * 推进：读回来的状态变了就记一拍（[`crate::progress::mark`]，不产生间隔样本）。
///   第一次读数算一次，理由同 [`Movement::sample`]：基线本身是证据。
/// * 判停：[`stall_any`] 量到的界。界量不到就一直等——这是这条律最便宜的那一侧。
///
/// 读不出来不是「没动」：一次失败的 `kubectl get` 只说明这一眼看不清，调用方
/// 继续等，日志留一行。而过了申报的墙只说话（[`wait_past_wall`]），不收尾。
pub async fn wait_for_settled<T, F, Fut>(
    declared: Duration,
    what: &str,
    channel: &str,
    poll: Duration,
    read: F,
) -> Result<T, String>
where
    T: PartialEq,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Step<T>, String>>,
{
    wait_for_settled_with(declared, what, channel, poll, ClosureProbe(read)).await
}

/// 读一眼外部状态的闭包在 [`SettleProbe`] 里的样子。无状态的等待都走这一条。
struct ClosureProbe<F>(F);

impl<T, F, Fut> SettleProbe for ClosureProbe<F>
where
    T: PartialEq,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<Step<T>, String>>,
{
    type State = T;

    async fn step(&mut self) -> Result<Step<T>, String> {
        (self.0)().await
    }
}

/// 一个自己持有状态的等待：每叫一次 [`SettleProbe::step`] 读一眼外部状态。
///
/// 有些等待读一眼回答不了：滚动等待的每一轮都要用到前面几轮攒下的东西（见过哪种
/// 证据、暂停握了多久、宿主负载采样了多少拍），而这些累积又改变下一眼怎么解释。
/// 把它们塞进 `FnMut` 闭包做不到——闭包交回的那枚 future 会借用它捕获的状态，这在
/// 借用检查里没有可写出来的形状。所以状态住在实现者身上，
/// [`wait_for_settled_with`] 只管那条控制律。
///
/// 实现者只该回答「这一眼读到了什么」，不许自己定判停的钟：两条证据
/// （[`Step`] 与 [`stall_any`]）都由下面那个函数统一执行。
pub trait SettleProbe {
    type State: PartialEq;

    fn step(&mut self) -> impl Future<Output = Result<Step<Self::State>, String>>;
}

/// 借用来的实现：
impl<P: SettleProbe + ?Sized> SettleProbe for &mut P {
    type State = P::State;

    async fn step(&mut self) -> Result<Step<P::State>, String> {
        (**self).step().await
    }
}

/// [`wait_for_settled`] 的本体，状态由调用方带着进来、带着出去。
///
/// 两个入口共用这一段循环，因为它们判的是同一件事：读到的状态变了才算动
/// （[`crate::progress::mark`]，不产生间隔样本），直接证据说了「不成」才收尾
/// （[`Step::Failed`]），而「读了多少秒」永远不构成收尾——申报的墙只说话
/// （[`wait_past_wall`]），判停只认实测界（[`stall_any`]）。
pub async fn wait_for_settled_with<P: SettleProbe>(
    declared: Duration,
    what: &str,
    channel: &str,
    poll: Duration,
    mut probe: P,
) -> Result<P::State, String> {
    wait_past_wall(declared, what, async move {
        let mut last: Option<P::State> = None;
        loop {
            match probe.step().await {
                Ok(Step::Done(done)) => return Ok(done),
                Ok(Step::Failed(why)) => return Err(why),
                Ok(Step::Moving(state)) => {
                    if last.as_ref() != Some(&state) {
                        last = Some(state);
                        crate::progress::mark(channel);
                    }
                }
                Err(e) => {
                    tracing::warn!(
                        channel,
                        error = %e,
                        "could not read the state this wait watches; a failed read is not silence"
                    );
                }
            }
            tokio::time::sleep(poll).await;
        }
    })
    .await
}

/// 判停那一条判词的开头。调用方要按它把「实测界判停」与「直接证据说不成」分开
/// ——两者在处置上是两回事（一个是我们量到的事不动了，一个是外部自己说的失败），
/// 而入口只交回一句话，所以这句话得有一个只有一种写法的开头。
pub const STALL_VERDICT_MARKER: &str = "showed no movement for";

fn stall_verdict(what: &str, silent: Duration, bound: Duration) -> String {
    format!(
        "{what} {STALL_VERDICT_MARKER} {}s, past the measured {}s window",
        silent.as_secs(),
        bound.as_secs()
    )
}

/// 这句话是不是 [`stall_verdict`] 写的。判据只认那一个开头词，不认整句措辞。
pub fn is_stall_verdict(why: &str) -> bool {
    why.contains(STALL_VERDICT_MARKER)
}

/// 平台自己写下的「进度死线用完了」判词。
///
/// Deployment 控制器在 `progressDeadlineSeconds`（清单不写时取平台缺省）之内看不到
/// 任何推进，才会把这一条写进 `Progressing` 条件。它是**直接证据**，不是我方挑的
/// 一个数：推进一次，平台的死线就重新起算，而一道固定的钟不会。等它的那一侧只
/// 负责把这一格读出来——判据就是平台自己那个词。
///
/// 词表放在这里而不是各调用点：装机器的引导器与部署器等的是同一件事，两处各写一个
/// 字面量时，平台改名的那天只有一处会失效，而失效的一侧读作「平台没说过话」。
pub const PROGRESS_DEADLINE_EXCEEDED: &str = "ProgressDeadlineExceeded";

/// 这份读数里平台有没有判过「进度死线用完了」。
///
/// 不看位置只看词：Deployment 与 DaemonSet 的读法把这一格放在不同下标上，而原因
/// 是一个闭集里的词，别的格里不可能出现同一个词。按下标读就要在每一份读法旁边记
/// 一个数，记错了不会报错，只会在谁也看不见的地方把判据换成另一格。读法自己写错
/// 时这一格读回来是空的——判据缺席，不是误判。
pub fn saw_progress_deadline(readout: &str) -> bool {
    readout
        .split('|')
        .any(|part| part.trim() == PROGRESS_DEADLINE_EXCEEDED)
}

/// 控制器处理过这一代模板了没有：`observedGeneration` 追上了 `metadata.generation`。
pub fn generation_reaches(generation: u64, observed: u64) -> bool {
    generation > 0 && observed >= generation
}

/// 一份 `metadata.generation|status.observedGeneration|…` 读数的最前面两格。
///
/// 这一族的读法（部署器、支撑面、装机引导器）都把这两格放在最前面。拆字符串这件
/// 事在每一处各写一遍时，写错的那一处只会静默地把上一代的判词安到这一代头上——
/// 而那份判词会直接结束一次刚下发的滚动。
pub fn readout_generation(readout: &str) -> (u64, u64) {
    let mut parts = readout.split('|');
    let generation = parts
        .next()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    let observed = parts
        .next()
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    (generation, observed)
}

/// 平台写下的进度死线判词，**且它说的是这一代**。
///
/// `apply` 之后的第一眼往往早于控制器：那一段读数还是上一代的账，可能正带着上一代
/// 留下的 `ProgressDeadlineExceeded`。认了它就是拿上一代的事给刚下发的一代收尾——
/// 一次误杀，而误杀的那一侧要重来。平台这句话只有对控制器已经处理过的那一代作数。
pub fn platform_declares_stall(generation: u64, observed: u64, readout: &str) -> bool {
    generation_reaches(generation, observed) && saw_progress_deadline(readout)
}

pub const POLL_EVERY: Duration = Duration::from_secs(15);

/// 轮询间隔的测试覆盖，0 表示用 [`POLL_EVERY`]。
///
/// 与节拍本身同一个理由：一个测试要观察「等待期间心跳有没有动」，就得让轮询快过
/// 测试自己的寿命，否则它只能在十秒级的节拍上干等。生产路径一字不改。
static POLL_OVERRIDE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn poll_every() -> Duration {
    let ms = POLL_OVERRIDE_MS.load(std::sync::atomic::Ordering::Relaxed);
    if ms == 0 {
        POLL_EVERY
    } else {
        Duration::from_millis(ms)
    }
}

/// 测试钩子：把轮询间隔改短。传 [`Duration::ZERO`] 恢复生产值。
#[doc(hidden)]
pub fn set_poll_every_for_tests(poll: Duration) {
    POLL_OVERRIDE_MS.store(
        poll.as_millis() as u64,
        std::sync::atomic::Ordering::Relaxed,
    );
}

/// Once the declared wall is behind us, how often to say so again. A build that
/// has been running for three hours is a different fact from one that ran over
/// by a minute, and the first warning alone would read as stale — the same
/// reason any measured figure needs a freshness rule.
// cap: fixed — 只决定超墙之后重复说一句的间隔，从不取消任何东西
// keep: 删掉后超墙之后的那句话不再重复，读的人以为它自己消失了；由「只决定重复说一句的间隔」兜住
pub const REPEAT_EVERY: Duration = Duration::from_secs(300);

/// Await `fut` to completion, warning when it outlives `declared`.
///
/// `declared` of zero means the caller declared nothing: the future is simply
/// awaited and no line is published.
pub async fn wait_past_wall<F>(declared: Duration, what: &str, fut: F) -> F::Output
where
    F: Future,
{
    wait_past_wall_beating(declared, what, || {}, fut).await
}

/// The same, with a beat callback run on every poll.
///
/// Long waits are observed by loops that treat silence as a stall (the build
/// gate's claim renewal, the deployer's round beat). A wait that stops calling
/// back reads as a dead process to every one of them, so the caller passes the
/// same beat it would have made had it not been waiting.
pub async fn wait_past_wall_beating<F, B>(
    declared: Duration,
    what: &str,
    beat: B,
    fut: F,
) -> F::Output
where
    F: Future,
    B: FnMut(),
{
    wait_with_poll(poll_every(), declared, what, beat, fut).await
}

/// The loop itself, with the poll period injected so tests do not have to sit
/// through a production cadence to observe it.
async fn wait_with_poll<F, B>(
    poll: Duration,
    declared: Duration,
    what: &str,
    mut beat: B,
    fut: F,
) -> F::Output
where
    F: Future,
    B: FnMut(),
{
    tokio::pin!(fut);
    // 用 tokio 的钟，不用 `std::time::Instant`：下面 `select!` 里的睡眠走的是
    // tokio 的钟，`start_paused` 只虚化它。两个钟混用时，暂停时钟的测试里睡眠「过
    // 了」45 秒而 `elapsed()` 仍是真实的 0，于是这条律一次都不说、测试拿到空日志；
    // 生产里两个钟都是真实时间，看不出差别——差别只在被测的那一档暴露，所以判据
    // 必须和它等的那个钟同源。
    let started = tokio::time::Instant::now();
    let mut said_so = false;
    // 重复的节拍从**申报点**算起，不是从开工算起：`declared + REPEAT_EVERY`
    // 才是「第二次该说」的时刻。
    let mut next_say = declared + REPEAT_EVERY;
    loop {
        tokio::select! {
            out = &mut fut => return out,
            // select-sleep: pace — 一拍一次：那一支取消的是等待本身（读或 tick，重来即可），不是一段做了一半的活
            _ = tokio::time::sleep(poll) => {
                beat();
                if declared.is_zero() {
                    continue;
                }
                let elapsed = started.elapsed();
                // 还没到申报的墙就什么都不说。轮询只是回来看一眼的节拍（默认
                // 15s），它比申报点更细；不判这一下的话，第一次轮询就会打出
                // 「已超过申报墙 elapsed=15s / declared=30s」——读数自相矛盾，
                // 而且把「还没到期望工期」读成了「超期」。
                if elapsed < declared {
                    continue;
                }
                if !said_so || elapsed >= next_say {
                    said_so = true;
                    while elapsed >= next_say {
                        next_say += REPEAT_EVERY;
                    }
                    tracing::warn!(
                        what,
                        declared_secs = declared.as_secs(),
                        elapsed_secs = elapsed.as_secs(),
                        "work has outlived the wall declared for it and is still running; waiting for it instead of killing work in progress"
                    );
                }
            }
        }
    }
}
