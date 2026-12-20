-- A workspace build's runtime params: the recipe's declarations (type, label,
-- group, default) and the assignment file's values, which a session layers
-- the course's and a student's own over. NULL for builds from before.
ALTER TABLE assignment_builds ADD COLUMN runtime_params JSONB;
