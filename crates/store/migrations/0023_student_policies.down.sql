-- Revert 0023: students' own policies go; the course's keep only their dates.
DROP TABLE student_policies;

ALTER TABLE assignments DISABLE TRIGGER assignments_event;
UPDATE assignments SET policy_overrides = COALESCE(policy_overrides -> 'dates', '{}'::jsonb);
ALTER TABLE assignments ENABLE TRIGGER assignments_event;

ALTER TABLE assignments RENAME COLUMN policy_overrides TO date_overrides;

CREATE OR REPLACE FUNCTION pedagog_assignment_event() RETURNS trigger AS $$
BEGIN
    IF NEW.released_at IS DISTINCT FROM OLD.released_at
        OR NEW.date_overrides IS DISTINCT FROM OLD.date_overrides THEN
        PERFORM pg_notify('pedagog_events', json_build_object(
            'kind', 'assignment',
            'assignment', NEW.id,
            'released', NEW.released_at IS NOT NULL
        )::text);
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;
