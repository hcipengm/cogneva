-- The host's principle push client is gone (N106): declarations ride the
-- signed bundle and refusals are read from the host's own spool, so the
-- producer no longer delivers anything and its "last successful delivery"
-- row would only ever say "never". The table was created by the
-- observability store on first start, not by a migration; dropping it here
-- retires the rows a running database already holds.
DROP TABLE IF EXISTS principle_producer_pushes;
