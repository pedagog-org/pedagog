-- A uid that is never handed out twice, for the names and keys made from
-- attempts, builds and grading runs (volumes, Jobs, object keys). Ids aren't
-- enough: a database reset or restore rewinds their sequences (#261).
-- Existing rows keep their names: their uid is their id. New uids start
-- with `u`, so they never equal an id.
ALTER TABLE attempts ADD COLUMN uid TEXT;
UPDATE attempts SET uid = id::text;
ALTER TABLE attempts
    ALTER COLUMN uid SET DEFAULT 'u' || substr(md5(gen_random_uuid()::text), 1, 15),
    ALTER COLUMN uid SET NOT NULL,
    ADD CONSTRAINT attempts_uid_key UNIQUE (uid);

ALTER TABLE assignment_builds ADD COLUMN uid TEXT;
UPDATE assignment_builds SET uid = id::text;
ALTER TABLE assignment_builds
    ALTER COLUMN uid SET DEFAULT 'u' || substr(md5(gen_random_uuid()::text), 1, 15),
    ALTER COLUMN uid SET NOT NULL,
    ADD CONSTRAINT assignment_builds_uid_key UNIQUE (uid);

ALTER TABLE grading_runs ADD COLUMN uid TEXT;
UPDATE grading_runs SET uid = id::text;
ALTER TABLE grading_runs
    ALTER COLUMN uid SET DEFAULT 'u' || substr(md5(gen_random_uuid()::text), 1, 15),
    ALTER COLUMN uid SET NOT NULL,
    ADD CONSTRAINT grading_runs_uid_key UNIQUE (uid);
