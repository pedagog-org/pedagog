//! Copies of workspace attempts' files (`workspace_snapshots`) and the
//! contents they share (`workspace_blobs`): the latest checkpoint of each
//! attempt, a snapshot with each submission, and the final files. A copy's
//! manifest and each file's contents live in object storage; these rows say
//! which copies there are and which contents are stored, so an unchanged
//! file is never sent twice.
//!
//! The final copy is the daemon's when the attempt ends (its stopped
//! session's token still sends it), else a Job's that jobs runs on the
//! attempt's volume. A session stopped for idle may send one last
//! checkpoint the same way.

use sqlx::{Acquire, PgConnection, PgPool};

use crate::db::history::{self, HistoryKind, Value};
use crate::db::sessions::{Context, by_any_token as session_by_token};

/// A stored copy, with its attempt's number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotRow {
    pub id: i64,
    pub attempt_id: i64,
    pub attempt_number: i32,
    /// `checkpoint`, `submit` or `final`.
    pub kind: String,
    /// The manifest's object key.
    pub manifest: String,
    pub files: i32,
    pub bytes: i64,
    pub submission_id: Option<i64>,
    pub created_ms: i64,
    /// Its attempt has ended.
    pub attempt_ended: bool,
}

/// A copy to record.
#[derive(Clone, Debug)]
pub struct NewSnapshot<'a> {
    pub attempt: i64,
    pub kind: &'a str,
    pub manifest: &'a str,
    pub files: i32,
    pub bytes: i64,
    pub submission: Option<i64>,
}

/// Of `hashes`, those whose contents aren't stored yet.
pub async fn missing(pool: &PgPool, hashes: &[String]) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar!(
        r#"SELECT h AS "h!" FROM unnest($1::text[]) AS h
            WHERE NOT EXISTS (SELECT 1 FROM workspace_blobs b WHERE b.sha256 = h)"#,
        hashes
    )
    .fetch_all(pool)
    .await
}

