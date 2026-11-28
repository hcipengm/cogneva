//! 投影表的读者声明。
//!
//! 一张投影表是「从别处重算出来的表」：真源在别的地方，它存在是因为那个问题用真源
//! 回答太贵。这句话必须被写下来，因为一张投影表与一份重复的副本在库里长得一模一样，
//! 而副本的失败方式是没有失败——没人读它，它也不会报错，只会一直跟着真源重算，占着
//! 库、占着重算的时间，还让读的人以为那份事实在这里。
//!
//! 声明放在这一 crate，是因为建这些表的人在这里：`postgres::*` 的每一个 `DDL` 常量
//! 与每一次 `CREATE TABLE` 都住在同一个 crate，加一张投影表的人离这一份名单一步远。
//! 判据在 `crates/cogneva/tests/projection_has_a_declared_reader_test.rs`，它从 DDL
//! 文本里算出带 `as_of` 水位的表，两头都判。

/// 一张投影表，以及它为什么存在、谁在读它。
#[derive(Debug, Clone, Copy)]
pub struct ProjectionReader {
    /// 表名，与 `CREATE TABLE` 里的写法逐字相同。
    pub table: &'static str,
    /// 读它的地方，写成树里的一个路径；判据会去看那个路径在不在。
    pub reader: &'static str,
    /// 为什么那个问题不能用真源回答。
    pub why_not_the_source: &'static str,
    /// 它由**哪些事实**重算出来。一句话，点名那份正本。
    ///
    /// 这一格存在的理由：一张投影表最坏的失败不是算错，是**没人知道它该跟谁说一致**。
    /// 「由哪些事实重算」写不出来，说明这张表不是任何事实的投影，只是一份副本。
    pub rebuilt_from: &'static str,
    /// 重写它的那处代码，写成树里的一个路径；判据会去看那个路径在不在。
    ///
    /// 有重写路线不等于有重写**测试**——那一半还没做（见台账 S33）。这一格先保证：
    /// 说得出这张表由什么重算的人，指得出按什么把它重算一遍。
    pub rebuild: &'static str,
    /// 那条**重算测试**在树里的路径；判据会去看它在不在、里面有没有一个真库用例。
    ///
    /// 「能重算」是一句声明，重算测试才是它的证据：没有这一格的表，在库面上与
    /// 「不能重算」同形——两个人都说它是投影，一个手上有一次真跑过的重写，另一个
    /// 只有一句话。
    pub rebuild_test: &'static str,
}

