//! The course's policy for an assignment, over the file's (`…/policy`): dates,
//! edited field by field; and releasing results. Edits are database writes and
//! apply at once; they never build. What students see of each test is the
//! test's own (`@visibility`): there's nothing to edit here.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use pedagog_core::api::{Released, Unreleased};
use pedagog_core::recipe::policy::{
    Acceptance, AssignmentPolicy, DateEdits, Dates, Deadline, LateEdit, Open, PolicyEdits,
};
use pedagog_core::results::Results;
use pedagog_store::Assignment;
use pedagog_store::db::assignments as db;
use serde::Deserialize;
use time::OffsetDateTime;

use crate::assignments::find;
use crate::auth::CurrentUser;
use crate::courses::{Need, require};
use crate::error::{ApiError, internal, refused};
use crate::state::AppState;

/// An assignment's policy: the current build's file, and the course's edits.
pub struct Policy {
    pub file: AssignmentPolicy,
    pub course_dates: DateEdits,
    /// When results were released (RFC 3339).
    pub released_at: Option<String>,
    /// The current build's validation results, to list tests from.
    pub tests: Option<Results>,
    /// Students' own policies' dates, by user id: edits over the course's.
    pub students: std::collections::HashMap<i64, DateEdits>,
}

impl Policy {
    /// The dates in effect: the course's edits over the file's, field by field.
    pub fn dates(&self) -> Dates {
        Dates::merged(&self.file.dates, &self.course_dates)
    }

    /// `user`'s dates: their own over the course's, field by field.
    pub fn dates_for(&self, user: Option<i64>) -> Dates {
        let course = self.dates();
        match user.and_then(|u| self.students.get(&u)) {
            Some(own) => Dates::over(&course, own),
            None => course,
        }
    }

    /// Whether `user` has their own policy.
    pub fn own_policy(&self, user: i64) -> bool {
        self.students.contains_key(&user)
    }
}

fn bad_json(what: &str) -> impl Fn(serde_json::Error) -> ApiError + '_ {
    move |e| internal(what, e)
}

pub async fn policy_of(state: &AppState, a: &Assignment) -> Result<Policy, ApiError> {
    let build = match a.current_build_id {
        Some(b) => db::build_by_id(&state.pool, b)
            .await
            .map_err(|e| internal("reading the build", e))?,
        None => None,
    };
    let file = build
        .as_ref()
        .and_then(|b| b.policy.as_deref())
        .map(serde_json::from_str::<AssignmentPolicy>)
        .transpose()
        .map_err(bad_json("reading the assignment's policy"))?
        .unwrap_or_default();
    let tests = build
        .as_ref()
        .and_then(|b| b.results.as_deref())
        .and_then(|r| serde_json::from_str::<Results>(r).ok());
    let course = db::course_policy(&state.pool, a.id)
        .await
        .map_err(|e| internal("reading the course's policy", e))?;
    let students = pedagog_store::db::policies::of_assignment(&state.pool, a.id)
        .await
        .map_err(|e| internal("reading students' own policies", e))?
        .into_iter()
        .map(|d| {
            let own: PolicyEdits =
                serde_json::from_str(&d.policy).map_err(bad_json("reading a student's policy"))?;
            Ok((d.user_id, own.dates))
        })
        .collect::<Result<_, ApiError>>()?;
    let course_edits: PolicyEdits = serde_json::from_str(&course.policy_overrides)
        .map_err(bad_json("reading the course's policy"))?;
    Ok(Policy {
        file,
        course_dates: course_edits.dates,
        released_at: course.released_at,
        tests,
        students,
    })
}

/// A date or a date edit as text: a time, `always` or `none`.
fn text(v: Option<impl Into<String>>) -> Option<String> {
    v.map(Into::into)
}

/// The window in words: "open", "open, late", or why it's closed.
pub fn status_text(dates: &Dates, now: OffsetDateTime) -> String {
    match dates.acceptance(now) {
        Acceptance::OnTime => "open".to_owned(),
        Acceptance::Late => "open, late".to_owned(),
        Acceptance::Closed(why) => why,
    }
}

