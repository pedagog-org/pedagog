//! Workspace attempts and their sessions (`attempts`, `workspace_sessions`,
//! `session_queue`).
//!
//! A student's start makes (or continues) an attempt and a live session that
//! waits in the queue. jobs' sessions controller admits it (its pod), marks
//! it ready (the clock starts at the attempt's first), and stops it: at the
//! attempt's end, when idle, or when staff or the student ask. Staff changes
//! go in the student's History in the same transaction. Times cross this
//! module as Unix milliseconds.

use std::str::FromStr;

use pedagog_core::clock::{Attempt as ClockAttempt, Clock, EndedBy, millis};
use pedagog_core::counting::out_of_attempts;
use pedagog_core::recipe::limits::Limit;
use sqlx::{Connection, PgConnection, PgPool};

use crate::db::history::{self, HistoryKind};
use crate::db::submissions::Refused;

/// Notified when a start is queued or a session stops (room may have
/// freed), so the controller doesn't wait for its next tick.
pub const WAKE_CHANNEL: &str = "pedagog_session_queue";

/// Advisory lock key: one jobs replica runs the controller at a time.
const CONTROLLER_LOCK: i64 = 0x7065_6461_676f_6702;

/// Where an attempt is (`attempts.state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum_macros::Display, strum_macros::EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum AttemptState {
    /// Waiting for its workspace (queued, or its pod starting).
    Starting,
    Running,
    /// Its workspace stopped (idle, lost): the student may start it again,
    /// and a timed clock keeps running.
    Stopped,
    /// Staff stopped it for later: the clock is stopped until they continue it.
    Paused,
    /// Staff continued it: the student may start it again.
    Resumable,
    Ended,
}

/// What ended an attempt (`attempts.ended_how`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum_macros::Display, strum_macros::EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum EndedHow {
    /// Its time limit, or an end staff set.
    Time,
    Close,
    Student,
    Staff,
    SubmitEnd,
}

/// Why a session stopped (`workspace_sessions.stop_reason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum_macros::Display, strum_macros::EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum StopReason {
    /// Its attempt ended.
    Ended,
    /// No tab for too long.
    Idle,
    /// Staff stopped it for later.
    Stopped,
    /// Staff restarted it: another session took over.
    Restarted,
    /// Its pod went away or failed.
    Lost,
    /// Its pod couldn't start.
    Failed,
}

/// What Continue gives a stopped attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grant {
    /// This long, from when its workspace is next ready.
    Ms(i64),
    /// Until this time.
    Until(i64),
}

/// An attempt as the clock reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttemptRow {
    pub id: i64,
    /// Never reused, unlike the id: what its volume and objects are named by.
    pub uid: String,
    pub assignment_id: i64,
    pub user_id: i64,
    pub number: i32,
    pub build_id: Option<i64>,
    pub state: AttemptState,
    /// When its workspace was first ready: the clock's start.
    pub ready_ms: Option<i64>,
    pub added_minutes: i32,
    pub end_override_ms: Option<i64>,
    /// What was left when staff stopped it for later.
    pub paused_remaining_ms: Option<i64>,
    /// A Continue's time, given at the next ready (`Grant::Ms` only: an
    /// until is the end set at once).
    pub pending_ms: Option<i64>,
    pub ended_ms: Option<i64>,
    pub ended_how: Option<EndedHow>,
    /// Staff's message to the student, with End or Stop for later.
    pub message: Option<String>,
}

/// A session (one pod's lifetime).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionRow {
    pub id: i64,
    pub attempt_id: i64,
    /// The 4-character code in its host.
    pub host: String,
    pub pod: Option<String>,
    pub created_ms: i64,
    pub ready_ms: Option<i64>,
    pub stopped_ms: Option<i64>,
    pub stop_reason: Option<StopReason>,
    pub heartbeat_ms: Option<i64>,
    /// The hash of the newest tab's cookie.
    pub tab_nonce: Option<String>,
}

/// The policies a student's clock layers, as stored (JSON text): the current
/// build's file, the course's edits and the student's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policies {
    pub file: Option<String>,
    pub course: String,
    pub own: Option<String>,
}

/// An attempt with its session (as the query asked: live, given, latest),
/// its assignment and its student's policies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub attempt: AttemptRow,
    pub session: Option<SessionRow>,
    pub course_id: String,
    pub slug: String,
    pub policies: Policies,
}

impl Context {
    /// The student's clock: their window and time limit.
    pub fn clock(&self) -> Result<Clock, String> {
        let p = &self.policies;
        Clock::of_json(p.file.as_deref(), &p.course, p.own.as_deref())
    }

    /// When the attempt ends (in ms) and what ends it, its clock starting
    /// `now_ms` if it hasn't yet; `None` if nothing ends it, or while a
    /// Continue's time waits for the workspace to be ready.
    pub fn ending(&self, now_ms: i64) -> Result<Option<(i64, EndedBy)>, String> {
        let a = &self.attempt;
        if a.pending_ms.is_some() {
            return Ok(None);
        }
        let attempt = ClockAttempt::stored(
            a.ready_ms.unwrap_or(now_ms),
            a.added_minutes,
            a.end_override_ms,
        );
        Ok(self
            .clock()?
            .ending(&attempt)
            .map(|(end, by)| (millis(end), by)))
    }
}

struct ContextRow {
    id: i64,
    uid: String,
    assignment_id: i64,
    user_id: i64,
    number: i32,
    build_id: Option<i64>,
    state: String,
    ready_ms: Option<i64>,
    added_minutes: i32,
    end_override_ms: Option<i64>,
    paused_remaining_ms: Option<i64>,
    pending_ms: Option<i64>,
    ended_ms: Option<i64>,
    ended_how: Option<String>,
    message: Option<String>,
    session_id: Option<i64>,
    host: Option<String>,
    pod: Option<String>,
    created_ms: Option<i64>,
    session_ready_ms: Option<i64>,
    stopped_ms: Option<i64>,
    stop_reason: Option<String>,
    heartbeat_ms: Option<i64>,
    tab_nonce: Option<String>,
    course_id: String,
    slug: String,
    file_policy: Option<String>,
    course_policy: String,
    own_policy: Option<String>,
}

fn parsed<T: FromStr>(text: &str) -> sqlx::Result<T>
where
    T::Err: std::error::Error + Send + Sync + 'static,
{
    T::from_str(text).map_err(|e| sqlx::Error::Decode(e.into()))
}

