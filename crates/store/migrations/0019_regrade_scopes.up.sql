-- Regrades come in three scopes: everyone's counting submission when a build
-- becomes current ('all'), the counting submissions graded on another build
-- ('outdated'), or one submission ('one'). A build can now have many batches.
ALTER TABLE regrade_batches DROP CONSTRAINT regrade_batches_build_id_key;
ALTER TABLE regrade_batches ADD COLUMN scope TEXT NOT NULL DEFAULT 'all'
    CHECK (scope IN ('all', 'outdated', 'one'));
ALTER TABLE regrade_batches ADD COLUMN requested_by BIGINT REFERENCES users (id);
CREATE INDEX regrade_batches_assignment ON regrade_batches (assignment_id, id DESC);
