//! The public HTTP surface: login, logout and who am I here; users, courses
//! and members in their modules.
//!
//! `POST /auth/start {email}` always answers the same, so it doesn't reveal
//! who's registered. `POST /auth/finish {email, code, client}` opens a
//! session: a cookie for the web, a token in the body for hammer.

use axum::Router;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::http::header::SET_COOKIE;
use axum::response::{AppendHeaders, IntoResponse, Json, Response};
use axum::routing::{delete, get, post, put};
use pedagog_store::db::accounts as db;
use pedagog_store::{CourseRole, SessionKind};
use serde::Deserialize;

use crate::auth::{COOKIE_NAME, CurrentUser, Login, open_session};
use crate::error::{ApiError, internal, refused, unauthorized};
use crate::state::AppState;
use crate::{
    assignments, courses, files, members, notices, policy, registries, registry_calls, results,
    sessions, submissions, users,
};
use pedagog_core::api::{Me, MyCourse};

/// The service: the REST api under `/api`, and the web UI (when its files are
/// configured) everywhere else.
pub fn router(state: AppState) -> anyhow::Result<Router> {
    let web = state
        .config
        .web_dir
        .as_deref()
        .map(crate::web::router)
        .transpose()?;
    // The internal endpoints are on their own listener ([`internal_router`]); here,
    // where the public route reaches, they don't exist.
    let app = Router::new()
        .route(
            "/internal/{*rest}",
            axum::routing::any(|| async { refused(StatusCode::NOT_FOUND, "no such endpoint") }),
        )
        .nest("/api", api(state));
    Ok(match web {
        Some(web) => app.fallback_service(web),
        None => app,
    })
}

/// The in-cluster service, on its own port (`PEDAGOG_INTERNAL_LISTEN_ADDR`)
/// that no public route reaches: Traefik's ForwardAuth for session hosts.
pub fn internal_router(state: AppState) -> Router {
    Router::new()
        .route("/internal/forward-auth", get(crate::sessions::forward_auth))
        .with_state(state)
}

/// The largest manifest a daemon sends (about 100,000 files).
const MANIFEST_BODY: usize = 32 << 20;
/// A terminal record: its output (capped by policy, 10MB by default) and,
/// always in full, its commands and programs.
const RECORD_BODY: usize = 64 << 20;

