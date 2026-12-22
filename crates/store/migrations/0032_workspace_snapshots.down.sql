-- Revert 0032: the copies' rows go (their objects stay in storage), and so
-- does the final copy's key on each attempt.
UPDATE attempts SET final_manifest = NULL WHERE final_manifest IS NOT NULL;
DROP TABLE workspace_snapshots;
DROP TABLE workspace_blobs;
