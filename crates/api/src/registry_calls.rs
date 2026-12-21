//! Calls to this instance's registries (course staff and admins): `versions`,
//! `lock` and `signals`, through each interface's Service with `HttpRunner`.
//! `verify` isn't here: it reads files shared with the interface.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use pedagog_core::api::registries::InstanceTargets;
use pedagog_registry::v1::{
    CallError, Client, Context, Error, HttpRunner, Locked, Signal, Target, Version, Wanted,
};
use pedagog_store::CourseRole;
use pedagog_store::db::accounts;
use pedagog_store::db::registries::{self as db, RegistryRow, RegistryState};
use serde::{Deserialize, Serialize};

use crate::auth::CurrentUser;
use crate::error::{ApiError, internal, refused};
use crate::state::AppState;
use crate::users::forbidden;

/// Who is calling, for what a refusal tells them to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Caller {
    Admin,
    /// An instructor or grader of a course.
    CourseStaff,
}

#[derive(Deserialize)]
pub struct VersionsOf {
    id: String,
}

#[derive(Deserialize)]
pub struct LockOf {
    wanted: Vec<Wanted>,
    context: Context,
}

#[derive(Deserialize)]
pub struct SignalsOf {
    #[serde(default)]
    ids: Vec<String>,
}

#[derive(Serialize)]
pub struct Versions {
    versions: Vec<Version>,
}

#[derive(Serialize)]
pub struct Lock {
    locked: Vec<Locked>,
    /// What the instance's nodes run, so a lock without one can be warned
    /// about; empty when they can't be read.
    instance_targets: Vec<Target>,
}

#[derive(Serialize)]
pub struct Signals {
    signals: Vec<Signal>,
}

/// `POST /api/registries/{id}/versions` `{id}`: every version of a package.
pub async fn versions(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(registry): Path<String>,
    body: Bytes,
) -> Result<Json<Versions>, ApiError> {
    let client = ready(&state, &current, &registry).await?;
    let body: VersionsOf = read(&body)?;
    let versions = client
        .versions(&body.id)
        .await
        .map_err(|e| failed(&registry, e))?;
    Ok(Json(Versions { versions }))
}

/// `POST /api/registries/{id}/lock` `{wanted, context}`: the exact files.
pub async fn lock(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(registry): Path<String>,
    body: Bytes,
) -> Result<Json<Lock>, ApiError> {
    let client = ready(&state, &current, &registry).await?;
    let body: LockOf = read(&body)?;
    let locked = client
        .lock(&body.wanted, &body.context)
        .await
        .map_err(|e| failed(&registry, e))?;
    Ok(Json(Lock {
        locked,
        instance_targets: instance_targets(&state).await,
    }))
}

/// `POST /api/registries/{id}/signals` `{ids}`: what the registry says
/// about these packages.
pub async fn signals(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(registry): Path<String>,
    body: Bytes,
) -> Result<Json<Signals>, ApiError> {
    let client = ready(&state, &current, &registry).await?;
    let body: SignalsOf = read(&body)?;
    let signals = client
        .signals(&body.ids)
        .await
        .map_err(|e| failed(&registry, e))?;
    Ok(Json(Signals { signals }))
}

/// The request, read once the caller may make it.
fn read<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    serde_json::from_slice(body).map_err(|e| refused(StatusCode::BAD_REQUEST, e.to_string()))
}

/// A client for `id`'s interface, if the caller may call it and it's ready.
async fn ready(
    state: &AppState,
    current: &CurrentUser,
    id: &str,
) -> Result<Client<HttpRunner>, ApiError> {
    let caller = caller(state, current).await?;
    let row = db::get(&state.pool, id)
        .await
        .map_err(|e| internal("reading the registry", e))?;
    if let Some(refusal) = not_ready(id, row.as_ref(), caller) {
        return Err(refusal);
    }
    Ok(Client::http(state.config.registry_url.replace("{id}", id)))
}

