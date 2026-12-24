-- Revert 0035: the deletes' History entries go with their kind.
DROP INDEX workspace_snapshots_by_submission;
DELETE FROM submission_history WHERE kind = 'files_deleted';
ALTER TABLE submission_history DROP CONSTRAINT submission_history_kind_check;
ALTER TABLE submission_history ADD CONSTRAINT submission_history_kind_check
    CHECK (kind IN ('arrived', 'retimed', 'activated', 'deactivated', 'activation_ended',
                    'regraded', 'time_added', 'end_set', 'stopped', 'continued', 'ended',
                    'restarted'));
ALTER TABLE assignment_builds DROP COLUMN submission_dir;
