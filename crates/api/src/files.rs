//! Workspace copies, from and for a session's daemon (with its session's
//! token and its student's permissions): checkpoints, snapshots and the
//! final files go in as a manifest plus only the contents the store lacks;
//! restores and `~/history` read them back. The daemon never holds object
//! storage credentials: the api writes and reads for it.
//!
//! - `POST /api/session/snapshots` ([`SnapshotUpload`]): the contents still
//!   missing, or the copy, stored; 413 ([`OverLimit`]) over the student's
//!   `snapshot_limit` (but a final copy is always taken);
//! - `PUT /api/session/blobs/{sha256}`: one file's contents, checked
//!   against their hash;
//! - `GET /api/session/snapshots`: the student's copies at the assignment;
//! - `GET /api/session/snapshots/{id}` and `GET /api/session/checkpoint`
//!   (what refills the attempt's volume: its latest checkpoint, else its
//!   final copy): a [`RestoreManifest`];
//! - `GET /api/session/snapshots/{id}/blobs/{sha256}`: a file's contents.
//!
//! What the student may read back follows `view_files`: their running
//! attempt's copies always, earlier attempts' as the policy says
//! ([`pedagog_core::snapshot::files_shown`]).
//!
//! Admins delete one attempt's copies, with a reason
//! (`DELETE /api/courses/{course}/attempts/{id}/files`, [`delete`]).
//! A live session's token does all of it. Once the session has stopped,
//! its attempt's latest session's token still sends the attempt's final
//! copy (and its contents), until there is one: the daemon's as the attempt
//! ends, or jobs' final-copy Job's.

use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use futures::StreamExt;
use pedagog_core::api::{
    DeleteFiles, FileEntry, FilesDeleted, Manifest, OverLimit, RestoreManifest, SnapshotInfo,
    SnapshotKind, SnapshotReply, SnapshotUpload,
};
use pedagog_core::recipe::limits::ViewFiles;
use pedagog_core::recipe::policy::Rules;
use pedagog_core::snapshot::{Standing, biggest, files_shown, over_limit};
use pedagog_store::db::sessions::{AttemptState, Context, StopReason};
use pedagog_store::db::snapshots::{self as db, NewSnapshot, SnapshotRow, Taken};
use pedagog_store::objects::{Objects, workspace_file_key, workspace_manifest_key};
use sha2::{Digest, Sha256};

use crate::auth::{CurrentUser, hash_token};
use crate::error::{ApiError, internal, refused, unauthorized};
use crate::sessions::{daemon_token, hosts, rfc3339, still_member};
use crate::state::AppState;

/// The most files one copy may list.
const MOST_FILES: usize = 100_000;
/// The largest file in a final copy, which no size limit covers.
const LARGEST_FINAL_FILE: u64 = 4 << 30;
/// Contents up to this size go in one request; larger, in parts.
const ONE_PUT: usize = 5 << 20;
/// Manifests kept in memory, for the restores and history reading them.
const MANIFESTS_KEPT: usize = 16;

/// Recently read manifests, by key, as the hashes they list.
#[derive(Clone, Default)]
pub struct Manifests(Arc<Mutex<HashMap<String, Arc<Manifest>>>>);

impl Manifests {
    fn get(&self, key: &str) -> Option<Arc<Manifest>> {
        self.0.lock().ok()?.get(key).cloned()
    }

    fn keep(&self, key: &str, manifest: Arc<Manifest>) {
        if let Ok(mut kept) = self.0.lock() {
            if kept.len() >= MANIFESTS_KEPT {
                kept.clear();
            }
            kept.insert(key.to_owned(), manifest);
        }
    }
}

/// The session whose token the request carries, and what it may do.
pub(crate) struct Holder {
    pub(crate) c: Context,
    pub(crate) live: bool,
    taken: Taken,
}

impl Holder {
    /// A stopped session may only send its ended attempt's final copy, or,
    /// stopped for idle, one last checkpoint.
    pub(crate) fn may_send_final(&self) -> bool {
        !self.live && self.c.attempt.state == AttemptState::Ended && !self.taken.final_copy
    }

    pub(crate) fn may_send_stop_checkpoint(&self) -> bool {
        let idle = self
            .c
            .session
            .as_ref()
            .is_some_and(|s| s.stop_reason == Some(StopReason::Idle));
        !self.live
            && idle
            && self.c.attempt.state != AttemptState::Ended
            && !self.taken.stop_checkpoint
    }

    pub(crate) fn live(self) -> Result<Self, ApiError> {
        if self.live {
            Ok(self)
        } else {
            Err(unauthorized(
                "this session has stopped, or the token isn't one",
            ))
        }
    }
}

pub(crate) fn objects(state: &AppState) -> Result<&Objects, ApiError> {
    hosts(state)?;
    state.objects.as_ref().ok_or_else(|| {
        refused(
            StatusCode::SERVICE_UNAVAILABLE,
            "workspace copies need object storage, which isn't set up",
        )
    })
}

