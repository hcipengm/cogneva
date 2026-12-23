-- Migration: 173_principles_scope_fields
-- Carry the sealed bundle's structured matching declarations beside themes so
-- planner and generator selection read declared fields rather than carrier prose.
ALTER TABLE principle_ledger
    ADD COLUMN IF NOT EXISTS applies_to_paths TEXT NOT NULL DEFAULT '[]',
    ADD COLUMN IF NOT EXISTS cross_cutting BOOLEAN NOT NULL DEFAULT FALSE,
    ADD COLUMN IF NOT EXISTS body TEXT;
