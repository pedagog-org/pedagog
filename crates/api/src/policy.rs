//! The course's policy for an assignment, over the file's (`…/policy`): dates
//! and limits (attempts, counting and, for workspace assignments, the
//! workspace group), edited field by field; and releasing results. Edits are
//! database writes and apply at once; they never build. What students see of
//! each test is the test's own (`@visibility`): there's nothing to edit here.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use pedagog_core::api::{
    Attempts, FitWarning, ParamSetting, PolicyShown, Released, Setting, Unreleased,
};
use pedagog_core::clock::Clock;
use pedagog_core::recipe::platform::PlatformKind;
use pedagog_core::recipe::policy::{
    Acceptance, AssignmentPolicy, DateEdits, Dates, Deadline, KEYS, LateEdit, Open, PolicyEdits,
    Rules, spoken, workspace_key,
};
use pedagog_core::recipe::runtime::{self, ParamEdits, RuntimeParam};
use pedagog_core::results::Results;
use pedagog_core::view::which_counts_said;
use pedagog_store::db::assignments as db;
use pedagog_store::{Assignment, CourseRole};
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
    pub course: PolicyEdits,
    /// A workspace assignment: its current build's platform, or a file with
    /// a workspace group.
    pub workspace: bool,
    /// When results were released (RFC 3339).
    pub released_at: Option<String>,
    /// The current build's validation results, to list tests from.
    pub tests: Option<Results>,
    /// Without them, some graded run's results on the current build: the
    /// same tests, to read their score visibility from.
    pub graded: Option<Results>,
    /// Students' own policies, by user id: edits over the course's.
    pub students: HashMap<i64, PolicyEdits>,
    /// The current build's runtime params, in the recipe's order.
    pub params: Vec<RuntimeParam>,
}

impl Policy {
    /// Runtime param edits from a request body (`{"file_uploads": true}`),
    /// each checked against its param's kind; nulls are left out.
    pub fn param_edits(
        &self,
        body: &BTreeMap<String, serde_json::Value>,
    ) -> Result<ParamEdits, String> {
        let body: Vec<_> = body.iter().filter(|(_, v)| !v.is_null()).collect();
        if body.is_empty() {
            return Ok(ParamEdits::new());
        }
        if !self.workspace {
            return Err(WORKSPACE_ONLY.to_owned());
        }
        body.into_iter()
            .map(|(name, v)| {
                let p = self
                    .params
                    .iter()
                    .find(|p| p.name == *name)
                    .ok_or_else(|| {
                        let names: Vec<&str> =
                            self.params.iter().map(|p| p.name.as_str()).collect();
                        format!(
                            "{name:?} isn't one of this assignment's workspace params ({})",
                            if names.is_empty() {
                                "it has none".to_owned()
                            } else {
                                names.join(", ")
                            }
                        )
                    })?;
                let text = match v {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Number(n) => n.to_string(),
                    serde_json::Value::Bool(b) => b.to_string(),
                    _ => return Err(format!("{name}: expected text, a number or true or false")),
                };
                let value = p.kind.parse(&text).map_err(|e| format!("{name}: {e}"))?;
                Ok((name.clone(), value))
            })
            .collect()
    }

    /// The dates in effect: the course's edits over the file's, field by field.
    pub fn dates(&self) -> Dates {
        Dates::merged(&self.file.dates, &self.course.dates)
    }

    /// `user`'s dates: their own over the course's, field by field.
    pub fn dates_for(&self, user: Option<i64>) -> Dates {
        let own = user.and_then(|u| self.students.get(&u));
        Dates::layered(&self.file.dates, &self.course.dates, own.map(|o| &o.dates))
    }

    /// `user`'s limits: their own, then the course's, then the file's.
    pub fn rules_for(&self, user: Option<i64>) -> Rules {
        let own = user.and_then(|u| self.students.get(&u));
        Rules::of(&self.file, &self.course, own)
    }

    /// `user`'s attempts at an upload assignment, `used` of their limit
    /// (`None`: unlimited, or a workspace assignment).
    pub fn attempts_for(&self, user: i64, used: i64) -> Option<Attempts> {
        if self.workspace {
            return None;
        }
        Attempts::of(self.rules_for(Some(user)).attempts, used)
    }

    /// Whether `user`'s counting picks by score (`which_attempt_counts: highest`; in a
    /// workspace also `which_submission_counts`).
    pub fn highest_for(&self, user: Option<i64>) -> bool {
        self.rules_for(user).counting().by_score(self.workspace)
    }

    /// Whether the student `user` may be told which submission counts: under
    /// highest, once results are released, or before that once every score
    /// they're graded on is visible to them (read from the validation results,
    /// else a graded run's, else unknown), as which counts would otherwise
    /// tell them about the hidden tests.
    pub fn which_counts_shown(&self, user: Option<i64>) -> bool {
        !self.highest_for(user)
            || which_counts_said(
                self.tests.as_ref().or(self.graded.as_ref()),
                self.dates_for(user).ended(OffsetDateTime::now_utc()),
                self.released_at.is_some(),
            )
    }

