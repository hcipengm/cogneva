-- 旧版本的代理写体会在 `gateway_llm_exchange` 上记一格 `truncated`：那份行是包在
-- 恢复时要原样放回去的事实。迁移集里没有它的创造语句（它来自更早的一版 DDL，
-- 后来从发出去的那份里拿掉了），于是演练恢复出来的空库少了这一列，而包里带着它——
-- 2026-12-10 实测：「package for gateway_llm_exchange carries columns the current
-- schema no longer has: truncated」，演练因此判不出这个包能不能恢复。
--
-- 补回这一列而不是从线上删掉它：列里的值是事实（1128 行全部有值），而「迁移集
-- 是 schema 的正本」要求正本认得它。今天没有写者也没有读者；留着它是为了让任何
-- 一份带它的包都恢复得回来，删它要走「搬走核对再删」的那条路。
ALTER TABLE gateway_llm_exchange
    ADD COLUMN IF NOT EXISTS truncated BOOLEAN;
