//! principle: feedback_a_switch_that_starts_empty_loses_the_past
//!
//! 把 `gateway_llm_usage` 已有的行回填成事件，读切换前必须先做完这一步。
//!
//! 不回填就切读，等于把切换之前的花销从读数里抹掉：行里有整整一个月的事实，流里只有
//! 切换那一刻之后的事件，而「这周花了多少」不区分这两段——它只会给出一个小得多的数。
//!
//! 幂等：事件 id 与幂等键都由**行 id** 派生，重跑写的是同一条。因此中断不会写重，
//! 但「幂等」不等于「可以每次从头重扫」：2026-11-29 现网实测，从第一页重扫 56 万行要
//! 31 分钟，而回填挂在网关的启动路径上——每个 Pod 每次启动都要拿这 31 分钟换一个
//! Ready。所以进度落在 `usage_backfill_progress`（与事件同一次提交），启动时只读一行；
//! 没有水位行时才按「第一条还没有事件的行」现算种子，不手填位置。
//!
//! 回填是**只读行、只写流**：它不改行、不删行——在两条读数相等的证据出现之前，行仍然
//! 是这一族的正本。

use sqlx::{PgPool, Row};

use cog_core::{EventPayload, EventStore, FactEvent, SFError, SFResult};

/// 一批回填的行数。批越小，单条语句持有的锁越短；回填是一次性作业，批数由行数决定。
// cap: fixed —— 一次 INSERT…SELECT 的载荷，与行数规模无关；它不裁剪任何东西
// keep: 删掉后一次回填的载荷无界，一次回填变成长事务；由「与行数规模无关的载荷」兜住
const BATCH: i64 = 500;

