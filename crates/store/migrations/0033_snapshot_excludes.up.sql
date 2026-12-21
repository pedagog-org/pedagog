-- A workspace build's `snapshot.exclude` (a JSON list of patterns), which its
-- sessions' copies leave out besides the rebuildable folders. NULL for
-- uploads and for builds from before.
ALTER TABLE assignment_builds ADD COLUMN snapshot_exclude JSONB;
