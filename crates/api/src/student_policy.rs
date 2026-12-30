//! Students' own policies for an assignment (extensions, accommodations):
//! edits over the course's, group by group (the dates, the limits, the
//! workspace group), field by field. A time limit of their own may be a
//! multiplier of the course's (`1.5x`). Instructors and admins set them one at
//! a time or from a CSV; graders read them.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use pedagog_core::api::{PolicyImport, SkippedRow, StudentPolicyView};
use pedagog_core::recipe::policy::{
    DateEdits, Dates, Deadline, KEYS, Late, LateEdit, Open, PolicyEdits,
};
use pedagog_core::recipe::runtime::ParamEdits;
use pedagog_store::db::{accounts, policies as db};
use serde::Deserialize;

use crate::assignments::find;
use crate::auth::CurrentUser;
use crate::courses::{Need, require};
use crate::error::{ApiError, internal, refused};
use crate::policy::{Policy, key_texts, param_warnings, policy_of};
use crate::state::AppState;
use crate::users::valid_email;

/// `PUT …/policy/students/{email}`: one student's own policy: its dates as
/// text (a time, `always` to open, or `none` for a deadline), and limits by
/// key (`attempts`, `time_limit` as a length or a multiplier, …), and a
/// workspace platform's runtime params by name (`"params": {"terminal": false}`).
#[derive(Clone, Debug, Default, Deserialize)]
pub struct StudentPolicyBody {
    open: Option<String>,
    due: Option<String>,
    late_due: Option<String>,
    #[serde(default)]
    note: String,
    #[serde(default)]
    params: BTreeMap<String, serde_json::Value>,
    #[serde(flatten)]
    keys: BTreeMap<String, serde_json::Value>,
}

/// The edits asked for, if they read: dates, `(key, text)` limits and
/// runtime params (already checked against the assignment's).
pub fn edits_of(
    open: Option<&str>,
    due: Option<&str>,
    late_due: Option<&str>,
    keys: &[(String, String)],
    params: ParamEdits,
) -> Result<PolicyEdits, String> {
    let some = |s: Option<&str>| {
        s.map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let mut edits = PolicyEdits {
        dates: DateEdits {
            open: some(open).map(Open::try_from).transpose()?,
            due: some(due).map(Deadline::try_from).transpose()?,
            late_due: some(late_due).map(LateEdit::try_from).transpose()?,
        },
        ..Default::default()
    };
    for (k, v) in keys {
        edits.set_key(k, v)?;
    }
    edits.workspace.params = params;
    if edits == PolicyEdits::default() {
        return Err(format!(
            "give at least one of open, due, late_due, {} or a workspace param",
            KEYS.join(", ")
        ));
    }
    Ok(edits)
}

/// Whether a student's own deadline is now earlier than the course's.
pub fn earlier(course: &Dates, mine: &Dates) -> bool {
    let late_before = match (mine.late_due, course.late_due) {
        (Some(Late::At(x)), Some(Late::At(y))) => x < y,
        (Some(Late::At(_)), Some(Late::Always)) => true,
        _ => false,
    };
    matches!((mine.due, course.due), (Some(x), Some(y)) if x < y) || late_before
}

/// A CSV's rows (`email`, edits, note) and `(line, why)` for those skipped.
pub type Rows = (Vec<(String, PolicyEdits, String)>, Vec<(usize, String)>);

/// A students' own policy CSV: `email,open,due,late_due,note` and any of the
/// limit columns (`attempts`, `time_limit`, …), with a header; empty cells
/// leave that field to the course. Returns the rows and `(line, why)` skips.
pub fn parse_csv(text: &str) -> Result<Rows, String> {
    let mut reader = csv::ReaderBuilder::new()
        .flexible(true)
        .trim(csv::Trim::All)
        .from_reader(text.trim_start_matches('\u{feff}').as_bytes());
    let headers = reader
        .headers()
        .map_err(|e| format!("unreadable CSV: {e}"))?
        .clone();
    let find = |name: &str| headers.iter().position(|h| h.eq_ignore_ascii_case(name));
    let email = find("email").ok_or(
        "expected an `email` column, with `open`, `due`, `late_due`, `note` or a limit \
         (`attempts`, `time_limit`, …)",
    )?;
    let (open, due, late, note) = (find("open"), find("due"), find("late_due"), find("note"));
    let limits: Vec<(&str, usize)> = KEYS
        .iter()
        .filter_map(|&k| find(k).map(|c| (k, c)))
        .collect();
    let (mut rows, mut skipped) = (Vec::new(), Vec::new());
    for (i, row) in reader.records().enumerate() {
        let line = i + 2;
        let row = match row {
            Ok(r) => r,
            Err(e) => {
                skipped.push((line, format!("unreadable: {e}")));
                continue;
            }
        };
        let cell = |c: Option<usize>| c.and_then(|c| row.get(c)).filter(|s| !s.is_empty());
        let who = row.get(email).unwrap_or("").to_lowercase();
        let keys: Vec<(String, String)> = limits
            .iter()
            .filter_map(|&(k, c)| cell(Some(c)).map(|v| (k.to_owned(), v.to_owned())))
            .collect();
        match edits_of(cell(open), cell(due), cell(late), &keys, ParamEdits::new()) {
            Ok(e) => rows.push((who, e, cell(note).unwrap_or("").to_owned())),
            Err(why) => skipped.push((line, why)),
        }
    }
    Ok((rows, skipped))
}

/// What's wrong with `edits` as `user`'s own policy, if anything: the dates
/// over the course's must be in order, and only a workspace assignment takes
/// workspace settings.
fn check(p: &Policy, edits: &PolicyEdits) -> Result<(), String> {
    p.refuse_workspace(edits)?;
    Dates::over(&p.dates(), &edits.dates)
        .checked()
        .map(|_| ())
        .map_err(|e| format!("those dates don't work: {e}"))
}

fn view(d: &db::StudentPolicy, p: &Policy) -> Result<StudentPolicyView, ApiError> {
    let own: PolicyEdits =
        serde_json::from_str(&d.policy).map_err(|e| internal("reading a student's policy", e))?;
    let course = p.dates();
    let edits = &own.dates;
    Ok(StudentPolicyView {
        email: d.email.clone(),
        name: d.name.clone(),
        open: edits.open.map(String::from),
        due: edits.due.map(String::from),
        late_due: edits.late_due.map(String::from),
        note: d.note.clone(),
        set_by: d.set_by.clone(),
        set_at: d.set_at.clone(),
        earlier: earlier(&course, &Dates::over(&course, edits)),
        limits: KEYS
            .iter()
            .filter_map(|&k| own.key(k).map(|v| (k.to_owned(), v)))
            .collect(),
        params: own
            .workspace
            .params
            .iter()
            .map(|(k, v)| (k.clone(), v.to_string()))
            .collect(),
        fit: p.fit_of(d.user_id, &d.email, &d.name),
        warnings: Vec::new(),
    })
}

fn policy_json(edits: &PolicyEdits) -> Result<String, ApiError> {
    serde_json::to_string(edits).map_err(|e| internal("writing the policy", e))
}

/// `GET …/policy/students` (staff): who has their own policy.
pub async fn list(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::See).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let p = policy_of(&state, &a).await?;
    let rows = db::of_assignment(&state.pool, a.id)
        .await
        .map_err(|e| internal("reading students' policies", e))?;
    let out = rows
        .iter()
        .map(|d| view(d, &p))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Json(out).into_response())
}

