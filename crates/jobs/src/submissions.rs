//! `POST /internal/courses/{course}/assignments/{slug}/submissions?user=<id>[&by=<id>][&staff=true][&at=<RFC 3339>][&attempt=false]`
//! (from the api, which decides who may submit what): accept a
//! submission (several files, or one archive), normalize it with the
//! assignment's `submission:` rules, store it, and queue its grading run
//! against the current build.
//!
//! `POST /internal/attempts/{attempt}/submissions[?at=<RFC 3339>]` (from the
//! api, which has the files from the session's daemon): a workspace submit,
//! as one `.tar.gz` of `submission_dir`'s files, graded against the
//! attempt's build ([`normalize_workspace`]).
//!
//! `GET /internal/submissions/{id}` reports one.
//!
//! Normalization, in order: unpack a single archive (unless `archives: keep`),
//! drop OS clutter, strip one wrapping folder (`strip: auto`), apply
//! include/exclude, check required paths, check the size. Each step is
//! reported on the receipt.

use pedagog_core::api::{Receipt, Submitted};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::Path;

use axum::extract::{Multipart, Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Json, Response};
use pedagog_core::recipe::platform::PlatformKind;
use pedagog_core::recipe::submission::{Archives, Strip, SubmissionRules, Unmatched, is_junk};
use pedagog_core::snapshot::rebuildable;
use pedagog_store::db::{assignments as builds_db, queue, submissions as db};
use pedagog_store::objects::submission_key;
use pedagog_store::{Assignment, QueuedRun, SubmissionSource};
use serde::{Deserialize, Serialize};

use crate::archive::{self, ArchiveError, Entry, Limits, TreeFile};
use crate::http::error::{Refused, internal, refused};
use crate::intake::find_assignment;
use crate::settings::{RunSettings, settings_of};
use crate::state::AppState;

/// Size and count limits for one submission (jobs' ceiling; an assignment's
/// `max_size` can only lower the size).
#[derive(Clone, Copy, Debug)]
pub struct SubmissionLimits {
    pub max_bytes: u64,
    pub max_files: usize,
}

/// One uploaded part: a relative path and its bytes.
#[derive(Debug)]
pub struct Part {
    pub name: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug)]
pub struct Normalized {
    pub tree: BTreeMap<String, TreeFile>,
    pub receipt: Receipt,
}

const ARCHIVE_SUFFIXES: [&str; 3] = [".zip", ".tar.gz", ".tgz"];

pub fn normalize(
    parts: Vec<Part>,
    rules: &SubmissionRules,
    limits: &SubmissionLimits,
) -> Result<Normalized, Refused> {
    let bad = |m: String| refused(StatusCode::BAD_REQUEST, m);
    let too_large = |m: String| refused(StatusCode::PAYLOAD_TOO_LARGE, m);
    let mut receipt = Receipt::default();

    let single_archive = match parts.as_slice() {
        [only] if rules.archives == Archives::Unpack => {
            let lower = only.name.to_ascii_lowercase();
            ARCHIVE_SUFFIXES
                .iter()
                .find(|s| lower.ends_with(*s))
                .copied()
        }
        _ => None,
    };
    let mut tree = BTreeMap::new();
    if let Some(suffix) = single_archive {
        let Some(part) = parts.into_iter().next() else {
            return Err(bad("empty submission".to_owned()));
        };
        receipt.unpacked = Some(part.name.clone());
        tree = if suffix == ".zip" {
            unzip(&part.bytes, limits)?
        } else {
            untar(&part.bytes, limits)?
        };
    } else {
        if parts.len() > limits.max_files {
            return Err(too_large(format!(
                "more than {} files submitted",
                limits.max_files
            )));
        }
        for part in parts {
            let path = archive::normalize(Path::new(&part.name))
                .filter(|p| !p.is_empty())
                .ok_or_else(|| bad(format!("unsafe file name: {:?}", part.name)))?;
            let file = TreeFile {
                executable: false,
                content: part.bytes,
            };
            if tree.insert(path.clone(), file).is_some() {
                return Err(bad(format!("{path} was submitted twice")));
            }
        }
    }

    let before = tree.len();
    tree.retain(|path, _| !is_junk(path));
    receipt.junk = before - tree.len();

    // Not when the required paths are already where they belong (`src/main.c`).
    let satisfied_as_is =
        !rules.required.is_empty() && rules.required.iter().all(|r| tree.contains_key(r.as_str()));
    if rules.strip == Strip::Auto
        && !satisfied_as_is
        && let Some(folder) = wrapping_folder(&tree)
    {
        let prefix = format!("{folder}/");
        tree = tree
            .into_iter()
            .map(|(p, f)| (p[prefix.len()..].to_owned(), f))
            .collect();
        receipt.stripped = Some(folder);
    }
    by_the_rules(tree, rules, limits, receipt)
}

/// A workspace submit's files, as its daemon took them from
/// `submission_dir`: no archive is unpacked and no wrapping folder stripped
/// (a workspace has neither; `strip: auto` would drop a lone `src/`), and
/// the rebuildable folders go first, with OS clutter, so `unmatched:
/// refuse` never refuses over them. Then the assignment's rules.
pub fn normalize_workspace(
    mut tree: BTreeMap<String, TreeFile>,
    rules: &SubmissionRules,
    limits: &SubmissionLimits,
) -> Result<Normalized, Refused> {
    let mut receipt = Receipt::default();
    let before = tree.len();
    tree.retain(|path, _| !is_junk(path));
    receipt.junk = before - tree.len();
    let before = tree.len();
    tree.retain(|path, _| !rebuildable(path));
    receipt.rebuildable = before - tree.len();
    by_the_rules(tree, rules, limits, receipt)
}

