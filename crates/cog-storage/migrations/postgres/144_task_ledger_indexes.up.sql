-- 全新安装建出的账本与升级路径建出的账本必须逐条相同：启动 DDL 已经带着这两个
-- 索引，而迁移没给过它们，于是一次升级得到的表少两条索引（DDL 对照门 2026-11-29
-- 实测要点名的就是这两条）。索引只影响读的形状，`IF NOT EXISTS` 让老库补上、新库
-- 不重复建。
CREATE INDEX IF NOT EXISTS idx_task_defined_workspace_task_rev
    ON task_defined (workspace_id, task_id, rev DESC);
CREATE INDEX IF NOT EXISTS idx_task_transition_task_seq_state
    ON task_transition (task_id, seq DESC) INCLUDE (to_state);
