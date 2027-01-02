//! `submissions` and `grading_runs` queries.
//!
//! A grading run moves queued → grading → graded | error. Accepting a
//! submission records it, its first run and the run's queue entry in one
//! transaction. Writes that finish a run only apply to runs still grading, so
//! a late Job can't overwrite a run reconcile already ended.

use std::collections::HashMap;
use std::str::FromStr;

use pedagog_core::counting::{Candidate, Graded, out_of_attempts, pick};
use pedagog_core::recipe::limits::Counting as Rule;
use pedagog_core::recipe::policy::Rules;
use sqlx::{PgConnection, PgPool};

use crate::db::history::{self, HistoryKind, Value};
use crate::{
    ErrorKind, GradingRun, Isolation, Notify, RunReason, RunStatus, Submission, SubmissionSource,
};

/// `grading_runs` as [`RunRow`] reads it: one copy of the column list for
/// every query, still checked at compile time (sqlx joins `+`-separated
/// literals).
macro_rules! select_runs {
    ($tail:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query_as!(
            RunRow,
            r#"SELECT id, submission_id, build_id, reason, regrade_batch_id, status, isolation,
                      job_name, score, total, results::text AS "results?", problems, error,
                      error_kind, log_tail, changes::text AS "changes?", notify
                 FROM grading_runs "# + $tail
            $(, $arg)*
        )
    };
}

/// Queue priority of a submission's first run (validations share it).
pub const SUBMISSION_PRIORITY: i16 = 0;
/// Queue priority of regrade runs: behind new submissions.
pub const REGRADE_PRIORITY: i16 = 1;

/// A submission intake accepted, pinned to `build_id`.
#[derive(Clone, Debug)]
pub struct NewSubmission<'a> {
    pub assignment_id: i64,
    pub user_id: i64,
    /// Who sent it, if not the owner.
    pub submitted_by: Option<i64>,
    pub staff: bool,
    /// RFC 3339; `None` counts it now.
    pub counted_at: Option<&'a str>,
    pub build_id: i64,
    pub source: SubmissionSource,
    pub tree_hash: &'a str,
    pub object_key: &'a str,
    pub size_bytes: i64,
    /// What intake did, as JSON text.
    pub receipt: &'a str,
    /// Sent for the student (`submitted_by`): make it count even when its
    /// counted time isn't their latest.
    pub activate: bool,
    /// It uses one of the owner's attempts (staff sending one for them may
    /// say it doesn't).
    pub attempt: bool,
}

/// Ids of an accepted submission and its first grading run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Accepted {
    pub submission_id: i64,
    pub run_id: i64,
}

/// Why a submission wasn't recorded, for the student.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused(pub String);

/// Record a submission and queue its first grading run. A student's own is
/// refused once they've used every attempt (each upload is one).
pub async fn record_submission(
    pool: &PgPool,
    s: &NewSubmission<'_>,
) -> sqlx::Result<Result<Accepted, Refused>> {
    record(pool, s, None).await
}

/// Record a submission from a workspace attempt (`s.source` is the
/// workspace), and queue its first grading run. It's one of the attempt's
/// submissions, not an attempt of its own: it's refused once the attempt
/// has had its `submissions_per_attempt`.
pub async fn record_workspace_submission(
    pool: &PgPool,
    s: &NewSubmission<'_>,
    attempt: i64,
) -> sqlx::Result<Result<Accepted, Refused>> {
    record(pool, s, Some(attempt)).await
}

async fn record(
    pool: &PgPool,
    s: &NewSubmission<'_>,
    attempt: Option<i64>,
) -> sqlx::Result<Result<Accepted, Refused>> {
    let mut tx = pool.begin().await?;
    if s.submitted_by.is_none() && !s.staff {
        crate::db::lock(
            &mut tx,
            &format!("attempts:{}:{}", s.assignment_id, s.user_id),
        )
        .await?;
        let used_up = match attempt {
            None => attempts_used_up(&mut tx, s.assignment_id, s.user_id).await?,
            Some(a) => submissions_used_up(&mut tx, s.assignment_id, s.user_id, a).await?,
        };
        if let Some(why) = used_up {
            return Ok(Err(Refused(why)));
        }
    }
    let ended = active_activation(&mut tx, s.assignment_id, s.user_id).await?;
    let row = sqlx::query!(
        r#"INSERT INTO submissions
             (assignment_id, user_id, submitted_by, staff, counted_at,
              build_id, source, tree_hash, object_key, size_bytes, receipt, counts_as_attempt,
              attempt_id)
           VALUES ($1, $2, $3, $4, COALESCE($5::text::timestamptz, now()),
                   $6, $7, $8, $9, $10, $11::text::jsonb, $12, $13)
           RETURNING id, to_char(counted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "counted_at!""#,
        s.assignment_id,
        s.user_id,
        s.submitted_by,
        s.staff,
        s.counted_at,
        s.build_id,
        s.source.to_string(),
        s.tree_hash,
        s.object_key,
        s.size_bytes,
        s.receipt,
        s.attempt && attempt.is_none(),
        attempt
    )
    .fetch_one(&mut *tx)
    .await?;
    let submission_id = row.id;
    history::record(
        &mut tx,
        s.assignment_id,
        s.user_id,
        Some(submission_id),
        s.submitted_by,
        HistoryKind::Arrived,
        &history::object(&[("counted_at", Value::Str(&row.counted_at))]),
    )
    .await?;
    if let Some(old) = ended {
        history::record(
            &mut tx,
            s.assignment_id,
            s.user_id,
            Some(submission_id),
            None,
            HistoryKind::ActivationEnded,
            &history::object(&[("ended", Value::Int(old))]),
        )
        .await?;
    }
    if let (true, Some(by)) = (s.activate, s.submitted_by) {
        make_count(
            &mut tx,
            s.assignment_id,
            s.user_id,
            submission_id,
            by,
            "submitted for",
        )
        .await?;
    }
    let run_id = sqlx::query!(
        "INSERT INTO grading_runs (submission_id, build_id, reason) VALUES ($1, $2, $3) RETURNING id",
        submission_id,
        s.build_id,
        RunReason::Submission.to_string()
    )
    .fetch_one(&mut *tx)
    .await?
    .id;
    sqlx::query!(
        "INSERT INTO run_queue (grading_run_id, priority) VALUES ($1, $2)",
        run_id,
        SUBMISSION_PRIORITY
    )
    .execute(&mut *tx)
    .await?;
    crate::db::queue::wake(&mut *tx).await?;
    tx.commit().await?;
    Ok(Ok(Accepted {
        submission_id,
        run_id,
    }))
}

/// Why `user` can't send another submission, if they've used every attempt
/// (their own limit, then the course's, then the file's).
async fn attempts_used_up(
    conn: &mut PgConnection,
    assignment_id: i64,
    user: i64,
) -> sqlx::Result<Option<String>> {
    let rules = rules(conn, assignment_id, Some(user)).await?;
    let used = used_attempts(conn, assignment_id, user).await?;
    Ok(out_of_attempts(rules.of(Some(user)).attempts, used))
}

/// Why `user`'s workspace attempt takes no more submissions, if it has had
/// its `submissions_per_attempt`.
async fn submissions_used_up(
    conn: &mut PgConnection,
    assignment_id: i64,
    user: i64,
    attempt: i64,
) -> sqlx::Result<Option<String>> {
    let rules = rules(conn, assignment_id, Some(user)).await?;
    let used = submissions_in(&mut *conn, attempt).await?;
    Ok(pedagog_core::counting::out_of_submissions(
        rules.of(Some(user)).submissions_per_attempt,
        used,
    ))
}

async fn submissions_in<'e>(db: impl sqlx::PgExecutor<'e>, attempt: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM submissions WHERE attempt_id = $1"#,
        attempt
    )
    .fetch_one(db)
    .await
}

/// How many submissions a workspace attempt has had.
pub async fn submissions_of_attempt(pool: &PgPool, attempt: i64) -> sqlx::Result<i64> {
    submissions_in(pool, attempt).await
}

async fn used_attempts(
    conn: &mut PgConnection,
    assignment_id: i64,
    user: i64,
) -> sqlx::Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM submissions
            WHERE assignment_id = $1 AND user_id = $2 AND counts_as_attempt"#,
        assignment_id,
        user
    )
    .fetch_one(conn)
    .await
}

/// How many of `user`'s submissions used one of their attempts.
pub async fn attempts_used(pool: &PgPool, assignment_id: i64, user: i64) -> sqlx::Result<i64> {
    let mut conn = pool.acquire().await?;
    used_attempts(&mut conn, assignment_id, user).await
}

/// Why `user` can't send another submission (see [`record_submission`]),
/// asked before their files are taken in.
pub async fn used_every_attempt(
    pool: &PgPool,
    assignment_id: i64,
    user: i64,
) -> sqlx::Result<Option<String>> {
    let mut conn = pool.acquire().await?;
    attempts_used_up(&mut conn, assignment_id, user).await
}

/// The rules in effect for an assignment's students: the course's (over the
/// current build's file), and each student's own over them.
pub(crate) struct RulesByUser {
    course: Rules,
    own: HashMap<i64, Rules>,
}

impl RulesByUser {
    pub(crate) fn of(&self, user: Option<i64>) -> &Rules {
        user.and_then(|u| self.own.get(&u)).unwrap_or(&self.course)
    }
}

/// The rules for an assignment's students (`user`'s own alone, if given).
pub(crate) async fn rules(
    conn: &mut PgConnection,
    assignment_id: i64,
    user: Option<i64>,
) -> sqlx::Result<RulesByUser> {
    let row = sqlx::query!(
        r#"SELECT b.policy::text AS "file?", a.policy_overrides::text AS "course!"
             FROM assignments a LEFT JOIN assignment_builds b ON b.id = a.current_build_id
            WHERE a.id = $1"#,
        assignment_id
    )
    .fetch_one(&mut *conn)
    .await?;
    let own = sqlx::query!(
        r#"SELECT user_id, policy::text AS "policy!" FROM student_policies
            WHERE assignment_id = $1 AND ($2::int8 IS NULL OR user_id = $2)"#,
        assignment_id,
        user
    )
    .fetch_all(&mut *conn)
    .await?;
    let of = |own: Option<&str>| {
        Rules::of_json(row.file.as_deref(), &row.course, own)
            .map_err(|e| sqlx::Error::Decode(e.into()))
    };
    Ok(RulesByUser {
        course: of(None)?,
        own: own
            .iter()
            .map(|o| Ok((o.user_id, of(Some(&o.policy))?)))
            .collect::<sqlx::Result<_>>()?,
    })
}