/// The assignment's include/exclude, required paths and size, on files
/// already gathered.
fn by_the_rules(
    tree: BTreeMap<String, TreeFile>,
    rules: &SubmissionRules,
    limits: &SubmissionLimits,
    mut receipt: Receipt,
) -> Result<Normalized, Refused> {
    let unprocessable = |m: String| refused(StatusCode::UNPROCESSABLE_ENTITY, m);
    let too_large = |m: String| refused(StatusCode::PAYLOAD_TOO_LARGE, m);
    if tree.len() > limits.max_files {
        return Err(too_large(format!(
            "more than {} files submitted",
            limits.max_files
        )));
    }
    let (kept, ignored): (BTreeMap<_, _>, BTreeMap<_, _>) =
        tree.into_iter().partition(|(p, _)| rules.accepts(p));
    receipt.ignored = ignored.into_keys().collect();
    if rules.unmatched == Unmatched::Refuse && !receipt.ignored.is_empty() {
        return Err(unprocessable(format!(
            "not accepted by this assignment: {}",
            receipt.ignored.join(", ")
        )));
    }
    if kept.is_empty() {
        return Err(unprocessable(if receipt.ignored.is_empty() {
            "nothing to submit".to_owned()
        } else {
            format!(
                "nothing to submit: every file was left out by the rules ({})",
                receipt.ignored.join(", ")
            )
        }));
    }
    let missing: Vec<&str> = rules
        .required
        .iter()
        .map(|r| r.as_str())
        .filter(|r| !kept.contains_key(*r))
        .collect();
    if !missing.is_empty() {
        return Err(unprocessable(format!(
            "missing required files: {}",
            missing.join(", ")
        )));
    }
    receipt.size_bytes = kept.values().map(|f| f.content.len() as u64).sum();
    let max = rules
        .max_size
        .map_or(limits.max_bytes, |m| m.0.min(limits.max_bytes));
    if receipt.size_bytes > max {
        return Err(too_large(format!(
            "submission is {} bytes; the limit is {max}",
            receipt.size_bytes
        )));
    }
    receipt.files = kept.keys().cloned().collect();
    Ok(Normalized {
        tree: kept,
        receipt,
    })
}

/// The single top-level folder every file sits in, if there is one.
pub(crate) fn wrapping_folder(tree: &BTreeMap<String, TreeFile>) -> Option<String> {
    let mut folder: Option<&str> = None;
    for path in tree.keys() {
        let (first, _) = path.split_once('/')?;
        match folder {
            None => folder = Some(first),
            Some(f) if f == first => {}
            Some(_) => return None,
        }
    }
    folder.map(str::to_owned)
}

pub(crate) fn untar(
    bytes: &[u8],
    limits: &SubmissionLimits,
) -> Result<BTreeMap<String, TreeFile>, Refused> {
    let walk_limits = Limits {
        max_compressed_bytes: usize::MAX,
        max_unpacked_bytes: limits.max_bytes,
        max_files: limits.max_files,
    };
    let mut tree = BTreeMap::new();
    archive::walk(bytes, &walk_limits, |path, entry| {
        if let Entry::File {
            executable,
            content,
        } = entry
        {
            tree.insert(
                path.to_owned(),
                TreeFile {
                    executable,
                    content: content.to_vec(),
                },
            );
        }
        Ok(())
    })
    .map_err(archive_refused)?;
    Ok(tree)
}

pub(crate) fn unzip(
    bytes: &[u8],
    limits: &SubmissionLimits,
) -> Result<BTreeMap<String, TreeFile>, Refused> {
    let bad = |m: String| refused(StatusCode::BAD_REQUEST, m);
    let too_large = |m: String| refused(StatusCode::PAYLOAD_TOO_LARGE, m);
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes))
        .map_err(|e| bad(format!("not a zip archive: {e}")))?;
    if zip.len() > limits.max_files {
        return Err(too_large(format!(
            "archive has more than {} entries",
            limits.max_files
        )));
    }
    let mut tree = BTreeMap::new();
    let mut unpacked: u64 = 0;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|e| bad(format!("unreadable zip entry: {e}")))?;
        let name = entry
            .name()
            .map_err(|e| bad(format!("unreadable zip entry name: {e}")))?
            .into_owned();
        if entry.is_symlink() {
            return Err(bad(format!(
                "{name}: only regular files and directories are allowed (found a symlink)"
            )));
        }
        if entry.is_dir() {
            continue;
        }
        let path = archive::normalize(Path::new(&name))
            .filter(|p| !p.is_empty() && !name.contains('\\'))
            .ok_or_else(|| bad(format!("unsafe path in archive: {name}")))?;
        let remaining = limits.max_bytes.saturating_sub(unpacked);
        let mut content = Vec::new();
        (&mut entry)
            .take(remaining.saturating_add(1))
            .read_to_end(&mut content)
            .map_err(|e| bad(format!("{name}: unreadable: {e}")))?;
        unpacked = unpacked.saturating_add(content.len() as u64);
        if unpacked > limits.max_bytes {
            return Err(too_large(format!(
                "archive unpacks to more than {} bytes",
                limits.max_bytes
            )));
        }
        let executable = entry.unix_mode().is_some_and(|m| m & 0o111 != 0);
        if tree
            .insert(
                path.clone(),
                TreeFile {
                    executable,
                    content,
                },
            )
            .is_some()
        {
            return Err(bad(format!("duplicate path in archive: {path}")));
        }
    }
    Ok(tree)
}

