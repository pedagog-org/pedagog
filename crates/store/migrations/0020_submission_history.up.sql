-- A staff-only audit log per student per assignment: submissions arriving
-- (and who sent them), counted-time changes, activations (made, undone, ended
-- by a newer arrival) and finished regrades. Written in the same transaction as
-- the change it records.
CREATE TABLE submission_history (
    id            BIGSERIAL PRIMARY KEY,
    assignment_id BIGINT NOT NULL REFERENCES assignments (id),
    user_id       BIGINT NOT NULL REFERENCES users (id),
    submission_id BIGINT REFERENCES submissions (id),
    at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    actor_id      BIGINT REFERENCES users (id),
    kind          TEXT NOT NULL CHECK (kind IN ('arrived', 'retimed', 'activated',
                                               'deactivated', 'activation_ended', 'regraded')),
    details       JSONB NOT NULL DEFAULT '{}'
);
CREATE INDEX submission_history_student ON submission_history (assignment_id, user_id, at DESC, id DESC);
