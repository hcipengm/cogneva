-- The task row's number is a declaration, not a deadline.
--
-- The column was called `timeout_seconds`, and in this tree "timeout" means the
-- point at which something is killed: `run_command` still has one, the SSE
-- reader still has one. The task row's number is not that -- reclaim reads the
-- holder's lease and the measured inter-step window, and this number is only
-- what a reader sizes its own patience from. A schema reader who greps for
-- "timeout" finds a knife the platform removed, so the column is named for what
-- the number is.
--
-- Both renames are conditional: a table can already carry the new name. The
-- state backend's DDL is written in today's shape, and the live suites build
-- their tables with it before the migrator runs over the same database -- an
-- unconditional rename then fails on `column "timeout_seconds" does not exist`
-- and takes every suite that replays the migrations down with it (2026-11-29:
-- six CI live jobs red for a reason none of them was asking about). A rename
-- that finds no old name has nothing left to do.
DO $declared_duration$
BEGIN
    IF to_regclass('tasks') IS NOT NULL
       AND EXISTS (
           SELECT 1 FROM pg_attribute
            WHERE attrelid = to_regclass('tasks')::oid
              AND attname = 'timeout_seconds' AND NOT attisdropped
       ) THEN
        ALTER TABLE tasks RENAME COLUMN timeout_seconds TO declared_duration_seconds;
    END IF;
    IF to_regclass('task_defined') IS NOT NULL
       AND EXISTS (
           SELECT 1 FROM pg_attribute
            WHERE attrelid = to_regclass('task_defined')::oid
              AND attname = 'timeout_seconds' AND NOT attisdropped
       ) THEN
        ALTER TABLE task_defined RENAME COLUMN timeout_seconds TO declared_duration_seconds;
    END IF;
END
$declared_duration$;