/// What jobs says the instance's nodes run; none when it can't say.
async fn instance_targets(state: &AppState) -> Vec<Target> {
    let url = format!("{}/internal/targets", state.config.jobs_url);
    let answer = match state.jobs.get(url).send().await {
        Ok(reply) if reply.status().is_success() => reply.json::<InstanceTargets>().await,
        Ok(reply) => {
            tracing::warn!(status = %reply.status(), "jobs can't say the instance's targets");
            return Vec::new();
        }
        Err(e) => Err(e),
    };
    match answer {
        Ok(answer) => answer.targets.iter().map(|t| t.as_str().into()).collect(),
        Err(e) => {
            tracing::warn!(error = %e, "reading the instance's targets failed");
            Vec::new()
        }
    }
}

/// Admins, and course staff (instructors and graders) of any course; not
/// students.
async fn caller(state: &AppState, current: &CurrentUser) -> Result<Caller, ApiError> {
    if current.user.is_admin() {
        return Ok(Caller::Admin);
    }
    let courses = accounts::courses_for(&state.pool, current.user.id)
        .await
        .map_err(|e| internal("reading your courses", e))?;
    if courses
        .iter()
        .any(|(_, role)| matches!(role, CourseRole::Instructor | CourseRole::Grader))
    {
        Ok(Caller::CourseStaff)
    } else {
        Err(forbidden("course staff and admins"))
    }
}

/// Why `id` can't be called yet, in words for who's asking: an admin can
/// act, course staff ask one.
fn not_ready(id: &str, row: Option<&RegistryRow>, caller: Caller) -> Option<ApiError> {
    let (status, error) = match (row.map(|r| (r.state, r.reason.as_deref())), caller) {
        (Some((RegistryState::Ready, _)), _) => return None,
        (None, Caller::Admin) => (
            StatusCode::CONFLICT,
            format!("{id} is off on this instance: `hammer registries enable {id}` turns it on"),
        ),
        (None, Caller::CourseStaff) => (
            StatusCode::CONFLICT,
            format!("{id} is off on this instance: ask an admin to turn it on"),
        ),
        (Some((RegistryState::Starting, _)), Caller::Admin) => (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("{id} is still starting: `hammer registries list` shows when it's ready"),
        ),
        (Some((RegistryState::Starting, _)), Caller::CourseStaff) => (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("{id} is still starting on this instance: try again in a minute"),
        ),
        (Some((RegistryState::Failed, reason)), Caller::Admin) => (
            StatusCode::SERVICE_UNAVAILABLE,
            format!(
                "{id} failed{}: fix that, then `hammer registries enable {id}` starts it again",
                reason.map(|r| format!(" ({r})")).unwrap_or_default()
            ),
        ),
        (Some((RegistryState::Failed, _)), Caller::CourseStaff) => (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("{id} isn't working on this instance: ask an admin to look at it"),
        ),
    };
    Some(refused(status, error))
}

/// A registry's own error keeps its meaning; the interface failing to
/// answer (unreachable, past `HttpRunner`'s wait, a crash, another
/// contract) is a bad gateway.
fn failed(id: &str, error: CallError) -> ApiError {
    let status = match &error {
        CallError::Registry(Error::NotFound { .. }) => StatusCode::NOT_FOUND,
        CallError::Registry(Error::Incompatible { .. }) => StatusCode::UNPROCESSABLE_ENTITY,
        CallError::Registry(Error::Invalid { .. }) => StatusCode::BAD_REQUEST,
        // Its own deadline (`PEDAGOG_CALL_DEADLINE`) answers this way too.
        CallError::Registry(Error::Unavailable { .. }) => StatusCode::SERVICE_UNAVAILABLE,
        _ => {
            tracing::warn!(%id, %error, "a registry call failed");
            StatusCode::BAD_GATEWAY
        }
    };
    let error = match error {
        CallError::Registry(error) => format!("{id} says {error}"),
        other => format!("{id}: {other}"),
    };
    refused(status, error)
}

#[cfg(test)]
mod tests {
    use super::*;

    use pedagog_store::db::accounts;
    use sqlx::PgPool;

    use crate::testing::{RegistriesSeen, course, json, login, post, serve_registries};

    fn row(state: RegistryState, reason: Option<&str>) -> RegistryRow {
        RegistryRow {
            id: "open-vsx".into(),
            image: "x".into(),
            env: "{}".into(),
            enabled_at: "2026-12-21T00:00:00Z".into(),
            enabled_by: None,
            state,
            reason: reason.map(Into::into),
        }
    }

