-- The default isolation is spelled `isolated`, not `process` (a clean break:
-- pedagog and the frameworks' launchers take only the new spelling).
ALTER TABLE assignment_builds DROP CONSTRAINT assignment_builds_isolation_check;
ALTER TABLE grading_runs DROP CONSTRAINT grading_runs_isolation_check;
UPDATE assignment_builds SET isolation = 'isolated' WHERE isolation = 'process';
UPDATE grading_runs SET isolation = 'isolated' WHERE isolation = 'process';
ALTER TABLE assignment_builds ADD CONSTRAINT assignment_builds_isolation_check
    CHECK (isolation IN ('isolated', 'in-process'));
ALTER TABLE grading_runs ADD CONSTRAINT grading_runs_isolation_check
    CHECK (isolation IN ('isolated', 'in-process'));
