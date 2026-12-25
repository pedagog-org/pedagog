//! The workspace's copies, on their own thread: a checkpoint every couple of
//! minutes if anything changed, the final copy once the attempt has ended,
//! the student's earlier copies into `~/history`, and restores; and the
//! terminal record, saved with each checkpoint and as the attempt ends. Also the
//! pod's other steps: `refill` (an init container) and `final` (the Job that
//! takes the final copy when the daemon couldn't).

use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pedagog_core::api::{
    FileEntry, FileWarning, LocalCopy, LocalRestorable, LocalSnapshot, Manifest, OverLimit,
    RestorePlan, RestoreRequest, SnapshotInfo, SnapshotKind, WorkspaceSubmitted,
};
use pedagog_core::snapshot::Rules;

use crate::Shared;
use crate::copies::{Api, CopyError, Failed};
use crate::history::{self, History, Room};
use crate::mirror::now_ms;
use crate::record::SharedRecorder;
use crate::walk::{Walked, Walker, manifest_hash};

/// Paths named in a warning about unreadable files.
const NAMED: usize = 5;

#[derive(Debug)]
pub struct Files {
    api: Api,
    walker: Walker,
    /// `submission_dir`'s files, without rebuildable folders and clutter
    /// (the assignment's `snapshot.exclude` doesn't apply).
    submitter: Walker,
    history: History,
    /// The manifest last stored as a checkpoint, or refused as too big.
    last: Option<String>,
    /// The workspace's files before the last restore (kept in `~/history/undo`).
    undo: Option<Vec<FileEntry>>,
    final_done: bool,
    /// The last checkpoint, after a stop for idle, is sent or refused.
    stop_done: bool,
    /// The terminal record, when this session keeps one.
    recorder: Option<SharedRecorder>,
}

pub type SharedFiles = Arc<Mutex<Files>>;

/// Why a restore can't be planned: an HTTP status and what to say.
pub type Refusal = (u16, String);

fn copy_of(info: &SnapshotInfo) -> LocalCopy {
    LocalCopy {
        at: info.created_at.clone(),
        files: info.files,
        bytes: info.bytes,
    }
}

fn warn(shared: &Shared, kind: SnapshotKind, message: String, over: Option<OverLimit>) {
    tracing::warn!(?kind, "{message}");
    if let Ok(mut m) = shared.lock() {
        let at = m.now_text(now_ms());
        m.warn(FileWarning {
            at,
            kind,
            message,
            over,
        });
    }
}

/// Why a submit wasn't taken.
#[derive(Debug)]
pub enum NotSubmitted {
    /// The workspace is over the student's size limit for copies.
    Over(OverLimit),
    /// An HTTP status and what to say: the api's or jobs' refusal (the
    /// files, the rules, the attempt's end), or why it couldn't be sent.
    Said(u16, String),
}

impl Files {
    pub fn new(api: Api, walker: Walker, submitter: Walker, history: History) -> Self {
        Files {
            api,
            walker,
            submitter,
            history,
            last: None,
            undo: None,
            final_done: false,
            stop_done: false,
            recorder: None,
        }
    }

    /// Keep the terminal record too.
    pub fn with_record(mut self, recorder: SharedRecorder) -> Self {
        self.recorder = Some(recorder);
        self
    }

    /// Read the attempt's record back from the api, once, so this pod's
    /// carries on from it.
    pub fn load_record(&mut self) {
        let Some(r) = &self.recorder else { return };
        if r.lock().map_or(true, |r| r.loaded()) {
            return;
        }
        match self.api.record() {
            Ok(state) => {
                if let Ok(mut r) = r.lock() {
                    r.load(state);
                }
            }
            Err(e) => tracing::warn!("reading the terminal record back: {}", e.why),
        }
    }

    /// Save the terminal record if it changed (or `always`), as final once
    /// the attempt has ended, and write its text in `~/history`.
    pub fn save_record(&mut self, attempt: i32, finished: bool, always: bool) {
        let Some(r) = self.recorder.clone() else {
            return;
        };
        let Some((json, changes)) = r.lock().ok().and_then(|r| r.to_save(always)) else {
            return;
        };
        let json = match json {
            Ok(j) => j,
            Err(why) => return tracing::warn!("writing the terminal record: {why}"),
        };
        let saved = self.api.save_record(&json, finished);
        drop(json);
        let Ok(mut r) = r.lock() else { return };
        match saved {
            Ok(s) => r.saved(changes, s.saved_at, s.limit, finished),
            // Refused: the api won't take it (it's final, or the token's done).
            Err(Failed {
                status: Some(401 | 403 | 409),
                why,
            }) => {
                tracing::warn!("the terminal record wasn't saved: {why}");
                r.give_up();
            }
            Err(e) => tracing::warn!("the terminal record wasn't saved: {}", e.why),
        }
        if let Err(why) = r.write_text(self.history.dir(), attempt) {
            tracing::warn!("the terminal record in ~/history: {why}");
        }
    }

    /// Walk the workspace, warning about files it couldn't read.
    fn walk(&mut self, shared: &Shared, kind: SnapshotKind) -> Walked {
        let walked = self.walker.walk();
        if !walked.unreadable.is_empty() {
            let mut named = walked.unreadable[..walked.unreadable.len().min(NAMED)].join(", ");
            if walked.unreadable.len() > NAMED {
                named.push_str(&format!(" and {} more", walked.unreadable.len() - NAMED));
            }
            warn(
                shared,
                kind,
                format!("these couldn't be read, so copies leave them out: {named}"),
                None,
            );
        }
        walked
    }

    /// Store a checkpoint, if anything changed since the last.
    pub fn checkpoint(&mut self, shared: &Shared) {
        self.send_checkpoint(shared, false);
    }

