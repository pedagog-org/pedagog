//! HTTP surface: the dispatch-and-return rebuild endpoint, assignment uploads
//! and submissions.

pub mod error;

use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json};
use axum::routing::{get, post};
use pedagog_core::api::registries::InstanceTargets;
use serde::Deserialize;

use crate::dispatch::{Pass, dispatch};
use crate::intake;
use crate::state::AppState;
use crate::submissions;

/// Room for multipart framing on top of a submission's content.
const MULTIPART_OVERHEAD: usize = 1 << 20;

pub fn router(state: AppState) -> Router {
    let max_upload = state.config.limits.max_compressed_bytes;
    let max_submission = usize::try_from(state.config.submission_limits.max_bytes)
        .unwrap_or(usize::MAX)
        .saturating_add(MULTIPART_OVERHEAD);
    Router::new()
        .route("/internal/recipes/rebuild", post(rebuild))
        .route("/internal/registry/cleanup", post(registry_cleanup))
        .route("/internal/registries", get(recipe_registries))
        .route("/internal/targets", get(targets))
        .route(
            "/internal/courses/{course}/assignments",
            post(intake::upload).layer(DefaultBodyLimit::max(max_upload)),
        )
        .route(
            "/internal/courses/{course}/assignments/{slug}/builds/{build}",
            get(intake::build_status),
        )
        .route(
            "/internal/courses/{course}/assignments/{slug}/builds/{build}/current",
            post(intake::make_current),
        )
        .route(
            "/internal/courses/{course}/assignments/{slug}/submissions",
            post(submissions::submit).layer(DefaultBodyLimit::max(max_submission)),
        )
        .route(
            "/internal/builds/{build}/log/{phase}",
            get(crate::build_logs::serve),
        )
        .route(
            "/internal/submissions/{id}",
            get(submissions::submission_status),
        )
        .route(
            "/internal/submissions/{id}/archive",
            get(submissions::submission_archive),
        )
        .route("/internal/archives", post(submissions::class_archive))
        .with_state(state)
}

#[derive(Deserialize)]
struct RebuildQuery {
    os: Option<String>,
}

/// Runs a dispatch pass and returns immediately with what was kicked off —
/// not the build outcome (callers read `build_runs` / the live Job).
/// The package registries the recipes define, for the api's list.
async fn recipe_registries(State(state): State<AppState>) -> impl IntoResponse {
    match crate::registry_interfaces::recipe_registries(&state.config.recipes_dir) {
        Ok(found) => Json(found).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "reading the recipes' registries failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "error": "the recipes can't be read" })),
            )
                .into_response()
        }
    }
}

/// What the cluster's nodes run, for the api's lock warnings.
async fn targets(State(state): State<AppState>) -> impl IntoResponse {
    match state.registries.node_targets().await {
        Ok(targets) => Json(InstanceTargets { targets }).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "listing the nodes failed");
            (
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({ "error": "the nodes can't be listed" })),
            )
                .into_response()
        }
    }
}

/// Run the registry cleanup now (operators; it also runs nightly), in the
/// background: its result is logged.
async fn registry_cleanup(State(state): State<AppState>) -> impl IntoResponse {
    tokio::spawn(async move {
        match crate::registry::cleanup(&state).await {
            Ok(c) => tracing::info!(?c, "registry cleanup done"),
            Err(e) => tracing::error!(error = %e, "registry cleanup failed"),
        }
    });
    StatusCode::ACCEPTED
}

async fn rebuild(
    State(state): State<AppState>,
    Query(q): Query<RebuildQuery>,
) -> impl IntoResponse {
    match dispatch(&state, Pass::All, q.os.as_deref()).await {
        Ok(d) => (StatusCode::ACCEPTED, Json(d)).into_response(),
        Err(e) => {
            tracing::error!(error = %e, "dispatch failed");
            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response()
        }
    }
}
