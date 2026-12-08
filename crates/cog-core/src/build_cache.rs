//! The reading a build cache's size travels under, and what its labels mean.
//!
//! Two processes publish this family: the one that runs a deployment's own
//! builds, and the sandbox executor, whose `CARGO_TARGET_DIR` lands on a volume
//! of its own. They cannot depend on each other, and one cache reported under
//! two spellings would let a panel and a rule each see half of it -- so the
//! names, the labels and the layer depth are stated once, here, and both
//! publishers read them from here rather than writing their own.
//!
//! The `dir` label carries a `dev:ino` identity rather than a path, which is
//! what makes two caches behind one path two series instead of one sum. See
//! [`crate::contract::build_gate::dir_identity`].
//!
//! What each series says, and the rules that read them, are documented where
//! they are produced: the cap family's semantics are the ones a reclaim pass
//! reports on.

/// Apparent bytes the cache holds, per layer.
pub const BUILD_TARGET_BYTES_METRIC: &str = "cogneva_build_target_bytes";

/// Seconds since the cache was last measured.
pub const BUILD_TARGET_SCAN_AGE_METRIC: &str = "cogneva_build_target_bytes_scan_age_seconds";

/// Files the cache had rewritten within the recent window, per layer.
///
/// The companion to [`BUILD_TARGET_BYTES_METRIC`]: a layer's bytes say how much
/// is held there, and this says how much of it is being rebuilt. A build that is
/// recompiling what it compiled last time rewrites files without moving the size
/// much, so the size alone reads the same for a build that reused the cache and
/// one that had to rebuild it, and the count is what tells those apart. Read
/// against the window that qualifies it.
pub const BUILD_TARGET_REWRITTEN_METRIC: &str = "cogneva_build_target_rewritten_files";

/// The window [`BUILD_TARGET_REWRITTEN_METRIC`] counts over, in seconds.
pub const BUILD_TARGET_REWRITE_WINDOW_METRIC: &str = "cogneva_build_target_rewrite_window_seconds";

/// How far back a file's last write may be and still count as rewritten.
///
/// An hour: a build that takes long enough to be worth attributing runs for tens
/// of minutes, so a shorter window would show one build as a run of smaller
/// ones, and a longer one would keep a finished build's churn in the reading
/// after the next build had started. This is also the span the readings taken by
/// hand off the host used, so a number read here is comparable with the ones
/// already on record.
// cap: fixed — 一小时：值得归因的构建跑几十分钟，更短会把一次构建显示成一串小的，更长会把已完的抖动留在读数里；也是手工读这台机用的那个跨度
// keep: 删掉后归因窗口没有边界，一次构建要么显示成一串小的、要么已完的抖动一直留在读数里；由「值得归因的构建跑几十分钟」兜住
pub const REWRITE_WINDOW_SECS: u64 = 3600;

/// The cap the cache is held to, in bytes. Published only when one is set.
pub const BUILD_TARGET_CAP_METRIC: &str = "cogneva_build_target_bytes_cap";

/// The label naming where a bound's value came from.
pub const SOURCE_LABEL: &str = "source";

/// Where a cache's cap came from, as the `source` label on the cap reading.
///
/// Two values, not three: the cap line is published only while a cap is in
/// force, so "no cap" is the line being absent rather than a value of it -- a
/// cache with no cap publishes no cap reading at all. Of the two that remain,
/// `derived` is a cap a measurement loop set, so it moves when the volume behind
/// the cache moves, and `override` is one the deployment named, which stays where
/// it was pinned. The number alone does not say which, and a cap that stopped
/// tracking its volume reads as a steady number either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapSource {
    /// A measurement loop set the cap: it moves when the input it reads moves.
    Derived,
    /// The deployment named the cap.
    Override,
}

impl CapSource {
    /// The word this source is published under.
    pub fn as_str(self) -> &'static str {
        match self {
            CapSource::Derived => "derived",
            CapSource::Override => "override",
        }
    }
}

/// Bytes the cache is above its cap, as of the last walk.
pub const BUILD_TARGET_OVER_LIMIT_METRIC: &str = "cogneva_build_target_over_limit_bytes";

/// Bytes still above the cap after the last pass that ran.
pub const BUILD_TARGET_UNMET_METRIC: &str = "cogneva_build_target_unmet_bytes";

/// How long the cache has been over its cap, in seconds; 0 while it is under.
///
/// A separate series from the age of the last pass, because the two are equal
/// only while a cache is over its cap continuously. A cache that was brought
/// under its cap and stayed there for an hour before going over again has an
/// hour-old last pass and a one-interval-old excess, and a rule that reads the
/// first as the second says "over its cap for six intervals" about a cache that
/// went over this walk. What ends this span is a walk that finds the cache under
/// its cap, not a pass that freed bytes.
pub const BUILD_TARGET_OVER_CAP_SECS_METRIC: &str = "cogneva_build_target_over_cap_seconds";

