-- Revert 0024: submissions lose their attempt; attempts go.
DROP INDEX submissions_by_attempt;
ALTER TABLE submissions DROP COLUMN counts_as_attempt;
ALTER TABLE submissions DROP COLUMN attempt_id;
DROP TABLE attempts;