/// A submission as counting compares it, with its owner.
struct Owned {
    owner: String,
    user_id: Option<i64>,
    candidate: Candidate,
}

/// One user's submissions as counting compares them (attempt, counted time,
/// their latest finished run's full score).
pub async fn candidates_for(
    pool: &PgPool,
    assignment_id: i64,
    user: i64,
) -> sqlx::Result<Vec<Candidate>> {
    let mut conn = pool.acquire().await?;
    Ok(candidates(&mut conn, assignment_id, Some(user))
        .await?
        .into_iter()
        .map(|o| o.candidate)
        .collect())
}

/// An assignment's submissions (`user`'s alone, if given), each with its
/// latest finished run's score.
async fn candidates(
    conn: &mut PgConnection,
    assignment_id: i64,
    user: Option<i64>,
) -> sqlx::Result<Vec<Owned>> {
    let rows = sqlx::query!(
        r#"SELECT s.id, s.user_id, s.attempt_id,
                  COALESCE('u' || s.user_id, 's' || s.student_id) AS "owner!",
                  to_char(s.counted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS "counted_at!",
                  r.status AS "status?", r.score AS "score?", r.total AS "total?"
             FROM submissions s
             LEFT JOIN LATERAL (SELECT g.status, g.score, g.total FROM grading_runs g
                                 WHERE g.submission_id = s.id AND g.status IN ('graded', 'error')
                                 ORDER BY g.id DESC LIMIT 1) r ON true
            WHERE s.assignment_id = $1 AND ($2::int8 IS NULL OR s.user_id = $2)
            ORDER BY s.id"#,
        assignment_id,
        user
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Owned {
            owner: r.owner,
            user_id: r.user_id,
            candidate: Candidate {
                id: r.id,
                attempt: r.attempt_id,
                counted_at: r.counted_at,
                graded: match r.status.as_deref() {
                    None => Graded::Pending,
                    Some("graded") => Graded::Scored {
                        score: r.score.unwrap_or(0.0),
                        total: r.total.unwrap_or(0.0),
                    },
                    Some(_) => Graded::Failed,
                },
            },
        })
        .collect())
}

/// Activations still in effect (nothing newer has arrived since), by user:
/// the submission and who activated it.
async fn activations(
    conn: &mut PgConnection,
    assignment_id: i64,
    user: Option<i64>,
) -> sqlx::Result<HashMap<i64, (i64, Option<String>)>> {
    let rows = sqlx::query!(
        r#"SELECT a.user_id, a.submission_id, b.email AS "email?"
             FROM submission_activations a LEFT JOIN users b ON b.id = a.activated_by
            WHERE a.assignment_id = $1 AND ($2::int8 IS NULL OR a.user_id = $2)
              AND NOT EXISTS (SELECT 1 FROM submissions s
                               WHERE s.assignment_id = a.assignment_id AND s.user_id = a.user_id
                                 AND s.created_at > a.activated_at)"#,
        assignment_id,
        user
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.user_id, (r.submission_id, r.email)))
        .collect())
}

/// What counts for one owner, and of what.
struct Pick {
    user_id: Option<i64>,
    counting: i64,
    activated_by: Option<String>,
    rules: Rules,
    submissions: Vec<Candidate>,
}

/// What counts for each owner (`user` alone, if given).
async fn picks(
    conn: &mut PgConnection,
    assignment_id: i64,
    user: Option<i64>,
) -> sqlx::Result<Vec<Pick>> {
    let rules = rules(conn, assignment_id, user).await?;
    let active = activations(conn, assignment_id, user).await?;
    let mut owners: Vec<(String, Option<i64>, Vec<Candidate>)> = Vec::new();
    for o in candidates(conn, assignment_id, user).await? {
        match owners.iter_mut().find(|(k, ..)| *k == o.owner) {
            Some((.., cs)) => cs.push(o.candidate),
            None => owners.push((o.owner, o.user_id, vec![o.candidate])),
        }
    }
    Ok(owners
        .into_iter()
        .filter_map(|(_, user_id, submissions)| {
            let rules = rules.of(user_id).clone();
            let activation = user_id.and_then(|u| active.get(&u));
            let counting = pick(&submissions, rules.counting(), activation.map(|a| a.0))?;
            Some(Pick {
                user_id,
                counting,
                activated_by: activation
                    .filter(|a| a.0 == counting)
                    .map(|a| a.1.clone().unwrap_or_default()),
                rules,
                submissions,
            })
        })
        .collect())
}

/// What a regrade of an assignment covers: each owner's counting submission
/// and, under `highest`, every other one with a finished run, so they
/// compare on one build.
pub(crate) async fn regrade_scope(
    conn: &mut PgConnection,
    assignment_id: i64,
) -> sqlx::Result<Vec<i64>> {
    let mut ids = Vec::new();
    for p in picks(conn, assignment_id, None).await? {
        ids.push(p.counting);
        let workspace = p.submissions.iter().any(|c| c.attempt.is_some());
        if p.rules.counting().by_score(workspace) {
            ids.extend(
                p.submissions
                    .iter()
                    .filter(|c| c.id != p.counting && c.graded != Graded::Pending)
                    .map(|c| c.id),
            );
        }
    }
    ids.sort_unstable();
    Ok(ids)
}

/// The submission an activation makes count for `user`, while nothing newer
/// has arrived since.
async fn active_activation(
    conn: &mut PgConnection,
    assignment_id: i64,
    user: i64,
) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar!(
        "SELECT a.submission_id FROM submission_activations a
          WHERE a.assignment_id = $1 AND a.user_id = $2
            AND NOT EXISTS (SELECT 1 FROM submissions s
                             WHERE s.assignment_id = a.assignment_id AND s.user_id = a.user_id
                               AND s.created_at > a.activated_at)",
        assignment_id,
        user
    )
    .fetch_optional(conn)
    .await
}

/// Make `submission` count for `user` if it doesn't already (activating it,
/// recorded as made `via` something). Returns whether it activated it.
async fn make_count(
    conn: &mut PgConnection,
    assignment_id: i64,
    user: i64,
    submission: i64,
    by: i64,
    via: &str,
) -> sqlx::Result<bool> {
    let counting = picks(conn, assignment_id, Some(user))
        .await?
        .first()
        .map(|p| p.counting);
    if counting == Some(submission) {
        return Ok(false);
    }
    upsert_activation(conn, assignment_id, user, submission, by).await?;
    history::record(
        conn,
        assignment_id,
        user,
        Some(submission),
        Some(by),
        HistoryKind::Activated,
        &history::object(&[("via", Value::Str(via))]),
    )
    .await?;
    Ok(true)
}

async fn upsert_activation(
    conn: &mut PgConnection,
    assignment_id: i64,
    user: i64,
    submission: i64,
    by: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO submission_activations (assignment_id, user_id, submission_id, activated_by)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (assignment_id, user_id) DO UPDATE
           SET submission_id = EXCLUDED.submission_id, activated_by = EXCLUDED.activated_by,
               activated_at = now()",
        assignment_id,
        user,
        submission,
        by
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Mark an admitted run as grading in its Job, recording the isolation it
/// runs with. Use the connection that claimed it from the queue.
pub async fn start_grading(
    conn: &mut PgConnection,
    run: i64,
    job_name: &str,
    isolation: Isolation,
) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE grading_runs
            SET status = $2, job_name = $3, isolation = $4, started_at = now()
          WHERE id = $1 AND status = 'queued'",
        run,
        RunStatus::Grading.to_string(),
        job_name,
        isolation.to_string()
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// How a run ended.
#[derive(Clone, Debug, Default)]
pub struct RunOutcome<'a> {
    /// `(score, total)` for graded runs.
    pub score: Option<(f64, f64)>,
    /// The parsed results as JSON text; `None` for errors (untrusted).
    pub results: Option<&'a str>,
    pub problems: &'a [String],
    pub error: Option<&'a str>,
    /// Why it errored (`None` when graded).
    pub error_kind: Option<ErrorKind>,
    pub log_tail: Option<&'a str>,
    /// Regrades: the difference from the previous graded run, as JSON text.
    pub changes: Option<&'a str>,
    pub notify: bool,
}

/// End a grading run as graded (`results` present, no error kind) or error
/// (which may keep its results: a run that couldn't load the code). Returns
/// false if the run isn't grading (e.g. reconcile already ended it).
pub async fn finish_run(pool: &PgPool, run: i64, outcome: &RunOutcome<'_>) -> sqlx::Result<bool> {
    let status = if outcome.results.is_some() && outcome.error_kind.is_none() {
        RunStatus::Graded
    } else {
        RunStatus::Error
    };
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        "UPDATE grading_runs
            SET status = $2, score = $3, total = $4, results = $5::text::jsonb, problems = $6,
                error = $7, log_tail = $8, changes = $9::text::jsonb, notify = $10,
                error_kind = $11, finished_at = now()
          WHERE id = $1 AND status = 'grading'",
        run,
        status.to_string(),
        outcome.score.map(|s| s.0),
        outcome.score.map(|s| s.1),
        outcome.results,
        outcome.problems,
        outcome.error,
        outcome.log_tail,
        outcome.changes,
        outcome.notify,
        outcome.error_kind.map(|k| k.to_string())
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if done {
        record_regraded(&mut tx, run).await?;
    }
    tx.commit().await?;
    Ok(done)
}

