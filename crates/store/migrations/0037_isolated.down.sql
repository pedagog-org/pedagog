-- Revert 0037: `isolated` is spelled `process` again.
ALTER TABLE assignment_builds DROP CONSTRAINT assignment_builds_isolation_check;
ALTER TABLE grading_runs DROP CONSTRAINT grading_runs_isolation_check;
UPDATE assignment_builds SET isolation = 'process' WHERE isolation = 'isolated';
UPDATE grading_runs SET isolation = 'process' WHERE isolation = 'isolated';
ALTER TABLE assignment_builds ADD CONSTRAINT assignment_builds_isolation_check
    CHECK (isolation IN ('process', 'in-process'));
ALTER TABLE grading_runs ADD CONSTRAINT grading_runs_isolation_check
    CHECK (isolation IN ('process', 'in-process'));
