-- 2026-11-28…12-02 写下的 `change_judged` 把身份的第二格放在 `scope` 里；改名成
-- `change_scope` 时没有抬 `payload_version`，生成列只读新拼写。实测 78,831 条事实
-- 因此折出中间格为空的身份：账面 7,658 行，折出来 12,312 条，一条也对不上。
--
-- 事件只追加（归档按逐字节副本），所以不改历史字节，只让这一代拼写在读的那一处被
-- 认出来。全表只有这一处解码：其余读者都读生成列。
--
-- 旧臂的到期信号是 `cogneva change-ledger-parity` 印的 `legacy_scope_facts`：旧拼写
-- 所在的月份（2026-11、2026-12）整月归档、DETACH 之后它归零，那时删掉 COALESCE 的
-- 第二臂，不留一个永远不会再命中的分支。
ALTER TABLE cogneva_event DROP COLUMN IF EXISTS change_scope_text;
ALTER TABLE cogneva_event
    ADD COLUMN change_scope_text TEXT
        GENERATED ALWAYS AS (
            COALESCE(NULLIF(attributes::jsonb ->> 'change_scope', ''),
                     NULLIF(attributes::jsonb ->> 'scope', ''))
        ) STORED;

-- 兼容臂自己的读数：哪几条事实的第二格是从旧拼写读来的。读一条计数要按载荷里的键
-- 筛行，而筛行就得有列（与 `change_scope_text` 同一个理由），所以这一格也走生成列。
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS legacy_scope_used BOOLEAN
        GENERATED ALWAYS AS (
            (attributes::jsonb ? 'scope') AND NOT (attributes::jsonb ? 'change_scope')
        ) STORED;

-- `task_rev` 自 143 起把任何载荷里的 `rev` 直接 cast 成 BIGINT；`change_delivered` 的
-- `rev` 是提交 sha，于是这一类事实一条都写不进去——写口在，插不进去（0 条即由此）。
-- 事务类事件的 `rev` 才是序号，所以只认全数字的那一版。
ALTER TABLE cogneva_event DROP COLUMN IF EXISTS task_rev;
ALTER TABLE cogneva_event
    ADD COLUMN task_rev BIGINT
        GENERATED ALWAYS AS (
            CASE WHEN (NULLIF(attributes, '')::jsonb ->> 'rev') ~ '^[0-9]+$'
                 THEN ((NULLIF(attributes, '')::jsonb ->> 'rev')::BIGINT)
            END
        ) STORED;

-- `llm_call` 的载荷一直带着 `task_id`，而 150 假设「进了信封就不用再抽」，把
-- `task_id_text` 删了。改名之前写下的调用行信封上那一格是空的，任务只留在载荷里：
-- 按信封列读，这些行会从「这一发是哪件活花的」里整批消失。读的人按 `COALESCE(信封, 载荷)`
-- 取，所以这一格回来，位置在生成列（筛行有索引，也不与载荷漂移）。
ALTER TABLE cogneva_event
    ADD COLUMN IF NOT EXISTS payload_task_id TEXT
        GENERATED ALWAYS AS (NULLIF(attributes::jsonb ->> 'task_id', '')) STORED;
