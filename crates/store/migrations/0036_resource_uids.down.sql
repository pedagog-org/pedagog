-- Revert 0036: names and keys go back to ids.
ALTER TABLE grading_runs DROP COLUMN uid;
ALTER TABLE assignment_builds DROP COLUMN uid;
ALTER TABLE attempts DROP COLUMN uid;
