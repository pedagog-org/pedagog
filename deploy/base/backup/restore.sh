#!/bin/sh
# Restore a backup (docs/SETUP.md, Restoring). Steps, in this order, each in its
# own container of the restore pod (rclone or postgres image), sharing /work:
#   plan      (rclone)   find the backup, fetch its dump, and work out which
#                        objects are missing, changed or newer than it
#   database  (postgres) load the dump into a fresh database and check it
#   objects   (rclone)   copy missing objects back; check every object the
#                        backup and the restored database name is there
#   swap      (postgres) put the restored database in place of `pedagog`
#   finish    (rclone)   delete the newer objects, if asked
# Settings (the ConfigMap postgres-restore): BACKUP (a name such as
# upgrade/2026-12-22T031500Z, or latest-upgrade, latest-nightly, latest-manual),
# MODE (check or swap), WHAT (all, database, objects, objects:<bucket>/<prefix>),
# NEWER (keep or delete).
set -eu
set -o pipefail

WORK=/work
BACKUPS=garage:pedagog-backups
TAB=$(printf '\t')
MODE=${MODE:-check}
WHAT=${WHAT:-all}
NEWER=${NEWER:-keep}

say() { echo "restore: $*"; }
fail() { say "$*"; exit 1; }

with_database() { [ "$WHAT" = all ] || [ "$WHAT" = database ]; }
with_objects() { [ "$WHAT" != database ]; }

# The object prefix to restore (`<bucket>/<prefix>`), empty for all.
prefix() { case "$WHAT" in objects:*) echo "${WHAT#objects:}" ;; *) echo "" ;; esac; }

# The lines that start with the prefix `$1`.
under() { awk -v p="$1" 'p == "" || index($0, p) == 1'; }

listing() {
  rclone lsf -R --files-only --format psh --hash MD5 --separator "$TAB" "$1" |
    sed "s|^|$2|" | LC_ALL=C sort
}

# How many paths there are in each `<bucket>/<first folder>/`.
by_kind() { cut -f1 | awk -F/ '{ print $1 "/" $2 "/" }' | LC_ALL=C sort | uniq -c | sed 's/^ */  /'; }

plan() {
  case "$MODE" in check | swap) ;; *) fail "MODE is check or swap, not $MODE" ;; esac
  case "$NEWER" in keep | delete) ;; *) fail "NEWER is keep or delete, not $NEWER" ;; esac
  case "$BACKUP" in
  latest-*)
    r=${BACKUP#latest-}
    t=$(rclone lsf --files-only "$BACKUPS/$r/" | sed -n 's/\.dump$//p' | LC_ALL=C sort | tail -n 1)
    [ -n "$t" ] || fail "no $r backups"
    name=$r/$t
    ;;
  *) name=$BACKUP ;;
  esac
  if [ -z "$(rclone lsf "$BACKUPS/$name.txt")" ]; then
    say "there's no backup $name; the backups are:"
    for r in nightly upgrade manual; do
      rclone lsf --files-only "$BACKUPS/$r/" | sed -n "s|^\(.*\)\.dump$|  $r/\1|p"
    done
    fail "help: name one of these, or latest-nightly, latest-upgrade or latest-manual"
  fi
  echo "$name" >"$WORK/name"
  time=${name#*/}
  say "backup $name, mode $MODE, restoring $WHAT"
  if with_database; then
    rclone copyto "$BACKUPS/$name.dump" "$WORK/db.dump"
    rclone copyto "$BACKUPS/$name.txt" "$WORK/db.txt"
  fi
  with_objects || return 0
  p=$(prefix)
  rclone cat "$BACKUPS/objects/index/$name.txt.gz" | gzip -dc | under "$p" >"$WORK/index"
  : >"$WORK/live"
  for b in $BUCKETS; do listing "garage:$b" "$b/" >>"$WORK/live"; done
  under "$p" <"$WORK/live" | LC_ALL=C sort >"$WORK/live.p" && mv "$WORK/live.p" "$WORK/live"
  LC_ALL=C sort "$WORK/index" -o "$WORK/index"
  LC_ALL=C comm -23 "$WORK/index" "$WORK/live" >"$WORK/missing"
  cut -f1 "$WORK/index" >"$WORK/index.keys"
  cut -f1 "$WORK/live" | LC_ALL=C comm -13 "$WORK/index.keys" - >"$WORK/newer"
  # Where each object of the backup can come from: the first folder of
  # removed objects after the backup that has it, else the live copies.
  : >"$WORK/sources"
  todo=$WORK/index
  for g in $(rclone lsf --dirs-only "$BACKUPS/objects/gone/" | sed 's|/$||' | LC_ALL=C sort); do
    [ "$g" \< "$time" ] && continue
    listing "$BACKUPS/objects/gone/$g" "" | LC_ALL=C comm -12 "$todo" - | sed "s|^|gone/$g$TAB|" >>"$WORK/sources"
    cut -f2- "$WORK/sources" | LC_ALL=C sort | LC_ALL=C comm -23 "$WORK/index" - >"$WORK/todo"
    todo=$WORK/todo
  done
  listing "$BACKUPS/objects/live" "" | LC_ALL=C comm -12 "$todo" - | sed "s|^|live$TAB|" >>"$WORK/sources"
  cut -f2- "$WORK/sources" | LC_ALL=C sort | LC_ALL=C comm -23 "$WORK/index" - >"$WORK/unrestorable"
  say "objects in the backup: $(wc -l <"$WORK/index"); missing or changed now: $(wc -l <"$WORK/missing")"
  say "objects newer than the backup: $(wc -l <"$WORK/newer") ($NEWER)"
  by_kind <"$WORK/newer"
  n=$(wc -l <"$WORK/unrestorable")
  if [ "$n" != 0 ]; then
    by_kind <"$WORK/unrestorable"
    fail "$n objects of the backup are in neither objects/live nor objects/gone"
  fi
}

