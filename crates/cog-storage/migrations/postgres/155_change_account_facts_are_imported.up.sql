-- 账面上有些格子流上没有对应事实：2,111 条 parent_observation 来自只改表、不落事实的
-- 回填写入；89 条 delivered_rev 写于投递事实接上之前；1,221 条 pending 行从未进过流。
-- 表说得出这些读数、流重建不出来——下一次重折会把它们抹成 NULL。这里把账已经记下的
-- 读数补成事实：补的是历史读数，不是新判断，事实的时点取行自己的 measured_at。
--
-- 幂等：身份槽按 (writer, idempotency_key) 唯一，event_id 由身份与格子内容派生，重跑
-- 一遍不会写出第二条。只在「最后一条事实与这一行对不上」时补，对了就不动。
WITH judged AS (
    SELECT e.change_kind_text AS kind,
           COALESCE(e.change_scope_text, e.attributes::jsonb ->> 'scope') AS scope,
           COALESCE(e.change_literal_text, '') AS literal,
           e.seq,
           e.attributes::jsonb AS p
      FROM cogneva_event e
     WHERE e.kind = 'change_judged'
),
latest AS (
    SELECT DISTINCT ON (kind, scope, literal) kind, scope, literal, p
      FROM judged
     ORDER BY kind, scope, literal, seq DESC
),
missing AS (
    SELECT t.kind, t.scope, t.literal, t.state, t.measured_rev, t.retire_reason,
           t.unsettled_reason, t.parent_observation, t.measured_at,
           'judged-' || UPPER(SUBSTR(MD5(CONCAT_WS('|', t.kind, t.scope, t.literal,
                COALESCE(t.state, ''), COALESCE(t.measured_rev, ''),
                COALESCE(t.retire_reason, ''), COALESCE(t.unsettled_reason, ''),
                COALESCE(t.parent_observation, ''))), 1, 26)) AS slot
      FROM change_ledger t
      LEFT JOIN latest l
             ON l.kind = t.kind AND l.scope = t.scope AND l.literal = t.literal
     WHERE l.kind IS NULL
        OR l.p ->> 'state' IS DISTINCT FROM t.state
        OR NULLIF(l.p ->> 'measured_rev', '') IS DISTINCT FROM t.measured_rev
        OR NULLIF(l.p ->> 'retire_reason', '') IS DISTINCT FROM t.retire_reason
        OR NULLIF(l.p ->> 'unsettled_reason', '') IS DISTINCT FROM t.unsettled_reason
        OR NULLIF(l.p ->> 'parent_observation', '') IS DISTINCT FROM t.parent_observation
),
slots AS (
    INSERT INTO cogneva_event_identity (event_id, writer, idempotency_key, at)
    SELECT m.slot, 'change-ledger-backfill',
           'account:' || m.kind || '|' || m.scope || '|' || m.literal,
           COALESCE(m.measured_at, now())
      FROM missing m
    ON CONFLICT DO NOTHING
    RETURNING event_id
)
INSERT INTO cogneva_event
    (event_id, at, kind, step, payload_version, agent_id, idempotency_key, writer, attributes)
SELECT m.slot, COALESCE(m.measured_at, now()), 'change_judged', 'judged', 1,
       'change-ledger-backfill',
       'account:' || m.kind || '|' || m.scope || '|' || m.literal,
       'change-ledger-backfill',
       jsonb_build_object(
           'kind', m.kind,
           'change_scope', m.scope,
           'literal', m.literal,
           'state', m.state,
           'measured_rev', m.measured_rev,
           'retire_reason', m.retire_reason,
           'unsettled_reason', m.unsettled_reason,
           'parent_observation', m.parent_observation)::text
  FROM missing m
  JOIN slots s ON s.event_id = m.slot;

-- 投递是另一类事实：`change_delivered` 的载荷只带 rev。账上有 delivered_rev 而流里
-- 没有这一类事实的行，补一条——折叠从这一刻起把它读回来，重折不会再抹掉它。
WITH missing AS (
    SELECT t.kind, t.scope, t.literal, t.delivered_rev,
           'deliv-' || UPPER(SUBSTR(MD5(CONCAT_WS('|', t.kind, t.scope, t.literal,
                t.delivered_rev)), 1, 26)) AS slot
      FROM change_ledger t
     WHERE t.delivered_rev IS NOT NULL
       AND NOT EXISTS (
           SELECT 1
             FROM cogneva_event e
            WHERE e.kind = 'change_delivered'
              AND e.change_kind_text = t.kind
              AND COALESCE(e.change_scope_text, e.attributes::jsonb ->> 'scope') = t.scope
              AND COALESCE(e.change_literal_text, '') = t.literal)
),
slots AS (
    INSERT INTO cogneva_event_identity (event_id, writer, idempotency_key, at)
    SELECT m.slot, 'change-ledger-backfill',
           'delivery:' || m.kind || '|' || m.scope || '|' || m.literal,
           now()
      FROM missing m
    ON CONFLICT DO NOTHING
    RETURNING event_id
)
INSERT INTO cogneva_event
    (event_id, at, kind, step, payload_version, agent_id, idempotency_key, writer, attributes)
SELECT m.slot, now(), 'change_delivered', 'delivered', 1, 'change-ledger-backfill',
       'delivery:' || m.kind || '|' || m.scope || '|' || m.literal,
       'change-ledger-backfill',
       jsonb_build_object(
           'kind', m.kind,
           'change_scope', m.scope,
           'literal', m.literal,
           'rev', m.delivered_rev)::text
  FROM missing m
  JOIN slots s ON s.event_id = m.slot;