/// A member of `course` by email, or "not found".
async fn member_id(state: &AppState, course: &str, email: &str) -> Result<i64, ApiError> {
    let found = accounts::find_members(&state.pool, course, email, 1)
        .await
        .map_err(|e| internal("finding the student", e))?;
    found
        .into_iter()
        .find(|m| m.user.email == email)
        .map(|m| m.user.id)
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, format!("{email} isn't in {course}")))
}

/// `PUT …/policy/students/{email}`: set a student's own policy (replacing any).
pub async fn set(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug, email)): Path<(String, String, String)>,
    Json(body): Json<StudentPolicyBody>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Manage).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let email = valid_email(&email)?;
    let user = member_id(&state, &access.course.id, &email).await?;
    let bad = |e: String| refused(StatusCode::BAD_REQUEST, e);
    let keys = key_texts(&body.keys).map_err(bad)?;
    let p = policy_of(&state, &a).await?;
    let edits = edits_of(
        body.open.as_deref(),
        body.due.as_deref(),
        body.late_due.as_deref(),
        &keys,
        p.param_edits(&body.params).map_err(bad)?,
    )
    .map_err(bad)?;
    check(&p, &edits).map_err(bad)?;
    db::set(
        &state.pool,
        a.id,
        user,
        &policy_json(&edits)?,
        &body.note,
        current.user.id,
    )
    .await
    .map_err(|e| internal("saving the policy", e))?;
    tracing::info!(by = current.user.id, %course, assignment = %slug, user, "student policy set");
    let p = policy_of(&state, &a).await?;
    let rows = db::of_assignment(&state.pool, a.id)
        .await
        .map_err(|e| internal("reading students' policies", e))?;
    let row = rows
        .iter()
        .find(|d| d.user_id == user)
        .ok_or_else(|| internal("reading the policy", "gone"))?;
    let mut out = view(row, &p)?;
    out.warnings = param_warnings(&p, Some(&edits.workspace.params));
    Ok(Json(out).into_response())
}

