-- Workspace submissions, retention and admin deletes (sessions step 11).
-- (0034 is the terminal records', in its own PR.)

-- A workspace build's `submission_dir` (the platform param, relative to the
-- workspace; `.` for all of it): what its sessions' daemons submit. NULL for
-- uploads and for builds from before.
ALTER TABLE assignment_builds ADD COLUMN submission_dir TEXT;

-- An admin deleting a student's workspace files goes in their History.
ALTER TABLE submission_history DROP CONSTRAINT submission_history_kind_check;
ALTER TABLE submission_history ADD CONSTRAINT submission_history_kind_check
    CHECK (kind IN ('arrived', 'retimed', 'activated', 'deactivated', 'activation_ended',
                    'regraded', 'time_added', 'end_set', 'stopped', 'continued', 'ended',
                    'restarted', 'files_deleted'));

-- A submit's copy is found by its submission.
CREATE INDEX workspace_snapshots_by_submission ON workspace_snapshots (submission_id)
    WHERE submission_id IS NOT NULL;
