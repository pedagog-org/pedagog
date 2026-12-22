-- An attempt's terminal record: its terminals' commands and output, and the
-- programs run outside a terminal, as its daemon last saved it (with each
-- checkpoint, replacing the last, and once as the attempt ends). The record
-- itself is in object storage; a finished one is never replaced.
CREATE TABLE terminal_records (
    attempt_id   BIGINT PRIMARY KEY REFERENCES attempts (id) ON DELETE CASCADE,
    -- The record's object key.
    object       TEXT NOT NULL,
    terminals    INTEGER NOT NULL CHECK (terminals >= 0),
    commands     INTEGER NOT NULL CHECK (commands >= 0),
    outside      INTEGER NOT NULL CHECK (outside >= 0),
    -- All the output its terminals wrote, kept or not.
    output_bytes BIGINT NOT NULL CHECK (output_bytes >= 0),
    finished     BOOLEAN NOT NULL DEFAULT false,
    saved_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);