/// The contents with this hash are stored (once they are, in object storage).
pub async fn add_blob(pool: &PgPool, sha256: &str, size: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO workspace_blobs (sha256, size) VALUES ($1, $2) ON CONFLICT DO NOTHING",
        sha256,
        size
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Record a copy. A checkpoint replaces the attempt's earlier one; a final
/// copy is taken once (`None` if the attempt has one already) and its key
/// goes on the attempt.
pub async fn record(pool: &PgPool, s: &NewSnapshot<'_>) -> sqlx::Result<Option<SnapshotRow>> {
    let mut tx = pool.begin().await?;
    if s.kind == "checkpoint" {
        sqlx::query!(
            "DELETE FROM workspace_snapshots
              WHERE attempt_id = $1 AND kind = 'checkpoint' AND deleted_at IS NULL",
            s.attempt
        )
        .execute(&mut *tx)
        .await?;
    }
    let Some(id) = sqlx::query_scalar!(
        "INSERT INTO workspace_snapshots (attempt_id, kind, manifest, files, bytes, submission_id)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (attempt_id) WHERE kind = 'final' AND deleted_at IS NULL DO NOTHING
         RETURNING id",
        s.attempt,
        s.kind,
        s.manifest,
        s.files,
        s.bytes,
        s.submission
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    if s.kind == "final" {
        sqlx::query!(
            "UPDATE attempts SET final_manifest = $2 WHERE id = $1",
            s.attempt,
            s.manifest
        )
        .execute(&mut *tx)
        .await?;
    }
    let row = get_in(&mut tx, id).await?;
    tx.commit().await?;
    Ok(row)
}

macro_rules! select_snapshots {
    ($tail:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query_as!(
            SnapshotRow,
            r#"SELECT w.id, w.attempt_id, a.number AS attempt_number, w.kind, w.manifest,
                      w.files, w.bytes, w.submission_id,
                      (extract(epoch FROM w.created_at) * 1000)::int8 AS "created_ms!",
                      a.state = 'ended' AS "attempt_ended!"
                 FROM workspace_snapshots w JOIN attempts a ON a.id = w.attempt_id
                WHERE w.deleted_at IS NULL AND "# + $tail
            $(, $arg)*
        )
    };
}

async fn get_in(conn: &mut PgConnection, id: i64) -> sqlx::Result<Option<SnapshotRow>> {
    select_snapshots!("w.id = $1", id)
        .fetch_optional(conn)
        .await
}

/// A copy (not deleted), and whose it is: its attempt's assignment and student.
pub async fn get(pool: &PgPool, id: i64) -> sqlx::Result<Option<(SnapshotRow, i64, i64)>> {
    let Some(row) = get_in(&mut *pool.acquire().await?, id).await? else {
        return Ok(None);
    };
    let owner = sqlx::query!(
        "SELECT assignment_id, user_id FROM attempts WHERE id = $1",
        row.attempt_id
    )
    .fetch_one(pool)
    .await?;
    Ok(Some((row, owner.assignment_id, owner.user_id)))
}

/// A student's copies at an assignment, every attempt's, oldest first.
pub async fn of_student(
    pool: &PgPool,
    assignment_id: i64,
    user: i64,
) -> sqlx::Result<Vec<SnapshotRow>> {
    select_snapshots!(
        "a.assignment_id = $1 AND a.user_id = $2 ORDER BY w.id",
        assignment_id,
        user
    )
    .fetch_all(pool)
    .await
}

/// A copy an admin deleted: its row as it was, and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeletedCopy {
    pub row: SnapshotRow,
    pub deleted_ms: i64,
}

/// A student's copies at an assignment that an admin deleted, oldest first
/// (checkpoints aren't listed: the student never sees them).
pub async fn deleted_of_student(
    pool: &PgPool,
    assignment_id: i64,
    user: i64,
) -> sqlx::Result<Vec<DeletedCopy>> {
    let rows = sqlx::query!(
        r#"SELECT w.id, w.attempt_id, a.number AS attempt_number, w.kind, w.manifest,
                  w.files, w.bytes, w.submission_id,
                  (extract(epoch FROM w.created_at) * 1000)::int8 AS "created_ms!",
                  a.state = 'ended' AS "attempt_ended!",
                  (extract(epoch FROM w.deleted_at) * 1000)::int8 AS "deleted_ms!"
             FROM workspace_snapshots w JOIN attempts a ON a.id = w.attempt_id
            WHERE w.deleted_at IS NOT NULL AND w.kind <> 'checkpoint'
              AND a.assignment_id = $1 AND a.user_id = $2
            ORDER BY w.id"#,
        assignment_id,
        user
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| DeletedCopy {
            row: SnapshotRow {
                id: r.id,
                attempt_id: r.attempt_id,
                attempt_number: r.attempt_number,
                kind: r.kind,
                manifest: r.manifest,
                files: r.files,
                bytes: r.bytes,
                submission_id: r.submission_id,
                created_ms: r.created_ms,
                attempt_ended: r.attempt_ended,
            },
            deleted_ms: r.deleted_ms,
        })
        .collect())
}

/// The attempt's latest checkpoint.
pub async fn checkpoint(pool: &PgPool, attempt: i64) -> sqlx::Result<Option<SnapshotRow>> {
    select_snapshots!(
        "w.attempt_id = $1 AND w.kind = 'checkpoint' ORDER BY w.id DESC LIMIT 1",
        attempt
    )
    .fetch_optional(pool)
    .await
}

/// What refills the attempt's empty volume: its latest checkpoint, else its
/// final copy (an ended attempt's checkpoint goes with its volume, and staff
/// may let it continue).
pub async fn refill_copy(pool: &PgPool, attempt: i64) -> sqlx::Result<Option<SnapshotRow>> {
    select_snapshots!(
        "w.attempt_id = $1 AND w.kind IN ('checkpoint', 'final')
         ORDER BY w.kind = 'checkpoint' DESC, w.id DESC LIMIT 1",
        attempt
    )
    .fetch_optional(pool)
    .await
}

/// The copy taken with a submission, if it's still kept.
pub async fn of_submission(pool: &PgPool, submission: i64) -> sqlx::Result<Option<SnapshotRow>> {
    select_snapshots!("w.submission_id = $1 LIMIT 1", submission)
        .fetch_optional(pool)
        .await
}