impl ContextRow {
    fn context(self) -> sqlx::Result<Context> {
        let session = match (self.session_id, self.host, self.created_ms) {
            (Some(id), Some(host), Some(created_ms)) => Some(SessionRow {
                id,
                attempt_id: self.id,
                host,
                pod: self.pod,
                created_ms,
                ready_ms: self.session_ready_ms,
                stopped_ms: self.stopped_ms,
                stop_reason: self.stop_reason.as_deref().map(parsed).transpose()?,
                heartbeat_ms: self.heartbeat_ms,
                tab_nonce: self.tab_nonce,
            }),
            _ => None,
        };
        Ok(Context {
            attempt: AttemptRow {
                id: self.id,
                uid: self.uid,
                assignment_id: self.assignment_id,
                user_id: self.user_id,
                number: self.number,
                build_id: self.build_id,
                state: parsed(&self.state)?,
                ready_ms: self.ready_ms,
                added_minutes: self.added_minutes,
                end_override_ms: self.end_override_ms,
                paused_remaining_ms: self.paused_remaining_ms,
                pending_ms: self.pending_ms,
                ended_ms: self.ended_ms,
                ended_how: self.ended_how.as_deref().map(parsed).transpose()?,
                message: self.message,
            },
            session,
            course_id: self.course_id,
            slug: self.slug,
            policies: Policies {
                file: self.file_policy,
                course: self.course_policy,
                own: self.own_policy,
            },
        })
    }
}

/// Attempts with the session `$join` picks (one copy of the column list,
/// checked at compile time; sqlx joins `+`-separated literals).
macro_rules! select_contexts {
    ($join:literal, $tail:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query_as!(
            ContextRow,
            r#"SELECT a.id, a.uid, a.assignment_id, a.user_id, a.number, a.build_id, a.state,
                      (extract(epoch FROM a.ready_at) * 1000)::int8 AS ready_ms,
                      a.added_minutes,
                      (extract(epoch FROM a.end_override) * 1000)::int8 AS end_override_ms,
                      (extract(epoch FROM a.paused_remaining) * 1000)::int8 AS paused_remaining_ms,
                      (a."grant"->>'ms')::int8 AS pending_ms,
                      (extract(epoch FROM a.ended_at) * 1000)::int8 AS ended_ms,
                      a.ended_how, a.message,
                      s.id AS "session_id?", s.host AS "host?", s.pod AS "pod?",
                      (extract(epoch FROM s.created_at) * 1000)::int8 AS created_ms,
                      (extract(epoch FROM s.ready_at) * 1000)::int8 AS session_ready_ms,
                      (extract(epoch FROM s.stopped_at) * 1000)::int8 AS stopped_ms,
                      s.stop_reason AS "stop_reason?",
                      (extract(epoch FROM s.last_heartbeat) * 1000)::int8 AS heartbeat_ms,
                      s.tab_nonce AS "tab_nonce?",
                      g.course_id, g.slug,
                      b.policy::text AS "file_policy?",
                      g.policy_overrides::text AS "course_policy!",
                      p.policy::text AS "own_policy?"
                 FROM attempts a
                 LEFT JOIN workspace_sessions s ON s.attempt_id = a.id AND "# + $join + r#"
                 JOIN assignments g ON g.id = a.assignment_id
                 LEFT JOIN assignment_builds b ON b.id = g.current_build_id
                 LEFT JOIN student_policies p
                        ON p.assignment_id = a.assignment_id AND p.user_id = a.user_id
                "# + $tail
            $(, $arg)*
        )
    };
}

fn contexts(rows: Vec<ContextRow>) -> sqlx::Result<Vec<Context>> {
    rows.into_iter().map(ContextRow::context).collect()
}

/// A start: `user`'s, at the assignment's current build.
#[derive(Clone, Debug)]
pub struct Start<'a> {
    pub assignment_id: i64,
    pub user_id: i64,
    pub build_id: i64,
    /// A fresh code for the session's host.
    pub host: &'a str,
    /// Their attempts limit.
    pub attempts: Limit,
}

/// What a start did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Started {
    /// A new attempt's first session, queued.
    Fresh(i64),
    /// The attempt's next session, queued.
    Continued(i64),
    /// The session already live (starting twice is harmless).
    Live(i64),
    /// Another live session has the host: try another code.
    HostTaken,
}

impl Started {
    /// The session, if there is one.
    pub fn session(self) -> Option<i64> {
        match self {
            Started::Fresh(s) | Started::Continued(s) | Started::Live(s) => Some(s),
            Started::HostTaken => None,
        }
    }
}

/// Start `user`'s workspace: their open attempt's next session, or a fresh
/// attempt's first while they have attempts left. Refused while staff have
/// it stopped for later.
pub async fn start(pool: &PgPool, s: &Start<'_>) -> sqlx::Result<Result<Started, Refused>> {
    let mut tx = pool.begin().await?;
    crate::db::lock(
        &mut tx,
        &format!("attempts:{}:{}", s.assignment_id, s.user_id),
    )
    .await?;
    let latest = sqlx::query!(
        "SELECT a.id, a.state, s.id AS \"live?\"
           FROM attempts a
           LEFT JOIN workspace_sessions s ON s.attempt_id = a.id AND s.stopped_at IS NULL
          WHERE a.assignment_id = $1 AND a.user_id = $2
          ORDER BY a.number DESC LIMIT 1",
        s.assignment_id,
        s.user_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    let open = match latest {
        Some(l) if l.state != AttemptState::Ended.to_string() => Some(l),
        _ => None,
    };
    if let Some(live) = open.as_ref().and_then(|o| o.live) {
        return Ok(Ok(Started::Live(live)));
    }
    if open
        .as_ref()
        .is_some_and(|o| o.state == AttemptState::Paused.to_string())
    {
        return Ok(Err(Refused(
            "your instructor stopped this attempt for later; you can start again once they \
             let you continue"
                .to_owned(),
        )));
    }
    let host_taken = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM workspace_sessions
                           WHERE host = $1 AND stopped_at IS NULL) AS "taken!""#,
        s.host
    )
    .fetch_one(&mut *tx)
    .await?;
    if host_taken {
        return Ok(Ok(Started::HostTaken));
    }
    let (attempt, fresh) = match open {
        Some(o) => {
            // A continued attempt starts on the current build.
            sqlx::query!(
                "UPDATE attempts SET state = 'starting', build_id = $2 WHERE id = $1",
                o.id,
                s.build_id
            )
            .execute(&mut *tx)
            .await?;
            (o.id, false)
        }
        None => {
            let used = used(&mut tx, s.assignment_id, s.user_id).await?;
            if let Some(why) = out_of_attempts(s.attempts, used) {
                return Ok(Err(Refused(why)));
            }
            let id = sqlx::query_scalar!(
                "INSERT INTO attempts (assignment_id, user_id, number, build_id)
                 VALUES ($1, $2, $3, $4) RETURNING id",
                s.assignment_id,
                s.user_id,
                i32::try_from(used + 1).unwrap_or(i32::MAX),
                s.build_id
            )
            .fetch_one(&mut *tx)
            .await?;
            (id, true)
        }
    };
    let session = queue(&mut tx, attempt, s.host, None).await?;
    tx.commit().await?;
    Ok(Ok(if fresh {
        Started::Fresh(session)
    } else {
        Started::Continued(session)
    }))
}

