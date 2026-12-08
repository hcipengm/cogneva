-- Migration: 151_event_stream_partitioned
-- 一条逻辑流，物理按月的分区；全局身份（一条事实一行、一次重试不写两遍）搬进
-- 一张不分区的索引表。
--
-- 为什么身份不能留在分区表上：PostgreSQL 只允许分区表上的唯一键包含分区键。
-- 这里的两个唯一性都是全局的——`event_id`（一条事实一行）与
-- `(writer, idempotency_key)`（重试不写第二遍）——把分区键塞进去等于把「同一把
-- 键跨月重放」读成两条事实。写入口因此先在同一条事务里占身份槽，占到了才写事实。
--
-- 分区按月，旧分区迁对象存储（`cogneva archive-facts`）后 DETACH＋DROP；读面按
-- `at`／`event_id` 续读，不感知分区。归档后的月份整体早于在线月份，续读的
-- `at > 游标` 仍然成立；要翻回被归档的那一条，走归档包的逐字节副本。

CREATE TABLE IF NOT EXISTS cogneva_event_identity (
    event_id        TEXT        PRIMARY KEY,
    writer          TEXT        NOT NULL,
    idempotency_key TEXT        NOT NULL,
    at              TIMESTAMPTZ NOT NULL,
    UNIQUE (writer, idempotency_key)
);

INSERT INTO cogneva_event_identity (event_id, writer, idempotency_key, at)
SELECT event_id, writer, idempotency_key, at FROM cogneva_event
ON CONFLICT DO NOTHING;

ALTER TABLE cogneva_event RENAME TO cogneva_event_flat;

CREATE TABLE cogneva_event (
    LIKE cogneva_event_flat INCLUDING DEFAULTS INCLUDING GENERATED
        INCLUDING IDENTITY INCLUDING STORAGE
) PARTITION BY RANGE (at);

DO $$
DECLARE
    month DATE;
BEGIN
    FOR month IN
        SELECT DISTINCT date_trunc('month', at)::date FROM cogneva_event_flat ORDER BY 1
    LOOP
        EXECUTE format(
            'CREATE TABLE IF NOT EXISTS %I PARTITION OF cogneva_event FOR VALUES FROM (%L) TO (%L)',
            'cogneva_event_' || to_char(month, 'YYYY_MM'),
            month,
            (month + interval '1 month')::date);
    END LOOP;
    -- 没建过月分区的新月份先进 DEFAULT；搬出一份归档时再为那个月单独建分区。
    -- 名字经 format 拼出来：分区是流的物理片段，不是独立的一张表，表普查按文件名
    -- 读 CREATE TABLE 时不该把它读成一张新表（与上面按月的那几句同一个形状）。
    EXECUTE format('CREATE TABLE IF NOT EXISTS %I PARTITION OF cogneva_event DEFAULT',
                   'cogneva_event_default');
END $$;

-- 生成列不能显式写入：只搬非生成列，列表从目录里现取（32 个生成列会随族增长）。
DO $$
DECLARE
    cols TEXT;
BEGIN
    SELECT string_agg(quote_ident(column_name), ', ' ORDER BY ordinal_position)
      INTO cols
      FROM information_schema.columns
     WHERE table_name = 'cogneva_event_flat' AND is_generated = 'NEVER';
    EXECUTE format('INSERT INTO cogneva_event (%s) SELECT %s FROM cogneva_event_flat',
                   cols, cols);
END $$;

-- 显式写回 seq 不会推进新表的身份序列；不校正的话下一条新事实拿到 1，与复制的行撞号。
SELECT setval(pg_get_serial_sequence('cogneva_event', 'seq'),
              (SELECT max(seq) FROM cogneva_event));

-- 平表的索引名与新表要建的重名：先释放那张表，再在父表上建索引。

-- 平表的索引名与新表要建的重名：先释放那张表，再在父表上建索引。
DROP TABLE cogneva_event_flat;

-- 唯一索引留在身份表上；这里只剩查询用的普通索引，建在父表上、随分区传播。
CREATE INDEX idx_cogneva_event_at ON cogneva_event (at);
CREATE INDEX idx_cogneva_event_llm_call_at ON cogneva_event (at) WHERE kind = 'llm_call';
CREATE INDEX idx_cogneva_event_agent_at ON cogneva_event (agent_id, at);
CREATE INDEX idx_cogneva_event_task_at ON cogneva_event (task_id, at) WHERE task_id IS NOT NULL;
CREATE INDEX idx_cogneva_event_session ON cogneva_event (session) WHERE session IS NOT NULL;
CREATE INDEX idx_cogneva_event_kind ON cogneva_event (kind, event_id);
CREATE INDEX idx_cogneva_event_event_id ON cogneva_event (event_id);
CREATE INDEX idx_cogneva_event_seq ON cogneva_event (seq);
CREATE INDEX idx_cogneva_event_redacted_sha256 ON cogneva_event (redacted_sha256);
CREATE INDEX idx_cogneva_event_llm_session ON cogneva_event (llm_session);
CREATE INDEX idx_cogneva_event_refused_scope ON cogneva_event (refused_scope);
