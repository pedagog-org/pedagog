//! Results: the staff list (one row per student who submitted, with the
//! cumulative score columns), one student's results in full for staff, a
//! student's own results filtered by visibility, and activating the
//! submission that counts.

use std::collections::{HashMap, HashSet};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use pedagog_core::api::{
    ActivateRequest, Activated, EarlierRun, HistoryEntry, MyResults, PartShown, RegradeQueued,
    RegradeRequest, RegradesQueued, ResultRow, ResultsPage, RetimeRequest, Retimed, RunState,
    Shown, StaffRun, StaffStudentPage, StaffTest, StaffVisibility, StageScore, UndoActivation,
};
use pedagog_core::changes::Notify;
use pedagog_core::recipe::policy::spoken;
use pedagog_core::results::Results;
use pedagog_core::view::{Stage, full_test, student_view, tallies};
use pedagog_store::db::{accounts, assignments as builds_db, submissions as db};
use pedagog_store::{
    CourseRole, ErrorKind, GradingRun, Membership, RunReason, RunStatus, Submission,
};
use serde::Deserialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::assignments::find;
use crate::auth::CurrentUser;
use crate::courses::{Need, require};
use crate::error::{ApiError, internal, refused};
use crate::policy::{Policy, policy_of};
use crate::state::AppState;
use crate::submissions::{is_staff, lateness};
use crate::users::{CANDIDATES, Pick, pick};

/// What students are told about a run that couldn't be graded.
pub fn sentence(kind: Option<ErrorKind>) -> &'static str {
    match kind {
        Some(ErrorKind::Load) => "the tests couldn't run with your code",
        Some(ErrorKind::Timeout) => "it ran past the time limit",
        Some(ErrorKind::OutOfMemory) => "it ran out of memory",
        Some(ErrorKind::OutOfDisk) => "it wrote more to disk than allowed",
        Some(ErrorKind::Crash) => "the test run stopped unexpectedly",
        _ => "something went wrong on our side",
    }
}

/// What a student can do about a run that couldn't be graded.
pub const NEXT_STEP: &str =
    "check your files and submit again; if problems persist, contact course staff";

pub(crate) fn parsed(run: &GradingRun) -> Option<Results> {
    run.results
        .as_deref()
        .and_then(|r| serde_json::from_str(r).ok())
}

pub(crate) fn run_state(s: RunStatus) -> RunState {
    match s {
        RunStatus::Queued => RunState::Queued,
        RunStatus::Grading => RunState::Grading,
        RunStatus::Graded => RunState::Graded,
        RunStatus::Error => RunState::Error,
    }
}

/// The score a student sees now of a graded run.
/// What `user` (the run's student) sees of its score now.
pub(crate) fn shown(p: &Policy, user: Option<i64>, run: &GradingRun) -> Option<Shown> {
    if run.status != RunStatus::Graded {
        return None;
    }
    let results = parsed(run)?;
    let view = student_view(
        &results,
        &results.visibilities(),
        p.dates_for(user).ended(OffsetDateTime::now_utc()),
        p.released_at.is_some(),
    );
    Some(Shown {
        score: view.score,
        total: view.total,
        points_total: view.points_total,
    })
}

/// The stage `user` sees now (`None`: a student with the course's dates).
fn stage_now(p: &Policy, user: Option<i64>) -> Stage {
    Stage::now(
        p.dates_for(user).ended(OffsetDateTime::now_utc()),
        p.released_at.is_some(),
    )
}

fn stage_scores(p: &Policy, user: Option<i64>, results: &Results) -> Vec<StageScore> {
    let now = stage_now(p, user);
    tallies(results, &results.visibilities())
        .into_iter()
        .map(|(stage, t)| StageScore {
            stage,
            score: t.score,
            total: t.total,
            passed: t.passed,
            tests: t.tests,
            student_sees: stage == now,
        })
        .collect()
}

#[derive(Default, Deserialize)]
pub struct ListQuery {
    pub(crate) search: Option<String>,
    #[serde(default)]
    pub(crate) dropped: bool,
    #[serde(default)]
    pub(crate) staff: bool,
    /// Only these users (ids, comma-separated).
    pub(crate) users: Option<String>,
}

/// Minutes late of a student's submission (`None` for staff's own).
fn late_minutes(dates: &pedagog_core::recipe::policy::Dates, s: &Submission) -> Option<i64> {
    if s.staff {
        return None;
    }
    let at = OffsetDateTime::parse(&s.counted_at, &Rfc3339).ok()?;
    Some(dates.late_by(at).map_or(0, |d| d.whole_minutes()))
}

/// Whether `run`'s results come from another build than the current one.
pub(crate) fn outdated(run: &GradingRun, current: Option<i64>) -> bool {
    matches!(run.status, RunStatus::Graded | RunStatus::Error) && Some(run.build_id) != current
}

/// One row per course member asked for: active students by default (with or
/// without a submission), dropped members and staff on request, sorted by
/// name then email.
pub async fn list(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Query(q): Query<ListQuery>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::See).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let p = policy_of(&state, &a).await?;
    Ok(Json(page(&state, &a, &p, &q).await?).into_response())
}

/// The rows `q` asks for (see [`list`]).
pub(crate) async fn page(
    state: &AppState,
    a: &pedagog_store::Assignment,
    p: &Policy,
    q: &ListQuery,
) -> Result<ResultsPage, ApiError> {
    let members = accounts::members(&state.pool, &a.course_id, None, true)
        .await
        .map_err(|e| internal("reading the members", e))?;
    let active_students = members
        .iter()
        .filter(|m| m.role == CourseRole::Student && m.dropped_at.is_none())
        .count();
    let only: Option<HashSet<i64>> = match q.users.as_deref() {
        None => None,
        Some(list) => Some(
            list.split(',')
                .filter(|u| !u.trim().is_empty())
                .map(|u| u.trim().parse::<i64>())
                .collect::<Result<_, _>>()
                .map_err(|_| refused(StatusCode::BAD_REQUEST, "users are ids, comma-separated"))?,
        ),
    };
    let search = q.search.as_deref().map(str::to_lowercase);
    let wanted = |m: &Membership| {
        let role_ok = match (m.role, m.dropped_at.is_some()) {
            (CourseRole::Student, false) => true,
            (CourseRole::Student, true) => q.dropped,
            (_, dropped) => q.staff && (!dropped || q.dropped),
        };
        role_ok
            && only.as_ref().is_none_or(|o| o.contains(&m.user.id))
            && search
                .as_ref()
                .is_none_or(|s| m.user.email.contains(s) || m.user.name.to_lowercase().contains(s))
    };
    let counting: HashMap<i64, db::Counting> = db::counting(&state.pool, a.id)
        .await
        .map_err(|e| internal("reading what counts", e))?
        .into_iter()
        .map(|c| (c.user_id, c))
        .collect();
    let ids: Vec<i64> = counting.values().map(|c| c.submission_id).collect();
    let subs: HashMap<i64, Submission> = db::submissions_by_id(&state.pool, &ids)
        .await
        .map_err(|e| internal("reading the submissions", e))?
        .into_iter()
        .map(|s| (s.id, s))
        .collect();
    let runs: HashMap<i64, GradingRun> = db::latest_runs(&state.pool, &ids)
        .await
        .map_err(|e| internal("reading the runs", e))?
        .into_iter()
        .map(|r| (r.submission_id, r))
        .collect();
    let row = |user: i64, email: String, name: String, m: Option<&Membership>| {
        let c = counting.get(&user);
        let s = c.and_then(|c| subs.get(&c.submission_id));
        let run = s.and_then(|s| runs.get(&s.id));
        let results = run.and_then(parsed);
        ResultRow {
            user,
            email,
            name,
            given: m.and_then(|m| m.user.given.clone()),
            family: m.and_then(|m| m.user.family.clone()),
            role: m.map(|m| m.role.to_string()),
            dropped: m.is_some_and(|m| m.dropped_at.is_some()),
            submission: s.map(|s| s.id),
            counted_at: s.map(|s| s.counted_at.clone()),
            arrived_at: s.map(|s| s.created_at.clone()),
            submitted_by: s.and_then(|s| s.submitted_by.clone()),
            activated_by: c.and_then(|c| c.activated_by.clone()),
            late: s.and_then(|s| lateness(&p.dates_for(Some(user)), s)),
            late_minutes: s.and_then(|s| late_minutes(&p.dates_for(Some(user)), s)),
            own_policy: p.own_policy(user),
            status: run.map(|r| run_state(r.status)),
            regrading: run.is_some_and(|r| {
                r.reason == RunReason::Regrade
                    && matches!(r.status, RunStatus::Queued | RunStatus::Grading)
            }),
            error_kind: run.and_then(|r| r.error_kind).map(|k| k.to_string()),
            build: run.map(|r| r.build_id),
            outdated: run.is_some_and(|r| outdated(r, a.current_build_id)),
            stages: results.as_ref().map(|r| stage_scores(p, Some(user), r)),
        }
    };
    let mut rows: Vec<ResultRow> = members
        .iter()
        .filter(|m| wanted(m))
        .map(|m| {
            row(
                m.user.id,
                m.user.email.clone(),
                m.user.name.clone(),
                Some(m),
            )
        })
        .collect();
    if q.staff {
        // Admins who aren't members but submitted.
        let listed: HashSet<i64> = members.iter().map(|m| m.user.id).collect();
        for c in counting.values().filter(|c| !listed.contains(&c.user_id)) {
            if only.as_ref().is_some_and(|o| !o.contains(&c.user_id)) {
                continue;
            }
            let Some(s) = subs.get(&c.submission_id) else {
                continue;
            };
            let email = s.user_email.clone().unwrap_or_default();
            if search.as_ref().is_some_and(|q| !email.contains(q)) {
                continue;
            }
            rows.push(row(c.user_id, email, String::new(), None));
        }
    }
    rows.sort_by_cached_key(|r| {
        pedagog_core::names::sort_key(r.given.as_deref(), r.family.as_deref(), &r.email)
    });
    let submitted = members
        .iter()
        .filter(|m| m.role == CourseRole::Student && m.dropped_at.is_none())
        .filter(|m| counting.contains_key(&m.user.id))
        .count();
    let outdated = builds_db::outdated_count(&state.pool, a.id)
        .await
        .map_err(|e| internal("counting outdated results", e))?;
    Ok(ResultsPage {
        rows,
        submitted,
        students: active_students,
        student_stage: stage_now(p, None),
        current_build: a.current_build_id,
        outdated,
    })
}

