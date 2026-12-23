-- Migration: 173_principles_scope_fields (down)
ALTER TABLE principle_ledger DROP COLUMN IF EXISTS applies_to_paths;
ALTER TABLE principle_ledger DROP COLUMN IF EXISTS cross_cutting;
ALTER TABLE principle_ledger DROP COLUMN IF EXISTS body;
