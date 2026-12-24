-- What a backup records and a restore checks: the latest migration, then each
-- table's exact row count, one `name=value` per line.
SELECT 'migration=' || coalesce(max(version), 0) FROM _sqlx_migrations;
SELECT format('rows.%s=%s', c.relname,
              (xpath('/row/n/text()',
                     query_to_xml(format('SELECT count(*) AS n FROM public.%I', c.relname),
                                  false, true, '')))[1]::text)
  FROM pg_class c
  JOIN pg_namespace n ON n.oid = c.relnamespace
 WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p')
 ORDER BY c.relname;
