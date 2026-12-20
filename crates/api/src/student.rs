//! What students see of their assignments: each one's window and their own
//! standing (the submission that counts, its shown score), the rules a
//! submission must meet, and Home's "open or due soon".

use axum::Json;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use pedagog_core::api::{
    DatesView, HomeCourse, Mine, MyCourses, StaffItem, StudentAssignment, SubmitRules, Window,
};
use pedagog_core::recipe::policy::{Dates, Late, Open};
use pedagog_core::recipe::submission::SubmissionRules;
use pedagog_store::db::{accounts, assignments as builds_db, submissions as db};
use pedagog_store::{Assignment, CourseRole};
use time::{Duration, OffsetDateTime};

use crate::auth::CurrentUser;
use crate::error::{ApiError, internal};
use crate::policy::{Policy, policy_of, status_text};
use crate::results::{run_state, shown};
use crate::state::AppState;
use crate::submissions::lateness;

/// How far ahead Home looks for due dates and openings.
const SOON: Duration = Duration::days(7);

pub(crate) fn dates_view(d: &Dates) -> DatesView {
    DatesView {
        open: d.open.map(String::from),
        due: d.due.map(String::from),
        late_due: d.late_due.map(String::from),
    }
}

/// `a` as the student `user` sees it now.
pub async fn assignment(
    state: &AppState,
    a: &Assignment,
    user: i64,
) -> Result<(StudentAssignment, Policy), ApiError> {
    let p = policy_of(state, a).await?;
    let now = OffsetDateTime::now_utc();
    let dates = p.dates_for(Some(user));
    let window = dates.window(now);
    let submissions = db::submissions_for_user(&state.pool, a.id, user)
        .await
        .map_err(|e| internal("reading your submissions", e))?;
    let counting = db::counting_for(&state.pool, a.id, user)
        .await
        .map_err(|e| internal("reading what counts", e))?;
    // When they may not be told which counts, their latest stands for it.
    let hidden = !p.which_counts_shown(Some(user))
        && counting.as_ref().is_some_and(|c| c.activated_by.is_none());
    let standing = match counting.filter(|_| !hidden) {
        Some(c) => submissions.iter().find(|s| s.id == c.submission_id),
        None => submissions.first(),
    };
    let mine = match standing {
        None => None,
        Some(s) => {
            let run = db::latest_runs(&state.pool, &[s.id])
                .await
                .map_err(|e| internal("reading the run", e))?
                .into_iter()
                .next();
            Some(Mine {
                submission: s.id,
                status: run
                    .as_ref()
                    .map_or(pedagog_core::api::RunState::Queued, |r| run_state(r.status)),
                shown: run.as_ref().and_then(|r| shown(&p, Some(user), r)),
                late: lateness(&dates, s),
                submissions: submissions.len(),
            })
        }
    };
    let used = db::attempts_used(&state.pool, a.id, user)
        .await
        .map_err(|e| internal("reading your attempts", e))?;
    let attempts = p.attempts_for(user, used);
    let view = StudentAssignment {
        slug: a.slug.clone(),
        name: a.name.clone(),
        dates: dates_view(&dates),
        window,
        status: status_text(&dates, now),
        accepting: matches!(window, Window::Open | Window::OpenLate)
            && a.current_build_id.is_some()
            && attempts.is_none_or(|n| n.left() > 0),
        mine,
        attempts,
    };
    Ok((view, p))
}

