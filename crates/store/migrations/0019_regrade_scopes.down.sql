-- Back to one batch per build: later batches of a build are dropped from the
-- runs they queued (the runs stay, without a batch).
UPDATE grading_runs g SET regrade_batch_id = NULL
  FROM regrade_batches b
 WHERE g.regrade_batch_id = b.id
   AND b.id <> (SELECT min(id) FROM regrade_batches f WHERE f.build_id = b.build_id);
DELETE FROM regrade_batches b
 WHERE b.id <> (SELECT min(id) FROM regrade_batches f WHERE f.build_id = b.build_id);
DROP INDEX regrade_batches_assignment;
ALTER TABLE regrade_batches DROP COLUMN requested_by;
ALTER TABLE regrade_batches DROP COLUMN scope;
ALTER TABLE regrade_batches ADD CONSTRAINT regrade_batches_build_id_key UNIQUE (build_id);