/// An ended attempt's volume, which retention deletes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DoneVolume {
    pub attempt: i64,
    /// The attempt's uid (its final-copy Job's name).
    pub uid: String,
    pub volume: String,
    /// Its latest session, whose pod may still be going.
    pub session: Option<i64>,
}

/// Ended attempts whose final copy is stored and that still have a volume:
/// the volume can go, with the checkpoint (the final copy refills a new one
/// if staff let the attempt continue). Their sessions have all stopped.
pub async fn done_volumes<'e>(db: impl sqlx::PgExecutor<'e>) -> sqlx::Result<Vec<DoneVolume>> {
    sqlx::query_as!(
        DoneVolume,
        r#"SELECT a.id AS attempt, a.uid, a.volume AS "volume!",
                  (SELECT max(s.id) FROM workspace_sessions s WHERE s.attempt_id = a.id)
                    AS session
             FROM attempts a
            WHERE a.state = 'ended' AND a.final_manifest IS NOT NULL AND a.volume IS NOT NULL
              AND NOT EXISTS (SELECT 1 FROM workspace_sessions s
                               WHERE s.attempt_id = a.id AND s.stopped_at IS NULL)
            ORDER BY a.id"#
    )
    .fetch_all(db)
    .await
}

/// Retention deleted the attempt's volume: it has none now, and its
/// checkpoint goes too. False if the attempt took it up again meanwhile.
pub async fn volume_deleted(
    conn: &mut PgConnection,
    attempt: i64,
    volume: &str,
) -> sqlx::Result<bool> {
    let mut tx = conn.begin().await?;
    let done = sqlx::query!(
        "UPDATE attempts SET volume = NULL WHERE id = $1 AND volume = $2 AND state = 'ended'",
        attempt,
        volume
    )
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    sqlx::query!(
        "DELETE FROM workspace_snapshots WHERE attempt_id = $1 AND kind = 'checkpoint'",
        attempt
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// An admin deletes an attempt's copies (snapshots, final files and
/// checkpoint; its submissions stay), with their reason, recorded in the
/// student's History. The rows stay, marked deleted, so restores and
/// `~/history` can say so; the attempt's `final_manifest` stays as the mark
/// that its final copy was taken, so no Job takes another. Returns how many
/// copies it marked.
pub async fn delete_files(pool: &PgPool, attempt: i64, by: i64, reason: &str) -> sqlx::Result<i64> {
    let mut tx = pool.begin().await?;
    let copies = sqlx::query!(
        "UPDATE workspace_snapshots
            SET deleted_at = now(), deleted_by = $2, deleted_reason = $3
          WHERE attempt_id = $1 AND deleted_at IS NULL",
        attempt,
        by,
        reason
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let copies = i64::try_from(copies).unwrap_or(i64::MAX);
    let who = sqlx::query!(
        "SELECT assignment_id, user_id, number FROM attempts WHERE id = $1",
        attempt
    )
    .fetch_one(&mut *tx)
    .await?;
    let details = history::object(&[
        ("attempt", Value::Int(i64::from(who.number))),
        ("copies", Value::Int(copies)),
        ("reason", Value::Str(reason)),
    ]);
    history::record(
        &mut tx,
        who.assignment_id,
        who.user_id,
        None,
        Some(by),
        HistoryKind::FilesDeleted,
        &details,
    )
    .await?;
    tx.commit().await?;
    Ok(copies)
}

/// What a token's attempt already has, for what its stopped session may
/// still send.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Taken {
    pub final_copy: bool,
    /// A checkpoint since its session stopped.
    pub stop_checkpoint: bool,
}

/// The session (live or stopped) whose daemon (or final-copy Job) holds the
/// token with this hash, and what its attempt already has.
pub async fn by_any_token(
    pool: &PgPool,
    token_hash: &str,
) -> sqlx::Result<Option<(Context, Taken)>> {
    let Some(c) = session_by_token(pool, token_hash).await? else {
        return Ok(None);
    };
    let session = c.session.as_ref().map(|s| s.id);
    let taken = sqlx::query_as!(
        Taken,
        r#"SELECT a.final_manifest IS NOT NULL AS "final_copy!",
                  EXISTS (SELECT 1 FROM workspace_snapshots w
                           WHERE w.attempt_id = a.id AND w.kind = 'checkpoint'
                             AND w.deleted_at IS NULL AND w.created_at >= s.stopped_at)
                    AS "stop_checkpoint!"
             FROM attempts a JOIN workspace_sessions s ON s.attempt_id = a.id
            WHERE a.id = $1 AND s.id = $2"#,
        c.attempt.id,
        session
    )
    .fetch_optional(pool)
    .await?
    .unwrap_or_default();
    Ok(Some((c, taken)))
}

/// Sessions stopped because their attempt ended, less than `wait_secs` ago,
/// whose final copy hasn't come: the controller keeps their pods for the
/// daemon to send it.
pub async fn awaiting_final<'e>(
    db: impl sqlx::PgExecutor<'e>,
    wait_secs: i64,
) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar!(
        "SELECT s.id FROM workspace_sessions s JOIN attempts a ON a.id = s.attempt_id
          WHERE s.stop_reason = 'ended' AND a.final_manifest IS NULL
            AND s.stopped_at > now() - $1 * interval '1 second'",
        wait_secs as f64
    )
    .fetch_all(db)
    .await
}

