//! Submissions. Students submit their own within the assignment's window;
//! staff (instructors, graders, admins) submit their own work, or a student's
//! on their behalf, whatever the dates. The files go to jobs; reads come from
//! Postgres. Until results are filtered by visibility, students see status and
//! lateness but no scores.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use pedagog_core::api::{Receipt, SubmissionRow, SubmitReply, Submitted};
use pedagog_core::recipe::policy::{Acceptance, Dates, Instant, spoken};
use pedagog_store::db::{accounts, assignments as builds_db, queue, submissions as db};
use pedagog_store::{Assignment, CourseRole, QueuedRun, Submission, User};
use serde::Deserialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::assignments::find;
use crate::auth::CurrentUser;
use crate::courses::{Access, Need, require};
use crate::error::{ApiError, internal, refused};
use crate::results::{run_state, shown};
use crate::state::AppState;

/// Course staff, and admins acting in the course.
pub(crate) fn is_staff(access: &Access) -> bool {
    access.role != Some(CourseRole::Student)
}

/// `user`'s dates: their own over the course's edits over the file's.
async fn dates_of(state: &AppState, a: &Assignment, user: Option<i64>) -> Result<Dates, ApiError> {
    Ok(crate::policy::policy_of(state, a).await?.dates_for(user))
}

fn parse_time(s: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(s, &Rfc3339).ok()
}

/// "late by …" for a student's submission counted at `counted_at`.
pub(crate) fn lateness(dates: &Dates, s: &Submission) -> Option<String> {
    if s.staff {
        return None;
    }
    dates.late_by(parse_time(&s.counted_at)?).map(spoken)
}

/// URL query values: everything but unreserved characters escaped.
pub(crate) fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[derive(Deserialize)]
pub struct SubmitQuery {
    /// A student's email: submit on their behalf (staff).
    #[serde(rename = "for")]
    for_: Option<String>,
    /// With `for`: `now` (default), `last` (their latest counted time), or a time.
    at: Option<String>,
    /// With `for`: rules to skip (`required`, `size`; comma-separated).
    skip: Option<String>,
    /// With `for`: `false` sends one that doesn't use one of their attempts.
    attempt: Option<bool>,
    /// With `for`: send one that uses an attempt though they have none left.
    #[serde(default)]
    over_limit: bool,
}

/// Who a submission is for and how it counts, as jobs records it.
struct Plan {
    owner: User,
    by: Option<i64>,
    staff: bool,
    /// RFC 3339; `None` counts it now.
    at: Option<String>,
}

/// Staff sending one that counts toward `owner`'s attempts when they have
/// none left: refused, saying how to go over or not count it.
async fn over_their_limit(state: &AppState, a: &Assignment, owner: &User) -> Result<(), ApiError> {
    let used = db::attempts_used(&state.pool, a.id, owner.id)
        .await
        .map_err(|e| internal("reading their attempts", e))?;
    let attempts = crate::policy::policy_of(state, a)
        .await?
        .attempts_for(owner.id, used);
    match attempts.filter(|n| n.left() == 0) {
        Some(n) => Err(refused(
            StatusCode::CONFLICT,
            over_limit_message(&owner.email, &a.name, n),
        )),
        None => Ok(()),
    }
}

fn over_limit_message(email: &str, name: &str, n: pedagog_core::api::Attempts) -> String {
    format!(
        "{email} has no attempts left at {name}: this would be attempt {} of their {}. \
         Send it over their limit (over_limit=true), or as not one of their attempts \
         (attempt=false)",
        n.used + 1,
        n.limit
    )
}

