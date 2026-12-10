-- The live table carries this column and no migration creates the table: it is
-- a legacy table that predates the migration chain, kept in the database for
-- its rows. A backup exports every column the live table has, and a restore
-- refuses a package whose columns the target schema lacks -- silently dropping
-- one would make the package read as fully restored while a field is gone.
--
-- The ALTER is conditional because a database built from the migrations alone
-- (a test scratch, a drill) has no such table; there the statement is a no-op
-- rather than a failed migration. IF NOT EXISTS covers the live databases that
-- already carry the column.
DO $$
BEGIN
  IF to_regclass('public.gateway_llm_exchange') IS NOT NULL THEN
    ALTER TABLE public.gateway_llm_exchange ADD COLUMN IF NOT EXISTS truncated text;
  END IF;
END $$;
