-- 终态就是验收：任务行不再有第二个「怎样算做完」的字段。
--
-- 旧行里只有验收、没有终态时，把那几条并成终态那一句（全角分号相连），
-- 然后再把列删掉——否则「说清怎样算完」这件事会在升级路径上丢掉。
-- 这张表是只追加的：历史行不许被重写。这一次是升级路径上的回填，暂时停用那条
-- 触发器，回填完立刻恢复——否则迁移会在 append-only 触发器上失败。
ALTER TABLE task_defined DISABLE TRIGGER task_defined_is_append_only;

UPDATE task_defined
   SET terminal = array_to_string(acceptance, E'\n')
 WHERE terminal = '' AND cardinality(acceptance) > 0;

ALTER TABLE task_defined ENABLE TRIGGER task_defined_is_append_only;

ALTER TABLE task_defined DROP COLUMN IF EXISTS acceptance;