async fn plan(
    state: &AppState,
    access: &Access,
    current: &CurrentUser,
    a: &Assignment,
    q: &SubmitQuery,
) -> Result<Plan, ApiError> {
    let Some(email) = &q.for_ else {
        if q.skip.is_some() {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "skipping rules goes with submitting for a student",
            ));
        }
        if q.at.is_some() {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "a submission time goes with submitting for a student",
            ));
        }
        if q.attempt.is_some() {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "whether it uses an attempt goes with submitting for a student",
            ));
        }
        if q.over_limit {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "going over a student's attempts goes with submitting for a student",
            ));
        }
        if !is_staff(access)
            && let Acceptance::Closed(why) = dates_of(state, a, Some(current.user.id))
                .await?
                .acceptance(OffsetDateTime::now_utc())
        {
            return Err(refused(
                StatusCode::FORBIDDEN,
                format!("{} isn't taking submissions: {why}", a.slug),
            ));
        }
        return Ok(Plan {
            owner: current.user.clone(),
            by: None,
            staff: is_staff(access),
            at: None,
        });
    };
    if !is_staff(access) {
        return Err(refused(
            StatusCode::FORBIDDEN,
            "only course staff can submit for someone else",
        ));
    }
    let not_student = || {
        refused(
            StatusCode::NOT_FOUND,
            format!("{email} isn't a student of {}", a.course_id),
        )
    };
    let owner = accounts::user_by_email(&state.pool, email)
        .await
        .map_err(|e| internal("reading the student", e))?
        .ok_or_else(not_student)?;
    if accounts::role_in(&state.pool, &a.course_id, owner.id)
        .await
        .map_err(|e| internal("reading the student's role", e))?
        != Some(CourseRole::Student)
    {
        return Err(not_student());
    }
    let at = match q.at.as_deref().map(str::trim) {
        None | Some("now") => None,
        Some("last") => Some(
            db::submissions_for_user(&state.pool, a.id, owner.id)
                .await
                .map_err(|e| internal("reading their submissions", e))?
                .first()
                .map(|s| s.counted_at.clone())
                .ok_or_else(|| {
                    refused(
                        StatusCode::CONFLICT,
                        format!("{email} has no earlier submission to take the time from"),
                    )
                })?,
        ),
        Some(t) => {
            let when =
                Instant::try_from(t.to_owned()).map_err(|e| refused(StatusCode::BAD_REQUEST, e))?;
            if when.0 > OffsetDateTime::now_utc() {
                return Err(refused(
                    StatusCode::BAD_REQUEST,
                    format!("{t} is in the future"),
                ));
            }
            Some(t.to_owned())
        }
    };
    if q.attempt != Some(false) && !q.over_limit {
        over_their_limit(state, a, &owner).await?;
    }
    Ok(Plan {
        owner,
        by: Some(current.user.id),
        staff: false,
        at,
    })
}

/// The body is the multipart upload; jobs normalizes, stores and queues it.
pub async fn submit(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Query(q): Query<SubmitQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Member).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    if a.current_build_id.is_none() {
        return Err(refused(
            StatusCode::CONFLICT,
            format!("{slug} has no usable build yet"),
        ));
    }
    let plan = plan(&state, &access, &current, &a, &q).await?;
    let mut params = vec![format!("user={}", plan.owner.id)];
    if let Some(by) = plan.by {
        params.push(format!("by={by}"));
    }
    if plan.staff {
        params.push("staff=true".to_owned());
    }
    if let Some(at) = &plan.at {
        params.push(format!("at={}", encode(at)));
    }
    if plan.by.is_some() {
        // A submission sent for a student counts, whatever its counted time.
        params.push("activate=true".to_owned());
        if let Some(skip) = q.skip.as_deref().filter(|s| !s.trim().is_empty()) {
            params.push(format!("skip={}", encode(skip)));
        }
        if q.attempt == Some(false) {
            params.push("attempt=false".to_owned());
        }
    }
    let url = format!(
        "{}/internal/courses/{}/assignments/{}/submissions?{}",
        state.config.jobs_url,
        a.course_id,
        a.slug,
        params.join("&")
    );
    let mut req = state.jobs.post(url).body(body);
    if let Some(ct) = headers.get(header::CONTENT_TYPE) {
        req = req.header(header::CONTENT_TYPE, ct);
    }
    let reply = req.send().await.map_err(|e| {
        tracing::error!(error = %e, "jobs is unreachable");
        refused(
            StatusCode::BAD_GATEWAY,
            "the grading service is unreachable",
        )
    })?;
    let status = StatusCode::from_u16(reply.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let text = reply
        .text()
        .await
        .map_err(|e| internal("reading the grading service's reply", e))?;
    if !status.is_success() {
        return Ok((status, [(header::CONTENT_TYPE, "application/json")], text).into_response());
    }
    let submitted: Submitted = serde_json::from_str(&text)
        .map_err(|e| internal("reading the grading service's reply", e))?;
    let counted = plan
        .at
        .as_deref()
        .and_then(parse_time)
        .unwrap_or_else(OffsetDateTime::now_utc);
    let p = crate::policy::policy_of(&state, &a).await?;
    let dates = p.dates_for(Some(plan.owner.id));
    let attempts = if plan.staff {
        None
    } else {
        let used = db::attempts_used(&state.pool, a.id, plan.owner.id)
            .await
            .map_err(|e| internal("reading their attempts", e))?;
        p.attempts_for(plan.owner.id, used)
    };
    let out = SubmitReply {
        submitted,
        for_: plan.owner.email.clone(),
        submitted_by: plan.by.map(|_| current.user.email.clone()),
        staff: plan.staff,
        counted_at: counted.format(&Rfc3339).unwrap_or_default(),
        late: if plan.staff {
            None
        } else {
            dates.late_by(counted).map(spoken)
        },
        due: dates.due.map(String::from),
        attempts,
    };
    tracing::info!(
        by = current.user.id, %course, assignment = %slug, owner = plan.owner.id,
        staff = plan.staff, "submission accepted"
    );
    Ok((StatusCode::CREATED, Json(out)).into_response())
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(rename = "for")]
    for_: Option<String>,
}