/// A new live session of `attempt`, queued.
async fn queue(
    conn: &mut PgConnection,
    attempt: i64,
    host: &str,
    tab_nonce: Option<&str>,
) -> sqlx::Result<i64> {
    let session = sqlx::query_scalar!(
        "INSERT INTO workspace_sessions (attempt_id, host, tab_nonce) VALUES ($1, $2, $3)
         RETURNING id",
        attempt,
        host,
        tab_nonce
    )
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query!(
        "INSERT INTO session_queue (attempt_id) VALUES ($1)",
        attempt
    )
    .execute(&mut *conn)
    .await?;
    wake(&mut *conn).await?;
    Ok(session)
}

async fn used(conn: &mut PgConnection, assignment_id: i64, user: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM attempts WHERE assignment_id = $1 AND user_id = $2"#,
        assignment_id,
        user
    )
    .fetch_one(conn)
    .await
}

/// How many workspace attempts `user` has made.
pub async fn attempts_used(pool: &PgPool, assignment_id: i64, user: i64) -> sqlx::Result<i64> {
    used(&mut *pool.acquire().await?, assignment_id, user).await
}

/// Wake the controller (on commit, inside a transaction).
pub async fn wake<'e>(db: impl sqlx::PgExecutor<'e>) -> sqlx::Result<()> {
    sqlx::query!("SELECT pg_notify($1, '')", WAKE_CHANNEL)
        .execute(db)
        .await?;
    Ok(())
}

/// A session with its attempt, live or not.
pub async fn session(pool: &PgPool, id: i64) -> sqlx::Result<Option<Context>> {
    select_contexts!("s.id = $1", "WHERE s.id = $1", id)
        .fetch_optional(pool)
        .await?
        .map(ContextRow::context)
        .transpose()
}

/// The live session on `host`.
pub async fn by_host(pool: &PgPool, host: &str) -> sqlx::Result<Option<Context>> {
    select_contexts!(
        "s.stopped_at IS NULL AND s.host = $1",
        "WHERE s.id IS NOT NULL",
        host
    )
    .fetch_optional(pool)
    .await?
    .map(ContextRow::context)
    .transpose()
}

/// The course of the latest session, live or stopped, at the assignment
/// `slug`'s host `host` (a stopped session's code may be reused).
pub async fn course_by_host(pool: &PgPool, slug: &str, host: &str) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar!(
        "SELECT g.course_id
           FROM workspace_sessions s
           JOIN attempts a ON a.id = s.attempt_id
           JOIN assignments g ON g.id = a.assignment_id
          WHERE s.host = $1 AND g.slug = $2
          ORDER BY s.id DESC
          LIMIT 1",
        host,
        slug
    )
    .fetch_optional(pool)
    .await
}

/// The live session whose daemon holds the token with this hash.
pub async fn by_token(pool: &PgPool, token_hash: &str) -> sqlx::Result<Option<Context>> {
    select_contexts!(
        "s.stopped_at IS NULL AND s.token_hash = $1",
        "WHERE s.id IS NOT NULL",
        token_hash
    )
    .fetch_optional(pool)
    .await?
    .map(ContextRow::context)
    .transpose()
}

/// The session whose token has this hash: live, or its attempt's latest
/// (a stopped session's daemon may still send its attempt's final copy).
pub async fn by_any_token(pool: &PgPool, token_hash: &str) -> sqlx::Result<Option<Context>> {
    select_contexts!(
        "s.token_hash = $1 AND (s.stopped_at IS NULL OR s.id = \
         (SELECT max(id) FROM workspace_sessions l WHERE l.attempt_id = a.id))",
        "WHERE s.id IS NOT NULL",
        token_hash
    )
    .fetch_optional(pool)
    .await?
    .map(ContextRow::context)
    .transpose()
}

/// `user`'s latest attempt at an assignment, with its latest session.
pub async fn latest(pool: &PgPool, assignment_id: i64, user: i64) -> sqlx::Result<Option<Context>> {
    select_contexts!(
        "s.id = (SELECT max(id) FROM workspace_sessions WHERE attempt_id = a.id)",
        "WHERE a.assignment_id = $1 AND a.user_id = $2 ORDER BY a.number DESC LIMIT 1",
        assignment_id,
        user
    )
    .fetch_optional(pool)
    .await?
    .map(ContextRow::context)
    .transpose()
}

/// Who sent the attempt's message (their name, else their email) and when
/// (ms): the latest History entry for it that carries one (Stop for later,
/// or End).
pub async fn message_from(pool: &PgPool, attempt: i64) -> sqlx::Result<Option<(String, i64)>> {
    let row = sqlx::query!(
        r#"SELECT COALESCE(NULLIF(u.name, ''), u.email) AS "by!",
                  (extract(epoch FROM h.at) * 1000)::int8 AS "at!"
             FROM attempts a
             JOIN submission_history h
               ON h.assignment_id = a.assignment_id AND h.user_id = a.user_id
             JOIN users u ON u.id = h.actor_id
            WHERE a.id = $1 AND h.kind IN ('stopped', 'ended') AND h.at >= a.created_at
              AND h.details ->> 'message' IS NOT NULL
            ORDER BY h.at DESC, h.id DESC
            LIMIT 1"#,
        attempt
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.by, r.at)))
}

/// `user`'s attempts at an assignment, oldest first, each with its latest
/// session.
pub async fn attempts_of(
    pool: &PgPool,
    assignment_id: i64,
    user: i64,
) -> sqlx::Result<Vec<Context>> {
    contexts(
        select_contexts!(
            "s.id = (SELECT max(id) FROM workspace_sessions WHERE attempt_id = a.id)",
            "WHERE a.assignment_id = $1 AND a.user_id = $2 ORDER BY a.number",
            assignment_id,
            user
        )
        .fetch_all(pool)
        .await?,
    )
}

/// An attempt by id, with its latest session.
pub async fn attempt(pool: &PgPool, id: i64) -> sqlx::Result<Option<Context>> {
    select_contexts!(
        "s.id = (SELECT max(id) FROM workspace_sessions WHERE attempt_id = a.id)",
        "WHERE a.id = $1",
        id
    )
    .fetch_optional(pool)
    .await?
    .map(ContextRow::context)
    .transpose()
}

/// Attempts whose clock may be running (neither ended nor stopped for
/// later), with their live session if any: what the controller checks.
pub async fn open<'e>(db: impl sqlx::PgExecutor<'e>) -> sqlx::Result<Vec<Context>> {
    contexts(
        select_contexts!(
            "s.stopped_at IS NULL",
            "WHERE a.state NOT IN ('ended', 'paused') ORDER BY a.id"
        )
        .fetch_all(db)
        .await?,
    )
}

/// 1-based position of `attempt`'s start among those waiting, or `None`.
pub async fn queue_position(pool: &PgPool, attempt: i64) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar!(
        r#"SELECT (SELECT count(*) FROM session_queue o
                    WHERE (o.queued_at, o.id) <= (q.queued_at, q.id)) AS "position!"
             FROM session_queue q WHERE q.attempt_id = $1"#,
        attempt
    )
    .fetch_optional(pool)
    .await
}

