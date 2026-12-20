-- A student's attempts at an assignment: one fresh try each. Workspace
-- attempts live here (their state, clock and files); an upload is an attempt
-- of its own, so its submission leaves `attempt_id` null.
CREATE TABLE attempts (
    id               BIGSERIAL PRIMARY KEY,
    assignment_id    BIGINT NOT NULL REFERENCES assignments (id) ON DELETE CASCADE,
    user_id          BIGINT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    number           INTEGER NOT NULL CHECK (number >= 1),
    build_id         BIGINT REFERENCES assignment_builds (id),
    state            TEXT NOT NULL DEFAULT 'starting'
                     CHECK (state IN ('starting', 'running', 'stopped', 'paused', 'resumable', 'ended')),
    -- The clock starts when the workspace is first ready.
    ready_at         TIMESTAMPTZ,
    added_minutes    INTEGER NOT NULL DEFAULT 0,
    end_override     TIMESTAMPTZ,
    paused_remaining INTERVAL,
    -- What Continue grants: `{"ms": …}` or `{"until": …}`.
    "grant"          JSONB,
    ended_at         TIMESTAMPTZ,
    ended_how        TEXT CHECK (ended_how IN ('time', 'close', 'student', 'staff', 'submit_end')),
    message          TEXT,
    volume           TEXT,
    final_manifest   TEXT,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (assignment_id, user_id, number)
);

ALTER TABLE submissions ADD COLUMN attempt_id BIGINT REFERENCES attempts (id);
CREATE INDEX submissions_by_attempt ON submissions (attempt_id) WHERE attempt_id IS NOT NULL;

-- Whether it used one of the student's attempts: staff may send one for
-- them that doesn't.
ALTER TABLE submissions ADD COLUMN counts_as_attempt BOOLEAN NOT NULL DEFAULT true;
