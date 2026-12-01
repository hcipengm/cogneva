-- 一句话没有独立身份：它的键就是 `intent_received` 的 `event_id`。
--
-- 接手与派活两条事实把 `causation_id` 指回那条到达；旧的 `subject_id`／
-- `input.intent_id` 只是当时缺因果列时的替身。先补齐因果，再把替身列删掉。
UPDATE cogneva_event t
   SET causation_id = i.event_id
  FROM cogneva_event i
 WHERE t.causation_id IS NULL
   AND t.kind = 'intent_triaged'
   AND i.kind = 'intent_received'
   AND i.subject_id = t.subject_id;

UPDATE cogneva_event t
   SET causation_id = i.event_id
  FROM cogneva_event i
 WHERE t.causation_id IS NULL
   AND t.kind = 'task_defined'
   AND i.kind = 'intent_received'
   AND i.subject_id = (t.attributes::jsonb #>> '{task,input,intent_id}');

DROP INDEX IF EXISTS idx_task_defined_intent_id;
ALTER TABLE task_defined DROP COLUMN IF EXISTS intent_id;