    /// After a stop for idle, the last checkpoint, once: sent even if
    /// nothing changed, so the controller stops waiting for it.
    pub fn last_checkpoint(&mut self, shared: &Shared) {
        if !self.stop_done {
            self.stop_done = self.send_checkpoint(shared, true);
        }
    }

    /// Whether it's done with: stored, or refused.
    fn send_checkpoint(&mut self, shared: &Shared, always: bool) -> bool {
        let kind = SnapshotKind::Checkpoint;
        let walked = self.walk(shared, kind);
        let hash = manifest_hash(&walked.manifest);
        if !always && self.last.as_ref() == Some(&hash) {
            return true;
        }
        match self.api.send(kind, self.walker.root(), &walked.manifest) {
            Ok(info) => {
                self.last = Some(hash);
                if let Ok(mut m) = shared.lock() {
                    m.set_checkpoint(copy_of(&info));
                }
                true
            }
            Err(CopyError::Over(over)) => {
                self.last = Some(hash);
                let message = format!("no checkpoint saved: {}", over.error);
                warn(shared, kind, message, Some(over));
                true
            }
            Err(e @ CopyError::Refused(..)) => {
                warn(shared, kind, format!("no checkpoint saved: {e}"), None);
                true
            }
            Err(e) => {
                warn(shared, kind, format!("no checkpoint saved: {e}"), None);
                false
            }
        }
    }

    /// Store the ended attempt's final copy, once.
    pub fn final_copy(&mut self, shared: &Shared) {
        if self.final_done {
            return;
        }
        let kind = SnapshotKind::Final;
        let walked = self.walk(shared, kind);
        match self.api.send(kind, self.walker.root(), &walked.manifest) {
            Ok(info) => {
                self.final_done = true;
                if let Ok(mut m) = shared.lock() {
                    m.set_final(copy_of(&info));
                }
            }
            // Taken already, or refused: trying again won't change it.
            Err(e @ (CopyError::Refused(..) | CopyError::Over(_))) => {
                self.final_done = true;
                warn(shared, kind, format!("the final copy: {e}"), None);
            }
            Err(e) => warn(shared, kind, format!("the final copy: {e}"), None),
        }
    }

    /// `POST /v1/submit`: submit `submission_dir`'s files, with a snapshot
    /// of the workspace. Only what the student could do themselves: the
    /// api decides whether it's taken, and jobs applies the rules.
    pub fn submit(&mut self, shared: &Shared) -> Result<WorkspaceSubmitted, NotSubmitted> {
        let submitted_at = shared.lock().ok().map(|m| m.now_text(now_ms()));
        let snapshot = self.walk(shared, SnapshotKind::Submit).manifest;
        let walked = self.submitter.walk();
        if !walked.unreadable.is_empty() {
            return Err(NotSubmitted::Said(
                422,
                format!(
                    "these couldn't be read, so nothing was submitted: {}",
                    walked.unreadable.join(", ")
                ),
            ));
        }
        let done = self.api.submit(
            self.walker.root(),
            &snapshot,
            self.submitter.root(),
            &walked.manifest,
            submitted_at,
        );
        match done {
            Ok(done) => {
                if let Err(e) = self.fill_history() {
                    tracing::info!("filling ~/history after a submit: {}", e.why);
                }
                Ok(done)
            }
            Err(CopyError::Over(over)) => Err(NotSubmitted::Over(over)),
            Err(CopyError::Refused(status, why)) => Err(NotSubmitted::Said(status, why)),
            Err(CopyError::Failed(why)) => Err(NotSubmitted::Said(
                502,
                format!("the submission couldn't be sent: {why}"),
            )),
        }
    }

    /// Put the student's copies at this assignment not yet in `~/history`
    /// there, newest first, while they fit; the copies, all of them.
    pub fn fill_history(&mut self) -> Result<Vec<SnapshotInfo>, Failed> {
        let listed = self.api.list()?;
        for deleted in listed.iter().filter(|i| i.deleted_at.is_some()) {
            if let Err(why) = self.history.mark_deleted(deleted) {
                tracing::info!(snapshot = deleted.id, "a deleted copy's note: {why}");
            }
        }
        let mut newest: Vec<&SnapshotInfo> = listed
            .iter()
            .filter(|i| {
                i.deleted_at.is_none()
                    && history::folder(i).is_some()
                    && self.history.of(i.id).is_none()
            })
            .collect();
        newest.sort_by_key(|i| std::cmp::Reverse(i.id));
        for info in newest {
            if let Err(why) = self.keep_copy(info, Room::Older) {
                tracing::info!(snapshot = info.id, "not in ~/history: {why}");
            }
        }
        Ok(listed)
    }

    /// Put copy `info` in `~/history`.
    fn keep_copy(&mut self, info: &SnapshotInfo, room: Room) -> Result<PathBuf, String> {
        let m = self.api.manifest(info.id).map_err(|e| e.why)?;
        let Files { api, history, .. } = self;
        let mut fetch =
            |f: &FileEntry, to: &Path| api.fetch(info.id, &f.sha256, to).map_err(|e| e.why);
        history.copy(info, &m.files, &mut fetch, room)
    }

    /// `GET /v1/restore`.
    pub fn restorable(&mut self) -> Result<LocalRestorable, Refusal> {
        let listed = self.fill_history().map_err(api_refusal)?;
        let snapshots = listed
            .into_iter()
            .filter(|i| history::folder(i).is_some())
            .map(|info| LocalSnapshot {
                path: self
                    .history
                    .of(info.id)
                    .or_else(|| self.history.deleted_of(info.id))
                    .map(|p| p.display().to_string()),
                info,
            })
            .collect();
        Ok(LocalRestorable {
            snapshots,
            undo: self
                .undo
                .as_ref()
                .map(|_| self.undo_dir().display().to_string()),
        })
    }

