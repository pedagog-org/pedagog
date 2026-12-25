//! What the `pedagog` command asks for through the daemon, with the
//! session's token and its student's permissions (types in `core::api`):
//!
//! - `POST /api/session/end` ([`EndSession`]): the student ends the
//!   session's attempt, as they could from the app; after a submit of this
//!   attempt's, it's recorded as Submit and end;
//! - `GET /api/session/attempts`: [`SessionAttempts`], every attempt of
//!   theirs at the assignment and its submissions;
//! - `GET /api/session/results[?submission=N]`: [`MyResults`], as
//!   `…/my-results` gives them.
//!
//! Each needs a live session (401 otherwise); off (404) unless
//! `PEDAGOG_SESSIONS` turns sessions on.

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use pedagog_core::api::{AttemptSummary, EndSession, MyResults, SessionAttempts, SessionView};
use pedagog_core::recipe::limits::Limit;
use pedagog_store::Assignment;
use pedagog_store::db::assignments as builds_db;
use pedagog_store::db::sessions::{self as db, Context, EndedHow};
use pedagog_store::db::submissions as subs_db;

use crate::error::{ApiError, internal, refused};
use crate::files::holder;
use crate::results::ShowQuery;
use crate::sessions::{hosts, rfc3339};
use crate::state::AppState;

/// The live session whose daemon holds the request's token.
async fn live(state: &AppState, headers: &HeaderMap) -> Result<Context, ApiError> {
    hosts(state)?;
    Ok(holder(state, headers).await?.live()?.c)
}

async fn assignment(state: &AppState, c: &Context) -> Result<Assignment, ApiError> {
    builds_db::assignment_by_id(&state.pool, c.attempt.assignment_id)
        .await
        .map_err(|e| internal("reading the assignment", e))?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, "this assignment is gone"))
}

fn limit(l: Limit) -> Option<u32> {
    match l {
        Limit::Unlimited => None,
        Limit::Max(n) => Some(n),
    }
}

/// `POST /api/session/end`.
pub async fn end(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Option<Json<EndSession>>,
) -> Result<Json<SessionView>, ApiError> {
    let c = live(&state, &headers).await?;
    let how = match body.and_then(|Json(b)| b.submitted) {
        Some(id) if submitted_in(&state, &c, id).await? => EndedHow::SubmitEnd,
        _ => EndedHow::Student,
    };
    crate::sessions::end_own(&state, &c, how).await?;
    let session = c
        .session
        .as_ref()
        .map(|s| s.id)
        .ok_or_else(|| internal("reading the session", "an attempt without one"))?;
    let c = crate::sessions::context(&state, session).await?;
    Ok(Json(
        crate::sessions::view(&state, hosts(&state)?, &c).await?,
    ))
}

/// Submission `id` is one of attempt `c`'s.
async fn submitted_in(state: &AppState, c: &Context, id: i64) -> Result<bool, ApiError> {
    Ok(subs_db::get_submission(&state.pool, id)
        .await
        .map_err(|e| internal("reading the submission", e))?
        .is_some_and(|s| s.attempt_id == Some(c.attempt.id)))
}

