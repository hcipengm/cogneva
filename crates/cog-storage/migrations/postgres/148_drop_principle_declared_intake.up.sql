-- The principle ledger's intake queue is gone: the signed bundle is the only
-- source, and the loader writes its rows straight into `principle_ledger`.
-- Keeping the queue would be a second place a declaration can be, and a row
-- that only ever existed in the queue is indistinguishable from one nobody
-- sent. The account already holds every row the queue held (the last fold
-- wrote them), so dropping it loses no declaration.
DROP TABLE IF EXISTS principle_ledger_declared;