/// 从行里读一页（按时间正序、按 id 断开），写成事件。返回写了多少条。
///
/// `after` 是本批最后一行的 `(ts, id)`；调用方拿着它翻下一页。第一次传 `None`。
pub async fn backfill_page(
    pool: &PgPool,
    writer: &str,
    after: Option<(chrono::DateTime<chrono::Utc>, uuid::Uuid)>,
    limit: i64,
) -> SFResult<(usize, Option<(chrono::DateTime<chrono::Utc>, uuid::Uuid)>)> {
    let rows = sqlx::query(
        "SELECT id, ts, actor, upstream, api_style, model, result, origin,
                tokens_input, tokens_output, tokens_cached, task_id, owner_id
           FROM gateway_llm_usage
          WHERE ($1::timestamptz IS NULL OR (ts, id) > ($1, $2))
          ORDER BY ts, id
          LIMIT $3",
    )
    .bind(after.map(|(ts, _)| ts))
    .bind(after.map(|(_, id)| id))
    .bind(limit.min(BATCH))
    .fetch_all(pool)
    .await
    .map_err(|e| SFError::Database(format!("backfill read: {e}")))?;

    // 一页一条事务、一条连接：逐行各开一次连接时，500 行就是 500 次取连接 + 500 次
    // 提交，2026-11-28 现网实测约 3 条/秒——564k 行的回填要跑几十小时，而安全网关的
    // 启动探针在 5 分钟后就把进程杀掉重来，回填因此永远追不上。同一事务里逐行写，
    // 每页一次提交，量级降到分钟。
    use sqlx::Acquire as _;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    let mut tx = sqlx::Acquire::begin(&mut *conn)
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;
    // 这一笔提交不需要等落盘：回填是**幂等重建**，同一行重放写出同一条事实，
    // 崩掉最多重跑这一页。2026-11-29 现网实测：一页一条语句之后瓶颈换成了提交本身
    // （`COMMIT` 1.8 秒，含 fsync），564k 行仍是半小时以上；关掉这一个事务的
    // synchronous_commit 只影响这一页的持久时点，事实在那里已经有正本。
    sqlx::query("SET LOCAL synchronous_commit = off")
        .execute(&mut *tx)
        .await
        .map_err(|e| SFError::Database(format!("backfill durability: {e}")))?;
    // 一页一次往返：同一份信封检查与同一份列清单（`append_batch_on`），少的只是
    // 每行一次的往返。逐行往返的那一版一个事务仍要 1.2–1.8 秒，564k 行约四小时，
    // 而安全网关的启动探针 5 分钟就会杀掉进程重来——回填永远追不上。
    let mut batch: Vec<(cog_core::EnvelopeFields, chrono::DateTime<chrono::Utc>)> =
        Vec::with_capacity(rows.len());
    for row in &rows {
        let id: uuid::Uuid = row
            .try_get("id")
            .map_err(|e| SFError::Database(e.to_string()))?;
        let at: chrono::DateTime<chrono::Utc> = row
            .try_get("ts")
            .map_err(|e| SFError::Database(e.to_string()))?;
        // 与 live 落账同一个拼法：同一行两条路写出的是同一条事实。
        let call_id = cog_core::llm_call_id(&id.to_string());
        // 载荷按这一族自己的形状拼：回填与实时写入写下的必须是同一种事件。
        let attributes = serde_json::json!({
            "upstream": row.try_get::<String, _>("upstream").unwrap_or_default(),
            "api_style": row.try_get::<String, _>("api_style").unwrap_or_default(),
            "model": row.try_get::<String, _>("model").unwrap_or_default(),
            "result": row.try_get::<String, _>("result").unwrap_or_default(),
            "origin": row.try_get::<String, _>("origin").unwrap_or_default(),
            "input_tokens": row.try_get::<i64, _>("tokens_input").unwrap_or(0),
            "output_tokens": row.try_get::<i64, _>("tokens_output").unwrap_or(0),
            "cached_tokens": row.try_get::<i64, _>("tokens_cached").unwrap_or(0),
            "task_id": row.try_get::<Option<String>, _>("task_id").ok().flatten(),
            "owner": row.try_get::<Option<String>, _>("owner_id").ok().flatten(),
        });
        let actor: String = row.try_get("actor").unwrap_or_else(|_| "unknown".into());
        // 「这一条是回填的」从信封读得出来：`at` 是它发生的那一刻，`recorded_at`
        // 是这一次写流的那一刻——一次回填的两格相距整段历史，不必在载荷里再写一遍。
        let call = cog_core::LlmCall::from_attributes(call_id.clone(), actor, &attributes, at)
            .ok_or_else(|| {
                SFError::Database(format!("usage row {id} does not carry a complete call"))
            })?;
        // 唯一写口：回填与实时写入走同一个事件形状、同一份信封检查。
        let mut event = FactEvent::new(EventPayload::LlmCall(call));
        event.event_id = Some(event_id_for(&call_id));
        event.at = Some(at);
        batch.push((event.payload.envelope(&call_id, writer), at));
    }
    let written = batch.len();
    super::event_log::append_batch_on(&mut tx, &batch)
        .await
        .map_err(|e| SFError::Database(format!("backfill write: {e}")))?;
    // 水位与这一页的事件同一次提交：它只许落后，不许领先。
    if let Some(row) = rows.last() {
        sqlx::query(
            "INSERT INTO usage_backfill_progress (writer, last_ts, last_id) VALUES ($1, $2, $3) \
             ON CONFLICT (writer) DO UPDATE SET last_ts = EXCLUDED.last_ts, \
                 last_id = EXCLUDED.last_id, updated_at = now()",
        )
        .bind(writer)
        .bind(
            row.try_get::<chrono::DateTime<chrono::Utc>, _>("ts")
                .map_err(|e| SFError::Database(format!("backfill progress: {e}")))?,
        )
        .bind(
            row.try_get::<uuid::Uuid, _>("id")
                .map_err(|e| SFError::Database(format!("backfill progress: {e}")))?,
        )
        .execute(&mut *tx)
        .await
        .map_err(|e| SFError::Database(format!("backfill progress write: {e}")))?;
    }
    tx.commit()
        .await
        .map_err(|e| SFError::Database(e.to_string()))?;

    let last = rows.last().map(|row| {
        (
            row.try_get::<chrono::DateTime<chrono::Utc>, _>("ts")
                .unwrap_or_else(|_| chrono::Utc::now()),
            row.try_get::<uuid::Uuid, _>("id")
                .unwrap_or_else(|_| uuid::Uuid::nil()),
        )
    });
    Ok((written, last))
}

/// 事件 id：与实时落账同一份拼法——同一笔调用在两条路上写出同一个主键，
/// 事务里写过的那一笔不会被回填再写一遍（`cog_core::llm_call_event_id`）。
fn event_id_for(call_id: &str) -> String {
    cog_core::llm_call_event_id(call_id)
}