/// Each field's value in effect and where it comes from.
fn shown(p: &Policy) -> pedagog_core::api::PolicyShown {
    use pedagog_core::api::{DateField, DatesView, PolicyShown};
    let field = |course: Option<String>, file: Option<String>| match (course, file) {
        (Some(c), _) => Some(DateField {
            value: c,
            from: "course".into(),
        }),
        (None, Some(f)) => Some(DateField {
            value: f,
            from: "file".into(),
        }),
        (None, None) => None,
    };
    let (c, f) = (&p.course_dates, &p.file.dates);
    PolicyShown {
        open: field(text(c.open), text(f.open)),
        due: field(text(c.due), text(f.due)),
        late_due: field(text(c.late_due), text(f.late_due)),
        status: status_text(&p.dates(), OffsetDateTime::now_utc()),
        file: DatesView {
            open: text(f.open),
            due: text(f.due),
            late_due: text(f.late_due),
        },
    }
}

/// `GET …/policy`: the dates in effect, field by field (anyone in the course).
pub async fn show(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Member).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    Ok(Json(shown(&policy_of(&state, &a).await?)).into_response())
}

/// `PUT …/policy`: the course's date edits.
#[derive(Deserialize)]
pub struct PolicyBody {
    /// A time, or `always`.
    open: Option<String>,
    due: Option<String>,
    late_due: Option<String>,
}

/// Edit the course's dates: only the given fields change; the result, over
/// the file's, must be in order.
pub async fn set(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Json(body): Json<PolicyBody>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Manage).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let bad = |e: String| refused(StatusCode::BAD_REQUEST, e);
    let open = body.open.map(Open::try_from).transpose().map_err(bad)?;
    // A time, or `none`: no deadline, whatever the file says.
    let due = body.due.map(Deadline::try_from).transpose().map_err(bad)?;
    let late_due = body
        .late_due
        .map(LateEdit::try_from)
        .transpose()
        .map_err(bad)?;
    if open.is_none() && due.is_none() && late_due.is_none() {
        return Err(bad("give --open, --due or --late-due".to_owned()));
    }
    let file = policy_of(&state, &a).await?.file.dates;
    db::edit_policy_overrides(&state.pool, a.id, |old| {
        let mut edits: PolicyEdits = serde_json::from_str(old).map_err(|e| e.to_string())?;
        let dates = &mut edits.dates;
        dates.open = open.or(dates.open);
        dates.due = due.or(dates.due);
        dates.late_due = late_due.or(dates.late_due);
        Dates::merged(&file, dates)
            .checked()
            .map_err(|e| format!("those dates don't work: {e}"))?;
        serde_json::to_string(&edits).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| internal("saving the dates", e))?
    .map_err(bad)?;
    tracing::info!(by = current.user.id, %course, assignment = %slug, "dates set");
    Ok(Json(shown(&policy_of(&state, &a).await?)).into_response())
}

#[derive(Deserialize)]
pub struct ClearQuery {
    /// Comma-separated fields; all of them if absent.
    fields: Option<String>,
}

/// Drop some (or all) of the course's date edits; the file's apply again.
pub async fn clear(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Query(q): Query<ClearQuery>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Manage).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let fields: Vec<String> = match &q.fields {
        Some(f) => f.split(',').map(|s| s.trim().replace('-', "_")).collect(),
        None => vec!["open".into(), "due".into(), "late_due".into()],
    };
    if let Some(bad) = fields
        .iter()
        .find(|f| !matches!(f.as_str(), "open" | "due" | "late_due"))
    {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            format!("{bad:?} isn't a date: expected open, due or late_due"),
        ));
    }
    let file = policy_of(&state, &a).await?.file.dates;
    db::edit_policy_overrides(&state.pool, a.id, |old| {
        let mut edits: PolicyEdits = serde_json::from_str(old).map_err(|e| e.to_string())?;
        let dates = &mut edits.dates;
        for f in &fields {
            match f.as_str() {
                "open" => dates.open = None,
                "due" => dates.due = None,
                _ => dates.late_due = None,
            }
        }
        Dates::merged(&file, dates)
            .checked()
            .map_err(|e| format!("the dates left wouldn't work: {e}"))?;
        serde_json::to_string(&edits).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| internal("saving the dates", e))?
    .map_err(|e| refused(StatusCode::BAD_REQUEST, e))?;
    tracing::info!(by = current.user.id, %course, assignment = %slug, ?fields, "dates cleared");
    Ok(Json(shown(&policy_of(&state, &a).await?)).into_response())
}