pub(crate) async fn holder(state: &AppState, headers: &HeaderMap) -> Result<Holder, ApiError> {
    let hash = hash_token(&daemon_token(headers)?);
    let (c, taken) = db::by_any_token(&state.pool, &hash)
        .await
        .map_err(|e| internal("reading the session", e))?
        .ok_or_else(|| unauthorized("this session has stopped, or the token isn't one"))?;
    if !still_member(state, &c).await? {
        return Err(refused(
            StatusCode::FORBIDDEN,
            "this session's student is no longer in its course",
        ));
    }
    let live = c.session.as_ref().is_some_and(|s| s.stopped_ms.is_none());
    let h = Holder { c, live, taken };
    if h.live || h.may_send_final() || h.may_send_stop_checkpoint() {
        Ok(h)
    } else {
        Err(unauthorized(
            "this session has stopped, or the token isn't one",
        ))
    }
}

fn is_hash(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A manifest that names each file once, inside the workspace, by its
/// hash; sorted by path.
fn checked(mut m: Manifest) -> Result<Manifest, ApiError> {
    let bad = |why: String| refused(StatusCode::BAD_REQUEST, why);
    if m.files.len() > MOST_FILES {
        return Err(bad(format!(
            "{} files is more than a copy takes ({MOST_FILES})",
            m.files.len()
        )));
    }
    m.files.sort_by(|a, b| a.path.cmp(&b.path));
    for pair in m.files.windows(2) {
        if pair[0].path == pair[1].path {
            return Err(bad(format!("{:?} is listed twice", pair[0].path)));
        }
    }
    for f in &m.files {
        let inside = !f.path.is_empty()
            && !f.path.starts_with('/')
            && !f.path.contains('\0')
            && f.path.split('/').all(|seg| !matches!(seg, "" | "." | ".."));
        if !inside {
            return Err(bad(format!("{:?} isn't a path in the workspace", f.path)));
        }
        if !is_hash(&f.sha256) {
            return Err(bad(format!("{:?}'s hash isn't a SHA-256", f.path)));
        }
    }
    Ok(m)
}

pub(crate) fn rules(c: &Context) -> Result<Rules, ApiError> {
    let p = &c.policies;
    Rules::of_json(p.file.as_deref(), &p.course, p.own.as_deref())
        .map_err(|e| internal("reading the student's policy", e))
}

fn info(row: &SnapshotRow, c: &Context) -> Result<SnapshotInfo, ApiError> {
    Ok(SnapshotInfo {
        id: row.id,
        kind: SnapshotKind::from_str(&row.kind)
            .map_err(|e| internal("reading a copy's kind", e))?,
        attempt: row.attempt_number,
        current: row.attempt_id == c.attempt.id,
        submission: row.submission_id,
        created_at: rfc3339(row.created_ms).unwrap_or_default(),
        files: u32::try_from(row.files).unwrap_or_default(),
        bytes: u64::try_from(row.bytes).unwrap_or_default(),
    })
}

fn hex(digest: &[u8]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// `POST /api/session/snapshots`.
pub async fn upload(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<SnapshotUpload>,
) -> Result<Response, ApiError> {
    let objects = objects(&state)?;
    let h = holder(&state, &headers).await?;
    let c = match body.kind {
        SnapshotKind::Final if h.may_send_final() => h.c,
        SnapshotKind::Final => {
            return Err(refused(
                StatusCode::CONFLICT,
                "the final copy is taken once the attempt has ended",
            ));
        }
        SnapshotKind::Checkpoint if h.may_send_stop_checkpoint() => h.c,
        _ => h.live()?.c,
    };
    let manifest = checked(body.manifest)?;
    let bytes = manifest.bytes();
    if body.kind != SnapshotKind::Final {
        let limit = rules(&c)?.snapshot_limit.get();
        if bytes > limit {
            let heavy = biggest(&manifest.files, 5);
            let over = OverLimit {
                error: over_limit(bytes, limit, &heavy),
                bytes,
                limit,
                biggest: heavy,
            };
            return Ok((StatusCode::PAYLOAD_TOO_LARGE, Json(over)).into_response());
        }
    }
    let hashes: Vec<String> = manifest
        .files
        .iter()
        .map(|f| f.sha256.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let mut missing = db::missing(&state.pool, &hashes)
        .await
        .map_err(|e| internal("checking the stored contents", e))?;
    if !missing.is_empty() {
        missing.sort();
        let reply = SnapshotReply {
            missing,
            snapshot: None,
        };
        return Ok(Json(reply).into_response());
    }
    let json = serde_json::to_vec(&manifest).map_err(|e| internal("writing a manifest", e))?;
    let key = workspace_manifest_key(&hex(&Sha256::digest(&json)));
    objects
        .put(&key, json)
        .await
        .map_err(|e| internal("storing a manifest", e))?;
    let new = NewSnapshot {
        attempt: c.attempt.id,
        kind: &body.kind.to_string(),
        manifest: &key,
        files: i32::try_from(manifest.files.len()).unwrap_or(i32::MAX),
        bytes: i64::try_from(bytes).unwrap_or(i64::MAX),
        submission: None,
    };
    let row = db::record(&state.pool, &new)
        .await
        .map_err(|e| internal("recording the copy", e))?
        .ok_or_else(|| refused(StatusCode::CONFLICT, "the final copy is taken"))?;
    let reply = SnapshotReply {
        missing: Vec::new(),
        snapshot: Some(info(&row, &c)?),
    };
    Ok((StatusCode::CREATED, Json(reply)).into_response())
}

/// `PUT /api/session/blobs/{sha256}`: one file's contents. They're checked
/// against the hash, and limited to the student's `snapshot_limit` (a
/// final copy's, to [`LARGEST_FINAL_FILE`]).
pub async fn put_blob(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(sha256): Path<String>,
    body: Body,
) -> Result<Response, ApiError> {
    let objects = objects(&state)?.clone();
    let h = holder(&state, &headers).await?;
    if !is_hash(&sha256) {
        return Err(refused(StatusCode::BAD_REQUEST, "that isn't a SHA-256"));
    }
    let largest = if h.live || h.may_send_stop_checkpoint() {
        rules(&h.c)?.snapshot_limit.get()
    } else {
        LARGEST_FINAL_FILE
    };
    let stored = db::missing(&state.pool, std::slice::from_ref(&sha256))
        .await
        .map_err(|e| internal("checking the stored contents", e))?
        .is_empty();
    if stored {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let _turn = state
        .blob_uploads
        .acquire()
        .await
        .map_err(|e| internal("waiting to store contents", e))?;
    let key = workspace_file_key(&sha256);
    let too_big = || {
        refused(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "a file over {} isn't kept",
                pedagog_core::snapshot::spoken_size(largest)
            ),
        )
    };
    let mut hasher = Sha256::new();
    let mut size: u64 = 0;
    let mut head: Vec<u8> = Vec::new();
    let mut parts = None;
    let mut chunks = body.into_data_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|e| refused(StatusCode::BAD_REQUEST, format!("reading: {e}")))?;
        size += chunk.len() as u64;
        if size > largest {
            if let Some(p) = parts.take() {
                let _ = pedagog_store::objects::Upload::abort(p).await;
            }
            return Err(too_big());
        }
        hasher.update(&chunk);
        match parts.as_mut() {
            Some(p) => pedagog_store::objects::Upload::write(p, &chunk)
                .await
                .map_err(|e| internal("storing contents", e))?,
            None => {
                head.extend_from_slice(&chunk);
                if head.len() > ONE_PUT {
                    let mut p = objects
                        .upload(&key)
                        .await
                        .map_err(|e| internal("storing contents", e))?;
                    p.write(&head)
                        .await
                        .map_err(|e| internal("storing contents", e))?;
                    head = Vec::new();
                    parts = Some(p);
                }
            }
        }
    }
    if hex(&hasher.finalize()) != sha256 {
        if let Some(p) = parts {
            let _ = p.abort().await;
        }
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "the contents don't match their hash",
        ));
    }
    match parts {
        Some(p) => p.finish().await,
        None => objects.put(&key, head).await,
    }
    .map_err(|e| internal("storing contents", e))?;
    db::add_blob(
        &state.pool,
        &sha256,
        i64::try_from(size).unwrap_or(i64::MAX),
    )
    .await
    .map_err(|e| internal("recording contents", e))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// `GET /api/session/snapshots`: the student's copies at this assignment.