/// `DELETE …/policy/students/{email}`: back to the course's policy.
pub async fn clear(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug, email)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Manage).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let email = valid_email(&email)?;
    let user = member_id(&state, &access.course.id, &email).await?;
    let had = db::clear(&state.pool, a.id, user)
        .await
        .map_err(|e| internal("clearing the policy", e))?;
    tracing::info!(by = current.user.id, %course, assignment = %slug, user, had, "student policy cleared");
    Ok(Json(serde_json::json!({ "email": email, "cleared": had })).into_response())
}

#[derive(Deserialize)]
pub struct ImportQuery {
    #[serde(default)]
    dry_run: bool,
}

/// `POST …/policy/students/import` (CSV body): set many students' own
/// policies; with `dry_run`, only say what would happen. Either way, it says
/// whose time limit wouldn't fit their window.
pub async fn import(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Query(q): Query<ImportQuery>,
    body: Bytes,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::Manage).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let text = std::str::from_utf8(&body)
        .map_err(|_| refused(StatusCode::BAD_REQUEST, "the file isn't UTF-8 text"))?;
    let (rows, bad) = parse_csv(text).map_err(|e| refused(StatusCode::UNPROCESSABLE_ENTITY, e))?;
    let members: HashMap<String, (i64, String)> =
        accounts::members(&state.pool, &access.course.id, None, false)
            .await
            .map_err(|e| internal("reading the members", e))?
            .into_iter()
            .map(|m| (m.user.email.clone(), (m.user.id, m.user.name.clone())))
            .collect();
    let mut p = policy_of(&state, &a).await?;
    let had: std::collections::HashSet<i64> = p.students.keys().copied().collect();
    let mut out = PolicyImport {
        skipped: bad
            .into_iter()
            .map(|(line, why)| SkippedRow { line, why })
            .collect(),
        ..Default::default()
    };
    let mut todo = Vec::new();
    for (i, (email, edits, note)) in rows.into_iter().enumerate() {
        let line = i + 2;
        let Some((user, name)) = members.get(&email).cloned() else {
            out.skipped.push(SkippedRow {
                line,
                why: format!("{email} isn't in {course}"),
            });
            continue;
        };
        if let Err(e) = check(&p, &edits) {
            out.skipped.push(SkippedRow {
                line,
                why: format!("{email}: {e}"),
            });
            continue;
        }
        if had.contains(&user) {
            out.replaced += 1;
        } else {
            out.set += 1;
        }
        // What their policy would be, for the fit check.
        p.students.insert(user, edits.clone());
        out.fit.extend(p.fit_of(user, &email, &name));
        todo.push((user, edits, note));
    }
    out.skipped.sort_by_key(|s| s.line);
    if !q.dry_run {
        for (user, edits, note) in &todo {
            db::set(
                &state.pool,
                a.id,
                *user,
                &policy_json(edits)?,
                note,
                current.user.id,
            )
            .await
            .map_err(|e| internal("saving the policy", e))?;
        }
        tracing::info!(by = current.user.id, %course, assignment = %slug, set = out.set, replaced = out.replaced, "student policies imported");
    }
    Ok(Json(out).into_response())
}

#[cfg(test)]
mod tests {
    use sqlx::PgPool;

    use super::*;
    use crate::policy::tests::{BASE, course};
    use crate::testing::{delete, get, json, login, post_csv, put_json, serve};

    #[test]
    fn a_policy_csv_reads_each_row_and_reports_the_bad_ones() {
        let csv = "email,due,late_due,note\n\
                   A@ufl.edu,2026-10-22T23:59:00Z,,DRC\n\
                   b@ufl.edu,,,\n\
                   c@ufl.edu,soon,,\n\
                   d@ufl.edu,none,,no deadline\n";
        let (rows, skipped) = parse_csv(csv).unwrap();
        let emails: Vec<&str> = rows.iter().map(|r| r.0.as_str()).collect();
        assert_eq!(emails, ["a@ufl.edu", "d@ufl.edu"]);
        assert_eq!(rows[1].1.dates.due, Some(Deadline::None));
        assert_eq!(rows[0].2, "DRC");
        assert_eq!(skipped.iter().map(|s| s.0).collect::<Vec<_>>(), [3, 4]);
        assert!(parse_csv("name\nx\n").is_err(), "no email column");
    }