#[derive(Deserialize)]
pub struct ShowQuery {
    /// Another of the student's submissions than the one that counts.
    pub(crate) submission: Option<i64>,
}

/// The submission to show for `user`, and what counts.
struct Chosen {
    submission: Submission,
    activated_by: Option<String>,
    counts: bool,
    /// Which counts isn't said (see [`Policy::which_counts_shown`]).
    counts_hidden: bool,
}

/// The submission to show for `user`: one asked for (theirs, in this
/// assignment), or the one that counts. With `hide` (a student who may
/// not be told which counts), the latest unless staff activated one.
async fn chosen(
    state: &AppState,
    assignment: i64,
    user: i64,
    asked: Option<i64>,
    hide: bool,
) -> Result<Chosen, ApiError> {
    let counting = db::counting_for(&state.pool, assignment, user)
        .await
        .map_err(|e| internal("reading what counts", e))?;
    let counts_hidden = hide && counting.as_ref().is_some_and(|c| c.activated_by.is_none());
    let counting = counting.filter(|_| !counts_hidden);
    let id = match (asked, &counting) {
        (Some(id), _) => id,
        (None, Some(c)) => c.submission_id,
        (None, None) => db::submissions_for_user(&state.pool, assignment, user)
            .await
            .map_err(|e| internal("reading the submissions", e))?
            .first()
            .map(|s| s.id)
            .ok_or_else(|| refused(StatusCode::NOT_FOUND, "no submissions yet"))?,
    };
    let s = db::get_submission(&state.pool, id)
        .await
        .map_err(|e| internal("reading the submission", e))?
        .filter(|s| s.assignment_id == assignment && s.user_id == Some(user))
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, format!("no submission {id} here")))?;
    let counts = counting.as_ref().is_some_and(|c| c.submission_id == s.id);
    Ok(Chosen {
        activated_by: counting.and_then(|c| c.activated_by).filter(|_| counts),
        submission: s,
        counts,
        counts_hidden,
    })
}

async fn latest_run(state: &AppState, s: &Submission) -> Result<Option<GradingRun>, ApiError> {
    Ok(db::latest_runs(&state.pool, &[s.id])
        .await
        .map_err(|e| internal("reading the run", e))?
        .into_iter()
        .next())
}

/// One student's results in full, with what they see of each part (staff).
pub async fn show(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug, query)): Path<(String, String, String)>,
    Query(q): Query<ShowQuery>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::See).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let found = accounts::find_members(&state.pool, &a.course_id, &query, CANDIDATES + 1)
        .await
        .map_err(|e| internal("finding the student", e))?;
    let wanted = query.trim().to_lowercase();
    let member = match pick(found, |m| m.user.email == wanted) {
        Pick::One(m) => m,
        Pick::Many(ms, more) => {
            return Ok(Json(serde_json::json!({
                "matches": ms.iter().map(|m| serde_json::json!({
                    "email": m.user.email, "name": m.user.name, "role": m.role.to_string(),
                })).collect::<Vec<_>>(),
                "more": more,
            }))
            .into_response());
        }
        Pick::None => {
            return Err(refused(
                StatusCode::NOT_FOUND,
                format!("no member of {course} matches {query:?}"),
            ));
        }
    };
    let Chosen {
        submission: s,
        activated_by,
        counts,
        ..
    } = chosen(&state, a.id, member.user.id, q.submission, false).await?;
    let run = latest_run(&state, &s).await?;
    // While it's queued or grading, the run before it (what staff can still read).
    let earlier = match &run {
        Some(r) if matches!(r.status, RunStatus::Queued | RunStatus::Grading) => {
            db::earlier_finished_run(&state.pool, s.id, r.id)
                .await
                .map_err(|e| internal("reading the earlier run", e))?
        }
        _ => None,
    };
    let p = policy_of(&state, &a).await?;
    let now = OffsetDateTime::now_utc();
    let mine = Some(member.user.id);
    let (end, released) = (p.dates_for(mine).end(), p.released_at.is_some());
    let results = run.as_ref().and_then(parsed);
    let part = |value: pedagog_core::results::Visibility| {
        let shown = value.shown_now(end, now, released);
        PartShown {
            value,
            shown: shown.shown,
            why: shown.why,
        }
    };
    let tests = results.as_ref().map(|r| {
        r.tests
            .iter()
            .map(|t| {
                let v = t.visibility;
                StaffTest {
                    name: t.name.clone(),
                    node: t.node.clone(),
                    id: t.id.clone(),
                    status: t.status,
                    score: t.score,
                    max: t.max,
                    visibility: StaffVisibility {
                        score: part(v.score),
                        feedback: part(v.feedback),
                        stdout: part(v.stdout),
                        error: part(v.error),
                        name: part(v.name),
                    },
                    items: t.items.clone(),
                    feedback: t.feedback.clone(),
                    stdout: t.stdout.clone(),
                    error: t.error.clone(),
                    trace: t.trace.clone(),
                    error_sanitized: t.error_sanitized.clone(),
                    // Which error students get (when they may see it): `raw` is
                    // the framework's report, test source included.
                    students_get: if t.error.is_empty() && t.error_sanitized.is_empty() {
                        None
                    } else if t.error_sanitized.is_empty() {
                        Some("raw".to_owned())
                    } else {
                        Some("sanitized".to_owned())
                    },
                    shown: full_test(t),
                }
            })
            .collect::<Vec<_>>()
    });
    let told = results.as_ref().map(|r| {
        student_view(r, &r.visibilities(), p.dates_for(mine).ended(now), released).hidden_until
    });
    let page = StaffStudentPage {
        user: member.user.id,
        email: member.user.email.clone(),
        name: member.user.name.clone(),
        role: member.role.to_string(),
        submission: s.id,
        counts,
        activated_by,
        counted_at: s.counted_at.clone(),
        created_at: s.created_at.clone(),
        submitted_by: s.submitted_by.clone(),
        late: lateness(&p.dates_for(mine), &s),
        run: run.as_ref().map(|r| StaffRun {
            id: r.id,
            status: r.status.to_string(),
            error_kind: r.error_kind.map(|k| k.to_string()),
            error: r.error.clone(),
            problems: r.problems.clone(),
            log_tail: r.log_tail.clone(),
            build: r.build_id,
            outdated: outdated(r, a.current_build_id),
            regrade: r.reason == RunReason::Regrade,
        }),
        current_build: a.current_build_id,
        earlier: earlier.as_ref().map(|r| EarlierRun {
            id: r.id,
            status: r.status.to_string(),
            build: r.build_id,
            outdated: outdated(r, a.current_build_id),
            error_kind: r.error_kind.map(|k| k.to_string()),
            stages: parsed(r).as_ref().map(|res| stage_scores(&p, mine, res)),
        }),
        run_output: results
            .as_ref()
            .and_then(|r| r.run.as_ref())
            .map(|r| r.output.clone()),
        run_output_sanitized: results
            .as_ref()
            .and_then(|r| r.run_error_for_students())
            .map(str::to_owned),
        notes: results
            .as_ref()
            .map(|r| r.notes().to_vec())
            .unwrap_or_default(),
        warnings: results.as_ref().map(Results::warnings).unwrap_or_default(),
        stages: results.as_ref().map(|r| stage_scores(&p, mine, r)),
        student_is_told: told,
        tests,
        rules: crate::student::rules(&state, &a).await?,
        highest: p.highest_for(mine),
        attempts: p.attempts_for(
            member.user.id,
            db::attempts_used(&state.pool, a.id, member.user.id)
                .await
                .map_err(|e| internal("reading their attempts", e))?,
        ),
    };
    Ok(Json(page).into_response())
}