/// Your submissions to an assignment, latest first; staff may ask for a
/// student's (`?for=`).
pub async fn list(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Member).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let staff = is_staff(&access);
    let owner = match &q.for_ {
        None => current.user.clone(),
        Some(email) if staff => accounts::user_by_email(&state.pool, email)
            .await
            .map_err(|e| internal("reading the student", e))?
            .ok_or_else(|| refused(StatusCode::NOT_FOUND, format!("no user {email}")))?,
        Some(_) => {
            return Err(refused(
                StatusCode::FORBIDDEN,
                "only course staff can see someone else's submissions",
            ));
        }
    };
    let rows = rows_of(&state, &a, owner.id, staff).await?;
    Ok(Json(rows.into_iter().map(|(_, r)| r).collect::<Vec<_>>()).into_response())
}

/// `owner`'s submissions to `a`, latest first, each with its workspace
/// attempt (by id), as they (or staff) see them.
pub(crate) async fn rows_of(
    state: &AppState,
    a: &Assignment,
    owner: i64,
    staff: bool,
) -> Result<Vec<(Option<i64>, SubmissionRow)>, ApiError> {
    let p = crate::policy::policy_of(state, a).await?;
    let dates = p.dates();
    let hide = !staff && !p.which_counts_shown(Some(owner));
    let counting = db::counting_for(&state.pool, a.id, owner)
        .await
        .map_err(|e| internal("reading what counts", e))?
        .filter(|c| !hide || c.activated_by.is_some());
    let subs = db::submissions_for_user(&state.pool, a.id, owner)
        .await
        .map_err(|e| internal("reading the submissions", e))?;
    let ids: Vec<i64> = subs.iter().map(|s| s.id).collect();
    let retimed = pedagog_store::db::history::retimed_by(&state.pool, &ids)
        .await
        .map_err(|e| internal("reading counted-time changes", e))?;
    let mut out = Vec::new();
    let mut attempts = Vec::new();
    for s in subs {
        let latest = db::runs_for_submission(&state.pool, s.id)
            .await
            .map_err(|e| internal("reading the runs", e))?
            .into_iter()
            .next();
        let receipt: Receipt = serde_json::from_str(&s.receipt).unwrap_or_default();
        attempts.push(s.attempt_id);
        out.push(SubmissionRow {
            id: s.id,
            late: lateness(&dates, &s),
            submitted_by: s.submitted_by.clone(),
            staff: s.staff,
            status: latest.as_ref().map(|r| run_state(r.status)),
            counts: counting.as_ref().is_some_and(|c| c.submission_id == s.id),
            activated_by: counting
                .as_ref()
                .filter(|c| c.submission_id == s.id)
                .and_then(|c| c.activated_by.clone()),
            best_you_can_see: false,
            retimed_by: retimed.get(&s.id).cloned(),
            shown: latest.as_ref().and_then(|r| shown(&p, Some(owner), r)),
            files: receipt.files.len(),
            size_bytes: receipt.size_bytes,
            created_at: staff.then(|| s.created_at.clone()),
            score: latest.as_ref().and_then(|r| r.score).filter(|_| staff),
            total: latest.as_ref().and_then(|r| r.total).filter(|_| staff),
            counted_at: s.counted_at,
        });
    }
    if hide && counting.is_none() {
        mark_best_you_can_see(state, &p, a.id, owner, &mut out).await?;
    }
    Ok(attempts.into_iter().zip(out).collect())
}

