-- 终态就是验收：任务行不再有第二个「怎样算做完」的字段。
--
-- 旧行里只有验收、没有终态时，把那几条并成终态那一句（全角分号相连），
-- 然后再把列删掉——否则「说清怎样算完」这件事会在升级路径上丢掉。
UPDATE task_defined
   SET terminal = array_to_string(acceptance, E'\n')
 WHERE terminal = '' AND cardinality(acceptance) > 0;

ALTER TABLE task_defined DROP COLUMN IF EXISTS acceptance;