/// The current build's submission rules, for checking files before sending.
pub async fn rules(state: &AppState, a: &Assignment) -> Result<Option<SubmitRules>, ApiError> {
    let Some(build) = a.current_build_id else {
        return Ok(None);
    };
    let Some(settings) = builds_db::build_by_id(&state.pool, build)
        .await
        .map_err(|e| internal("reading the build", e))?
        .and_then(|b| b.settings)
    else {
        return Ok(None);
    };
    let r: SubmissionRules = serde_json::from_str(&settings.submission)
        .map_err(|e| internal("reading the submission rules", e))?;
    let ceiling = state.config.max_upload_bytes as u64;
    Ok(Some(SubmitRules {
        required: r.required.into_iter().map(String::from).collect(),
        max_bytes: Some(r.max_size.map_or(ceiling, |m| m.0.min(ceiling))),
        unpack_archives: r.archives == pedagog_core::recipe::submission::Archives::Unpack,
        strip_wrapper: r.strip == pedagog_core::recipe::submission::Strip::Auto,
    }))
}

/// Where an assignment sorts on Home, if it shows there: open and due within
/// a week (or open with no deadline, until submitted), open late, or opening
/// within a week; soonest first.
pub fn soon(dates: &Dates, a: &StudentAssignment, now: OffsetDateTime) -> Option<OffsetDateTime> {
    match a.window {
        Window::OpenLate => match dates.late_due.and_then(Late::at) {
            Some(late) => Some(late.0),
            // Late work taken always: like no deadline, until submitted.
            None => a.mine.is_none().then_some(now + SOON),
        },
        Window::Open => match dates.due {
            Some(due) => (due.0 - now <= SOON).then_some(due.0),
            None => a.mine.is_none().then_some(now + SOON),
        },
        Window::Upcoming => match dates.open {
            Some(Open::At(open)) => (open.0 - now <= SOON).then_some(open.0),
            _ => None,
        },
        Window::NoDates | Window::Closed => None,
    }
}

/// What needs a course's staff: failed latest builds (instructors), students
/// who couldn't be graded, builds and regrades under way, and what's due
/// within a week with how many have submitted.
async fn staff_items(
    state: &AppState,
    course: &str,
    role: CourseRole,
    now: OffsetDateTime,
) -> Result<Vec<StaffItem>, ApiError> {
    let mut urgent = Vec::new();
    let mut due = Vec::new();
    for a in builds_db::assignments_in(&state.pool, course)
        .await
        .map_err(|e| internal("reading the assignments", e))?
    {
        let (view, p) = crate::assignments::staff_assignment(state, &a).await?;
        let (slug, name) = (a.slug.clone(), a.name.clone());
        if let Some(b) = &view.latest_build {
            if !b.finished {
                urgent.push(StaffItem::Building {
                    slug: slug.clone(),
                    name: name.clone(),
                    build: b.id,
                    validating: b.build_status == "succeeded",
                });
            } else if role == CourseRole::Instructor
                && !b.current
                && (b.build_status == "failed"
                    || matches!(b.validation_status.as_str(), "failed" | "invalid"))
            {
                urgent.push(StaffItem::BuildFailed {
                    slug: slug.clone(),
                    name: name.clone(),
                    build: b.id,
                    validation: b.build_status == "succeeded",
                });
            }
        }
        if view.counts.not_graded > 0 {
            urgent.push(StaffItem::NotGraded {
                slug: slug.clone(),
                name: name.clone(),
                count: view.counts.not_graded,
            });
        }
        if let Some(r) = view.counts.regrading {
            urgent.push(StaffItem::Regrading {
                slug: slug.clone(),
                name: name.clone(),
                done: r.done,
                total: r.total,
            });
        }
        if let Some(at) = p.dates().due.map(|d| d.0)
            && at > now
            && at - now <= SOON
        {
            due.push((
                at,
                StaffItem::DueSoon {
                    slug,
                    name,
                    due: view.dates.due.clone().unwrap_or_default(),
                    submitted: view.counts.submitted,
                    students: view.counts.students,
                },
            ));
        }
    }
    due.sort_by_key(|(at, _)| *at);
    urgent.extend(due.into_iter().map(|(_, item)| item));
    Ok(urgent)
}