/// Your own results, as you may see them now.
pub async fn mine(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Query(q): Query<ShowQuery>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Member).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    Ok(Json(mine_of(&state, &a, current.user.id, q.submission).await?).into_response())
}

/// `user`'s own results at `a` (the submission that counts, or `asked`), as
/// they may see them now.
pub(crate) async fn mine_of(
    state: &AppState,
    a: &pedagog_store::Assignment,
    user: i64,
    asked: Option<i64>,
) -> Result<MyResults, ApiError> {
    let p = policy_of(state, a).await?;
    let mine = Some(user);
    let Chosen {
        submission: s,
        activated_by,
        counts,
        counts_hidden,
    } = chosen(state, a.id, user, asked, !p.which_counts_shown(mine)).await?;
    let run = latest_run(state, &s).await?;
    let now = OffsetDateTime::now_utc();
    let ended = p.dates_for(mine).ended(now);
    let released = p.released_at.is_some();
    let (status, view, why) = match &run {
        Some(r) if r.status == RunStatus::Graded => {
            let results = parsed(r);
            let view = results
                .as_ref()
                .map(|res| student_view(res, &res.visibilities(), ended, released));
            (RunState::Graded, view, None)
        }
        Some(r) => (
            run_state(r.status),
            None,
            (r.status == RunStatus::Error).then(|| sentence(r.error_kind)),
        ),
        None => (RunState::Queued, None, None),
    };
    let queue_position = match &run {
        Some(r) if r.status == RunStatus::Queued => {
            pedagog_store::db::queue::position(&state.pool, pedagog_store::QueuedRun::Grading(r.id))
                .await
                .map_err(|e| internal("reading the queue", e))?
        }
        _ => None,
    };
    let retimed_by = pedagog_store::db::history::retimed_by(&state.pool, &[s.id])
        .await
        .map_err(|e| internal("reading counted-time changes", e))?
        .remove(&s.id);
    Ok(MyResults {
        submission: s.id,
        counts,
        activated: activated_by.is_some(),
        activated_by: activated_by.clone(),
        retimed_by,
        late: lateness(&p.dates_for(mine), &s),
        counted_at: s.counted_at,
        submitted_by: s.submitted_by,
        status,
        queue_position,
        why: why.map(str::to_owned),
        next: why.map(|_| NEXT_STEP.to_owned()),
        detail: run
            .as_ref()
            .filter(|r| r.status == RunStatus::Error)
            .and_then(parsed)
            .and_then(|r| r.run_error_for_students().map(str::to_owned)),
        // Like the detail, not a test's: every student sees them.
        notes: run
            .as_ref()
            .filter(|r| matches!(r.status, RunStatus::Graded | RunStatus::Error))
            .and_then(parsed)
            .map(|r| r.notes().to_vec())
            .unwrap_or_default(),
        results: view,
        counts_hidden,
        deadline: p
            .dates_for(mine)
            .end()
            .and_then(|t| t.to_offset(time::UtcOffset::UTC).format(&Rfc3339).ok()),
    })
}

/// The submission's owner, if it's a user's in this course (staff only).
async fn owned(
    state: &AppState,
    current: &CurrentUser,
    course: &str,
    id: i64,
) -> Result<Submission, ApiError> {
    let access = require(state, course, current, Need::See).await?;
    if !is_staff(&access) {
        return Err(refused(
            StatusCode::FORBIDDEN,
            "only course staff can do that",
        ));
    }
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
    builds_db::assignment_by_id(&state.pool, s.assignment_id)
        .await
        .map_err(|e| internal("reading the assignment", e))?
        .filter(|a| a.course_id == access.course.id)
        .ok_or_else(missing)?;
    if s.user_id.is_none() {
        return Err(missing());
    }
    Ok(s)
}

/// `POST /api/courses/{c}/submissions/{id}/regrade` (staff): grade it again on
/// the current build, ahead of whole-assignment regrades.
pub async fn regrade_one(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
    Json(body): Json<RegradeRequest>,
) -> Result<Response, ApiError> {
    let s = owned(&state, &current, &course, id).await?;
    let queued = db::regrade_one(&state.pool, &s, body.tell, current.user.id)
        .await
        .map_err(|e| internal("queuing the regrade", e))?;
    match queued {
        db::RegradeOne::Queued { run, replaced } => {
            let build = builds_db::current_build_id(&state.pool, s.assignment_id)
                .await
                .map_err(|e| internal("reading the current build", e))?
                .unwrap_or_default();
            tracing::info!(by = current.user.id, submission = id, run, "regrade queued");
            Ok((
                StatusCode::ACCEPTED,
                Json(RegradeQueued {
                    run,
                    replaced,
                    build,
                }),
            )
                .into_response())
        }
        db::RegradeOne::BeingGraded => Err(refused(
            StatusCode::CONFLICT,
            "it's being graded now; regrade it once that finishes",
        )),
        db::RegradeOne::NoCurrentBuild => Err(refused(
            StatusCode::CONFLICT,
            "the assignment has no usable build yet",
        )),
    }
}

/// `POST /api/courses/{c}/assignments/{a}/regrade` (staff) with `scope:
/// "outdated"`: regrade every counting submission graded on another build.
pub async fn regrade_assignment(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Json(body): Json<RegradeRequest>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::See).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    if body.scope.as_deref() != Some("outdated") {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "scope must be \"outdated\" (a regrade of everyone comes with uploading or making a build current)",
        ));
    }
    let runs = builds_db::regrade_outdated(&state.pool, a.id, body.tell, current.user.id)
        .await
        .map_err(|e| internal("queuing the regrades", e))?
        .ok_or_else(|| {
            refused(
                StatusCode::CONFLICT,
                "the assignment has no usable build yet",
            )
        })?;
    tracing::info!(by = current.user.id, %course, assignment = %slug, runs, "outdated regraded");
    Ok((
        StatusCode::ACCEPTED,
        Json(RegradesQueued {
            runs,
            build: a.current_build_id.unwrap_or_default(),
        }),
    )
        .into_response())
}

/// Make a submission count (until a newer one arrives). One graded on
/// another build is regraded on the current one first (`tell` says who
/// hears), counting at once with no score until that finishes.
pub async fn activate(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
    body: Option<Json<ActivateRequest>>,
) -> Result<Response, ApiError> {
    let s = owned(&state, &current, &course, id).await?;
    let user = s.user_id.unwrap_or_default();
    let tell = body.map_or(Notify::Changed, |b| b.tell);
    let previous = db::counting_for(&state.pool, s.assignment_id, user)
        .await
        .map_err(|e| internal("reading what counts", e))?
        .filter(|c| c.activated_by.is_some())
        .map(|c| c.submission_id);
    db::activate(&state.pool, &s, current.user.id)
        .await
        .map_err(|e| internal("activating the submission", e))?;
    let current_build = builds_db::current_build_id(&state.pool, s.assignment_id)
        .await
        .map_err(|e| internal("reading the current build", e))?;
    let shown = latest_run(&state, &s).await?;
    let regrade_run = match shown {
        Some(r) if outdated(&r, current_build) => {
            match db::regrade_one(&state.pool, &s, tell, current.user.id)
                .await
                .map_err(|e| internal("queuing the regrade", e))?
            {
                db::RegradeOne::Queued { run, .. } => Some(run),
                _ => None,
            }
        }
        _ => None,
    };
    tracing::info!(
        by = current.user.id,
        submission = id,
        ?regrade_run,
        "submission activated"
    );
    Ok(Json(Activated {
        submission: id,
        for_: s.user_email.clone(),
        previous,
        regrade_run,
    })
    .into_response())
}

