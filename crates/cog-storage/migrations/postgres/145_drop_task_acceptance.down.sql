-- 回滚长回一列空数组：原来的验收条目已经并进 terminal，回滚不把它们拆回去。
ALTER TABLE task_defined
    ADD COLUMN IF NOT EXISTS acceptance TEXT[] NOT NULL DEFAULT '{}';
