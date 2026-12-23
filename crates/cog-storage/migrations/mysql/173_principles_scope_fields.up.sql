-- Migration: 173_principles_scope_fields
ALTER TABLE principle_ledger
    ADD COLUMN applies_to_paths TEXT NOT NULL DEFAULT ('[]'),
    ADD COLUMN cross_cutting TINYINT(1) NOT NULL DEFAULT 0,
    ADD COLUMN body TEXT;
