-- Given, family and preferred names. `name` becomes what's shown
-- (preferred-or-given, then family), computed; the old single name is kept
-- read-only as `name_before_split` for one release, then dropped.
ALTER TABLE users RENAME COLUMN name TO name_before_split;
ALTER TABLE users
    ADD COLUMN given_name     TEXT,
    ADD COLUMN family_name    TEXT,
    ADD COLUMN preferred_name TEXT;

-- Split on the last space; "Last, First" on the comma; one word is a given name.
UPDATE users SET
    given_name = CASE
        WHEN btrim(name_before_split) = '' THEN NULL
        WHEN position(',' IN name_before_split) > 0 THEN NULLIF(btrim(split_part(name_before_split, ',', 2)), '')
        WHEN btrim(name_before_split) !~ '\s' THEN btrim(name_before_split)
        ELSE regexp_replace(btrim(name_before_split), '\s+\S+$', '')
    END,
    family_name = CASE
        WHEN btrim(name_before_split) = '' THEN NULL
        WHEN position(',' IN name_before_split) > 0 THEN NULLIF(btrim(split_part(name_before_split, ',', 1)), '')
        WHEN btrim(name_before_split) !~ '\s' THEN NULL
        ELSE substring(btrim(name_before_split) FROM '\S+$')
    END;

ALTER TABLE users ADD COLUMN name TEXT NOT NULL GENERATED ALWAYS AS (
    CASE
        WHEN COALESCE(NULLIF(btrim(preferred_name), ''), NULLIF(btrim(given_name), '')) IS NULL
            THEN COALESCE(NULLIF(btrim(family_name), ''), '')
        WHEN NULLIF(btrim(family_name), '') IS NULL
            THEN COALESCE(NULLIF(btrim(preferred_name), ''), btrim(given_name))
        ELSE COALESCE(NULLIF(btrim(preferred_name), ''), btrim(given_name)) || ' ' || btrim(family_name)
    END
) STORED;
