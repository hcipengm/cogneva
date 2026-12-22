-- Migration: 171_principles_themes
ALTER TABLE principle_ledger
    ADD COLUMN themes TEXT NOT NULL DEFAULT ('[]');