database() {
  with_database || return 0
  db=pedagog_restore
  [ "$MODE" = check ] && db=pedagog_restore_check
  dropdb --if-exists "$db"
  createdb "$db"
  pg_restore --exit-on-error --no-owner --role="$PGUSER" -d "$db" "$WORK/db.dump"
  psql -X -q -tA -d "$db" -f /scripts/counts.sql >"$WORK/restored.counts"
  grep -E '^(migration|rows\.)' "$WORK/db.txt" >"$WORK/expected.counts"
  if ! diff "$WORK/expected.counts" "$WORK/restored.counts"; then
    fail "the restored database's migration or row counts differ from the backup's"
  fi
  psql -X -q -tA -d "$db" -f /scripts/referenced-keys.sql >"$WORK/referenced"
  say "database: $(grep '^migration=' "$WORK/restored.counts"), $(grep -c '^rows\.' "$WORK/restored.counts") tables match"
  [ "$MODE" = check ] && dropdb "$db"
  return 0
}

objects() {
  if with_objects && [ "$MODE" = swap ]; then
    copied=0
    for src in $(cut -f1 "$WORK/sources" | LC_ALL=C sort -u); do
      for b in $BUCKETS; do
        awk -F "$TAB" -v s="$src" -v b="$b/" '$1 == s && index($2, b) == 1 { print substr($2, length(b) + 1) }' "$WORK/sources" |
          LC_ALL=C sort >"$WORK/want"
        cut -f1 "$WORK/missing" | awk -v b="$b/" 'index($0, b) == 1 { print substr($0, length(b) + 1) }' |
          LC_ALL=C sort | LC_ALL=C comm -12 "$WORK/want" - >"$WORK/copy"
        [ -s "$WORK/copy" ] || continue
        rclone copy --files-from-raw "$WORK/copy" --no-traverse "$BACKUPS/objects/$src/$b" "garage:$b" \
          --transfers 16 --stats-log-level NOTICE
        copied=$((copied + $(wc -l <"$WORK/copy")))
      done
    done
    say "objects copied back: $copied"
    for b in $BUCKETS; do listing "garage:$b" "$b/"; done | under "$(prefix)" | LC_ALL=C sort >"$WORK/live"
    n=$(LC_ALL=C comm -23 "$WORK/index" "$WORK/live" | wc -l)
    [ "$n" = 0 ] || fail "$n objects of the backup are still missing"
  fi
  [ -f "$WORK/referenced" ] || return 0
  # What the restored database names must be there (or, checking, restorable).
  [ -f "$WORK/live" ] || for b in $BUCKETS; do listing "garage:$b" "$b/"; done >"$WORK/live"
  cut -f1 "$WORK/live" >"$WORK/have"
  if [ "$MODE" = check ] && [ -f "$WORK/index" ]; then cut -f1 "$WORK/index" >>"$WORK/have"; fi
  LC_ALL=C sort -u "$WORK/have" -o "$WORK/have"
  LC_ALL=C sort "$WORK/referenced" | LC_ALL=C comm -23 - "$WORK/have" >"$WORK/absent"
  n=$(wc -l <"$WORK/absent")
  if [ "$n" != 0 ]; then
    by_kind <"$WORK/absent"
    if with_objects; then fail "$n objects the database names are absent"; fi
    say "warning: $n objects the database names are absent (restore WHAT=all to bring them back)"
  else
    say "every object the database names is there"
  fi
}

swap() {
  { [ "$MODE" = swap ] && with_database; } || return 0
  old=pedagog_replaced_$(date -u +%Y%m%d%H%M%S)
  # Postgres refuses while anything is connected: api and jobs must be stopped.
  psql -X -q -d postgres -v ON_ERROR_STOP=1 \
    -c "ALTER DATABASE pedagog RENAME TO $old" \
    -c "ALTER DATABASE pedagog_restore RENAME TO pedagog"
  say "swapped: pedagog is the restored database; the one it replaced is $old (drop it once satisfied)"
}

finish() {
  if with_objects && [ "$MODE" = swap ] && [ "$NEWER" = delete ] && [ -s "$WORK/newer" ]; then
    for b in $BUCKETS; do
      awk -v b="$b/" 'index($0, b) == 1 { print substr($0, length(b) + 1) }' "$WORK/newer" >"$WORK/delete"
      [ -s "$WORK/delete" ] && rclone delete --files-from-raw "$WORK/delete" "garage:$b"
    done
    say "deleted $(wc -l <"$WORK/newer") objects newer than the backup"
  fi
  say "done: $(cat "$WORK/name") ($MODE)"
}

case "${1:-}" in
plan | database | objects | swap | finish) "$1" ;;
*) echo "usage: restore.sh plan|database|objects|swap|finish" >&2; exit 2 ;;
esac