fn archive_refused(e: ArchiveError) -> Refused {
    match e {
        ArchiveError::TooLarge(m) => refused(StatusCode::PAYLOAD_TOO_LARGE, m),
        ArchiveError::Invalid(m) => refused(StatusCode::BAD_REQUEST, m),
    }
}

/// Drop the rules staff asked to skip sending a submission for a student
/// (`required`, `size`: the assignment's limit, not jobs' ceiling). Returns
/// what was skipped, for the receipt.
pub(crate) fn skip_rules(
    rules: &mut SubmissionRules,
    skip: Option<&str>,
    for_a_student: bool,
) -> Result<Vec<String>, Refused> {
    let mut skipped = vec![];
    for rule in skip.unwrap_or_default().split(',') {
        match rule.trim() {
            "" => {}
            "required" => {
                rules.required.clear();
                skipped.push("required".to_owned());
            }
            "size" => {
                rules.max_size = None;
                skipped.push("size".to_owned());
            }
            other => {
                return Err(refused(
                    StatusCode::BAD_REQUEST,
                    format!("can't skip {other:?}: only required and size"),
                ));
            }
        }
    }
    if !skipped.is_empty() && !for_a_student {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            "only staff sending a submission for a student can skip rules",
        ));
    }
    Ok(skipped)
}

#[derive(Deserialize)]
pub struct SubmitQuery {
    /// The owner's user id,
    user: i64,
    /// who sent it when someone else did,
    by: Option<i64>,
    /// whether it's an instructor's or grader's own,
    #[serde(default)]
    staff: bool,
    /// and the time it counts at (default: now).
    at: Option<String>,
    /// Rules to skip (staff sending it for a student): `required`, `size`.
    skip: Option<String>,
    /// Make it count even if its counted time isn't the latest (`by` sent it).
    #[serde(default)]
    activate: bool,
    /// Uses one of the owner's attempts (default); `by` may say it doesn't.
    #[serde(default = "yes")]
    attempt: bool,
}

/// A student's own submission past their attempts, naming the assignment.
fn out_of_attempts(name: &str, why: &str) -> Refused {
    refused(
        StatusCode::FORBIDDEN,
        format!("{name} takes no more submissions from you: {why}"),
    )
}

fn yes() -> bool {
    true
}

pub async fn submit(
    State(state): State<AppState>,
    UrlPath((course, slug)): UrlPath<(String, String)>,
    Query(query): Query<SubmitQuery>,
    multipart: Multipart,
) -> Result<Response, Refused> {
    if let Some(at) = &query.at {
        pedagog_core::recipe::policy::Instant::try_from(at.clone())
            .map_err(|e| refused(StatusCode::BAD_REQUEST, e))?;
    }
    let assignment = find_assignment(&state, &course, &slug).await?;
    let (build_id, settings) = current_settings(&state, &assignment).await?;
    if settings.platform != PlatformKind::Upload {
        return Err(refused(
            StatusCode::CONFLICT,
            format!(
                "{slug} is a {} assignment: its submissions come from the session workspace, which arrives with sessions",
                settings.platform
            ),
        ));
    }
    let own = query.by.is_none() && !query.staff;
    if own
        && let Some(why) = db::used_every_attempt(&state.pool, assignment.id, query.user)
            .await
            .map_err(|e| internal("reading your attempts", e))?
    {
        return Err(out_of_attempts(&assignment.name, &why));
    }
    let parts = read_parts(multipart).await?;

    let limits = state.config.submission_limits;
    let mut rules = settings.submission;
    let skipped = skip_rules(&mut rules, query.skip.as_deref(), query.by.is_some())?;
    let (normalized, packed) = tokio::task::spawn_blocking(move || {
        let normalized = normalize(parts, &rules, &limits)?;
        let packed =
            archive::pack(&normalized.tree).map_err(|e| internal("packing the submission", e))?;
        Ok::<_, Refused>((normalized, packed))
    })
    .await
    .map_err(|e| internal("normalizing the submission", e))??;
    let (bytes, tree_hash) = packed;

    let key = submission_key(&course, &slug, &tree_hash);
    let size = i64::try_from(normalized.receipt.size_bytes).unwrap_or(i64::MAX);
    state
        .objects
        .put(&key, bytes)
        .await
        .map_err(|e| internal("storing the submission", e))?;
    let mut normalized = normalized;
    normalized.receipt.skipped = skipped;
    let receipt_json = serde_json::to_string(&normalized.receipt)
        .map_err(|e| internal("recording the receipt", e))?;
    let accepted = db::record_submission(
        &state.pool,
        &db::NewSubmission {
            assignment_id: assignment.id,
            user_id: query.user,
            submitted_by: query.by,
            staff: query.staff,
            counted_at: query.at.as_deref(),
            build_id,
            source: SubmissionSource::Upload,
            tree_hash: &tree_hash,
            object_key: &key,
            size_bytes: size,
            receipt: &receipt_json,
            activate: query.activate,
            attempt: query.attempt || query.by.is_none(),
        },
    )
    .await
    .map_err(|e| internal("recording the submission", e))?
    .map_err(|db::Refused(why)| out_of_attempts(&assignment.name, &why))?;
    let queue_position = queue::position(&state.pool, QueuedRun::Grading(accepted.run_id))
        .await
        .map_err(|e| internal("reading the queue", e))?;
    tracing::info!(
        %course, assignment = %slug, user = query.user, submission = accepted.submission_id,
        run = accepted.run_id, build = build_id, files = normalized.receipt.files.len(),
        "submission accepted"
    );
    let reply = Submitted {
        submission_id: accepted.submission_id,
        run_id: accepted.run_id,
        build_id,
        tree_hash,
        queue_position,
        receipt: normalized.receipt,
    };
    Ok((StatusCode::CREATED, Json(reply)).into_response())
}

