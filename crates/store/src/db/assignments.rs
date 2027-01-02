//! `assignments`, `assignment_uploads` and `assignment_builds` queries.
//!
//! Assignments belong to a course: `(course_id, slug)` names one, `id` keys it.
//!
//! A build attempt moves through `build_status` (running → succeeded | failed |
//! superseded) and then `validation_status` (pending → running → passed | failed |
//! skipped | invalid); `finished_at` marks the whole attempt as over. Writes that
//! finish a stage only apply to attempts still in flight, so a superseded attempt
//! can't be overwritten by its late-finishing Job.

use std::str::FromStr;

use sqlx::PgPool;

use crate::db::submissions::REGRADE_PRIORITY;
use crate::{
    Assignment, AssignmentBuild, AssignmentBuildStatus, AssignmentUpload, BuildSettings, Isolation,
    Notify, PlatformKind, RunReason, ValidationStatus,
};

/// `assignment_builds` as [`BuildRow`] reads it: one copy of the column list
/// for every query, still checked at compile time (sqlx joins `+`-separated
/// literals).
macro_rules! select_builds {
    ($tail:literal $(, $arg:expr)* $(,)?) => {
        sqlx::query_as!(
            BuildRow,
            r#"SELECT id, uid, assignment_id,
                      (SELECT a.course_id FROM assignments a WHERE a.id = assignment_id) AS "course_id!",
                      (SELECT a.slug FROM assignments a WHERE a.id = assignment_id) AS "slug!",
                      upload_id, image_hash, image_ref, session_image_ref, build_status,
                      validation_status, results::text AS "results?", validation_problems,
                      error, finished_at IS NOT NULL AS "finished!", platform, isolation,
                      egress::text AS "egress?", submission::text AS "submission?",
                      policy::text AS "policy?", runtime_params::text AS "runtime_params?",
                      uploaded_by,
                      (SELECT u.email FROM users u WHERE u.id = uploaded_by) AS uploaded_by_email,
                      rebuild_of,
                      to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "started_at!",
                      (EXTRACT(EPOCH FROM built_at - started_at) * 1000)::bigint AS build_ms,
                      (EXTRACT(EPOCH FROM finished_at - validation_started_at) * 1000)::bigint AS validation_ms,
                      image_deleted_at IS NOT NULL AS "image_deleted!",
                      build_log_lines, validation_log_lines, upload_warnings
                 FROM assignment_builds "# + $tail
            $(, $arg)*
        )
    };
}

/// Create the course's assignment, or update its name.
pub async fn upsert_assignment(
    pool: &PgPool,
    course: &str,
    slug: &str,
    name: &str,
) -> sqlx::Result<Assignment> {
    sqlx::query_as!(
        Assignment,
        "INSERT INTO assignments (course_id, slug, name) VALUES ($1, $2, $3)
         ON CONFLICT (course_id, slug) DO UPDATE SET name = EXCLUDED.name, updated_at = now()
         RETURNING id, course_id, slug, name, current_build_id",
        course,
        slug,
        name
    )
    .fetch_one(pool)
    .await
}

/// A course's assignment by its slug.
pub async fn assignment(
    pool: &PgPool,
    course: &str,
    slug: &str,
) -> sqlx::Result<Option<Assignment>> {
    sqlx::query_as!(
        Assignment,
        "SELECT id, course_id, slug, name, current_build_id FROM assignments
          WHERE course_id = $1 AND slug = $2",
        course,
        slug
    )
    .fetch_optional(pool)
    .await
}

pub async fn assignment_by_id<'e>(
    db: impl sqlx::PgExecutor<'e>,
    id: i64,
) -> sqlx::Result<Option<Assignment>> {
    sqlx::query_as!(
        Assignment,
        "SELECT id, course_id, slug, name, current_build_id FROM assignments WHERE id = $1",
        id
    )
    .fetch_optional(db)
    .await
}

/// A course's assignments, by slug.
pub async fn assignments_in(pool: &PgPool, course: &str) -> sqlx::Result<Vec<Assignment>> {
    sqlx::query_as!(
        Assignment,
        "SELECT id, course_id, slug, name, current_build_id FROM assignments
          WHERE course_id = $1 ORDER BY slug",
        course
    )
    .fetch_all(pool)
    .await
}

/// An assignment's attempts, latest first.
pub async fn builds_of(
    pool: &PgPool,
    assignment_id: i64,
    limit: i64,
) -> sqlx::Result<Vec<AssignmentBuild>> {
    select_builds!(
        "WHERE assignment_id = $1 ORDER BY id DESC LIMIT $2",
        assignment_id,
        limit
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(AssignmentBuild::try_from)
    .collect()
}

/// The course's policy for an assignment, as stored: JSON text for its edits
/// (`{"dates": {...}}`), and when results were released (RFC 3339).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoursePolicy {
    pub policy_overrides: String,
    pub released_at: Option<String>,
}

pub async fn course_policy(pool: &PgPool, assignment_id: i64) -> sqlx::Result<CoursePolicy> {
    sqlx::query_as!(
        CoursePolicy,
        r#"SELECT policy_overrides::text AS "policy_overrides!",
                  to_char(released_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS released_at
             FROM assignments WHERE id = $1"#,
        assignment_id
    )
    .fetch_one(pool)
    .await
}

/// Read-modify-write the course's policy edits, so concurrent edits don't lose
/// each other: `edit` gets the stored JSON and returns the new JSON, or a
/// refusal (which changes nothing).
pub async fn edit_policy_overrides<E>(
    pool: &PgPool,
    assignment_id: i64,
    edit: impl FnOnce(&str) -> Result<String, E>,
) -> sqlx::Result<Result<String, E>> {
    let mut tx = pool.begin().await?;
    let current = sqlx::query_scalar!(
        r#"SELECT policy_overrides::text AS "j!" FROM assignments WHERE id = $1 FOR UPDATE"#,
        assignment_id
    )
    .fetch_one(&mut *tx)
    .await?;
    let next = match edit(&current) {
        Ok(next) => next,
        Err(e) => return Ok(Err(e)),
    };
    sqlx::query!(
        "UPDATE assignments SET policy_overrides = $2::text::jsonb WHERE id = $1",
        assignment_id,
        next
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Ok(next))
}

/// Release results (or with `false`, take the release back). Returns whether
/// they were released before.
pub async fn set_released(pool: &PgPool, assignment_id: i64, released: bool) -> sqlx::Result<bool> {
    let before = sqlx::query_scalar!(
        r#"UPDATE assignments a SET released_at = CASE WHEN $2 THEN COALESCE(old.released_at, now()) END
             FROM assignments old
            WHERE a.id = $1 AND old.id = a.id
        RETURNING old.released_at IS NOT NULL AS "was!""#,
        assignment_id,
        released
    )
    .fetch_one(pool)
    .await?;
    Ok(before)
}

/// Ask for the course's date edits to be cleared once this build becomes
/// current. Returns false if the attempt is no longer in flight.
pub async fn request_take_dates(pool: &PgPool, build: i64) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE assignment_builds SET take_dates = true WHERE id = $1 AND finished_at IS NULL",
        build
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Record an uploaded tree (re-uploading the same tree refreshes `uploaded_at`).
pub async fn record_upload(
    pool: &PgPool,
    assignment_id: i64,
    tree_hash: &str,
    object_key: &str,
    size_bytes: i64,
) -> sqlx::Result<AssignmentUpload> {
    let row = sqlx::query!(
        "INSERT INTO assignment_uploads (assignment_id, tree_hash, object_key, size_bytes)
         VALUES ($1, $2, $3, $4)
         ON CONFLICT (assignment_id, tree_hash) DO UPDATE
           SET object_key = EXCLUDED.object_key,
               size_bytes = EXCLUDED.size_bytes,
               uploaded_at = now()
         RETURNING id",
        assignment_id,
        tree_hash,
        object_key,
        size_bytes
    )
    .fetch_one(pool)
    .await?;
    Ok(AssignmentUpload {
        id: row.id,
        assignment_id,
        tree_hash: tree_hash.into(),
        object_key: object_key.into(),
        size_bytes,
    })
}

/// Images something still needs: each assignment's current build, builds in
/// flight, and builds with test runs waiting or running; their session images
/// too.
pub async fn image_refs_in_use(pool: &PgPool) -> sqlx::Result<Vec<String>> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT r AS "r!" FROM assignment_builds b,
                  unnest(ARRAY[b.image_ref, b.session_image_ref]) AS r
            WHERE r IS NOT NULL
              AND (b.id IN (SELECT current_build_id FROM assignments WHERE current_build_id IS NOT NULL)
                   OR b.finished_at IS NULL
                   OR EXISTS (SELECT 1 FROM grading_runs g
                               WHERE g.build_id = b.id AND g.status IN ('queued', 'grading')))"#
    )
    .fetch_all(pool)
    .await
}