    /// [`history::plan`], into this workspace.
    fn plan(
        &self,
        from: &Path,
        want: &[FileEntry],
        now: &[FileEntry],
        undo: Option<&Path>,
    ) -> RestorePlan {
        RestorePlan {
            workspace: self.walker.root().display().to_string(),
            ..history::plan(from, want, now, undo)
        }
    }

    fn undo_dir(&self) -> PathBuf {
        self.history.dir().join("undo")
    }

    /// `POST /v1/restore`: keep the workspace as it is in `~/history/undo`,
    /// then say what restoring takes.
    pub fn restore(&mut self, req: &RestoreRequest) -> Result<RestorePlan, Refusal> {
        let now = self.walker.walk().manifest.files;
        if req.undo {
            let files = self
                .undo
                .as_ref()
                .ok_or((404, "there's no restore to undo".to_owned()))?;
            return Ok(self.plan(&self.undo_dir(), files, &now, None));
        }
        let chosen = [
            req.snapshot.is_some(),
            req.attempt.is_some(),
            req.submission.is_some(),
        ];
        if chosen.iter().filter(|c| **c).count() != 1 {
            return Err((
                400,
                "say one of snapshot, attempt, submission or undo".into(),
            ));
        }
        let listed = self.fill_history().map_err(api_refusal)?;
        let info = listed
            .iter()
            .filter(|i| history::folder(i).is_some())
            .find(|i| {
                req.snapshot == Some(i.id)
                    || (req.attempt == Some(i.attempt) && i.kind == SnapshotKind::Final)
                    || (req.submission.is_some() && req.submission == i.submission)
            })
            .ok_or((404, "there's no such copy to restore".to_owned()))?;
        if let Some(at) = &info.deleted_at {
            return Err((
                410,
                format!(
                    "{}, so its files can't be restored",
                    history::deleted_said(at)
                ),
            ));
        }
        let info = info.clone();
        if self.history.of(info.id).is_none() {
            self.keep_copy(&info, Room::Any).map_err(|why| (507, why))?;
        }
        self.history.pin(info.id);
        let (from, want) = self
            .history
            .of(info.id)
            .zip(self.history.files_of(info.id))
            .map(|(p, f)| (p.to_owned(), f.to_vec()))
            .ok_or((500, "that copy isn't in ~/history".to_owned()))?;
        if req.preview {
            return Ok(self.plan(&from, &want, &now, None));
        }
        let undo = self
            .history
            .fill(
                "undo",
                &now,
                &mut history::from_workspace(self.walker.root()),
            )
            .map_err(|why| (409, why))?;
        self.undo = Some(now.clone());
        Ok(self.plan(&from, &want, &now, Some(&undo)))
    }
}

fn api_refusal(f: Failed) -> Refusal {
    (502, format!("the api: {}", f.why))
}

/// Keep the session's copies until the process ends.
pub fn keep(files: SharedFiles, shared: Shared, every: Duration) {
    let tick = Duration::from_secs(5).min(every);
    let mut next = Instant::now() + every;
    let mut filled = false;
    loop {
        std::thread::sleep(tick);
        let Some(view) = shared.lock().ok().and_then(|m| m.session().cloned()) else {
            continue;
        };
        let Ok(mut f) = files.lock() else {
            return;
        };
        // The record goes first: once the final copy (or the idle stop's
        // last checkpoint) is in, the token is done.
        if view.state == "ended" {
            if !f.final_done {
                f.save_record(view.attempt, true, true);
            }
            f.final_copy(&shared);
            continue;
        }
        if view.session == "stopped" && view.stop_reason.as_deref() == Some("idle") {
            if !f.stop_done {
                f.save_record(view.attempt, false, true);
            }
            f.last_checkpoint(&shared);
            continue;
        }
        if view.session != "ready" {
            continue;
        }
        if !filled {
            filled = f.fill_history().is_ok();
        }
        f.load_record();
        if Instant::now() >= next {
            next = Instant::now() + every;
            f.checkpoint(&shared);
            f.save_record(view.attempt, false, false);
            if let Err(e) = f.fill_history() {
                tracing::warn!("filling ~/history: {}", e.why);
            }
        }
    }
}

/// The api's settings, as the pod's other steps have them.
fn api_from_env() -> Result<Api, String> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let base = var("PEDAGOG_API").ok_or("PEDAGOG_API must be the api's address")?;
    let token = var("PEDAGOG_TOKEN_FILE").unwrap_or_else(|| "/var/run/pedagog/token".into());
    Api::new(&base, Path::new(&token))
}

/// What a step that fills `root` ignores there.
fn ignored(name: &str) -> bool {
    matches!(name, "lost+found" | FILLING | FILLED)
}

const FILLING: &str = ".pedagog-refill";
const FILLED: &str = ".pedagog-refilled";

fn io(what: &Path) -> impl Fn(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", what.display())
}

