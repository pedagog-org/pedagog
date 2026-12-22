//! Shared, cheaply-clonable service state.

use std::sync::Arc;

use sqlx::PgPool;

use crate::auth::Authenticator;
use crate::config::Config;
use crate::mail::Mailer;

#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    pub config: Arc<Config>,
    pub mailer: Mailer,
    pub auth: Authenticator,
    /// For jobs' internal endpoints.
    pub jobs: reqwest::Client,
    /// Live updates for the open event streams.
    pub events: crate::events::Hub,
    /// Rate limits for the web UI's error reports.
    pub client_errors: crate::client_errors::Limits,
    /// Object storage, for workspace copies (sessions need it).
    pub objects: Option<pedagog_store::objects::Objects>,
    /// Workspace copies' manifests, recently read.
    pub manifests: crate::files::Manifests,
    /// Contents stored at once, at most (each holds a few parts in memory).
    pub blob_uploads: Arc<tokio::sync::Semaphore>,
}

/// File contents the api stores at once, at most.
pub const BLOB_UPLOADS: usize = 8;
