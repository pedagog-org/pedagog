#!/bin/sh
# A backup of the pedagog database and Garage's objects (docs/ARCHITECTURE.md,
# Backups). `backup.sh dump` runs in the postgres image and leaves the dump in
# /work; `backup.sh copy` runs in the rclone image: it uploads the dump, copies
# the objects and applies retention. The Job's name says what it is:
#   upgrade-*          upgrade/<time>
#   postgres-backup-*  nightly/<time> (the schedule)
#   objects-*          only the object copy (before an upgrade stops anything)
#   anything else      manual/<time>
set -eu
set -o pipefail

WORK=/work
BACKUPS=garage:pedagog-backups
TAB=$(printf '\t')

case "${JOB_NAME:-}" in
upgrade-*) REASON=upgrade ;;
postgres-backup-*) REASON=nightly ;;
objects-*) REASON=objects ;;
*) REASON=manual ;;
esac

say() { echo "backup: $*"; }

dump() {
  date -u +%Y-%m-%dT%H%M%SZ >"$WORK/time"
  [ "$REASON" = objects ] && return
  psql -X -q -tA -f /scripts/dump.sql
  status=$(cat "$WORK/dump.status")
  [ "$status" = 0 ] || { say "pg_dump failed ($status)"; exit 1; }
  pg_restore --list "$WORK/db.dump" >/dev/null
  { cat "$WORK/db.counts"; echo "taken=$(cat "$WORK/time")"; echo "reason=$REASON"; } >"$WORK/db.txt"
  say "dumped $(wc -c <"$WORK/db.dump") bytes, $(grep '^migration=' "$WORK/db.txt")"
}

# `<bucket>/<key> TAB size TAB md5` for everything under an rclone path,
# sorted; the md5 is empty for objects uploaded in parts.
listing() {
  rclone lsf -R --files-only --format psh --hash MD5 --separator "$TAB" "$1" |
    sed "s|^|$2|" | LC_ALL=C sort
}

copy_objects() {
  : >"$WORK/listed"
  for b in $BUCKETS; do
    # Listed before the copy: everything here existed when the dump was taken.
    [ "$REASON" = objects ] || listing "garage:$b" "$b/" >>"$WORK/listed"
    rclone sync "garage:$b" "$BACKUPS/objects/live/$b" --checksum \
      --backup-dir "$BACKUPS/objects/gone/$TIME/$b" --transfers 16 --checkers 16 --stats-log-level NOTICE
  done
  [ "$REASON" = objects ] && { say "objects copied"; return; }
  { listing "$BACKUPS/objects/live" ""; listing "$BACKUPS/objects/gone/$TIME" ""; } |
    LC_ALL=C sort -u >"$WORK/kept"
  LC_ALL=C sort "$WORK/listed" -o "$WORK/listed"
  LC_ALL=C comm -12 "$WORK/listed" "$WORK/kept" >"$WORK/index"
  lost=$(LC_ALL=C comm -23 "$WORK/listed" "$WORK/kept" | wc -l)
  [ "$lost" = 0 ] || say "warning: $lost objects were deleted before they could be copied"
  gzip -c "$WORK/index" | rclone rcat "$BACKUPS/objects/index/$NAME.txt.gz"
  say "objects: $(wc -l <"$WORK/index") in the index"
}

# Keep the newest KEEP_<reason> of each; then drop the removed objects that no
# kept backup was taken before.
retention() {
  oldest=
  for r in nightly upgrade manual; do
    eval keep=\${KEEP_$(echo $r | tr a-z A-Z)}
    rclone lsf --files-only "$BACKUPS/$r/" | sed -n 's/\.dump$//p' | LC_ALL=C sort -r >"$WORK/have"
    tail -n "+$((keep + 1))" "$WORK/have" | while read -r t; do
      say "removing $r/$t"
      rclone deletefile "$BACKUPS/$r/$t.dump"
      rclone deletefile "$BACKUPS/$r/$t.txt" || true
      rclone deletefile "$BACKUPS/objects/index/$r/$t.txt.gz" || true
    done
    first=$(head -n "$keep" "$WORK/have" | tail -n 1)
    if [ -n "$first" ] && { [ -z "$oldest" ] || [ "$first" \< "$oldest" ]; }; then oldest=$first; fi
  done
  [ -n "$oldest" ] || return 0
  rclone lsf --dirs-only "$BACKUPS/objects/gone/" | sed 's|/$||' | while read -r t; do
    if [ "$t" \< "$oldest" ]; then
      say "removing objects/gone/$t (every kept backup is newer)"
      rclone purge "$BACKUPS/objects/gone/$t"
    fi
  done
}

copy() {
  TIME=$(cat "$WORK/time")
  NAME=$REASON/$TIME
  if [ "$REASON" != objects ]; then
    rclone copyto "$WORK/db.dump" "$BACKUPS/$NAME.dump"
    rclone copyto "$WORK/db.txt" "$BACKUPS/$NAME.txt"
  fi
  copy_objects
  [ "$REASON" = objects ] && return
  retention
  say "done: $NAME"
}

case "${1:-}" in
dump) dump ;;
copy) copy ;;
*) echo "usage: backup.sh dump|copy" >&2; exit 2 ;;
esac