    #[test]
    fn a_policy_csv_reads_the_limit_columns() {
        let csv = "email,time_limit,attempts,warnings,note\n\
                   a@ufl.edu,1.5x,,,DRC 1.5x\n\
                   b@ufl.edu,,2,\"10m,2m\",\n\
                   c@ufl.edu,soon,,,\n";
        let (rows, skipped) = parse_csv(csv).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].1.key("time_limit").as_deref(), Some("1.5x"));
        assert_eq!(
            rows[0].1.key("attempts"),
            None,
            "an empty cell follows the course"
        );
        assert_eq!(rows[1].1.key("attempts").as_deref(), Some("2"));
        assert_eq!(rows[1].1.key("warnings").as_deref(), Some("10m,2m"));
        assert_eq!(skipped.len(), 1);
        assert!(skipped[0].1.starts_with("time_limit:"), "{:?}", skipped[0]);
    }

    #[test]
    fn own_deadlines_earlier_than_the_courses_are_flagged() {
        let d = |due: &str| Dates {
            due: Some(pedagog_core::recipe::policy::Instant::try_from(due.to_owned()).unwrap()),
            ..Default::default()
        };
        assert!(earlier(
            &d("2026-10-22T00:00:00Z"),
            &d("2026-10-20T00:00:00Z")
        ));
        assert!(!earlier(
            &d("2026-10-22T00:00:00Z"),
            &d("2026-10-24T00:00:00Z")
        ));
        let late = |l: Late| Dates {
            late_due: Some(l),
            ..d("2026-10-20T00:00:00Z")
        };
        let at = |s: &str| {
            Late::At(pedagog_core::recipe::policy::Instant::try_from(s.to_owned()).unwrap())
        };
        assert!(
            earlier(&late(Late::Always), &late(at("2026-10-25T00:00:00Z"))),
            "late work taken always outlasts any time"
        );
        assert!(!earlier(
            &late(at("2026-10-25T00:00:00Z")),
            &late(Late::Always)
        ));
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_students_own_due_date_reopens_it_for_them_alone(pool: PgPool) -> sqlx::Result<()> {
        course(&pool).await?;
        let (url, outbox) = serve(pool.clone()).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let page = json(get(&format!("{url}{BASE}"), &alice).await).await;
        assert_eq!(page["window"], "closed", "the file's due date has passed");

        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let mine = format!("{url}{BASE}/policy/students/alice@ufl.edu");
        let body = serde_json::json!({ "due": "2999-01-01T00:00:00Z", "note": "DRC" });
        assert_eq!(
            put_json(&mine, body.clone(), &ta).await.status(),
            403,
            "graders read only"
        );
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let bad = serde_json::json!({ "due": "2999-01-01T00:00:00Z", "late_due": "2998-01-01T00:00:00Z" });
        assert_eq!(
            put_json(&mine, bad, &prof).await.status(),
            400,
            "late before due"
        );
        let set = json(put_json(&mine, body, &prof).await).await;
        assert_eq!(
            (set["due"].as_str(), set["earlier"].as_bool()),
            (Some("2999-01-01T00:00:00Z"), Some(false))
        );

        let page = json(get(&format!("{url}{BASE}"), &alice).await).await;
        assert_eq!(page["window"], "open", "her own due date");
        let list = json(get(&format!("{url}{BASE}/policy/students"), &ta).await).await;
        assert_eq!(list[0]["note"], "DRC");

        let preview = json(
            post_csv(
                &format!("{url}{BASE}/policy/students/import?dry_run=true"),
                &prof,
                "email,due\nalice@ufl.edu,2999-02-01T00:00:00Z\nzed@ufl.edu,2999-02-01T00:00:00Z\n",
            )
            .await,
        )
        .await;
        assert_eq!(
            (
                preview["set"].as_u64(),
                preview["replaced"].as_u64(),
                preview["skipped"][0]["line"].as_u64()
            ),
            (Some(0), Some(1), Some(3))
        );

        let cleared = json(delete(&mine, &prof).await).await;
        assert_eq!(cleared["cleared"], true);
        let page = json(get(&format!("{url}{BASE}"), &alice).await).await;
        assert_eq!(page["window"], "closed", "back to the course's");

        // The course can take the file's deadline away.
        let r = put_json(
            &format!("{url}{BASE}/policy"),
            serde_json::json!({ "due": "none" }),
            &prof,
        )
        .await;
        let dates = json(r).await;
        assert_eq!(
            (
                dates["due"]["value"].as_str(),
                dates["due"]["from"].as_str()
            ),
            (Some("none"), Some("course"))
        );
        let page = json(get(&format!("{url}{BASE}"), &alice).await).await;
        assert_eq!(page["window"], "open", "no deadline");
        Ok(())
    }
}
