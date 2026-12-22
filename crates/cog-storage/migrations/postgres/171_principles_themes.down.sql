-- Migration: 171_principles_themes (down)
ALTER TABLE principle_ledger DROP COLUMN IF EXISTS themes;