/// 回填的进度水位：一行一个写者，记「这一页已经提交到哪儿」。
///
/// 水位必须跟着那一页的事件**在同一个事务里提交**：先提交事件再记水位，崩在中间就是
/// 「说跑到了、其实没写」；反过来则是「写了、下次重写一遍」。两件事同生同灭，只是幂等
/// 之外多一条便宜的路——启动时不用把 56 万行重扫一遍（2026-11-29 现网实测：一次重扫
/// 31 分钟，这 31 分钟网关不 Ready）。
pub const PROGRESS_DDL: &str = "\
CREATE TABLE IF NOT EXISTS usage_backfill_progress (\
    writer text PRIMARY KEY, \
    last_ts timestamptz NOT NULL, \
    last_id uuid NOT NULL, \
    updated_at timestamptz NOT NULL DEFAULT now())";

/// 这一行有没有它的事件：两条路写的事件幂等键都是 `row:<行 id>`。
const SEED_FRONTIER: &str = "\
SELECT r.ts, r.id FROM gateway_llm_usage r \
 WHERE NOT EXISTS (SELECT 1 FROM cogneva_event e \
                    WHERE e.idempotency_key = 'row:' || r.id::text) \
 ORDER BY r.ts, r.id LIMIT 1";

/// 水位从哪里续上：**不是**「最晚一条有事件的行」，那会跳过中断留下的空洞；
/// 是「第一条还没有事件的行」的前一行——它之前每一行都写过。
const SEED_PREDECESSOR: &str = "\
SELECT ts, id FROM gateway_llm_usage \
 WHERE ($1::timestamptz IS NULL OR (ts, id) < ($1, $2)) \
 ORDER BY ts DESC, id DESC LIMIT 1";

/// 建进度表：入口调一次，直接调 [`backfill_page`] 的测试也要先建（水位与事件同一次提交，
/// 表不在时那一页就不该写上去）。
pub async fn ensure_progress_table(pool: &PgPool) -> SFResult<()> {
    sqlx::query(PROGRESS_DDL)
        .execute(pool)
        .await
        .map_err(|e| SFError::Database(format!("backfill progress table: {e}")))?;
    Ok(())
}

/// 从头装水位：已经跑完的历史一页都不用重写。
///
/// 没有水位行时（首次部署这份代码、或水位表被清掉）才走这里；之后每次启动只读一行。
async fn seed_cursor(
    pool: &PgPool,
    writer: &str,
) -> SFResult<Option<(chrono::DateTime<chrono::Utc>, uuid::Uuid)>> {
    // 先问一个便宜的问题：是不是每一行都已经有它的事件。转完的历史满足
    // 「联结上**不同的行**数 == 行数」——一次哈希联结加去重。反连接那条路（逐行找
    // 第一条没有事件的行）在 56 万行上十分钟都出不来，只看「确实中断过」才走。
    //
    // 不能只数 `idempotency_key LIKE 'row:%'` 的事件条数：停写之后实时落账也写
    // 这种键，指向的行却从没写进行表（现网 564,107 条事件对 564,089 行），永远
    // 对不上。也不能数内联结出的行数：同一行被两个写者各写过一条事件时
    // （2026-11-29 现网还留 16 对），计数比行数多 16，又把启动推回慢路。
    // 半联结 `EXISTS` 只数「有事件的行」，现网实测 3.4 秒。
    let counts = sqlx::query(
        "SELECT (SELECT count(*) FROM gateway_llm_usage) AS rows, \
                (SELECT count(*) FROM gateway_llm_usage r \
                  WHERE EXISTS (SELECT 1 FROM cogneva_event e \
                                 WHERE e.idempotency_key = 'row:' || r.id::text)) AS converted",
    )
    .fetch_one(pool)
    .await
    .map_err(|e| SFError::Database(format!("backfill coverage: {e}")))?;
    let rows = counts
        .try_get::<i64, _>("rows")
        .map_err(|e| SFError::Database(e.to_string()))?;
    let converted = counts
        .try_get::<i64, _>("converted")
        .map_err(|e| SFError::Database(e.to_string()))?;
    if rows == converted {
        if rows == 0 {
            return Ok(None);
        }
        let seed =
            sqlx::query("SELECT ts, id FROM gateway_llm_usage ORDER BY ts DESC, id DESC LIMIT 1")
                .fetch_one(pool)
                .await
                .map_err(|e| SFError::Database(format!("backfill seed: {e}")))?;
        let ts = seed
            .try_get::<chrono::DateTime<chrono::Utc>, _>("ts")
            .map_err(|e| SFError::Database(e.to_string()))?;
        let id = seed
            .try_get::<uuid::Uuid, _>("id")
            .map_err(|e| SFError::Database(e.to_string()))?;
        sqlx::query(
            "INSERT INTO usage_backfill_progress (writer, last_ts, last_id) VALUES ($1, $2, $3) \
             ON CONFLICT (writer) DO NOTHING",
        )
        .bind(writer)
        .bind(ts)
        .bind(id)
        .execute(pool)
        .await
        .map_err(|e| SFError::Database(format!("backfill seed write: {e}")))?;
        return Ok(Some((ts, id)));
    }
    // 有条数差：确实有行没有事件，走精确的反连接找第一条。
    let row = sqlx::query(SEED_FRONTIER)
        .fetch_optional(pool)
        .await
        .map_err(|e| SFError::Database(format!("backfill frontier: {e}")))?;
    let frontier = row
        .map(|row| {
            Ok::<_, sqlx::Error>((
                row.try_get::<chrono::DateTime<chrono::Utc>, _>("ts")?,
                row.try_get::<uuid::Uuid, _>("id")?,
            ))
        })
        .transpose()
        .map_err(|e| SFError::Database(e.to_string()))?;
    let seed = sqlx::query(SEED_PREDECESSOR)
        .bind(frontier.map(|(ts, _)| ts))
        .bind(frontier.map(|(_, id)| id))
        .fetch_optional(pool)
        .await
        .map_err(|e| SFError::Database(format!("backfill seed: {e}")))?
        .map(|row| {
            Ok::<_, sqlx::Error>((
                row.try_get::<chrono::DateTime<chrono::Utc>, _>("ts")?,
                row.try_get::<uuid::Uuid, _>("id")?,
            ))
        })
        .transpose()
        .map_err(|e| SFError::Database(e.to_string()))?;
    let Some((ts, id)) = seed else {
        return Ok(None);
    };
    sqlx::query(
        "INSERT INTO usage_backfill_progress (writer, last_ts, last_id) VALUES ($1, $2, $3) \
         ON CONFLICT (writer) DO NOTHING",
    )
    .bind(writer)
    .bind(ts)
    .bind(id)
    .execute(pool)
    .await
    .map_err(|e| SFError::Database(format!("backfill seed write: {e}")))?;
    Ok(Some((ts, id)))
}