/// Take the controller's lock for the rest of the caller's transaction.
/// Returns false if another replica holds it.
pub async fn try_controller_lock(conn: &mut PgConnection) -> sqlx::Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT pg_try_advisory_xact_lock($1) AS "locked!""#,
        CONTROLLER_LOCK
    )
    .fetch_one(conn)
    .await
}

/// A start let in: what its pod needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Admitted {
    pub context: Context,
    /// The attempt's build's session image (`None`: it has none).
    pub image: Option<String>,
    /// That build's runtime params (JSON).
    pub runtime_params: Option<String>,
    /// The attempt's volume, if it has one already.
    pub volume: Option<String>,
    /// That build's `snapshot.exclude` (JSON).
    pub snapshot_exclude: Option<String>,
    /// That build's `submission_dir` (`None`: the whole workspace).
    pub submission_dir: Option<String>,
}

/// Take the oldest waiting start off the queue (in the caller's
/// transaction: rolled back, it waits again).
pub async fn claim_next(conn: &mut PgConnection) -> sqlx::Result<Option<Admitted>> {
    let Some(attempt) = sqlx::query_scalar!(
        "DELETE FROM session_queue
          WHERE id = (SELECT id FROM session_queue ORDER BY queued_at, id
                       LIMIT 1 FOR UPDATE SKIP LOCKED)
          RETURNING attempt_id"
    )
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };
    let Some(context) = select_contexts!(
        "s.stopped_at IS NULL",
        "WHERE a.id = $1 AND s.id IS NOT NULL",
        attempt
    )
    .fetch_optional(&mut *conn)
    .await?
    .map(ContextRow::context)
    .transpose()?
    else {
        // Its session stopped while it waited.
        return Ok(None);
    };
    let build = sqlx::query!(
        r#"SELECT b.session_image_ref, b.runtime_params::text AS "runtime_params?", a.volume,
                  b.snapshot_exclude::text AS "snapshot_exclude?",
                  b.submission_dir AS "submission_dir?"
             FROM attempts a LEFT JOIN assignment_builds b ON b.id = a.build_id
            WHERE a.id = $1"#,
        attempt
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(Some(Admitted {
        context,
        image: build.session_image_ref,
        runtime_params: build.runtime_params,
        volume: build.volume,
        snapshot_exclude: build.snapshot_exclude,
        submission_dir: build.submission_dir,
    }))
}

