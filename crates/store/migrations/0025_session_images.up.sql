-- A workspace build's second image: everything but the tests and solution,
-- which sessions run. NULL for uploads and for builds from before it existed.
ALTER TABLE assignment_builds ADD COLUMN session_image_ref TEXT;