/// Sessions stopped for idle less than `wait_secs` ago, still their
/// attempt's latest, with no checkpoint since: the controller keeps their
/// pods for the daemon's last checkpoint.
pub async fn awaiting_checkpoint<'e>(
    db: impl sqlx::PgExecutor<'e>,
    wait_secs: i64,
) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar!(
        "SELECT s.id FROM workspace_sessions s JOIN attempts a ON a.id = s.attempt_id
          WHERE s.stop_reason = 'idle' AND a.state <> 'ended'
            AND s.stopped_at > now() - $1 * interval '1 second'
            AND s.id = (SELECT max(id) FROM workspace_sessions l WHERE l.attempt_id = a.id)
            AND NOT EXISTS (SELECT 1 FROM workspace_snapshots w
                             WHERE w.attempt_id = a.id AND w.kind = 'checkpoint'
                               AND w.deleted_at IS NULL AND w.created_at >= s.stopped_at)",
        wait_secs as f64
    )
    .fetch_all(db)
    .await
}

/// An ended attempt whose final copy a Job must take from its volume.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FinalDue {
    pub attempt: i64,
    /// The attempt's uid (its final-copy Job's name).
    pub uid: String,
    /// Its latest session, whose token the Job sends it with.
    pub session: i64,
    pub volume: String,
    /// Its build's `snapshot.exclude` (JSON).
    pub snapshot_exclude: Option<String>,
}

/// Attempts that ended in the last `within_secs`, without a final copy,
/// whose volume is there and whose last session stopped over `wait_secs`
/// ago (its daemon didn't send it).
pub async fn finals_due(
    pool: &PgPool,
    wait_secs: i64,
    within_secs: i64,
) -> sqlx::Result<Vec<FinalDue>> {
    sqlx::query_as!(
        FinalDue,
        r#"SELECT a.id AS attempt, a.uid, s.id AS session, a.volume AS "volume!",
                  b.snapshot_exclude::text AS "snapshot_exclude?"
             FROM attempts a
             JOIN workspace_sessions s
               ON s.id = (SELECT max(id) FROM workspace_sessions WHERE attempt_id = a.id)
             LEFT JOIN assignment_builds b ON b.id = a.build_id
            WHERE a.state = 'ended' AND a.final_manifest IS NULL AND a.volume IS NOT NULL
              AND a.ended_at > now() - $2 * interval '1 second'
              AND s.stopped_at < now() - $1 * interval '1 second'
            ORDER BY a.id"#,
        wait_secs as f64,
        within_secs as f64
    )
    .fetch_all(pool)
    .await
}