/// 每一张投影表的读者声明。
///
/// 「投影表」的判据是水位列（`as_of` 开头的那一列），不是名字：有水位说明这张表
/// 自报「我读到哪了」，而那是重建得出的表才需要说的话。
pub const PROJECTION_READERS: &[ProjectionReader] = &[
    ProjectionReader {
        table: "change_ledger",
        reader: "crates/cog-storage/src/postgres/change_ledger_store.rs",
        why_not_the_source: "取批次的顺序读的是这一张表的几列（档、面、最近测量），而每一格都来自流上的三类事实；直接对事实做这一问要在每次取批时把整本账折一遍，而屏上的队列与部署器都在问它。",
        rebuilt_from: "由 `change_judged`／`change_declared`／`change_delivered` 三类事实折回来（每个身份取最后一条；声明补 title／assertion 与每条引用）",
        rebuild: "crates/cog-storage/src/lib.rs",
        rebuild_test: "crates/cog-storage/tests/a_change_account_rebuilds_from_the_stream.rs",
    },
    ProjectionReader {
        table: "cog_metric_counter_totals",
        reader: "crates/cog-storage/src/postgres/metrics_backend.rs",
        why_not_the_source: "这一行是被观测的进程自己累加的数，真源是 Prometheus 里那条序列；从真源读一次要走一趟网络、并且 Prometheus 不在时读不到，而屏上的每一次刷新都在问它。库里的这一份是投影，用 `cogneva rebuild-metric-projections` 可以按真源整表重写。",
        rebuilt_from: "Prometheus 里 `<name>_total` 那条序列",
        rebuild: "crates/cog-observability/src/metric_projection.rs",
        rebuild_test: "crates/cogneva/tests/metric_projections_rebuild_from_prometheus.rs",
    },
    ProjectionReader {
        table: "cog_metric_histogram_buckets",
        reader: "crates/cog-storage/src/postgres/metrics_backend.rs",
        why_not_the_source: "直方图的每档观测数由进程累加、由 Prometheus 保存，从真源算一次 `histogram_quantile` 要读整条序列的历史；库里这一份是那一次累加的投影，重建命令按真源整表重写。",
        rebuilt_from: "Prometheus 里 `<name>_bucket` 那条序列的每一档",
        rebuild: "crates/cog-observability/src/metric_projection.rs",
        rebuild_test: "crates/cogneva/tests/metric_projections_rebuild_from_prometheus.rs",
    },
    ProjectionReader {
        table: "cog_metric_histogram_sums",
        reader: "crates/cog-storage/src/postgres/metrics_backend.rs",
        why_not_the_source: "观测值之和与每档计数同源：真源是 Prometheus 的 `<name>_sum`。库里这一份是投影，重建命令按真源整表重写。",
        rebuilt_from: "Prometheus 里 `<name>_sum` 那条序列",
        rebuild: "crates/cog-observability/src/metric_projection.rs",
        rebuild_test: "crates/cogneva/tests/metric_projections_rebuild_from_prometheus.rs",
    },
    ProjectionReader {
        table: "principle_ledger",
        reader: "crates/cog-storage/src/postgres/principle_ledger_store.rs",
        why_not_the_source: "每个原则的当前判词要按 slug 一次读出；对 `principle_judged` 事件折一遍整条流回答同一个问题太贵，而判词读者每回合都问它。整表重算，没有水位。",
        rebuilt_from: "由 `principle_judged` 事件重建（每个 slug 取最后一条判词）",
        rebuild: "crates/cog-storage/src/lib.rs",
        rebuild_test: "crates/cog-storage/tests/a_principle_verdict_rebuilds_from_the_stream.rs",
    },
    ProjectionReader {
        table: "principle_ledger_declared",
        reader: "crates/cog-storage/src/postgres/principle_ledger_store.rs",
        why_not_the_source: "声明行的当前集合按 slug 与来源一次读出；对 `principle_declared` 事件折一遍整条流回答同一问太贵。整表重算，没有水位。",
        rebuilt_from: "由 `principle_declared` 事件重建",
        rebuild: "crates/cog-storage/src/lib.rs",
        rebuild_test: "crates/cog-storage/tests/a_principle_verdict_rebuilds_from_the_stream.rs",
    },
    ProjectionReader {
        table: "usage_backfill_progress",
        reader: "crates/cog-storage/src/postgres/usage_backfill.rs",
        why_not_the_source: "回填的「读到哪了」是那一页最后一行的 `(ts, id)`；真源是「哪些行还没有事件」这个差，而逐行问一遍在 56 万行上要跑几分钟，启动路径上问不起。有水位行时只读一行。",
        rebuilt_from: "`gateway_llm_usage` 的行与它们的事件之差（第一条还没有事件的行之前的那一行）",
        rebuild: "crates/cog-storage/src/postgres/usage_backfill.rs",
        rebuild_test: "crates/cog-storage/tests/llm_call_events.rs",
    },
    ProjectionReader {
        table: "task_current",
    reader: "crates/cog-storage/src/postgres/task_ledger.rs",
    why_not_the_source: "台账是一串永不改写的转移行，「现在哪些任务还能动」要读每条任务的全部历史再折一次，而派发每一轮都问这一个问题；投影把那次折叠放在写时做掉，读时是一行一次索引。",
    rebuilt_from: "task 台账里只追加的转移行（每一条任务的完整历史）",
    rebuild: "crates/cog-storage/src/postgres/task_ledger.rs",
    rebuild_test: "crates/cog-storage/tests/task_projection_rebuilds_from_the_ledger.rs",
}];