fn has_files(root: &Path) -> Result<bool, String> {
    for entry in std::fs::read_dir(root).map_err(io(root))? {
        let entry = entry.map_err(io(root))?;
        if !entry.file_name().to_str().is_some_and(ignored) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// `pedagog-daemon refill DIR`: an empty workspace (its volume was lost)
/// gets the attempt's latest checkpoint back; with none, the starter files
/// fill it next. The files are fetched beside it and moved in only once all
/// are there, so an interrupted refill starts over.
pub fn refill(dir: &str) -> Result<(), String> {
    refill_from(&api_from_env()?, Path::new(dir), Duration::from_secs(120))
}

fn refill_from(api: &Api, root: &Path, patience: Duration) -> Result<(), String> {
    let filled = root.join(FILLED);
    if filled.exists() {
        return move_in(&filled, root);
    }
    if has_files(root)? {
        tracing::info!("the workspace has its files");
        return Ok(());
    }
    let since = Instant::now();
    let checkpoint = loop {
        match api.checkpoint() {
            Ok(c) => break c,
            // The token isn't recorded yet, or the api isn't reachable yet.
            Err(Failed {
                status: None | Some(401 | 502 | 503),
                why,
            }) if since.elapsed() < patience => {
                tracing::info!("waiting for the api: {why}");
                std::thread::sleep(Duration::from_secs(2).min(patience / 20));
            }
            Err(e) => return Err(format!("reading the checkpoint: {}", e.why)),
        }
    };
    let Some(checkpoint) = checkpoint else {
        tracing::info!("no checkpoint: the starter files fill the workspace");
        return Ok(());
    };
    let filling = root.join(FILLING);
    let _ = std::fs::remove_dir_all(&filling);
    let mut fetched: HashMap<&str, PathBuf> = HashMap::new();
    for f in &checkpoint.files {
        let to = filling.join(&f.path);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(io(parent))?;
        }
        match fetched.get(f.sha256.as_str()) {
            Some(already) => drop(std::fs::copy(already, &to).map_err(io(&to))?),
            None => {
                api.fetch(checkpoint.snapshot.id, &f.sha256, &to)
                    .map_err(|e| e.why)?;
                fetched.insert(&f.sha256, to.clone());
            }
        }
        let mode = if f.executable { 0o755 } else { 0o644 };
        std::fs::set_permissions(&to, std::fs::Permissions::from_mode(mode)).map_err(io(&to))?;
    }
    std::fs::create_dir_all(&filling).map_err(io(&filling))?;
    std::fs::rename(&filling, &filled).map_err(io(&filled))?;
    move_in(&filled, root)?;
    tracing::info!(
        files = checkpoint.files.len(),
        at = %checkpoint.snapshot.created_at,
        "refilled the workspace from its checkpoint"
    );
    Ok(())
}

/// Move what's in `filled` into `root`, then remove it.
fn move_in(filled: &Path, root: &Path) -> Result<(), String> {
    for entry in std::fs::read_dir(filled).map_err(io(filled))? {
        let entry = entry.map_err(io(filled))?;
        let to = root.join(entry.file_name());
        std::fs::rename(entry.path(), &to).map_err(io(&to))?;
    }
    std::fs::remove_dir(filled).map_err(io(filled))
}

/// `pedagog-daemon final DIR`: the ended attempt's final copy of the
/// workspace at `DIR`, when its daemon couldn't take it.
pub fn final_copy(dir: &str) -> Result<(), String> {
    let rules = Rules::from_json(std::env::var("PEDAGOG_SNAPSHOT_EXCLUDE").ok().as_deref())?;
    let mut walker = Walker::new(dir, rules);
    let walked = walker.walk();
    if !walked.unreadable.is_empty() {
        tracing::warn!(files = ?walked.unreadable, "left out: they couldn't be read");
    }
    send_final(&api_from_env()?, Path::new(dir), &walked.manifest)
}

fn send_final(api: &Api, root: &Path, manifest: &Manifest) -> Result<(), String> {
    match api.send(SnapshotKind::Final, root, manifest) {
        Ok(info) => {
            tracing::info!(
                snapshot = info.id,
                files = info.files,
                "took the final copy"
            );
            Ok(())
        }
        Err(CopyError::Refused(409, said)) => {
            tracing::info!("{said}");
            Ok(())
        }
        Err(e) => Err(format!("the final copy: {e}")),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use axum::Json;
    use axum::body::Bytes;
    use axum::extract::{Path as UrlPath, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::{get, post, put};
    use pedagog_core::api::{
        RestoreManifest, SnapshotReply, SnapshotUpload, WorkspaceSubmit, WorkspaceSubmitReply,
    };

    use crate::walk::sha256_of;
    use crate::walk::tests::Temp;

    /// A stand-in for the api's copies: contents by hash, copies by id.
    #[derive(Default)]
    pub(crate) struct Store {
        pub blobs: HashMap<String, Vec<u8>>,
        pub copies: Vec<RestoreManifest>,
        pub puts: Vec<String>,
        /// Refuse this many requests (401) first, as before the token's
        /// recorded.
        pub refuse: usize,
        /// Copies over this many bytes are refused (413).
        pub limit: Option<u64>,
        /// The attempt's terminal record, and whether it's final.
        pub record: Option<(pedagog_core::terminals::TerminalRecord, bool)>,
        pub record_limit: u64,
        /// Submits taken.
        pub submits: Vec<WorkspaceSubmit>,
    }

    pub(crate) type Fake = Arc<Mutex<Store>>;

    /// Whether to refuse this request, as before the token's recorded.
    fn refuse(store: &Fake, headers: &HeaderMap) -> bool {
        assert_eq!(headers["authorization"], "Bearer s3cret");
        let mut s = store.lock().unwrap();
        if s.refuse > 0 {
            s.refuse -= 1;
            return true;
        }
        false
    }

    async fn upload(
        State(store): State<Fake>,
        headers: HeaderMap,
        Json(body): Json<SnapshotUpload>,
    ) -> Response {
        if refuse(&store, &headers) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let mut s = store.lock().unwrap();
        let bytes = body.manifest.bytes();
        if let Some(limit) = s.limit.filter(|l| bytes > *l) {
            let over = OverLimit {
                error: format!("{bytes} is over {limit}"),
                bytes,
                limit,
                biggest: Vec::new(),
            };
            return (StatusCode::PAYLOAD_TOO_LARGE, Json(over)).into_response();
        }
        let mut missing: Vec<String> = body
            .manifest
            .files
            .iter()
            .filter(|f| !s.blobs.contains_key(&f.sha256))
            .map(|f| f.sha256.clone())
            .collect();
        missing.dedup();
        if !missing.is_empty() {
            let reply = SnapshotReply {
                missing,
                snapshot: None,
            };
            return Json(reply).into_response();
        }
        let info = SnapshotInfo {
            id: s.copies.len() as i64 + 1,
            kind: body.kind,
            attempt: 1,
            current: true,
            submission: None,
            created_at: format!("2026-12-21T10:00:0{}Z", s.copies.len()),
            files: body.manifest.files.len() as u32,
            bytes,
            deleted_at: None,
        };
        if body.kind == SnapshotKind::Checkpoint {
            s.copies
                .retain(|c| c.snapshot.kind != SnapshotKind::Checkpoint);
        }
        s.copies.push(RestoreManifest {
            snapshot: info.clone(),
            files: body.manifest.files,
        });
        let reply = SnapshotReply {
            missing: Vec::new(),
            snapshot: Some(info),
        };
        (StatusCode::CREATED, Json(reply)).into_response()
    }

    async fn submit(
        State(store): State<Fake>,
        headers: HeaderMap,
        Json(body): Json<WorkspaceSubmit>,
    ) -> Response {
        if refuse(&store, &headers) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let mut s = store.lock().unwrap();
        let bytes = body.snapshot.bytes();
        if let Some(limit) = s.limit.filter(|l| bytes > *l) {
            let over = OverLimit {
                error: format!("{bytes} is over {limit}"),
                bytes,
                limit,
                biggest: Vec::new(),
            };
            return (StatusCode::PAYLOAD_TOO_LARGE, Json(over)).into_response();
        }
        let mut missing: Vec<String> = body
            .snapshot
            .files
            .iter()
            .chain(&body.submission.files)
            .filter(|f| !s.blobs.contains_key(&f.sha256))
            .map(|f| f.sha256.clone())
            .collect();
        missing.sort();
        missing.dedup();
        if !missing.is_empty() {
            let reply = WorkspaceSubmitReply {
                missing,
                submitted: None,
            };
            return Json(reply).into_response();
        }
        if body.submission.files.is_empty() {
            let refusal = serde_json::json!({"error": "nothing to submit"});
            return (StatusCode::UNPROCESSABLE_ENTITY, Json(refusal)).into_response();
        }
        let id = s.submits.len() as i64 + 1;
        let snapshot = SnapshotInfo {
            id: 100 + id,
            kind: SnapshotKind::Submit,
            attempt: 1,
            current: true,
            submission: Some(id),
            created_at: "2026-12-21T10:00:00Z".into(),
            files: body.snapshot.files.len() as u32,
            bytes,
            deleted_at: None,
        };
        let receipt = pedagog_core::api::Receipt {
            files: body
                .submission
                .files
                .iter()
                .map(|f| f.path.clone())
                .collect(),
            ..Default::default()
        };
        s.submits.push(body);
        let done = WorkspaceSubmitted {
            submitted: pedagog_core::api::Submitted {
                submission_id: id,
                run_id: id,
                build_id: 1,
                tree_hash: "t".into(),
                queue_position: Some(1),
                receipt,
            },
            counted_at: "2026-12-21T10:00:00Z".into(),
            late: None,
            snapshot,
            submissions_left: None,
        };
        let reply = WorkspaceSubmitReply {
            missing: Vec::new(),
            submitted: Some(done),
        };
        (StatusCode::CREATED, Json(reply)).into_response()
    }

    async fn put_blob(
        State(store): State<Fake>,
        headers: HeaderMap,
        UrlPath(sha): UrlPath<String>,
        body: Bytes,
    ) -> Response {
        if refuse(&store, &headers) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        if sha256_of(&body[..]).unwrap() != sha {
            return StatusCode::BAD_REQUEST.into_response();
        }
        let mut s = store.lock().unwrap();
        s.puts.push(sha.clone());
        s.blobs.insert(sha, body.to_vec());
        StatusCode::NO_CONTENT.into_response()
    }

    async fn list(State(store): State<Fake>, headers: HeaderMap) -> Response {
        if refuse(&store, &headers) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let s = store.lock().unwrap();
        let infos: Vec<SnapshotInfo> = s.copies.iter().map(|c| c.snapshot.clone()).collect();
        Json(infos).into_response()
    }

    async fn show(State(store): State<Fake>, UrlPath(id): UrlPath<i64>) -> Response {
        let s = store.lock().unwrap();
        match s.copies.iter().find(|c| c.snapshot.id == id) {
            Some(c) => Json(c.clone()).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }

    async fn checkpoint(State(store): State<Fake>, headers: HeaderMap) -> Response {
        if refuse(&store, &headers) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let s = store.lock().unwrap();
        let kind = SnapshotKind::Checkpoint;
        match s.copies.iter().find(|c| c.snapshot.kind == kind) {
            Some(c) => Json(c.clone()).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }

    async fn get_record(State(store): State<Fake>, headers: HeaderMap) -> Response {
        if refuse(&store, &headers) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let s = store.lock().unwrap();
        Json(pedagog_core::api::RecordState {
            limit: s.record_limit.max(1),
            record: s.record.as_ref().map(|(r, _)| r.clone()),
            finished: s.record.as_ref().is_some_and(|(_, f)| *f),
        })
        .into_response()
    }

    async fn put_record(
        State(store): State<Fake>,
        headers: HeaderMap,
        Json(body): Json<pedagog_core::api::RecordUpload>,
    ) -> Response {
        if refuse(&store, &headers) {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        let mut s = store.lock().unwrap();
        if s.record.as_ref().is_some_and(|(_, f)| *f) {
            return StatusCode::CONFLICT.into_response();
        }
        s.record = Some((body.record, body.finished));
        Json(pedagog_core::api::RecordSaved {
            saved_at: "2026-12-21T10:00:00Z".into(),
            limit: s.record_limit.max(1),
        })
        .into_response()
    }

    async fn blob(
        State(store): State<Fake>,
        UrlPath((_, sha)): UrlPath<(i64, String)>,
    ) -> Response {
        match store.lock().unwrap().blobs.get(&sha) {
            Some(b) => b.clone().into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }

    /// Serve the stand-in api on its own thread; its address.
    pub(crate) fn fake_api(store: Fake) -> String {
        let app = axum::Router::new()
            .route("/api/session/snapshots", post(upload).get(list))
            .route("/api/session/snapshots/{id}", get(show))
            .route("/api/session/snapshots/{id}/blobs/{sha}", get(blob))
            .route("/api/session/checkpoint", get(checkpoint))
            .route("/api/session/submissions", post(submit))
            .route("/api/session/blobs/{sha}", put(put_blob))
            .route("/api/session/record", get(get_record).put(put_record))
            .with_state(store);
        serve_blocking(app)
    }

    /// Serve `app` on its own thread; its address.
    pub(crate) fn serve_blocking(app: axum::Router) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
                    axum::serve(listener, app).await.unwrap();
                });
        });
        url
    }

    /// Files for a workspace under `t`, with the api at `url`.
    pub(crate) fn files(t: &Temp, url: &str, rules: Rules) -> Files {
        std::fs::write(t.0.join("token"), "s3cret\n").unwrap();
        std::fs::create_dir_all(t.0.join("ws")).unwrap();
        Files::new(
            Api::new(url, &t.0.join("token")).unwrap(),
            Walker::new(t.0.join("ws"), rules),
            Walker::new(t.0.join("ws"), Rules::default()),
            History::new(t.0.join("history"), history::BUDGET),
        )
    }

    pub(crate) fn running() -> Shared {
        let shared = Shared::default();
        shared
            .lock()
            .unwrap()
            .apply(
                pedagog_core::api::stream::STATE,
                r#"{"now": "2026-12-21T10:00:00Z", "session": {"id": 7, "attempt": 1,
                    "state": "running", "session": "ready", "queue_position": null,
                    "ends_at": null, "host": "h", "stop_reason": null, "ended_how": null,
                    "message": null}}"#,
                now_ms(),
            )
            .unwrap();
        shared
    }

    #[test]
    fn a_checkpoint_sends_only_what_changed_and_the_api_lacks() {
        let t = Temp::new("keeper-dedupe");
        let store = Fake::default();
        let mut f = files(&t, &fake_api(store.clone()), Rules::default());
        let shared = running();
        t.write("ws/a.py", b"same");
        t.write("ws/b.py", b"same");
        t.write("ws/target/debug/big", b"rebuildable");
        f.checkpoint(&shared);
        assert_eq!(
            store.lock().unwrap().puts.len(),
            1,
            "the same contents once, not target/"
        );
        f.checkpoint(&shared);
        assert_eq!(
            store.lock().unwrap().copies.len(),
            1,
            "nothing changed: no copy"
        );
        t.write("ws/c.py", b"new");
        f.checkpoint(&shared);
        let s = store.lock().unwrap();
        assert_eq!(s.puts.len(), 2, "only the new contents");
        assert_eq!(s.copies.len(), 1, "the latest checkpoint only");
        assert_eq!(s.copies[0].files.len(), 3);
        let state = shared.lock().unwrap().state(0);
        assert_eq!(state.files.checkpoint.unwrap().files, 3);
        assert!(state.files.warnings.is_empty());
    }

    #[test]
    fn a_submit_sends_submission_dirs_files_and_a_snapshot_of_the_workspace() {
        let t = Temp::new("keeper-submit");
        let store = Fake::default();
        std::fs::write(t.0.join("token"), "s3cret\n").unwrap();
        let mut f = Files::new(
            Api::new(&fake_api(store.clone()), &t.0.join("token")).unwrap(),
            Walker::new(t.0.join("ws"), Rules::new(vec!["data/".into()]).unwrap()),
            Walker::new(t.0.join("ws/src"), Rules::default()),
            History::new(t.0.join("history"), history::BUDGET),
        );
        let shared = running();
        t.write("ws/src/main.py", b"print(1)");
        t.write("ws/src/__pycache__/main.pyc", b"rebuildable");
        t.write("ws/src/data/input.txt", b"in the submission");
        t.write("ws/notes.txt", b"only in the snapshot");
        t.write("ws/data/big.bin", b"excluded from snapshots");
        let done = f.submit(&shared).unwrap();
        assert_eq!(
            done.submitted.receipt.files,
            ["data/input.txt", "main.py"],
            "relative to submission_dir; snapshot.exclude doesn't apply"
        );
        let s = store.lock().unwrap();
        let sent = &s.submits[0];
        let paths: Vec<&str> = sent
            .snapshot
            .files
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        assert_eq!(
            paths,
            ["notes.txt", "src/main.py"],
            "the whole workspace by the snapshot rules, `data/` at any depth"
        );
        assert_eq!(s.puts.len(), 3, "each content once");
        assert!(
            sent.submitted_at.is_some(),
            "stamped by the session's clock"
        );
        drop(s);

        store.lock().unwrap().limit = Some(10);
        match f.submit(&shared) {
            Err(NotSubmitted::Over(over)) => assert_eq!(over.limit, 10),
            other => panic!("expected over the limit: {other:?}"),
        }
        store.lock().unwrap().limit = None;
        std::fs::remove_dir_all(t.0.join("ws/src")).unwrap();
        std::fs::create_dir_all(t.0.join("ws/src")).unwrap();
        match f.submit(&shared) {
            Err(NotSubmitted::Said(422, why)) => assert_eq!(why, "nothing to submit"),
            other => panic!("expected the api's refusal: {other:?}"),
        }
    }

    #[test]
    fn an_idle_stop_sends_one_last_checkpoint_even_unchanged() {
        let t = Temp::new("keeper-idle");
        let store = Fake::default();
        let mut f = files(&t, &fake_api(store.clone()), Rules::default());
        let shared = running();
        t.write("ws/a.py", b"a");
        f.checkpoint(&shared);
        f.last_checkpoint(&shared);
        f.last_checkpoint(&shared);
        let s = store.lock().unwrap();
        let stored: Vec<_> = s.copies.iter().map(|c| c.snapshot.id).collect();
        assert_eq!(stored, [2], "sent again though unchanged, then not again");
        assert_eq!(s.puts.len(), 1, "its contents were stored already");
    }

    #[test]
    fn a_checkpoint_over_the_limit_warns_the_student_once() {
        let t = Temp::new("keeper-over");
        let store = Fake::default();
        store.lock().unwrap().limit = Some(10);
        let mut f = files(
            &t,
            &fake_api(store.clone()),
            Rules::new(vec!["*.csv".into()]).unwrap(),
        );
        let shared = running();
        t.write("ws/data.bin", b"more than ten bytes");
        t.write("ws/data.csv", b"excluded, so not counted");
        f.checkpoint(&shared);
        f.checkpoint(&shared);
        let warnings = shared.lock().unwrap().state(0).files.warnings;
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert_eq!(
            warnings[0].over.as_ref().unwrap().bytes,
            19,
            "after excludes"
        );
        assert!(store.lock().unwrap().copies.is_empty());
        std::fs::remove_file(t.0.join("ws/data.bin")).unwrap();
        f.checkpoint(&shared);
        assert_eq!(
            store.lock().unwrap().copies.len(),
            1,
            "under the limit again"
        );
    }

    #[test]
    fn history_holds_the_copies_and_a_restore_keeps_an_undo() {
        let t = Temp::new("keeper-restore");
        let store = Fake::default();
        let mut f = files(&t, &fake_api(store.clone()), Rules::default());
        let shared = running();
        t.write("ws/main.py", b"v1");
        t.write("ws/old.py", b"old");
        f.final_copy(&shared);
        assert!(shared.lock().unwrap().state(0).files.final_copy.is_some());
        f.final_copy(&shared);
        assert_eq!(store.lock().unwrap().copies.len(), 1, "once");
        t.write("ws/main.py", b"v2");
        std::fs::remove_file(t.0.join("ws/old.py")).unwrap();
        t.write("ws/new.py", b"new");

        let restorable = f.restorable().unwrap();
        let path = restorable.snapshots[0].path.clone().unwrap();
        assert!(path.ends_with("attempt-1/final"), "{path}");
        assert_eq!(
            std::fs::read(Path::new(&path).join("old.py")).unwrap(),
            b"old"
        );
        assert_eq!(restorable.undo, None);

        let req = RestoreRequest {
            attempt: Some(1),
            ..Default::default()
        };
        let preview = f
            .restore(&RestoreRequest {
                preview: true,
                ..req.clone()
            })
            .unwrap();
        assert_eq!(preview.undo, None, "a preview keeps nothing");
        assert_eq!(f.restorable().unwrap().undo, None);
        let plan = f.restore(&req).unwrap();
        assert_eq!(
            (&preview.write, &preview.remove),
            (&plan.write, &plan.remove)
        );
        assert_eq!(
            (plan.from.as_str(), plan.write.clone()),
            (
                path.as_str(),
                vec!["main.py".to_owned(), "old.py".to_owned()]
            )
        );
        assert_eq!(plan.remove, ["new.py"]);
        let undo = PathBuf::from(plan.undo.unwrap());
        assert_eq!(std::fs::read(undo.join("main.py")).unwrap(), b"v2");
        assert_eq!(std::fs::read(undo.join("new.py")).unwrap(), b"new");
        let back = f
            .restore(&RestoreRequest {
                undo: true,
                ..Default::default()
            })
            .unwrap();
        assert!(
            back.write.is_empty() && back.remove.is_empty(),
            "nothing's applied yet"
        );
        let none = RestoreRequest {
            attempt: Some(2),
            ..Default::default()
        };
        assert_eq!(f.restore(&none).unwrap_err().0, 404);
        assert_eq!(f.restore(&RestoreRequest::default()).unwrap_err().0, 400);
        assert_eq!(
            plan.workspace,
            t.0.join("ws").display().to_string(),
            "what the paths are relative to"
        );
    }

    #[test]
    fn a_copy_an_admin_deleted_is_said_in_history_and_not_restored() {
        let t = Temp::new("keeper-deleted");
        let store = Fake::default();
        let mut f = files(&t, &fake_api(store.clone()), Rules::default());
        let shared = running();
        t.write("ws/notes.txt", b"a password");
        f.final_copy(&shared);
        let path = f.restorable().unwrap().snapshots[0].path.clone().unwrap();
        assert!(Path::new(&path).join("notes.txt").exists());

        store.lock().unwrap().copies[0].snapshot.deleted_at = Some("2026-12-22T15:04:00Z".into());
        let listed = f.restorable().unwrap();
        let deleted = &listed.snapshots[0];
        assert_eq!(deleted.path.as_deref(), Some(path.as_str()), "the note's");
        assert!(!Path::new(&path).join("notes.txt").exists(), "gone");
        assert!(Path::new(&path).join(history::DELETED).exists());
        let req = RestoreRequest {
            attempt: Some(1),
            ..Default::default()
        };
        let (status, why) = f.restore(&req).unwrap_err();
        assert_eq!(status, 410);
        assert_eq!(
            why,
            "Deleted by an admin on 2026-12-22 15:04 UTC, so its files can't be restored"
        );
    }

    #[test]
    fn a_lost_volume_refills_from_the_checkpoint() {
        let t = Temp::new("keeper-refill");
        let store = Fake::default();
        let url = fake_api(store.clone());
        let mut f = files(&t, &url, Rules::default());
        let shared = running();
        t.write("ws/main.py", b"print(1)");
        t.write("ws/bin/run", b"#!/bin/sh");
        t.write("ws/copy.py", b"print(1)");
        std::fs::set_permissions(
            t.0.join("ws/bin/run"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        f.checkpoint(&shared);

        let api = Api::new(&url, &t.0.join("token")).unwrap();
        let fresh = t.0.join("fresh");
        std::fs::create_dir_all(fresh.join("lost+found")).unwrap();
        // A refill cut short leaves its part-filled folder behind.
        std::fs::create_dir_all(fresh.join(FILLING).join("partial")).unwrap();
        store.lock().unwrap().refuse = 2;
        refill_from(&api, &fresh, Duration::from_secs(10)).unwrap();
        assert_eq!(std::fs::read(fresh.join("main.py")).unwrap(), b"print(1)");
        assert_eq!(std::fs::read(fresh.join("copy.py")).unwrap(), b"print(1)");
        let mode = std::fs::metadata(fresh.join("bin/run"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(!fresh.join(FILLING).exists() && !fresh.join(FILLED).exists());
        assert!(!fresh.join("partial").exists());

        std::fs::write(fresh.join("main.py"), "mine").unwrap();
        refill_from(&api, &fresh, Duration::from_secs(10)).unwrap();
        assert_eq!(
            std::fs::read(fresh.join("main.py")).unwrap(),
            b"mine",
            "files there stay"
        );

        let empty = t.0.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        store.lock().unwrap().copies.clear();
        refill_from(&api, &empty, Duration::from_secs(10)).unwrap();
        assert!(
            !has_files(&empty).unwrap(),
            "no checkpoint: left for the starter files"
        );
    }

    fn terminal(r: &SharedRecorder, pid: u32, output: &str) {
        use pedagog_core::api::{TerminalEvent, TerminalEvents, TerminalOpen};
        let mut r = r.lock().unwrap();
        let t = r
            .open(
                &TerminalOpen { pid, command: None },
                "2026-12-21T10:00:00Z",
                None,
            )
            .unwrap();
        let body = TerminalEvents {
            key: t.key,
            events: vec![TerminalEvent::Output {
                ms: 0,
                text: output.into(),
            }],
            ..Default::default()
        };
        r.events(t.id, body, 0, |_| "2026-12-21T10:00:01Z".into())
            .unwrap();
    }

    fn texts(store: &Fake) -> Vec<String> {
        let s = store.lock().unwrap();
        let (r, _) = s.record.as_ref().expect("a record");
        r.output.iter().map(|c| c.text.clone()).collect()
    }

    #[test]
    fn the_record_goes_with_each_checkpoint_and_a_new_pod_carries_on_from_it() {
        let t = Temp::new("keeper-record");
        let store = Fake::default();
        store.lock().unwrap().record_limit = 10_000_000;
        let url = fake_api(store.clone());
        let recorder = SharedRecorder::default();
        let mut f = files(&t, &url, Rules::default()).with_record(recorder.clone());
        terminal(&recorder, 10, "before it's read back\n");
        f.save_record(1, false, false);
        assert!(
            store.lock().unwrap().record.is_none(),
            "not before it's read back"
        );
        f.load_record();
        f.save_record(1, false, false);
        assert_eq!(texts(&store), ["before it's read back\n"]);
        let text = std::fs::read_to_string(t.0.join("history/attempt-1/terminals.txt")).unwrap();
        assert!(text.contains("before it's read back"), "{text}");
        assert!(recorder.lock().unwrap().summary().saved_at.is_some());

        // The pod is killed; the next one's daemon carries on from what was
        // checkpointed. What came after the last checkpoint is lost.
        terminal(&recorder, 10, "after the checkpoint\n");
        drop(f);
        let next = SharedRecorder::default();
        let mut f = files(&t, &url, Rules::default()).with_record(next.clone());
        terminal(&next, 20, "the next pod\n");
        f.load_record();
        f.save_record(1, false, false);
        assert_eq!(texts(&store), ["before it's read back\n", "the next pod\n"]);
        let s = store.lock().unwrap();
        let labels: Vec<_> = s
            .record
            .as_ref()
            .unwrap()
            .0
            .terminals
            .iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(labels, [1, 2], "the next pod's terminal follows");
    }

    #[test]
    fn the_final_record_goes_before_the_final_copy_and_once() {
        let t = Temp::new("keeper-record-final");
        let store = Fake::default();
        store.lock().unwrap().record_limit = 10_000_000;
        let url = fake_api(store.clone());
        let recorder = SharedRecorder::default();
        let mut f = files(&t, &url, Rules::default()).with_record(recorder.clone());
        f.load_record();
        terminal(&recorder, 10, "the end\n");
        f.save_record(1, true, true);
        assert!(store.lock().unwrap().record.as_ref().unwrap().1, "final");
        assert!(recorder.lock().unwrap().finished());
        f.save_record(1, true, true);
        assert_eq!(texts(&store), ["the end\n"]);
    }

    #[test]
    fn without_record_terminals_nothing_is_recorded_or_saved() {
        let t = Temp::new("keeper-no-record");
        let store = Fake::default();
        let url = fake_api(store.clone());
        let mut f = files(&t, &url, Rules::default());
        f.load_record();
        f.save_record(1, false, true);
        f.save_record(1, true, true);
        assert!(store.lock().unwrap().record.is_none());
        assert!(!t.0.join("history/attempt-1/terminals.txt").exists());
    }

    #[test]
    fn the_final_step_sends_the_volume_once() {
        let t = Temp::new("keeper-final");
        let store = Fake::default();
        let url = fake_api(store.clone());
        let f = files(&t, &url, Rules::default());
        drop(f);
        t.write("ws/main.py", b"done");
        let api = Api::new(&url, &t.0.join("token")).unwrap();
        let walked = Walker::new(t.0.join("ws"), Rules::default()).walk();
        send_final(&api, &t.0.join("ws"), &walked.manifest).unwrap();
        let s = store.lock().unwrap();
        assert_eq!(s.copies[0].snapshot.kind, SnapshotKind::Final);
        assert_eq!(s.blobs.values().next().unwrap(), b"done");
    }
}
