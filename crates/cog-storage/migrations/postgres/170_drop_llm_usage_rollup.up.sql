-- N16 follow-up: the hourly usage rollup table is retired. Reads now aggregate
-- llm_call facts directly from the event stream; drop the convenience copy on
-- live databases that still carry it. Fresh installs never create it.
DROP TABLE IF EXISTS cog_llm_usage_rollup;