/// `GET /api/session/attempts`.
pub async fn attempts(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<SessionAttempts>, ApiError> {
    let c = live(&state, &headers).await?;
    let a = assignment(&state, &c).await?;
    let user = c.attempt.user_id;
    let rules = crate::files::rules(&c)?;
    let listed = db::attempts_of(&state.pool, a.id, user)
        .await
        .map_err(|e| internal("reading your attempts", e))?;
    let mut rows = crate::submissions::rows_of(&state, &a, user, false).await?;
    let attempts = listed
        .into_iter()
        .map(|t| {
            let (mine, rest) = rows
                .drain(..)
                .partition(|(attempt, _)| *attempt == Some(t.attempt.id));
            rows = rest;
            AttemptSummary {
                number: t.attempt.number,
                current: t.attempt.id == c.attempt.id,
                state: t.attempt.state.to_string(),
                started_at: t.attempt.ready_ms.and_then(rfc3339),
                ended_at: t.attempt.ended_ms.and_then(rfc3339),
                ended_how: t.attempt.ended_how.map(|h| h.to_string()),
                submissions: mine.into_iter().map(|(_, r)| r).collect(),
            }
        })
        .collect();
    Ok(Json(SessionAttempts {
        attempts,
        attempts_limit: limit(rules.attempts),
        submissions_per_attempt: limit(rules.submissions_per_attempt),
        which_attempt_counts: rules.which_attempt_counts,
        which_submission_counts: rules.which_submission_counts,
    }))
}

/// `GET /api/session/results[?submission=N]`.
pub async fn results(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(q): Query<ShowQuery>,
) -> Result<Json<MyResults>, ApiError> {
    let c = live(&state, &headers).await?;
    let a = assignment(&state, &c).await?;
    Ok(Json(
        crate::results::mine_of(&state, &a, c.attempt.user_id, q.submission).await?,
    ))
}

#[cfg(test)]
mod tests {
    use pedagog_store::db::sessions as store;
    use sqlx::PgPool;

    use crate::files::tests::{alices_session, jobs_recorded};

    async fn ask(
        method: reqwest::Method,
        url: &str,
        token: &str,
        body: Option<serde_json::Value>,
    ) -> (u16, serde_json::Value) {
        let mut r = reqwest::Client::new()
            .request(method, url)
            .bearer_auth(token);
        if let Some(b) = body {
            r = r
                .header("content-type", "application/json")
                .body(b.to_string());
        }
        let r = r.send().await.unwrap();
        let status = r.status().as_u16();
        (status, r.json().await.unwrap_or_default())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn the_command_reads_attempts_and_results_then_submits_and_ends(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        use reqwest::Method;
        let policy = serde_json::json!({
            "attempts": 2,
            "workspace": {"submissions_per_attempt": 3, "which_submission_counts": "highest"},
        });
        let (url, id) = alices_session(&pool, Some(policy)).await;
        let t = "daemon-token";
        let attempt = store::session(&pool, id).await?.unwrap().attempt.id;
        let (status, said) = ask(Method::GET, &format!("{url}/session/results"), t, None).await;
        assert_eq!(
            (status, said["error"].as_str()),
            (404, Some("no submissions yet"))
        );

        let sub = jobs_recorded(&pool, attempt).await;
        let (status, all) = ask(Method::GET, &format!("{url}/session/attempts"), t, None).await;
        assert_eq!(status, 200, "{all}");
        assert_eq!(all["attempts_limit"], 2);
        assert_eq!(all["submissions_per_attempt"], 3);
        assert_eq!(all["which_attempt_counts"], "latest");
        assert_eq!(all["which_submission_counts"], "highest");
        let first = &all["attempts"][0];
        assert_eq!(
            (&first["number"], &first["current"], &first["state"]),
            (&1.into(), &true.into(), &"running".into()),
            "{first}"
        );
        assert_eq!(first["submissions"][0]["id"], sub);

        let (status, mine) = ask(
            Method::GET,
            &format!("{url}/session/results?submission={sub}"),
            t,
            None,
        )
        .await;
        assert_eq!((status, &mine["submission"]), (200, &sub.into()), "{mine}");
        let (status, _) = ask(
            Method::GET,
            &format!("{url}/session/results?submission={}", sub + 99),
            t,
            None,
        )
        .await;
        assert_eq!(status, 404, "only theirs");
        let (status, _) = ask(
            Method::GET,
            &format!("{url}/session/attempts"),
            "nope",
            None,
        )
        .await;
        assert_eq!(status, 401);

        let end = format!("{url}/session/end");
        let body = serde_json::json!({ "submitted": sub });
        let (status, view) = ask(Method::POST, &end, t, Some(body)).await;
        assert_eq!(status, 200, "{view}");
        assert_eq!(
            (&view["state"], &view["ended_how"]),
            (&"ended".into(), &"submit_end".into())
        );
        let (status, _) = ask(Method::POST, &end, t, None).await;
        assert_eq!(status, 401, "the session has stopped");
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn ending_without_a_submit_of_this_attempts_is_the_students_end(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (url, _) = alices_session(&pool, None).await;
        let body = serde_json::json!({ "submitted": 12345 });
        let (status, view) = ask(
            reqwest::Method::POST,
            &format!("{url}/session/end"),
            "daemon-token",
            Some(body),
        )
        .await;
        assert_eq!((status, &view["ended_how"]), (200, &"student".into()));
        Ok(())
    }
}