/// Release results: `after_end` and `after_publish` fields show.
pub async fn release(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Manage).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let was = db::set_released(&state.pool, a.id, true)
        .await
        .map_err(|e| internal("releasing results", e))?;
    let told = if was {
        0
    } else {
        match crate::notices::queue_release(&state, &a).await {
            Ok(told) => told,
            // Undo, so that releasing again tells them.
            Err(e) => {
                let _ = db::set_released(&state.pool, a.id, false).await;
                return Err(internal("queueing release notices", e));
            }
        }
    };
    tracing::info!(by = current.user.id, %course, assignment = %slug, told, "results released");
    Ok(Json(Released {
        released: true,
        already: was,
        told,
    })
    .into_response())
}

/// Take a release back (students may already have seen the results).
pub async fn unrelease(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Manage).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let was = db::set_released(&state.pool, a.id, false)
        .await
        .map_err(|e| internal("taking the release back", e))?;
    tracing::info!(by = current.user.id, %course, assignment = %slug, "release taken back");
    Ok(Json(Unreleased {
        released: false,
        warning: was.then(|| "students may already have seen the released results".to_owned()),
    })
    .into_response())
}

/// Where the course's date edits differ from an uploaded file's dates.
pub fn date_diff(file: &Dates, course: &DateEdits) -> Vec<serde_json::Value> {
    let mut out = Vec::new();
    let mut check = |field: &str, c: Option<String>, f: Option<String>| {
        if let Some(c) = c
            && Some(&c) != f.as_ref()
        {
            out.push(serde_json::json!({ "field": field, "course": c, "file": f }));
        }
    };
    check("open", text(course.open), text(file.open));
    check("due", text(course.due), text(file.due));
    check("late_due", text(course.late_due), text(file.late_due));
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use pedagog_store::db::accounts::{self, Actor};
    use pedagog_store::{
        BuildSettings, CourseRole, Isolation, JoinSource, PlatformKind, ValidationStatus,
    };
    use sqlx::PgPool;

    use crate::testing::{delete, get, json, login, post, put_json, serve};

    const RESULTS: &str = r#"{"summary": {"score": 3, "total": 4}, "tests": [
        {"node": "t.py::test_push", "id": "push", "name": "push", "status": "pass", "score": 2, "max": 2,
         "visibility": {"score": "visible", "feedback": "visible", "stdout": "visible", "error": "visible"}},
        {"node": "t.py::test_stress", "name": "stress", "status": "fail", "score": 1, "max": 2,
         "visibility": {"score": "after_publish", "feedback": "hidden", "stdout": "hidden", "error": "hidden"}}]}"#;

    /// cop3502-f26 (prof teaching, ta grading, alice enrolled) with
    /// `linked-list` current: file due 2026-09-08, validated with RESULTS.
    pub(crate) async fn course(pool: &PgPool) -> sqlx::Result<()> {
        use pedagog_store::db::assignments::*;
        let prof = accounts::upsert_user(pool, "prof@ufl.edu", "").await?;
        accounts::create_course(pool, "cop3502-f26", "Prog 1", prof.id, &[prof.id]).await?;
        let me = Actor {
            id: prof.id,
            admin: false,
        };
        for (email, role) in [
            ("ta@ufl.edu", CourseRole::Grader),
            ("alice@ufl.edu", CourseRole::Student),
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
            isolation: Isolation::Process,
            egress: r#"{"mode":"deny"}"#.into(),
            submission: "{}".into(),
        };
        // Stored by an older build: its `results` block is still read (and ignored).
        let policy = r#"{"dates": {"open": "2026-09-01T00:00:00-04:00", "due": "2026-09-08T23:59:00-04:00"},
                         "results": {"visibility": {"error": "after_end"}}}"#;
        let b = start_build(
            pool,
            &NewBuild {
                assignment_id: a.id,
                upload_id: up.id,
                image_hash: "h",
                image_ref: "r",
                settings: &settings,
                policy,
                uploaded_by: None,
                rebuild_of: None,
            },
        )
        .await?;
        finish_build(pool, b, true, None).await?;
        start_validation(pool, b).await?;
        finish_validation(pool, b, ValidationStatus::Passed, Some(RESULTS), &[]).await?;
        Ok(())
    }

    pub(crate) const BASE: &str = "/courses/cop3502-f26/assignments/linked-list";

    #[sqlx::test(migrations = "../store/migrations")]
    async fn dates_are_edited_field_by_field_over_the_files(pool: PgPool) -> sqlx::Result<()> {
        course(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let shown = json(get(&format!("{url}{BASE}/policy"), &alice).await).await;
        assert_eq!(shown["due"]["from"], "file");
        assert!(
            shown["status"].as_str().unwrap().contains("closed"),
            "{shown}"
        );
        assert_eq!(shown["late_due"], serde_json::Value::Null);

        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let set = |token: String, body: serde_json::Value| {
            let url = url.clone();
            async move { put_json(&format!("{url}{BASE}/policy"), body, &token).await }
        };
        assert_eq!(
            set(ta, serde_json::json!({"due": "2999-01-01T00:00:00Z"}))
                .await
                .status(),
            403
        );
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let r = set(
            prof.clone(),
            serde_json::json!({"late_due": "2999-01-01T00:00:00Z"}),
        )
        .await;
        assert_eq!(r.status(), 200);
        let r = json(r).await;
        assert_eq!(
            (r["late_due"]["from"].as_str(), r["due"]["from"].as_str()),
            (Some("course"), Some("file"))
        );
        assert_eq!(r["status"], "open, late");
        let bad = set(
            prof.clone(),
            serde_json::json!({"due": "3000-01-01T00:00:00Z"}),
        )
        .await;
        assert_eq!(bad.status(), 400, "due after late_due");
        assert_eq!(
            set(prof.clone(), serde_json::json!({"due": "2026-09-08"}))
                .await
                .status(),
            400,
            "no offset"
        );

        let forever =
            json(set(prof.clone(), serde_json::json!({"late_due": "always"})).await).await;
        assert_eq!(
            (
                forever["late_due"]["value"].as_str(),
                forever["status"].as_str()
            ),
            (Some("always"), Some("open, late"))
        );
        assert_eq!(
            set(prof.clone(), serde_json::json!({"due": "always"}))
                .await
                .status(),
            400,
            "a due date can't be always"
        );

        let cleared =
            json(delete(&format!("{url}{BASE}/policy?fields=late-due"), &prof).await).await;
        assert_eq!(cleared["late_due"], serde_json::Value::Null);
        assert_eq!(
            delete(&format!("{url}{BASE}/policy?fields=nope"), &prof)
                .await
                .status(),
            400
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn releasing_shows_after_publish_and_undo_warns(pool: PgPool) -> sqlx::Result<()> {
        course(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let r = post(
            &format!("{url}{BASE}/release"),
            serde_json::json!({}),
            Some(&prof),
        )
        .await;
        assert_eq!(json(r).await["already"], false);
        let page = json(get(&format!("{url}{BASE}"), &prof).await).await;
        assert!(page["released_at"].is_string());
        let undo = json(delete(&format!("{url}{BASE}/release"), &prof).await).await;
        assert!(
            undo["warning"]
                .as_str()
                .unwrap()
                .contains("may already have seen")
        );
        let again = json(delete(&format!("{url}{BASE}/release"), &prof).await).await;
        assert_eq!(again["warning"], serde_json::Value::Null);
        Ok(())
    }

    fn dates(json: &str) -> Dates {
        serde_json::from_str(json).unwrap()
    }

    fn edits(json: &str) -> DateEdits {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn the_diff_lists_course_edits_the_file_disagrees_with() {
        let file = dates(r#"{"due": "2026-09-08T23:59:00-04:00"}"#);
        let course = edits(r#"{"due": "2026-09-10T23:59:00-04:00", "open": "always"}"#);
        let diff = date_diff(&file, &course);
        assert_eq!(diff.len(), 2);
        assert_eq!(diff[0]["field"], "open");
        assert_eq!(diff[0]["file"], serde_json::Value::Null);
        assert_eq!(diff[1]["course"], "2026-09-10T23:59:00-04:00");
        let same = edits(r#"{"due": "2026-09-08T23:59:00-04:00"}"#);
        assert!(date_diff(&file, &same).is_empty(), "the same as the file");
        assert!(date_diff(&file, &DateEdits::default()).is_empty());
    }
}