pub async fn list(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<SnapshotInfo>>, ApiError> {
    objects(&state)?;
    let c = holder(&state, &headers).await?.live()?.c;
    let rows = db::of_student(&state.pool, c.attempt.assignment_id, c.attempt.user_id)
        .await
        .map_err(|e| internal("listing the copies", e))?;
    let seeing = Seeing::of(&state, c.attempt.assignment_id, c.attempt.user_id).await?;
    rows.iter()
        .filter(|r| seeing.shows_copy(&c, r))
        .map(|r| info(r, &c))
        .collect::<Result<Vec<_>, _>>()
        .map(Json)
}

/// What a student sees of their own attempts' files now (`view_files`).
pub(crate) struct Seeing {
    view: ViewFiles,
    closed: bool,
    released: bool,
}

impl Seeing {
    /// `user`'s at assignment `assignment_id`.
    pub(crate) async fn of(
        state: &AppState,
        assignment_id: i64,
        user: i64,
    ) -> Result<Seeing, ApiError> {
        let a = pedagog_store::db::assignments::assignment_by_id(&state.pool, assignment_id)
            .await
            .map_err(|e| internal("reading the assignment", e))?
            .ok_or_else(|| internal("reading the assignment", "missing"))?;
        let p = crate::policy::policy_of(state, &a).await?;
        Ok(Seeing {
            view: p.rules_for(Some(user)).view_files,
            closed: p
                .dates_for(Some(user))
                .ended(time::OffsetDateTime::now_utc()),
            released: p.released_at.is_some(),
        })
    }

    /// Whether they see an attempt's files: `running` is the attempt
    /// they're working in.
    pub(crate) fn shows(&self, running: bool, ended: bool) -> bool {
        files_shown(
            self.view,
            Standing {
                running: running && !ended,
                ended,
                closed: self.closed,
                released: self.released,
            },
        )
    }

    fn shows_copy(&self, c: &Context, row: &SnapshotRow) -> bool {
        self.shows(row.attempt_id == c.attempt.id, row.attempt_ended)
    }
}

/// Copy `id`, if it's this session's student's at this assignment and
/// `view_files` lets them see it.
async fn own_copy(state: &AppState, c: &Context, id: i64) -> Result<SnapshotRow, ApiError> {
    let found = db::get(&state.pool, id)
        .await
        .map_err(|e| internal("reading the copy", e))?;
    let row = match found {
        Some((row, a, u)) if a == c.attempt.assignment_id && u == c.attempt.user_id => row,
        _ => return Err(refused(StatusCode::NOT_FOUND, format!("no copy {id}"))),
    };
    let seeing = Seeing::of(state, c.attempt.assignment_id, c.attempt.user_id).await?;
    if seeing.shows_copy(c, &row) {
        Ok(row)
    } else {
        Err(hidden())
    }
}

fn hidden() -> ApiError {
    refused(
        StatusCode::FORBIDDEN,
        "this assignment doesn't show you those files now",
    )
}

async fn manifest_of(state: &AppState, row: &SnapshotRow) -> Result<Arc<Manifest>, ApiError> {
    if let Some(m) = state.manifests.get(&row.manifest) {
        return Ok(m);
    }
    let objects = objects(state)?;
    let bytes = objects
        .get(&row.manifest)
        .await
        .map_err(|e| internal("reading a manifest", e))?;
    let m: Arc<Manifest> =
        Arc::new(serde_json::from_slice(&bytes).map_err(|e| internal("reading a manifest", e))?);
    state.manifests.keep(&row.manifest, m.clone());
    Ok(m)
}

async fn restore_manifest(
    state: &AppState,
    c: &Context,
    row: &SnapshotRow,
) -> Result<Json<RestoreManifest>, ApiError> {
    let files: Vec<FileEntry> = manifest_of(state, row).await?.files.clone();
    Ok(Json(RestoreManifest {
        snapshot: info(row, c)?,
        files,
    }))
}

/// `GET /api/session/snapshots/{id}`.
pub async fn show(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> Result<Json<RestoreManifest>, ApiError> {
    objects(&state)?;
    let c = holder(&state, &headers).await?.live()?.c;
    let row = own_copy(&state, &c, id).await?;
    restore_manifest(&state, &c, &row).await
}

/// `GET /api/session/checkpoint`: what refills a lost or deleted volume:
/// the attempt's latest checkpoint, else its final copy (retention deletes
/// an ended attempt's volume and checkpoint, and staff may let it
/// continue); 404 if it has neither.
pub async fn checkpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<RestoreManifest>, ApiError> {
    objects(&state)?;
    let c = holder(&state, &headers).await?.live()?.c;
    let row = db::refill_copy(&state.pool, c.attempt.id)
        .await
        .map_err(|e| internal("reading the checkpoint", e))?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, "this attempt has no checkpoint"))?;
    restore_manifest(&state, &c, &row).await
}