/// While which counts isn't said: the one the counting rule would pick on
/// the scores the student sees (a regrade in flight has none yet).
async fn mark_best_you_can_see(
    state: &AppState,
    p: &crate::policy::Policy,
    assignment: i64,
    owner: i64,
    rows: &mut [SubmissionRow],
) -> Result<(), ApiError> {
    use pedagog_core::api::RunState;
    use pedagog_core::counting::{Graded, best_you_can_see};
    let mut candidates = db::candidates_for(&state.pool, assignment, owner)
        .await
        .map_err(|e| internal("reading what counts", e))?;
    for c in &mut candidates {
        let row = rows.iter().find(|r| r.id == c.id);
        c.graded = match row.map(|r| (r.status, r.shown)) {
            Some((Some(RunState::Graded), Some(s))) => Graded::Scored {
                score: s.score,
                total: s.total,
            },
            Some((Some(RunState::Error), _)) => Graded::Failed,
            _ => Graded::Pending,
        };
    }
    let best = best_you_can_see(
        &candidates,
        p.rules_for(Some(owner)).counting(),
        p.workspace,
    );
    for r in rows {
        r.best_you_can_see = Some(r.id) == best;
    }
    Ok(())
}

/// A submission `current` may see (theirs, or any in the course for staff),
/// and its assignment; others are "not found".
async fn visible(
    state: &AppState,
    current: &CurrentUser,
    course: &str,
    id: i64,
) -> Result<(Access, Submission, Assignment), ApiError> {
    let access = require(state, course, current, Need::Member).await?;
    let missing = || {
        refused(
            StatusCode::NOT_FOUND,
            format!("no submission {id} in {course}"),
        )
    };
    let s = db::get_submission(&state.pool, id)
        .await
        .map_err(|e| internal("reading the submission", e))?
        .ok_or_else(missing)?;
    let a = builds_db::assignment_by_id(&state.pool, s.assignment_id)
        .await
        .map_err(|e| internal("reading the assignment", e))?
        .filter(|a| a.course_id == access.course.id)
        .ok_or_else(missing)?;
    if !is_staff(&access) && s.user_id != Some(current.user.id) {
        return Err(missing());
    }
    Ok((access, s, a))
}

/// One submission and its runs: yours, or any in the course for staff.
pub async fn show(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
) -> Result<Response, ApiError> {
    let (access, s, a) = visible(&state, &current, &course, id).await?;
    let staff = is_staff(&access);
    let json = |text: &Option<String>| {
        text.as_deref()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
    };
    let mut runs = Vec::new();
    for r in db::runs_for_submission(&state.pool, s.id)
        .await
        .map_err(|e| internal("reading the runs", e))?
    {
        let queue_position = if r.status == pedagog_store::RunStatus::Queued {
            queue::position(&state.pool, QueuedRun::Grading(r.id))
                .await
                .map_err(|e| internal("reading the queue", e))?
        } else {
            None
        };
        let mut run = serde_json::json!({
            "id": r.id,
            "reason": r.reason.to_string(),
            "status": r.status.to_string(),
            "queue_position": queue_position,
        });
        if staff {
            run["build_id"] = serde_json::json!(r.build_id);
            run["score"] = serde_json::json!(r.score);
            run["total"] = serde_json::json!(r.total);
            run["problems"] = serde_json::json!(r.problems);
            run["error"] = serde_json::json!(r.error);
            run["log_tail"] = serde_json::json!(r.log_tail);
            run["changes"] = serde_json::json!(json(&r.changes));
            run["results"] = serde_json::json!(json(&r.results));
        }
        runs.push(run);
    }
    let dates = dates_of(&state, &a, s.user_id).await?;
    let mut out = serde_json::json!({
        "id": s.id,
        "course": a.course_id,
        "assignment": a.slug,
        "for": s.user_email.clone().or(s.student_id.clone()),
        "submitted_by": s.submitted_by,
        "staff": s.staff,
        "counted_at": s.counted_at,
        "late": lateness(&dates, &s),
        "receipt": json(&Some(s.receipt.clone())),
        "runs": runs,
    });
    if staff {
        out["created_at"] = serde_json::json!(s.created_at);
        out["build_id"] = serde_json::json!(s.build_id);
    }
    Ok(Json(out).into_response())
}