/// `POST …/submissions/{id}/activate/undo`: put back what activating it
/// replaced, dropping its regrade if that hasn't started.
pub async fn undo_activation(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
    Json(body): Json<UndoActivation>,
) -> Result<Response, ApiError> {
    let s = owned(&state, &current, &course, id).await?;
    let user = s.user_id.unwrap_or_default();
    if let Some(p) = body.previous {
        let theirs = db::get_submission(&state.pool, p)
            .await
            .map_err(|e| internal("reading the submission", e))?
            .is_some_and(|o| o.assignment_id == s.assignment_id && o.user_id == s.user_id);
        if !theirs {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                format!("submission {p} isn't another of theirs here"),
            ));
        }
    }
    let dropped = db::undo_activation(
        &state.pool,
        s.assignment_id,
        user,
        body.previous,
        body.regrade_run,
        current.user.id,
    )
    .await
    .map_err(|e| internal("undoing the activation", e))?;
    Ok(
        Json(serde_json::json!({ "for": s.user_email, "regrade_dropped": dropped }))
            .into_response(),
    )
}

/// Back to the counting rule's pick (`highest`: the highest-scoring
/// submission, not the latest).
pub async fn deactivate(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
) -> Result<Response, ApiError> {
    let s = owned(&state, &current, &course, id).await?;
    let cleared = db::deactivate(
        &state.pool,
        s.assignment_id,
        s.user_id.unwrap_or_default(),
        current.user.id,
    )
    .await
    .map_err(|e| internal("clearing the activation", e))?;
    let a = builds_db::assignment_by_id(&state.pool, s.assignment_id)
        .await
        .map_err(|e| internal("reading the assignment", e))?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, "no such assignment"))?;
    let highest = policy_of(&state, &a).await?.highest_for(s.user_id);
    Ok(
        Json(serde_json::json!({ "cleared": cleared, "for": s.user_email, "highest": highest }))
            .into_response(),
    )
}

/// `PUT …/submissions/{id}/counted-at` (staff): change when it counts as
/// sent (any time up to now, or back to when it arrived); it then counts.
pub async fn retime(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
    Json(body): Json<RetimeRequest>,
) -> Result<Response, ApiError> {
    let s = owned(&state, &current, &course, id).await?;
    if s.staff {
        return Err(refused(
            StatusCode::CONFLICT,
            "staff's own submissions aren't late, so their counted time doesn't change",
        ));
    }
    let to = match body.at.trim() {
        "arrived" => None,
        t => {
            let when = pedagog_core::recipe::policy::Instant::try_from(t.to_owned())
                .map_err(|e| refused(StatusCode::BAD_REQUEST, e))?;
            if when.0 > OffsetDateTime::now_utc() {
                return Err(refused(
                    StatusCode::BAD_REQUEST,
                    format!("{t} is in the future; pick a time up to now"),
                ));
            }
            Some(t.to_owned())
        }
    };
    let done = db::retime(&state.pool, &s, to.as_deref(), current.user.id)
        .await
        .map_err(|e| internal("changing the counted time", e))?;
    let a = builds_db::assignment_by_id(&state.pool, s.assignment_id)
        .await
        .map_err(|e| internal("reading the assignment", e))?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, "no such assignment"))?;
    let dates = policy_of(&state, &a).await?.dates_for(s.user_id);
    let late = OffsetDateTime::parse(&done.to, &Rfc3339)
        .ok()
        .and_then(|at| dates.late_by(at))
        .map(spoken);
    tracing::info!(by = current.user.id, submission = id, to = %done.to, "counted time changed");
    Ok(Json(Retimed {
        submission: id,
        from: done.from,
        to: done.to,
        activated: done.activated,
        late,
    })
    .into_response())
}

/// `GET …/results/{email}/history` (staff): what happened to a student's
/// submissions, newest first.
pub async fn history(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug, email)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::See).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let user = accounts::user_by_email(&state.pool, &email.trim().to_lowercase())
        .await
        .map_err(|e| internal("reading the student", e))?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, format!("no user {email}")))?;
    let entries = pedagog_store::db::history::for_student(&state.pool, a.id, user.id)
        .await
        .map_err(|e| internal("reading the history", e))?
        .into_iter()
        .map(|h| HistoryEntry {
            at: h.at,
            actor: h.actor,
            kind: h.kind.to_string(),
            submission: h.submission_id,
            details: serde_json::from_str(&h.details).unwrap_or_default(),
        })
        .collect::<Vec<_>>();
    Ok(Json(entries).into_response())
}

#[cfg(test)]
mod tests {
    use pedagog_store::db::accounts::{self, Actor};
    use pedagog_store::db::assignments::*;
    use pedagog_store::db::submissions::{self as db, NewSubmission, RunOutcome};
    use pedagog_store::{
        BuildSettings, CourseRole, ErrorKind, Isolation, JoinSource, PlatformKind,
        SubmissionSource, ValidationStatus,
    };
    use sqlx::PgPool;

    use crate::testing::{delete, get, json, login, post, serve};
    use pedagog_core::api::{
        MyCourses, MyResults, RunState, Shown, StaffStudentPage, StudentAssignment,
        StudentAssignmentPage, SubmissionRow, Window,
    };

