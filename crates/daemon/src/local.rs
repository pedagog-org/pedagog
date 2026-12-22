//! The daemon's localhost API (`pedagog_core::api::local`), for the
//! `pedagog` command and the extension.
//!
//! There's no gate on it. Student code shares the pod's network, so it can
//! call anything here exactly as the student could with the command; so the
//! daemon only ever does what the student could do themselves, through the
//! api with the student's permissions. The token itself is never served.
//!
//! Routes: `GET /health`, `GET /v1/state`, `GET /v1/clock`, and
//! `GET`/`POST /v1/restore` (copies). Step 9 adds `POST /v1/submit` and
//! `POST /v1/end` (the command), under the same `/v1`.
//!
//! A restore only reads: the daemon can't write the student's files, so it
//! says what to copy where, and the command or the extension (the
//! student's) does it.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use pedagog_core::api::{LocalClock, LocalState, RestoreRequest};

use crate::Shared;
use crate::keeper::{Refusal, SharedFiles};
use crate::mirror::now_ms;

#[derive(Clone)]
struct Local {
    shared: Shared,
    files: Option<SharedFiles>,
}

pub fn router(shared: Shared, files: Option<SharedFiles>) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok\n" }))
        .route("/v1/state", get(state))
        .route("/v1/clock", get(clock))
        .route("/v1/restore", get(restorable).post(restore))
        .fallback(|| async { said(404, "no such daemon endpoint") })
        .with_state(Local { shared, files })
}

fn said(status: u16, error: &str) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(serde_json::json!({ "error": error }))).into_response()
}

async fn state(State(l): State<Local>) -> Result<Json<LocalState>, StatusCode> {
    let m = l
        .shared
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(m.state(now_ms())))
}

async fn clock(State(l): State<Local>) -> Result<Json<LocalClock>, StatusCode> {
    let m = l
        .shared
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(m.clock(now_ms())))
}

/// Run `f` on the copies, off the async threads (it reads files and waits
/// on the api).
async fn with_files<T: serde::Serialize + Send + 'static>(
    l: Local,
    f: impl FnOnce(&mut crate::keeper::Files) -> Result<T, Refusal> + Send + 'static,
) -> Response {
    let Some(files) = l.files else {
        return said(503, "this daemon keeps no copies");
    };
    let done = tokio::task::spawn_blocking(move || match files.lock() {
        Ok(mut files) => f(&mut files),
        Err(_) => Err((500, "the copies failed".into())),
    })
    .await;
    match done {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((status, why))) => said(status, &why),
        Err(_) => said(500, "the copies failed"),
    }
}

async fn restorable(State(l): State<Local>) -> Response {
    with_files(l, |f| f.restorable()).await
}

async fn restore(State(l): State<Local>, Json(req): Json<RestoreRequest>) -> Response {
    with_files(l, move |f| f.restore(&req)).await
}