#[derive(Deserialize)]
pub struct WorkspaceQuery {
    /// The time it counts at (default: now).
    at: Option<String>,
}

/// `POST /internal/attempts/{attempt}/submissions`: a workspace submit (see
/// the module's docs). The student's own; the api decided they may.
pub async fn submit_workspace(
    State(state): State<AppState>,
    UrlPath(attempt): UrlPath<i64>,
    Query(query): Query<WorkspaceQuery>,
    body: axum::body::Bytes,
) -> Result<Response, Refused> {
    if let Some(at) = &query.at {
        pedagog_core::recipe::policy::Instant::try_from(at.clone())
            .map_err(|e| refused(StatusCode::BAD_REQUEST, e))?;
    }
    let c = pedagog_store::db::sessions::attempt(&state.pool, attempt)
        .await
        .map_err(|e| internal("reading the attempt", e))?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, format!("no attempt {attempt}")))?;
    let assignment = builds_db::assignment_by_id(&state.pool, c.attempt.assignment_id)
        .await
        .map_err(|e| internal("reading the assignment", e))?
        .ok_or_else(|| internal("reading the assignment", "missing"))?;
    let build_id = c.attempt.build_id.ok_or_else(|| {
        refused(
            StatusCode::CONFLICT,
            format!("attempt {attempt} has no build to grade it"),
        )
    })?;
    let settings = build_settings(&state, build_id).await?;
    if settings.platform != PlatformKind::Workspace {
        return Err(refused(
            StatusCode::CONFLICT,
            format!("{} isn't a workspace assignment", assignment.slug),
        ));
    }
    let limits = state.config.submission_limits;
    let rules = settings.submission;
    let (normalized, packed) = tokio::task::spawn_blocking(move || {
        let tree = untar(&body, &limits)?;
        let normalized = normalize_workspace(tree, &rules, &limits)?;
        let packed =
            archive::pack(&normalized.tree).map_err(|e| internal("packing the submission", e))?;
        Ok::<_, Refused>((normalized, packed))
    })
    .await
    .map_err(|e| internal("normalizing the submission", e))??;
    let (bytes, tree_hash) = packed;
    let key = submission_key(&assignment.course_id, &assignment.slug, &tree_hash);
    state
        .objects
        .put(&key, bytes)
        .await
        .map_err(|e| internal("storing the submission", e))?;
    let receipt_json = serde_json::to_string(&normalized.receipt)
        .map_err(|e| internal("recording the receipt", e))?;
    let accepted = db::record_workspace_submission(
        &state.pool,
        &db::NewSubmission {
            assignment_id: assignment.id,
            user_id: c.attempt.user_id,
            submitted_by: None,
            staff: false,
            counted_at: query.at.as_deref(),
            build_id,
            source: SubmissionSource::Workspace,
            tree_hash: &tree_hash,
            object_key: &key,
            size_bytes: i64::try_from(normalized.receipt.size_bytes).unwrap_or(i64::MAX),
            receipt: &receipt_json,
            activate: false,
            attempt: false,
        },
        attempt,
    )
    .await
    .map_err(|e| internal("recording the submission", e))?
    .map_err(|db::Refused(why)| out_of_attempts(&assignment.name, &why))?;
    let queue_position = queue::position(&state.pool, QueuedRun::Grading(accepted.run_id))
        .await
        .map_err(|e| internal("reading the queue", e))?;
    tracing::info!(
        course = %assignment.course_id, assignment = %assignment.slug, user = c.attempt.user_id,
        attempt, submission = accepted.submission_id, run = accepted.run_id, build = build_id,
        files = normalized.receipt.files.len(), "workspace submission accepted"
    );
    let reply = Submitted {
        submission_id: accepted.submission_id,
        run_id: accepted.run_id,
        build_id,
        tree_hash,
        queue_position,
        receipt: normalized.receipt,
    };
    Ok((StatusCode::CREATED, Json(reply)).into_response())
}

/// A grading run as the status endpoints report it.
#[derive(Debug, Serialize)]
pub struct RunStatus {
    pub id: i64,
    pub reason: String,
    pub build_id: i64,
    pub status: String,
    /// 1-based position in the queue while queued.
    pub queue_position: Option<i64>,
    pub isolation: Option<String>,
    pub score: Option<f64>,
    pub total: Option<f64>,
    pub problems: Vec<String>,
    pub error: Option<String>,
    pub log_tail: Option<String>,
    /// Regrades: what changed since the previous graded run.
    pub changes: Option<serde_json::Value>,
    /// Whether the student should be told about this run.
    pub notify: bool,
    pub results: Option<serde_json::Value>,
}

#[derive(Debug, Serialize)]
pub struct SubmissionStatus {
    pub id: i64,
    pub course: String,
    pub assignment: String,
    pub user_id: Option<i64>,
    pub student_id: Option<String>,
    pub submitted_by: Option<String>,
    pub staff: bool,
    pub counted_at: String,
    /// The build current when it was accepted.
    pub build_id: i64,
    pub source: String,
    pub tree_hash: String,
    pub size_bytes: i64,
    pub receipt: serde_json::Value,
    /// Latest first; the first is the one shown.
    pub runs: Vec<RunStatus>,
}

