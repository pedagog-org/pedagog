-- Every object the database names, as `<bucket>/<key>`: a restore checks each
-- is in Garage. Keep in step with crates/store/src/objects.rs (a store test
-- runs this against the migrated schema).
SELECT 'pedagog/' || object_key FROM assignment_uploads
UNION SELECT 'pedagog/' || object_key FROM submissions
UNION SELECT 'pedagog/logs/builds/' || uid || '/build.log.gz'
        FROM assignment_builds WHERE build_log_lines IS NOT NULL
UNION SELECT 'pedagog/logs/builds/' || uid || '/validation.log.gz'
        FROM assignment_builds WHERE validation_log_lines IS NOT NULL
UNION SELECT 'pedagog-workspaces/' || manifest
        FROM workspace_snapshots WHERE deleted_at IS NULL
UNION SELECT 'pedagog-workspaces/files/sha256/' || sha256 FROM workspace_blobs
UNION SELECT 'pedagog-workspaces/' || object FROM terminal_records
ORDER BY 1;