    /// What `user`'s submissions list says about the tests behind its
    /// scores, from the same results (`None` without any).
    pub fn scores_note(&self, user: Option<i64>) -> Option<pedagog_core::view::ScoresNote> {
        let results = self.tests.as_ref().or(self.graded.as_ref())?;
        Some(pedagog_core::view::ScoresNote::of(
            results,
            self.dates_for(user).ended(OffsetDateTime::now_utc()),
            self.released_at.is_some(),
        ))
    }

    /// `user`'s clock: their window and time limit.
    pub fn clock_for(&self, user: Option<i64>) -> Clock {
        let own = user.and_then(|u| self.students.get(&u));
        Clock::layered(&self.file, &self.course, own)
    }

    /// Whether `user`'s time limit doesn't fit their window, said for staff.
    pub fn fit_of(&self, user: i64, email: &str, name: &str) -> Option<FitWarning> {
        if !self.workspace {
            return None;
        }
        self.clock_for(Some(user)).misfit().map(|m| FitWarning {
            email: email.to_owned(),
            name: name.to_owned(),
            limit: spoken(m.limit),
            window: spoken(m.window),
        })
    }

    /// Whether `user` has their own policy.
    pub fn own_policy(&self, user: i64) -> bool {
        self.students.contains_key(&user)
    }

    /// Workspace settings on an assignment without them.
    pub fn refuse_workspace(&self, edits: &PolicyEdits) -> Result<(), String> {
        if edits.has_workspace() && !self.workspace {
            Err(WORKSPACE_ONLY.to_owned())
        } else {
            Ok(())
        }
    }
}

const WORKSPACE_ONLY: &str =
    "time limits and the other workspace settings are only for workspace assignments";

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
    let graded = match (&tests, build.as_ref()) {
        (None, Some(b)) => pedagog_store::db::submissions::graded_results_on(&state.pool, b.id)
            .await
            .map_err(|e| internal("reading a graded run", e))?
            .and_then(|r| serde_json::from_str::<Results>(&r).ok()),
        _ => None,
    };
    let workspace = file.workspace.is_some()
        || build
            .as_ref()
            .and_then(|b| b.settings.as_ref())
            .is_some_and(|s| s.platform == PlatformKind::Workspace);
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
            Ok((d.user_id, own))
        })
        .collect::<Result<_, ApiError>>()?;
    let course_edits: PolicyEdits = serde_json::from_str(&course.policy_overrides)
        .map_err(bad_json("reading the course's policy"))?;
    let params = build
        .as_ref()
        .and_then(|b| b.runtime_params.as_deref())
        .map(serde_json::from_str::<Vec<RuntimeParam>>)
        .transpose()
        .map_err(bad_json("reading the build's runtime params"))?
        .unwrap_or_default();
    Ok(Policy {
        file,
        course: course_edits,
        workspace,
        released_at: course.released_at,
        tests,
        graded,
        students,
        params,
    })
}

/// What staff should know about the runtime params in effect for the course,
/// or with `own`, for one student: `web_preview` getting around their limits.
pub fn param_warnings(p: &Policy, own: Option<&ParamEdits>) -> Vec<String> {
    runtime::web_preview_note(&runtime::layered(
        &p.params,
        &p.course.workspace.params,
        own,
    ))
    .into_iter()
    .collect()
}

/// The runtime params in effect for the course, and where each comes from.
fn shown_params(p: &Policy) -> Vec<ParamSetting> {
    runtime::layered(&p.params, &p.course.workspace.params, None)
        .into_iter()
        .map(|(rp, value, from)| ParamSetting {
            name: rp.name.clone(),
            label: rp.label.clone(),
            group: rp.group.clone(),
            info: rp.info.clone(),
            kind: rp.kind.clone(),
            value: value.to_string(),
            from: from.as_str().to_owned(),
            file: rp.file_value().to_string(),
        })
        .collect()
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

/// The limits a request body sets, as `(key, text)`: strings, numbers and
/// booleans (nulls are left out); anything but a policy key is refused.
pub fn key_texts(
    body: &BTreeMap<String, serde_json::Value>,
) -> Result<Vec<(String, String)>, String> {
    body.iter()
        .filter(|(_, v)| !v.is_null())
        .map(|(k, v)| {
            if !KEYS.contains(&k.as_str()) {
                return Err(format!(
                    "{k:?} isn't a policy setting: expected open, due, late_due or one of {}",
                    KEYS.join(", ")
                ));
            }
            let text = match v {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                _ => return Err(format!("{k}: expected text, a number or true or false")),
            };
            Ok((k.clone(), text))
        })
        .collect()
}

/// The limits shown: attempts and counting, and the workspace group for a
/// workspace assignment.
fn shown_keys(workspace: bool) -> impl Iterator<Item = &'static str> {
    KEYS.into_iter()
        .filter(move |k| workspace || !workspace_key(k))
}

