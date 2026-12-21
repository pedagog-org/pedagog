//! The daemon's localhost API (`pedagog_core::api::local`), for the
//! `pedagog` command and the extension.
//!
//! There's no gate on it. Student code shares the pod's network, so it can
//! call anything here exactly as the student could with the command; so the
//! daemon only ever does what the student could do themselves, through the
//! api with the student's permissions. The token itself is never served.
//!
//! Routes (step 8a): `GET /health`, `GET /v1/state`, `GET /v1/clock`. Later
//! steps add `POST /v1/submit` and `POST /v1/end` (the command), and
//! `GET`/`POST /v1/restore` (snapshots), under the same `/v1`.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use pedagog_core::api::{LocalClock, LocalState};

use crate::Shared;
use crate::mirror::now_ms;

pub fn router(shared: Shared) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok\n" }))
        .route("/v1/state", get(state))
        .route("/v1/clock", get(clock))
        .fallback(|| async {
            (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({"error": "no such daemon endpoint"})),
            )
        })
        .with_state(shared)
}

async fn state(State(shared): State<Shared>) -> Result<Json<LocalState>, StatusCode> {
    let m = shared
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(m.state(now_ms())))
}

async fn clock(State(shared): State<Shared>) -> Result<Json<LocalClock>, StatusCode> {
    let m = shared
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(m.clock(now_ms())))
}
