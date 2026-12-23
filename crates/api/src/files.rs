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
//!   (the attempt's latest): a [`RestoreManifest`];
//! - `GET /api/session/snapshots/{id}/blobs/{sha256}`: a file's contents.
//!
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
    FileEntry, Manifest, OverLimit, RestoreManifest, SnapshotInfo, SnapshotKind, SnapshotReply,
    SnapshotUpload,
};
use pedagog_core::recipe::policy::Rules;
use pedagog_core::snapshot::{biggest, over_limit};
use pedagog_store::db::sessions::{AttemptState, Context, StopReason};
use pedagog_store::db::snapshots::{self as db, NewSnapshot, SnapshotRow, Taken};
use pedagog_store::objects::{Objects, workspace_file_key, workspace_manifest_key};
use sha2::{Digest, Sha256};

use crate::auth::hash_token;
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
    rows.iter()
        .map(|r| info(r, &c))
        .collect::<Result<Vec<_>, _>>()
        .map(Json)
}

/// Copy `id`, if it's this session's student's at this assignment.
async fn own_copy(state: &AppState, c: &Context, id: i64) -> Result<SnapshotRow, ApiError> {
    let found = db::get(&state.pool, id)
        .await
        .map_err(|e| internal("reading the copy", e))?;
    match found {
        Some((row, a, u)) if a == c.attempt.assignment_id && u == c.attempt.user_id => Ok(row),
        _ => Err(refused(StatusCode::NOT_FOUND, format!("no copy {id}"))),
    }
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

/// `GET /api/session/checkpoint`: the attempt's latest checkpoint, which
/// refills a lost volume; 404 if it has none.
pub async fn checkpoint(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<RestoreManifest>, ApiError> {
    objects(&state)?;
    let c = holder(&state, &headers).await?.live()?.c;
    let row = db::checkpoint(&state.pool, c.attempt.id)
        .await
        .map_err(|e| internal("reading the checkpoint", e))?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, "this attempt has no checkpoint"))?;
    restore_manifest(&state, &c, &row).await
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

    use crate::testing::{json, login, post, serve_sessions};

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
        (url, id)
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
