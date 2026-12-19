//! Testing mode (`PEDAGOG_DEV_SIGN_IN`): the login page lists everyone and
//! signs in as whoever is picked, with no code. These routes exist only when
//! the flag is set (otherwise they're 404s like any unknown path); they're for
//! local development and demos, never where real people sign in.

use axum::Json;
use axum::extract::State;
use axum::response::Response;
use pedagog_core::api::{DevCourseRole, DevUser, DevUsers};
use pedagog_store::db::accounts as db;
use pedagog_store::{GlobalRole, SessionKind};
use serde::Deserialize;

use crate::auth::open_session;
use crate::error::{ApiError, internal, unauthorized};
use crate::state::AppState;

/// More than any dev cluster holds.
const MOST: i64 = 5000;

/// `GET /api/dev/users`: everyone, with their courses, admins first, then by
/// name.
pub async fn users(State(state): State<AppState>) -> Result<Json<DevUsers>, ApiError> {
    let (all, _) = db::find_users(&state.pool, None, None, MOST, 0)
        .await
        .map_err(|e| internal("reading users", e))?;
    let mut users = Vec::with_capacity(all.len());
    for u in all {
        let courses = db::courses_for(&state.pool, u.id)
            .await
            .map_err(|e| internal("reading courses", e))?
            .into_iter()
            .map(|(c, role)| DevCourseRole {
                course: c.id,
                role: role.to_string(),
            })
            .collect();
        users.push((
            u.role,
            DevUser {
                email: u.email,
                name: u.name,
                role: u.role.to_string(),
                courses,
            },
        ));
    }
    users.sort_by(|(ra, a), (rb, b)| {
        let rank = |r: &GlobalRole| match r {
            GlobalRole::Admin => 0,
            GlobalRole::Staff => 1,
            GlobalRole::Student => 2,
        };
        let key = |u: &DevUser| {
            if u.name.is_empty() {
                u.email.to_lowercase()
            } else {
                u.name.to_lowercase()
            }
        };
        rank(ra).cmp(&rank(rb)).then_with(|| key(a).cmp(&key(b)))
    });
    Ok(Json(DevUsers {
        users: users.into_iter().map(|(_, u)| u).collect(),
    }))
}

#[derive(Deserialize)]
pub struct SignInBody {
    email: String,
}

/// `POST /api/dev/sign-in {email}`: a web session for that person, as if
/// they'd entered their code.
pub async fn sign_in(
    State(state): State<AppState>,
    Json(body): Json<SignInBody>,
) -> Result<Response, ApiError> {
    let user = db::user_by_email(&state.pool, body.email.trim())
        .await
        .map_err(|e| internal("reading the user", e))?
        .ok_or_else(|| unauthorized("no one has that email"))?;
    let token = open_session(&state, &user, SessionKind::Web)
        .await
        .map_err(|e| internal("opening a session", e))?;
    tracing::warn!(user = user.id, "testing mode: signed in without a code");
    Ok(crate::http::web_login(
        &state,
        &token,
        &crate::users::view(&user),
    ))
}

#[cfg(test)]
mod tests {
    use crate::testing::{course, serve, serve_dev};

    #[sqlx::test(migrations = "../store/migrations")]
    async fn testing_mode_lists_everyone_and_signs_in_without_a_code(pool: sqlx::PgPool) {
        course(&pool).await.unwrap();
        let url = serve_dev(pool).await;
        let client = reqwest::Client::new();

        let list: pedagog_core::api::DevUsers = client
            .get(format!("{url}/dev/users"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let prof = list
            .users
            .iter()
            .find(|u| u.email == "prof@ufl.edu")
            .expect("prof is listed");
        assert_eq!(prof.courses[0].course, "cop3502-f26");
        assert_eq!(prof.courses[0].role, "instructor");

        let signed = client
            .post(format!("{url}/dev/sign-in"))
            .json(&serde_json::json!({ "email": "prof@ufl.edu" }))
            .send()
            .await
            .unwrap();
        assert_eq!(signed.status(), 200);
        let cookie = signed
            .headers()
            .get("set-cookie")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .expect("a session cookie")
            .to_owned();
        let me: serde_json::Value = client
            .get(format!("{url}/me"))
            .header("cookie", cookie)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(me["user"]["email"], "prof@ufl.edu", "{me}");

        let nobody = client
            .post(format!("{url}/dev/sign-in"))
            .json(&serde_json::json!({ "email": "nobody@ufl.edu" }))
            .send()
            .await
            .unwrap();
        assert_eq!(nobody.status(), 401);
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn without_the_flag_there_is_no_testing_mode(pool: sqlx::PgPool) {
        course(&pool).await.unwrap();
        let (url, _) = serve(pool).await;
        let client = reqwest::Client::new();
        let list = client.get(format!("{url}/dev/users")).send().await.unwrap();
        assert_eq!(list.status(), 404);
        let sign_in = client
            .post(format!("{url}/dev/sign-in"))
            .json(&serde_json::json!({ "email": "prof@ufl.edu" }))
            .send()
            .await
            .unwrap();
        assert_eq!(sign_in.status(), 404);
    }
}
