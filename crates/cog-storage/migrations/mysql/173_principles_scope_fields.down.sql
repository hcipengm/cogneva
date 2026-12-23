-- Migration: 173_principles_scope_fields (down)
ALTER TABLE principle_ledger DROP COLUMN applies_to_paths;
ALTER TABLE principle_ledger DROP COLUMN cross_cutting;
ALTER TABLE principle_ledger DROP COLUMN body;