    const RESULTS: &str = r#"{"run": {"status": "complete", "output": ""},
      "summary": {"score": 6.0, "total": 9.0},
      "tests": [
        {"node": "t.py::test_push", "id": "push", "name": "push", "status": "pass", "score": 2.0, "max": 2.0,
         "items": [{"id": "push", "name": "push", "score": 2.0, "max": 2.0, "clamp": [0.0, 2.0],
                    "steps": [{"result": "pass", "points": 2.0, "worth": 2.0, "reason": "pushes"}]}],
         "stdout": "pushed 3\n", "error": "", "trace": "push ...",
         "visibility": {"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible"}},
        {"node": "t.py::test_stress", "name": "stress", "status": "fail", "score": 3.0, "max": 4.0,
         "error": "assert 3 == 4", "trace": "stress ...",
         "visibility": {"score": "after_publish", "feedback": "visible", "stdout": "visible", "error": "visible"}},
        {"node": "t.py::test_edge", "name": "edge", "status": "fail", "score": 1.0, "max": 3.0,
         "visibility": {"score": "hidden", "feedback": "hidden", "stdout": "hidden", "error": "hidden"}}
      ]}"#;

    /// cop3502-f26 (prof, ta grading, alice and bob enrolled) with `linked-list`
    /// current and open-ended; returns the assignment and its build.
    async fn course(pool: &PgPool) -> sqlx::Result<(i64, i64)> {
        let prof = accounts::upsert_user(pool, "prof@ufl.edu", "Prof").await?;
        accounts::create_course(pool, "cop3502-f26", "Prog 1", prof.id, &[prof.id]).await?;
        let me = Actor {
            id: prof.id,
            admin: false,
        };
        for (email, name, role) in [
            ("ta@ufl.edu", "Tara", CourseRole::Grader),
            ("alice@ufl.edu", "Alice Zed", CourseRole::Student),
            ("bob@ufl.edu", "Bob Abel", CourseRole::Student),
            ("carol@ufl.edu", "Carol", CourseRole::Student),
        ] {
            let u = accounts::upsert_user(pool, email, name).await?;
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
                policy: r#"{"dates": {"open": "always"}}"#,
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

    /// A graded (or errored) submission by `email`.
    async fn graded(
        pool: &PgPool,
        a: i64,
        b: i64,
        email: &str,
        kind: Option<ErrorKind>,
    ) -> sqlx::Result<i64> {
        let u = accounts::user_by_email(pool, email).await?.unwrap();
        let acc = db::record_submission(
            pool,
            &NewSubmission {
                assignment_id: a,
                user_id: u.id,
                submitted_by: None,
                staff: false,
                counted_at: None,
                build_id: b,
                source: SubmissionSource::Upload,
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
        let mut conn = pool.acquire().await?;
        db::start_grading(&mut conn, acc.run_id, "g", Isolation::Isolated).await?;
        let problems = vec!["the tests couldn't all run: SyntaxError".to_owned()];
        let outcome = match kind {
            None => RunOutcome {
                score: Some((6.0, 9.0)),
                results: Some(RESULTS),
                ..Default::default()
            },
            Some(k) => RunOutcome {
                problems: &problems,
                error_kind: Some(k),
                ..Default::default()
            },
        };
        db::finish_run(pool, acc.run_id, &outcome).await?;
        Ok(acc.submission_id)
    }

    /// A results list's row for `email`.
    fn row_of<'a>(list: &'a serde_json::Value, email: &str) -> &'a serde_json::Value {
        list["rows"]
            .as_array()
            .and_then(|rows| rows.iter().find(|r| r["email"] == email))
            .unwrap_or_else(|| panic!("no row for {email}"))
    }

    const BASE: &str = "/courses/cop3502-f26/assignments/linked-list";

    #[sqlx::test(migrations = "../store/migrations")]
    async fn staff_list_students_who_submitted_with_cumulative_columns(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (a, b) = course(&pool).await?;
        graded(&pool, a, b, "alice@ufl.edu", None).await?;
        graded(&pool, a, b, "bob@ufl.edu", Some(ErrorKind::Load)).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let list = json(get(&format!("{url}{BASE}/results"), &ta).await).await;
        assert_eq!(
            (list["submitted"].as_i64(), list["students"].as_i64()),
            (Some(2), Some(3))
        );
        let rows = list["rows"].as_array().unwrap();
        let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            ["Bob Abel", "Carol", "Alice Zed"],
            "by family name, else given"
        );
        assert_eq!(
            (rows[2]["given"].as_str(), rows[2]["family"].as_str()),
            (Some("Alice"), Some("Zed"))
        );
        assert_eq!(rows[0]["error_kind"], "load");
        let stages = rows[2]["stages"].as_array().unwrap();
        assert_eq!(
            (stages[0]["score"].as_f64(), stages[0]["total"].as_f64()),
            (Some(2.0), Some(2.0))
        );
        assert_eq!(stages[0]["student_sees"], true, "not released, no end");
        assert_eq!(
            (stages[2]["score"].as_f64(), stages[3]["total"].as_f64()),
            (Some(5.0), Some(9.0))
        );
        assert_eq!(rows.len(), 3, "carol hasn't submitted but is listed");
        assert_eq!(
            (rows[1]["email"].as_str(), rows[1]["submission"].is_null()),
            (Some("carol@ufl.edu"), true)
        );
        let one = json(get(&format!("{url}{BASE}/results?search=bob"), &ta).await).await;
        assert_eq!(one["rows"].as_array().unwrap().len(), 1);
        let bob_id = rows[0]["user"].as_i64().unwrap();
        let by_id = json(get(&format!("{url}{BASE}/results?users={bob_id}"), &ta).await).await;
        assert_eq!(by_id["rows"][0]["email"], "bob@ufl.edu");

        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        assert_eq!(
            get(&format!("{url}{BASE}/results"), &alice).await.status(),
            403
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn staff_regrade_one_submission_and_the_outdated(pool: PgPool) -> sqlx::Result<()> {
        let (a, old) = course(&pool).await?;
        let alice_sub = graded(&pool, a, old, "alice@ufl.edu", None).await?;
        graded(&pool, a, old, "bob@ufl.edu", None).await?;
        // A new current build, made without a regrade.
        let up = record_upload(&pool, a, "tree2", "k2", 1).await?;
        let settings = BuildSettings {
            platform: PlatformKind::Upload,
            isolation: Isolation::Isolated,
            egress: r#"{"mode":"deny"}"#.into(),
            submission: "{}".into(),
        };
        let new = start_build(
            &pool,
            &NewBuild {
                assignment_id: a,
                upload_id: up.id,
                image_hash: "h2",
                image_ref: "r2",
                session_image_ref: None,
                settings: &settings,
                policy: r#"{"dates": {"open": "always"}}"#,
                runtime_params: "[]",
                uploaded_by: None,
                rebuild_of: None,
            },
        )
        .await?;
        finish_build(&pool, new, true, None).await?;
        finish_validation(&pool, new, ValidationStatus::Skipped, None, &[]).await?;

        let (url, outbox) = serve(pool.clone()).await;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let list = json(get(&format!("{url}{BASE}/results"), &ta).await).await;
        assert_eq!(list["outdated"], 2);
        assert_eq!(list["current_build"], new);
        assert_eq!(
            (
                row_of(&list, "alice@ufl.edu")["outdated"].as_bool(),
                row_of(&list, "alice@ufl.edu")["build"].as_i64()
            ),
            (Some(true), Some(old))
        );

        // A grader regrades Alice's submission alone.
        let r = post(
            &format!("{url}/courses/cop3502-f26/submissions/{alice_sub}/regrade"),
            serde_json::json!({ "tell": "never" }),
            Some(&ta),
        )
        .await;
        assert_eq!(r.status(), 202);
        assert_eq!(json(r).await["build"], new);
        let list = json(get(&format!("{url}{BASE}/results"), &ta).await).await;
        let alice = row_of(&list, "alice@ufl.edu");
        assert_eq!(alice["email"], "alice@ufl.edu");
        assert_eq!(
            (
                alice["regrading"].as_bool(),
                alice["outdated"].as_bool(),
                alice["status"].as_str()
            ),
            (Some(true), Some(false), Some("queued"))
        );
        assert!(alice["stages"].is_null(), "no score while it regrades");
        assert_eq!(list["outdated"], 1);
        let show = json(get(&format!("{url}{BASE}/results/alice@ufl.edu"), &ta).await).await;
        assert_eq!(
            (
                show["earlier"]["build"].as_i64(),
                show["earlier"]["outdated"].as_bool()
            ),
            (Some(old), Some(true)),
            "the earlier results stay readable"
        );
        let typed: pedagog_core::api::StaffStudentPage =
            serde_json::from_value(show).expect("the typed page");
        assert_eq!(
            (typed.email.as_str(), typed.role.as_str()),
            ("alice@ufl.edu", "student")
        );
        assert!(typed.rules.is_some(), "the rules, to submit for her");

        // The outdated: only Bob's now.
        let r = post(
            &format!("{url}{BASE}/regrade"),
            serde_json::json!({ "scope": "outdated", "tell": "changed" }),
            Some(&ta),
        )
        .await;
        assert_eq!(r.status(), 202);
        assert_eq!(json(r).await["runs"], 1);
        let r = post(
            &format!("{url}{BASE}/regrade"),
            serde_json::json!({ "tell": "changed" }),
            Some(&ta),
        )
        .await;
        assert_eq!(r.status(), 400, "only the outdated can be asked for");

        let student = login(&url, &outbox, "carol@ufl.edu").await;
        let r = post(
            &format!("{url}/courses/cop3502-f26/submissions/{alice_sub}/regrade"),
            serde_json::json!({}),
            Some(&student),
        )
        .await;
        assert_eq!(r.status(), 403);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn staff_change_counted_times_activate_undo_and_read_the_history(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (a, old) = course(&pool).await?;
        let first = graded(&pool, a, old, "alice@ufl.edu", None).await?;
        let latest = graded(&pool, a, old, "alice@ufl.edu", None).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let sub =
            |id: i64, what: &str| format!("{url}/courses/cop3502-f26/submissions/{id}/{what}");
        let put = |u: String, body: serde_json::Value| {
            let ta = ta.clone();
            async move {
                reqwest::Client::new()
                    .put(u)
                    .bearer_auth(ta)
                    .json(&body)
                    .send()
                    .await
                    .unwrap()
            }
        };

        // An earlier counted time: it counts, by activation.
        let r = put(
            sub(first, "counted-at"),
            serde_json::json!({"at": "2026-01-01T09:00:00Z"}),
        )
        .await;
        assert_eq!(r.status(), 200);
        let r = json(r).await;
        assert_eq!(
            (r["to"].as_str(), r["activated"].as_bool()),
            (Some("2026-01-01T09:00:00Z"), Some(true))
        );
        let future = put(
            sub(first, "counted-at"),
            serde_json::json!({"at": "2999-01-01T00:00:00Z"}),
        )
        .await;
        assert_eq!(future.status(), 400);
        let mine_list = |who: String| {
            let url = url.clone();
            async move { json(get(&format!("{url}{BASE}/submissions"), &who).await).await }
        };
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let rows = mine_list(alice.clone()).await;
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == first)
            .unwrap()
            .clone();
        assert_eq!(
            (
                row["retimed_by"].as_str(),
                row["activated_by"].as_str(),
                row["counts"].as_bool()
            ),
            (Some("ta@ufl.edu"), Some("ta@ufl.edu"), Some(true)),
            "the student sees who changed it and who chose it"
        );

        // Going back to the latest, then activating the first again and undoing it.
        let r = reqwest::Client::new()
            .delete(sub(first, "activate"))
            .bearer_auth(&ta)
            .send()
            .await
            .unwrap();
        assert_eq!(json(r).await["cleared"], true);
        let act = json(
            post(
                &sub(first, "activate"),
                serde_json::json!({"tell": "never"}),
                Some(&ta),
            )
            .await,
        )
        .await;
        assert_eq!(act["previous"], serde_json::Value::Null);
        assert_eq!(
            act["regrade_run"],
            serde_json::Value::Null,
            "graded on the current build"
        );
        let undo = post(
            &sub(first, "activate/undo"),
            serde_json::json!({"previous": null, "regrade_run": null}),
            Some(&ta),
        )
        .await;
        assert_eq!(undo.status(), 200);
        let list = json(get(&format!("{url}{BASE}/results"), &ta).await).await;
        assert_eq!(
            row_of(&list, "alice@ufl.edu")["submission"],
            latest,
            "the latest counts again"
        );

        let history =
            json(get(&format!("{url}{BASE}/results/alice@ufl.edu/history"), &ta).await).await;
        let kinds: Vec<&str> = history
            .as_array()
            .unwrap()
            .iter()
            .rev()
            .map(|h| h["kind"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds,
            [
                "arrived",
                "arrived",
                "retimed",
                "activated",
                "deactivated",
                "activated",
                "deactivated"
            ]
        );
        assert_eq!(history[0]["actor"], "ta@ufl.edu");
        assert_eq!(
            get(
                &format!("{url}{BASE}/results/alice@ufl.edu/history"),
                &alice
            )
            .await
            .status(),
            403,
            "History is staff only"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn staff_export_the_class_and_download_it_all(pool: PgPool) -> sqlx::Result<()> {
        let (a, b) = course(&pool).await?;
        let alice = graded(&pool, a, b, "alice@ufl.edu", None).await?;
        let bob = graded(&pool, a, b, "bob@ufl.edu", Some(ErrorKind::Load)).await?;
        // The current build's reference run sets the maxima and test columns.
        sqlx::query("UPDATE assignment_builds SET results = $1::jsonb WHERE id = $2")
            .bind(RESULTS)
            .bind(b)
            .execute(&pool)
            .await?;
        let (url, outbox) = serve(pool.clone()).await;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;

        let csv = get(&format!("{url}{BASE}/export.csv?tests=true"), &ta).await;
        assert_eq!(csv.status(), 200);
        assert!(
            csv.headers()["content-disposition"]
                .to_str()
                .unwrap()
                .starts_with(r#"attachment; filename="linked-list-results-"#)
        );
        let text = csv.text().await.unwrap();
        let mut lines = text.lines();
        let header = lines.next().unwrap();
        assert!(
            header.starts_with("email,name,family_name,given_name,kind,status,visible_now (2),after_deadline (")
                && header.contains(",counted_at,arrived_at,late_minutes,submission,build,outdated,activated_by,sent_by,failure,"),
            "{header}"
        );
        assert!(
            header.contains(",failure,push (2)"),
            "a column per test: {header}"
        );
        let mut rows: Vec<&str> = lines.collect();
        assert_eq!(rows.len(), 3, "carol too, though she hasn't submitted");
        // By family name (Abel, Carol, Zed); checked here by email.
        rows.sort();
        assert!(rows[0].contains(",,,2"), "her points per test: {}", rows[0]);
        assert!(
            rows[0].starts_with("alice@ufl.edu,Alice Zed,Zed,Alice,student,graded,2,"),
            "{}",
            rows[0]
        );
        assert!(
            rows[0].contains(&format!(",{alice},{b},no,,,")),
            "{}",
            rows[0]
        );
        assert!(
            rows[1].starts_with("bob@ufl.edu,Bob Abel,Abel,Bob,student,couldn't be graded,,,,,")
                && rows[1].contains(&format!(",{bob},"))
                && rows[1].contains("the tests couldn't run with your code"),
            "{}",
            rows[1]
        );
        assert!(
            rows[2].starts_with("carol@ufl.edu,Carol,,Carol,student,not submitted,,,,,,,,,"),
            "{}",
            rows[2]
        );
        let without = get(&format!("{url}{BASE}/export.csv"), &ta)
            .await
            .text()
            .await
            .unwrap();
        assert!(
            without.lines().next().unwrap().ends_with(",failure"),
            "no test columns"
        );

        let all = get(&format!("{url}{BASE}/download"), &ta).await;
        assert_eq!(all.status(), 200);
        assert!(
            all.headers()["content-disposition"]
                .to_str()
                .unwrap()
                .contains("linked-list-submissions-")
        );
        let asked: serde_json::Value = serde_json::from_slice(&all.bytes().await.unwrap()).unwrap();
        assert_eq!(
            asked,
            serde_json::json!({"items": [
                {"submission": bob, "folder": "bob@ufl.edu"},
                {"submission": alice, "folder": "alice@ufl.edu"}
            ], "results": true}),
            "a folder per email for those who submitted, results included"
        );
        let student = login(&url, &outbox, "carol@ufl.edu").await;
        assert_eq!(
            get(&format!("{url}{BASE}/download"), &student)
                .await
                .status(),
            403
        );
        assert_eq!(
            get(&format!("{url}{BASE}/export.csv"), &student)
                .await
                .status(),
            403
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn students_see_their_results_filtered(pool: PgPool) -> sqlx::Result<()> {
        let (a, b) = course(&pool).await?;
        graded(&pool, a, b, "alice@ufl.edu", None).await?;
        graded(&pool, a, b, "bob@ufl.edu", Some(ErrorKind::Load)).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let mine = json(get(&format!("{url}{BASE}/my-results"), &alice).await).await;
        let r = &mine["results"];
        assert_eq!(
            r["tests"].as_array().unwrap().len(),
            1,
            "only scores shown now"
        );
        assert_eq!(
            (r["score"].as_f64(), r["total"].as_f64()),
            (Some(2.0), Some(2.0))
        );
        assert_eq!(r["tests"][0]["feedback"][0]["steps"][0]["reason"], "pushes");
        assert_eq!(r["hidden_until"], serde_json::json!(["release"]));
        assert_eq!(r["hidden_never"], true);
        let page: StudentAssignmentPage =
            serde_json::from_value(json(get(&format!("{url}{BASE}"), &alice).await).await).unwrap();
        assert_eq!(
            page.scores_note.unwrap().lines(),
            [
                "1 hidden test (4 points) isn't included: results when released.",
                "1 hidden test (3 points) isn't included: results not shown."
            ],
            "the list's note, from a graded run on the current build"
        );
        assert!(!mine.to_string().contains("assert 3 == 4") && !mine.to_string().contains("trace"));

        let bob = login(&url, &outbox, "bob@ufl.edu").await;
        let mine = json(get(&format!("{url}{BASE}/my-results"), &bob).await).await;
        assert_eq!(
            (mine["status"].as_str(), mine["why"].as_str()),
            (Some("error"), Some("the tests couldn't run with your code"))
        );
        assert_eq!(
            mine["detail"],
            serde_json::Value::Null,
            "nothing sanitized to show"
        );
        assert!(
            !mine.to_string().contains("SyntaxError"),
            "problems stay with staff"
        );

        let carol = login(&url, &outbox, "carol@ufl.edu").await;
        assert_eq!(
            get(&format!("{url}{BASE}/my-results"), &carol)
                .await
                .status(),
            404
        );

        // Release: the after_publish test shows.
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        post(
            &format!("{url}{BASE}/release"),
            serde_json::json!({}),
            Some(&prof),
        )
        .await;
        let mine = json(get(&format!("{url}{BASE}/my-results"), &alice).await).await;
        assert_eq!(mine["results"]["tests"].as_array().unwrap().len(), 2);
        assert_eq!(mine["results"]["tests"][1]["error"], "assert 3 == 4");
        assert_eq!(
            (
                mine["results"]["score"].as_f64(),
                mine["results"]["total"].as_f64(),
                mine["results"]["points_total"].as_f64()
            ),
            (Some(5.0), Some(6.0), Some(9.0)),
            "released: edge's 3 points stay hidden for good"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn run_notes_reach_the_student_graded_or_not_and_staff(pool: PgPool) -> sqlx::Result<()> {
        const NOTE: &str = "Your module _golden was ignored because a test helper has that name.";
        let (a, b) = course(&pool).await?;
        let alice = graded(&pool, a, b, "alice@ufl.edu", None).await?;
        let bob = graded(&pool, a, b, "bob@ufl.edu", Some(ErrorKind::Load)).await?;
        let notes = format!(r#""output": "", "notes": ["{NOTE}"]"#);
        let store = |submission: i64, results: String| {
            sqlx::query("UPDATE grading_runs SET results = $1::jsonb WHERE submission_id = $2")
                .bind(results)
                .bind(submission)
                .execute(&pool)
        };
        store(alice, RESULTS.replacen(r#""output": """#, &notes, 1)).await?;
        store(
            bob,
            format!(
                r#"{{"run": {{"status": "error", {notes}}}, "summary": {{"score": 0, "total": 0}}, "tests": []}}"#
            ),
        )
        .await?;
        let (url, outbox) = serve(pool.clone()).await;

        for who in ["alice@ufl.edu", "bob@ufl.edu"] {
            let token = login(&url, &outbox, who).await;
            let mine: MyResults = serde_json::from_value(
                json(get(&format!("{url}{BASE}/my-results"), &token).await).await,
            )
            .unwrap();
            assert_eq!(mine.notes, [NOTE], "{who}");
        }
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let page: StaffStudentPage = serde_json::from_value(
            json(get(&format!("{url}{BASE}/results/alice@ufl.edu"), &ta).await).await,
        )
        .unwrap();
        assert_eq!(page.notes, [NOTE], "staff see what the student sees");
        assert!(
            page.warnings.iter().all(|w| !w.contains(NOTE)),
            "not a warning"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_upload_with_only_the_within_attempt_rule_highest_is_latest(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (a, b) = course(&pool).await?;
        sqlx::query("UPDATE assignments SET policy_overrides = $2::jsonb WHERE id = $1")
            .bind(a)
            .bind(r#"{"which_attempt_counts": "latest", "workspace": {"which_submission_counts": "highest"}}"#)
            .execute(&pool)
            .await?;
        graded(&pool, a, b, "alice@ufl.edu", None).await?;
        let latest = graded(&pool, a, b, "alice@ufl.edu", Some(ErrorKind::Load)).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let page: StudentAssignmentPage =
            serde_json::from_value(json(get(&format!("{url}{BASE}"), &alice).await).await).unwrap();
        assert!(!page.highest, "latest: no \"highest-scoring\" wording");
        let mine: MyResults = serde_json::from_value(
            json(get(&format!("{url}{BASE}/my-results"), &alice).await).await,
        )
        .unwrap();
        assert_eq!(
            (mine.submission, mine.counts, mine.counts_hidden),
            (latest, true, false),
            "the latest counts, and they're told so"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn under_highest_students_arent_told_which_counts_while_scores_are_hidden(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (a, b) = course(&pool).await?;
        let best = graded(&pool, a, b, "alice@ufl.edu", None).await?;
        let latest = graded(&pool, a, b, "alice@ufl.edu", Some(ErrorKind::Load)).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let list = || async {
            serde_json::from_value::<Vec<SubmissionRow>>(
                json(get(&format!("{url}{BASE}/submissions"), &alice).await).await,
            )
            .unwrap()
            .into_iter()
            .map(|r| (r.id, r.counts, r.best_you_can_see))
            .collect::<Vec<_>>()
        };
        assert_eq!(
            list().await,
            [(latest, true, false), (best, false, false)],
            "under latest: no ★ best you can see"
        );
        sqlx::query("UPDATE assignments SET policy_overrides = $2::jsonb WHERE id = $1")
            .bind(a)
            .bind(r#"{"which_attempt_counts": "highest"}"#)
            .execute(&pool)
            .await?;

        // No validation results: a graded run's say some scores are hidden.
        let mine: MyResults = serde_json::from_value(
            json(get(&format!("{url}{BASE}/my-results"), &alice).await).await,
        )
        .unwrap();
        assert_eq!(
            (mine.submission, mine.counts, mine.counts_hidden),
            (latest, false, true)
        );
        assert_eq!(
            list().await,
            [(latest, false, false), (best, false, true)],
            "none counts; ★ the best on the scores alice sees"
        );
        let page: StudentAssignmentPage =
            serde_json::from_value(json(get(&format!("{url}{BASE}"), &alice).await).await).unwrap();
        assert!(page.highest);
        assert_eq!(page.assignment.mine.unwrap().submission, latest);

        // Staff see which, and why.
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let staff = json(get(&format!("{url}{BASE}/results/alice@ufl.edu"), &prof).await).await;
        assert_eq!(
            (staff["submission"].as_i64(), staff["counts"].as_bool()),
            (Some(best), Some(true))
        );
        assert_eq!(staff["highest"], true);

        // With every score shown to students, they're told.
        let visible = RESULTS
            .replace(r#""score": "after_publish""#, r#""score": "visible""#)
            .replace(r#""score": "hidden""#, r#""score": "visible""#);
        sqlx::query("UPDATE assignment_builds SET results = $2::jsonb WHERE id = $1")
            .bind(b)
            .bind(&visible)
            .execute(&pool)
            .await?;
        let mine: MyResults = serde_json::from_value(
            json(get(&format!("{url}{BASE}/my-results"), &alice).await).await,
        )
        .unwrap();
        assert_eq!(
            (mine.submission, mine.counts, mine.counts_hidden),
            (best, true, false)
        );
        assert_eq!(
            list().await,
            [(latest, false, false), (best, true, false)],
            "named: Counts on the real one, no ★ best you can see"
        );
        Ok(())
    }

    /// RESULTS with every test's score visible but `stress`'s, which is `vis`.
    fn scores_visible_but_stress(vis: &str) -> String {
        RESULTS
            .replace(r#""score": "hidden""#, r#""score": "visible""#)
            .replace(
                r#""score": "after_publish""#,
                &format!(r#""score": "{vis}""#),
            )
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn which_counts_follows_score_visibility_by_source_and_time(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (a, b) = course(&pool).await?;
        let policy = |json: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query("UPDATE assignments SET policy_overrides = $2::jsonb WHERE id = $1")
                    .bind(a)
                    .bind(json)
                    .execute(&pool)
                    .await
            }
        };
        let validation = |results: Option<String>| {
            let pool = pool.clone();
            async move {
                sqlx::query("UPDATE assignment_builds SET results = $2::jsonb WHERE id = $1")
                    .bind(b)
                    .bind(results)
                    .execute(&pool)
                    .await
            }
        };
        policy(r#"{"which_attempt_counts": "highest"}"#).await?;
        graded(&pool, a, b, "alice@ufl.edu", Some(ErrorKind::Load)).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let hidden = || async {
            serde_json::from_value::<MyResults>(
                json(get(&format!("{url}{BASE}/my-results"), &alice).await).await,
            )
            .unwrap()
            .counts_hidden
        };

        // Nothing to read visibility from: hidden.
        assert!(hidden().await, "no validation results, no graded run");

        // A graded run on the build (anyone's) with every score visible.
        let bobs = graded(&pool, a, b, "bob@ufl.edu", None).await?;
        sqlx::query("UPDATE grading_runs SET results = $2::jsonb WHERE submission_id = $1")
            .bind(bobs)
            .bind(scores_visible_but_stress("visible"))
            .execute(&pool)
            .await?;
        assert!(!hidden().await, "a graded run's results say so");

        // The validation results come first: stress after the end.
        validation(Some(scores_visible_but_stress("after_end"))).await?;
        assert!(hidden().await, "before the end");
        policy(r#"{"which_attempt_counts": "highest", "dates": {"due": "2020-01-01T00:00:00Z"}}"#)
            .await?;
        assert!(!hidden().await, "after the end");
        let mine = serde_json::from_value::<MyResults>(
            json(get(&format!("{url}{BASE}/my-results"), &alice).await).await,
        )
        .unwrap();
        assert_eq!(
            mine.deadline.as_deref(),
            Some("2020-01-01T00:00:00Z"),
            "their deadline, for hammer to print"
        );

        // Stress on release: the end isn't enough.
        validation(Some(scores_visible_but_stress("after_publish"))).await?;
        assert!(hidden().await, "ended, not released");
        // A score hidden forever keeps it unsaid until release...
        validation(Some(scores_visible_but_stress("hidden"))).await?;
        assert!(hidden().await, "hidden, not released");
        sqlx::query("UPDATE assignments SET released_at = now() WHERE id = $1")
            .bind(a)
            .execute(&pool)
            .await?;
        // ...and release names it, hidden scores or not.
        assert!(!hidden().await, "released, though a score stays hidden");
        validation(Some(scores_visible_but_stress("after_publish"))).await?;
        assert!(!hidden().await, "released");
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn students_see_their_attempts_left(pool: PgPool) -> sqlx::Result<()> {
        use pedagog_core::api::Attempts;
        let (a, b) = course(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let page = || async {
            serde_json::from_value::<StudentAssignmentPage>(
                json(get(&format!("{url}{BASE}"), &alice).await).await,
            )
            .unwrap()
            .assignment
        };
        assert_eq!(page().await.attempts, None, "unlimited");

        sqlx::query("UPDATE assignments SET policy_overrides = $2::jsonb WHERE id = $1")
            .bind(a)
            .bind(r#"{"attempts": 2}"#)
            .execute(&pool)
            .await?;
        let p = page().await;
        assert_eq!(
            (p.attempts, p.accepting),
            (Some(Attempts { used: 0, limit: 2 }), true)
        );
        graded(&pool, a, b, "alice@ufl.edu", None).await?;
        assert_eq!(page().await.attempts, Some(Attempts { used: 1, limit: 2 }));
        graded(&pool, a, b, "alice@ufl.edu", None).await?;
        let p = page().await;
        assert_eq!(
            (p.attempts, p.accepting),
            (Some(Attempts { used: 2, limit: 2 }), false),
            "no attempts left"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn students_see_their_standing_in_lists_and_on_home(pool: PgPool) -> sqlx::Result<()> {
        let (a, b) = course(&pool).await?;
        graded(&pool, a, b, "alice@ufl.edu", None).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let list: Vec<StudentAssignment> = serde_json::from_value(
            json(get(&format!("{url}/courses/cop3502-f26/assignments"), &alice).await).await,
        )
        .unwrap();
        assert_eq!((list[0].window, list[0].accepting), (Window::Open, true));
        let mine = list[0].mine.clone().unwrap();
        assert_eq!(
            (mine.status, mine.shown, mine.submissions),
            (
                RunState::Graded,
                Some(Shown {
                    score: 2.0,
                    total: 2.0,
                    points_total: Some(9.0)
                }),
                1
            ),
            "only the score shown now"
        );

        let page: StudentAssignmentPage =
            serde_json::from_value(json(get(&format!("{url}{BASE}"), &alice).await).await).unwrap();
        let rules = page.rules.unwrap();
        assert_eq!(
            (rules.max_bytes, rules.unpack_archives, rules.strip_wrapper),
            (Some(1 << 20), true, true),
            "the api's ceiling, with no limit of the assignment's own"
        );

        let history: Vec<SubmissionRow> = serde_json::from_value(
            json(get(&format!("{url}{BASE}/submissions"), &alice).await).await,
        )
        .unwrap();
        assert_eq!(
            (history[0].shown, history[0].score),
            (
                Some(Shown {
                    score: 2.0,
                    total: 2.0,
                    points_total: Some(9.0)
                }),
                None
            ),
            "the shown score, never the raw one"
        );

        // Open with no deadline: on Home until submitted.
        let home = |token: String| {
            let url = url.clone();
            async move {
                serde_json::from_value::<MyCourses>(
                    json(get(&format!("{url}/me/courses"), &token).await).await,
                )
                .unwrap()
            }
        };
        assert!(home(alice).await.courses[0].items.is_empty());
        let carol = login(&url, &outbox, "carol@ufl.edu").await;
        let courses = home(carol).await.courses;
        assert_eq!(
            (courses[0].id.as_str(), courses[0].items[0].slug.as_str()),
            ("cop3502-f26", "linked-list")
        );
        assert!(courses[0].items[0].mine.is_none());
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        assert!(home(ta).await.courses[0].items.is_empty(), "staff: later");

        // A queued submission says where it is in line.
        let carol_id = accounts::user_by_email(&pool, "carol@ufl.edu")
            .await?
            .unwrap()
            .id;
        db::record_submission(
            &pool,
            &NewSubmission {
                assignment_id: a,
                user_id: carol_id,
                submitted_by: None,
                staff: false,
                counted_at: None,
                build_id: b,
                source: SubmissionSource::Upload,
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
        let carol = login(&url, &outbox, "carol@ufl.edu").await;
        let mine: MyResults = serde_json::from_value(
            json(get(&format!("{url}{BASE}/my-results"), &carol).await).await,
        )
        .unwrap();
        assert_eq!(mine.status, RunState::Queued);
        // (Not first: the fixture never releases the entries queued before it.)
        assert!(mine.queue_position.is_some());
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn staff_see_everything_and_activate_a_submission(pool: PgPool) -> sqlx::Result<()> {
        let (a, b) = course(&pool).await?;
        let first = graded(&pool, a, b, "alice@ufl.edu", None).await?;
        let second = graded(&pool, a, b, "alice@ufl.edu", Some(ErrorKind::Timeout)).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let full = json(get(&format!("{url}{BASE}/results/alice"), &ta).await).await;
        assert_eq!(
            (full["submission"].as_i64(), full["counts"].as_bool()),
            (Some(second), Some(true))
        );
        assert_eq!(full["run"]["error_kind"], "timeout");

        let r = post(
            &format!("{url}/courses/cop3502-f26/submissions/{first}/activate"),
            serde_json::json!({}),
            Some(&ta),
        )
        .await;
        assert_eq!(r.status(), 200);
        let full = json(get(&format!("{url}{BASE}/results/alice"), &ta).await).await;
        assert_eq!(
            (full["submission"].as_i64(), full["activated_by"].as_str()),
            (Some(first), Some("ta@ufl.edu"))
        );
        let stress = &full["tests"][1];
        assert_eq!(stress["students_get"], "raw", "the helper didn't sanitize");
        assert_eq!(
            full["tests"][0]["students_get"],
            serde_json::Value::Null,
            "no error"
        );
        assert_eq!(full["warnings"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            stress["visibility"]["score"]["why"],
            "not yet: until results are released"
        );
        assert_eq!(
            (stress["error"].as_str(), stress["trace"].as_str()),
            (Some("assert 3 == 4"), Some("stress ..."))
        );
        assert_eq!(full["student_is_told"], serde_json::json!(["release"]));
        let typed: pedagog_core::api::StaffStudentPage =
            serde_json::from_value(full).expect("the typed page");
        let tests = typed.tests.expect("graded");
        assert_eq!(
            (
                tests[1].shown.error.as_deref(),
                tests[1].visibility.score.shown
            ),
            (Some("assert 3 == 4"), false),
            "staff see the whole test, and that the student doesn't yet"
        );
        assert!(
            tests[1].visibility.name.shown,
            "results without a name visibility: the name shows"
        );

        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let mine = json(get(&format!("{url}{BASE}/my-results"), &alice).await).await;
        assert_eq!(
            (mine["submission"].as_i64(), mine["activated"].as_bool()),
            (Some(first), Some(true))
        );
        let theirs = json(get(&format!("{url}{BASE}/submissions"), &alice).await).await;
        assert_eq!(
            theirs
                .as_array()
                .unwrap()
                .iter()
                .filter(|s| s["counts"] == true)
                .count(),
            1
        );
        assert_eq!(
            post(
                &format!("{url}/courses/cop3502-f26/submissions/{second}/activate"),
                serde_json::json!({}),
                Some(&alice)
            )
            .await
            .status(),
            403
        );
        let r = json(
            delete(
                &format!("{url}/courses/cop3502-f26/submissions/{first}/activate"),
                &ta,
            )
            .await,
        )
        .await;
        assert_eq!(r["cleared"], true);
        assert_eq!(r["highest"], false, "the latest counts again");
        let full = json(get(&format!("{url}{BASE}/results/alice"), &ta).await).await;
        assert_eq!(full["submission"].as_i64(), Some(second));
        Ok(())
    }
}