/// `DELETE /api/courses/{course}/attempts/{id}/files` (admins): delete an
/// ended attempt's copies (snapshots, final files, checkpoint), with a
/// reason, recorded in the student's History. Its submissions stay.
pub async fn delete(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
    Json(body): Json<DeleteFiles>,
) -> Result<Json<FilesDeleted>, ApiError> {
    hosts(&state)?;
    if !current.user.is_admin() {
        return Err(refused(
            StatusCode::FORBIDDEN,
            "only admins delete a student's workspace files",
        ));
    }
    let reason = body.reason.trim();
    if reason.is_empty() {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "say why the files are deleted: it goes in the student's History",
        ));
    }
    let missing = || {
        refused(
            StatusCode::NOT_FOUND,
            format!("no attempt {id} in {course}"),
        )
    };
    let c = pedagog_store::db::sessions::attempt(&state.pool, id)
        .await
        .map_err(|e| internal("reading the attempt", e))?
        .filter(|c| c.course_id == course)
        .ok_or_else(missing)?;
    if c.attempt.state != AttemptState::Ended {
        return Err(refused(
            StatusCode::CONFLICT,
            "this attempt is still going: end it first, so nothing more is saved",
        ));
    }
    let copies = db::delete_files(&state.pool, id, current.user.id, reason)
        .await
        .map_err(|e| internal("deleting the files", e))?;
    tracing::info!(admin = current.user.id, %course, attempt = id, copies, "workspace files deleted");
    Ok(Json(FilesDeleted {
        copies: u32::try_from(copies).unwrap_or(u32::MAX),
    }))
}

