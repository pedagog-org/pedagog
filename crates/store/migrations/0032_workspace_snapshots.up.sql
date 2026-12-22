-- Copies of a workspace attempt's files: the latest checkpoint (a safety
-- copy that refills a lost volume), a snapshot with each submission, and the
-- final files when the attempt ends. A copy is a manifest (each file's path,
-- size and SHA-256) in object storage; each file's contents are kept there
-- once, by hash (`workspace_blobs`), whichever copies share them.
-- (0031 is the registries', in its own PR.)
CREATE TABLE workspace_blobs (
    sha256     TEXT PRIMARY KEY CHECK (sha256 ~ '^[0-9a-f]{64}$'),
    size       BIGINT NOT NULL CHECK (size >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE workspace_snapshots (
    id             BIGSERIAL PRIMARY KEY,
    attempt_id     BIGINT NOT NULL REFERENCES attempts (id) ON DELETE CASCADE,
    kind           TEXT NOT NULL CHECK (kind IN ('checkpoint', 'submit', 'final')),
    -- The manifest's object key.
    manifest       TEXT NOT NULL,
    files          INTEGER NOT NULL CHECK (files >= 0),
    bytes          BIGINT NOT NULL CHECK (bytes >= 0),
    submission_id  BIGINT REFERENCES submissions (id) ON DELETE SET NULL,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at     TIMESTAMPTZ,
    deleted_by     BIGINT REFERENCES users (id) ON DELETE SET NULL,
    deleted_reason TEXT
);
CREATE INDEX workspace_snapshots_by_attempt ON workspace_snapshots (attempt_id, id DESC);
-- One final copy per attempt, and only the latest checkpoint is kept.
CREATE UNIQUE INDEX workspace_snapshots_one_final ON workspace_snapshots (attempt_id)
    WHERE kind = 'final' AND deleted_at IS NULL;
CREATE UNIQUE INDEX workspace_snapshots_one_checkpoint ON workspace_snapshots (attempt_id)
    WHERE kind = 'checkpoint' AND deleted_at IS NULL;
