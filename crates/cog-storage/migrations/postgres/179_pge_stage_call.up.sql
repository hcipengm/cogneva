-- PGE 阶段表只留索引：解析后的产物不再是正本，正本是 llm_call。旧表存的是
-- 解析结果副本，可直接丢弃。
DROP TABLE IF EXISTS pge_stage_product;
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
);