/// For a regrade run just finished: a `regraded` history entry with the
/// score before (its previous graded run) and after, who asked and what
/// students are told.
async fn record_regraded(conn: &mut PgConnection, run: i64) -> sqlx::Result<()> {
    let row = sqlx::query!(
        r#"SELECT s.assignment_id, s.user_id, g.submission_id, g.build_id, g.score, g.total,
                  g.error_kind, b.notify AS "notify?", b.scope AS "scope?", b.requested_by,
                  p.score AS "before_score?", p.total AS "before_total?"
             FROM grading_runs g
             JOIN submissions s ON s.id = g.submission_id
             LEFT JOIN regrade_batches b ON b.id = g.regrade_batch_id
             LEFT JOIN LATERAL (SELECT score, total FROM grading_runs q
                                 WHERE q.submission_id = g.submission_id AND q.id < g.id
                                   AND q.status = 'graded' ORDER BY q.id DESC LIMIT 1) p ON true
            WHERE g.id = $1 AND g.reason = 'regrade'"#,
        run
    )
    .fetch_optional(&mut *conn)
    .await?;
    let Some(r) = row else {
        return Ok(());
    };
    let Some(user) = r.user_id else {
        return Ok(());
    };
    let num = |x: Option<f64>| x.map_or(Value::Null, Value::Num);
    history::record(
        conn,
        r.assignment_id,
        user,
        Some(r.submission_id),
        r.requested_by,
        HistoryKind::Regraded,
        &history::object(&[
            ("run", Value::Int(run)),
            ("build", Value::Int(r.build_id)),
            ("before_score", num(r.before_score)),
            ("before_total", num(r.before_total)),
            ("score", num(r.score)),
            ("total", num(r.total)),
            (
                "error_kind",
                r.error_kind.as_deref().map_or(Value::Null, Value::Str),
            ),
            ("tell", r.notify.as_deref().map_or(Value::Null, Value::Str)),
            ("scope", r.scope.as_deref().map_or(Value::Null, Value::Str)),
        ]),
    )
    .await
}

/// End a run that can't be graded (it can never start, or its watcher
/// failed) as an error. Returns false if it had already finished.
pub async fn abandon_run(pool: &PgPool, run: i64, error: &str) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE grading_runs SET status = $2, error = $3, error_kind = $4, finished_at = now()
          WHERE id = $1 AND status IN ('queued', 'grading')",
        run,
        RunStatus::Error.to_string(),
        error,
        ErrorKind::Internal.to_string()
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// When a regrade batch tells students about its results.
pub async fn batch_notify(pool: &PgPool, batch: i64) -> sqlx::Result<Option<Notify>> {
    let row = sqlx::query!("SELECT notify FROM regrade_batches WHERE id = $1", batch)
        .fetch_optional(pool)
        .await?;
    row.map(|r| Notify::from_str(&r.notify).map_err(decode))
        .transpose()
}

macro_rules! select_submissions {
    ($tail:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query_as!(
            SubmissionRow,
            r#"SELECT s.id AS "id!", s.assignment_id AS "assignment_id!", s.user_id, s.student_id,
                      u.email AS "user_email?", b.email AS "submitted_by?", s.staff AS "staff!",
                      to_char(s.counted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS "counted_at!",
                      to_char(s.created_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "created_at!",
                      s.build_id AS "build_id!", s.source AS "source!", s.tree_hash AS "tree_hash!",
                      s.object_key AS "object_key!", s.size_bytes AS "size_bytes!",
                      s.receipt::text AS "receipt!", s.attempt_id
                 FROM submissions s
                 LEFT JOIN users u ON u.id = s.user_id
                 LEFT JOIN users b ON b.id = s.submitted_by "# + $tail
            $(, $arg)*
        )
    };
}

/// One submission by id.
pub async fn get_submission(pool: &PgPool, id: i64) -> sqlx::Result<Option<Submission>> {
    select_submissions!("WHERE s.id = $1", id)
        .fetch_optional(pool)
        .await?
        .map(Submission::try_from)
        .transpose()
}

/// A user's submissions to an assignment, latest (by counted time) first.
pub async fn submissions_for_user(
    pool: &PgPool,
    assignment_id: i64,
    user: i64,
) -> sqlx::Result<Vec<Submission>> {
    select_submissions!(
        "WHERE s.assignment_id = $1 AND s.user_id = $2 ORDER BY s.counted_at DESC, s.id DESC",
        assignment_id,
        user
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(Submission::try_from)
    .collect()
}

/// The submission that counts for one student.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counting {
    pub user_id: i64,
    pub submission_id: i64,
    /// Staff made it count (rather than the rule), and who.
    pub activated_by: Option<String>,
    /// The student's `which_attempt_counts`: what picks it unless activated.
    pub rule: Rule,
}

/// The submission that counts for each user with one: the activated one,
/// unless something newer has arrived since; otherwise the rule's pick (the
/// latest by counted time, or the highest score).
pub async fn counting(pool: &PgPool, assignment_id: i64) -> sqlx::Result<Vec<Counting>> {
    counting_of(pool, assignment_id, None).await
}

/// What counts for one user (see [`counting`]).
pub async fn counting_for(
    pool: &PgPool,
    assignment_id: i64,
    user: i64,
) -> sqlx::Result<Option<Counting>> {
    Ok(counting_of(pool, assignment_id, Some(user)).await?.pop())
}

async fn counting_of(
    pool: &PgPool,
    assignment_id: i64,
    user: Option<i64>,
) -> sqlx::Result<Vec<Counting>> {
    let mut conn = pool.acquire().await?;
    Ok(picks(&mut conn, assignment_id, user)
        .await?
        .into_iter()
        .filter_map(|p| {
            Some(Counting {
                user_id: p.user_id?,
                submission_id: p.counting,
                activated_by: p.activated_by,
                rule: p.rules.which_attempt_counts,
            })
        })
        .collect())
}

/// Make `submission` count for its owner (`by` is the staff member).
pub async fn activate(pool: &PgPool, submission: &Submission, by: i64) -> sqlx::Result<()> {
    let Some(user) = submission.user_id else {
        return Ok(());
    };
    let mut tx = pool.begin().await?;
    upsert_activation(&mut tx, submission.assignment_id, user, submission.id, by).await?;
    history::record(
        &mut tx,
        submission.assignment_id,
        user,
        Some(submission.id),
        Some(by),
        HistoryKind::Activated,
        "{}",
    )
    .await?;
    tx.commit().await
}

/// Back to the rule's pick (`by` asked). Returns false if nothing was activated.
pub async fn deactivate(
    pool: &PgPool,
    assignment_id: i64,
    user: i64,
    by: i64,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let cleared = sqlx::query_scalar!(
        "DELETE FROM submission_activations WHERE assignment_id = $1 AND user_id = $2
         RETURNING submission_id",
        assignment_id,
        user
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(was) = cleared {
        history::record(
            &mut tx,
            assignment_id,
            user,
            Some(was),
            Some(by),
            HistoryKind::Deactivated,
            "{}",
        )
        .await?;
    }
    tx.commit().await?;
    Ok(cleared.is_some())
}

/// What changing a counted time did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retimed {
    /// RFC 3339, UTC.
    pub from: String,
    pub to: String,
    /// It didn't count, so it was activated.
    pub activated: bool,
}

/// Change `submission`'s counted time to `to` (RFC 3339), or back to when it
/// arrived (`None`), and make it count (`by` asked).
pub async fn retime(
    pool: &PgPool,
    submission: &Submission,
    to: Option<&str>,
    by: i64,
) -> sqlx::Result<Retimed> {
    let user = submission.user_id.unwrap_or_default();
    let mut tx = pool.begin().await?;
    let row = sqlx::query!(
        r#"WITH old AS (SELECT counted_at FROM submissions WHERE id = $1 FOR UPDATE)
           UPDATE submissions s SET counted_at = COALESCE($2::text::timestamptz, s.created_at)
             FROM old WHERE s.id = $1
           RETURNING to_char(old.counted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "from!",
                     to_char(s.counted_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "to!""#,
        submission.id,
        to
    )
    .fetch_one(&mut *tx)
    .await?;
    history::record(
        &mut tx,
        submission.assignment_id,
        user,
        Some(submission.id),
        Some(by),
        HistoryKind::Retimed,
        &history::object(&[("from", Value::Str(&row.from)), ("to", Value::Str(&row.to))]),
    )
    .await?;
    let activated = make_count(
        &mut tx,
        submission.assignment_id,
        user,
        submission.id,
        by,
        "counted time",
    )
    .await?;
    tx.commit().await?;
    Ok(Retimed {
        from: row.from,
        to: row.to,
        activated,
    })
}

/// Take back an activation (`by` asked): `previous` was activated before
/// (or nothing was), and `regrade_run`, the regrade it queued, is dropped if
/// it hasn't started. Returns whether that regrade was dropped.
pub async fn undo_activation(
    pool: &PgPool,
    assignment_id: i64,
    user: i64,
    previous: Option<i64>,
    regrade_run: Option<i64>,
    by: i64,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    match previous {
        Some(p) => {
            upsert_activation(&mut tx, assignment_id, user, p, by).await?;
            history::record(
                &mut tx,
                assignment_id,
                user,
                Some(p),
                Some(by),
                HistoryKind::Activated,
                &history::object(&[("via", Value::Str("undo"))]),
            )
            .await?;
        }
        None => {
            let was = sqlx::query_scalar!(
                "DELETE FROM submission_activations WHERE assignment_id = $1 AND user_id = $2
                 RETURNING submission_id",
                assignment_id,
                user
            )
            .fetch_optional(&mut *tx)
            .await?;
            history::record(
                &mut tx,
                assignment_id,
                user,
                was,
                Some(by),
                HistoryKind::Deactivated,
                &history::object(&[("via", Value::Str("undo"))]),
            )
            .await?;
        }
    }
    let mut dropped = false;
    if let Some(run) = regrade_run {
        let queued = sqlx::query!(
            "SELECT regrade_batch_id FROM grading_runs g
              JOIN submissions s ON s.id = g.submission_id
             WHERE g.id = $1 AND g.status = 'queued' AND s.assignment_id = $2 AND s.user_id = $3",
            run,
            assignment_id,
            user
        )
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(q) = queued {
            sqlx::query!("DELETE FROM run_queue WHERE grading_run_id = $1", run)
                .execute(&mut *tx)
                .await?;
            sqlx::query!("DELETE FROM grading_runs WHERE id = $1", run)
                .execute(&mut *tx)
                .await?;
            if let Some(batch) = q.regrade_batch_id {
                sqlx::query!(
                    "UPDATE regrade_batches SET runs = runs - 1 WHERE id = $1",
                    batch
                )
                .execute(&mut *tx)
                .await?;
            }
            dropped = true;
        }
    }
    tx.commit().await?;
    Ok(dropped)
}

/// Submissions by id.
pub async fn submissions_by_id(pool: &PgPool, ids: &[i64]) -> sqlx::Result<Vec<Submission>> {
    select_submissions!("WHERE s.id = ANY($1)", ids)
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(Submission::try_from)
        .collect()
}

/// The results of some graded run on `build` (JSON text), when its
/// validation left none: the same tests, so the same visibility.
pub async fn graded_results_on(pool: &PgPool, build: i64) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar!(
        r#"SELECT results::text AS "results!" FROM grading_runs
            WHERE build_id = $1 AND status = 'graded' AND results IS NOT NULL
            ORDER BY id DESC LIMIT 1"#,
        build
    )
    .fetch_optional(pool)
    .await
}

/// Each submission's latest run (the one shown).
pub async fn latest_runs(pool: &PgPool, submissions: &[i64]) -> sqlx::Result<Vec<GradingRun>> {
    select_runs!(
        "WHERE id IN (SELECT DISTINCT ON (submission_id) id FROM grading_runs
                       WHERE submission_id = ANY($1) ORDER BY submission_id, id DESC)",
        submissions
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(GradingRun::try_from)
    .collect()
}

/// What it takes to start a grading run: its submission and the build it runs against.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunContext {
    pub run_id: i64,
    /// Never reused, unlike the id: what its Job and results are named by.
    pub run_uid: String,
    pub submission_id: i64,
    pub assignment_id: i64,
    /// The assignment's course and slug (for names in the cluster).
    pub course_id: String,
    pub slug: String,
    /// An instructor's or grader's own submission (never notified).
    pub staff: bool,
    pub build_id: i64,
    pub image_ref: String,
    pub upload_id: i64,
    /// The submission's stored tree.
    pub object_key: String,
    pub tree_hash: String,
    /// Set for regrade runs.
    pub regrade_batch_id: Option<i64>,
}

pub async fn run_context<'e>(
    db: impl sqlx::PgExecutor<'e>,
    run: i64,
) -> sqlx::Result<Option<RunContext>> {
    sqlx::query_as!(
        RunContext,
        "SELECT g.id AS run_id, g.uid AS run_uid, s.id AS submission_id, s.assignment_id, a.course_id, a.slug,
                s.staff, b.id AS build_id, b.image_ref, b.upload_id, s.object_key, s.tree_hash,
                g.regrade_batch_id
           FROM grading_runs g
           JOIN submissions s ON s.id = g.submission_id
           JOIN assignments a ON a.id = s.assignment_id
           JOIN assignment_builds b ON b.id = g.build_id
          WHERE g.id = $1",
        run
    )
    .fetch_optional(db)
    .await
}

/// One grading run by id.
pub async fn get_run(pool: &PgPool, run: i64) -> sqlx::Result<Option<GradingRun>> {
    select_runs!("WHERE id = $1", run)
        .fetch_optional(pool)
        .await?
        .map(GradingRun::try_from)
        .transpose()
}

/// A submission's runs, latest first (the first is the one shown).
pub async fn runs_for_submission(pool: &PgPool, submission: i64) -> sqlx::Result<Vec<GradingRun>> {
    select_runs!("WHERE submission_id = $1 ORDER BY id DESC", submission)
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(GradingRun::try_from)
        .collect()
}

/// The submission's latest graded run before `run`: what a regrade compares against.
pub async fn previous_graded_run(
    pool: &PgPool,
    submission: i64,
    run: i64,
) -> sqlx::Result<Option<GradingRun>> {
    select_runs!(
        "WHERE submission_id = $1 AND id < $2 AND status = 'graded' ORDER BY id DESC LIMIT 1",
        submission,
        run
    )
    .fetch_optional(pool)
    .await?
    .map(GradingRun::try_from)
    .transpose()
}

/// The submission's latest finished run before `run`: what staff see below a
/// run that's still queued or grading.
pub async fn earlier_finished_run(
    pool: &PgPool,
    submission: i64,
    run: i64,
) -> sqlx::Result<Option<GradingRun>> {
    select_runs!(
        "WHERE submission_id = $1 AND id < $2 AND status IN ('graded', 'error')
         ORDER BY id DESC LIMIT 1",
        submission,
        run
    )
    .fetch_optional(pool)
    .await?
    .map(GradingRun::try_from)
    .transpose()
}

/// What asking to regrade one submission did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegradeOne {
    /// Queued as `run`; `replaced` is a still-queued run of the same
    /// submission it took the place of.
    Queued { run: i64, replaced: Option<i64> },
    /// It's being graded right now.
    BeingGraded,
    /// The assignment has no current build.
    NoCurrentBuild,
}