/// `GET /internal/submissions/{id}`: a submission and all its runs.
/// Internal callers see everything; what students see is filtered by the api.
pub async fn submission_status(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<i64>,
) -> Result<Response, Refused> {
    let submission = db::get_submission(&state.pool, id)
        .await
        .map_err(|e| internal("reading the submission", e))?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, format!("no submission {id}")))?;
    Ok(Json(status_of(&state, submission).await?).into_response())
}

#[derive(Deserialize)]
pub struct ArchiveQuery {
    /// Add `.pedagog/results.yaml` when its run was graded (staff).
    #[serde(default)]
    results: bool,
}

/// A submission's files as a `.zip`, dated when they arrived.
pub async fn submission_archive(
    State(state): State<AppState>,
    UrlPath(id): UrlPath<i64>,
    Query(q): Query<ArchiveQuery>,
) -> Result<Response, Refused> {
    let folder = folder_of(&state, id, String::new(), q.results).await?;
    let bytes = tokio::task::spawn_blocking(move || crate::zipped::single(&folder))
        .await
        .map_err(|e| internal("zipping the submission", e))?
        .map_err(|e| internal("zipping the submission", e))?;
    Ok((
        [(axum::http::header::CONTENT_TYPE, "application/zip")],
        bytes,
    )
        .into_response())
}

/// A submission's stored files and, when asked and graded, its results.
async fn folder_of(
    state: &AppState,
    id: i64,
    prefix: String,
    results: bool,
) -> Result<crate::zipped::Folder, Refused> {
    let submission = db::get_submission(&state.pool, id)
        .await
        .map_err(|e| internal("reading the submission", e))?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, format!("no submission {id}")))?;
    let tgz = state
        .objects
        .get(&submission.object_key)
        .await
        .map_err(|e| internal("reading the submission's files", e))?;
    let arrived = time::OffsetDateTime::parse(
        &submission.created_at,
        &time::format_description::well_known::Rfc3339,
    )
    .map(|t| t.unix_timestamp())
    .unwrap_or(0);
    let results_yaml = if results {
        db::latest_runs(&state.pool, &[id])
            .await
            .map_err(|e| internal("reading the run", e))?
            .into_iter()
            .next()
            .filter(|r| r.status == pedagog_store::RunStatus::Graded)
            .and_then(|r| r.results)
            .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
            .and_then(|v| serde_yaml::to_string(&v).ok())
    } else {
        None
    };
    Ok(crate::zipped::Folder {
        prefix,
        tgz: tgz.to_vec(),
        arrived,
        results_yaml,
    })
}

/// One submission in a class's zip, under `folder/`.
#[derive(Deserialize)]
pub struct ArchiveItem {
    submission: i64,
    folder: String,
}

#[derive(Deserialize)]
pub struct ClassArchive {
    items: Vec<ArchiveItem>,
    #[serde(default)]
    results: bool,
}

/// Writes into a channel in chunks, for a zip built in a blocking task.
struct ChannelWriter {
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    buf: Vec<u8>,
}

impl ChannelWriter {
    const CHUNK: usize = 64 * 1024;

    fn send(&mut self) -> std::io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let chunk = std::mem::take(&mut self.buf);
        self.tx.blocking_send(chunk).map_err(|_| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "the download stopped")
        })
    }
}

impl std::io::Write for ChannelWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.buf.extend_from_slice(data);
        if self.buf.len() >= Self::CHUNK {
            self.send()?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.send()
    }
}

/// `POST /internal/archives`: several submissions as one `.zip`, streamed as
/// it's built, each under its folder.
pub async fn class_archive(
    State(state): State<AppState>,
    axum::Json(body): axum::Json<ClassArchive>,
) -> Result<Response, Refused> {
    let (folders_tx, folders_rx) = std::sync::mpsc::sync_channel::<crate::zipped::Folder>(2);
    let (chunks_tx, chunks_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
    tokio::task::spawn_blocking(move || {
        let mut zip = zip::ZipWriter::new_stream(ChannelWriter {
            tx: chunks_tx,
            buf: Vec::new(),
        });
        for folder in folders_rx {
            if let Err(e) = crate::zipped::add(&mut zip, &folder) {
                tracing::warn!(error = %e, "a class zip stopped");
                return;
            }
        }
        match zip.finish() {
            Ok(mut w) => {
                let _ = std::io::Write::flush(w.get_mut());
            }
            Err(e) => tracing::warn!(error = %e, "finishing a class zip"),
        }
    });
    tokio::spawn(async move {
        for item in body.items {
            let prefix = format!("{}/", item.folder.trim_matches('/'));
            match folder_of(&state, item.submission, prefix, body.results).await {
                Ok(folder) => {
                    let tx = folders_tx.clone();
                    let sent = tokio::task::spawn_blocking(move || tx.send(folder).is_ok())
                        .await
                        .unwrap_or(false);
                    if !sent {
                        return;
                    }
                }
                Err(e) => {
                    tracing::warn!(submission = item.submission, error = ?e, "left out of a class zip");
                }
            }
        }
    });
    let stream = futures::stream::unfold(chunks_rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|chunk| (Ok::<_, std::io::Error>(chunk), rx))
    });
    Ok((
        [(axum::http::header::CONTENT_TYPE, "application/zip")],
        axum::body::Body::from_stream(stream),
    )
        .into_response())
}