/// Walks that found the cache over its cap, by what happened next.
pub const BUILD_TARGET_OVER_CAP_METRIC: &str = "cogneva_build_target_over_cap_total";

/// The label naming what a pass did, or why it did not run.
pub const OUTCOME_LABEL: &str = "outcome";

/// A pass ran and brought the cache under its cap.
pub const OUTCOME_RECLAIMED: &str = "reclaimed";

/// A pass ran and the cache stayed above its cap.
pub const OUTCOME_UNMET: &str = "unmet";

/// A build held the only build slot, so no pass ran.
pub const OUTCOME_BUSY: &str = "busy";

/// No build gate is in force, so nothing may be removed.
pub const OUTCOME_UNGATED: &str = "ungated";

/// This loop's name in the liveness census.
pub const BUILD_CACHE_WATCH_LOOP: &str = "build_cache_watch";

/// Every value the outcome label takes, so a reader can see the whole domain
/// with zeros rather than inferring it from whichever values happened to occur.
pub const RECLAIM_OUTCOMES: &[&str] = &[
    OUTCOME_RECLAIMED,
    OUTCOME_UNMET,
    OUTCOME_BUSY,
    OUTCOME_UNGATED,
];

/// Bytes removed from the cache by this process so far.
pub const BUILD_TARGET_RECLAIMED_METRIC: &str = "cogneva_build_target_reclaimed_bytes_total";

/// When a reclamation pass last ran, in unix seconds.
pub const BUILD_TARGET_LAST_RECLAIM_METRIC: &str = "cogneva_build_target_last_reclaim_seconds";

/// The configured scan interval, so a rule can say how long is too long without
/// carrying a copy of the interval that goes stale when it is configured.
pub const BUILD_TARGET_SCAN_INTERVAL_METRIC: &str = "cogneva_build_target_scan_interval_seconds";

/// How many walks have stated the cadence they are keeping.
///
/// The interval moves only when a pass's cost does, so a cadence that has not
/// changed for hours and one whose loop stopped are the same number. This is
/// what separates them: it moves on every pass, whatever the interval did.
pub const BUILD_TARGET_SCAN_INTERVAL_EVALUATIONS_METRIC: &str =
    "cogneva_build_target_scan_interval_evaluations_total";

/// How many walks have derived the cap from their own measurement.
///
/// The cap is derived once per walk from the peak and the volume's free space;
/// a cache growing at a steady size derives the same number every time. The
/// count is the only reading that says the derivation is still running.
pub const BUILD_TARGET_CAP_EVALUATIONS_METRIC: &str = "cogneva_build_target_cap_evaluations_total";

/// The layer label.
pub const LAYER_LABEL: &str = "layer";

/// The label naming the directory the reading belongs to.
///
/// `dev:ino` rather than the path, for the same reason the build gate publishes
/// it: the same path is mounted from different volumes in different workloads,
/// and two caches behind one path would otherwise be summed into one number with
/// nothing to say they are two.
pub const DIR_LABEL: &str = "dir";

/// The layer carrying everything past [`MAX_PUBLISHED_LAYERS`].
pub const OTHER_LAYER: &str = "other";

/// How deep into the cache a layer is taken from.
///
/// Two: one level is a cargo profile (`debug`, `release`), which says nothing
/// about what can be dropped, and cargo keeps its own division one level below
/// that (`deps`, `incremental`, `build`, `.fingerprint`, `examples`).
// cap: fixed — 两层：一层是 cargo profile（debug/release），说不清什么能丢，而 cargo 自己把划分放在再下一层
// keep: 删掉后层级没有深度，debug 与 release 划不清哪一层能丢；由「一层是 profile，再下一层才是 cargo 的划分」兜住
pub const CACHE_LAYER_DEPTH: usize = 2;

/// How many layers get a series of their own.
///
/// The layer name comes from a directory in the cache, and a directory name is
/// data that builds write, so the domain is not closed by construction. The cap
/// is on the published side and the fold is by size: the layers a reader would
/// act on keep their names, the rest sum into [`OTHER_LAYER`] so the total stays
/// exact, and a reader sees the fold as that series growing. Cargo's own layout
/// is well under this, so in practice nothing is folded.
// cap: fixed — 界在发布侧、按大小折：读者真要动手的那几层保住名字，其余并进 OTHER_LAYER，总数仍精确；cargo 自己的布局远低于它
// keep: 删掉这个界：界在发布侧、按大小折：读者真要动手的那几层保住名字，其余并进 OTHER_LAYER，总数仍精确；cargo 自己的布局远低于它
// not-a-bound: 界在发布侧、按大小折：读者真要动手的那几层保住名字，其余并进 OTHER_LAYER，总数仍精确；cargo 自己的布局远低于它
pub const MAX_PUBLISHED_LAYERS: usize = 12;

