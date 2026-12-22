-- Migration: 171_principles_themes
-- Carry the sealed bundle's theme tags on the ledger row so injection can match
-- declared scopes/themes without rescanning the carrier text.
ALTER TABLE principle_ledger
    ADD COLUMN IF NOT EXISTS themes TEXT NOT NULL DEFAULT '[]';