fn api(state: AppState) -> Router {
    let max_upload = state.config.max_upload_bytes;
    let testing = if state.config.dev_sign_in {
        Router::new()
            .route("/dev/users", get(crate::dev::users))
            .route("/dev/sign-in", post(crate::dev::sign_in))
    } else {
        Router::new()
    };
    testing
        .route("/healthz", get(|| async { "ok" }))
        .route("/auth/start", post(start))
        .route("/auth/finish", post(finish))
        .route("/auth/logout", post(logout))
        .route("/me", get(me))
        .route("/me/name", axum::routing::put(my_name))
        .route("/me/courses", get(crate::student::home))
        .route(
            "/client-errors",
            post(crate::client_errors::report)
                .layer(DefaultBodyLimit::max(crate::client_errors::MAX_BODY)),
        )
        .route("/users", get(users::list))
        .route("/users/{query}", get(users::show))
        .route("/users/{email}/role", put(users::set_role))
        .route("/users/{email}/sessions", delete(users::sign_out))
        .route("/registries", get(registries::list))
        .route("/registries/{id}/enable", post(registries::enable))
        .route("/registries/{id}/upgrade", post(registries::upgrade))
        .route("/registries/{id}/disable", post(registries::disable))
        .route("/registries/{id}/versions", post(registry_calls::versions))
        .route("/registries/{id}/lock", post(registry_calls::lock))
        .route("/registries/{id}/signals", post(registry_calls::signals))
        .route("/courses", get(courses::list).post(courses::create))
        .route(
            "/courses/{course}",
            get(courses::show).patch(courses::rename),
        )
        .route(
            "/courses/{course}/assignments",
            get(assignments::list)
                .post(assignments::upload)
                .layer(DefaultBodyLimit::max(max_upload)),
        )
        .route(
            "/courses/{course}/assignments/{slug}",
            get(assignments::show),
        )
        .route(
            "/courses/{course}/assignments/{slug}/builds",
            get(assignments::builds),
        )
        .route(
            "/courses/{course}/assignments/{slug}/builds/{build}",
            get(assignments::build),
        )
        .route(
            "/courses/{course}/assignments/{slug}/builds/{build}/log",
            get(assignments::log),
        )
        .route(
            "/courses/{course}/assignments/{slug}/builds/{build}/current",
            post(assignments::make_current),
        )
        .route(
            "/courses/{course}/assignments/{slug}/submissions",
            get(submissions::list)
                .post(submissions::submit)
                .layer(DefaultBodyLimit::max(max_upload)),
        )
        .route("/courses/{course}/submissions/{id}", get(submissions::show))
        .route(
            "/courses/{course}/submissions/{id}/download",
            get(submissions::download),
        )
        .route(
            "/courses/{course}/submissions/{id}/regrade",
            post(results::regrade_one),
        )
        .route(
            "/courses/{course}/assignments/{slug}/export.csv",
            get(crate::exports::export_csv),
        )
        .route(
            "/courses/{course}/assignments/{slug}/download",
            get(crate::exports::download_all),
        )
        .route(
            "/courses/{course}/assignments/{slug}/regrade",
            post(results::regrade_assignment),
        )
        .route(
            "/courses/{course}/submissions/{id}/activate/undo",
            post(results::undo_activation),
        )
        .route(
            "/courses/{course}/submissions/{id}/counted-at",
            put(results::retime),
        )
        .route(
            "/courses/{course}/assignments/{slug}/results/{email}/history",
            get(results::history),
        )
        .route(
            "/courses/{course}/submissions/{id}/activate",
            post(results::activate).delete(results::deactivate),
        )
        .route(
            "/courses/{course}/assignments/{slug}/results",
            get(results::list),
        )
        .route(
            "/courses/{course}/assignments/{slug}/results/{query}",
            get(results::show),
        )
        .route(
            "/courses/{course}/assignments/{slug}/my-results",
            get(results::mine),
        )
        .route(
            "/courses/{course}/assignments/{slug}/notify",
            post(notices::notify),
        )
        .route(
            "/courses/{course}/assignments/{slug}/policy",
            get(policy::show).put(policy::set).delete(policy::clear),
        )
        .route(
            "/courses/{course}/assignments/{slug}/events",
            get(crate::events::stream),
        )
        .route(
            "/courses/{course}/assignments/{slug}/release",
            post(policy::release).delete(policy::unrelease),
        )
        .route(
            "/courses/{course}/assignments/{slug}/policy/students",
            get(crate::student_policy::list),
        )
        .route(
            "/courses/{course}/assignments/{slug}/policy/students/import",
            post(crate::student_policy::import),
        )
        .route(
            "/courses/{course}/assignments/{slug}/policy/students/{email}",
            axum::routing::put(crate::student_policy::set).delete(crate::student_policy::clear),
        )
        .route("/courses/{course}/members", get(members::list))
        .route("/courses/{course}/members/import", post(members::import))
        .route(
            "/courses/{course}/members/{query}/name",
            axum::routing::put(members::rename),
        )
        .route(
            "/courses/{course}/members/{query}",
            get(members::show).put(members::add).delete(members::remove),
        )
        .route(
            "/courses/{course}/assignments/{assignment}/sessions",
            post(sessions::start),
        )
        .route(
            "/courses/{course}/assignments/{assignment}/sessions/mine",
            get(sessions::mine),
        )
        .route("/courses/{course}/sessions/{id}/open", post(sessions::open))
        .route(
            "/courses/{course}/sessions/{id}/end",
            post(sessions::end_either),
        )
        .route("/courses/{course}/sessions/{id}/time", post(sessions::time))
        .route("/courses/{course}/sessions/{id}/stop", post(sessions::stop))
        .route(
            "/courses/{course}/sessions/{id}/continue",
            post(sessions::resume),
        )
        .route(
            "/courses/{course}/sessions/{id}/restart",
            post(sessions::restart),
        )
        .route(
            "/courses/{course}/attempts/{id}/files",
            delete(files::delete),
        )
        .route("/session/heartbeat", post(sessions::heartbeat))
        .route("/session/end", post(crate::command::end))
        .route("/session/attempts", get(crate::command::attempts))
        .route("/session/results", get(crate::command::results))
        .route("/session/stream", get(sessions::stream))
        .route(
            "/session/snapshots",
            get(files::list)
                .post(files::upload)
                .layer(DefaultBodyLimit::max(MANIFEST_BODY)),
        )
        .route(
            "/session/submissions",
            post(files::submit).layer(DefaultBodyLimit::max(MANIFEST_BODY)),
        )
        .route("/session/snapshots/{id}", get(files::show))
        .route(
            "/session/snapshots/{id}/blobs/{sha256}",
            get(files::get_blob),
        )
        .route("/session/checkpoint", get(files::checkpoint))
        .route(
            "/session/record",
            get(crate::records::get)
                .put(crate::records::put)
                .layer(DefaultBodyLimit::max(RECORD_BODY)),
        )
        .route("/session/blobs/{sha256}", put(files::put_blob))
        .fallback(|| async { refused(StatusCode::NOT_FOUND, "no such api endpoint") })
        .layer(axum::middleware::from_fn(crate::auth::require_web_header))
        .layer(axum::middleware::map_response(
            crate::error::friendly_rejections,
        ))
        .with_state(state)
}