/// Regrade one submission on its assignment's current build, at the priority
/// of new submissions (`by` asked). A still-queued run of the same submission
/// (from a batch, or its first) is dropped and its batch counts one fewer.
pub async fn regrade_one(
    pool: &PgPool,
    submission: &Submission,
    notify: Notify,
    by: i64,
) -> sqlx::Result<RegradeOne> {
    let mut tx = pool.begin().await?;
    let current = sqlx::query_scalar!(
        "SELECT current_build_id FROM assignments WHERE id = $1 FOR UPDATE",
        submission.assignment_id
    )
    .fetch_one(&mut *tx)
    .await?;
    let Some(build) = current else {
        return Ok(RegradeOne::NoCurrentBuild);
    };
    let grading = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM grading_runs WHERE submission_id = $1 AND status = 'grading') AS "b!""#,
        submission.id
    )
    .fetch_one(&mut *tx)
    .await?;
    if grading {
        return Ok(RegradeOne::BeingGraded);
    }
    let replaced = sqlx::query!(
        "SELECT g.id, g.regrade_batch_id FROM grading_runs g
          WHERE g.submission_id = $1 AND g.status = 'queued' ORDER BY g.id DESC LIMIT 1",
        submission.id
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(r) = &replaced {
        sqlx::query!("DELETE FROM run_queue WHERE grading_run_id = $1", r.id)
            .execute(&mut *tx)
            .await?;
        sqlx::query!("DELETE FROM grading_runs WHERE id = $1", r.id)
            .execute(&mut *tx)
            .await?;
        if let Some(batch) = r.regrade_batch_id {
            sqlx::query!(
                "UPDATE regrade_batches SET runs = runs - 1 WHERE id = $1",
                batch
            )
            .execute(&mut *tx)
            .await?;
        }
    }
    let batch = sqlx::query_scalar!(
        "INSERT INTO regrade_batches (assignment_id, build_id, notify, runs, scope, requested_by)
         VALUES ($1, $2, $3, 1, 'one', $4) RETURNING id",
        submission.assignment_id,
        build,
        notify.to_string(),
        by
    )
    .fetch_one(&mut *tx)
    .await?;
    let run = sqlx::query_scalar!(
        "INSERT INTO grading_runs (submission_id, build_id, reason, regrade_batch_id)
         VALUES ($1, $2, $3, $4) RETURNING id",
        submission.id,
        build,
        RunReason::Regrade.to_string(),
        batch
    )
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query!(
        "INSERT INTO run_queue (grading_run_id, priority) VALUES ($1, $2)",
        run,
        SUBMISSION_PRIORITY
    )
    .execute(&mut *tx)
    .await?;
    crate::db::queue::wake(&mut *tx).await?;
    tx.commit().await?;
    Ok(RegradeOne::Queued {
        run,
        replaced: replaced.map(|r| r.id),
    })
}

/// Every run grading in a Job: what reconcile adopts after a restart.
pub async fn grading_in_flight(pool: &PgPool) -> sqlx::Result<Vec<GradingRun>> {
    select_runs!("WHERE status = 'grading' ORDER BY id")
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(GradingRun::try_from)
        .collect()
}

fn decode(e: strum::ParseError) -> sqlx::Error {
    sqlx::Error::Decode(Box::new(e))
}

struct SubmissionRow {
    id: i64,
    assignment_id: i64,
    user_id: Option<i64>,
    student_id: Option<String>,
    user_email: Option<String>,
    submitted_by: Option<String>,
    staff: bool,
    counted_at: String,
    created_at: String,
    build_id: i64,
    source: String,
    tree_hash: String,
    object_key: String,
    size_bytes: i64,
    receipt: String,
    attempt_id: Option<i64>,
}

impl TryFrom<SubmissionRow> for Submission {
    type Error = sqlx::Error;

    fn try_from(row: SubmissionRow) -> sqlx::Result<Self> {
        Ok(Self {
            id: row.id,
            assignment_id: row.assignment_id,
            user_id: row.user_id,
            student_id: row.student_id,
            user_email: row.user_email,
            submitted_by: row.submitted_by,
            staff: row.staff,
            counted_at: row.counted_at,
            created_at: row.created_at,
            build_id: row.build_id,
            source: SubmissionSource::from_str(&row.source).map_err(decode)?,
            tree_hash: row.tree_hash,
            object_key: row.object_key,
            size_bytes: row.size_bytes,
            receipt: row.receipt,
            attempt_id: row.attempt_id,
        })
    }
}

struct RunRow {
    id: i64,
    submission_id: i64,
    build_id: i64,
    reason: String,
    regrade_batch_id: Option<i64>,
    status: String,
    isolation: Option<String>,
    job_name: Option<String>,
    score: Option<f64>,
    total: Option<f64>,
    results: Option<String>,
    problems: Vec<String>,
    error: Option<String>,
    error_kind: Option<String>,
    log_tail: Option<String>,
    changes: Option<String>,
    notify: bool,
}

impl TryFrom<RunRow> for GradingRun {
    type Error = sqlx::Error;

