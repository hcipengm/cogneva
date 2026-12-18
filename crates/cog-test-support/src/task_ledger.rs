//! 任务事实的测试清理。
//!
//! 归档与业务路径不许删事实；用例需要把上一轮种下的任务收掉，否则共享库上的
//! 读数会随邻居跑没跑过而变。任务现在是事件流上的事实，所以清理从这里删掉
//! 本用例写下的任务事件及其身份槽（身份槽同删，后续用例重放同一个 event_id 才
//! 不会撞上「已占用」）。

use sqlx::PgPool;

/// 删除一批事件并释放它们的身份槽。
async fn delete_events(
    pool: &PgPool,
    where_sql: &str,
    bind: Option<&str>,
) -> Result<(), sqlx::Error> {
    let sql = format!(
        "WITH gone AS (DELETE FROM cogneva_event WHERE {where_sql} RETURNING event_id) \
         DELETE FROM cogneva_event_identity WHERE event_id IN (SELECT event_id FROM gone)"
    );
    let mut query = sqlx::query(&sql);
    if let Some(value) = bind {
        query = query.bind(value);
    }
    query.execute(pool).await?;
    Ok(())
}

/// 任务这一族全部 kind（含旧拼写）。
const TASK_KINDS_SQL: &str = "'task_defined','task_transition','task',\
    'task.defined','task.transitioned','task.attempted','task.leased','task.terminal_revised'";

async fn clear_cache(
    pool: &PgPool,
    where_sql: &str,
    bind: Option<&str>,
) -> Result<(), sqlx::Error> {
    let exists: bool = sqlx::query_scalar("SELECT to_regclass('task_ledger_cache') IS NOT NULL")
        .fetch_one(pool)
        .await?;
    if !exists {
        return Ok(());
    }
    let sql = format!("DELETE FROM task_ledger_cache WHERE {where_sql}");
    let mut query = sqlx::query(&sql);
    if let Some(value) = bind {
        query = query.bind(value);
    }
    query.execute(pool).await?;
    Ok(())
}

/// 清掉整个任务账本（所有任务事件）。
pub async fn clear_task_ledger(pool: &PgPool) -> Result<(), sqlx::Error> {
    delete_events(pool, &format!("kind IN ({TASK_KINDS_SQL})"), None).await?;
    clear_cache(pool, "TRUE", None).await
}

/// 清掉一件任务在事件流上的全部任务事实。
pub async fn purge_task(pool: &PgPool, task_id: &str) -> Result<(), sqlx::Error> {
    delete_events(
        pool,
        &format!("task_id = $1 AND kind IN ({TASK_KINDS_SQL})"),
        Some(task_id),
    )
    .await?;
    clear_cache(pool, "task_id = $1", Some(task_id)).await
}

/// 清掉一个工作区的任务事实。
pub async fn clear_task_ledger_for(pool: &PgPool, workspace: &str) -> Result<(), sqlx::Error> {
    delete_events(
        pool,
        &format!(
            "kind IN ({TASK_KINDS_SQL}) AND task_id IN \
             (SELECT task_id FROM task_definition_read WHERE workspace_id = $1)"
        ),
        Some(workspace),
    )
    .await?;
    clear_cache(pool, "workspace_id = $1", Some(workspace)).await
}