    #[test]
    fn admins_are_told_the_command_and_course_staff_to_ask() {
        let refusal = |row: Option<RegistryRow>, caller| {
            let e = not_ready("open-vsx", row.as_ref(), caller).unwrap();
            (e.status, e.error)
        };
        assert_eq!(
            refusal(None, Caller::Admin),
            (
                StatusCode::CONFLICT,
                "open-vsx is off on this instance: `hammer registries enable open-vsx` turns it on"
                    .into()
            )
        );
        assert_eq!(
            refusal(None, Caller::CourseStaff),
            (
                StatusCode::CONFLICT,
                "open-vsx is off on this instance: ask an admin to turn it on".into()
            )
        );
        let failed = || {
            Some(row(
                RegistryState::Failed,
                Some("its image can't be pulled"),
            ))
        };
        assert_eq!(
            refusal(failed(), Caller::Admin).1,
            "open-vsx failed (its image can't be pulled): fix that, then \
             `hammer registries enable open-vsx` starts it again"
        );
        assert_eq!(
            refusal(failed(), Caller::CourseStaff).1,
            "open-vsx isn't working on this instance: ask an admin to look at it"
        );
        let starting = || Some(row(RegistryState::Starting, None));
        assert_eq!(
            refusal(starting(), Caller::Admin),
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "open-vsx is still starting: `hammer registries list` shows when it's ready".into()
            )
        );
        assert!(
            refusal(starting(), Caller::CourseStaff)
                .1
                .contains("try again")
        );
        for caller in [Caller::Admin, Caller::CourseStaff] {
            assert!(
                not_ready("open-vsx", Some(&row(RegistryState::Ready, None)), caller).is_none()
            );
        }
    }

    #[test]
    fn registry_errors_keep_their_meaning() {
        let status = |e| failed("open-vsx", e).status;
        assert_eq!(
            status(CallError::Registry(Error::NotFound { what: "a.b".into() })),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            status(CallError::Registry(Error::Unavailable {
                why: "took longer than 15 s".into(),
                retry_after: None
            })),
            StatusCode::SERVICE_UNAVAILABLE
        );
        let crashed = failed(
            "open-vsx",
            CallError::Run {
                why: "operation timed out".into(),
            },
        );
        assert_eq!(crashed.status, StatusCode::BAD_GATEWAY);
        assert_eq!(
            crashed.error,
            "open-vsx: couldn't run the registry interface: operation timed out"
        );
        assert_eq!(
            failed(
                "open-vsx",
                CallError::Registry(Error::NotFound { what: "a.b".into() })
            )
            .error,
            "open-vsx says not found: a.b"
        );
    }

    /// prof (instructor), ta (grader), alice (student) and root (admin),
    /// each logged in, with the api's registries at a stand-in.
    async fn people(pool: &PgPool) -> (String, RegistriesSeen, [String; 4]) {
        let (url, outbox, seen) = serve_registries(pool.clone()).await;
        course(pool).await.unwrap();
        accounts::upsert_user(pool, "root@ufl.edu", "Root")
            .await
            .unwrap();
        accounts::set_role(pool, "root@ufl.edu", pedagog_store::GlobalRole::Admin)
            .await
            .unwrap();
        let mut tokens = Vec::new();
        for email in [
            "prof@ufl.edu",
            "ta@ufl.edu",
            "alice@ufl.edu",
            "root@ufl.edu",
        ] {
            tokens.push(login(&url, &outbox, email).await);
        }
        (url, seen, tokens.try_into().unwrap())
    }

    async fn ready_registry(pool: &PgPool, id: &str) {
        db::enable(pool, id, "x", "{}", None).await.unwrap();
        assert!(db::settle(pool, id, "x", "{}", None).await.unwrap());
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn students_are_refused_and_graders_allowed(pool: PgPool) {
        let (url, seen, [_, ta, alice, _]) = people(&pool).await;
        ready_registry(&pool, "open-vsx").await;
        for operation in ["versions", "lock", "signals"] {
            let r = post(
                &format!("{url}/registries/open-vsx/{operation}"),
                serde_json::json!({}),
                Some(&alice),
            )
            .await;
            assert_eq!(r.status(), 403, "{operation}");
            assert_eq!(
                json(r).await["error"],
                "only course staff and admins can do that"
            );
        }
        assert!(seen.lock().unwrap().is_empty());
        let r = post(
            &format!("{url}/registries/open-vsx/signals"),
            serde_json::json!({"ids": []}),
            Some(&ta),
        )
        .await;
        assert_eq!(r.status(), 200, "a grader");
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn calls_reach_the_registrys_own_interface(pool: PgPool) {
        let (url, seen, [prof, _, _, root]) = people(&pool).await;
        ready_registry(&pool, "open-vsx").await;
        ready_registry(&pool, "pypi").await;

        let r = post(
            &format!("{url}/registries/open-vsx/versions"),
            serde_json::json!({"id": "ms-python.debugpy"}),
            Some(&prof),
        )
        .await;
        assert_eq!(r.status(), 200);
        assert_eq!(
            json(r).await["versions"][0]["version"],
            "2025.6.0",
            "an instructor"
        );
        let r = post(
            &format!("{url}/registries/pypi/lock"),
            serde_json::json!({
                "wanted": [{"id": "numpy", "version": "1.26.4"}],
                "context": {"targets": ["linux-arm64"]},
            }),
            Some(&root),
        )
        .await;
        assert_eq!(r.status(), 200);
        let answer = json(r).await;
        assert_eq!(answer["locked"][0]["id"], "numpy", "an admin");
        assert_eq!(
            answer["instance_targets"],
            serde_json::json!(["linux-arm64"]),
            "from jobs"
        );
        let r = post(
            &format!("{url}/registries/open-vsx/signals"),
            serde_json::json!({"ids": []}),
            Some(&prof),
        )
        .await;
        assert_eq!(json(r).await, serde_json::json!({"signals": []}));

        let seen = seen.lock().unwrap().clone();
        let calls: Vec<(&str, &str)> = seen
            .iter()
            .map(|(registry, operation, _)| (registry.as_str(), operation.as_str()))
            .collect();
        assert_eq!(
            calls,
            [
                ("open-vsx", "versions"),
                ("pypi", "lock"),
                ("open-vsx", "signals")
            ]
        );
        assert_eq!(seen[0].2["id"], "ms-python.debugpy");
        assert_eq!(seen[0].2["contract"], 1);
        assert_eq!(seen[1].2["wanted"][0]["version"], "1.26.4");
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_off_or_starting_registry_says_what_to_do_by_role(pool: PgPool) {
        let (url, seen, [prof, _, _, root]) = people(&pool).await;
        let call = |token: String| {
            let url = url.clone();
            async move {
                let r = post(
                    &format!("{url}/registries/open-vsx/signals"),
                    serde_json::json!({"ids": []}),
                    Some(&token),
                )
                .await;
                (r.status().as_u16(), json(r).await["error"].clone())
            }
        };
        let (status, error) = call(root.clone()).await;
        assert_eq!(status, 409);
        assert!(
            error
                .as_str()
                .unwrap()
                .contains("`hammer registries enable open-vsx`"),
            "{error}"
        );
        let (status, error) = call(prof.clone()).await;
        assert_eq!(status, 409);
        assert!(error.as_str().unwrap().contains("ask an admin"), "{error}");

        db::enable(&pool, "open-vsx", "x", "{}", None)
            .await
            .unwrap();
        assert_eq!(call(prof).await.0, 503, "still starting");
        assert!(seen.lock().unwrap().is_empty());
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn the_registrys_errors_come_through(pool: PgPool) {
        let (url, _, [prof, _, _, _]) = people(&pool).await;
        ready_registry(&pool, "open-vsx").await;
        let r = post(
            &format!("{url}/registries/open-vsx/versions"),
            serde_json::json!({"id": "nobody.nothing"}),
            Some(&prof),
        )
        .await;
        assert_eq!(r.status(), 404);
        assert_eq!(
            json(r).await["error"],
            "open-vsx says not found: nobody.nothing"
        );
        let r = post(
            &format!("{url}/registries/open-vsx/versions"),
            serde_json::json!({}),
            Some(&prof),
        )
        .await;
        assert_eq!(r.status(), 400, "no package");
        // A registry with no interface answering.
        ready_registry(&pool, "gone").await;
        let r = post(
            &format!("{url}/registries/gone/signals"),
            serde_json::json!({}),
            Some(&prof),
        )
        .await;
        assert_eq!(r.status(), 502);
    }
}
