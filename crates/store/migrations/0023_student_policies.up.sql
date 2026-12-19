-- Policies as JSON objects of groups, ready for more than dates: the course's
-- edits move from `date_overrides` (the dates alone) to `policy_overrides`
-- (`{"dates": {...}}`), and a student's own policy (an extension, an
-- accommodation) is edits over the course's, group by group, field by field
-- (`open`, `due`, `late_due`; a deadline may be "none").
ALTER TABLE assignments RENAME COLUMN date_overrides TO policy_overrides;

CREATE OR REPLACE FUNCTION pedagog_assignment_event() RETURNS trigger AS $$
BEGIN
    IF NEW.released_at IS DISTINCT FROM OLD.released_at
        OR NEW.policy_overrides IS DISTINCT FROM OLD.policy_overrides THEN
        PERFORM pg_notify('pedagog_events', json_build_object(
            'kind', 'assignment',
            'assignment', NEW.id,
            'released', NEW.released_at IS NOT NULL
        )::text);
    END IF;
    RETURN NULL;
END;
$$ LANGUAGE plpgsql;

-- Moving the data is no event.
ALTER TABLE assignments DISABLE TRIGGER assignments_event;
UPDATE assignments SET policy_overrides = jsonb_build_object('dates', policy_overrides)
 WHERE policy_overrides <> '{}'::jsonb;
ALTER TABLE assignments ENABLE TRIGGER assignments_event;

CREATE TABLE student_policies (
    assignment_id BIGINT NOT NULL REFERENCES assignments (id) ON DELETE CASCADE,
    user_id       BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    policy        JSONB NOT NULL DEFAULT '{}',
    note          TEXT NOT NULL DEFAULT '',
    set_by        BIGINT REFERENCES users (id) ON DELETE SET NULL,
    set_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (assignment_id, user_id)
);
