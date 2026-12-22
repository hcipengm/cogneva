-- Migration: 171_principles_themes
ALTER TABLE principle_ledger
    ADD COLUMN themes JSON NOT NULL DEFAULT (JSON_ARRAY());