/// `GET /api/session/snapshots/{id}/blobs/{sha256}`: the contents of one of
/// the copy's files.
pub async fn get_blob(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path((id, sha256)): Path<(i64, String)>,
) -> Result<Response, ApiError> {
    let objects = objects(&state)?.clone();
    let c = holder(&state, &headers).await?.live()?.c;
    let row = own_copy(&state, &c, id).await?;
    let listed = manifest_of(&state, &row)
        .await?
        .files
        .iter()
        .any(|f| f.sha256 == sha256);
    if !listed {
        return Err(refused(StatusCode::NOT_FOUND, "no such file in this copy"));
    }
    let got = objects
        .get_streamed(&workspace_file_key(&sha256))
        .await
        .map_err(|e| internal("reading contents", e))?;
    Ok(Body::from_stream(got.into_stream()).into_response())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use pedagog_store::db::sessions as store;
    use sqlx::PgPool;

    use crate::testing::{get, json, login, post, serve_sessions};

    const LAB: &str = "/courses/cop3502-f26/assignments/lab";

    fn sha(bytes: &[u8]) -> String {
        hex(&Sha256::digest(bytes))
    }

    fn entry(path: &str, contents: &[u8]) -> serde_json::Value {
        serde_json::json!({"path": path, "sha256": sha(contents), "size": contents.len()})
    }

    pub(crate) async fn send(
        method: reqwest::Method,
        url: &str,
        token: &str,
        body: Option<Vec<u8>>,
    ) -> reqwest::Response {
        let mut r = reqwest::Client::new()
            .request(method, url)
            .bearer_auth(token);
        if let Some(b) = body {
            r = r.body(b);
        }
        r.send().await.unwrap()
    }

    async fn snapshot(
        url: &str,
        token: &str,
        kind: &str,
        files: &[serde_json::Value],
    ) -> (u16, serde_json::Value) {
        let r = post(
            &format!("{url}/session/snapshots"),
            serde_json::json!({"kind": kind, "manifest": {"files": files}}),
            Some(token),
        )
        .await;
        let status = r.status().as_u16();
        (status, r.json().await.unwrap_or_default())
    }

    async fn put(url: &str, token: &str, contents: &[u8]) -> u16 {
        send(
            reqwest::Method::PUT,
            &format!("{url}/session/blobs/{}", sha(contents)),
            token,
            Some(contents.to_vec()),
        )
        .await
        .status()
        .as_u16()
    }

    /// Alice's running lab session, its daemon's token `daemon-token`: the
    /// api's url and the session's id.
    pub(crate) async fn alices_session(
        pool: &PgPool,
        policy: Option<serde_json::Value>,
    ) -> (String, i64) {
        let (url, id, _) = alices_session_signed_in(pool, policy).await;
        (url, id)
    }

    /// [`alices_session`], and the server's outbox (to sign others in).
    async fn alices_session_signed_in(
        pool: &PgPool,
        policy: Option<serde_json::Value>,
    ) -> (String, i64, Outbox) {
        crate::sessions::tests::lab(pool, 120, 60).await.unwrap();
        if let Some(p) = policy {
            sqlx::query(
                "UPDATE assignments SET policy_overrides = $1::text::jsonb WHERE slug = 'lab'",
            )
            .bind(p.to_string())
            .execute(pool)
            .await
            .unwrap();
        }
        let (url, _, outbox) = serve_sessions(pool.clone(), true).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let s = json(
            post(
                &format!("{url}{LAB}/sessions"),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        let id = s["id"].as_i64().unwrap();
        crate::sessions::tests::ready(pool).await.unwrap();
        store::set_token(pool, id, &hash_token("daemon-token"))
            .await
            .unwrap();
        (url, id, outbox)
    }

    type Outbox = std::sync::Arc<std::sync::Mutex<Vec<crate::mail::Mail>>>;

    /// An earlier, ended attempt of the session's student, with a copy.
    async fn earlier_attempt(pool: &PgPool, session: i64) -> (i64, i64) {
        let attempt = store::session(pool, session)
            .await
            .unwrap()
            .unwrap()
            .attempt
            .id;
        let earlier: i64 = sqlx::query_scalar(
            "INSERT INTO attempts (assignment_id, user_id, number, build_id, state, ended_at,
                                   ended_how)
             SELECT assignment_id, user_id, 2, build_id, 'ended', now(), 'time'
               FROM attempts WHERE id = $1
             RETURNING id",
        )
        .bind(attempt)
        .fetch_one(pool)
        .await
        .unwrap();
        let copy = db::record(
            pool,
            &NewSnapshot {
                attempt: earlier,
                kind: "final",
                manifest: "files/manifests/earlier.json",
                files: 1,
                bytes: 1,
                submission: None,
            },
        )
        .await
        .unwrap()
        .unwrap();
        (earlier, copy.id)
    }

    async fn listed(url: &str) -> Vec<i64> {
        let list: serde_json::Value = send(
            reqwest::Method::GET,
            &format!("{url}/session/snapshots"),
            "daemon-token",
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        list.as_array()
            .unwrap()
            .iter()
            .map(|c| c["id"].as_i64().unwrap())
            .collect()
    }

    async fn set_view(pool: &PgPool, view: &str) {
        sqlx::query("UPDATE assignments SET policy_overrides = $1::text::jsonb WHERE slug = 'lab'")
            .bind(serde_json::json!({"workspace": {"view_files": view}}).to_string())
            .execute(pool)
            .await
            .unwrap();
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn view_files_hides_earlier_attempts_but_never_the_running_one(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let hidden = serde_json::json!({"workspace": {"view_files": "hidden"}});
        let (url, id) = alices_session(&pool, Some(hidden)).await;
        let t = "daemon-token";
        let files = [entry("main.py", b"now")];
        snapshot(&url, t, "checkpoint", &files).await;
        assert_eq!(put(&url, t, b"now").await, 204);
        let (status, reply) = snapshot(&url, t, "checkpoint", &files).await;
        assert_eq!(status, 201, "{reply}");
        let running = reply["snapshot"]["id"].as_i64().unwrap();
        let (_, earlier) = earlier_attempt(&pool, id).await;

        assert_eq!(
            listed(&url).await,
            [running],
            "hidden: the running attempt only"
        );
        let shown = send(
            reqwest::Method::GET,
            &format!("{url}/session/snapshots/{running}"),
            t,
            None,
        )
        .await;
        assert_eq!(shown.status(), 200, "restorable mid-exam");
        for path in [
            format!("{url}/session/snapshots/{earlier}"),
            format!("{url}/session/snapshots/{earlier}/blobs/{}", sha(b"now")),
        ] {
            let r = send(reqwest::Method::GET, &path, t, None).await;
            assert_eq!(r.status(), 403, "{path}");
        }

        set_view(&pool, "after_attempt").await;
        assert_eq!(listed(&url).await, [running, earlier], "that attempt ended");
        set_view(&pool, "after_publish").await;
        assert_eq!(listed(&url).await, [running], "not released yet");
        sqlx::query("UPDATE assignments SET released_at = now() WHERE slug = 'lab'")
            .execute(&pool)
            .await?;
        assert_eq!(listed(&url).await, [running, earlier], "released");
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_workspace_submissions_download_follows_view_files(pool: PgPool) -> sqlx::Result<()> {
        use pedagog_store::db::submissions::{NewSubmission, record_workspace_submission};
        let hidden = serde_json::json!({"workspace": {"view_files": "hidden"}});
        let (url, id, outbox) = alices_session_signed_in(&pool, Some(hidden)).await;
        let c = store::session(&pool, id).await?.unwrap();
        let sub = record_workspace_submission(
            &pool,
            &NewSubmission {
                assignment_id: c.attempt.assignment_id,
                user_id: c.attempt.user_id,
                submitted_by: None,
                staff: false,
                counted_at: None,
                build_id: c.attempt.build_id.unwrap(),
                source: pedagog_store::SubmissionSource::Workspace,
                tree_hash: "t",
                object_key: "k",
                size_bytes: 1,
                receipt: "{}",
                activate: false,
                attempt: false,
            },
            c.attempt.id,
        )
        .await?
        .unwrap()
        .submission_id;
        let download = format!("{url}/courses/cop3502-f26/submissions/{sub}/download");
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        assert_eq!(
            get(&download, &alice).await.status(),
            200,
            "while its attempt runs"
        );
        let change = store::Change {
            actor: None,
            details: "{}",
        };
        store::end(&pool, c.attempt.id, store::EndedHow::Time, None, change).await?;
        let r = get(&download, &alice).await;
        assert_eq!(r.status(), 403);
        assert!(
            json(r).await["error"]
                .as_str()
                .unwrap()
                .contains("doesn't show you")
        );
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        assert_eq!(
            get(&download, &prof).await.status(),
            200,
            "staff see everything"
        );
        set_view(&pool, "visible").await;
        assert_eq!(get(&download, &alice).await.status(), 200);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_admin_deletes_an_ended_attempts_files_with_a_reason(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        use pedagog_store::db::accounts::set_role;
        let (url, id, outbox) = alices_session_signed_in(&pool, None).await;
        let t = "daemon-token";
        let files = [entry("notes.txt", b"my password")];
        snapshot(&url, t, "submit", &files).await;
        put(&url, t, b"my password").await;
        assert_eq!(snapshot(&url, t, "submit", &files).await.0, 201);
        let attempt = store::session(&pool, id).await?.unwrap().attempt.id;
        set_role(&pool, "admin@ufl.edu", pedagog_store::GlobalRole::Admin).await?;
        let admin = login(&url, &outbox, "admin@ufl.edu").await;
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let path = format!("{url}/courses/cop3502-f26/attempts/{attempt}/files");
        let delete = |token: String, reason: &'static str| {
            let path = path.clone();
            async move {
                reqwest::Client::new()
                    .delete(path)
                    .bearer_auth(token)
                    .header("content-type", "application/json")
                    .body(serde_json::json!({ "reason": reason }).to_string())
                    .send()
                    .await
                    .unwrap()
            }
        };
        assert_eq!(delete(prof, "because").await.status(), 403, "admins only");
        assert_eq!(
            delete(admin.clone(), "because").await.status(),
            409,
            "still going"
        );
        let change = store::Change {
            actor: None,
            details: "{}",
        };
        store::end(&pool, attempt, store::EndedHow::Time, None, change).await?;
        assert_eq!(delete(admin.clone(), "  ").await.status(), 400, "no reason");
        let wrong = reqwest::Client::new()
            .delete(format!(
                "{url}/courses/cop3502-f26/attempts/{}/files",
                attempt + 99
            ))
            .bearer_auth(&admin)
            .header("content-type", "application/json")
            .body(r#"{"reason": "x"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(wrong.status(), 404);
        let r = delete(admin, "a password in notes.txt").await;
        assert_eq!(r.status(), 200);
        assert_eq!(json(r).await["copies"], 1);
        let a = store::session(&pool, id).await?.unwrap().attempt;
        assert!(
            db::of_student(&pool, a.assignment_id, a.user_id)
                .await?
                .is_empty()
        );
        let kinds: Vec<String> =
            sqlx::query_scalar("SELECT kind FROM submission_history WHERE kind = 'files_deleted'")
                .fetch_all(&pool)
                .await?;
        assert_eq!(kinds.len(), 1);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_copy_sends_only_the_contents_the_store_lacks(pool: PgPool) -> sqlx::Result<()> {
        let (url, _) = alices_session(&pool, None).await;
        let t = "daemon-token";
        let files = [
            entry("main.py", b"print(1)\n"),
            entry("src/a.py", b"a = 1\n"),
        ];
        let (status, reply) = snapshot(&url, t, "checkpoint", &files).await;
        assert_eq!(status, 200, "{reply}");
        let mut want = vec![sha(b"print(1)\n"), sha(b"a = 1\n")];
        want.sort();
        assert_eq!(reply["missing"], serde_json::json!(want));
        assert_eq!(put(&url, t, b"print(1)\n").await, 204);
        assert_eq!(
            put(&url, t, b"print(1)\n").await,
            204,
            "again: nothing to do"
        );
        let wrong = send(
            reqwest::Method::PUT,
            &format!("{url}/session/blobs/{}", sha(b"a = 1\n")),
            t,
            Some(b"a = 2\n".to_vec()),
        )
        .await;
        assert_eq!(wrong.status(), 400, "contents that don't match their hash");
        let (_, reply) = snapshot(&url, t, "checkpoint", &files).await;
        assert_eq!(reply["missing"], serde_json::json!([sha(b"a = 1\n")]));
        assert_eq!(put(&url, t, b"a = 1\n").await, 204);
        let (status, reply) = snapshot(&url, t, "checkpoint", &files).await;
        assert_eq!(status, 201, "{reply}");
        assert_eq!(reply["snapshot"]["kind"], "checkpoint");
        assert_eq!(reply["snapshot"]["files"], 2);
        // A second copy with one file changed sends only that file.
        let changed = [
            entry("main.py", b"print(2)\n"),
            entry("src/a.py", b"a = 1\n"),
        ];
        let (_, reply) = snapshot(&url, t, "submit", &changed).await;
        assert_eq!(reply["missing"], serde_json::json!([sha(b"print(2)\n")]));

        // Restoring: the list, the manifest and the contents.
        let list: serde_json::Value = send(
            reqwest::Method::GET,
            &format!("{url}/session/snapshots"),
            t,
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
        assert_eq!(list[0]["current"], true);
        let checkpoint: serde_json::Value = send(
            reqwest::Method::GET,
            &format!("{url}/session/checkpoint"),
            t,
            None,
        )
        .await
        .json()
        .await
        .unwrap();
        assert_eq!(checkpoint["files"][0]["path"], "main.py");
        let id = checkpoint["snapshot"]["id"].as_i64().unwrap();
        let shown = send(
            reqwest::Method::GET,
            &format!("{url}/session/snapshots/{id}"),
            t,
            None,
        )
        .await;
        assert_eq!(shown.status(), 200);
        let got = send(
            reqwest::Method::GET,
            &format!("{url}/session/snapshots/{id}/blobs/{}", sha(b"a = 1\n")),
            t,
            None,
        )
        .await;
        assert_eq!(got.bytes().await.unwrap().as_ref(), b"a = 1\n");
        let other = send(
            reqwest::Method::GET,
            &format!("{url}/session/snapshots/{id}/blobs/{}", sha(b"print(2)\n")),
            t,
            None,
        )
        .await;
        assert_eq!(other.status(), 404, "not in this copy");
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn copies_need_the_sessions_token(pool: PgPool) -> sqlx::Result<()> {
        let (url, _) = alices_session(&pool, None).await;
        let files = [entry("main.py", b"x")];
        assert_eq!(
            snapshot(&url, "someone-else", "checkpoint", &files).await.0,
            401
        );
        assert_eq!(put(&url, "someone-else", b"x").await, 401);
        let list = send(
            reqwest::Method::GET,
            &format!("{url}/session/snapshots"),
            "nope",
            None,
        )
        .await;
        assert_eq!(list.status(), 401);
        let none = send(
            reqwest::Method::GET,
            &format!("{url}/session/checkpoint"),
            "daemon-token",
            None,
        )
        .await;
        assert_eq!(none.status(), 404, "no checkpoint yet");
        let (status, _) = snapshot(&url, "daemon-token", "final", &files).await;
        assert_eq!(status, 409, "not before the attempt ends");
        let bad = [serde_json::json!({"path": "../etc/passwd", "sha256": sha(b"x"), "size": 1})];
        assert_eq!(
            snapshot(&url, "daemon-token", "checkpoint", &bad).await.0,
            400
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_copy_over_the_limit_names_the_biggest_folders(pool: PgPool) -> sqlx::Result<()> {
        let policy = serde_json::json!({"workspace": {"snapshot_limit": "1KB"}});
        let (url, _) = alices_session(&pool, Some(policy)).await;
        let big = serde_json::json!({"path": "data/big.csv", "sha256": sha(b"big"), "size": 900});
        let files = [big, entry("main.py", &[b'x'; 200])];
        let (status, over) = snapshot(&url, "daemon-token", "checkpoint", &files).await;
        assert_eq!(status, 413, "{over}");
        assert_eq!(
            (over["bytes"].as_u64(), over["limit"].as_u64()),
            (Some(1100), Some(1000))
        );
        assert_eq!(over["biggest"][0]["path"], "data");
        assert!(
            over["error"].as_str().unwrap().contains("data (900 bytes)"),
            "{over}"
        );
        assert_eq!(
            snapshot(&url, "daemon-token", "submit", &files).await.0,
            413
        );
        assert_eq!(
            put(&url, "daemon-token", &[b'y'; 1001]).await,
            413,
            "one file over it too"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_ended_attempts_final_copy_comes_once(pool: PgPool) -> sqlx::Result<()> {
        let policy = serde_json::json!({"workspace": {"snapshot_limit": "1KB"}});
        let (url, id) = alices_session(&pool, Some(policy)).await;
        let attempt = store::session(&pool, id).await?.unwrap().attempt.id;
        let change = store::Change {
            actor: None,
            details: "{}",
        };
        store::end(&pool, attempt, store::EndedHow::Time, None, change).await?;
        let files = [entry("main.py", &[b'x'; 2000])];
        let t = "daemon-token";
        assert_eq!(
            snapshot(&url, t, "checkpoint", &files).await.0,
            401,
            "stopped"
        );
        let list = send(
            reqwest::Method::GET,
            &format!("{url}/session/snapshots"),
            t,
            None,
        )
        .await;
        assert_eq!(list.status(), 401);
        let (status, reply) = snapshot(&url, t, "final", &files).await;
        assert_eq!(
            status, 200,
            "over the limit, but a final copy is always taken: {reply}"
        );
        assert_eq!(put(&url, t, &[b'x'; 2000]).await, 204);
        let (status, reply) = snapshot(&url, t, "final", &files).await;
        assert_eq!(status, 201, "{reply}");
        assert_eq!(reply["snapshot"]["kind"], "final");
        assert_eq!(
            snapshot(&url, t, "final", &files).await.0,
            401,
            "taken: the token is done"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_idle_stop_takes_one_last_checkpoint(pool: PgPool) -> sqlx::Result<()> {
        let policy = serde_json::json!({"workspace": {"snapshot_limit": "1KB"}});
        let (url, id) = alices_session(&pool, Some(policy)).await;
        store::stop(&pool, id, store::StopReason::Idle).await?;
        let t = "daemon-token";
        let big = [entry("main.py", &[b'x'; 2000])];
        assert_eq!(
            snapshot(&url, t, "checkpoint", &big).await.0,
            413,
            "the limit still holds"
        );
        assert_eq!(snapshot(&url, t, "final", &big).await.0, 409, "not ended");
        assert_eq!(snapshot(&url, t, "submit", &big).await.0, 401);
        let files = [entry("main.py", b"last")];
        let (status, reply) = snapshot(&url, t, "checkpoint", &files).await;
        assert_eq!(
            (status, reply["missing"].as_array().map(Vec::len)),
            (200, Some(1))
        );
        assert_eq!(put(&url, t, b"last").await, 204);
        let (status, reply) = snapshot(&url, t, "checkpoint", &files).await;
        assert_eq!(status, 201, "{reply}");
        assert_eq!(reply["snapshot"]["kind"], "checkpoint");
        assert_eq!(
            snapshot(&url, t, "checkpoint", &files).await.0,
            401,
            "one: the token is done"
        );
        Ok(())
    }
}
