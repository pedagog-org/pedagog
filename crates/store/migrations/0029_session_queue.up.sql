-- Starts waiting for room in the sessions namespace's quota, oldest first.
-- The sessions controller admits them like `run_queue`'s runs: under a lock,
-- one at a time while there's room, deleting the row as it makes the pod.
CREATE TABLE session_queue (
    id         BIGSERIAL PRIMARY KEY,
    attempt_id BIGINT NOT NULL UNIQUE REFERENCES attempts (id) ON DELETE CASCADE,
    queued_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX session_queue_order ON session_queue (queued_at, id);