/// `GET /api/me/courses`: your courses, each with what needs you.
pub async fn home(
    State(state): State<AppState>,
    current: CurrentUser,
) -> Result<Response, ApiError> {
    let now = OffsetDateTime::now_utc();
    let mut courses = Vec::new();
    for (c, role) in accounts::courses_for(&state.pool, current.user.id)
        .await
        .map_err(|e| internal("reading your courses", e))?
    {
        let mut items = Vec::new();
        if role == CourseRole::Student {
            for a in builds_db::assignments_in(&state.pool, &c.id)
                .await
                .map_err(|e| internal("reading the assignments", e))?
            {
                let (view, p) = assignment(&state, &a, current.user.id).await?;
                if let Some(at) = soon(&p.dates_for(Some(current.user.id)), &view, now) {
                    items.push((at, view));
                }
            }
        }
        items.sort_by_key(|(at, _)| *at);
        let staff_items = if role == CourseRole::Student {
            Vec::new()
        } else {
            staff_items(&state, &c.id, role, now).await?
        };
        courses.push(HomeCourse {
            id: c.id,
            name: c.name,
            role: role.to_string(),
            items: items.into_iter().map(|(_, v)| v).collect(),
            staff_items,
        });
    }
    Ok(Json(MyCourses { courses }).into_response())
}

#[cfg(test)]
mod tests {
    use pedagog_core::recipe::policy::Instant;

    use super::*;

    fn at(s: &str) -> OffsetDateTime {
        Instant::try_from(s.to_owned()).unwrap().0
    }

    fn item(window: Window, submitted: bool) -> StudentAssignment {
        StudentAssignment {
            slug: "a".into(),
            name: "A".into(),
            dates: DatesView::default(),
            window,
            status: String::new(),
            accepting: true,
            mine: submitted.then_some(Mine {
                submission: 1,
                status: pedagog_core::api::RunState::Graded,
                shown: None,
                late: None,
                submissions: 1,
            }),
            attempts: None,
        }
    }

    #[test]
    fn home_shows_what_is_due_or_opening_within_a_week() {
        let now = at("2026-10-20T12:00:00Z");
        let due = |d: &str| Dates {
            open: Some(Open::Always),
            due: Some(Instant(at(d))),
            late_due: None,
        };
        let open = item(Window::Open, false);
        assert_eq!(
            soon(&due("2026-10-23T23:59:00Z"), &open, now),
            Some(at("2026-10-23T23:59:00Z"))
        );
        assert_eq!(
            soon(&due("2026-11-23T23:59:00Z"), &open, now),
            None,
            "a month out"
        );

        let late = Dates {
            late_due: Some(Late::At(Instant(at("2026-10-30T23:59:00Z")))),
            ..due("2026-10-19T23:59:00Z")
        };
        assert_eq!(
            soon(&late, &item(Window::OpenLate, true), now),
            Some(at("2026-10-30T23:59:00Z")),
            "open late shows however far off"
        );
        let forever = Dates {
            late_due: Some(Late::Always),
            ..due("2026-10-19T23:59:00Z")
        };
        assert!(
            soon(&forever, &item(Window::OpenLate, false), now).is_some(),
            "late forever, not submitted"
        );
        assert!(soon(&forever, &item(Window::OpenLate, true), now).is_none());

        let opening = |d: &str| Dates {
            open: Some(Open::At(Instant(at(d)))),
            due: None,
            late_due: None,
        };
        let upcoming = item(Window::Upcoming, false);
        assert!(soon(&opening("2026-10-26T09:00:00Z"), &upcoming, now).is_some());
        assert!(soon(&opening("2026-11-26T09:00:00Z"), &upcoming, now).is_none());

        let always = Dates {
            open: Some(Open::Always),
            due: None,
            late_due: None,
        };
        assert!(
            soon(&always, &open, now).is_some(),
            "no deadline, not submitted"
        );
        assert!(soon(&always, &item(Window::Open, true), now).is_none());
        assert!(soon(&always, &item(Window::Closed, false), now).is_none());
    }
}