/// A final-copy Job's token (its hash) on the attempt's last, stopped
/// session: the daemon's old one stops working.
pub async fn set_final_token(pool: &PgPool, session: i64, token_hash: &str) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE workspace_sessions SET token_hash = $2 WHERE id = $1 AND stopped_at IS NOT NULL",
        session,
        token_hash
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// A build's `snapshot.exclude` (a JSON list) and `submission_dir` (`None`:
/// the whole workspace), for its sessions.
pub async fn set_build_excludes<'e>(
    db: impl sqlx::PgExecutor<'e>,
    build: i64,
    exclude: &str,
    submission_dir: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE assignment_builds SET snapshot_exclude = $2::text::jsonb, submission_dir = $3
          WHERE id = $1",
        build,
        exclude,
        submission_dir
    )
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::db::sessions::tests::{starting, student, workspace};
    use crate::db::sessions::{self, Change, EndedHow, StopReason, start};

    fn copy<'a>(attempt: i64, kind: &'a str, manifest: &'a str) -> NewSnapshot<'a> {
        NewSnapshot {
            attempt,
            kind,
            manifest,
            files: 2,
            bytes: 30,
            submission: None,
        }
    }

    /// A started (and admitted) attempt of a new student's: (assignment,
    /// user, attempt, session).
    pub(crate) async fn running(
        pool: &PgPool,
        name: &str,
        host: &str,
    ) -> sqlx::Result<(i64, i64, i64, i64)> {
        let (a, build) = workspace(pool, "{}").await?;
        let user = student(pool, name).await?;
        let s = start(pool, &starting(a, user, build, host))
            .await?
            .expect("started")
            .session()
            .unwrap();
        let mut tx = pool.begin().await?;
        sessions::claim_next(&mut tx).await?;
        sessions::admitted(&mut tx, s, &format!("ws-{s}"), &format!("ws-attempt-{s}")).await?;
        sessions::set_token(&mut *tx, s, &format!("hash-{name}")).await?;
        tx.commit().await?;
        let attempt = sessions::session(pool, s).await?.unwrap().attempt.id;
        Ok((a, user, attempt, s))
    }

    #[sqlx::test]
    async fn only_contents_not_stored_are_missing(pool: PgPool) -> sqlx::Result<()> {
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        assert_eq!(
            missing(&pool, &[a.clone(), b.clone()]).await?,
            [a.clone(), b.clone()]
        );
        add_blob(&pool, &a, 10).await?;
        add_blob(&pool, &a, 10).await?;
        assert_eq!(missing(&pool, &[a, b.clone()]).await?, [b]);
        assert!(missing(&pool, &[]).await?.is_empty());
        Ok(())
    }

    #[sqlx::test]
    async fn one_checkpoint_one_final_and_every_submit_is_kept(pool: PgPool) -> sqlx::Result<()> {
        let (a, alice, attempt, _) = running(&pool, "alice", "aaaa").await?;
        let first = record(&pool, &copy(attempt, "checkpoint", "m/1"))
            .await?
            .unwrap();
        let second = record(&pool, &copy(attempt, "checkpoint", "m/2"))
            .await?
            .unwrap();
        assert_eq!(checkpoint(&pool, attempt).await?.unwrap().id, second.id);
        assert!(get(&pool, first.id).await?.is_none(), "the latest only");
        record(&pool, &copy(attempt, "submit", "m/3"))
            .await?
            .unwrap();
        record(&pool, &copy(attempt, "submit", "m/4"))
            .await?
            .unwrap();
        let fin = record(&pool, &copy(attempt, "final", "m/5"))
            .await?
            .unwrap();
        assert!(
            record(&pool, &copy(attempt, "final", "m/6"))
                .await?
                .is_none(),
            "taken once"
        );
        let kinds: Vec<(String, String)> = of_student(&pool, a, alice)
            .await?
            .into_iter()
            .map(|s| (s.kind, s.manifest))
            .collect();
        assert_eq!(
            kinds,
            [
                ("checkpoint".to_owned(), "m/2".to_owned()),
                ("submit".to_owned(), "m/3".to_owned()),
                ("submit".to_owned(), "m/4".to_owned()),
                ("final".to_owned(), "m/5".to_owned()),
            ]
        );
        let (row, assignment, user) = get(&pool, fin.id).await?.unwrap();
        assert_eq!((row.attempt_number, assignment, user), (1, a, alice));
        let bob = student(&pool, "bob").await?;
        assert!(of_student(&pool, a, bob).await?.is_empty());
        Ok(())
    }

    fn by_clock() -> Change<'static> {
        Change {
            actor: None,
            details: "{}",
        }
    }

    #[sqlx::test]
    async fn an_ended_attempts_volume_and_checkpoint_go_once_its_final_copy_is_stored(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (_, _, attempt, s) = running(&pool, "alice", "aaaa").await?;
        record(&pool, &copy(attempt, "checkpoint", "m/c"))
            .await?
            .unwrap();
        assert_eq!(
            refill_copy(&pool, attempt).await?.unwrap().kind,
            "checkpoint"
        );
        assert!(done_volumes(&pool).await?.is_empty(), "still running");
        sessions::end(&pool, attempt, EndedHow::Time, None, by_clock()).await?;
        assert!(done_volumes(&pool).await?.is_empty(), "no final copy yet");
        record(&pool, &copy(attempt, "final", "m/f"))
            .await?
            .unwrap();
        let volume = format!("ws-attempt-{s}");
        assert_eq!(
            done_volumes(&pool).await?,
            [DoneVolume {
                attempt,
                uid: sessions::session(&pool, s).await?.unwrap().attempt.uid,
                volume: volume.clone(),
                session: Some(s),
            }]
        );
        let mut conn = pool.acquire().await?;
        assert!(!volume_deleted(&mut conn, attempt, "another").await?);
        assert!(volume_deleted(&mut conn, attempt, &volume).await?);
        assert!(done_volumes(&pool).await?.is_empty());
        assert!(checkpoint(&pool, attempt).await?.is_none(), "gone with it");
        assert_eq!(
            refill_copy(&pool, attempt).await?.unwrap().kind,
            "final",
            "a continued attempt refills from its final copy"
        );
        Ok(())
    }

    #[sqlx::test]
    async fn an_admins_delete_marks_every_copy_and_tells_history(pool: PgPool) -> sqlx::Result<()> {
        let (a, alice, attempt, _) = running(&pool, "alice", "aaaa").await?;
        let (_, bob, other, _) = running(&pool, "bob", "bbbb").await?;
        for (at, kind, key) in [
            (attempt, "checkpoint", "m/1"),
            (attempt, "submit", "m/2"),
            (other, "submit", "m/3"),
        ] {
            record(&pool, &copy(at, kind, key)).await?.unwrap();
        }
        sessions::end(&pool, attempt, EndedHow::Time, None, by_clock()).await?;
        record(&pool, &copy(attempt, "final", "m/4"))
            .await?
            .unwrap();
        let admin = student(&pool, "admin").await?;
        assert_eq!(
            delete_files(&pool, attempt, admin, "a password in notes.txt").await?,
            3
        );
        assert!(of_student(&pool, a, alice).await?.is_empty());
        let deleted = deleted_of_student(&pool, a, alice).await?;
        assert_eq!(
            deleted
                .iter()
                .map(|d| d.row.kind.as_str())
                .collect::<Vec<_>>(),
            ["submit", "final"],
            "kept, marked, for ~/history and restore to say so; not the checkpoint"
        );
        assert!(deleted.iter().all(|d| d.deleted_ms > 0));
        assert!(deleted_of_student(&pool, a, bob).await?.is_empty());
        assert!(refill_copy(&pool, attempt).await?.is_none());
        assert_eq!(
            of_student(&pool, a, bob).await?.len(),
            1,
            "another student's stay"
        );
        assert!(
            finals_due(&pool, -1, 86_400).await?.is_empty(),
            "its final copy was taken: no Job takes another"
        );
        let entry = &crate::db::history::for_student(&pool, a, alice).await?[0];
        assert_eq!(entry.kind, HistoryKind::FilesDeleted);
        assert_eq!(entry.actor.as_deref(), Some("admin@ufl.edu"));
        for said in [r#""copies": 3"#, r#""reason": "a password in notes.txt""#] {
            assert!(entry.details.contains(said), "{}", entry.details);
        }
        assert_eq!(delete_files(&pool, attempt, admin, "again").await?, 0);
        Ok(())
    }

    #[sqlx::test]
    async fn a_stopped_sessions_token_finds_it_until_the_final_copy(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (_, _, attempt, s) = running(&pool, "alice", "aaaa").await?;
        let (c, done) = by_any_token(&pool, "hash-alice").await?.unwrap();
        assert_eq!((c.session.unwrap().id, done.final_copy), (s, false));
        assert!(by_any_token(&pool, "nobody").await?.is_none());
        let change = Change {
            actor: None,
            details: "{}",
        };
        sessions::end(&pool, attempt, EndedHow::Time, None, change).await?;
        assert!(
            sessions::by_token(&pool, "hash-alice").await?.is_none(),
            "not live"
        );
        let (c, done) = by_any_token(&pool, "hash-alice").await?.unwrap();
        let stopped = c.session.unwrap();
        assert_eq!(
            (stopped.stop_reason, done.final_copy),
            (Some(StopReason::Ended), false)
        );
        assert_eq!(awaiting_final(&pool, 60).await?, [s]);
        assert!(
            finals_due(&pool, 60, 86_400).await?.is_empty(),
            "the daemon's turn"
        );
        assert_eq!(
            finals_due(&pool, -1, 86_400).await?,
            [FinalDue {
                attempt,
                uid: c.attempt.uid.clone(),
                session: s,
                volume: format!("ws-attempt-{s}"),
                snapshot_exclude: None,
            }],
            "once the wait is over, a Job's"
        );
        assert!(set_final_token(&pool, s, "hash-job").await?);
        assert!(
            by_any_token(&pool, "hash-alice").await?.is_none(),
            "replaced"
        );
        record(&pool, &copy(attempt, "final", "m/f"))
            .await?
            .unwrap();
        assert!(
            by_any_token(&pool, "hash-job").await?.unwrap().1.final_copy,
            "it has one now"
        );
        assert!(awaiting_final(&pool, 60).await?.is_empty());
        assert!(finals_due(&pool, -1, 86_400).await?.is_empty());
        let final_key =
            sqlx::query_scalar!("SELECT final_manifest FROM attempts WHERE id = $1", attempt)
                .fetch_one(&pool)
                .await?;
        assert_eq!(final_key.as_deref(), Some("m/f"));
        Ok(())
    }

    #[sqlx::test]
    async fn an_idle_stop_awaits_one_last_checkpoint_not_a_final_copy(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (_, _, attempt, s) = running(&pool, "alice", "aaaa").await?;
        record(&pool, &copy(attempt, "checkpoint", "m/before"))
            .await?
            .unwrap();
        assert!(awaiting_checkpoint(&pool, 60).await?.is_empty(), "live");
        sessions::stop(&pool, s, StopReason::Idle).await?;
        assert!(
            awaiting_final(&pool, 60).await?.is_empty(),
            "idle: not ended"
        );
        assert!(finals_due(&pool, -1, 86_400).await?.is_empty());
        assert_eq!(awaiting_checkpoint(&pool, 60).await?, [s]);
        assert!(
            awaiting_checkpoint(&pool, -1).await?.is_empty(),
            "not past the wait"
        );
        let (_, taken) = by_any_token(&pool, "hash-alice").await?.unwrap();
        assert!(
            !taken.stop_checkpoint,
            "the one before the stop doesn't count"
        );
        record(&pool, &copy(attempt, "checkpoint", "m/last"))
            .await?
            .unwrap();
        let (_, taken) = by_any_token(&pool, "hash-alice").await?.unwrap();
        assert!(taken.stop_checkpoint);
        assert!(awaiting_checkpoint(&pool, 60).await?.is_empty(), "it came");
        Ok(())
    }

    #[sqlx::test]
    async fn builds_keep_their_snapshot_excludes_and_submission_dir(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (a, build) = workspace(&pool, "{}").await?;
        set_build_excludes(&pool, build, r#"["data/"]"#, Some("src")).await?;
        let stored = sqlx::query!(
            r#"SELECT snapshot_exclude::text AS "e?", submission_dir FROM assignment_builds
                WHERE id = $1"#,
            build
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(stored.e.as_deref(), Some(r#"["data/"]"#));
        assert_eq!(stored.submission_dir.as_deref(), Some("src"));
        // A session's pod is told both.
        let alice = student(&pool, "alice").await?;
        start(&pool, &starting(a, alice, build, "aaaa"))
            .await?
            .expect("started");
        let mut tx = pool.begin().await?;
        let admitted = sessions::claim_next(&mut tx).await?.unwrap();
        assert_eq!(admitted.submission_dir.as_deref(), Some("src"));
        assert_eq!(admitted.snapshot_exclude.as_deref(), Some(r#"["data/"]"#));
        Ok(())
    }

    /// The backups' SQL (deploy/base/backup) runs on the migrated schema, and
    /// names each object the app records as `<bucket>/<key>`.
    #[cfg(feature = "objects")]
    #[sqlx::test]
    async fn the_backups_sql_names_every_object_recorded(pool: PgPool) -> sqlx::Result<()> {
        use crate::db::assignments::{
            LogPhase, build_by_id, log_stored, record_upload, start_build,
        };
        use crate::objects::{
            archive_key, build_log_key, terminal_record_key, workspace_file_key,
            workspace_manifest_key,
        };
        let (_, _, attempt, _) = running(&pool, "alice", "aaaa").await?;
        let a = crate::db::test_assignment(&pool, "ll").await?;
        let upload = record_upload(&pool, a.id, "t", &archive_key("c", "ll", "t"), 1).await?;
        let build = start_build(&pool, &crate::db::test_build(&upload, "img", "reg/a:1")).await?;
        log_stored(&pool, build, LogPhase::Build, 3).await?;
        let build_uid = build_by_id(&pool, build).await?.unwrap().uid;
        let attempt_uid: String = sqlx::query_scalar("SELECT uid FROM attempts WHERE id = $1")
            .bind(attempt)
            .fetch_one(&pool)
            .await?;
        let blob = "a".repeat(64);
        add_blob(&pool, &blob, 10).await?;
        let manifest = workspace_manifest_key(&"b".repeat(64));
        record(&pool, &copy(attempt, "final", &manifest))
            .await?
            .unwrap();
        let terminals = terminal_record_key(&attempt_uid, true);
        crate::db::terminals::save(
            &pool,
            &crate::db::terminals::NewRecord {
                attempt,
                object: &terminals,
                terminals: 1,
                commands: 1,
                outside: 0,
                output_bytes: 5,
                finished: true,
            },
        )
        .await?
        .unwrap();

        let named: Vec<String> = sqlx::query_scalar(include_str!(
            "../../../../deploy/base/backup/referenced-keys.sql"
        ))
        .fetch_all(&pool)
        .await?;
        for key in [
            format!("pedagog/{}", archive_key("c", "ll", "t")),
            format!("pedagog/{}", build_log_key(&build_uid, "build")),
            format!("pedagog-workspaces/{}", workspace_file_key(&blob)),
            format!("pedagog-workspaces/{manifest}"),
            format!("pedagog-workspaces/{terminals}"),
        ] {
            assert!(named.contains(&key), "{key} isn't in {named:?}");
        }
        assert!(
            !named.contains(&format!(
                "pedagog/{}",
                build_log_key(&build_uid, "validation")
            )),
            "no validation log was stored"
        );
        let by_id = format!("pedagog/{}", build_log_key(&build.to_string(), "build"));
        assert!(
            !named.contains(&by_id),
            "build logs are keyed by uid, not id"
        );

        let mut counts = Vec::new();
        for statement in include_str!("../../../../deploy/base/backup/counts.sql").split(";\n") {
            if statement
                .lines()
                .any(|l| !l.trim().is_empty() && !l.starts_with("--"))
            {
                counts.extend(
                    sqlx::query_scalar::<_, String>(statement)
                        .fetch_all(&pool)
                        .await?,
                );
            }
        }
        assert!(counts[0].starts_with("migration="), "{counts:?}");
        assert!(
            counts.contains(&"rows.workspace_blobs=1".to_owned()),
            "{counts:?}"
        );
        assert!(
            counts[1..].iter().all(|c| c
                .strip_prefix("rows.")
                .and_then(|c| c.split_once('='))
                .is_some_and(|(_, n)| n.parse::<u64>().is_ok())),
            "{counts:?}"
        );
        Ok(())
    }
}