#[derive(Deserialize)]
struct StartBody {
    email: String,
}

async fn start(
    State(state): State<AppState>,
    Json(body): Json<StartBody>,
) -> Result<Response, ApiError> {
    let email = body.email.trim();
    if !email.contains('@') {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "that isn't an email address",
        ));
    }
    state
        .auth
        .start(&state, email)
        .await
        .map_err(|e| internal("sending a login code", e))?;
    let reply = serde_json::json!({
        "message": "If this email is registered, a login code is on its way."
    });
    Ok((StatusCode::ACCEPTED, Json(reply)).into_response())
}

#[derive(Deserialize)]
struct FinishBody {
    email: String,
    code: String,
    /// `web` (a cookie) or `cli` (a token in the reply).
    #[serde(default = "default_client")]
    client: String,
}

fn default_client() -> String {
    "web".to_owned()
}

async fn finish(
    State(state): State<AppState>,
    Json(body): Json<FinishBody>,
) -> Result<Response, ApiError> {
    let kind: SessionKind = body
        .client
        .parse()
        .map_err(|_| refused(StatusCode::BAD_REQUEST, "client must be web or cli"))?;
    let login = state
        .auth
        .finish(&state, body.email.trim(), &body.code)
        .await
        .map_err(|e| internal("checking a login code", e))?;
    let user = match login {
        Login::Ok(user) => user,
        Login::Wrong { left } => {
            return Err(unauthorized(format!(
                "wrong code; {left} {} left",
                if left == 1 { "try" } else { "tries" }
            )));
        }
        Login::Void => {
            return Err(unauthorized(
                "no valid code for this email: ask for a new one",
            ));
        }
    };
    let token = open_session(&state, &user, kind)
        .await
        .map_err(|e| internal("opening a session", e))?;
    tracing::info!(user = user.id, %kind, "logged in");
    let me = crate::users::view(&user);
    Ok(match kind {
        SessionKind::Cli => Json(serde_json::json!({ "token": token, "user": me })).into_response(),
        SessionKind::Web => web_login(&state, &token, &me),
    })
}

/// A web login's reply: the session cookie and who they are.
pub(crate) fn web_login(
    state: &AppState,
    token: &str,
    me: &pedagog_core::api::UserView,
) -> Response {
    let secure = if state.config.cookie_secure {
        "; Secure"
    } else {
        ""
    };
    let max_age = state.config.limits.web_session.as_secs();
    let cookie =
        format!("{COOKIE_NAME}={token}; HttpOnly; SameSite=Lax; Path=/; Max-Age={max_age}{secure}");
    (
        AppendHeaders([(SET_COOKIE, cookie)]),
        Json(serde_json::json!({ "user": me })),
    )
        .into_response()
}

