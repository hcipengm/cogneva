//! principle: feedback_a_switch_that_starts_empty_loses_the_past
//!
//! 把 `gateway_llm_usage` 已有的行回填成事件，读切换前必须先做完这一步。
//!
//! 不回填就切读，等于把切换之前的花销从读数里抹掉：行里有整整一个月的事实，流里只有
//! 切换那一刻之后的事件，而「这周花了多少」不区分这两段——它只会给出一个小得多的数。
//!
//! 幂等：事件 id 与幂等键都由**行 id** 派生，重跑写的是同一条。因此回填可以分批、
//! 可以中断、可以从头再来，都不需要记住上次跑到哪儿。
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

/// 一直翻到没有新行为止。返回一共写了多少条。
///
/// 这是回填的入口：它自己记住游标（就是上一页的最后一行），调用方不需要知道页的大小
/// 与翻页规则。中断时什么都没有丢——下一次从头跑，写过的行按行 id 幂等跳过。
pub async fn backfill_all(pool: &PgPool, writer: &str) -> SFResult<usize> {
    let mut cursor = None;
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
}
