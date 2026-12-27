// census-keep: shapes=file-destroys — 删除的是本次新建且尚未被阶段索引引用的大对象正文（索引写失败时的回退清理），不是已有事实；由索引尚未引用它兜住
//! PostgreSQL-backed stage index for the PGE pipeline.
//!
//! Rows are only a pointer: a stage position `(task_id, generation,
//! repair_iteration, stage)` with its request digest names the `call_id` of the
//! single canonical `llm_call` fact whose response produced that stage's output.
//! No parsed product is stored here — outputs are recomputed from the call's
//! response on demand, so the original and the parse cannot drift apart.
//!
//! The same key is written again when a pipeline re-enters a generation; the
//! upsert keeps one row per stage. Reads return every stage of a generation,
//! ordered by repair iteration and then stage rank.

use async_trait::async_trait;
use sqlx::{PgPool, Row};

use cog_core::{PgeStage, PgeStageCall, PgeStageStore, SFError, SFResult};

/// This store's schema, and the one a restore replays.
pub const DDL: &str = r#"
CREATE TABLE IF NOT EXISTS pge_stage_call (
    task_id TEXT NOT NULL,
    generation INTEGER NOT NULL,
    repair_iteration INTEGER NOT NULL,
    stage TEXT NOT NULL,
    stage_rank SMALLINT NOT NULL,
    request_sha256 TEXT NOT NULL,
    change_identity TEXT,
    call_id TEXT NOT NULL,
    output_oid BIGINT,
    output_sha256 TEXT,
    output_bytes BIGINT,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT NOW(),
    PRIMARY KEY (task_id, generation, repair_iteration, stage)
)"#;

const RECORD_SQL: &str = "\
INSERT INTO pge_stage_call \
    (task_id, generation, repair_iteration, stage, stage_rank, request_sha256, change_identity, call_id, \
     output_oid, output_sha256, output_bytes) \
VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
ON CONFLICT (task_id, generation, repair_iteration, stage) DO UPDATE \
    SET stage_rank = EXCLUDED.stage_rank, \
        request_sha256 = EXCLUDED.request_sha256, \
        change_identity = EXCLUDED.change_identity, \
        call_id = EXCLUDED.call_id, \
        output_oid = EXCLUDED.output_oid, \
        output_sha256 = EXCLUDED.output_sha256, \
        output_bytes = EXCLUDED.output_bytes, \
        recorded_at = NOW()";

const GENERATION_SQL: &str = "\
SELECT task_id, generation, repair_iteration, stage, request_sha256, change_identity, call_id, \
       output_oid, output_sha256, output_bytes \
FROM pge_stage_call \
WHERE task_id = $1 AND generation = $2 \
ORDER BY repair_iteration, stage_rank";

#[derive(Clone)]
pub struct PostgresPgeStageStore {
    pool: PgPool,
}

impl PostgresPgeStageStore {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn init_schema(&self) -> SFResult<()> {
        crate::schema_ddl::apply(&self.pool, DDL).await
    }
}