async fn status_of(
    state: &AppState,
    submission: pedagog_store::Submission,
) -> Result<SubmissionStatus, Refused> {
    let json = |text: Option<String>| text.and_then(|t| serde_json::from_str(&t).ok());
    let assignment = builds_db::assignment_by_id(&state.pool, submission.assignment_id)
        .await
        .map_err(|e| internal("reading the assignment", e))?
        .ok_or_else(|| internal("reading the assignment", "missing"))?;
    let mut runs = Vec::new();
    for run in db::runs_for_submission(&state.pool, submission.id)
        .await
        .map_err(|e| internal("reading the runs", e))?
    {
        let queue_position = if run.status == pedagog_store::RunStatus::Queued {
            queue::position(&state.pool, QueuedRun::Grading(run.id))
                .await
                .map_err(|e| internal("reading the queue", e))?
        } else {
            None
        };
        runs.push(RunStatus {
            id: run.id,
            reason: run.reason.to_string(),
            build_id: run.build_id,
            status: run.status.to_string(),
            queue_position,
            isolation: run.isolation.map(|i| i.to_string()),
            score: run.score,
            total: run.total,
            problems: run.problems,
            error: run.error,
            log_tail: run.log_tail,
            changes: json(run.changes),
            notify: run.notify,
            results: json(run.results),
        });
    }
    Ok(SubmissionStatus {
        id: submission.id,
        course: assignment.course_id,
        assignment: assignment.slug,
        user_id: submission.user_id,
        student_id: submission.student_id,
        submitted_by: submission.submitted_by,
        staff: submission.staff,
        counted_at: submission.counted_at,
        build_id: submission.build_id,
        source: submission.source.to_string(),
        tree_hash: submission.tree_hash,
        size_bytes: submission.size_bytes,
        receipt: json(Some(submission.receipt)).unwrap_or_default(),
        runs,
    })
}

/// The assignment's current build and its run settings (from the build row;
/// no archive is read).
async fn current_settings(
    state: &AppState,
    assignment: &Assignment,
) -> Result<(i64, RunSettings), Refused> {
    let build_id = assignment.current_build_id.ok_or_else(|| {
        refused(
            StatusCode::CONFLICT,
            format!(
                "{} has no usable build yet: upload it and wait for validation",
                assignment.slug
            ),
        )
    })?;
    Ok((build_id, build_settings(state, build_id).await?))
}

/// A build's run settings (from its row; no archive is read).
async fn build_settings(state: &AppState, build_id: i64) -> Result<RunSettings, Refused> {
    let mut conn = state
        .pool
        .acquire()
        .await
        .map_err(|e| internal("reading the build", e))?;
    let build = builds_db::build_by_id(&mut *conn, build_id)
        .await
        .map_err(|e| internal("reading the build", e))?
        .ok_or_else(|| internal("reading the build", format!("build {build_id} is missing")))?;
    settings_of(state, &mut conn, &build)
        .await
        .map_err(|e| internal("reading the build's settings", e))
}

