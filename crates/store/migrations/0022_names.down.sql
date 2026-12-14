-- Back to one name: what was shown (kept edits), else the name before the split.
ALTER TABLE users RENAME COLUMN name TO name_shown;
ALTER TABLE users RENAME COLUMN name_before_split TO name;
UPDATE users SET name = name_shown WHERE name_shown <> '';
ALTER TABLE users
    DROP COLUMN name_shown,
    DROP COLUMN given_name,
    DROP COLUMN family_name,
    DROP COLUMN preferred_name;
