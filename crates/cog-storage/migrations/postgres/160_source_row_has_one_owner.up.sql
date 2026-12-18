-- Migration: 160_source_row_has_one_owner
-- A ledger row id is only file-local; importing two source documents with the
-- same row id (for example both using D1) must not create two tasks whose
-- source_row collides. Task ids are namespaced by file stem, so this guards the
-- human-facing row id for every writer, including manual inserts.
CREATE OR REPLACE FUNCTION task_defined_source_row_has_one_owner() RETURNS trigger AS $$
DECLARE
    other TEXT;
BEGIN
    IF NEW.input LIKE '{%' THEN
        SELECT input::jsonb->>'imported_from'
          INTO other
          FROM task_defined
         WHERE task_id <> NEW.task_id
           AND input LIKE '{%'
           AND input::jsonb->>'source_row' = NEW.input::jsonb->>'source_row'
           AND input::jsonb->>'imported_from' IS NOT NULL
           AND NEW.input::jsonb->>'imported_from' IS NOT NULL
           AND input::jsonb->>'imported_from' <> NEW.input::jsonb->>'imported_from'
         LIMIT 1;
        IF other IS NOT NULL THEN
            RAISE EXCEPTION 'ledger row id % is already owned by %',
                NEW.input::jsonb->>'source_row', other;
        END IF;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS task_defined_source_row_has_one_owner ON task_defined;
CREATE TRIGGER task_defined_source_row_has_one_owner
BEFORE INSERT ON task_defined
FOR EACH ROW EXECUTE FUNCTION task_defined_source_row_has_one_owner();