pub(crate) async fn read_parts(mut multipart: Multipart) -> Result<Vec<Part>, Refused> {
    let bad = |m: String| refused(StatusCode::BAD_REQUEST, m);
    let mut parts = Vec::new();
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|e| bad(format!("unreadable upload: {e}")))?
    {
        let name = field
            .file_name()
            .or_else(|| field.name())
            .map(str::to_owned)
            .ok_or_else(|| bad("every part needs a file name".to_owned()))?;
        let bytes = field
            .bytes()
            .await
            .map_err(|e| bad(format!("{name}: unreadable: {e}")))?;
        parts.push(Part {
            name,
            bytes: bytes.to_vec(),
        });
    }
    if parts.is_empty() {
        return Err(bad("no files submitted".to_owned()));
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_archive_query_reads_what_the_api_sends() {
        let q = |uri: &str| {
            axum::extract::Query::<ArchiveQuery>::try_from_uri(&uri.parse().unwrap())
                .map(|q| q.0.results)
        };
        assert_eq!(q("http://jobs/a?results=true").ok(), Some(true), "staff");
        assert_eq!(q("http://jobs/a").ok(), Some(false), "students");
        assert!(q("http://jobs/a?results=1").is_err(), "not a bool");
    }

    use super::*;

    #[test]
    fn a_submission_uses_an_attempt_unless_the_api_says_not() {
        let q = |uri: &str| {
            axum::extract::Query::<SubmitQuery>::try_from_uri(&uri.parse().unwrap())
                .map(|q| q.0.attempt)
                .unwrap()
        };
        assert!(q("http://jobs/a?user=1"));
        assert!(!q("http://jobs/a?user=1&by=2&activate=true&attempt=false"));
    }

    #[test]
    fn past_the_attempts_is_forbidden_and_says_how_many() {
        let r = out_of_attempts("Linked List (Python)", "you've used all 3 of your attempts");
        assert_eq!(r.status, StatusCode::FORBIDDEN);
        assert_eq!(
            r.error,
            "Linked List (Python) takes no more submissions from you: you've used all 3 of your attempts"
        );
    }

    use std::io::Write;

    use crate::archive::tests::{Item, tgz};

    const LIMITS: SubmissionLimits = SubmissionLimits {
        max_bytes: 1 << 20,
        max_files: 100,
    };

    fn rules(yaml: &str) -> SubmissionRules {
        serde_yaml::from_str(yaml).unwrap()
    }

    fn part(name: &str, bytes: &[u8]) -> Part {
        Part {
            name: name.to_owned(),
            bytes: bytes.to_vec(),
        }
    }

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in files {
            w.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(bytes).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn files(n: &Normalized) -> Vec<&str> {
        n.tree.keys().map(String::as_str).collect()
    }

    #[test]
    fn files_keep_their_relative_paths() {
        let n = normalize(
            vec![part("linked_list.py", b"x"), part("src/util.py", b"y")],
            &rules("{}"),
            &LIMITS,
        )
        .unwrap();
        assert_eq!(files(&n), ["linked_list.py", "src/util.py"]);
        assert_eq!(n.receipt.size_bytes, 2);
        assert_eq!(n.receipt.unpacked, None);
    }

    #[test]
    fn a_zip_from_finder_is_unpacked_unwrapped_and_cleaned() {
        let zip = zip_of(&[
            ("hw1/linked_list.py", b"code"),
            ("hw1/.DS_Store", b"junk"),
            ("__MACOSX/hw1/._linked_list.py", b"junk"),
        ]);
        let n = normalize(vec![part("hw1.zip", &zip)], &rules("{}"), &LIMITS).unwrap();
        assert_eq!(files(&n), ["linked_list.py"]);
        assert_eq!(n.receipt.junk, 2);
        assert_eq!(n.receipt.stripped.as_deref(), Some("hw1"));
        assert_eq!(n.receipt.unpacked.as_deref(), Some("hw1.zip"));
    }

    #[test]
    fn a_tarball_is_unpacked_with_exec_bits() {
        let tgz = tgz(&[
            Item::File("run.sh", b"#!/bin/sh", 0o755),
            Item::File("main.c", b"int main;", 0o644),
        ]);
        let n = normalize(vec![part("work.tar.gz", &tgz)], &rules("{}"), &LIMITS).unwrap();
        assert!(n.tree["run.sh"].executable);
        assert!(!n.tree["main.c"].executable);
        assert_eq!(n.receipt.stripped, None, "two top-level entries");
    }

    #[test]
    fn archives_keep_submits_the_archive_itself() {
        let zip = zip_of(&[("a.py", b"x")]);
        let n = normalize(
            vec![part("work.zip", &zip)],
            &rules("archives: keep"),
            &LIMITS,
        )
        .unwrap();
        assert_eq!(files(&n), ["work.zip"]);
        // Several parts are files even when one is an archive.
        let n = normalize(
            vec![part("data.zip", &zip), part("main.py", b"x")],
            &rules("{}"),
            &LIMITS,
        )
        .unwrap();
        assert_eq!(files(&n), ["data.zip", "main.py"]);
    }

    #[test]
    fn strip_keeps_a_folder_the_required_paths_need() {
        let r = rules("required: [src/main.c]");
        let n = normalize(vec![part("src/main.c", b"x")], &r, &LIMITS).unwrap();
        assert_eq!(files(&n), ["src/main.c"]);
        assert_eq!(n.receipt.stripped, None);
        let n = normalize(
            vec![part("src/main.c", b"x")],
            &rules("strip: false"),
            &LIMITS,
        )
        .unwrap();
        assert_eq!(files(&n), ["src/main.c"]);
        let n = normalize(vec![part("src/main.c", b"x")], &rules("{}"), &LIMITS).unwrap();
        assert_eq!(files(&n), ["main.c"]);
    }

    #[test]
    fn unmatched_files_are_dropped_or_refused() {
        let parts = || vec![part("linked_list.py", b"x"), part("notes.txt", b"y")];
        let n = normalize(parts(), &rules("include: ['*.py']"), &LIMITS).unwrap();
        assert_eq!(files(&n), ["linked_list.py"]);
        assert_eq!(n.receipt.ignored, ["notes.txt"]);
        let err = normalize(
            parts(),
            &rules("include: ['*.py']\nunmatched: refuse"),
            &LIMITS,
        )
        .unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(err.error.contains("notes.txt"), "{}", err.error);
    }

    #[test]
    fn required_files_must_be_present() {
        let err = normalize(
            vec![part("other.py", b"x")],
            &rules("required: [linked_list.py]"),
            &LIMITS,
        )
        .unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            err.error.contains("missing required files: linked_list.py"),
            "{}",
            err.error
        );
    }

    #[test]
    fn nothing_left_is_refused() {
        let err = normalize(vec![part(".DS_Store", b"x")], &rules("{}"), &LIMITS).unwrap_err();
        assert_eq!(err.error, "nothing to submit");
        let err = normalize(
            vec![part("a.txt", b"x")],
            &rules("include: ['*.py']"),
            &LIMITS,
        )
        .unwrap_err();
        assert!(
            err.error.contains("left out by the rules (a.txt)"),
            "{}",
            err.error
        );
    }

    #[test]
    fn staff_can_skip_required_files_and_the_assignments_size_for_a_student() {
        let parts = || vec![part("other.py", b"x = 1\n")];
        let mut r = rules("required: [linked_list.py]\nmax_size: 1 B");
        assert!(normalize(parts(), &r, &LIMITS).is_err());
        let skipped = skip_rules(&mut r, Some("required,size"), true).unwrap();
        assert_eq!(skipped, ["required", "size"]);
        assert!(
            normalize(parts(), &r, &LIMITS).is_ok(),
            "both rules skipped"
        );
        let tiny = SubmissionLimits {
            max_bytes: 2,
            ..LIMITS
        };
        assert!(
            normalize(parts(), &r, &tiny).is_err(),
            "jobs' own ceiling still holds"
        );
        let mut r = rules("required: [linked_list.py]");
        assert!(
            skip_rules(&mut r, Some("required"), false).is_err(),
            "students can't"
        );
        assert!(skip_rules(&mut r, Some("include"), true).is_err());
    }

    #[test]
    fn sizes_are_capped_by_the_rules_and_the_ceiling() {
        let big = vec![b'a'; 2000];
        let err =
            normalize(vec![part("a.py", &big)], &rules("max_size: 1KiB"), &LIMITS).unwrap_err();
        assert_eq!(err.status, StatusCode::PAYLOAD_TOO_LARGE);
        let tight = SubmissionLimits {
            max_bytes: 100,
            ..LIMITS
        };
        let err =
            normalize(vec![part("a.py", &big)], &rules("max_size: 1MiB"), &tight).unwrap_err();
        assert!(err.error.contains("the limit is 100"), "{}", err.error);
        let zip = zip_of(&[("a.py", &big)]);
        let err = normalize(vec![part("a.zip", &zip)], &rules("{}"), &tight).unwrap_err();
        assert_eq!(
            err.status,
            StatusCode::PAYLOAD_TOO_LARGE,
            "zip bombs stop early"
        );
    }

    #[test]
    fn unsafe_names_are_refused() {
        for name in ["../escape.py", "/etc/passwd", ""] {
            let err = normalize(vec![part(name, b"x")], &rules("{}"), &LIMITS).unwrap_err();
            assert_eq!(err.status, StatusCode::BAD_REQUEST, "{name:?}");
        }
        let zip = zip_of(&[("../../escape.py", b"x")]);
        let err = normalize(vec![part("a.zip", &zip)], &rules("{}"), &LIMITS).unwrap_err();
        assert!(err.error.contains("unsafe path"), "{}", err.error);
        let err = normalize(
            vec![part("a.py", b"x"), part("./a.py", b"y")],
            &rules("{}"),
            &LIMITS,
        )
        .unwrap_err();
        assert!(err.error.contains("twice"), "{}", err.error);
    }

    fn tree(files: &[(&str, &[u8])]) -> BTreeMap<String, TreeFile> {
        files
            .iter()
            .map(|(p, b)| {
                (
                    (*p).to_owned(),
                    TreeFile {
                        executable: false,
                        content: b.to_vec(),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn a_workspace_submit_drops_rebuildable_folders_before_the_rules() {
        let taken = tree(&[
            ("main.py", b"x"),
            ("src/util.py", b"y"),
            (".git/HEAD", b"ref"),
            ("web/node_modules/x/index.js", b"js"),
            (".venv/bin/python", b"py"),
            ("src/__pycache__/util.pyc", b"pyc"),
            ("target/debug/app", b"bin"),
            (".DS_Store", b"junk"),
        ]);
        let n = normalize_workspace(
            taken,
            &rules("include: ['*.py', 'src/']\nunmatched: refuse"),
            &LIMITS,
        )
        .unwrap();
        assert_eq!(files(&n), ["main.py", "src/util.py"]);
        assert_eq!((n.receipt.rebuildable, n.receipt.junk), (5, 1));
        assert!(
            n.receipt.ignored.is_empty(),
            "unmatched: refuse never refuses over them"
        );
    }

    #[test]
    fn a_workspace_submit_is_never_stripped_or_unpacked() {
        let zip = zip_of(&[("inner.py", b"x")]);
        let taken = tree(&[("src/main.c", b"int main;"), ("data.zip", &zip)]);
        let n = normalize_workspace(taken, &rules("{}"), &LIMITS).unwrap();
        assert_eq!(files(&n), ["data.zip", "src/main.c"]);
        let lone = tree(&[("src/main.c", b"int main;")]);
        let n = normalize_workspace(lone, &rules("strip: auto"), &LIMITS).unwrap();
        assert_eq!(files(&n), ["src/main.c"], "a lone src/ stays");
        assert_eq!((n.receipt.stripped, n.receipt.unpacked), (None, None));
        let only_zip = tree(&[("work.zip", &zip)]);
        let n = normalize_workspace(only_zip, &rules("archives: unpack"), &LIMITS).unwrap();
        assert_eq!(files(&n), ["work.zip"], "kept as a file");
    }

    #[test]
    fn a_workspace_submit_keeps_the_assignments_rules() {
        let err = normalize_workspace(
            tree(&[("other.py", b"x")]),
            &rules("required: [linked_list.py]"),
            &LIMITS,
        )
        .unwrap_err();
        assert!(
            err.error.contains("missing required files"),
            "{}",
            err.error
        );
        let err = normalize_workspace(tree(&[("node_modules/a.js", b"x")]), &rules("{}"), &LIMITS)
            .unwrap_err();
        assert_eq!(err.error, "nothing to submit");
        let big = vec![b'a'; 2000];
        let err = normalize_workspace(tree(&[("a.py", &big)]), &rules("max_size: 1KiB"), &LIMITS)
            .unwrap_err();
        assert_eq!(err.status, StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[test]
    fn a_corrupt_archive_is_a_bad_request() {
        let err = normalize(vec![part("a.zip", b"not a zip")], &rules("{}"), &LIMITS).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
        let err = normalize(vec![part("a.tgz", b"nope")], &rules("{}"), &LIMITS).unwrap_err();
        assert_eq!(err.status, StatusCode::BAD_REQUEST);
    }
}