/// 一直翻到没有新行为止。返回一共写了多少条。
///
/// 游标有两处来：进度表里那一行（上次跑到哪儿），没有时由 [`seed_cursor`] 从
/// 「第一条还没写出事件的行」现算——不点头工程里手填一个位置。
pub async fn backfill_all(pool: &PgPool, writer: &str) -> SFResult<usize> {
    ensure_progress_table(pool).await?;
    let stored =
        sqlx::query("SELECT last_ts, last_id FROM usage_backfill_progress WHERE writer = $1")
            .bind(writer)
            .fetch_optional(pool)
            .await
            .map_err(|e| SFError::Database(format!("backfill cursor: {e}")))?
            .map(|row| {
                Ok::<_, sqlx::Error>((
                    row.try_get::<chrono::DateTime<chrono::Utc>, _>("last_ts")?,
                    row.try_get::<uuid::Uuid, _>("last_id")?,
                ))
            })
            .transpose()
            .map_err(|e| SFError::Database(e.to_string()))?;
    let mut cursor = match stored {
        Some(position) => Some(position),
        None => seed_cursor(pool, writer).await?,
    };
    let mut total = 0usize;
    loop {
        let (written, last) = backfill_page(pool, writer, cursor, BATCH).await?;
        total += written;
        match last {
            Some(position) if written > 0 => cursor = Some(position),
            _ => break,
        }
    }
    Ok(total)
}

