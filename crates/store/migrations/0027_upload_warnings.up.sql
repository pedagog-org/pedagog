-- What jobs' intake warned about when it checked the build's upload (host
-- rules not enforced, packages not installed, ...), for the build page.
ALTER TABLE assignment_builds ADD COLUMN upload_warnings TEXT[] NOT NULL DEFAULT '{}';