    fn try_from(row: RunRow) -> sqlx::Result<Self> {
        Ok(Self {
            id: row.id,
            submission_id: row.submission_id,
            build_id: row.build_id,
            reason: RunReason::from_str(&row.reason).map_err(decode)?,
            regrade_batch_id: row.regrade_batch_id,
            status: RunStatus::from_str(&row.status).map_err(decode)?,
            isolation: row
                .isolation
                .map(|i| Isolation::from_str(&i))
                .transpose()
                .map_err(decode)?,
            job_name: row.job_name,
            score: row.score,
            total: row.total,
            results: row.results,
            problems: row.problems,
            error: row.error,
            error_kind: row
                .error_kind
                .map(|k| ErrorKind::from_str(&k))
                .transpose()
                .map_err(decode)?,
            log_tail: row.log_tail,
            changes: row.changes,
            notify: row.notify,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::db::assignments::{finish_build, finish_validation, record_upload, start_build};
    use crate::db::queue::claim_next;
    use crate::{QueuedRun, ValidationStatus};

    /// [`record_submission`], expected to be taken.
    pub(crate) async fn record(pool: &PgPool, s: &NewSubmission<'_>) -> sqlx::Result<Accepted> {
        Ok(record_submission(pool, s).await?.expect("taken"))
    }

    /// An assignment with a current (validated) build; returns the build.
    /// Grade `run` (queued) with a score of `score` out of 10.
    async fn graded(pool: &PgPool, run: i64, score: f64) -> sqlx::Result<()> {
        let mut conn = pool.acquire().await?;
        start_grading(&mut conn, run, "job", Isolation::Isolated).await?;
        finish_run(
            pool,
            run,
            &RunOutcome {
                score: Some((score, 10.0)),
                results: Some("{}"),
                ..Default::default()
            },
        )
        .await?;
        Ok(())
    }

    #[sqlx::test]
    async fn outdated_results_are_regraded_and_one_regrade_replaces_its_queued_run(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        use crate::db::assignments::{outdated_count, regrade_outdated};

        let old = current_build(&pool, "ll", "img-a").await?;
        let s1 = submit(&pool, "s1", old).await?;
        let s2 = submit(&pool, "s2", old).await?;
        graded(&pool, s1.run_id, 7.0).await?;
        graded(&pool, s2.run_id, 9.0).await?;
        let a = sqlx::query_scalar!(
            "SELECT assignment_id FROM assignment_builds WHERE id = $1",
            old
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(
            outdated_count(&pool, a).await?,
            0,
            "graded on the current build"
        );

        // An identical rebuild still makes everyone's results outdated.
        let new = current_build(&pool, "ll", "img-a").await?;
        assert_ne!(new, old);
        assert_eq!(outdated_count(&pool, a).await?, 2);

        let prof = crate::db::accounts::upsert_user(&pool, "prof@ufl.edu", "").await?;
        assert_eq!(
            regrade_outdated(&pool, a, Notify::Changed, prof.id).await?,
            Some(2)
        );
        assert_eq!(
            outdated_count(&pool, a).await?,
            0,
            "queued on the current build"
        );

        let s1_sub = get_submission(&pool, s1.submission_id).await?.unwrap();
        let batch_run = latest_runs(&pool, &[s1_sub.id]).await?[0].id;
        let RegradeOne::Queued { run, replaced } =
            regrade_one(&pool, &s1_sub, Notify::Always, prof.id).await?
        else {
            panic!("expected a queued regrade");
        };
        assert_eq!(replaced, Some(batch_run), "its batch run is dropped");
        let runs: Vec<(String, i32)> = sqlx::query!(
            "SELECT scope, runs FROM regrade_batches WHERE assignment_id = $1 ORDER BY id",
            a
        )
        .fetch_all(&pool)
        .await?
        .into_iter()
        .map(|b| (b.scope, b.runs))
        .collect();
        assert_eq!(runs, [("outdated".into(), 1), ("one".into(), 1)]);
        let priority = sqlx::query_scalar!(
            "SELECT priority FROM run_queue WHERE grading_run_id = $1",
            run
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!(priority, SUBMISSION_PRIORITY, "ahead of batch regrades");

        let earlier = earlier_finished_run(&pool, s1_sub.id, run).await?.unwrap();
        assert_eq!((earlier.id, earlier.build_id), (s1.run_id, old));
        Ok(())
    }

    #[sqlx::test]
    async fn a_submission_being_graded_isnt_regraded(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let s1 = submit(&pool, "s1", build).await?;
        let mut conn = pool.acquire().await?;
        start_grading(&mut conn, s1.run_id, "job", Isolation::Isolated).await?;
        let prof = crate::db::accounts::upsert_user(&pool, "prof@ufl.edu", "").await?;
        let sub = get_submission(&pool, s1.submission_id).await?.unwrap();
        assert_eq!(
            regrade_one(&pool, &sub, Notify::Never, prof.id).await?,
            RegradeOne::BeingGraded
        );
        Ok(())
    }

    async fn kinds(pool: &PgPool, a: i64, user: i64) -> sqlx::Result<Vec<String>> {
        Ok(crate::db::history::for_student(pool, a, user)
            .await?
            .into_iter()
            .rev()
            .map(|h| h.kind.to_string())
            .collect())
    }

    #[sqlx::test]
    async fn an_earlier_counted_time_still_counts_and_a_newer_arrival_ends_it(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let first = submit(&pool, "s1", build).await?;
        let second = submit(&pool, "s1", build).await?;
        let a = get_submission(&pool, first.submission_id).await?.unwrap();
        let user = a.user_id.unwrap();
        let ta = crate::db::accounts::upsert_user(&pool, "ta@ufl.edu", "").await?;

        // Moving the first one earlier keeps it earlier: it counts by activation.
        let done = retime(&pool, &a, Some("2026-01-01T10:00:00Z"), ta.id).await?;
        assert_eq!(done.to, "2026-01-01T10:00:00Z");
        assert!(
            done.activated,
            "the second is later, so the first was activated"
        );
        let c = counting_for(&pool, a.assignment_id, user).await?.unwrap();
        assert_eq!(
            (c.submission_id, c.activated_by.as_deref()),
            (first.submission_id, Some("ta@ufl.edu"))
        );
        // Back to when it arrived: it already counts, so nothing more.
        let back = retime(&pool, &a, None, ta.id).await?;
        assert!(!back.activated);

        // A newer arrival ends the activation.
        let third = submit(&pool, "s1", build).await?;
        let c = counting_for(&pool, a.assignment_id, user).await?.unwrap();
        assert_eq!(
            (c.submission_id, c.activated_by),
            (third.submission_id, None)
        );
        assert_eq!(
            kinds(&pool, a.assignment_id, user).await?,
            [
                "arrived",
                "arrived",
                "retimed",
                "activated",
                "retimed",
                "arrived",
                "activation_ended"
            ]
        );
        let _ = second;
        let changed = crate::db::history::retimed_by(&pool, &[first.submission_id]).await?;
        assert_eq!(changed[&first.submission_id], "ta@ufl.edu");
        Ok(())
    }

    #[sqlx::test]
    async fn a_submission_sent_for_a_student_at_an_earlier_time_counts(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let mine = submit(&pool, "s1", build).await?;
        let s = get_submission(&pool, mine.submission_id).await?.unwrap();
        let ta = crate::db::accounts::upsert_user(&pool, "ta@ufl.edu", "").await?;
        let sent = record(
            &pool,
            &NewSubmission {
                assignment_id: s.assignment_id,
                user_id: s.user_id.unwrap(),
                submitted_by: Some(ta.id),
                staff: false,
                counted_at: Some("2026-01-01T09:00:00Z"),
                build_id: build,
                source: SubmissionSource::Upload,
                tree_hash: "t2",
                object_key: "k2",
                size_bytes: 1,
                receipt: "{}",
                activate: true,
                attempt: true,
            },
        )
        .await?;
        let c = counting_for(&pool, s.assignment_id, s.user_id.unwrap())
            .await?
            .unwrap();
        assert_eq!(
            c.submission_id, sent.submission_id,
            "it counts despite the time"
        );
        let history =
            crate::db::history::for_student(&pool, s.assignment_id, s.user_id.unwrap()).await?;
        assert_eq!(history[0].kind, crate::db::history::HistoryKind::Activated);
        assert_eq!(
            history[1].actor.as_deref(),
            Some("ta@ufl.edu"),
            "it arrived from the TA"
        );
        Ok(())
    }

    #[sqlx::test]
    async fn undo_puts_back_what_counted_and_drops_an_unstarted_regrade(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let first = submit(&pool, "s1", build).await?;
        graded(&pool, first.run_id, 5.0).await?;
        let latest = submit(&pool, "s1", build).await?;
        graded(&pool, latest.run_id, 8.0).await?;
        let s = get_submission(&pool, first.submission_id).await?.unwrap();
        let user = s.user_id.unwrap();
        let ta = crate::db::accounts::upsert_user(&pool, "ta@ufl.edu", "").await?;
        activate(&pool, &s, ta.id).await?;
        let RegradeOne::Queued { run, .. } = regrade_one(&pool, &s, Notify::Never, ta.id).await?
        else {
            panic!("expected a queued regrade");
        };
        assert!(undo_activation(&pool, s.assignment_id, user, None, Some(run), ta.id).await?);
        let c = counting_for(&pool, s.assignment_id, user).await?.unwrap();
        assert_eq!(
            (c.submission_id, c.activated_by),
            (latest.submission_id, None)
        );
        assert!(get_run(&pool, run).await?.is_none(), "the regrade is gone");

        // A regrade that finishes says what changed, and who asked.
        let RegradeOne::Queued { run, .. } = regrade_one(&pool, &s, Notify::Changed, ta.id).await?
        else {
            panic!("expected a queued regrade");
        };
        graded(&pool, run, 7.0).await?;
        let h = crate::db::history::for_student(&pool, s.assignment_id, user).await?;
        assert_eq!(h[0].kind, crate::db::history::HistoryKind::Regraded);
        assert_eq!(h[0].actor.as_deref(), Some("ta@ufl.edu"));
        assert!(
            h[0].details.contains(r#""before_score": 5"#)
                && h[0].details.contains(r#""score": 7"#)
                && h[0].details.contains(r#""tell": "changed""#),
            "{}",
            h[0].details
        );
        Ok(())
    }

    pub(crate) async fn current_build(pool: &PgPool, slug: &str, image: &str) -> sqlx::Result<i64> {
        let a = crate::db::test_assignment(pool, slug).await?;
        let up = record_upload(
            pool,
            a.id,
            image,
            &format!("assignments/c/{slug}/{image}.tgz"),
            1,
        )
        .await?;
        let build = start_build(pool, &crate::db::test_build(&up, image, "reg/a:1")).await?;
        finish_build(pool, build, true, None).await?;
        finish_validation(pool, build, ValidationStatus::Skipped, None, &[]).await?;
        Ok(build)
    }

    /// A submission by `student` (a user named `<student>@ufl.edu`) against
    /// `build` (of its assignment).
    pub(crate) async fn submit(pool: &PgPool, student: &str, build: i64) -> sqlx::Result<Accepted> {
        let user =
            crate::db::accounts::upsert_user(pool, &format!("{student}@ufl.edu"), "").await?;
        let assignment = sqlx::query_scalar!(
            "SELECT assignment_id FROM assignment_builds WHERE id = $1",
            build
        )
        .fetch_one(pool)
        .await?;
        record(
            pool,
            &NewSubmission {
                assignment_id: assignment,
                user_id: user.id,
                submitted_by: None,
                staff: false,
                counted_at: None,
                build_id: build,
                source: SubmissionSource::Upload,
                tree_hash: "t",
                object_key: "submissions/ll/t.tgz",
                size_bytes: 10,
                receipt: r#"{"files": ["linked_list.py"]}"#,
                activate: false,
                attempt: true,
            },
        )
        .await
    }

    #[sqlx::test]
    async fn a_submission_queues_its_first_run(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let acc = submit(&pool, "s1", build).await?;

        let sub = get_submission(&pool, acc.submission_id).await?.unwrap();
        assert_eq!(
            (sub.build_id, sub.source),
            (build, SubmissionSource::Upload)
        );
        assert!(sub.receipt.contains("linked_list.py"));
        let runs = runs_for_submission(&pool, acc.submission_id).await?;
        assert_eq!(runs.len(), 1);
        assert_eq!(
            (runs[0].id, runs[0].status, runs[0].reason),
            (acc.run_id, RunStatus::Queued, RunReason::Submission)
        );
        let s1 = crate::db::accounts::user_by_email(&pool, "s1@ufl.edu")
            .await?
            .unwrap();
        assert_eq!(
            submissions_for_user(&pool, sub.assignment_id, s1.id).await?,
            [sub]
        );

        let mut conn = pool.acquire().await?;
        assert_eq!(
            claim_next(&mut conn).await?,
            Some(QueuedRun::Grading(acc.run_id))
        );
        Ok(())
    }

    #[sqlx::test]
    async fn users_submissions_carry_who_and_when(pool: PgPool) -> sqlx::Result<()> {
        use crate::db::accounts::upsert_user;
        let build = current_build(&pool, "ll", "img-a").await?;
        let a = sqlx::query_scalar!(
            "SELECT assignment_id FROM assignment_builds WHERE id = $1",
            build
        )
        .fetch_one(&pool)
        .await?;
        let alice = upsert_user(&pool, "alice@ufl.edu", "").await?;
        let prof = upsert_user(&pool, "prof@ufl.edu", "").await?;
        let new = |by: Option<i64>, at: Option<&'static str>| NewSubmission {
            assignment_id: a,
            user_id: alice.id,
            submitted_by: by,
            staff: false,
            counted_at: at,
            build_id: build,
            source: SubmissionSource::Upload,
            tree_hash: "t",
            object_key: "k",
            size_bytes: 1,
            receipt: "{}",
            activate: false,
            attempt: true,
        };
        let own = record(&pool, &new(None, None)).await?;
        // A fix on her behalf, counted before her own.
        let fix = record(
            &pool,
            &new(Some(prof.id), Some("2026-09-08T23:41:00-04:00")),
        )
        .await?;
        let mine = submissions_for_user(&pool, a, alice.id).await?;
        assert_eq!(
            mine.iter().map(|s| s.id).collect::<Vec<_>>(),
            [own.submission_id, fix.submission_id],
            "latest by counted time"
        );
        let f = &mine[1];
        assert_eq!(
            (
                f.user_email.as_deref(),
                f.submitted_by.as_deref(),
                f.counted_at.as_str()
            ),
            (
                Some("alice@ufl.edu"),
                Some("prof@ufl.edu"),
                "2026-09-09T03:41:00.000000Z"
            )
        );
        assert_ne!(f.counted_at, f.created_at);
        // Counted to the microsecond: "at their last time" ties exactly, and the
        // later submission comes first.
        let again = record(
            &pool,
            &NewSubmission {
                counted_at: Some(mine[0].counted_at.as_str()),
                ..new(Some(prof.id), None)
            },
        )
        .await?;
        assert_eq!(
            submissions_for_user(&pool, a, alice.id).await?[0].id,
            again.submission_id
        );
        assert!(submissions_for_user(&pool, a, prof.id).await?.is_empty());

        let both = sqlx::query!(
            "INSERT INTO submissions (assignment_id, user_id, student_id, build_id, source, tree_hash, object_key, size_bytes)
             VALUES ($1, $2, 's', $3, 'upload', 't', 'k', 1)",
            a,
            alice.id,
            build
        )
        .execute(&pool)
        .await;
        assert!(both.is_err(), "a user or a student id, not both");
        Ok(())
    }

    #[sqlx::test]
    async fn an_activated_submission_counts_until_a_newer_one_arrives(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        use crate::db::accounts::upsert_user;
        let build = current_build(&pool, "ll", "img-a").await?;
        let a = sqlx::query_scalar!(
            "SELECT assignment_id FROM assignment_builds WHERE id = $1",
            build
        )
        .fetch_one(&pool)
        .await?;
        let alice = upsert_user(&pool, "alice@ufl.edu", "").await?;
        let ta = upsert_user(&pool, "ta@ufl.edu", "").await?;
        let new = || NewSubmission {
            assignment_id: a,
            user_id: alice.id,
            submitted_by: None,
            staff: false,
            counted_at: None,
            build_id: build,
            source: SubmissionSource::Upload,
            tree_hash: "t",
            object_key: "k",
            size_bytes: 1,
            receipt: "{}",
            activate: false,
            attempt: true,
        };
        let first = record(&pool, &new()).await?;
        let second = record(&pool, &new()).await?;
        let counts = |pool: PgPool| async move { counting_for(&pool, a, alice.id).await };
        assert_eq!(
            counts(pool.clone()).await?.unwrap().submission_id,
            second.submission_id
        );

        let earlier = get_submission(&pool, first.submission_id).await?.unwrap();
        activate(&pool, &earlier, ta.id).await?;
        let c = counts(pool.clone()).await?.unwrap();
        assert_eq!(
            (c.submission_id, c.activated_by.as_deref()),
            (first.submission_id, Some("ta@ufl.edu"))
        );
        assert_eq!(
            latest_runs(&pool, &[first.submission_id]).await?[0].id,
            first.run_id
        );

        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let third = record(&pool, &new()).await?;
        let c = counts(pool.clone()).await?.unwrap();
        assert_eq!(
            (c.submission_id, c.activated_by),
            (third.submission_id, None),
            "newer wins again"
        );

        activate(&pool, &earlier, ta.id).await?;
        assert!(deactivate(&pool, a, alice.id, ta.id).await?);
        assert_eq!(
            counts(pool.clone()).await?.unwrap().submission_id,
            third.submission_id
        );
        assert_eq!(
            submissions_by_id(&pool, &[first.submission_id, third.submission_id])
                .await?
                .len(),
            2
        );
        Ok(())
    }

    /// Set the course's policy edits of `build`'s assignment.
    async fn course_policy(pool: &PgPool, build: i64, json: &str) -> sqlx::Result<i64> {
        sqlx::query_scalar!(
            "UPDATE assignments SET policy_overrides = $2::text::jsonb
              WHERE id = (SELECT assignment_id FROM assignment_builds WHERE id = $1)
             RETURNING id",
            build,
            json
        )
        .fetch_one(pool)
        .await
    }

    async fn counts(pool: &PgPool, a: i64, student: &str) -> sqlx::Result<Counting> {
        let user = crate::db::accounts::user_by_email(pool, &format!("{student}@ufl.edu"))
            .await?
            .unwrap();
        Ok(counting_for(pool, a, user.id).await?.unwrap())
    }

    #[sqlx::test]
    async fn latest_counts_the_last_and_highest_the_best_score(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let a = course_policy(&pool, build, "{}").await?;
        let first = submit(&pool, "s1", build).await?;
        graded(&pool, first.run_id, 9.0).await?;
        let second = submit(&pool, "s1", build).await?;
        graded(&pool, second.run_id, 4.0).await?;
        let c = counts(&pool, a, "s1").await?;
        assert_eq!(
            (c.submission_id, c.rule),
            (second.submission_id, Rule::Latest)
        );

        course_policy(&pool, build, r#"{"which_attempt_counts": "highest"}"#).await?;
        let c = counts(&pool, a, "s1").await?;
        assert_eq!(
            (c.submission_id, c.rule, c.activated_by),
            (first.submission_id, Rule::Highest, None)
        );

        // A student's own rule is over the course's.
        let s1 = crate::db::accounts::user_by_email(&pool, "s1@ufl.edu")
            .await?
            .unwrap();
        let prof = crate::db::accounts::upsert_user(&pool, "prof@ufl.edu", "").await?;
        crate::db::policies::set(
            &pool,
            a,
            s1.id,
            r#"{"which_attempt_counts": "latest"}"#,
            "",
            prof.id,
        )
        .await?;
        assert_eq!(
            counts(&pool, a, "s1").await?.submission_id,
            second.submission_id
        );
        Ok(())
    }

    #[sqlx::test]
    async fn under_highest_a_tie_goes_to_the_later_and_one_being_graded_waits(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let a = course_policy(&pool, build, r#"{"which_attempt_counts": "highest"}"#).await?;
        let first = submit(&pool, "s1", build).await?;
        graded(&pool, first.run_id, 7.0).await?;
        let second = submit(&pool, "s1", build).await?;
        assert_eq!(
            counts(&pool, a, "s1").await?.submission_id,
            first.submission_id,
            "the second doesn't count until it's graded"
        );
        graded(&pool, second.run_id, 7.0).await?;
        let third = submit(&pool, "s1", build).await?;
        graded(&pool, third.run_id, 6.0).await?;
        assert_eq!(
            counts(&pool, a, "s1").await?.submission_id,
            second.submission_id,
            "7 and 7: the later"
        );
        Ok(())
    }

    /// How long the counting reads take for a large class: 300 students × 20
    /// submissions, runs graded, errored, queued, grading and regraded. Run
    /// with `cargo test -p pedagog-store --all-features -- --ignored
    /// --nocapture counting_reads_for_a_large_class`.
    #[sqlx::test]
    #[ignore = "a measurement, not a check"]
    async fn counting_reads_for_a_large_class(pool: PgPool) -> sqlx::Result<()> {
        use crate::db::assignments::outdated_count;
        use std::time::{Duration, Instant};

        let build = current_build(&pool, "ll", "img-a").await?;
        let a = course_policy(&pool, build, r#"{"which_attempt_counts": "highest"}"#).await?;
        sqlx::query(
            "INSERT INTO users (email, given_name, family_name)
             SELECT 's' || n || '@ufl.edu', 'S', 'N' || n FROM generate_series(1, 300) n",
        )
        .execute(&pool)
        .await?;
        sqlx::query(
            "INSERT INTO submissions (assignment_id, user_id, build_id, source, tree_hash,
                                      object_key, size_bytes, counted_at)
             SELECT $1, u.id, $2, 'upload', 't', 'k', 1, now() - (k || ' minutes')::interval
               FROM users u, generate_series(1, 20) k WHERE u.email LIKE 's%@ufl.edu'",
        )
        .bind(a)
        .bind(build)
        .execute(&pool)
        .await?;
        // Mixed states by id: graded, couldn't be graded, queued, grading.
        sqlx::query(
            "INSERT INTO grading_runs (submission_id, build_id, reason, status, score, total)
             SELECT s.id, $2, 'submission',
                    CASE WHEN s.id % 10 < 7 THEN 'graded' WHEN s.id % 10 < 9 THEN 'error'
                         WHEN s.id % 20 = 9 THEN 'queued' ELSE 'grading' END,
                    CASE WHEN s.id % 10 < 7 THEN (s.id * 7) % 11 END,
                    CASE WHEN s.id % 10 < 7 THEN 10 END
               FROM submissions s WHERE s.assignment_id = $1",
        )
        .bind(a)
        .bind(build)
        .execute(&pool)
        .await?;
        // A fifth graded again: a second, newer run.
        sqlx::query(
            "INSERT INTO grading_runs (submission_id, build_id, reason, status, score, total)
             SELECT s.id, $2, 'submission', 'graded', (s.id * 3) % 11, 10
               FROM submissions s WHERE s.assignment_id = $1 AND s.id % 5 = 0",
        )
        .bind(a)
        .bind(build)
        .execute(&pool)
        .await?;
        sqlx::query("ANALYZE").execute(&pool).await?;
        let one = crate::db::accounts::user_by_email(&pool, "s150@ufl.edu")
            .await?
            .unwrap();

        async fn median<F: std::future::Future<Output = sqlx::Result<usize>>>(
            mut f: impl FnMut() -> F,
        ) -> sqlx::Result<(Duration, usize)> {
            let mut times = Vec::new();
            let mut n = 0;
            for _ in 0..7 {
                let t = Instant::now();
                n = f().await?;
                times.push(t.elapsed());
            }
            times.sort();
            Ok((times[3], n))
        }
        let all = median(|| async { Ok(counting(&pool, a).await?.len()) }).await?;
        let mine =
            median(|| async { Ok(usize::from(counting_for(&pool, a, one.id).await?.is_some())) })
                .await?;
        current_build(&pool, "ll", "img-b").await?;
        let outdated =
            median(|| async { Ok(usize::try_from(outdated_count(&pool, a).await?).unwrap()) })
                .await?;
        println!("counting (the class, {} students): {:?}", all.1, all.0);
        println!("counting_for (one student): {:?}", mine.0);
        println!(
            "outdated_count (regrade scope, {} runs): {:?}",
            outdated.1, outdated.0
        );
        assert_eq!(all.1, 300);
        Ok(())
    }

    #[sqlx::test]
    async fn under_highest_with_nothing_graded_yet_the_latest_counts(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let a = course_policy(&pool, build, r#"{"which_attempt_counts": "highest"}"#).await?;
        submit(&pool, "s1", build).await?;
        let second = submit(&pool, "s1", build).await?;
        let mut conn = pool.acquire().await?;
        start_grading(&mut conn, second.run_id, "job", Isolation::Isolated).await?;
        let c = counts(&pool, a, "s1").await?;
        assert_eq!(
            (c.submission_id, c.rule),
            (second.submission_id, Rule::Highest),
            "queued and grading: the latest stands until one finishes"
        );
        Ok(())
    }

    #[sqlx::test]
    async fn under_highest_one_that_couldnt_be_graded_counts_as_zero(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let a = course_policy(&pool, build, r#"{"which_attempt_counts": "highest"}"#).await?;
        let first = submit(&pool, "s1", build).await?;
        graded(&pool, first.run_id, 0.0).await?;
        let second = submit(&pool, "s1", build).await?;
        abandon_run(&pool, second.run_id, "no plan").await?;
        assert_eq!(
            counts(&pool, a, "s1").await?.submission_id,
            second.submission_id,
            "0 and 0: the later"
        );
        let third = submit(&pool, "s1", build).await?;
        graded(&pool, third.run_id, 1.0).await?;
        let fourth = submit(&pool, "s1", build).await?;
        abandon_run(&pool, fourth.run_id, "no plan").await?;
        assert_eq!(
            counts(&pool, a, "s1").await?.submission_id,
            third.submission_id
        );
        Ok(())
    }

    #[sqlx::test]
    async fn under_highest_an_activation_lasts_until_a_newer_arrival(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let a = course_policy(&pool, build, r#"{"which_attempt_counts": "highest"}"#).await?;
        let best = submit(&pool, "s1", build).await?;
        graded(&pool, best.run_id, 9.0).await?;
        let low = submit(&pool, "s1", build).await?;
        graded(&pool, low.run_id, 2.0).await?;
        let ta = crate::db::accounts::upsert_user(&pool, "ta@ufl.edu", "").await?;
        activate(
            &pool,
            &get_submission(&pool, low.submission_id).await?.unwrap(),
            ta.id,
        )
        .await?;
        let c = counts(&pool, a, "s1").await?;
        assert_eq!(
            (c.submission_id, c.activated_by.as_deref()),
            (low.submission_id, Some("ta@ufl.edu"))
        );

        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        let newer = submit(&pool, "s1", build).await?;
        graded(&pool, newer.run_id, 5.0).await?;
        let c = counts(&pool, a, "s1").await?;
        assert_eq!(
            (c.submission_id, c.activated_by),
            (best.submission_id, None),
            "the rule picks again across all of them"
        );
        Ok(())
    }

    #[sqlx::test]
    async fn sent_for_a_student_under_highest_it_counts_by_activation(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let a = course_policy(&pool, build, r#"{"which_attempt_counts": "highest"}"#).await?;
        let own = submit(&pool, "s1", build).await?;
        graded(&pool, own.run_id, 9.0).await?;
        let s1 = crate::db::accounts::user_by_email(&pool, "s1@ufl.edu")
            .await?
            .unwrap();
        let ta = crate::db::accounts::upsert_user(&pool, "ta@ufl.edu", "").await?;
        let sent = record(
            &pool,
            &NewSubmission {
                assignment_id: a,
                user_id: s1.id,
                submitted_by: Some(ta.id),
                staff: false,
                counted_at: None,
                build_id: build,
                source: SubmissionSource::Upload,
                tree_hash: "t2",
                object_key: "k2",
                size_bytes: 1,
                receipt: "{}",
                activate: true,
                attempt: true,
            },
        )
        .await?;
        let c = counts(&pool, a, "s1").await?;
        assert_eq!(
            (c.submission_id, c.activated_by.as_deref()),
            (sent.submission_id, Some("ta@ufl.edu"))
        );
        Ok(())
    }

    #[sqlx::test]
    async fn a_students_own_upload_past_their_attempts_is_refused(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let a = course_policy(&pool, build, r#"{"attempts": 2}"#).await?;
        submit(&pool, "s1", build).await?;
        submit(&pool, "s1", build).await?;
        let s1 = crate::db::accounts::user_by_email(&pool, "s1@ufl.edu")
            .await?
            .unwrap();
        let own = NewSubmission {
            assignment_id: a,
            user_id: s1.id,
            submitted_by: None,
            staff: false,
            counted_at: None,
            build_id: build,
            source: SubmissionSource::Upload,
            tree_hash: "t",
            object_key: "k",
            size_bytes: 1,
            receipt: "{}",
            activate: false,
            attempt: true,
        };
        let refused = Refused("you've used all 2 of your attempts".into());
        assert_eq!(record_submission(&pool, &own).await?, Err(refused.clone()));
        assert_eq!(
            used_every_attempt(&pool, a, s1.id).await?,
            Some(refused.0.clone())
        );
        assert_eq!(submissions_for_user(&pool, a, s1.id).await?.len(), 2);
        assert!(
            used_every_attempt(
                &pool,
                a,
                crate::db::accounts::upsert_user(&pool, "s2@ufl.edu", "")
                    .await?
                    .id
            )
            .await?
            .is_none(),
            "another student has theirs"
        );

        // Staff sending one for them isn't refused; it's an attempt too.
        let ta = crate::db::accounts::upsert_user(&pool, "ta@ufl.edu", "").await?;
        let sent = NewSubmission {
            submitted_by: Some(ta.id),
            ..own.clone()
        };
        assert!(record_submission(&pool, &sent).await?.is_ok());
        assert_eq!(attempts_used(&pool, a, s1.id).await?, 3);
        // One staff say isn't an attempt: taken, and it uses none.
        let not_one = NewSubmission {
            attempt: false,
            ..sent.clone()
        };
        assert!(record_submission(&pool, &not_one).await?.is_ok());
        assert_eq!(attempts_used(&pool, a, s1.id).await?, 3);

        // Their own limit is over the course's.
        crate::db::policies::set(&pool, a, s1.id, r#"{"attempts": 4}"#, "extra", ta.id).await?;
        assert!(record_submission(&pool, &own).await?.is_ok(), "the 4th");
        assert_eq!(
            record_submission(&pool, &own).await?,
            Err(Refused("you've used all 4 of your attempts".into()))
        );
        Ok(())
    }

    #[sqlx::test]
    async fn a_workspace_attempt_takes_its_submissions_and_no_more(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        use crate::db::sessions::tests::{starting, student, workspace};
        let (a, build) =
            workspace(&pool, r#"{"workspace": {"submissions_per_attempt": 2}}"#).await?;
        let alice = student(&pool, "alice").await?;
        crate::db::sessions::start(&pool, &starting(a, alice, build, "aaaa"))
            .await?
            .expect("started");
        let attempt = sqlx::query_scalar!("SELECT id FROM attempts WHERE user_id = $1", alice)
            .fetch_one(&pool)
            .await?;
        let own = NewSubmission {
            assignment_id: a,
            user_id: alice,
            submitted_by: None,
            staff: false,
            counted_at: None,
            build_id: build,
            source: SubmissionSource::Workspace,
            tree_hash: "t",
            object_key: "k",
            size_bytes: 1,
            receipt: "{}",
            activate: false,
            attempt: true,
        };
        for _ in 0..2 {
            assert!(
                record_workspace_submission(&pool, &own, attempt)
                    .await?
                    .is_ok()
            );
        }
        assert_eq!(
            record_workspace_submission(&pool, &own, attempt).await?,
            Err(Refused(
                "you've submitted 2 times this attempt, which is all it takes".into()
            ))
        );
        assert_eq!(submissions_of_attempt(&pool, attempt).await?, 2);
        assert_eq!(
            attempts_used(&pool, a, alice).await?,
            0,
            "a workspace submission isn't an attempt of its own"
        );
        let kept = submissions_for_user(&pool, a, alice).await?;
        assert!(
            kept.iter()
                .all(|s| s.attempt_id == Some(attempt) && s.source == SubmissionSource::Workspace)
        );
        Ok(())
    }

    #[sqlx::test]
    async fn an_upload_ignores_the_within_attempt_rule(pool: PgPool) -> sqlx::Result<()> {
        use crate::db::assignments::outdated_count;

        let build = current_build(&pool, "ll", "img-a").await?;
        let a = course_policy(
            &pool,
            build,
            r#"{"which_attempt_counts": "latest", "workspace": {"which_submission_counts": "highest"}}"#,
        )
        .await?;
        let best = submit(&pool, "s1", build).await?;
        graded(&pool, best.run_id, 9.0).await?;
        let latest = submit(&pool, "s1", build).await?;
        graded(&pool, latest.run_id, 2.0).await?;
        assert_eq!(
            counts(&pool, a, "s1").await?.submission_id,
            latest.submission_id
        );
        current_build(&pool, "ll", "img-a").await?;
        assert_eq!(outdated_count(&pool, a).await?, 1, "only what counts");
        Ok(())
    }

    #[sqlx::test]
    async fn under_highest_a_regrade_covers_every_graded_submission(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        use crate::db::assignments::{outdated_count, regrade_outdated};

        let old = current_build(&pool, "ll", "img-a").await?;
        let a = course_policy(&pool, old, r#"{"which_attempt_counts": "highest"}"#).await?;
        for score in [3.0, 8.0, 5.0] {
            let s = submit(&pool, "s1", old).await?;
            graded(&pool, s.run_id, score).await?;
        }
        let other = submit(&pool, "s2", old).await?;
        graded(&pool, other.run_id, 1.0).await?;
        let grading = submit(&pool, "s2", old).await?;

        current_build(&pool, "ll", "img-a").await?;
        assert_eq!(
            outdated_count(&pool, a).await?,
            4,
            "s1's three and s2's graded one, not the one still grading"
        );
        let prof = crate::db::accounts::upsert_user(&pool, "prof@ufl.edu", "").await?;
        assert_eq!(
            regrade_outdated(&pool, a, Notify::Never, prof.id).await?,
            Some(4)
        );
        assert_eq!(
            runs_for_submission(&pool, grading.submission_id)
                .await?
                .len(),
            1
        );

        // Under latest, only what counts.
        let b = current_build(&pool, "hw", "img-b").await?;
        let latest = course_policy(&pool, b, "{}").await?;
        for score in [3.0, 8.0] {
            let s = submit(&pool, "s1", b).await?;
            graded(&pool, s.run_id, score).await?;
        }
        current_build(&pool, "hw", "img-b").await?;
        assert_eq!(outdated_count(&pool, latest).await?, 1);
        Ok(())
    }

    #[sqlx::test]
    async fn runs_finish_once_and_only_from_grading(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let acc = submit(&pool, "s1", build).await?;
        let graded = RunOutcome {
            score: Some((7.5, 10.0)),
            results: Some(r#"{"summary": {"score": 7.5, "total": 10}}"#),
            ..Default::default()
        };
        assert!(
            !finish_run(&pool, acc.run_id, &graded).await?,
            "still queued"
        );

        let mut conn = pool.acquire().await?;
        assert!(start_grading(&mut conn, acc.run_id, "grade-1", Isolation::Isolated).await?);
        assert!(!start_grading(&mut conn, acc.run_id, "grade-1", Isolation::Isolated).await?);
        assert_eq!(grading_in_flight(&pool).await?.len(), 1);
        assert!(finish_run(&pool, acc.run_id, &graded).await?);
        assert!(!finish_run(&pool, acc.run_id, &RunOutcome::default()).await?);

        let run = get_run(&pool, acc.run_id).await?.unwrap();
        assert_eq!(run.status, RunStatus::Graded);
        assert_eq!((run.score, run.total), (Some(7.5), Some(10.0)));
        assert_eq!(run.isolation, Some(Isolation::Isolated));
        assert!(grading_in_flight(&pool).await?.is_empty());
        Ok(())
    }

    #[sqlx::test]
    async fn run_context_joins_submission_and_build(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let acc = submit(&pool, "s1", build).await?;
        let ctx = run_context(&pool, acc.run_id).await?.unwrap();
        assert_eq!(
            (
                ctx.submission_id,
                ctx.build_id,
                ctx.course_id.as_str(),
                ctx.slug.as_str()
            ),
            (acc.submission_id, build, "c", "ll")
        );
        assert_eq!(
            (ctx.image_ref.as_str(), ctx.tree_hash.as_str()),
            ("reg/a:1", "t")
        );
        assert_eq!(run_context(&pool, 999).await?, None);
        Ok(())
    }

    #[sqlx::test]
    async fn errors_keep_no_results(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let acc = submit(&pool, "s1", build).await?;
        let mut conn = pool.acquire().await?;
        start_grading(&mut conn, acc.run_id, "grade-1", Isolation::InProcess).await?;
        let problems = vec!["results.yaml is missing".to_string()];
        let outcome = RunOutcome {
            problems: &problems,
            error: Some("timed out"),
            error_kind: Some(ErrorKind::Timeout),
            log_tail: Some("Killed"),
            ..Default::default()
        };
        finish_run(&pool, acc.run_id, &outcome).await?;
        let run = get_run(&pool, acc.run_id).await?.unwrap();
        assert_eq!(run.status, RunStatus::Error);
        assert_eq!(run.results, None);
        assert_eq!(run.problems, problems);
        assert_eq!(run.log_tail.as_deref(), Some("Killed"));
        assert_eq!(run.error_kind, Some(ErrorKind::Timeout));
        Ok(())
    }

    #[sqlx::test]
    async fn a_run_that_couldnt_load_is_an_error_that_keeps_its_results(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let acc = submit(&pool, "s1", build).await?;
        let mut conn = pool.acquire().await?;
        start_grading(&mut conn, acc.run_id, "grade-1", Isolation::InProcess).await?;
        let results =
            r#"{"run": {"status": "error", "output-sanitized": "a.py, line 2: SyntaxError"}}"#;
        let outcome = RunOutcome {
            results: Some(results),
            error_kind: Some(ErrorKind::Load),
            ..Default::default()
        };
        finish_run(&pool, acc.run_id, &outcome).await?;
        let run = get_run(&pool, acc.run_id).await?.unwrap();
        assert_eq!(run.status, RunStatus::Error);
        assert!(run.results.is_some_and(|r| r.contains("SyntaxError")));
        Ok(())
    }

    #[sqlx::test]
    async fn abandoned_runs_end_as_errors_once(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let acc = submit(&pool, "s1", build).await?;
        assert!(abandon_run(&pool, acc.run_id, "couldn't start: no plan").await?);
        assert!(!abandon_run(&pool, acc.run_id, "again").await?);
        let run = get_run(&pool, acc.run_id).await?.unwrap();
        assert_eq!(run.status, RunStatus::Error);
        assert_eq!(run.error.as_deref(), Some("couldn't start: no plan"));
        assert_eq!(run.error_kind, Some(ErrorKind::Internal));
        Ok(())
    }

    #[sqlx::test]
    async fn batch_notify_reads_the_batch(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let batch = sqlx::query!(
            "INSERT INTO regrade_batches (assignment_id, build_id, notify, runs)
             SELECT assignment_id, id, 'changed', 0 FROM assignment_builds WHERE id = $1 RETURNING id",
            build
        )
        .fetch_one(&pool)
        .await?
        .id;
        assert_eq!(batch_notify(&pool, batch).await?, Some(Notify::Changed));
        assert_eq!(batch_notify(&pool, batch + 1).await?, None);
        Ok(())
    }

    #[sqlx::test]
    async fn a_builds_graded_results_come_from_a_graded_run(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let failed = submit(&pool, "s1", build).await?;
        abandon_run(&pool, failed.run_id, "no plan").await?;
        assert_eq!(graded_results_on(&pool, build).await?, None, "errors don't");
        let ok = submit(&pool, "s2", build).await?;
        graded(&pool, ok.run_id, 4.0).await?;
        assert_eq!(
            graded_results_on(&pool, build).await?.as_deref(),
            Some("{}")
        );
        Ok(())
    }

    #[sqlx::test]
    async fn previous_graded_run_skips_errors(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let acc = submit(&pool, "s1", build).await?;
        let mut conn = pool.acquire().await?;
        start_grading(&mut conn, acc.run_id, "g", Isolation::Isolated).await?;
        let graded = RunOutcome {
            score: Some((5.0, 10.0)),
            results: Some("{}"),
            ..Default::default()
        };
        finish_run(&pool, acc.run_id, &graded).await?;
        assert_eq!(
            previous_graded_run(&pool, acc.submission_id, acc.run_id + 100)
                .await?
                .map(|r| r.id),
            Some(acc.run_id)
        );
        assert_eq!(
            previous_graded_run(&pool, acc.submission_id, acc.run_id).await?,
            None
        );
        Ok(())
    }
}