/// Each field's value in effect and where it comes from; `fit` for staff.
fn shown(p: &Policy, fit: Vec<FitWarning>) -> PolicyShown {
    use pedagog_core::api::{DateField, DatesView};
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
    let (c, f) = (&p.course.dates, &p.file.dates);
    let (rules, defaults) = (p.rules_for(None), Rules::default());
    let limits = shown_keys(p.workspace)
        .map(|k| Setting {
            key: k.to_owned(),
            value: rules.key(k),
            from: if p.course.key(k).is_some() {
                "course"
            } else if p.file.key(k).is_some() {
                "file"
            } else {
                "default"
            }
            .to_owned(),
            file: p.file.key(k).unwrap_or_else(|| defaults.key(k)),
        })
        .collect();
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
        limits,
        workspace: p.workspace,
        resources: p
            .file
            .workspace
            .as_ref()
            .and_then(|w| w.resources.as_ref())
            .map(ToString::to_string),
        params: shown_params(p),
        fit,
        warnings: Vec::new(),
    }
}

/// The course's students whose time limit won't fit their window.
pub async fn misfits(
    state: &AppState,
    course: &str,
    p: &Policy,
) -> Result<Vec<FitWarning>, ApiError> {
    if !p.workspace {
        return Ok(Vec::new());
    }
    let students =
        pedagog_store::db::accounts::members(&state.pool, course, Some(CourseRole::Student), false)
            .await
            .map_err(|e| internal("reading the students", e))?;
    Ok(students
        .iter()
        .filter_map(|m| p.fit_of(m.user.id, &m.user.email, &m.user.name))
        .collect())
}

/// The policy as `role` may see it: staff also get the fit warnings and,
/// after a save, the warnings about the params then in effect.
async fn reply(
    state: &AppState,
    course: &str,
    role: Option<CourseRole>,
    a: &Assignment,
    saved: bool,
) -> Result<Response, ApiError> {
    let p = policy_of(state, a).await?;
    let fit = if role == Some(CourseRole::Student) {
        Vec::new()
    } else {
        misfits(state, course, &p).await?
    };
    let mut out = shown(&p, fit);
    if saved {
        out.warnings = param_warnings(&p, None);
    }
    Ok(Json(out).into_response())
}

/// `GET …/policy`: the dates and limits in effect, field by field (anyone in
/// the course; staff also see whose time limit won't fit their window).
pub async fn show(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Member).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    reply(&state, &access.course.id, access.role, &a, false).await
}

/// `PUT …/policy`: the course's edits: dates as text, limits by key
/// (`attempts`, `time_limit`, …) as text, numbers or booleans, and a workspace
/// platform's runtime params by name (`"params": {"file_uploads": true}`).
#[derive(Deserialize)]
pub struct PolicyBody {
    /// A time, or `always`.
    open: Option<String>,
    due: Option<String>,
    late_due: Option<String>,
    #[serde(default)]
    params: BTreeMap<String, serde_json::Value>,
    #[serde(flatten)]
    keys: BTreeMap<String, serde_json::Value>,
}

/// Edit the course's policy: only the given fields change; the dates, over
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
    let keys = key_texts(&body.keys).map_err(bad)?;
    let mut asked = PolicyEdits::default();
    for (k, v) in &keys {
        asked.set_key(k, v).map_err(bad)?;
    }
    let p = policy_of(&state, &a).await?;
    asked.workspace.params = p.param_edits(&body.params).map_err(bad)?;
    let params = asked.workspace.params.clone();
    if open.is_none() && due.is_none() && late_due.is_none() && keys.is_empty() && params.is_empty()
    {
        return Err(bad(format!(
            "give --open, --due, --late-due, a limit ({}) or a workspace param",
            KEYS.join(", ")
        )));
    }
    p.refuse_workspace(&asked).map_err(bad)?;
    if let Some(problem) = asked.course_problem() {
        return Err(bad(problem));
    }
    let file = p.file.dates;
    db::edit_policy_overrides(&state.pool, a.id, |old| {
        let mut edits: PolicyEdits = serde_json::from_str(old).map_err(|e| e.to_string())?;
        let dates = &mut edits.dates;
        dates.open = open.or(dates.open);
        dates.due = due.or(dates.due);
        dates.late_due = late_due.or(dates.late_due);
        Dates::merged(&file, dates)
            .checked()
            .map_err(|e| format!("those dates don't work: {e}"))?;
        for (k, v) in &keys {
            edits.set_key(k, v)?;
        }
        edits.workspace.params.extend(params.clone());
        serde_json::to_string(&edits).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| internal("saving the policy", e))?
    .map_err(bad)?;
    tracing::info!(by = current.user.id, %course, assignment = %slug, "policy set");
    reply(&state, &access.course.id, access.role, &a, true).await
}

