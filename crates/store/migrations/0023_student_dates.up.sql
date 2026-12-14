-- A student's own dates for an assignment (an extension, an accommodation):
-- edits over the course's dates, field by field, as JSON like
-- assignments.date_overrides (`open`, `due`, `late_due`; a deadline may be
-- "none").
CREATE TABLE student_dates (
    assignment_id BIGINT NOT NULL REFERENCES assignments (id) ON DELETE CASCADE,
    user_id       BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    dates         JSONB NOT NULL DEFAULT '{}',
    note          TEXT NOT NULL DEFAULT '',
    set_by        BIGINT REFERENCES users (id) ON DELETE SET NULL,
    set_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (assignment_id, user_id)
);