/// Record that these images (`repository:tag`, without the registry's host)
/// were deleted; returns how many builds used them. A build's session image
/// going counts too: the two are in use together.
pub async fn images_deleted(pool: &PgPool, images: &[String]) -> sqlx::Result<u64> {
    let done = sqlx::query!(
        "UPDATE assignment_builds SET image_deleted_at = now()
          WHERE (substr(image_ref, strpos(image_ref, '/') + 1) = ANY($1)
                 OR substr(session_image_ref, strpos(session_image_ref, '/') + 1) = ANY($1))
            AND image_deleted_at IS NULL",
        images
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

/// A build attempt about to open.
#[derive(Clone, Debug)]
pub struct NewBuild<'a> {
    pub assignment_id: i64,
    pub upload_id: i64,
    pub image_hash: &'a str,
    pub image_ref: &'a str,
    /// A workspace's session image; `None` for uploads.
    pub session_image_ref: Option<&'a str>,
    /// What its test runs need.
    pub settings: &'a BuildSettings,
    /// The file's `assignment:` policy as JSON text.
    pub policy: &'a str,
    /// The platform's runtime params (declarations and the file's values) as
    /// a JSON array.
    pub runtime_params: &'a str,
    /// Who started it (an upload, or making an old build current).
    pub uploaded_by: Option<i64>,
    /// The build whose upload this builds again (its image was cleaned up).
    pub rebuild_of: Option<i64>,
}

/// Open a build attempt (`build_status = running`, validation pending), with
/// the settings its test runs need, the file's policy and its runtime params.
///
/// Fails with a unique violation if the assignment already has an attempt in
/// flight; supersede it first.
pub async fn start_build<'e>(db: impl sqlx::PgExecutor<'e>, b: &NewBuild<'_>) -> sqlx::Result<i64> {
    let row = sqlx::query!(
        "INSERT INTO assignment_builds
           (assignment_id, upload_id, image_hash, image_ref, build_status,
            platform, isolation, egress, submission, policy, runtime_params, uploaded_by,
            rebuild_of, session_image_ref)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8::text::jsonb, $9::text::jsonb, $10::text::jsonb,
                 $11::text::jsonb, $12, $13, $14)
         RETURNING id",
        b.assignment_id,
        b.upload_id,
        b.image_hash,
        b.image_ref,
        AssignmentBuildStatus::Running.to_string(),
        b.settings.platform.as_str(),
        b.settings.isolation.to_string(),
        b.settings.egress,
        b.settings.submission,
        b.policy,
        b.runtime_params,
        b.uploaded_by,
        b.rebuild_of,
        b.session_image_ref
    )
    .fetch_one(db)
    .await?;
    Ok(row.id)
}

/// What intake warned about when it checked the build's upload.
pub async fn record_upload_warnings<'e>(
    db: impl sqlx::PgExecutor<'e>,
    build: i64,
    warnings: &[String],
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE assignment_builds SET upload_warnings = $2 WHERE id = $1",
        build,
        warnings
    )
    .execute(db)
    .await?;
    Ok(())
}