#[derive(Deserialize)]
pub struct ClearQuery {
    /// Comma-separated fields; all of them if absent.
    fields: Option<String>,
}

/// Drop some (or all) of the course's edits; the file's apply again.
pub async fn clear(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Query(q): Query<ClearQuery>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Manage).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let dates = ["open", "due", "late_due"];
    let fields: Vec<String> = match &q.fields {
        Some(f) => f.split(',').map(|s| s.trim().replace('-', "_")).collect(),
        None => dates
            .iter()
            .chain(KEYS.iter())
            .chain(&["params"])
            .map(|&s| s.to_owned())
            .collect(),
    };
    // `params` drops every runtime param's edit; `params.<name>` one.
    let param = |f: &str| f == "params" || f.strip_prefix("params.").is_some_and(|n| !n.is_empty());
    if let Some(bad) = fields
        .iter()
        .find(|f| !dates.contains(&f.as_str()) && !KEYS.contains(&f.as_str()) && !param(f))
    {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            format!(
                "{bad:?} isn't a policy field: expected open, due, late_due, params.<name> or \
                 one of {}",
                KEYS.join(", ")
            ),
        ));
    }
    let file = policy_of(&state, &a).await?.file.dates;
    db::edit_policy_overrides(&state.pool, a.id, |old| {
        let mut edits: PolicyEdits = serde_json::from_str(old).map_err(|e| e.to_string())?;
        for f in &fields {
            match f.as_str() {
                "open" => edits.dates.open = None,
                "due" => edits.dates.due = None,
                "late_due" => edits.dates.late_due = None,
                "params" => edits.workspace.params.clear(),
                k => match k.strip_prefix("params.") {
                    Some(name) => {
                        edits.workspace.params.remove(name);
                    }
                    None => {
                        edits.clear_key(k);
                    }
                },
            }
        }
        Dates::merged(&file, &edits.dates)
            .checked()
            .map_err(|e| format!("the dates left wouldn't work: {e}"))?;
        serde_json::to_string(&edits).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| internal("saving the policy", e))?
    .map_err(|e| refused(StatusCode::BAD_REQUEST, e))?;
    tracing::info!(by = current.user.id, %course, assignment = %slug, ?fields, "policy cleared");
    reply(&state, &access.course.id, access.role, &a, true).await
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

    use crate::testing::{delete, get, json, login, post, post_csv, put_json, serve};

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
            isolation: Isolation::Isolated,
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
        start_validation(pool, b).await?;
        finish_validation(pool, b, ValidationStatus::Passed, Some(RESULTS), &[]).await?;
        Ok(())
    }

    pub(crate) const BASE: &str = "/courses/cop3502-f26/assignments/linked-list";
    pub(crate) const EXAM: &str = "/courses/cop3502-f26/assignments/exam";

    /// [`course`], with bob enrolled too and `exam`: a workspace assignment
    /// open 09:00–11:00 one day far off, with a 60-minute limit and 2 attempts.
    pub(crate) async fn exam(pool: &PgPool) -> sqlx::Result<()> {
        use pedagog_store::db::assignments::*;
        course(pool).await?;
        let prof = accounts::upsert_user(pool, "prof@ufl.edu", "").await?;
        let bob = accounts::upsert_user(pool, "bob@ufl.edu", "").await?;
        let me = Actor {
            id: prof.id,
            admin: false,
        };
        accounts::add_member(
            pool,
            "cop3502-f26",
            bob.id,
            CourseRole::Student,
            JoinSource::Manual,
            me,
        )
        .await?
        .unwrap();
        let a = upsert_assignment(pool, "cop3502-f26", "exam", "Exam").await?;
        let up = record_upload(pool, a.id, "tree2", "k2", 1).await?;
        let settings = BuildSettings {
            platform: PlatformKind::Workspace,
            isolation: Isolation::Isolated,
            egress: r#"{"mode":"deny"}"#.into(),
            submission: "{}".into(),
        };
        let policy = r#"{"dates": {"open": "2999-01-01T09:00:00Z", "due": "2999-01-01T11:00:00Z"},
                         "attempts": 2, "workspace": {"time_limit": "60m"}}"#;
        let b = start_build(
            pool,
            &NewBuild {
                assignment_id: a.id,
                upload_id: up.id,
                image_hash: "h2",
                image_ref: "r2",
                session_image_ref: None,
                settings: &settings,
                policy,
                runtime_params: EXAM_PARAMS,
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

    /// `exam`'s runtime params: file transfer (off) and the terminal, which
    /// the file turns off.
    const EXAM_PARAMS: &str = r#"[
        {"name": "file_uploads", "type": "bool", "label": "Uploads", "group": "File transfer", "default": false},
        {"name": "file_downloads", "type": "bool", "label": "Downloads", "group": "File transfer", "default": false},
        {"name": "terminal", "type": "bool", "label": "Terminal", "default": true, "file": false}]"#;

    fn param<'a>(shown: &'a serde_json::Value, name: &str) -> (&'a str, &'a str, &'a str) {
        let p = shown["params"]
            .as_array()
            .and_then(|l| l.iter().find(|p| p["name"] == name))
            .unwrap_or(&serde_json::Value::Null);
        let s = |k: &str| p[k].as_str().unwrap_or("");
        (s("value"), s("from"), s("file"))
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn runtime_params_layer_over_the_files(pool: PgPool) -> sqlx::Result<()> {
        exam(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let policy = format!("{url}{EXAM}/policy");
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let shown = json(get(&policy, &prof).await).await;
        let names: Vec<&str> = shown["params"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["name"].as_str())
            .collect();
        assert_eq!(
            names,
            ["file_uploads", "file_downloads", "terminal"],
            "the recipe's order"
        );
        assert_eq!(shown["params"][0]["group"], "File transfer");
        assert_eq!(shown["params"][0]["type"], "bool");
        assert_eq!(param(&shown, "file_uploads"), ("false", "default", "false"));
        assert_eq!(param(&shown, "terminal"), ("false", "file", "false"));

        let set = json(
            put_json(
                &policy,
                serde_json::json!({"params": {"file_uploads": true, "terminal": "true"}}),
                &prof,
            )
            .await,
        )
        .await;
        assert_eq!(param(&set, "file_uploads"), ("true", "course", "false"));
        assert_eq!(param(&set, "terminal"), ("true", "course", "false"));
        assert_eq!(param(&set, "file_downloads"), ("false", "default", "false"));

        // Alice's own: no terminal, whatever the course says.
        let mine = format!("{url}{EXAM}/policy/students/alice@ufl.edu");
        let own = json(
            put_json(
                &mine,
                serde_json::json!({"params": {"terminal": false}}),
                &prof,
            )
            .await,
        )
        .await;
        assert_eq!(own["params"]["terminal"], "false");
        let (state, _) = crate::testing::state(pool.clone());
        let a = find(&state, "cop3502-f26", "exam").await.unwrap();
        let p = policy_of(&state, &a).await.unwrap();
        let alice = accounts::upsert_user(&pool, "alice@ufl.edu", "").await?;
        let env = |user: Option<i64>| {
            let own = user.and_then(|u| p.students.get(&u));
            runtime::session_env(
                &p.params,
                &p.course.workspace.params,
                own.map(|o| &o.workspace.params),
            )
        };
        let pair = |k: &str, v: &str| (k.to_owned(), v.to_owned());
        assert_eq!(
            env(Some(alice.id)),
            [
                pair("PEDAGOG_PARAM_FILE_UPLOADS", "true"),
                pair("PEDAGOG_PARAM_FILE_DOWNLOADS", "false"),
                pair("PEDAGOG_PARAM_TERMINAL", "false"),
            ]
        );
        assert_eq!(env(None)[2], pair("PEDAGOG_PARAM_TERMINAL", "true"));

        // Back to the file's: one param, then all of them.
        let one = json(delete(&format!("{policy}?fields=params.terminal"), &prof).await).await;
        assert_eq!(param(&one, "terminal"), ("false", "file", "false"));
        assert_eq!(param(&one, "file_uploads").1, "course");
        let all = json(delete(&format!("{policy}?fields=params"), &prof).await).await;
        assert_eq!(param(&all, "file_uploads"), ("false", "default", "false"));
        Ok(())
    }

    /// [`exam`], its build's params with `web_preview` and `record_terminals`
    /// added (the recipe's defaults: off and on).
    async fn exam_with_preview(pool: &PgPool) -> sqlx::Result<()> {
        exam(pool).await?;
        let params = EXAM_PARAMS.replacen(
            "]",
            r#", {"name": "web_preview", "type": "bool", "label": "Web preview", "default": false},
                {"name": "record_terminals", "type": "bool", "label": "Terminal records", "default": true}]"#,
            1,
        );
        sqlx::query(
            "UPDATE assignment_builds SET runtime_params = $1::jsonb \
             WHERE id = (SELECT current_build_id FROM assignments WHERE slug = 'exam')",
        )
        .bind(params)
        .execute(pool)
        .await?;
        Ok(())
    }

    fn warnings(v: &serde_json::Value) -> Vec<&str> {
        v["warnings"]
            .as_array()
            .map(|w| w.iter().filter_map(|w| w.as_str()).collect())
            .unwrap_or_default()
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn saves_warn_when_web_preview_gets_around_a_limit(pool: PgPool) -> sqlx::Result<()> {
        exam_with_preview(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let policy = format!("{url}{EXAM}/policy");
        let shown = json(get(&policy, &prof).await).await;
        assert_eq!(param(&shown, "web_preview"), ("false", "default", "false"));
        assert!(shown.get("warnings").is_none(), "{shown}");

        let on = json(
            put_json(
                &policy,
                serde_json::json!({"params": {"web_preview": true}}),
                &prof,
            )
            .await,
        )
        .await;
        let said = warnings(&on);
        assert_eq!(said.len(), 1, "{on}");
        assert!(
            said[0].starts_with("the course's policy turns Web preview on, so students"),
            "{}",
            said[0]
        );
        for limit in [
            "Downloads off (`file_downloads`)",
            "Uploads off (`file_uploads`)",
            "Terminal off (`terminal`)",
            "Terminal records on (`record_terminals`)",
        ] {
            assert!(said[0].contains(limit), "{limit} in {}", said[0]);
        }
        // Any save says it while it's in effect; reading the policy doesn't.
        let dated = json(
            put_json(
                &policy,
                serde_json::json!({"due": "2999-01-01T10:30:00Z"}),
                &prof,
            )
            .await,
        )
        .await;
        assert_eq!(warnings(&dated), said);
        assert!(
            json(get(&policy, &prof).await)
                .await
                .get("warnings")
                .is_none()
        );

        // A student's own: the values in effect for them.
        let alice = format!("{url}{EXAM}/policy/students/alice@ufl.edu");
        let own = json(
            put_json(
                &alice,
                serde_json::json!({"params": {"file_downloads": true, "terminal": true}}),
                &prof,
            )
            .await,
        )
        .await;
        let theirs = warnings(&own);
        assert_eq!(theirs.len(), 1, "{own}");
        assert!(theirs[0].contains("Uploads off (`file_uploads`)"));
        assert!(!theirs[0].contains("`file_downloads`") && !theirs[0].contains("`terminal`"));
        let bob = format!("{url}{EXAM}/policy/students/bob@ufl.edu");
        let off = json(
            put_json(
                &bob,
                serde_json::json!({"params": {"web_preview": false}}),
                &prof,
            )
            .await,
        )
        .await;
        assert!(off.get("warnings").is_none(), "{off}");
        let mine = json(
            put_json(
                &bob,
                serde_json::json!({"params": {"web_preview": true}}),
                &prof,
            )
            .await,
        )
        .await;
        assert!(
            warnings(&mine)[0].starts_with("this student's own policy turns Web preview on"),
            "{mine}"
        );
        let listed = json(get(&format!("{url}{EXAM}/policy/students"), &prof).await).await;
        assert!(
            listed
                .as_array()
                .unwrap()
                .iter()
                .all(|d| d.get("warnings").is_none()),
            "only after a save"
        );

        // Nothing left to get around, or web_preview back to the file's: no warning.
        let none = json(
            put_json(
                &policy,
                serde_json::json!({"params": {"file_uploads": true, "file_downloads": true,
                    "terminal": true, "record_terminals": false}}),
                &prof,
            )
            .await,
        )
        .await;
        assert!(none.get("warnings").is_none(), "{none}");
        let back = json(delete(&format!("{policy}?fields=params"), &prof).await).await;
        assert_eq!(param(&back, "web_preview"), ("false", "default", "false"));
        assert!(back.get("warnings").is_none(), "{back}");
        let again = json(
            put_json(
                &policy,
                serde_json::json!({"params": {"web_preview": true}}),
                &prof,
            )
            .await,
        )
        .await;
        assert_eq!(warnings(&again).len(), 1);
        let cleared =
            json(delete(&format!("{policy}?fields=params.file_uploads"), &prof).await).await;
        assert_eq!(warnings(&cleared).len(), 1, "a clear is a save too");
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn runtime_param_edits_are_refused_unless_they_fit(pool: PgPool) -> sqlx::Result<()> {
        exam(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let exam = format!("{url}{EXAM}/policy");
        for (path, body, why) in [
            (
                &exam,
                serde_json::json!({"params": {"terminal": "maybe"}}),
                "terminal: \"maybe\" isn't true or false",
            ),
            (
                &exam,
                serde_json::json!({"params": {"shell": "zsh"}}),
                "\"shell\" isn't one of this assignment's workspace params (file_uploads, file_downloads, terminal)",
            ),
            (
                &exam,
                serde_json::json!({"params": {"terminal": [true]}}),
                "terminal: expected text, a number or true or false",
            ),
            (
                &format!("{url}{BASE}/policy"),
                serde_json::json!({"params": {"terminal": false}}),
                WORKSPACE_ONLY,
            ),
            (
                &format!("{exam}/students/alice@ufl.edu"),
                serde_json::json!({"params": {"file_uploads": 1}}),
                "file_uploads: \"1\" isn't true or false",
            ),
        ] {
            let r = put_json(path, body, &prof).await;
            assert_eq!(r.status(), 400, "{why}");
            assert_eq!(json(r).await["error"], why);
        }
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let r = put_json(
            &exam,
            serde_json::json!({"params": {"terminal": true}}),
            &ta,
        )
        .await;
        assert_eq!(r.status(), 403, "graders read only");
        Ok(())
    }

    fn limit<'a>(shown: &'a serde_json::Value, key: &str) -> &'a serde_json::Value {
        shown["limits"]
            .as_array()
            .and_then(|l| l.iter().find(|s| s["key"] == key))
            .unwrap_or(&serde_json::Value::Null)
    }

    fn fit_emails(shown: &serde_json::Value) -> Vec<String> {
        shown["fit"]
            .as_array()
            .map(|f| {
                f.iter()
                    .filter_map(|w| w["email"].as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_edit_equal_to_the_file_is_kept(pool: PgPool) -> sqlx::Result<()> {
        exam(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let policy = format!("{url}{EXAM}/policy");
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let set = json(
            put_json(
                &policy,
                serde_json::json!({"attempts": "2", "warnings": "15m,5m,1m"}),
                &prof,
            )
            .await,
        )
        .await;
        for key in ["attempts", "warnings"] {
            assert_eq!(
                (
                    limit(&set, key)["from"].as_str(),
                    limit(&set, key)["value"] == limit(&set, key)["file"]
                ),
                (Some("course"), true),
                "{key}: the same value, still an edit (it stays if the file changes)"
            );
        }
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn limits_layer_over_the_files_and_misfits_are_named(pool: PgPool) -> sqlx::Result<()> {
        exam(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let policy = format!("{url}{EXAM}/policy");
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let shown = json(get(&policy, &alice).await).await;
        assert_eq!(shown["workspace"], true);
        assert_eq!(
            (
                limit(&shown, "time_limit")["value"].as_str(),
                limit(&shown, "time_limit")["from"].as_str()
            ),
            (Some("60m"), Some("file"))
        );
        assert_eq!(limit(&shown, "attempts")["value"], "2");
        assert_eq!(
            (
                limit(&shown, "warnings")["value"].as_str(),
                limit(&shown, "warnings")["from"].as_str()
            ),
            (Some("15m,5m,1m"), Some("default"))
        );

        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        assert_eq!(
            put_json(&policy, serde_json::json!({"time_limit": "90m"}), &ta)
                .await
                .status(),
            403,
            "graders read only"
        );
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let set = json(
            put_json(
                &policy,
                serde_json::json!({"time_limit": "90m", "attempts": "unlimited", "which_attempt_counts": "highest", "pausable": true}),
                &prof,
            )
            .await,
        )
        .await;
        assert_eq!(
            (
                limit(&set, "time_limit")["value"].as_str(),
                limit(&set, "time_limit")["from"].as_str(),
                limit(&set, "time_limit")["file"].as_str()
            ),
            (Some("90m"), Some("course"), Some("60m"))
        );
        assert_eq!(limit(&set, "attempts")["value"], "unlimited");
        assert_eq!(limit(&set, "pausable")["value"], "true");
        assert!(fit_emails(&set).is_empty(), "90 minutes fit in two hours");
        for (body, why) in [
            (
                serde_json::json!({"time_limit": "1.5x"}),
                "a course's limit isn't a multiplier",
            ),
            (serde_json::json!({"warnings": "soon"}), "not a length"),
            (serde_json::json!({"duration": "90m"}), "not a key"),
            (serde_json::json!({"attempts": 0}), "at least one"),
        ] {
            assert_eq!(put_json(&policy, body, &prof).await.status(), 400, "{why}");
        }

        // Alice's own limit is 1.5× the course's: 135 minutes won't fit.
        let mine = format!("{url}{EXAM}/policy/students/alice@ufl.edu");
        let own = json(
            put_json(
                &mine,
                serde_json::json!({"time_limit": "1.5x", "note": "DRC"}),
                &prof,
            )
            .await,
        )
        .await;
        assert_eq!(own["limits"]["time_limit"], "1.5x");
        assert_eq!(own["fit"]["limit"], "2 hours 15 minutes");
        assert_eq!(own["fit"]["window"], "2 hours");
        let staff = json(get(&policy, &ta).await).await;
        assert_eq!(fit_emails(&staff), ["alice@ufl.edu"]);
        let hers = json(get(&policy, &alice).await).await;
        assert!(
            fit_emails(&hers).is_empty(),
            "students aren't told who doesn't fit"
        );

        // The multiplier follows the course's limit; a fixed length doesn't.
        let bob = format!("{url}{EXAM}/policy/students/bob@ufl.edu");
        assert_eq!(
            put_json(&bob, serde_json::json!({"time_limit": "3h"}), &prof)
                .await
                .status(),
            200
        );
        let shorter =
            json(put_json(&policy, serde_json::json!({"time_limit": "60m"}), &prof).await).await;
        assert_eq!(
            fit_emails(&shorter),
            ["bob@ufl.edu"],
            "alice's 90 minutes fit now"
        );

        // His own close widens his window.
        assert_eq!(
            put_json(
                &bob,
                serde_json::json!({"time_limit": "3h", "due": "2999-01-01T12:30:00Z"}),
                &prof
            )
            .await
            .status(),
            200
        );
        let cleared =
            json(delete(&format!("{policy}?fields=time_limit,attempts"), &prof).await).await;
        assert_eq!(
            (
                limit(&cleared, "time_limit")["value"].as_str(),
                limit(&cleared, "time_limit")["from"].as_str()
            ),
            (Some("60m"), Some("file"))
        );
        assert_eq!(limit(&cleared, "attempts")["from"], "file");
        assert_eq!(
            limit(&cleared, "which_attempt_counts")["from"],
            "course",
            "only those named"
        );
        assert!(fit_emails(&cleared).is_empty(), "{cleared}");
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_course_sets_and_clears_its_snapshot_limit(pool: PgPool) -> sqlx::Result<()> {
        exam(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let policy = format!("{url}{EXAM}/policy");
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let shown = json(get(&policy, &prof).await).await;
        assert_eq!(
            (
                limit(&shown, "snapshot_limit")["value"].as_str(),
                limit(&shown, "snapshot_limit")["from"].as_str()
            ),
            (Some("200MB"), Some("default"))
        );
        let set =
            json(put_json(&policy, serde_json::json!({"snapshot_limit": "1GB"}), &prof).await)
                .await;
        assert_eq!(
            (
                limit(&set, "snapshot_limit")["value"].as_str(),
                limit(&set, "snapshot_limit")["from"].as_str()
            ),
            (Some("1GB"), Some("course"))
        );
        assert_eq!(
            put_json(
                &policy,
                serde_json::json!({"snapshot_limit": "lots"}),
                &prof
            )
            .await
            .status(),
            400,
            "not a size"
        );
        let cleared = json(delete(&format!("{policy}?fields=snapshot_limit"), &prof).await).await;
        assert_eq!(limit(&cleared, "snapshot_limit")["value"], "200MB");
        assert_eq!(limit(&cleared, "snapshot_limit")["from"], "default");
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn workspace_settings_are_refused_on_an_upload_assignment(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        course(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let policy = format!("{url}{BASE}/policy");
        let shown = json(get(&policy, &prof).await).await;
        assert_eq!(shown["workspace"], false);
        let keys: Vec<&str> = shown["limits"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|s| s["key"].as_str())
            .collect();
        assert_eq!(
            keys,
            ["attempts", "which_attempt_counts"],
            "attempts are for every assignment"
        );
        let r = put_json(&policy, serde_json::json!({"time_limit": "90m"}), &prof).await;
        assert_eq!(r.status(), 400);
        assert!(
            json(r).await["error"]
                .as_str()
                .unwrap_or_default()
                .contains("workspace")
        );
        let set = json(put_json(&policy, serde_json::json!({"attempts": 3}), &prof).await).await;
        assert_eq!(
            (
                limit(&set, "attempts")["value"].as_str(),
                limit(&set, "attempts")["from"].as_str()
            ),
            (Some("3"), Some("course"))
        );
        let mine = format!("{url}{BASE}/policy/students/alice@ufl.edu");
        assert_eq!(
            put_json(&mine, serde_json::json!({"time_limit": "1.5x"}), &prof)
                .await
                .status(),
            400
        );
        let own = json(put_json(&mine, serde_json::json!({"attempts": "4"}), &prof).await).await;
        assert_eq!(own["limits"]["attempts"], "4");
        assert_eq!(own["fit"], serde_json::Value::Null);
        let csv = "email,time_limit\nalice@ufl.edu,90m\n";
        let r = json(
            post_csv(
                &format!("{url}{BASE}/policy/students/import?dry_run=true"),
                &prof,
                csv,
            )
            .await,
        )
        .await;
        assert!(
            r["skipped"][0]["why"]
                .as_str()
                .unwrap_or_default()
                .contains("workspace"),
            "{r}"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_import_names_whose_limit_wont_fit(pool: PgPool) -> sqlx::Result<()> {
        exam(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let csv = "email,time_limit,attempts,note\nalice@ufl.edu,2.5x,,DRC\nbob@ufl.edu,1.5x,3,\n";
        let import = format!("{url}{EXAM}/policy/students/import");
        let dry = json(post_csv(&format!("{import}?dry_run=true"), &prof, csv).await).await;
        assert_eq!(
            (dry["set"].as_u64(), dry["skipped"].as_array().map(Vec::len)),
            (Some(2), Some(0))
        );
        assert_eq!(
            fit_emails(&dry),
            ["alice@ufl.edu"],
            "150 minutes won't fit; 90 will"
        );
        let list = json(get(&format!("{url}{EXAM}/policy/students"), &prof).await).await;
        assert_eq!(list, serde_json::json!([]), "a dry run changes nothing");
        json(post_csv(&import, &prof, csv).await).await;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let list = json(get(&format!("{url}{EXAM}/policy/students"), &ta).await).await;
        let bob = list
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["email"] == "bob@ufl.edu")
            .unwrap();
        assert_eq!(
            bob["limits"],
            serde_json::json!({"attempts": "3", "time_limit": "1.5x"})
        );
        Ok(())
    }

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