/// `linked-list-2026-10-21-0322.tgz`: the assignment and when it counts (UTC).
/// `<assignment>-<email before @>-<counted time>.zip`.
pub(crate) fn archive_name(slug: &str, owner: Option<&str>, counted_at: &str) -> String {
    let when: String = counted_at
        .chars()
        .take(16)
        .filter(|c| *c != ':')
        .map(|c| if c == 'T' { '-' } else { c })
        .collect();
    let who = owner
        .and_then(|e| e.split('@').next())
        .map(|w| format!("{w}-"))
        .unwrap_or_default();
    format!("{slug}-{who}{when}.zip")
}

/// A submission's files as graded (yours, or any in the course for staff).
/// A student's workspace submission follows `view_files`: theirs while its
/// attempt runs, and after as the policy says.
pub async fn download(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
) -> Result<Response, ApiError> {
    let (access, s, a) = visible(&state, &current, &course, id).await?;
    if let (false, Some(attempt), Some(user)) = (is_staff(&access), s.attempt_id, s.user_id) {
        let ended = pedagog_store::db::sessions::attempt(&state.pool, attempt)
            .await
            .map_err(|e| internal("reading the attempt", e))?
            .is_none_or(|c| c.attempt.state == pedagog_store::db::sessions::AttemptState::Ended);
        let seeing = crate::files::Seeing::of(&state, a.id, user).await?;
        if !seeing.shows(true, ended) {
            return Err(refused(
                StatusCode::FORBIDDEN,
                "this assignment doesn't show you those files now",
            ));
        }
    }
    // Staff get the results file beside the files; students never do.
    let results = if is_staff(&access) {
        "?results=true"
    } else {
        ""
    };
    let reply = state
        .jobs
        .get(format!(
            "{}/internal/submissions/{}/archive{results}",
            state.config.jobs_url, s.id
        ))
        .send()
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "jobs is unreachable");
            refused(
                StatusCode::BAD_GATEWAY,
                "the grading service is unreachable",
            )
        })?;
    if !reply.status().is_success() {
        tracing::error!(status = %reply.status(), submission = s.id, "couldn't read a submission's files");
        return Err(refused(
            StatusCode::BAD_GATEWAY,
            "the submission's files couldn't be read; try again",
        ));
    }
    let bytes = reply
        .bytes()
        .await
        .map_err(|e| internal("reading the submission's files", e))?;
    let name = archive_name(&a.slug, s.user_email.as_deref(), &s.counted_at);
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use pedagog_store::db::accounts::{self, Actor};
    use pedagog_store::db::assignments::*;
    use pedagog_store::db::submissions::{NewSubmission, record_submission};
    use pedagog_store::{
        BuildSettings, CourseRole, Isolation, JoinSource, PlatformKind, ValidationStatus,
    };
    use sqlx::PgPool;

    use crate::testing::{JobsSeen, get, json, login, serve_full};

    /// cop3502-f26 (prof, ta grading, alice and bob students) with `linked-list`
    /// current under `policy`; returns the assignment and its build.
    async fn course(pool: &PgPool, policy: &str) -> sqlx::Result<(i64, i64)> {
        let prof = accounts::upsert_user(pool, "prof@ufl.edu", "").await?;
        accounts::create_course(pool, "cop3502-f26", "Prog 1", prof.id, &[prof.id]).await?;
        let me = Actor {
            id: prof.id,
            admin: false,
        };
        for (email, role) in [
            ("ta@ufl.edu", CourseRole::Grader),
            ("alice@ufl.edu", CourseRole::Student),
            ("bob@ufl.edu", CourseRole::Student),
        ] {
            let u = accounts::upsert_user(pool, email, "").await?;
            accounts::add_member(pool, "cop3502-f26", u.id, role, JoinSource::Manual, me)
                .await?
                .unwrap();
        }
        let a = upsert_assignment(pool, "cop3502-f26", "linked-list", "Linked List").await?;
        let up = record_upload(pool, a.id, "tree", "k", 1).await?;
        let settings = BuildSettings {
            platform: PlatformKind::Upload,
            isolation: Isolation::Isolated,
            egress: r#"{"mode":"deny"}"#.into(),
            submission: "{}".into(),
        };
        let b = start_build(
            pool,
            &NewBuild {
                assignment_id: a.id,
                upload_id: up.id,
                image_hash: "h",
                image_ref: "r",
                session_image_ref: None,
                settings: &settings,
                policy,
                runtime_params: "[]",
                uploaded_by: None,
                rebuild_of: None,
            },
        )
        .await?;
        finish_build(pool, b, true, None).await?;
        finish_validation(pool, b, ValidationStatus::Skipped, None, &[]).await?;
        Ok((a.id, b))
    }

    /// Late window open: due long ago, late submissions until far away.
    const LATE_OPEN: &str = r#"{"dates": {"open": "2020-01-01T00:00:00Z", "due": "2020-02-01T00:00:00Z", "late_due": "2999-01-01T00:00:00Z"}}"#;
    const CLOSED: &str =
        r#"{"dates": {"open": "2020-01-01T00:00:00Z", "due": "2020-02-01T00:00:00Z"}}"#;

    async fn send(url: &str, token: &str, q: &str) -> reqwest::Response {
        let body = "--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.py\"\r\n\r\nx\r\n--b--\r\n";
        reqwest::Client::new()
            .post(format!(
                "{url}/courses/cop3502-f26/assignments/linked-list/submissions{q}"
            ))
            .bearer_auth(token)
            .header("content-type", "multipart/form-data; boundary=b")
            .body(body)
            .send()
            .await
            .unwrap()
    }

    fn last(jobs: &JobsSeen) -> String {
        jobs.lock().unwrap().last().unwrap().0.clone()
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn students_submit_in_the_window_and_late_is_said(pool: PgPool) -> sqlx::Result<()> {
        course(&pool, LATE_OPEN).await?;
        let (url, outbox, jobs) = serve_full(pool.clone()).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let alice_id = accounts::user_by_email(&pool, "alice@ufl.edu")
            .await?
            .unwrap()
            .id;
        let r = send(&url, &alice, "").await;
        assert_eq!(r.status(), 201);
        let r = json(r).await;
        assert!(r["late"].as_str().unwrap().contains("days"), "{r}");
        assert_eq!(
            (r["for"].as_str(), r["staff"].as_bool()),
            (Some("alice@ufl.edu"), Some(false))
        );
        assert_eq!(
            last(&jobs),
            format!(
                "/internal/courses/cop3502-f26/assignments/linked-list/submissions?user={alice_id}"
            )
        );
        assert_eq!(
            send(&url, &alice, "?at=last").await.status(),
            400,
            "times are for staff"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn closed_assignments_refuse_students_but_not_staff(pool: PgPool) -> sqlx::Result<()> {
        course(&pool, CLOSED).await?;
        let (url, outbox, jobs) = serve_full(pool.clone()).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let r = send(&url, &alice, "").await;
        assert_eq!(r.status(), 403);
        assert!(
            json(r).await["error"]
                .as_str()
                .unwrap()
                .contains("deadline has passed")
        );
        assert!(jobs.lock().unwrap().is_empty());

        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let r = json(send(&url, &ta, "").await).await;
        assert_eq!(
            (r["staff"].as_bool(), r["late"].clone()),
            (Some(true), serde_json::Value::Null)
        );
        assert!(last(&jobs).ends_with("&staff=true"));
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn staff_going_over_a_students_attempts_say_so(pool: PgPool) -> sqlx::Result<()> {
        let (a, b) = course(&pool, CLOSED).await?;
        sqlx::query("UPDATE assignments SET policy_overrides = $2::jsonb WHERE id = $1")
            .bind(a)
            .bind(r#"{"attempts": 1}"#)
            .execute(&pool)
            .await?;
        let alice = accounts::user_by_email(&pool, "alice@ufl.edu")
            .await?
            .unwrap();
        let (url, outbox, jobs) = serve_full(pool.clone()).await;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        assert_eq!(
            send(&url, &ta, "?for=alice@ufl.edu").await.status(),
            201,
            "an attempt left"
        );
        record_submission(
            &pool,
            &NewSubmission {
                assignment_id: a,
                user_id: alice.id,
                submitted_by: None,
                staff: false,
                counted_at: None,
                build_id: b,
                source: pedagog_store::SubmissionSource::Upload,
                tree_hash: "t",
                object_key: "k",
                size_bytes: 1,
                receipt: "{}",
                activate: false,
                attempt: true,
            },
        )
        .await?
        .expect("taken");
        let seen = jobs.lock().unwrap().len();

        let r = send(&url, &ta, "?for=alice@ufl.edu").await;
        assert_eq!(r.status(), 409);
        let error = json(r).await["error"].as_str().unwrap().to_owned();
        assert!(
            error.contains("this would be attempt 2 of their 1")
                && error.contains("over_limit=true")
                && error.contains("attempt=false"),
            "{error}"
        );
        assert_eq!(jobs.lock().unwrap().len(), seen, "nothing sent to jobs");

        assert_eq!(
            send(&url, &ta, "?for=alice@ufl.edu&over_limit=true")
                .await
                .status(),
            201
        );
        assert_eq!(
            send(&url, &ta, "?for=alice@ufl.edu&attempt=false")
                .await
                .status(),
            201,
            "not one of their attempts: unaffected"
        );
        let alice_token = login(&url, &outbox, "alice@ufl.edu").await;
        assert_eq!(
            send(&url, &alice_token, "?over_limit=true").await.status(),
            400
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn staff_submit_on_behalf_at_a_chosen_time(pool: PgPool) -> sqlx::Result<()> {
        let (a, b) = course(&pool, CLOSED).await?;
        let alice = accounts::user_by_email(&pool, "alice@ufl.edu")
            .await?
            .unwrap();
        let (url, outbox, jobs) = serve_full(pool.clone()).await;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let ta_id = accounts::user_by_email(&pool, "ta@ufl.edu")
            .await?
            .unwrap()
            .id;

        let r = send(&url, &ta, "?for=alice@ufl.edu&at=last").await;
        assert_eq!(r.status(), 409, "no earlier submission");
        record_submission(
            &pool,
            &NewSubmission {
                assignment_id: a,
                user_id: alice.id,
                submitted_by: None,
                staff: false,
                counted_at: Some("2020-01-31T23:00:00Z"),
                build_id: b,
                source: pedagog_store::SubmissionSource::Upload,
                tree_hash: "t",
                object_key: "k",
                size_bytes: 1,
                receipt: "{}",
                activate: false,
                attempt: true,
            },
        )
        .await?
        .expect("taken");
        let r = json(send(&url, &ta, "?for=alice@ufl.edu&at=last").await).await;
        assert_eq!(
            (
                r["counted_at"].as_str(),
                r["late"].clone(),
                r["submitted_by"].as_str()
            ),
            (
                Some("2020-01-31T23:00:00Z"),
                serde_json::Value::Null,
                Some("ta@ufl.edu")
            ),
            "on time, though the deadline has passed"
        );
        assert_eq!(
            last(&jobs),
            format!(
                "/internal/courses/cop3502-f26/assignments/linked-list/submissions?user={}&by={ta_id}&at=2020-01-31T23%3A00%3A00.000000Z&activate=true",
                alice.id
            )
        );
        let r =
            json(send(&url, &ta, "?for=alice@ufl.edu&at=2020-01-31T23:00:00-04:00").await).await;
        assert_eq!(r["late"], "3 hours");
        assert_eq!(
            send(&url, &ta, "?for=alice@ufl.edu&at=2999-01-01T00:00:00Z")
                .await
                .status(),
            400
        );
        assert_eq!(
            send(&url, &ta, "?for=prof@ufl.edu").await.status(),
            404,
            "not a student"
        );
        send(&url, &ta, "?for=alice@ufl.edu&skip=required,size").await;
        assert!(
            last(&jobs).ends_with("&activate=true&skip=required%2Csize"),
            "{}",
            last(&jobs)
        );
        send(&url, &ta, "?for=alice@ufl.edu&attempt=false").await;
        assert!(
            last(&jobs).ends_with("&activate=true&attempt=false"),
            "{}",
            last(&jobs)
        );
        let alice_token = login(&url, &outbox, "alice@ufl.edu").await;
        assert_eq!(
            send(&url, &alice_token, "?for=bob@ufl.edu").await.status(),
            403
        );
        assert_eq!(
            send(&url, &alice_token, "?attempt=false").await.status(),
            400,
            "only staff sending for a student say it"
        );
        assert_eq!(
            send(&url, &alice_token, "?skip=required").await.status(),
            400,
            "skipping rules is for staff submitting for a student"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn students_see_their_own_without_scores(pool: PgPool) -> sqlx::Result<()> {
        let (a, b) = course(&pool, LATE_OPEN).await?;
        let alice = accounts::user_by_email(&pool, "alice@ufl.edu")
            .await?
            .unwrap();
        let prof = accounts::user_by_email(&pool, "prof@ufl.edu")
            .await?
            .unwrap();
        let sub = record_submission(
            &pool,
            &NewSubmission {
                assignment_id: a,
                user_id: alice.id,
                submitted_by: Some(prof.id),
                staff: false,
                counted_at: Some("2020-02-01T02:14:00Z"),
                build_id: b,
                source: pedagog_store::SubmissionSource::Upload,
                tree_hash: "t",
                object_key: "k",
                size_bytes: 1,
                receipt: r#"{"files": ["a.py"]}"#,
                activate: false,
                attempt: true,
            },
        )
        .await?
        .expect("taken");
        let (url, outbox, _) = serve_full(pool.clone()).await;
        let alice_token = login(&url, &outbox, "alice@ufl.edu").await;
        let mine = json(
            get(
                &format!("{url}/courses/cop3502-f26/assignments/linked-list/submissions"),
                &alice_token,
            )
            .await,
        )
        .await;
        assert_eq!(
            (
                mine[0]["late"].as_str(),
                mine[0]["submitted_by"].as_str(),
                mine[0]["status"].as_str()
            ),
            (
                Some("2 hours 14 minutes"),
                Some("prof@ufl.edu"),
                Some("queued")
            )
        );
        assert!(mine[0].get("score").is_none() && mine[0].get("created_at").is_none());
        let one = json(
            get(
                &format!(
                    "{url}/courses/cop3502-f26/submissions/{}",
                    sub.submission_id
                ),
                &alice_token,
            )
            .await,
        )
        .await;
        assert_eq!(one["runs"][0]["status"], "queued");
        assert!(one["runs"][0].get("results").is_none());
        assert_eq!(one["receipt"]["files"][0], "a.py");

        // Its files, as stored, for the owner and staff only.
        let download = |token: String| {
            let url = format!(
                "{url}/courses/cop3502-f26/submissions/{}/download",
                sub.submission_id
            );
            async move { get(&url, &token).await }
        };
        let got = download(alice_token.clone()).await;
        assert_eq!(got.status(), 200);
        assert_eq!(
            got.headers()["content-disposition"],
            r#"attachment; filename="linked-list-alice-2020-02-01-0214.zip""#
        );
        assert_eq!(
            got.bytes().await.unwrap().as_ref(),
            b"zip ",
            "no results file for her"
        );
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let got = download(ta).await;
        assert_eq!(got.status(), 200);
        assert_eq!(
            got.bytes().await.unwrap().as_ref(),
            b"zip results=true",
            "staff get the results file"
        );
        let bob = login(&url, &outbox, "bob@ufl.edu").await;
        assert_eq!(download(bob).await.status(), 404, "someone else's");

        let bob = login(&url, &outbox, "bob@ufl.edu").await;
        assert_eq!(
            get(
                &format!(
                    "{url}/courses/cop3502-f26/submissions/{}",
                    sub.submission_id
                ),
                &bob
            )
            .await
            .status(),
            404,
            "someone else's"
        );
        assert_eq!(
            get(
                &format!("{url}/courses/cop3502-f26/assignments/linked-list/submissions?for=alice@ufl.edu"),
                &bob
            )
            .await
            .status(),
            403
        );
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let theirs = json(
            get(
                &format!("{url}/courses/cop3502-f26/assignments/linked-list/submissions?for=alice@ufl.edu"),
                &ta,
            )
            .await,
        )
        .await;
        assert!(
            theirs[0].get("created_at").is_some(),
            "staff see when it really arrived"
        );
        Ok(())
    }
}
