-- One snapshot for the dump and the counts beside it, so a nightly backup
-- taken while serving checks out on restore. Run by backup.sh in /work.
\set ON_ERROR_STOP on
BEGIN ISOLATION LEVEL REPEATABLE READ, READ ONLY;
SELECT pg_export_snapshot() AS snap \gset
\setenv SNAP :snap
\! pg_dump -Fc -Z 6 --snapshot="$SNAP" -f /work/db.dump; echo $? > /work/dump.status
\o /work/db.counts
\i /scripts/counts.sql
\o
COMMIT;