async fn logout(State(state): State<AppState>, current: CurrentUser) -> Result<Response, ApiError> {
    db::delete_session(&state.pool, &current.token_hash)
        .await
        .map_err(|e| internal("ending the session", e))?;
    let clear = format!("{COOKIE_NAME}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0");
    Ok((StatusCode::NO_CONTENT, AppendHeaders([(SET_COOKIE, clear)])).into_response())
}

/// Your preferred name: only you set it.
async fn my_name(
    State(state): State<AppState>,
    current: CurrentUser,
    Json(body): Json<pedagog_core::api::MyName>,
) -> Result<Response, ApiError> {
    if body.given.is_some() || body.family.is_some() {
        if !current.user.is_admin() {
            return Err(refused(
                StatusCode::FORBIDDEN,
                "only an admin can change given and family names",
            ));
        }
        let given = body.given.as_deref().or(current.user.given.as_deref());
        let family = body.family.as_deref().or(current.user.family.as_deref());
        db::set_names(&state.pool, current.user.id, given, family)
            .await
            .map_err(|e| internal("setting your name", e))?;
    }
    db::set_preferred(&state.pool, current.user.id, body.preferred.as_deref())
        .await
        .map_err(|e| internal("setting your name", e))?;
    let user = db::user_by_email(&state.pool, &current.user.email)
        .await
        .map_err(|e| internal("reading you", e))?
        .ok_or_else(|| internal("reading you", "gone"))?;
    Ok(Json(crate::users::view(&user)).into_response())
}

