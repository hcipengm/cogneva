-- The live table carries this column and no migration creates it: it was added
-- to a running database outside the chain. A backup exports every column the
-- live table has, and the restore refuses a package whose columns the migrated
-- schema lacks -- silently dropping one would make the package read as fully
-- restored while a field is gone. Record the column here so a schema built from
-- the migrations alone has the same shape as the database it restores into.
--
-- IF NOT EXISTS because every existing installation already has it.
ALTER TABLE gateway_llm_exchange ADD COLUMN IF NOT EXISTS truncated text;