/// Fastest the cache may be re-walked at. The walk is metadata-only, but it
/// walks a tree with hundreds of thousands of entries on a host that is also
/// building, so it holds no value being fresher than minutes.
// cap: fixed — 只走元数据，但走的是几十万条目的树、而且这台机同时在构建，比分钟更鲜没有价值
// keep: 删掉后几十万条目、且这台机同时在构建的树被更鲜地反复走查，读数没有更准；由「比分钟更鲜没有价值」兜住
pub const MIN_SCAN_INTERVAL_SECS: u64 = 60;

/// Bytes a build cache may hold when the deployment names no cap of its own.
///
/// 3 GiB: the build volumes are 5 GiB claims shared with the task worktrees,
/// and 5 GiB less the measured co-tenants (`CARGO_HOME`, the bare repo, the
/// per-task worktrees, the host-docs journal) leaves 3 GiB for the cache --
/// enough headroom that it cannot push the volume past its claim. Every
/// publisher that keeps a cache in this shape reads the number from here
/// instead of carrying a copy that can drift; an explicitly configured value
/// still overrides it, including `0`, which keeps the measure-only behaviour.
// cap: fixed — 总量减去实测的共同租户（CARGO_HOME、裸仓、每任务 worktree、host-docs 日志）之后剩下的那部分；同形状的发布者都从这里读，而不是各留一份会漂的副本
// keep: 删掉后回到「总量减去实测的共同租户（CARGO_HOME、裸仓、每任务 worktree、host-docs 日志）之后剩下的那部分；同形状的发布者都从这里读，而不是各留一份会漂的副本」所描述的情形；由这条约定兜住
pub const DEFAULT_CACHE_MAX_BYTES: u64 = 3_221_225_472;

/// The layers to publish, largest first, with everything past
/// [`MAX_PUBLISHED_LAYERS`] folded into [`OTHER_LAYER`].
///
/// Largest first, then by name, so two layers of equal size do not swap series
/// between scrapes. The folded series is always published, zero included: a
/// reader has to be able to tell "no layer was folded" from "this series is not
/// wired up".
pub fn published_layers(layers: &std::collections::BTreeMap<String, u64>) -> Vec<(String, u64)> {
    let mut ordered: Vec<(&String, u64)> = layers.iter().map(|(k, v)| (k, *v)).collect();
    ordered.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));

    let mut out = Vec::with_capacity(ordered.len().min(MAX_PUBLISHED_LAYERS) + 1);
    let mut folded = 0u64;
    for (index, (layer, bytes)) in ordered.into_iter().enumerate() {
        if index < MAX_PUBLISHED_LAYERS {
            out.push((layer.clone(), bytes));
        } else {
            folded = folded.saturating_add(bytes);
        }
    }
    out.push((OTHER_LAYER.to_string(), folded));
    out
}

/// `counts` folded onto the layer names [`published_layers`] gave `layers`.
///
/// The size series and the rewrite series are read side by side -- a layer whose
/// bytes are named and whose count is folded cannot be put against the other --
/// so they have to carry the same names. Which layers get their own name is the
/// size series' call, because dropping a cache is a question about size, and a
/// count is read about a layer the reader already decided to look at.
///
/// A layer `counts` does not mention reads as zero rather than as absent: both
/// maps come from one walk, so a layer with bytes in it was written at some
/// point, and no rewrite inside the window is a measurement, not a gap.
pub fn published_layer_counts(
    layers: &std::collections::BTreeMap<String, u64>,
    counts: &std::collections::BTreeMap<String, u64>,
) -> Vec<(String, u64)> {
    let published = published_layers(layers);
    // The fold is always the last entry, whether or not anything went into it.
    let fold_at = published.len().saturating_sub(1);
    let named: std::collections::BTreeSet<&str> = published[..fold_at]
        .iter()
        .map(|(layer, _)| layer.as_str())
        .collect();
    let folded: u64 = counts
        .iter()
        .filter(|(name, _)| !named.contains(name.as_str()))
        .fold(0u64, |acc, (_, count)| acc.saturating_add(*count));
    published
        .into_iter()
        .enumerate()
        .map(|(index, (layer, _))| {
            if index == fold_at {
                (layer, folded)
            } else {
                (layer.clone(), counts.get(&layer).copied().unwrap_or(0))
            }
        })
        .collect()
}