async fn me(State(state): State<AppState>, current: CurrentUser) -> Result<Response, ApiError> {
    let courses = db::courses_for(&state.pool, current.user.id)
        .await
        .map_err(|e| internal("reading your courses", e))?
        .into_iter()
        .map(|(c, role): (_, CourseRole)| MyCourse {
            id: c.id,
            name: c.name,
            role: role.to_string(),
        })
        .collect();
    Ok(Json(Me {
        user: crate::users::view(&current.user),
        courses,
    })
    .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    use sqlx::PgPool;

    use crate::testing::{code_in, post, serve};

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_cli_login_gets_a_token_that_works_until_logout(pool: PgPool) -> sqlx::Result<()> {
        db::upsert_user(&pool, "alice@ufl.edu", "Alice").await?;
        let (url, outbox) = serve(pool).await;

        let started = post(
            &format!("{url}/auth/start"),
            serde_json::json!({"email": "Alice@ufl.edu"}),
            None,
        )
        .await;
        assert_eq!(started.status(), 202);
        let code = code_in(&outbox);
        assert_eq!(outbox.lock().unwrap()[0].to, "alice@ufl.edu");

        let wrong = post(
            &format!("{url}/auth/finish"),
            serde_json::json!({"email": "alice@ufl.edu", "code": "a-b-c", "client": "cli"}),
            None,
        )
        .await;
        assert_eq!(wrong.status(), 401);
        assert!(wrong.text().await.unwrap().contains("4 tries left"));

        let ok = post(
            &format!("{url}/auth/finish"),
            serde_json::json!({"email": "alice@ufl.edu", "code": code, "client": "cli"}),
            None,
        )
        .await;
        assert_eq!(ok.status(), 200);
        let body: serde_json::Value = serde_json::from_str(&ok.text().await.unwrap()).unwrap();
        let token = body["token"].as_str().unwrap().to_owned();

        let me = reqwest::Client::new()
            .get(format!("{url}/me"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(me.status(), 200);
        assert!(me.text().await.unwrap().contains("\"alice@ufl.edu\""));

        let out = post(
            &format!("{url}/auth/logout"),
            serde_json::json!({}),
            Some(&token),
        )
        .await;
        assert_eq!(out.status(), 204);
        let me = reqwest::Client::new()
            .get(format!("{url}/me"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(me.status(), 401);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn unknown_emails_get_the_same_answer_and_no_mail(pool: PgPool) -> sqlx::Result<()> {
        let (url, outbox) = serve(pool).await;
        let r = post(
            &format!("{url}/auth/start"),
            serde_json::json!({"email": "nobody@ufl.edu"}),
            None,
        )
        .await;
        assert_eq!(r.status(), 202);
        assert!(outbox.lock().unwrap().is_empty());
        let r = post(
            &format!("{url}/auth/finish"),
            serde_json::json!({"email": "nobody@ufl.edu", "code": "a-b-c"}),
            None,
        )
        .await;
        assert_eq!(r.status(), 401);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_web_login_sets_a_secure_http_only_cookie(pool: PgPool) -> sqlx::Result<()> {
        db::upsert_user(&pool, "bob@ufl.edu", "Bob").await?;
        let (url, outbox) = serve(pool).await;
        post(
            &format!("{url}/auth/start"),
            serde_json::json!({"email": "bob@ufl.edu"}),
            None,
        )
        .await;
        let code = code_in(&outbox);
        let r = post(
            &format!("{url}/auth/finish"),
            serde_json::json!({"email": "bob@ufl.edu", "code": code}),
            None,
        )
        .await;
        let cookie = r.headers()["set-cookie"].to_str().unwrap().to_owned();
        assert!(cookie.starts_with("pedagog_session="), "{cookie}");
        assert!(
            cookie.contains("HttpOnly")
                && cookie.contains("Secure")
                && cookie.contains("SameSite=Lax"),
            "{cookie}"
        );
        assert!(
            !r.text().await.unwrap().contains("token"),
            "no token in the body for the web"
        );

        let session = cookie.split(';').next().unwrap();
        let me = reqwest::Client::new()
            .get(format!("{url}/me"))
            .header("cookie", session)
            .send()
            .await
            .unwrap();
        assert_eq!(me.status(), 200);

        // A change riding on the cookie alone (as a cross-site form would) is refused.
        let logout = |header: bool| {
            let mut req = reqwest::Client::new()
                .post(format!("{url}/auth/logout"))
                .header("cookie", session);
            if header {
                req = req.header("x-pedagog", "web");
            }
            req.send()
        };
        assert_eq!(logout(false).await.unwrap().status(), 403);
        assert_eq!(logout(true).await.unwrap().status(), 204);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn me_lists_courses_and_requires_a_session(pool: PgPool) -> sqlx::Result<()> {
        let alice = db::upsert_user(&pool, "alice@ufl.edu", "Alice").await?;
        let prof = db::upsert_user(&pool, "prof@ufl.edu", "").await?;
        db::create_course(&pool, "cop3502-f26", "COP3502", prof.id, &[prof.id]).await?;
        db::enroll(
            &pool,
            "cop3502-f26",
            alice.id,
            prof.id,
            pedagog_store::JoinSource::Import,
        )
        .await?;
        let (url, outbox) = serve(pool).await;
        let me = reqwest::Client::new()
            .get(format!("{url}/me"))
            .send()
            .await
            .unwrap();
        assert_eq!(me.status(), 401);

        post(
            &format!("{url}/auth/start"),
            serde_json::json!({"email": "alice@ufl.edu"}),
            None,
        )
        .await;
        let code = code_in(&outbox);
        let ok = post(
            &format!("{url}/auth/finish"),
            serde_json::json!({"email": "alice@ufl.edu", "code": code, "client": "cli"}),
            None,
        )
        .await;
        let body: serde_json::Value = serde_json::from_str(&ok.text().await.unwrap()).unwrap();
        let me = reqwest::Client::new()
            .get(format!("{url}/me"))
            .bearer_auth(body["token"].as_str().unwrap())
            .send()
            .await
            .unwrap();
        let me: serde_json::Value = serde_json::from_str(&me.text().await.unwrap()).unwrap();
        assert_eq!(me["courses"][0]["id"], "cop3502-f26");
        assert_eq!(me["courses"][0]["role"], "student");
        Ok(())
    }
}