/// Record the pod (and the attempt's volume) made for a session.
pub async fn admitted(
    conn: &mut PgConnection,
    session: i64,
    pod: &str,
    volume: &str,
) -> sqlx::Result<()> {
    let attempt = sqlx::query_scalar!(
        "UPDATE workspace_sessions SET pod = $2 WHERE id = $1 RETURNING attempt_id",
        session,
        pod
    )
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query!(
        "UPDATE attempts SET volume = $2 WHERE id = $1",
        attempt,
        volume
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// A live session's workspace is ready: the attempt runs, and its clock
/// starts if this is its first (or a Continue's time starts now). False if
/// it was already ready or has stopped.
pub async fn mark_ready(pool: &PgPool, session: i64) -> sqlx::Result<bool> {
    mark_ready_in(&mut *pool.acquire().await?, session).await
}

/// [`mark_ready`] on `conn` (inside its transaction, if it has one).
pub async fn mark_ready_in(conn: &mut PgConnection, session: i64) -> sqlx::Result<bool> {
    let mut tx = conn.begin().await?;
    let Some(attempt) = sqlx::query_scalar!(
        "UPDATE workspace_sessions SET ready_at = now()
          WHERE id = $1 AND ready_at IS NULL AND stopped_at IS NULL
          RETURNING attempt_id",
        session
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(false);
    };
    sqlx::query!(
        r#"UPDATE attempts
              SET state = 'running', ready_at = COALESCE(ready_at, now()),
                  end_override = CASE WHEN "grant"->>'ms' IS NOT NULL
                                      THEN now() + ("grant"->>'ms')::int8 * interval '1 millisecond'
                                      ELSE end_override END,
                  "grant" = NULL
            WHERE id = $1 AND state <> 'ended'"#,
        attempt
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Stop `attempt`'s live session (and drop its queued start), if any.
async fn stop_live(
    conn: &mut PgConnection,
    attempt: i64,
    reason: StopReason,
) -> sqlx::Result<Option<i64>> {
    sqlx::query!("DELETE FROM session_queue WHERE attempt_id = $1", attempt)
        .execute(&mut *conn)
        .await?;
    let stopped = sqlx::query_scalar!(
        "UPDATE workspace_sessions SET stopped_at = now(), stop_reason = $2
          WHERE attempt_id = $1 AND stopped_at IS NULL RETURNING id",
        attempt,
        reason.to_string()
    )
    .fetch_optional(&mut *conn)
    .await?;
    if stopped.is_some() {
        wake(&mut *conn).await?;
    }
    Ok(stopped)
}

/// Stop a live session whose workspace went idle, was lost or couldn't
/// start: its attempt can be started again (its clock, if timed, runs on).
pub async fn stop(pool: &PgPool, session: i64, reason: StopReason) -> sqlx::Result<bool> {
    stop_in(&mut *pool.acquire().await?, session, reason).await
}

/// [`stop`] on `conn` (inside its transaction, if it has one).
pub async fn stop_in(
    conn: &mut PgConnection,
    session: i64,
    reason: StopReason,
) -> sqlx::Result<bool> {
    let mut tx = conn.begin().await?;
    let Some(attempt) = sqlx::query_scalar!(
        "SELECT attempt_id FROM workspace_sessions WHERE id = $1 AND stopped_at IS NULL",
        session
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(false);
    };
    stop_live(&mut tx, attempt, reason).await?;
    sqlx::query!(
        "UPDATE attempts SET state = 'stopped'
          WHERE id = $1 AND state IN ('starting', 'running', 'resumable')",
        attempt
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// Who changed an attempt, and how they put it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Change<'a> {
    /// Staff who did it (`None`: the student, or the clock).
    pub actor: Option<i64>,
    /// The History entry's details (JSON).
    pub details: &'a str,
}

/// Record a History entry about `attempt`.
async fn record(
    conn: &mut PgConnection,
    attempt: i64,
    kind: HistoryKind,
    change: Change<'_>,
) -> sqlx::Result<()> {
    let who = sqlx::query!(
        "SELECT assignment_id, user_id FROM attempts WHERE id = $1",
        attempt
    )
    .fetch_one(&mut *conn)
    .await?;
    let details = if change.details.is_empty() {
        "{}"
    } else {
        change.details
    };
    history::record(
        conn,
        who.assignment_id,
        who.user_id,
        None,
        change.actor,
        kind,
        details,
    )
    .await
}

/// End an attempt: its session stops and its workspace is kept. False if it
/// had already ended.
pub async fn end(
    pool: &PgPool,
    attempt: i64,
    how: EndedHow,
    message: Option<&str>,
    change: Change<'_>,
) -> sqlx::Result<bool> {
    end_in(&mut *pool.acquire().await?, attempt, how, message, change).await
}

/// [`end`] on `conn` (inside its transaction, if it has one).
pub async fn end_in(
    conn: &mut PgConnection,
    attempt: i64,
    how: EndedHow,
    message: Option<&str>,
    change: Change<'_>,
) -> sqlx::Result<bool> {
    let mut tx = conn.begin().await?;
    let ended = sqlx::query!(
        "UPDATE attempts SET state = 'ended', ended_at = now(), ended_how = $2,
                message = COALESCE($3, message)
          WHERE id = $1 AND state <> 'ended'",
        attempt,
        how.to_string(),
        message
    )
    .execute(&mut *tx)
    .await?;
    if ended.rows_affected() == 0 {
        return Ok(false);
    }
    stop_live(&mut tx, attempt, StopReason::Ended).await?;
    record(&mut tx, attempt, HistoryKind::Ended, change).await?;
    tx.commit().await?;
    Ok(true)
}

/// Add (or take away) time: the end staff set moves with it, and so does
/// what a stopped-for-later attempt has left. False if it has ended.
pub async fn add_time(
    pool: &PgPool,
    attempt: i64,
    minutes: i32,
    change: Change<'_>,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        "UPDATE attempts
            SET added_minutes = added_minutes + $2,
                end_override = end_override + $2 * interval '1 minute',
                paused_remaining = paused_remaining + $2 * interval '1 minute'
          WHERE id = $1 AND state <> 'ended'",
        attempt,
        minutes
    )
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    record(&mut tx, attempt, HistoryKind::TimeAdded, change).await?;
    tx.commit().await?;
    Ok(true)
}

/// Set the attempt's end. False if it has ended.
pub async fn set_end(
    pool: &PgPool,
    attempt: i64,
    at_ms: i64,
    change: Change<'_>,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        "UPDATE attempts SET end_override = to_timestamp($2::float8 / 1000)
          WHERE id = $1 AND state <> 'ended'",
        attempt,
        at_ms as f64
    )
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    record(&mut tx, attempt, HistoryKind::EndSet, change).await?;
    tx.commit().await?;
    Ok(true)
}

/// Stop for later: the workspace closes and the clock stops, keeping
/// `remaining_ms` (if timed) for a Continue. False unless it's open.
pub async fn stop_for_later(
    pool: &PgPool,
    attempt: i64,
    remaining_ms: Option<i64>,
    message: Option<&str>,
    change: Change<'_>,
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        "UPDATE attempts
            SET state = 'paused', paused_remaining = $2::int8 * interval '1 millisecond',
                message = COALESCE($3, message), \"grant\" = NULL
          WHERE id = $1 AND state NOT IN ('ended', 'paused')",
        attempt,
        remaining_ms,
        message
    )
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    stop_live(&mut tx, attempt, StopReason::Stopped).await?;
    record(&mut tx, attempt, HistoryKind::Stopped, change).await?;
    tx.commit().await?;
    Ok(true)
}

/// Continue an attempt stopped for later: the student may start it again,
/// with `grant` (`None`: its clock as it was, for an untimed one). False
/// unless it's stopped for later.
pub async fn resume(
    pool: &PgPool,
    attempt: i64,
    grant: Option<Grant>,
    change: Change<'_>,
) -> sqlx::Result<bool> {
    let (ms, until) = match grant {
        Some(Grant::Ms(ms)) => (Some(ms), None),
        Some(Grant::Until(at)) => (None, Some(at as f64)),
        None => (None, None),
    };
    let mut tx = pool.begin().await?;
    let done = sqlx::query!(
        r#"UPDATE attempts
              SET state = 'resumable', paused_remaining = NULL,
                  "grant" = CASE WHEN $2::int8 IS NULL THEN NULL
                                 ELSE jsonb_build_object('ms', $2::int8) END,
                  end_override = CASE WHEN $3::float8 IS NULL THEN end_override
                                      ELSE to_timestamp($3::float8 / 1000) END
            WHERE id = $1 AND state = 'paused'"#,
        attempt,
        ms,
        until
    )
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(false);
    }
    record(&mut tx, attempt, HistoryKind::Continued, change).await?;
    tx.commit().await?;
    Ok(true)
}

/// Restart a live session's workspace: a new pod on the same volume and
/// host (the student's tab keeps working once it's back), queued. Returns
/// the new session, or `None` if it had no live session.
pub async fn restart(pool: &PgPool, attempt: i64, change: Change<'_>) -> sqlx::Result<Option<i64>> {
    let mut tx = pool.begin().await?;
    let Some(old) = sqlx::query!(
        "SELECT id, host, tab_nonce FROM workspace_sessions
          WHERE attempt_id = $1 AND stopped_at IS NULL FOR UPDATE",
        attempt
    )
    .fetch_optional(&mut *tx)
    .await?
    else {
        return Ok(None);
    };
    stop_live(&mut tx, attempt, StopReason::Restarted).await?;
    sqlx::query!(
        "UPDATE attempts SET state = 'starting' WHERE id = $1",
        attempt
    )
    .execute(&mut *tx)
    .await?;
    let session = queue(&mut tx, attempt, &old.host, old.tab_nonce.as_deref()).await?;
    record(&mut tx, attempt, HistoryKind::Restarted, change).await?;
    tx.commit().await?;
    Ok(Some(session))
}

/// Give a live session's daemon its token (its hash): the controller does,
/// in the transaction that admits it.
pub async fn set_token<'e>(
    db: impl sqlx::PgExecutor<'e>,
    session: i64,
    token_hash: &str,
) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE workspace_sessions SET token_hash = $2 WHERE id = $1 AND stopped_at IS NULL",
        session,
        token_hash
    )
    .execute(db)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The daemon says code-server last had a tab at `at_ms` (never later than
/// now). False if the token's session isn't live.
pub async fn heartbeat(pool: &PgPool, token_hash: &str, at_ms: i64) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE workspace_sessions
            SET last_heartbeat = GREATEST(COALESCE(last_heartbeat, '-infinity'),
                                          LEAST(to_timestamp($2::float8 / 1000), now()))
          WHERE token_hash = $1 AND stopped_at IS NULL",
        token_hash,
        at_ms as f64
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// A one-time link for a ready, live session: its hash, good for `ttl_secs`.
/// It replaces any earlier link not yet used.
pub async fn issue_link(
    pool: &PgPool,
    session: i64,
    link_hash: &str,
    ttl_secs: i64,
) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE workspace_sessions
            SET link_hash = $2, link_expires_at = now() + $3 * interval '1 second'
          WHERE id = $1 AND stopped_at IS NULL AND ready_at IS NOT NULL",
        session,
        link_hash,
        ttl_secs as f64
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Use a one-time link on `host`: the tab with cookie `tab_hash` becomes the
/// newest (older tabs stop getting in). False if the link isn't this host's,
/// was used, or expired.
pub async fn redeem_link(
    pool: &PgPool,
    host: &str,
    link_hash: &str,
    tab_hash: &str,
) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE workspace_sessions
            SET tab_nonce = $3, link_hash = NULL, link_expires_at = NULL
          WHERE host = $1 AND stopped_at IS NULL AND link_hash = $2 AND link_expires_at > now()",
        host,
        link_hash,
        tab_hash
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// The ids of live sessions (the controller removes every other session's pod).
pub async fn live_ids(conn: &mut PgConnection) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar!("SELECT id FROM workspace_sessions WHERE stopped_at IS NULL")
        .fetch_all(conn)
        .await
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::db::assignments::{
        NewBuild, finish_build, finish_validation, record_upload, start_build,
    };
    use crate::db::history::for_student;
    use crate::{PlatformKind, ValidationStatus};

    /// A workspace assignment `ws` (with a session image) whose current build
    /// has `policy`; returns (assignment, build).
    pub(crate) async fn workspace(pool: &PgPool, policy: &str) -> sqlx::Result<(i64, i64)> {
        let a = crate::db::test_assignment(pool, "ws").await?;
        let up = record_upload(pool, a.id, "tree-ws", "k", 1).await?;
        let settings = crate::BuildSettings {
            platform: PlatformKind::Workspace,
            ..crate::db::test_settings()
        };
        let build = start_build(
            pool,
            &NewBuild {
                session_image_ref: Some("reg/ws:1-session"),
                settings: &settings,
                policy,
                ..crate::db::test_build(&up, "img-ws", "reg/ws:1")
            },
        )
        .await?;
        finish_build(pool, build, true, None).await?;
        finish_validation(pool, build, ValidationStatus::Skipped, None, &[]).await?;
        Ok((a.id, build))
    }

    pub(crate) async fn student(pool: &PgPool, name: &str) -> sqlx::Result<i64> {
        Ok(
            crate::db::accounts::upsert_user(pool, &format!("{name}@ufl.edu"), "")
                .await?
                .id,
        )
    }

    pub(crate) fn starting<'a>(a: i64, user: i64, build: i64, host: &'a str) -> Start<'a> {
        Start {
            assignment_id: a,
            user_id: user,
            build_id: build,
            host,
            attempts: Limit::Unlimited,
        }
    }

    async fn attempt_of(pool: &PgPool, s: Started) -> sqlx::Result<i64> {
        Ok(session(pool, s.session().unwrap())
            .await?
            .unwrap()
            .attempt
            .id)
    }

    async fn started(pool: &PgPool, s: &Start<'_>) -> sqlx::Result<Started> {
        Ok(start(pool, s).await?.expect("not refused"))
    }

    async fn admit(pool: &PgPool) -> sqlx::Result<Option<Admitted>> {
        let mut tx = pool.begin().await?;
        let next = claim_next(&mut tx).await?;
        if let Some(n) = &next {
            let session = n.context.session.as_ref().unwrap().id;
            admitted(&mut tx, session, &format!("ws-{session}"), "vol").await?;
        }
        tx.commit().await?;
        Ok(next)
    }

    #[sqlx::test]
    async fn starts_wait_in_order_and_are_admitted_once(pool: PgPool) -> sqlx::Result<()> {
        let (a, build) = workspace(&pool, "{}").await?;
        let (alice, bob) = (student(&pool, "alice").await?, student(&pool, "bob").await?);
        let first = started(&pool, &starting(a, alice, build, "aaaa")).await?;
        let second = started(&pool, &starting(a, bob, build, "bbbb")).await?;
        assert!(matches!(first, Started::Fresh(_)));
        let alice_attempt = attempt_of(&pool, first).await?;
        let bob_attempt = attempt_of(&pool, second).await?;
        assert_eq!(queue_position(&pool, alice_attempt).await?, Some(1));
        assert_eq!(queue_position(&pool, bob_attempt).await?, Some(2));

        // Two replicas claiming at once never share a start.
        let mut one = pool.begin().await?;
        let mut two = pool.begin().await?;
        let (x, y) = (claim_next(&mut one).await?, claim_next(&mut two).await?);
        assert_ne!(
            x.as_ref().map(|x| x.context.attempt.id),
            y.as_ref().map(|y| y.context.attempt.id)
        );
        drop((one, two));

        let admitted = admit(&pool).await?.expect("alice's start");
        assert_eq!(admitted.context.attempt.id, alice_attempt);
        assert_eq!(admitted.image.as_deref(), Some("reg/ws:1-session"));
        assert_eq!(admitted.context.slug, "ws");
        assert_eq!(queue_position(&pool, alice_attempt).await?, None);
        assert_eq!(queue_position(&pool, bob_attempt).await?, Some(1));
        let pod = session(&pool, first.session().unwrap()).await?.unwrap();
        assert_eq!(
            pod.session.unwrap().pod,
            Some(format!("ws-{}", first.session().unwrap()))
        );
        Ok(())
    }

    #[sqlx::test]
    async fn an_attempt_has_one_live_session(pool: PgPool) -> sqlx::Result<()> {
        let (a, build) = workspace(&pool, "{}").await?;
        let alice = student(&pool, "alice").await?;
        let first = started(&pool, &starting(a, alice, build, "aaaa")).await?;
        let again = started(&pool, &starting(a, alice, build, "cccc")).await?;
        assert_eq!(
            again,
            Started::Live(first.session().unwrap()),
            "the same one"
        );

        let attempt = session(&pool, first.session().unwrap())
            .await?
            .unwrap()
            .attempt
            .id;
        let second = sqlx::query!(
            "INSERT INTO workspace_sessions (attempt_id, host) VALUES ($1, 'dddd')",
            attempt
        )
        .execute(&pool)
        .await;
        assert!(
            second.is_err(),
            "the database refuses a second live session"
        );

        // A host is one live session's at a time.
        let bob = student(&pool, "bob").await?;
        assert_eq!(
            started(&pool, &starting(a, bob, build, "aaaa")).await?,
            Started::HostTaken
        );

        // Stopped (idle), it starts again as the same attempt.
        assert!(stop(&pool, first.session().unwrap(), StopReason::Idle).await?);
        assert!(!stop(&pool, first.session().unwrap(), StopReason::Idle).await?);
        let next = started(&pool, &starting(a, alice, build, "aaaa")).await?;
        assert!(matches!(next, Started::Continued(_)), "{next:?}");
        let c = session(&pool, next.session().unwrap()).await?.unwrap();
        assert_eq!((c.attempt.id, c.attempt.number), (attempt, 1));
        assert_eq!(c.attempt.state, AttemptState::Starting);
        Ok(())
    }

    #[sqlx::test]
    async fn the_clock_starts_at_the_first_ready(pool: PgPool) -> sqlx::Result<()> {
        let (a, build) = workspace(&pool, "{}").await?;
        let alice = student(&pool, "alice").await?;
        let s = started(&pool, &starting(a, alice, build, "aaaa"))
            .await?
            .session()
            .unwrap();
        admit(&pool).await?;
        assert!(mark_ready(&pool, s).await?);
        assert!(!mark_ready(&pool, s).await?, "once");
        let first = session(&pool, s).await?.unwrap().attempt;
        assert_eq!(first.state, AttemptState::Running);
        let clock_start = first.ready_ms.expect("the clock started");

        stop(&pool, s, StopReason::Lost).await?;
        let s2 = started(&pool, &starting(a, alice, build, "aaaa"))
            .await?
            .session()
            .unwrap();
        admit(&pool).await?;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        mark_ready(&pool, s2).await?;
        let again = session(&pool, s2).await?.unwrap();
        assert_eq!(again.attempt.ready_ms, Some(clock_start), "it kept running");
        assert!(again.session.unwrap().ready_ms.unwrap() > clock_start);
        Ok(())
    }

    #[sqlx::test]
    async fn attempts_run_out_and_ended_ones_start_fresh(pool: PgPool) -> sqlx::Result<()> {
        let (a, build) = workspace(&pool, "{}").await?;
        let alice = student(&pool, "alice").await?;
        let two = Start {
            attempts: Limit::Max(2),
            ..starting(a, alice, build, "aaaa")
        };
        let s = started(&pool, &two).await?.session().unwrap();
        let attempt = session(&pool, s).await?.unwrap().attempt.id;
        assert!(
            end(
                &pool,
                attempt,
                EndedHow::Student,
                None,
                Change {
                    details: r#"{"how": "student"}"#,
                    ..Change::default()
                }
            )
            .await?
        );
        assert!(
            !end(&pool, attempt, EndedHow::Time, None, Change::default()).await?,
            "once"
        );
        let ended = session(&pool, s).await?.unwrap();
        assert_eq!(ended.attempt.ended_how, Some(EndedHow::Student));
        assert_eq!(ended.session.unwrap().stop_reason, Some(StopReason::Ended));
        assert_eq!(queue_position(&pool, attempt).await?, None, "unqueued");

        let second = started(&pool, &two).await?;
        assert!(matches!(second, Started::Fresh(_)));
        let c = session(&pool, second.session().unwrap()).await?.unwrap();
        assert_eq!(c.attempt.number, 2);
        end(
            &pool,
            c.attempt.id,
            EndedHow::Close,
            None,
            Change::default(),
        )
        .await?;
        assert_eq!(
            start(&pool, &two).await?,
            Err(Refused("you've used all 2 of your attempts".into()))
        );
        assert_eq!(attempts_used(&pool, a, alice).await?, 2);
        let listed = attempts_of(&pool, a, alice).await?;
        let how: Vec<_> = listed
            .iter()
            .map(|c| (c.attempt.number, c.attempt.ended_how))
            .collect();
        assert_eq!(
            how,
            [(1, Some(EndedHow::Student)), (2, Some(EndedHow::Close))]
        );
        assert!(listed.iter().all(|c| c.session.is_some()), "each's latest");
        let bob = student(&pool, "bob").await?;
        assert!(attempts_of(&pool, a, bob).await?.is_empty());
        Ok(())
    }

    #[sqlx::test]
    async fn staff_changes_go_in_history(pool: PgPool) -> sqlx::Result<()> {
        let (a, build) = workspace(&pool, "{}").await?;
        let (alice, prof) = (
            student(&pool, "alice").await?,
            student(&pool, "prof").await?,
        );
        let s = started(&pool, &starting(a, alice, build, "aaaa"))
            .await?
            .session()
            .unwrap();
        admit(&pool).await?;
        mark_ready(&pool, s).await?;
        let attempt = session(&pool, s).await?.unwrap().attempt.id;
        let by = |details| Change {
            actor: Some(prof),
            details,
        };

        assert!(add_time(&pool, attempt, 10, by(r#"{"minutes": 10}"#)).await?);
        assert!(set_end(&pool, attempt, 4_102_444_800_000, by("{}")).await?);
        add_time(&pool, attempt, -5, by("{}")).await?;
        let c = session(&pool, s).await?.unwrap().attempt;
        assert_eq!(c.added_minutes, 5);
        assert_eq!(
            c.end_override_ms,
            Some(4_102_444_800_000 - 5 * 60_000),
            "time moves the end staff set"
        );

        let restarted = restart(&pool, attempt, by("{}")).await?.expect("live");
        let old = session(&pool, s).await?.unwrap().session.unwrap();
        assert_eq!(old.stop_reason, Some(StopReason::Restarted));
        let new = session(&pool, restarted).await?.unwrap().session.unwrap();
        assert_eq!(new.host, "aaaa", "the same host");
        assert_eq!(queue_position(&pool, attempt).await?, Some(1));

        assert_eq!(message_from(&pool, attempt).await?, None);
        let stopped = r#"{"left_ms": 600000, "message": "fire drill"}"#;
        assert!(
            stop_for_later(
                &pool,
                attempt,
                Some(600_000),
                Some("fire drill"),
                by(stopped)
            )
            .await?
        );
        let (who, at) = message_from(&pool, attempt).await?.expect("its sender");
        assert_eq!(who, "prof@ufl.edu", "no name: the email");
        assert!(at > 0);
        let paused = session(&pool, restarted).await?.unwrap();
        assert_eq!(paused.attempt.state, AttemptState::Paused);
        assert_eq!(paused.attempt.paused_remaining_ms, Some(600_000));
        assert_eq!(paused.attempt.message.as_deref(), Some("fire drill"));
        assert_eq!(queue_position(&pool, attempt).await?, None);
        assert!(
            start(&pool, &starting(a, alice, build, "eeee"))
                .await?
                .is_err(),
            "the student waits for staff"
        );

        assert!(resume(&pool, attempt, Some(Grant::Ms(600_000)), by("{}")).await?);
        assert!(
            !resume(&pool, attempt, Some(Grant::Ms(1)), by("{}")).await?,
            "only stopped ones"
        );
        let resumed = session(&pool, restarted).await?.unwrap().attempt;
        assert_eq!(resumed.state, AttemptState::Resumable);
        assert_eq!(resumed.pending_ms, Some(600_000));
        let s3 = started(&pool, &starting(a, alice, build, "aaaa"))
            .await?
            .session()
            .unwrap();
        admit(&pool).await?;
        mark_ready(&pool, s3).await?;
        let running = session(&pool, s3).await?.unwrap().attempt;
        assert_eq!(running.pending_ms, None, "given at the ready");
        let end_ms = running.end_override_ms.expect("now + 10 minutes");
        let now_ms =
            sqlx::query_scalar!(r#"SELECT (extract(epoch FROM now()) * 1000)::int8 AS "n!""#)
                .fetch_one(&pool)
                .await?;
        assert!(
            (end_ms - now_ms - 600_000).abs() < 60_000,
            "{end_ms} {now_ms}"
        );

        end(&pool, attempt, EndedHow::Staff, Some("time's up"), by("{}")).await?;
        assert_eq!(
            message_from(&pool, attempt).await?.map(|m| m.0).as_deref(),
            Some("prof@ufl.edu"),
            "an entry without a message leaves the sender as it was"
        );
        let kinds: Vec<HistoryKind> = for_student(&pool, a, alice)
            .await?
            .into_iter()
            .map(|h| h.kind)
            .rev()
            .collect();
        assert_eq!(
            kinds,
            [
                HistoryKind::TimeAdded,
                HistoryKind::EndSet,
                HistoryKind::TimeAdded,
                HistoryKind::Restarted,
                HistoryKind::Stopped,
                HistoryKind::Continued,
                HistoryKind::Ended,
            ]
        );
        Ok(())
    }

    #[sqlx::test]
    async fn the_newest_tab_and_the_daemon_token(pool: PgPool) -> sqlx::Result<()> {
        let (a, build) = workspace(&pool, "{}").await?;
        let alice = student(&pool, "alice").await?;
        let s = started(&pool, &starting(a, alice, build, "aaaa"))
            .await?
            .session()
            .unwrap();
        assert!(
            !issue_link(&pool, s, "link1", 60).await?,
            "not before it's ready"
        );
        admit(&pool).await?;
        mark_ready(&pool, s).await?;
        assert!(issue_link(&pool, s, "link1", 60).await?);
        assert!(
            !redeem_link(&pool, "bbbb", "link1", "tab1").await?,
            "its host only"
        );
        assert!(redeem_link(&pool, "aaaa", "link1", "tab1").await?);
        assert!(!redeem_link(&pool, "aaaa", "link1", "tab2").await?, "once");
        issue_link(&pool, s, "link2", 60).await?;
        assert!(redeem_link(&pool, "aaaa", "link2", "tab2").await?);
        let live = by_host(&pool, "aaaa").await?.unwrap();
        assert_eq!(live.session.unwrap().tab_nonce.as_deref(), Some("tab2"));
        issue_link(&pool, s, "link3", -1).await?;
        assert!(
            !redeem_link(&pool, "aaaa", "link3", "tab3").await?,
            "expired"
        );

        assert!(!heartbeat(&pool, "token", 0).await?, "no token yet");
        assert!(set_token(&pool, s, "token").await?);
        assert_eq!(
            by_token(&pool, "token").await?.unwrap().attempt.user_id,
            alice
        );
        assert!(heartbeat(&pool, "token", 1_000).await?);
        assert!(heartbeat(&pool, "token", 500).await?);
        let beat = by_token(&pool, "token").await?.unwrap().session.unwrap();
        assert_eq!(beat.heartbeat_ms, Some(1_000), "never goes back");
        stop(&pool, s, StopReason::Idle).await?;
        assert!(
            by_token(&pool, "token").await?.is_none(),
            "live sessions only"
        );
        assert!(by_host(&pool, "aaaa").await?.is_none());
        assert_eq!(
            course_by_host(&pool, "ws", "aaaa").await?.as_deref(),
            Some("c"),
            "a stopped session's course"
        );
        assert_eq!(course_by_host(&pool, "other", "aaaa").await?, None);
        assert_eq!(course_by_host(&pool, "ws", "zzzz").await?, None);
        Ok(())
    }

    #[sqlx::test]
    async fn the_controller_sees_open_attempts(pool: PgPool) -> sqlx::Result<()> {
        let (a, build) = workspace(&pool, r#"{"workspace": {"time_limit": "60m"}}"#).await?;
        sqlx::query!(
            r#"UPDATE assignments SET policy_overrides = '{"attempts": 3}' WHERE id = $1"#,
            a
        )
        .execute(&pool)
        .await?;
        let alice = student(&pool, "alice").await?;
        crate::db::policies::set(
            &pool,
            a,
            alice,
            r#"{"workspace": {"time_limit": "1.5x"}}"#,
            "",
            alice,
        )
        .await?;
        let s = started(&pool, &starting(a, alice, build, "aaaa"))
            .await?
            .session()
            .unwrap();
        let all = open(&pool).await?;
        assert_eq!(all.len(), 1);
        let c = &all[0];
        assert_eq!(c.session.as_ref().map(|s| s.id), Some(s));
        assert_eq!(
            c.policies.file.as_deref(),
            Some(r#"{"workspace": {"time_limit": "60m"}}"#)
        );
        assert!(c.policies.course.contains("attempts"));
        assert!(c.policies.own.as_deref().unwrap().contains("1.5x"));

        let mut conn = pool.acquire().await?;
        assert_eq!(live_ids(&mut conn).await?, [s]);
        stop_for_later(&pool, c.attempt.id, None, None, Change::default()).await?;
        assert!(open(&pool).await?.is_empty(), "stopped for later");
        assert!(live_ids(&mut conn).await?.is_empty());
        Ok(())
    }

    #[sqlx::test]
    async fn an_attempts_end_follows_its_policies(pool: PgPool) -> sqlx::Result<()> {
        let (a, build) = workspace(
            &pool,
            r#"{"dates": {"open": "always", "due": "2999-01-01T00:00:00Z"},
                "workspace": {"time_limit": "60m"}}"#,
        )
        .await?;
        let alice = student(&pool, "alice").await?;
        let s = started(&pool, &starting(a, alice, build, "aaaa"))
            .await?
            .session()
            .unwrap();
        let c = session(&pool, s).await?.unwrap();
        assert_eq!(
            c.ending(1_000).unwrap(),
            Some((1_000 + 3_600_000, EndedBy::Limit)),
            "not ready yet: as if it started now"
        );
        add_time(&pool, c.attempt.id, 5, Change::default()).await?;
        let c = session(&pool, s).await?.unwrap();
        assert_eq!(
            c.ending(1_000).unwrap(),
            Some((1_000 + 3_900_000, EndedBy::Limit))
        );
        stop_for_later(&pool, c.attempt.id, None, None, Change::default()).await?;
        resume(
            &pool,
            c.attempt.id,
            Some(Grant::Ms(60_000)),
            Change::default(),
        )
        .await?;
        let c = session(&pool, s).await?.unwrap();
        assert_eq!(
            c.ending(1_000).unwrap(),
            None,
            "the grant starts at the ready"
        );
        Ok(())
    }

    #[sqlx::test]
    async fn session_changes_are_announced(pool: PgPool) -> sqlx::Result<()> {
        let (a, build) = workspace(&pool, "{}").await?;
        let alice = student(&pool, "alice").await?;
        let mut listener = sqlx::postgres::PgListener::connect_with(&pool).await?;
        listener.listen(crate::db::events::CHANNEL).await?;
        let s = started(&pool, &starting(a, alice, build, "aaaa"))
            .await?
            .session()
            .unwrap();
        let mut seen = Vec::new();
        while let Ok(Ok(n)) =
            tokio::time::timeout(std::time::Duration::from_millis(300), listener.recv()).await
        {
            seen.push(n.payload().to_owned());
        }
        assert!(
            seen.iter().any(|e| e.contains(r#""kind" : "student""#)
                && e.contains(&format!(r#""user" : {alice}"#))
                && e.contains(r#""what" : "session""#)),
            "{seen:?}"
        );
        admit(&pool).await?;
        mark_ready(&pool, s).await?;
        let ready = tokio::time::timeout(std::time::Duration::from_secs(5), listener.recv()).await;
        assert!(ready.is_ok(), "ready is announced");
        Ok(())
    }
}