#[cfg(test)]
mod tests {
    /// 一页一条事务：逐行各开一次连接与提交的那一版，2026-11-28 现网实测约 3 条/秒，
    /// 564k 行的回填要几十小时；安全网关的启动探针在 5 分钟后杀掉进程重来，回填因此
    /// 永远追不上。这条判据读源码本身：写入口必须在一个事务里，且不再为每一行造一个
    /// `EventLogStore`。
    #[test]
    fn a_backfill_page_writes_in_one_transaction() {
        let source = include_str!("usage_backfill.rs");
        let page = source
            .split("pub async fn backfill_page")
            .nth(1)
            .and_then(|rest| rest.split("fn event_id_for").next())
            .expect("回填页的写入口搬走了：这条判据要跟着它");
        assert!(
            page.contains("Acquire::begin"),
            "回填页没有开事务：逐行各开一次连接会把回填拖到几十小时"
        );
        assert!(
            page.contains("tx.commit()"),
            "回填页没有在页末提交一次：事务要么不提交，要么每行都提交"
        );
        assert!(
            !page.contains("EventLogStore::new"),
            "回填页又为每一行造了一个 EventLogStore：那正是逐行提交的那一版"
        );
        // 一个事务还不够：事务里逐行往返的那一版实测仍要四小时。一页必须是一条语句。
        assert!(
            page.contains("append_batch_on"),
            "回填页没有走批量写口：事务里逐行往返，564k 行仍要跑几个小时"
        );
        // 同一笔调用在两条路上必须写出同一个主键：各按各的拼法派生 id 时，
        // 事务里写过的那一笔会被回填再写一遍（2026-11-29 现网 parity 多 15 条）。
        assert!(
            page.contains("cog_core::llm_call_event_id"),
            "回填的事件 id 不是实时落账那一份拼法：同一笔调用会在流上出现两次"
        );
        assert!(
            !page.contains("event_log::append_on("),
            "回填页又逐行调用 append_on：每行一次往返，一页 500 行仍是 1.2 秒以上"
        );
        // 提交本身是第三段价：现网一页的 COMMIT 要 1.8 秒（含 fsync）。回填幂等，
        // 关掉这一页的同步落盘换的是「崩了重跑这一页」。
        assert!(
            page.contains("synchronous_commit = off"),
            "回填页又等每一次提交落盘：现网实测 COMMIT 1.8 秒，几十万个提交就是几小时"
        );
    }

    /// 启动不再重扫历史：进度与事件同一次提交，入口从进度表读游标。
    ///
    /// 2026-11-29 现网实测：回填挂在网关启动路径上，重扫 56 万行要 31 分钟——每个
    /// Pod 每次起床都拿这 31 分钟换 Ready。没有这条，把水位删掉、把 `None` 放回
    /// `backfill_all`，测试树不会红，现网又要掉 31 分钟。
    #[test]
    fn a_restart_resumes_from_the_recorded_watermark() {
        let source = include_str!("usage_backfill.rs");
        let page = source
            .split("pub async fn backfill_page")
            .nth(1)
            .and_then(|rest| rest.split("fn event_id_for").next())
            .expect("回填页的写入口搬走了：这条判据要跟着它");
        let (before_commit, _) = page
            .split("tx.commit()")
            .next()
            .map(|head| (head, ()))
            .expect("回填页要在页末提交");
        assert!(
            before_commit.contains("usage_backfill_progress"),
            "水位没有在事件那一页的同一个事务里写：先提交事件再记水位，崩在中间就是「说跑到了、其实没写」"
        );
        // 入口到文件末尾（它后面只有用例模块）。不按「测试边界」切：那一步只许在
        // `cogneva/tests/common/rust_production.rs` 里算一次，别处再算一遍是
        // `the_production_cut_is_defined_once_and_used_everywhere` 点名的那一族。
        let entry = source
            .split("pub async fn backfill_all")
            .nth(1)
            .expect("回填入口搬走了：这条判据要跟着它");
        assert!(
            entry.contains("SELECT last_ts, last_id FROM usage_backfill_progress"),
            "入口没有读进度表：每次启动都从第一页重扫，网关要拿整段历史换一个 Ready"
        );
        assert!(
            entry.contains("seed_cursor"),
            "没有水位行时入口没有现算种子：手填或重扫都不是「由读数导出」"
        );
        // 种子的常见情形（全转完了）必须走两个计数，不许直接上反连接：2026-11-29
        // 现网实测，反连接在 56 万行上跑了两分钟还没出结果，而它就挂在启动路径上。
        let seed = source
            .split("async fn seed_cursor")
            .nth(1)
            .and_then(|rest| rest.split("pub async fn backfill_all").next())
            .expect("种子函数搬走了：这条判据要跟着它");
        assert!(
            seed.contains("converted") && seed.contains("count(*)"),
            "种子没有先问「每一行是不是都有事件」：反连接会挂在启动路径上几分钟"
        );
        assert!(
            seed.contains("SEED_FRONTIER"),
            "有条数差时的精确反连接不见了：中断留下的空洞会被整段跳过"
        );
    }
}