fn decode(row: &sqlx::postgres::PgRow) -> SFResult<PgeStageCall> {
    let stage_word: String = row
        .try_get("stage")
        .map_err(|e| SFError::Database(e.to_string()))?;
    let stage = PgeStage::parse(&stage_word).ok_or_else(|| {
        SFError::Database(format!(
            "pge stage call carries the stage `{stage_word}`, which this build cannot place"
        ))
    })?;
    let generation: i32 = row
        .try_get("generation")
        .map_err(|e| SFError::Database(e.to_string()))?;
    let repair_iteration: i32 = row
        .try_get("repair_iteration")
        .map_err(|e| SFError::Database(e.to_string()))?;
    Ok(PgeStageCall {
        task_id: row
            .try_get("task_id")
            .map_err(|e| SFError::Database(e.to_string()))?,
        generation: u32::try_from(generation).map_err(|_| {
            SFError::Database(format!(
                "pge stage call holds generation {generation}, out of range"
            ))
        })?,
        repair_iteration: u32::try_from(repair_iteration).map_err(|_| {
            SFError::Database(format!(
                "pge stage call holds repair iteration {repair_iteration}, out of range"
            ))
        })?,
        stage,
        request_sha256: row
            .try_get("request_sha256")
            .map_err(|e| SFError::Database(e.to_string()))?,
        change_identity: row
            .try_get::<Option<String>, _>("change_identity")
            .map_err(|e| SFError::Database(e.to_string()))?
            .map(|text| serde_json::from_str(&text).map_err(SFError::from))
            .transpose()?,
        call_id: row
            .try_get("call_id")
            .map_err(|e| SFError::Database(e.to_string()))?,
        output_oid: row
            .try_get::<Option<i64>, _>("output_oid")
            .map_err(|e| SFError::Database(e.to_string()))?
            .map(|v| v as u32),
        output_sha256: row
            .try_get("output_sha256")
            .map_err(|e| SFError::Database(e.to_string()))?,
        output_bytes: row
            .try_get::<Option<i64>, _>("output_bytes")
            .map_err(|e| SFError::Database(e.to_string()))?
            .map(|v| v.max(0) as u64),
    })
}

#[async_trait]
impl PgeStageStore for PostgresPgeStageStore {
    async fn record(&self, call: &PgeStageCall) -> SFResult<()> {
        let generation = i32::try_from(call.generation)
            .map_err(|_| SFError::Validation("pge stage: generation out of range".into()))?;
        let repair_iteration = i32::try_from(call.repair_iteration)
            .map_err(|_| SFError::Validation("pge stage: repair iteration out of range".into()))?;
        let change_identity = call
            .change_identity
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        sqlx::query(RECORD_SQL)
            .bind(&call.task_id)
            .bind(generation)
            .bind(repair_iteration)
            .bind(call.stage.as_str())
            .bind(call.stage.rank())
            .bind(&call.request_sha256)
            .bind(change_identity)
            .bind(&call.call_id)
            .bind(call.output_oid.map(|v| v as i64))
            .bind(call.output_sha256.as_deref())
            .bind(call.output_bytes.map(|v| v as i64))
            .execute(&self.pool)
            .await
            .map_err(|e| SFError::Database(e.to_string()))?;
        Ok(())
    }

    async fn record_output(&self, call: &PgeStageCall, output: &[u8]) -> SFResult<()> {
        let body_store = crate::postgres::body_store::PostgresBodyStore::new(self.pool.clone());
        let body = cog_core::store_body(&body_store, output).await?;
        let mut indexed = call.clone();
        indexed.output_oid = Some(body.oid);
        indexed.output_sha256 = Some(body.sha256);
        indexed.output_bytes = Some(body.bytes);
        if let Err(e) = self.record(&indexed).await {
            if let Err(cleanup) = crate::postgres::large_object::unlink(&self.pool, body.oid).await
            {
                tracing::warn!(error = %cleanup, oid = body.oid, "could not clean up stage output body after index failure");
            }
            return Err(e);
        }
        Ok(())
    }

    async fn output(&self, call: &PgeStageCall) -> SFResult<Option<Vec<u8>>> {
        let Some(oid) = call.output_oid else {
            return Ok(None);
        };
        Ok(Some(
            crate::postgres::large_object::read_all(&self.pool, oid).await?,
        ))
    }

    async fn generation(&self, task_id: &str, generation: u32) -> SFResult<Vec<PgeStageCall>> {
        let generation = i32::try_from(generation)
            .map_err(|_| SFError::Validation("pge stage: generation out of range".into()))?;
        let rows = sqlx::query(GENERATION_SQL)
            .bind(task_id)
            .bind(generation)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| SFError::Database(e.to_string()))?;
        rows.iter().map(decode).collect()
    }
}
