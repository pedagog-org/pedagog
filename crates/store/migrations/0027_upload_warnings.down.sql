-- Revert 0027: builds forget their upload's warnings.
ALTER TABLE assignment_builds DROP COLUMN upload_warnings;