/// The ingredient files (sha256) a build attempt declared.
pub async fn record_ingredients<'e>(
    db: impl sqlx::PgExecutor<'e>,
    build: i64,
    sha256s: &[String],
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE assignment_builds SET ingredients = $2 WHERE id = $1",
        build,
        sha256s
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Ingredients a build still in flight declared (assignment and OS builds):
/// not to be deleted, though no recipe pins them any more.
pub async fn ingredients_in_flight(pool: &PgPool) -> sqlx::Result<Vec<String>> {
    let rows = sqlx::query_scalar!(
        r#"SELECT DISTINCT unnest(ingredients) AS "sha256!"
             FROM assignment_builds WHERE build_status = 'running'
           UNION
           SELECT DISTINCT unnest(ingredients)
             FROM build_runs WHERE status = 'running'"#
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// Record the image build's outcome. A failed build also ends the attempt.
/// Returns false if the attempt is no longer in flight (e.g. superseded).
pub async fn finish_build(
    pool: &PgPool,
    build: i64,
    succeeded: bool,
    error: Option<&str>,
) -> sqlx::Result<bool> {
    let status = if succeeded {
        AssignmentBuildStatus::Succeeded
    } else {
        AssignmentBuildStatus::Failed
    };
    let done = sqlx::query!(
        "UPDATE assignment_builds
            SET build_status = $2, error = $3, built_at = now(),
                finished_at = CASE WHEN $4 THEN NULL ELSE now() END
          WHERE id = $1 AND finished_at IS NULL AND build_status = 'running'",
        build,
        status.to_string(),
        error,
        succeeded
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Save the settings of a build from before they were recorded at dispatch.
pub async fn set_build_settings<'e>(
    db: impl sqlx::PgExecutor<'e>,
    build: i64,
    settings: &BuildSettings,
) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE assignment_builds
            SET platform = $2, isolation = $3, egress = $4::text::jsonb, submission = $5::text::jsonb
          WHERE id = $1",
        build,
        settings.platform.as_str(),
        settings.isolation.to_string(),
        settings.egress,
        settings.submission
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Mark validation as running (admission does this in its release
/// transaction). Returns false if the attempt is no longer in flight.
pub async fn start_validation<'e>(db: impl sqlx::PgExecutor<'e>, build: i64) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE assignment_builds SET validation_status = $2, validation_started_at = now()
          WHERE id = $1 AND finished_at IS NULL AND build_status = 'succeeded'",
        build,
        ValidationStatus::Running.to_string()
    )
    .execute(db)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// One attempt by id, whatever its assignment.
pub async fn build_by_id<'e>(
    db: impl sqlx::PgExecutor<'e>,
    build: i64,
) -> sqlx::Result<Option<AssignmentBuild>> {
    select_builds!("WHERE id = $1", build)
        .fetch_optional(db)
        .await?
        .map(AssignmentBuild::try_from)
        .transpose()
}

/// Record validation's outcome and end the attempt. `results` is the parsed
/// results as JSON text (`None` for skipped and invalid). A usable outcome
/// (passed or skipped) makes this the assignment's current build and, if the
/// upload asked for a regrade, queues one for every student's latest
/// submission, atomically. Returns false if the attempt is no longer in flight.
pub async fn finish_validation(
    pool: &PgPool,
    build: i64,
    status: ValidationStatus,
    results: Option<&str>,
    problems: &[String],
) -> sqlx::Result<bool> {
    let mut tx = pool.begin().await?;
    let row = sqlx::query!(
        "UPDATE assignment_builds
            SET validation_status = $2, results = $3::text::jsonb,
                validation_problems = $4, finished_at = now()
          WHERE id = $1 AND finished_at IS NULL AND build_status = 'succeeded'
          RETURNING assignment_id, regrade_notify, take_dates",
        build,
        status.to_string(),
        results,
        problems
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Ok(false);
    };
    if status.is_usable() {
        sqlx::query!(
            "UPDATE assignments
                SET current_build_id = $2, current_since = now(), updated_at = now(),
                    policy_overrides = CASE WHEN $3 THEN policy_overrides - 'dates' ELSE policy_overrides END
              WHERE id = $1",
            row.assignment_id,
            build,
            row.take_dates
        )
        .execute(&mut *tx)
        .await?;
        if let Some(notify) = row.regrade_notify {
            queue_regrades(
                &mut tx,
                row.assignment_id,
                build,
                &notify,
                RegradeScope::All,
                None,
            )
            .await?;
        }
    }
    tx.commit().await?;
    Ok(true)
}

/// Which counting submissions a regrade batch covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum_macros::Display, strum_macros::EnumString)]
#[strum(serialize_all = "lowercase")]
pub enum RegradeScope {
    /// Everyone's, when a build becomes current.
    All,
    /// Those whose results came from another build than `build`.
    Outdated,
    /// One submission (see `submissions::regrade_one`).
    One,
}

/// A regrade batch: a new run against `build` for each owner's counting
/// submission, and under `highest` each of their graded ones (`All`), or only
/// those graded on another build (`Outdated`), queued behind new submissions.
/// Returns how many runs it queued.
pub(crate) async fn queue_regrades(
    tx: &mut sqlx::PgConnection,
    assignment_id: i64,
    build: i64,
    notify: &str,
    scope: RegradeScope,
    requested_by: Option<i64>,
) -> sqlx::Result<i64> {
    let batch = sqlx::query!(
        "INSERT INTO regrade_batches (assignment_id, build_id, notify, runs, scope, requested_by)
         VALUES ($1, $2, $3, 0, $4, $5) RETURNING id",
        assignment_id,
        build,
        notify,
        scope.to_string(),
        requested_by
    )
    .fetch_one(&mut *tx)
    .await?
    .id;
    let covered = crate::db::submissions::regrade_scope(tx, assignment_id).await?;
    let runs = sqlx::query!(
        "INSERT INTO grading_runs (submission_id, build_id, reason, regrade_batch_id)
         SELECT c.id, $2, $3, $4 FROM unnest($1::int8[]) AS c(id)
          WHERE NOT $5 OR EXISTS (
                SELECT 1 FROM grading_runs g
                 WHERE g.id = (SELECT max(id) FROM grading_runs WHERE submission_id = c.id)
                   AND g.build_id <> $2 AND g.status IN ('graded', 'error'))
          ORDER BY c.id",
        &covered,
        build,
        RunReason::Regrade.to_string(),
        batch,
        scope == RegradeScope::Outdated
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    sqlx::query!(
        "INSERT INTO run_queue (grading_run_id, priority)
         SELECT id, $2 FROM grading_runs WHERE regrade_batch_id = $1 ORDER BY id",
        batch,
        REGRADE_PRIORITY
    )
    .execute(&mut *tx)
    .await?;
    crate::db::queue::wake(&mut *tx).await?;
    sqlx::query!(
        "UPDATE regrade_batches SET runs = $2 WHERE id = $1",
        batch,
        i32::try_from(runs).unwrap_or(i32::MAX)
    )
    .execute(&mut *tx)
    .await?;
    Ok(i64::try_from(runs).unwrap_or(i64::MAX))
}

/// Regrade every counting submission (under `highest`, every graded one)
/// whose results came from another build than the current one (`requested_by`
/// asked). `None` without a current build.
pub async fn regrade_outdated(
    pool: &PgPool,
    assignment_id: i64,
    notify: Notify,
    requested_by: i64,
) -> sqlx::Result<Option<i64>> {
    let mut tx = pool.begin().await?;
    let current = sqlx::query_scalar!(
        "SELECT current_build_id FROM assignments WHERE id = $1 FOR UPDATE",
        assignment_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .flatten();
    let Some(build) = current else {
        return Ok(None);
    };
    let runs = queue_regrades(
        &mut tx,
        assignment_id,
        build,
        &notify.to_string(),
        RegradeScope::Outdated,
        Some(requested_by),
    )
    .await?;
    tx.commit().await?;
    Ok(Some(runs))
}

/// How many counting submissions have results from another build than the
/// current one (the same set a regrade covers: staff and dropped included).
pub async fn outdated_count(pool: &PgPool, assignment_id: i64) -> sqlx::Result<i64> {
    let current = current_build_id(pool, assignment_id).await?;
    outdated_if_current(pool, assignment_id, current).await
}

/// How many counting submissions would have outdated results with `build`
/// current: those last graded on another build (`None`: a build not made
/// yet, so every graded or failed one).
pub async fn outdated_if_current(
    pool: &PgPool,
    assignment_id: i64,
    build: Option<i64>,
) -> sqlx::Result<i64> {
    let mut conn = pool.acquire().await?;
    let covered = crate::db::submissions::regrade_scope(&mut conn, assignment_id).await?;
    let n = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM unnest($1::int8[]) AS c(id)
            WHERE EXISTS (
                  SELECT 1 FROM grading_runs g
                   WHERE g.id = (SELECT max(id) FROM grading_runs WHERE submission_id = c.id)
                     AND g.build_id IS DISTINCT FROM $2
                     AND g.status IN ('graded', 'error'))"#,
        &covered,
        build
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(n)
}

/// Ask for every student's latest submission to be regraded once this build
/// becomes current. Returns false if the attempt is no longer in flight.
pub async fn request_regrade(pool: &PgPool, build: i64, notify: Notify) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE assignment_builds SET regrade_notify = $2 WHERE id = $1 AND finished_at IS NULL",
        build,
        notify.to_string()
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Cancel an in-flight attempt because a newer upload replaces it, dropping
/// its validation from the queue if it's waiting there. Returns false if it
/// had already finished.
pub async fn supersede(conn: &mut sqlx::PgConnection, build: i64) -> sqlx::Result<bool> {
    // A savepoint when the caller is already in a transaction.
    let mut tx = sqlx::Connection::begin(conn).await?;
    let done = sqlx::query!(
        "UPDATE assignment_builds SET build_status = $2, finished_at = now()
          WHERE id = $1 AND finished_at IS NULL",
        build,
        AssignmentBuildStatus::Superseded.to_string()
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query!(
        "DELETE FROM run_queue WHERE build_id = $1 AND released_at IS NULL",
        build
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(done.rows_affected() == 1)
}

/// What making a build current did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MadeCurrent {
    /// It's current now; `cancelled` is the attempt that was in flight.
    Current {
        cancelled: Option<i64>,
    },
    AlreadyCurrent,
    /// Its image was cleaned up: its upload has to be built again (which
    /// supersedes whatever is in flight).
    NeedsRebuild {
        upload_id: i64,
    },
    /// It didn't build, or didn't pass (or skip) validation.
    NotUsable,
}

/// Make one of an assignment's earlier builds current: cancel any attempt in
/// flight, then switch, and queue a regrade if asked, atomically. Dates and
/// visibility don't change. `None` if the assignment has no such build.
pub async fn make_current(
    conn: &mut sqlx::PgConnection,
    assignment_id: i64,
    build: i64,
    regrade: Option<Notify>,
) -> sqlx::Result<Option<MadeCurrent>> {
    // A savepoint when the caller is already in a transaction.
    let mut tx = sqlx::Connection::begin(conn).await?;
    let current = sqlx::query_scalar!(
        "SELECT current_build_id FROM assignments WHERE id = $1 FOR UPDATE",
        assignment_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current) = current else {
        return Ok(None);
    };
    let Some(b) = select_builds!("WHERE assignment_id = $1 AND id = $2", assignment_id, build)
        .fetch_optional(&mut *tx)
        .await?
        .map(AssignmentBuild::try_from)
        .transpose()?
    else {
        return Ok(None);
    };
    if !(b.finished
        && b.build_status == AssignmentBuildStatus::Succeeded
        && b.validation_status.is_usable())
    {
        return Ok(Some(MadeCurrent::NotUsable));
    }
    if current == Some(build) {
        return Ok(Some(MadeCurrent::AlreadyCurrent));
    }
    if b.image_deleted {
        return Ok(Some(MadeCurrent::NeedsRebuild {
            upload_id: b.upload_id,
        }));
    }
    let cancelled = match in_flight_for(&mut *tx, assignment_id).await? {
        Some(flying) => supersede(&mut tx, flying.id).await?.then_some(flying.id),
        None => None,
    };
    sqlx::query!(
        "UPDATE assignments SET current_build_id = $2, current_since = now(), updated_at = now()
          WHERE id = $1",
        assignment_id,
        build
    )
    .execute(&mut *tx)
    .await?;
    if let Some(notify) = regrade {
        queue_regrades(
            &mut tx,
            assignment_id,
            build,
            &notify.to_string(),
            RegradeScope::All,
            None,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Some(MadeCurrent::Current { cancelled }))
}

/// An assignment's attempts, latest first, older than `before` when given.
pub async fn builds_before(
    pool: &PgPool,
    assignment_id: i64,
    before: Option<i64>,
    limit: i64,
) -> sqlx::Result<Vec<AssignmentBuild>> {
    select_builds!(
        "WHERE assignment_id = $1 AND ($2::bigint IS NULL OR id < $2) ORDER BY id DESC LIMIT $3",
        assignment_id,
        before,
        limit
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(AssignmentBuild::try_from)
    .collect()
}

/// A build attempt's two phases, each with its own log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogPhase {
    Build,
    Validation,
}

impl LogPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Build => "build",
            Self::Validation => "validation",
        }
    }
}

/// Record that a phase's log is stored, and how many lines it has.
pub async fn log_stored(
    pool: &PgPool,
    build: i64,
    phase: LogPhase,
    lines: i32,
) -> sqlx::Result<()> {
    match phase {
        LogPhase::Build => {
            sqlx::query!(
                "UPDATE assignment_builds SET build_log_lines = $2 WHERE id = $1",
                build,
                lines
            )
            .execute(pool)
            .await?
        }
        LogPhase::Validation => {
            sqlx::query!(
                "UPDATE assignment_builds SET validation_log_lines = $2 WHERE id = $1",
                build,
                lines
            )
            .execute(pool)
            .await?
        }
    };
    Ok(())
}

/// Builds that finished more than `days` ago and still have a log kept, as
/// (id, uid).
pub async fn expired_logs(pool: &PgPool, days: i32) -> sqlx::Result<Vec<(i64, String)>> {
    Ok(sqlx::query!(
        "SELECT id, uid FROM assignment_builds
          WHERE finished_at < now() - make_interval(days => $1)
            AND (build_log_lines IS NOT NULL OR validation_log_lines IS NOT NULL)
          ORDER BY id",
        days
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(|r| (r.id, r.uid))
    .collect())
}

/// Record that a build's logs were deleted.
pub async fn logs_forgotten(pool: &PgPool, build: i64) -> sqlx::Result<()> {
    sqlx::query!(
        "UPDATE assignment_builds SET build_log_lines = NULL, validation_log_lines = NULL
          WHERE id = $1",
        build
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// The assignment's attempt in flight, if any.
pub async fn in_flight_for<'e>(
    db: impl sqlx::PgExecutor<'e>,
    assignment_id: i64,
) -> sqlx::Result<Option<AssignmentBuild>> {
    select_builds!(
        "WHERE assignment_id = $1 AND finished_at IS NULL",
        assignment_id
    )
    .fetch_optional(db)
    .await?
    .map(AssignmentBuild::try_from)
    .transpose()
}

/// Every attempt in flight: what reconcile adopts after a restart.
pub async fn in_flight(pool: &PgPool) -> sqlx::Result<Vec<AssignmentBuild>> {
    select_builds!("WHERE finished_at IS NULL ORDER BY started_at")
        .fetch_all(pool)
        .await?
        .into_iter()
        .map(AssignmentBuild::try_from)
        .collect()
}

/// One attempt of an assignment (for the status endpoint).
pub async fn get_build(
    pool: &PgPool,
    assignment_id: i64,
    build: i64,
) -> sqlx::Result<Option<AssignmentBuild>> {
    select_builds!("WHERE assignment_id = $1 AND id = $2", assignment_id, build)
        .fetch_optional(pool)
        .await?
        .map(AssignmentBuild::try_from)
        .transpose()
}

/// Uploads that never got a build attempt (jobs stopped between storing and
/// dispatching): reconcile dispatches them.
pub async fn uploads_without_builds(pool: &PgPool) -> sqlx::Result<Vec<AssignmentUpload>> {
    let rows = sqlx::query_as!(
        AssignmentUpload,
        "SELECT u.id, u.assignment_id, u.tree_hash, u.object_key, u.size_bytes
           FROM assignment_uploads u
          WHERE NOT EXISTS (SELECT 1 FROM assignment_builds b WHERE b.upload_id = u.id)
          ORDER BY u.uploaded_at"
    )
    .fetch_all(pool)
    .await?;
    Ok(rows)
}

/// One upload by id.
pub async fn get_upload<'e>(
    db: impl sqlx::PgExecutor<'e>,
    upload: i64,
) -> sqlx::Result<Option<AssignmentUpload>> {
    sqlx::query_as!(
        AssignmentUpload,
        "SELECT id, assignment_id, tree_hash, object_key, size_bytes
           FROM assignment_uploads WHERE id = $1",
        upload
    )
    .fetch_optional(db)
    .await
}

/// The assignment's current (usable) build, if any.
pub async fn current_build_id(pool: &PgPool, assignment_id: i64) -> sqlx::Result<Option<i64>> {
    let row = sqlx::query!(
        "SELECT current_build_id FROM assignments WHERE id = $1",
        assignment_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.and_then(|r| r.current_build_id))
}

/// When the current build became current (RFC 3339).
pub async fn current_since(pool: &PgPool, assignment_id: i64) -> sqlx::Result<Option<String>> {
    sqlx::query_scalar!(
        r#"SELECT to_char(current_since AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"')
             FROM assignments WHERE id = $1"#,
        assignment_id
    )
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
}

/// The latest regrade's runs done and in all, while some are still to run.
pub async fn regrading(pool: &PgPool, assignment_id: i64) -> sqlx::Result<Option<(i64, i64)>> {
    let row = sqlx::query!(
        r#"SELECT b.runs::bigint AS "total!",
                  (SELECT count(*) FROM grading_runs g
                    WHERE g.regrade_batch_id = b.id AND g.status IN ('graded', 'error')) AS "done!"
             FROM regrade_batches b WHERE b.assignment_id = $1 AND b.scope <> 'one'
            ORDER BY b.id DESC LIMIT 1"#,
        assignment_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.filter(|r| r.done < r.total).map(|r| (r.done, r.total)))
}

/// `assignment_builds` as stored; statuses are parsed into their enums.
struct BuildRow {
    id: i64,
    uid: String,
    assignment_id: i64,
    course_id: String,
    slug: String,
    upload_id: i64,
    image_hash: String,
    image_ref: String,
    session_image_ref: Option<String>,
    build_status: String,
    validation_status: String,
    results: Option<String>,
    validation_problems: Vec<String>,
    error: Option<String>,
    finished: bool,
    platform: Option<String>,
    isolation: Option<String>,
    egress: Option<String>,
    submission: Option<String>,
    policy: Option<String>,
    runtime_params: Option<String>,
    uploaded_by: Option<i64>,
    uploaded_by_email: Option<String>,
    rebuild_of: Option<i64>,
    started_at: String,
    build_ms: Option<i64>,
    validation_ms: Option<i64>,
    image_deleted: bool,
    build_log_lines: Option<i32>,
    validation_log_lines: Option<i32>,
    upload_warnings: Vec<String>,
}

impl TryFrom<BuildRow> for AssignmentBuild {
    type Error = sqlx::Error;

    fn try_from(row: BuildRow) -> sqlx::Result<Self> {
        let decode = |e: strum::ParseError| sqlx::Error::Decode(Box::new(e));
        Ok(Self {
            id: row.id,
            uid: row.uid,
            assignment_id: row.assignment_id,
            course_id: row.course_id,
            slug: row.slug,
            upload_id: row.upload_id,
            image_hash: row.image_hash,
            image_ref: row.image_ref,
            session_image_ref: row.session_image_ref,
            build_status: AssignmentBuildStatus::from_str(&row.build_status).map_err(decode)?,
            validation_status: ValidationStatus::from_str(&row.validation_status)
                .map_err(decode)?,
            results: row.results,
            validation_problems: row.validation_problems,
            error: row.error,
            finished: row.finished,
            settings: match (row.platform, row.isolation, row.egress, row.submission) {
                (Some(platform), Some(isolation), Some(egress), Some(submission)) => {
                    Some(BuildSettings {
                        platform: PlatformKind::try_from(platform)
                            .map_err(|e| sqlx::Error::Decode(e.into()))?,
                        isolation: Isolation::from_str(&isolation).map_err(decode)?,
                        egress,
                        submission,
                    })
                }
                _ => None,
            },
            policy: row.policy,
            runtime_params: row.runtime_params,
            uploaded_by: row.uploaded_by,
            uploaded_by_email: row.uploaded_by_email,
            rebuild_of: row.rebuild_of,
            started_at: row.started_at,
            build_ms: row.build_ms,
            validation_ms: row.validation_ms,
            image_deleted: row.image_deleted,
            build_log_lines: row.build_log_lines,
            validation_log_lines: row.validation_log_lines,
            upload_warnings: row.upload_warnings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn uploaded(pool: &PgPool, slug: &str, tree: &str) -> sqlx::Result<AssignmentUpload> {
        let a = crate::db::test_assignment(pool, slug).await?;
        record_upload(
            pool,
            a.id,
            tree,
            &format!("assignments/c/{slug}/{tree}.tgz"),
            1234,
        )
        .await
    }

    #[sqlx::test]
    async fn assignments_are_per_course_and_follow_renames(pool: PgPool) -> sqlx::Result<()> {
        let a = crate::db::test_assignment(&pool, "ll").await?;
        sqlx::query!("INSERT INTO courses (id, name) VALUES ('d', 'D')")
            .execute(&pool)
            .await?;
        let b = upsert_assignment(&pool, "d", "ll", "Linked List (D)").await?;
        assert_ne!(a.id, b.id, "the same slug in two courses");
        let again = upsert_assignment(&pool, "c", "ll", "Renamed").await?;
        assert_eq!((again.id, again.name.as_str()), (a.id, "Renamed"));
        assert_eq!(assignments_in(&pool, "d").await?, std::slice::from_ref(&b));

        crate::db::accounts::rename_course(&pool, "d", Some("d2"), None).await?;
        let moved = assignment(&pool, "d2", "ll").await?.unwrap();
        assert_eq!((moved.id, moved.course_id.as_str()), (b.id, "d2"));
        assert_eq!(assignment(&pool, "d", "ll").await?, None);

        let up = uploaded(&pool, "ll", "tree-a").await?;
        let first = start_build(&pool, &crate::db::test_build(&up, "img-a", "reg/a:1")).await?;
        supersede(&mut *pool.acquire().await?, first).await?;
        let second = start_build(&pool, &crate::db::test_build(&up, "img-b", "reg/a:2")).await?;
        let builds = builds_of(&pool, a.id, 10).await?;
        assert_eq!(
            builds.iter().map(|b| b.id).collect::<Vec<_>>(),
            [second, first]
        );
        assert_eq!(
            (
                builds[0].course_id.as_str(),
                builds[0].slug.as_str(),
                builds[0].policy.as_deref()
            ),
            ("c", "ll", Some("{}"))
        );
        Ok(())
    }

    #[sqlx::test]
    async fn the_course_policy_is_edited_released_and_taken_back(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let a = up.assignment_id;
        let fresh = course_policy(&pool, a).await?;
        assert_eq!(
            (fresh.policy_overrides.as_str(), fresh.released_at),
            ("{}", None)
        );
        let set = edit_policy_overrides(&pool, a, |old| {
            assert_eq!(old, "{}");
            Ok::<_, String>(r#"{"dates": {"due": "2026-09-08T23:59:00-04:00"}}"#.to_owned())
        })
        .await?;
        assert!(set.is_ok());
        let refused = edit_policy_overrides(&pool, a, |_| Err("nope")).await?;
        assert_eq!(refused, Err("nope"));
        assert!(
            course_policy(&pool, a)
                .await?
                .policy_overrides
                .contains("2026-09-08"),
            "kept"
        );

        assert!(!set_released(&pool, a, true).await?);
        let at = course_policy(&pool, a).await?.released_at.unwrap();
        assert!(set_released(&pool, a, true).await?, "already released");
        assert_eq!(
            course_policy(&pool, a).await?.released_at.unwrap(),
            at,
            "the first time stays"
        );
        assert!(set_released(&pool, a, false).await?);
        assert_eq!(course_policy(&pool, a).await?.released_at, None);

        // --take-dates: the edits go when the build becomes current.
        let b = start_build(&pool, &crate::db::test_build(&up, "img-a", "reg/a:1")).await?;
        assert!(request_take_dates(&pool, b).await?);
        finish_build(&pool, b, true, None).await?;
        assert!(
            course_policy(&pool, a)
                .await?
                .policy_overrides
                .contains("due"),
            "not yet"
        );
        finish_validation(&pool, b, ValidationStatus::Skipped, None, &[]).await?;
        assert_eq!(course_policy(&pool, a).await?.policy_overrides, "{}");
        Ok(())
    }

    #[sqlx::test]
    async fn uploads_are_one_row_per_tree(pool: PgPool) -> sqlx::Result<()> {
        let a = uploaded(&pool, "ll", "tree-a").await?;
        let again = uploaded(&pool, "ll", "tree-a").await?;
        let b = uploaded(&pool, "ll", "tree-b").await?;
        assert_eq!(a.id, again.id);
        assert_eq!(get_upload(&pool, b.id).await?.as_ref(), Some(&b));
        assert_eq!(get_upload(&pool, 999).await?, None);
        assert_ne!(a.id, b.id);
        assert_eq!(uploads_without_builds(&pool).await?.len(), 2);
        start_build(&pool, &crate::db::test_build(&a, "img-a", "reg/a:1")).await?;
        let orphans = uploads_without_builds(&pool).await?;
        assert_eq!(orphans, [b]);
        Ok(())
    }

    #[sqlx::test]
    async fn passing_validation_becomes_current(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let build = start_build(&pool, &crate::db::test_build(&up, "img-a", "reg/a:1")).await?;
        let running = in_flight_for(&pool, up.assignment_id).await?.unwrap();
        assert_eq!(
            (
                running.build_status,
                running.validation_status,
                running.finished
            ),
            (
                AssignmentBuildStatus::Running,
                ValidationStatus::Pending,
                false
            )
        );

        assert!(finish_build(&pool, build, true, None).await?);
        assert!(start_validation(&pool, build).await?);
        let results = r#"{"summary": {"score": 10, "total": 10}}"#;
        assert!(
            finish_validation(&pool, build, ValidationStatus::Passed, Some(results), &[]).await?
        );

        let done = get_build(&pool, up.assignment_id, build).await?.unwrap();
        assert!(done.finished);
        assert_eq!(done.validation_status, ValidationStatus::Passed);
        assert!(done.results.unwrap().contains(r#""total": 10"#));
        assert_eq!(
            current_build_id(&pool, up.assignment_id).await?,
            Some(build)
        );
        assert!(in_flight(&pool).await?.is_empty());
        Ok(())
    }

    #[sqlx::test]
    async fn failures_never_replace_the_current_build(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let good = start_build(&pool, &crate::db::test_build(&up, "img-a", "reg/a:1")).await?;
        finish_build(&pool, good, true, None).await?;
        finish_validation(&pool, good, ValidationStatus::Skipped, None, &[]).await?;

        // A failed validation keeps its results and problems but isn't usable.
        let bad = start_build(&pool, &crate::db::test_build(&up, "img-b", "reg/a:2")).await?;
        finish_build(&pool, bad, true, None).await?;
        let problems = vec!["append: expected the solution to pass, but it failed".to_string()];
        finish_validation(&pool, bad, ValidationStatus::Failed, Some("{}"), &problems).await?;
        let row = get_build(&pool, up.assignment_id, bad).await?.unwrap();
        assert_eq!(row.validation_problems, problems);

        // A failed image build ends the attempt without validating.
        let broken = start_build(&pool, &crate::db::test_build(&up, "img-c", "reg/a:3")).await?;
        finish_build(&pool, broken, false, Some("kaniko: exit 1")).await?;
        let row = get_build(&pool, up.assignment_id, broken).await?.unwrap();
        assert!(row.finished);
        assert_eq!(row.validation_status, ValidationStatus::Pending);
        assert_eq!(row.error.as_deref(), Some("kaniko: exit 1"));

        assert_eq!(current_build_id(&pool, up.assignment_id).await?, Some(good));
        Ok(())
    }

    #[sqlx::test]
    async fn a_build_keeps_its_uploads_warnings(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let quiet = passed(&pool, &up, "img-a").await?;
        let warned = start_build(&pool, &crate::db::test_build(&up, "img-b", "reg/a:2")).await?;
        let warnings = vec!["packages aren't installed yet: apt: tree".to_owned()];
        record_upload_warnings(&pool, warned, &warnings).await?;
        let row = |id| get_build(&pool, up.assignment_id, id);
        assert!(row(quiet).await?.unwrap().upload_warnings.is_empty());
        assert_eq!(row(warned).await?.unwrap().upload_warnings, warnings);
        Ok(())
    }

    #[sqlx::test]
    async fn ingredients_of_builds_in_flight_are_spared(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let build = start_build(&pool, &crate::db::test_build(&up, "img-a", "reg/a:1")).await?;
        record_ingredients(&pool, build, &["aa".into(), "bb".into()]).await?;
        let run = crate::db::builds::start_run(&pool, "ubuntu-22", "h", "reg/u:22").await?;
        crate::db::builds::record_run_ingredients(&pool, run, &["cc".into()]).await?;
        let mut spared = ingredients_in_flight(&pool).await?;
        spared.sort();
        assert_eq!(spared, ["aa", "bb", "cc"]);
        finish_build(&pool, build, true, None).await?;
        let spared = ingredients_in_flight(&pool).await?;
        assert_eq!(spared, ["cc"], "built: its ingredients aren't needed again");
        Ok(())
    }

    #[sqlx::test]
    async fn one_attempt_in_flight_and_supersede(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let first = start_build(&pool, &crate::db::test_build(&up, "img-a", "reg/a:1")).await?;
        assert!(
            start_build(&pool, &crate::db::test_build(&up, "img-b", "reg/a:2"))
                .await
                .is_err()
        );

        assert!(supersede(&mut *pool.acquire().await?, first).await?);
        assert!(
            !supersede(&mut *pool.acquire().await?, first).await?,
            "already finished"
        );
        // The superseded attempt's late Job can't overwrite it.
        assert!(!finish_build(&pool, first, true, None).await?);
        assert!(!start_validation(&pool, first).await?);
        assert!(!finish_validation(&pool, first, ValidationStatus::Passed, None, &[]).await?);
        let row = get_build(&pool, up.assignment_id, first).await?.unwrap();
        assert_eq!(row.build_status, AssignmentBuildStatus::Superseded);
        assert_eq!(current_build_id(&pool, up.assignment_id).await?, None);

        let second = start_build(&pool, &crate::db::test_build(&up, "img-b", "reg/a:2")).await?;
        assert_eq!(in_flight(&pool).await?[0].id, second);
        Ok(())
    }

    #[sqlx::test]
    async fn images_in_use_are_kept_and_deletions_recorded_once(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let old = start_build(&pool, &crate::db::test_build(&up, "img-a", "reg/a:1")).await?;
        finish_build(&pool, old, true, None).await?;
        finish_validation(&pool, old, ValidationStatus::Passed, None, &[]).await?;
        assert_eq!(
            image_refs_in_use(&pool).await?,
            ["reg/a:1"],
            "the current build"
        );

        let new = start_build(&pool, &crate::db::test_build(&up, "img-b", "reg/a:2")).await?;
        let mut in_use = image_refs_in_use(&pool).await?;
        in_use.sort();
        assert_eq!(in_use, ["reg/a:1", "reg/a:2"], "and the build in flight");
        finish_build(&pool, new, true, None).await?;
        finish_validation(&pool, new, ValidationStatus::Passed, None, &[]).await?;
        assert_eq!(image_refs_in_use(&pool).await?, ["reg/a:2"]);
        // A submission accepted against the old build still needs its image.
        crate::db::submissions::tests::submit(&pool, "s1", old).await?;
        let mut in_use = image_refs_in_use(&pool).await?;
        in_use.sort();
        assert_eq!(in_use, ["reg/a:1", "reg/a:2"], "and a queued run's");

        assert_eq!(images_deleted(&pool, &["a:1".into()]).await?, 1);
        let deleted: bool = sqlx::query_scalar(
            "SELECT image_deleted_at IS NOT NULL FROM assignment_builds WHERE id = $1",
        )
        .bind(old)
        .fetch_one(&pool)
        .await?;
        assert!(deleted);
        assert_eq!(images_deleted(&pool, &["a:1".into()]).await?, 0);
        Ok(())
    }

    #[sqlx::test]
    async fn a_workspace_builds_session_image_is_kept_with_it(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let build = start_build(
            &pool,
            &NewBuild {
                session_image_ref: Some("reg/a:1-session"),
                ..crate::db::test_build(&up, "img-a", "reg/a:1")
            },
        )
        .await?;
        let row = get_build(&pool, up.assignment_id, build).await?.unwrap();
        assert_eq!(row.session_image_ref.as_deref(), Some("reg/a:1-session"));
        let mut in_use = image_refs_in_use(&pool).await?;
        in_use.sort();
        assert_eq!(in_use, ["reg/a:1", "reg/a:1-session"]);

        finish_build(&pool, build, true, None).await?;
        finish_validation(&pool, build, ValidationStatus::Failed, None, &[]).await?;
        assert!(
            image_refs_in_use(&pool).await?.is_empty(),
            "neither is needed now"
        );
        assert_eq!(
            images_deleted(&pool, &["a:1-session".into()]).await?,
            1,
            "either image going marks the build's images cleaned up"
        );
        Ok(())
    }

    #[sqlx::test]
    async fn a_failure_seen_during_a_supersede_waits_for_it(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let build = start_build(&pool, &crate::db::test_build(&up, "img-a", "reg/a:1")).await?;
        let mut tx = pool.begin().await?;
        assert!(supersede(&mut tx, build).await?);
        // As when its Job is deleted before the superseding upload commits.
        let failed = tokio::spawn({
            let pool = pool.clone();
            async move { finish_build(&pool, build, false, Some("job vanished")).await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            !failed.is_finished(),
            "the row is held until the supersede commits"
        );
        tx.commit().await?;
        assert!(!failed.await.unwrap()?);
        let row = get_build(&pool, up.assignment_id, build).await?.unwrap();
        assert_eq!(row.build_status, AssignmentBuildStatus::Superseded);
        Ok(())
    }

    #[sqlx::test]
    async fn a_usable_regrade_build_queues_each_students_latest(pool: PgPool) -> sqlx::Result<()> {
        use crate::db::queue::{claim_next, enqueue_validation};
        use crate::db::submissions::runs_for_submission;
        use crate::db::submissions::tests::{current_build, submit};
        use crate::{QueuedRun, RunReason};

        let old = current_build(&pool, "ll", "img-a").await?;
        submit(&pool, "s1", old).await?;
        let s1_latest = submit(&pool, "s1", old).await?;
        let s2 = submit(&pool, "s2", old).await?;
        let mut conn = pool.acquire().await?;
        while claim_next(&mut conn).await?.is_some() {}

        let up = uploaded(&pool, "ll", "tree-b").await?;
        let new = start_build(&pool, &crate::db::test_build(&up, "img-b", "reg/a:2")).await?;
        assert!(request_regrade(&pool, new, Notify::Changed).await?);
        finish_build(&pool, new, true, None).await?;
        enqueue_validation(&pool, new).await?;
        assert_eq!(
            claim_next(&mut conn).await?,
            Some(QueuedRun::Validation(new))
        );
        start_validation(&pool, new).await?;
        finish_validation(&pool, new, ValidationStatus::Passed, Some("{}"), &[]).await?;

        let mut regraded = vec![];
        while let Some(QueuedRun::Grading(run)) = claim_next(&mut conn).await? {
            regraded.push(run);
        }
        assert_eq!(regraded.len(), 2, "one per student");
        for sub in [s1_latest.submission_id, s2.submission_id] {
            let runs = runs_for_submission(&pool, sub).await?;
            assert_eq!(runs[0].reason, RunReason::Regrade);
            assert_eq!(runs[0].build_id, new);
            assert_eq!(runs.len(), 2, "the first run stays as history");
        }
        let batch = sqlx::query!(
            "SELECT notify, runs FROM regrade_batches WHERE build_id = $1",
            new
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!((batch.notify.as_str(), batch.runs), ("changed", 2));
        Ok(())
    }

    #[sqlx::test]
    async fn regrades_take_the_latest_by_counted_time(pool: PgPool) -> sqlx::Result<()> {
        use crate::db::accounts::upsert_user;
        use crate::db::queue::{claim_next, enqueue_validation};
        use crate::db::submissions::NewSubmission;
        use crate::db::submissions::tests::current_build;
        use crate::db::submissions::tests::record;
        use crate::{QueuedRun, SubmissionSource};

        let old = current_build(&pool, "ll", "img-a").await?;
        let a = build_by_id(&pool, old).await?.unwrap().assignment_id;
        let alice = upsert_user(&pool, "alice@ufl.edu", "").await?;
        let sub = |at: Option<&'static str>| NewSubmission {
            assignment_id: a,
            user_id: alice.id,
            submitted_by: None,
            staff: false,
            counted_at: at,
            build_id: old,
            source: SubmissionSource::Upload,
            tree_hash: "t",
            object_key: "k",
            size_bytes: 1,
            receipt: "{}",
            activate: false,
            attempt: true,
        };
        let latest = record(&pool, &sub(None)).await?;
        record(&pool, &sub(Some("2026-01-01T00:00:00Z"))).await?;
        let mut conn = pool.acquire().await?;
        while claim_next(&mut conn).await?.is_some() {}

        let up = uploaded(&pool, "ll", "tree-b").await?;
        let new = start_build(&pool, &crate::db::test_build(&up, "img-b", "reg/a:2")).await?;
        request_regrade(&pool, new, Notify::Never).await?;
        finish_build(&pool, new, true, None).await?;
        enqueue_validation(&pool, new).await?;
        claim_next(&mut conn).await?;
        start_validation(&pool, new).await?;
        finish_validation(&pool, new, ValidationStatus::Passed, Some("{}"), &[]).await?;
        let Some(QueuedRun::Grading(run)) = claim_next(&mut conn).await? else {
            panic!("a regrade run")
        };
        assert_eq!(claim_next(&mut conn).await?, None, "one per student");
        let ctx = crate::db::submissions::run_context(&pool, run)
            .await?
            .unwrap();
        assert_eq!(ctx.submission_id, latest.submission_id);
        Ok(())
    }

    #[sqlx::test]
    async fn failed_or_superseded_builds_never_regrade(pool: PgPool) -> sqlx::Result<()> {
        use crate::QueuedRun;
        use crate::db::queue::{enqueue_validation, position};
        use crate::db::submissions::tests::{current_build, submit};

        let old = current_build(&pool, "ll", "img-a").await?;
        submit(&pool, "s1", old).await?;
        let up = uploaded(&pool, "ll", "tree-b").await?;

        let failing = start_build(&pool, &crate::db::test_build(&up, "img-b", "reg/a:2")).await?;
        request_regrade(&pool, failing, Notify::Always).await?;
        finish_build(&pool, failing, true, None).await?;
        finish_validation(&pool, failing, ValidationStatus::Failed, Some("{}"), &[]).await?;

        let superseded =
            start_build(&pool, &crate::db::test_build(&up, "img-c", "reg/a:3")).await?;
        request_regrade(&pool, superseded, Notify::Always).await?;
        finish_build(&pool, superseded, true, None).await?;
        enqueue_validation(&pool, superseded).await?;
        assert!(supersede(&mut *pool.acquire().await?, superseded).await?);
        assert_eq!(
            position(&pool, QueuedRun::Validation(superseded)).await?,
            None,
            "dropped from the queue"
        );

        let batches = sqlx::query!("SELECT count(*) AS \"n!\" FROM regrade_batches")
            .fetch_one(&pool)
            .await?;
        assert_eq!(batches.n, 0);
        Ok(())
    }

    #[sqlx::test]
    async fn builds_carry_their_settings(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let build = start_build(&pool, &crate::db::test_build(&up, "img-a", "reg/a:1")).await?;
        let row = build_by_id(&pool, build).await?.unwrap();
        let settings = row.settings.unwrap();
        assert_eq!(
            (settings.platform, settings.isolation),
            (PlatformKind::Upload, Isolation::Isolated)
        );
        assert_eq!(serde_json_like(&settings.egress), r#"{"mode":"deny"}"#);

        // A build from before settings were saved has none until backfilled.
        sqlx::query!(
            "UPDATE assignment_builds SET platform = NULL WHERE id = $1",
            build
        )
        .execute(&pool)
        .await?;
        assert_eq!(build_by_id(&pool, build).await?.unwrap().settings, None);
        set_build_settings(&pool, build, &crate::db::test_settings()).await?;
        assert!(build_by_id(&pool, build).await?.unwrap().settings.is_some());
        Ok(())
    }

    /// JSONB normalizes spacing: compare without it.
    fn serde_json_like(text: &str) -> String {
        text.chars().filter(|c| !c.is_whitespace()).collect()
    }

    /// A build of `up` that passed validation (and so became current).
    async fn passed(pool: &PgPool, up: &AssignmentUpload, image: &str) -> sqlx::Result<i64> {
        let build = start_build(
            pool,
            &crate::db::test_build(up, image, &format!("reg/{image}")),
        )
        .await?;
        finish_build(pool, build, true, None).await?;
        start_validation(pool, build).await?;
        finish_validation(pool, build, ValidationStatus::Passed, Some("{}"), &[]).await?;
        Ok(build)
    }

    #[sqlx::test]
    async fn making_an_earlier_build_current_cancels_the_one_in_flight(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        use crate::db::submissions::tests::{current_build, submit};

        let first = current_build(&pool, "ll", "img-a").await?;
        submit(&pool, "s1", first).await?;
        let a = assignment(&pool, "c", "ll").await?.unwrap();
        let up = uploaded(&pool, "ll", "tree-b").await?;
        let second = passed(&pool, &up, "img-b").await?;
        let failed = start_build(&pool, &crate::db::test_build(&up, "img-c", "reg/img-c")).await?;
        finish_build(&pool, failed, false, Some("exit status 1")).await?;
        let flying = start_build(&pool, &crate::db::test_build(&up, "img-d", "reg/img-d")).await?;
        assert_eq!(current_build_id(&pool, a.id).await?, Some(second));

        assert_eq!(
            make_current(
                &mut *pool.acquire().await?,
                a.id,
                first,
                Some(Notify::Changed)
            )
            .await?,
            Some(MadeCurrent::Current {
                cancelled: Some(flying)
            })
        );
        assert_eq!(current_build_id(&pool, a.id).await?, Some(first));
        let cancelled = get_build(&pool, a.id, flying).await?.unwrap();
        assert_eq!(
            (cancelled.build_status, cancelled.finished),
            (AssignmentBuildStatus::Superseded, true)
        );
        let batch = sqlx::query!(
            "SELECT notify, runs FROM regrade_batches WHERE build_id = $1",
            first
        )
        .fetch_one(&pool)
        .await?;
        assert_eq!((batch.notify.as_str(), batch.runs), ("changed", 1));

        assert_eq!(
            make_current(&mut *pool.acquire().await?, a.id, first, None).await?,
            Some(MadeCurrent::AlreadyCurrent)
        );
        assert_eq!(
            make_current(&mut *pool.acquire().await?, a.id, failed, None).await?,
            Some(MadeCurrent::NotUsable)
        );
        assert_eq!(
            make_current(&mut *pool.acquire().await?, a.id, second, None).await?,
            Some(MadeCurrent::Current { cancelled: None }),
            "nothing in flight now; no regrade asked"
        );
        assert_eq!(
            make_current(&mut *pool.acquire().await?, a.id, 999_999, None).await?,
            None
        );
        Ok(())
    }

    #[sqlx::test]
    async fn a_build_whose_image_was_cleaned_up_needs_a_rebuild(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let old = passed(&pool, &up, "img-a").await?;
        let newer = passed(&pool, &up, "img-b").await?;
        let flying = start_build(&pool, &crate::db::test_build(&up, "img-c", "reg/img-c")).await?;
        images_deleted(&pool, &["img-a".to_owned()]).await?;

        assert_eq!(
            make_current(&mut *pool.acquire().await?, up.assignment_id, old, None).await?,
            Some(MadeCurrent::NeedsRebuild { upload_id: up.id })
        );
        assert_eq!(
            current_build_id(&pool, up.assignment_id).await?,
            Some(newer),
            "nothing changes until the rebuild passes"
        );
        assert!(
            !get_build(&pool, up.assignment_id, flying)
                .await?
                .unwrap()
                .finished
        );
        Ok(())
    }

    #[sqlx::test]
    async fn builds_say_who_when_and_how_long(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let prof =
            sqlx::query_scalar!("INSERT INTO users (email) VALUES ('prof@ufl.edu') RETURNING id")
                .fetch_one(&pool)
                .await?;
        let first = passed(&pool, &up, "img-a").await?;
        let rebuilt = start_build(
            &pool,
            &NewBuild {
                uploaded_by: Some(prof),
                rebuild_of: Some(first),
                ..crate::db::test_build(&up, "img-b", "reg/img-b")
            },
        )
        .await?;

        let done = get_build(&pool, up.assignment_id, first).await?.unwrap();
        assert!(done.build_ms.is_some_and(|ms| ms >= 0), "{done:?}");
        assert!(done.validation_ms.is_some_and(|ms| ms >= 0), "{done:?}");
        assert_eq!(done.started_at.len(), "2026-10-22T12:00:00Z".len());
        assert_eq!((done.uploaded_by, done.rebuild_of), (None, None));

        let again = get_build(&pool, up.assignment_id, rebuilt).await?.unwrap();
        assert_eq!(
            (
                again.uploaded_by,
                again.uploaded_by_email.as_deref(),
                again.rebuild_of
            ),
            (Some(prof), Some("prof@ufl.edu"), Some(first))
        );
        assert_eq!((again.build_ms, again.validation_ms), (None, None));
        Ok(())
    }

    #[sqlx::test]
    async fn builds_page_backwards(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let mut ids = vec![];
        for image in ["a", "b", "c"] {
            ids.push(passed(&pool, &up, image).await?);
        }
        let page = |before, limit| builds_before(&pool, up.assignment_id, before, limit);
        let ids_of = |builds: Vec<AssignmentBuild>| builds.iter().map(|b| b.id).collect::<Vec<_>>();
        assert_eq!(ids_of(page(None, 2).await?), [ids[2], ids[1]]);
        assert_eq!(ids_of(page(Some(ids[1]), 2).await?), [ids[0]]);
        Ok(())
    }

    /// A database reset or restore rewinds the ids; the uids it hands out
    /// next are new ones (#261).
    #[sqlx::test]
    async fn a_rewound_id_gets_a_new_uid(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let first = start_build(&pool, &crate::db::test_build(&up, "a", "reg/a:1")).await?;
        let before = build_by_id(&pool, first).await?.unwrap().uid;
        assert!(before.starts_with('u') && before.len() == 16, "{before}");
        sqlx::query!("DELETE FROM assignment_builds WHERE id = $1", first)
            .execute(&pool)
            .await?;
        sqlx::query!(
            "SELECT setval('assignment_builds_id_seq', $1, false)",
            first
        )
        .fetch_one(&pool)
        .await?;
        let again = start_build(&pool, &crate::db::test_build(&up, "a", "reg/a:1")).await?;
        assert_eq!(again, first, "the id is handed out again");
        let after = build_by_id(&pool, again).await?.unwrap().uid;
        assert_ne!(after, before);
        Ok(())
    }

    #[sqlx::test]
    async fn logs_are_counted_until_they_expire(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let old = passed(&pool, &up, "img-a").await?;
        let recent = passed(&pool, &up, "img-b").await?;
        for build in [old, recent] {
            log_stored(&pool, build, LogPhase::Build, 4812).await?;
            log_stored(&pool, build, LogPhase::Validation, 30).await?;
        }
        sqlx::query!(
            "UPDATE assignment_builds SET finished_at = now() - interval '181 days' WHERE id = $1",
            old
        )
        .execute(&pool)
        .await?;
        let b = get_build(&pool, up.assignment_id, old).await?.unwrap();
        assert_eq!(
            (b.build_log_lines, b.validation_log_lines),
            (Some(4812), Some(30))
        );

        assert_eq!(expired_logs(&pool, 180).await?, [(old, b.uid)]);
        logs_forgotten(&pool, old).await?;
        assert!(expired_logs(&pool, 180).await?.is_empty());
        let b = get_build(&pool, up.assignment_id, old).await?.unwrap();
        assert_eq!((b.build_log_lines, b.validation_log_lines), (None, None));
        Ok(())
    }

    #[sqlx::test]
    async fn statuses_outside_the_check_are_rejected(pool: PgPool) -> sqlx::Result<()> {
        let up = uploaded(&pool, "ll", "tree-a").await?;
        let bad = sqlx::query(
            "INSERT INTO assignment_builds (assignment_id, upload_id, image_hash, image_ref, build_status)
             VALUES ($2, $1, 'h', 'r', 'bogus')",
        )
        .bind(up.id)
        .bind(up.assignment_id)
        .execute(&pool)
        .await;
        assert!(bad.is_err());
        Ok(())
    }
}
