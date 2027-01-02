//! `POST /internal/courses/{course}/assignments`: accept an assignment for a
//! course (a `.tgz` or `.zip`, or its files as multipart), check it, store it
//! in Garage, and dispatch its build.
//! `GET /internal/courses/{course}/assignments/{slug}/builds/{build}`: an
//! attempt's progress and outcome.

use std::path::Path;
use std::str::FromStr;

use std::collections::BTreeMap;

use axum::body::Bytes;
use axum::extract::{FromRequest, Multipart, Path as UrlPath, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Json, Response};
use pedagog_core::python::module_name_warnings;
use pedagog_core::recipe::assignment::{AssignmentYaml, Isolation};
use pedagog_core::recipe::render::containerfile::Containerfile;
use pedagog_core::recipe::render::{AssignmentFiles, FromSource, Needed, Render, RenderOptions};
use pedagog_core::recipe::resolve::{packages_report, packages_warning, resolve, resolve_packages};
use pedagog_core::recipe::runtime::{ParamEdits, RuntimeParam, layered, web_preview_note};
use pedagog_core::recipe::store::RecipeStore;
use pedagog_core::text::tail;
use pedagog_store::db::assignments as db;
use pedagog_store::objects::archive_key;
use pedagog_store::{Assignment, Notify};
use serde::{Deserialize, Serialize};

use crate::archive::{self, ArchiveError, Limits, TreeFile};
use crate::assignments::{self, Decision, Plan};
use crate::http::error::{Refused, internal, refused};
use crate::settings::RunSettings;
use crate::state::AppState;
use crate::submissions::{Part, SubmissionLimits, read_parts, untar, unzip, wrapping_folder};

/// The framework whose uploads are checked for Python module names.
const PYTEST: &str = "pytest";

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Uploaded {
    pub course: String,
    /// The assignment's slug (its id in assignment.yml).
    pub assignment: String,
    pub upload_id: i64,
    pub tree_hash: String,
    pub size_bytes: i64,
    /// Things the uploader should know that don't block the upload.
    pub warnings: Vec<String>,
    pub build: Decision,
    /// The file's `policy:` block (dates).
    pub policy: serde_json::Value,
}

#[derive(Deserialize)]
pub struct UploadQuery {
    /// Regrade every student's latest submission once this build becomes
    /// current, telling students `never`, when their results `changed`, or `always`.
    regrade: Option<String>,
    /// Clear the course's date edits once this build becomes current.
    #[serde(default)]
    take_dates: bool,
    /// The uploader's user id.
    by: Option<i64>,
}

/// An assignment as it arrives.
#[derive(Debug)]
pub enum Upload {
    /// Its files (a folder from the browser), or one archive of them.
    Parts(Vec<Part>),
    Archive(Vec<u8>),
}

const PART_ARCHIVES: [&str; 3] = [".zip", ".tar.gz", ".tgz"];

/// Any upload as the archive that's stored: unpacked to its files (junk
/// dropped, a single folder around the assignment stripped) and packed
/// deterministically, so the same files give the same tree in any format.
pub fn packed(upload: Upload, limits: &Limits) -> Result<Vec<u8>, Refused> {
    let bad = |m: String| refused(StatusCode::BAD_REQUEST, m);
    let too_large = |m: String| refused(StatusCode::PAYLOAD_TOO_LARGE, m);
    let unpack_limits = SubmissionLimits {
        max_bytes: limits.max_unpacked_bytes,
        max_files: limits.max_files,
    };
    let unpack = |bytes: &[u8]| {
        if bytes.len() > limits.max_compressed_bytes {
            return Err(too_large(format!(
                "archive is {} bytes; the limit is {}",
                bytes.len(),
                limits.max_compressed_bytes
            )));
        }
        if bytes.starts_with(b"PK") {
            unzip(bytes, &unpack_limits)
        } else {
            untar(bytes, &unpack_limits)
        }
    };
    let mut tree = match upload {
        Upload::Archive(bytes) => unpack(&bytes)?,
        Upload::Parts(parts) => match parts.as_slice() {
            [only]
                if PART_ARCHIVES
                    .iter()
                    .any(|s| only.name.to_ascii_lowercase().ends_with(s)) =>
            {
                unpack(&only.bytes)?
            }
            _ => {
                if parts.len() > limits.max_files {
                    return Err(too_large(format!(
                        "more than {} files uploaded",
                        limits.max_files
                    )));
                }
                let total: u64 = parts.iter().map(|p| p.bytes.len() as u64).sum();
                if total > limits.max_unpacked_bytes {
                    return Err(too_large(format!(
                        "the files are {total} bytes; the limit is {}",
                        limits.max_unpacked_bytes
                    )));
                }
                let mut tree = BTreeMap::new();
                for part in parts {
                    let path = archive::normalize(Path::new(&part.name))
                        .filter(|p| !p.is_empty())
                        .ok_or_else(|| bad(format!("unsafe file name: {:?}", part.name)))?;
                    let file = TreeFile {
                        executable: false,
                        content: part.bytes,
                    };
                    if tree.insert(path.clone(), file).is_some() {
                        return Err(bad(format!("{path} was uploaded twice")));
                    }
                }
                tree
            }
        },
    };
    tree.retain(|path, _| !pedagog_core::recipe::submission::is_junk(path));
    if !tree.contains_key(archive::ASSIGNMENT_FILE)
        && let Some(folder) = wrapping_folder(&tree)
    {
        let prefix = format!("{folder}/");
        tree = tree
            .into_iter()
            .map(|(p, f)| (p[prefix.len()..].to_owned(), f))
            .collect();
    }
    let (bytes, _) = archive::pack(&tree).map_err(|e| internal("packing the upload", e))?;
    Ok(bytes)
}

/// An upload that passed every check and is ready to store.
#[derive(Debug)]
pub struct Checked {
    pub assignment: AssignmentYaml,
    pub tree_hash: String,
    /// Rendered FROM the prebuilt OS image in `registry`.
    pub containerfile: String,
    /// The ingredients its build `vend`s.
    pub ingredients: Vec<Needed>,
    pub has_solution: bool,
    /// The platform's runtime params, with the file's values.
    pub runtime_params: Vec<RuntimeParam>,
    /// A workspace's `submission_dir` (`None`: the whole workspace).
    pub submission_dir: Option<String>,
    pub warnings: Vec<String>,
}

/// Everything about an upload that needs no database or object store: the
/// archive's shape, `assignment.yml`, the files it names, and resolution
/// against jobs' recipes (authoritative over hammer's local check).
pub fn check_upload(
    bytes: &[u8],
    limits: &Limits,
    recipes: &Path,
    registry: &str,
) -> Result<Checked, Refused> {
    check(bytes, limits, recipes, registry, true)
}

/// [`check_upload`] for an upload stored before (a rebuild): keys renamed
/// since it was uploaded read as they did.
pub fn check_stored(
    bytes: &[u8],
    limits: &Limits,
    recipes: &Path,
    registry: &str,
) -> Result<Checked, Refused> {
    check(bytes, limits, recipes, registry, false)
}

fn check(
    bytes: &[u8],
    limits: &Limits,
    recipes: &Path,
    registry: &str,
    new: bool,
) -> Result<Checked, Refused> {
    let inspected = archive::inspect(bytes, limits).map_err(|e| match e {
        ArchiveError::TooLarge(m) => refused(StatusCode::PAYLOAD_TOO_LARGE, m),
        ArchiveError::Invalid(m) => refused(StatusCode::BAD_REQUEST, m),
    })?;
    let unprocessable = |m: String| refused(StatusCode::UNPROCESSABLE_ENTITY, m);
    let assignment = AssignmentYaml::parse(&inspected.assignment_yaml)
        .map_err(|e| unprocessable(e.render(archive::ASSIGNMENT_FILE)))?;
    if let Some(renamed) = assignment.renamed().filter(|_| new) {
        return Err(unprocessable(format!(
            "{}: {renamed}",
            archive::ASSIGNMENT_FILE
        )));
    }
    let files = AssignmentFiles::detect(&assignment.files, |d| inspected.dirs.contains(d))
        .map_err(unprocessable)?;
    if let Some(problem) = files.problems(&assignment).into_iter().next() {
        return Err(unprocessable(problem));
    }
    let store = RecipeStore::load(&[recipes.to_path_buf()]).map_err(|errs| {
        refused(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("jobs' recipes failed to load ({} errors)", errs.len()),
        )
    })?;
    let spec = resolve(&assignment, &store, crate::config::BUILD_TARGET)
        .map_err(|e| unprocessable(e.to_string()))?
        .with_files(files.clone());
    let packages = resolve_packages(&assignment, &store)
        .map_err(|errs| unprocessable(packages_report(&errs)))?;
    let containerfile = Containerfile::render(
        &spec,
        &RenderOptions {
            registry: Some(registry.to_owned()),
            from: FromSource::PrebuiltBase,
        },
    )
    .to_string();
    let ingredients = spec.needed_ingredients(FromSource::PrebuiltBase);
    let runtime_params = spec.runtime_params().to_vec();
    let submission_dir = spec.submission_dir().map(str::to_owned);

    let mut warnings = Vec::new();
    let hosts: Vec<String> = assignment
        .environment
        .network
        .host_rules()
        .iter()
        .map(ToString::to_string)
        .collect();
    if !hosts.is_empty() {
        warnings.push(format!(
            "network host rules aren't enforced yet (egress proxy pending); unreachable during validation: {}",
            hosts.join(", ")
        ));
    }
    warnings.extend(packages_warning(&packages));
    if files.solution.is_none() {
        warnings.push("no reference solution: validation will be skipped".to_owned());
    }
    if assignment
        .testing
        .as_ref()
        .is_some_and(|t| t.isolation == Isolation::InProcess)
    {
        warnings.push(
            "testing.isolation is in-process: graded student code runs inside the test harness, so it can read the tests and alter its own results".to_owned(),
        );
    }
    warnings.extend(name_warnings(&assignment, &files, &inspected.files));
    warnings.extend(web_preview_note(&layered(
        &runtime_params,
        &ParamEdits::new(),
        None,
    )));
    Ok(Checked {
        assignment,
        tree_hash: inspected.tree_hash,
        containerfile,
        ingredients,
        has_solution: files.solution.is_some(),
        runtime_params,
        submission_dir,
        warnings,
    })
}

/// A pytest assignment's module names that clash (other frameworks: none).
fn name_warnings(
    assignment: &AssignmentYaml,
    files: &AssignmentFiles,
    paths: &[String],
) -> Vec<String> {
    if !assignment
        .testing
        .as_ref()
        .is_some_and(|t| t.framework.id.as_str() == PYTEST)
    {
        return Vec::new();
    }
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    module_name_warnings(files, &paths)
}

/// The course's assignment named by a URL, or 404.
pub(crate) async fn find_assignment(
    state: &AppState,
    course: &str,
    slug: &str,
) -> Result<Assignment, Refused> {
    db::assignment(&state.pool, course, slug)
        .await
        .map_err(|e| internal("reading the assignment", e))?
        .ok_or_else(|| {
            refused(
                StatusCode::NOT_FOUND,
                format!("{course} has no assignment {slug}"),
            )
        })
}

pub async fn upload(
    State(state): State<AppState>,
    UrlPath(course): UrlPath<String>,
    Query(query): Query<UploadQuery>,
    request: Request,
) -> Result<Response, Refused> {
    if pedagog_store::db::accounts::course(&state.pool, &course)
        .await
        .map_err(|e| internal("reading the course", e))?
        .is_none()
    {
        return Err(refused(
            StatusCode::NOT_FOUND,
            format!("no course {course}"),
        ));
    }
    let regrade = query.regrade.as_deref().map(parse_regrade).transpose()?;
    let bad = |m: String| refused(StatusCode::BAD_REQUEST, m);
    let multipart = request
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.to_ascii_lowercase().starts_with("multipart/form-data"));
    let upload = if multipart {
        let parts = Multipart::from_request(request, &state)
            .await
            .map_err(|e| bad(format!("unreadable upload: {e}")))?;
        Upload::Parts(read_parts(parts).await?)
    } else {
        let body = Bytes::from_request(request, &state)
            .await
            .map_err(|e| bad(format!("unreadable upload: {e}")))?;
        Upload::Archive(body.to_vec())
    };
    let limits = state.config.limits;
    let recipes = state.config.recipes_dir.clone();
    let registry = state.config.registry.clone();
    let (body, checked) = tokio::task::spawn_blocking(move || {
        let body = packed(upload, &limits)?;
        let checked = check_upload(&body, &limits, &recipes, &registry)?;
        Ok::<_, Refused>((body, checked))
    })
    .await
    .map_err(|e| internal("checking the upload", e))??;

    let slug = checked.assignment.id.to_string();
    let key = archive_key(&course, &slug, &checked.tree_hash);
    state
        .objects
        .put(&key, body.clone())
        .await
        .map_err(|e| internal("storing the archive", e))?;
    let assignment = db::upsert_assignment(&state.pool, &course, &slug, &checked.assignment.name)
        .await
        .map_err(|e| internal("recording the assignment", e))?;
    let size = i64::try_from(body.len()).unwrap_or(i64::MAX);
    let upload = db::record_upload(&state.pool, assignment.id, &checked.tree_hash, &key, size)
        .await
        .map_err(|e| internal("recording the upload", e))?;
    tracing::info!(%course, assignment = %slug, upload = upload.id, tree = %checked.tree_hash, "upload stored");

    let tree_hash = checked.tree_hash.clone();
    let warnings = checked.warnings.clone();
    let policy = serde_json::to_value(checked.assignment.policy_block())
        .map_err(|e| internal("reading the policy", e))?;
    let mut plan = Plan::from_checked(checked, &assignment, upload.id, key)
        .map_err(|e| internal("planning the build", e))?;
    plan.uploaded_by = query.by;
    let build = assignments::dispatch(&state, plan)
        .await
        .map_err(|e| internal("dispatching the build", e))?;
    let Decision::Dispatched { build_id } = build;
    if let Some(notify) = regrade {
        db::request_regrade(&state.pool, build_id, notify)
            .await
            .map_err(|e| internal("requesting the regrade", e))?;
    }
    if query.take_dates {
        db::request_take_dates(&state.pool, build_id)
            .await
            .map_err(|e| internal("taking the file's dates", e))?;
    }

    let reply = Uploaded {
        course,
        assignment: slug,
        upload_id: upload.id,
        tree_hash,
        size_bytes: size,
        warnings,
        build,
        policy,
    };
    Ok((StatusCode::CREATED, Json(reply)).into_response())
}

/// How much of a failed build's log the status endpoint returns.
const ERROR_TAIL: usize = 4000;

#[derive(Debug, Serialize)]
pub struct BuildStatus {
    pub id: i64,
    pub course: String,
    pub assignment: String,
    pub image_ref: String,
    pub build_status: String,
    pub validation_status: String,
    pub finished: bool,
    /// Whether this is the assignment's current (usable) build.
    pub current: bool,
    pub error: Option<String>,
    pub validation_problems: Vec<String>,
    /// The parsed results.yaml, when trusted.
    pub results: Option<serde_json::Value>,
}

pub async fn build_status(
    State(state): State<AppState>,
    UrlPath((course, slug, build)): UrlPath<(String, String, i64)>,
) -> Result<Response, Refused> {
    let assignment = find_assignment(&state, &course, &slug).await?;
    let row = db::get_build(&state.pool, assignment.id, build)
        .await
        .map_err(|e| internal("reading the build", e))?
        .ok_or_else(|| {
            refused(
                StatusCode::NOT_FOUND,
                format!("{course}/{slug} has no build {build}"),
            )
        })?;
    let reply = BuildStatus {
        id: row.id,
        current: assignment.current_build_id == Some(row.id),
        course,
        assignment: slug,
        image_ref: row.image_ref,
        build_status: row.build_status.to_string(),
        validation_status: row.validation_status.to_string(),
        finished: row.finished,
        error: row.error.map(|e| tail(&e, ERROR_TAIL).to_owned()),
        validation_problems: row.validation_problems,
        results: row.results.and_then(|r| serde_json::from_str(&r).ok()),
    };
    Ok(Json(reply).into_response())
}

#[derive(Deserialize)]
pub struct CurrentQuery {
    /// As for an upload: regrade every student's latest submission with it.
    regrade: Option<String>,
    /// Who asked (the uploader of a rebuild).
    by: Option<i64>,
}

/// `POST /internal/courses/{course}/assignments/{slug}/builds/{build}/current`.
pub async fn make_current(
    State(state): State<AppState>,
    UrlPath((course, slug, build)): UrlPath<(String, String, i64)>,
    Query(query): Query<CurrentQuery>,
) -> Result<Response, Refused> {
    let assignment = find_assignment(&state, &course, &slug).await?;
    let regrade = query.regrade.as_deref().map(parse_regrade).transpose()?;
    let made = assignments::make_current(&state, assignment.id, build, regrade, query.by)
        .await
        .map_err(|e| internal("making the build current", e))?;
    match made {
        Ok(made) => Ok(Json(made).into_response()),
        Err(assignments::NotMade::NoSuchBuild) => Err(refused(
            StatusCode::NOT_FOUND,
            format!("{course}/{slug} has no build {build}"),
        )),
        Err(assignments::NotMade::AlreadyCurrent) => Err(refused(
            StatusCode::CONFLICT,
            format!("build {build} is already current"),
        )),
        Err(assignments::NotMade::NotUsable) => Err(refused(
            StatusCode::CONFLICT,
            format!("build {build} didn't build and validate, so it can't be made current"),
        )),
    }
}

fn parse_regrade(n: &str) -> Result<Notify, Refused> {
    Notify::from_str(n).map_err(|_| {
        refused(
            StatusCode::BAD_REQUEST,
            format!("regrade must be never, changed or always, not {n:?}"),
        )
    })
}

impl Plan {
    pub fn from_checked(
        checked: Checked,
        assignment: &Assignment,
        upload_id: i64,
        object_key: String,
    ) -> anyhow::Result<Self> {
        Ok(Plan {
            assignment_id: assignment.id,
            course: assignment.course_id.clone(),
            slug: assignment.slug.clone(),
            upload_id,
            tree_hash: checked.tree_hash,
            object_key,
            containerfile: checked.containerfile,
            ingredients: checked.ingredients,
            has_solution: checked.has_solution,
            settings: RunSettings::of(&checked.assignment),
            policy: serde_json::to_string(checked.assignment.policy_block())?,
            runtime_params: serde_json::to_string(&checked.runtime_params)?,
            snapshot_exclude: checked
                .assignment
                .environment
                .platform
                .kind
                .has_session()
                .then(|| {
                    let exclude = checked
                        .assignment
                        .snapshot
                        .as_ref()
                        .map(|s| s.exclude.sources().to_vec())
                        .unwrap_or_default();
                    serde_json::to_string(&exclude)
                })
                .transpose()?,
            submission_dir: checked.submission_dir,
            uploaded_by: None,
            rebuild_of: None,
            warnings: checked.warnings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::PathBuf;

    use crate::archive::tests::{Item, LIMITS, tgz};

    const REGISTRY: &str = "registry.test:5000";

    fn recipes() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../recipes")
    }

    /// A frozen copy of the linked-list-python example (from recipes@7870d5b), so
    /// these tests never need the opt-in examples checkout.
    fn fixture() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/linked-list-python")
    }

    /// The real example assignment, as hammer would pack it.
    fn example(extra: &[(&str, &[u8])], yml: Option<&str>) -> Vec<u8> {
        let owned = example_files(extra, yml);
        let items: Vec<Item<'_>> = owned.iter().map(|(p, c)| Item::File(p, c, 0o644)).collect();
        tgz(&items)
    }

    fn example_files(extra: &[(&str, &[u8])], yml: Option<&str>) -> Vec<(String, Vec<u8>)> {
        let root = fixture();
        let original = std::fs::read(root.join("assignment.yml")).unwrap();
        let mut owned: Vec<(String, Vec<u8>)> = vec![(
            "assignment.yml".into(),
            yml.map(|y| y.as_bytes().to_vec()).unwrap_or(original),
        )];
        for dir in ["starter", "tests", "solution"] {
            for entry in std::fs::read_dir(root.join(dir)).unwrap() {
                let path = entry.unwrap().path();
                let name = format!("{dir}/{}", path.file_name().unwrap().to_string_lossy());
                owned.push((name, std::fs::read(&path).unwrap()));
            }
        }
        owned.extend(extra.iter().map(|(p, c)| ((*p).to_owned(), c.to_vec())));
        owned
    }

    fn zip_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
        use std::io::Write;
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, content) in files {
            w.start_file(name.as_str(), zip::write::SimpleFileOptions::default())
                .unwrap();
            w.write_all(content).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn tree_of(upload: Upload) -> String {
        let bytes = packed(upload, &LIMITS).unwrap();
        check_upload(&bytes, &LIMITS, &recipes(), REGISTRY)
            .unwrap()
            .tree_hash
    }

    fn parts(files: &[(String, Vec<u8>)]) -> Upload {
        Upload::Parts(
            files
                .iter()
                .map(|(name, bytes)| Part {
                    name: name.clone(),
                    bytes: bytes.clone(),
                })
                .collect(),
        )
    }

    #[test]
    fn every_format_of_the_same_files_is_the_same_tree() {
        let files = example_files(&[], None);
        let in_folder: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|(p, c)| (format!("linked-list/{p}"), c.clone()))
            .chain([("linked-list/.DS_Store".to_owned(), b"junk".to_vec())])
            .collect();
        let hammer = tree_of(Upload::Archive(example(&[], None)));
        assert_eq!(tree_of(Upload::Archive(zip_of(&files))), hammer);
        assert_eq!(
            tree_of(Upload::Archive(zip_of(&in_folder))),
            hammer,
            "folder stripped, junk dropped"
        );
        assert_eq!(tree_of(parts(&files)), hammer, "a folder from the browser");
        assert_eq!(tree_of(parts(&in_folder)), hammer);
        assert_eq!(
            tree_of(parts(&[("linked-list.zip".to_owned(), zip_of(&in_folder))])),
            hammer,
            "one archive as a part"
        );
        // As macOS tar writes it: an AppleDouble file beside every entry.
        let apple = b"\x00\x05\x16\x07".to_vec();
        let mac: Vec<(String, Vec<u8>)> =
            std::iter::once(("._linked-list".to_owned(), apple.clone()))
                .chain(in_folder.iter().cloned())
                .chain([("linked-list/tests/._test_linked_list.py".to_owned(), apple)])
                .collect();
        let items: Vec<Item<'_>> = mac.iter().map(|(p, c)| Item::File(p, c, 0o644)).collect();
        assert_eq!(
            tree_of(parts(&[("linked-list.tar.gz".to_owned(), tgz(&items))])),
            hammer,
            "a macOS .tar.gz of the folder as a part"
        );
    }

    #[test]
    fn a_folder_with_more_than_the_assignment_keeps_its_shape() {
        let mut files = example_files(&[], None);
        files.push(("notes.txt".to_owned(), b"x".to_vec()));
        let in_folder: Vec<(String, Vec<u8>)> = files
            .iter()
            .map(|(p, c)| (format!("hw/{p}"), c.clone()))
            .collect();
        let bytes = packed(parts(&in_folder), &LIMITS).unwrap();
        assert!(check_upload(&bytes, &LIMITS, &recipes(), REGISTRY).is_ok());

        let mut two_folders = in_folder.clone();
        two_folders.push(("other/x.txt".to_owned(), b"x".to_vec()));
        let bytes = packed(parts(&two_folders), &LIMITS).unwrap();
        let refused = check_upload(&bytes, &LIMITS, &recipes(), REGISTRY).unwrap_err();
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.error);
    }

    #[test]
    fn unsafe_or_oversized_uploads_are_refused() {
        let escape = parts(&[("../x".to_owned(), b"x".to_vec())]);
        assert_eq!(
            packed(escape, &LIMITS).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
        let tiny = Limits {
            max_unpacked_bytes: 10,
            ..LIMITS
        };
        let big = parts(&[("a".to_owned(), vec![0; 11])]);
        assert_eq!(
            packed(big, &tiny).unwrap_err().status,
            StatusCode::PAYLOAD_TOO_LARGE
        );
        let twice = parts(&[("a".to_owned(), vec![]), ("./a".to_owned(), vec![])]);
        assert_eq!(
            packed(twice, &LIMITS).unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn accepts_the_example_assignment() {
        let checked = check_upload(&example(&[], None), &LIMITS, &recipes(), REGISTRY).unwrap();
        assert_eq!(checked.assignment.id.to_string(), "linked-list-python");
        assert!(
            checked.containerfile.starts_with(
                "ARG SESSION=session\nFROM registry.test:5000/pedagog/ubuntu:22 AS session\n"
            ),
            "a workspace builds its session image first: {}",
            checked.containerfile
        );
        assert!(
            checked
                .containerfile
                .contains("COPY --chown=grader:grader tests/ /pedagog/tests/")
        );
        assert!(checked.warnings.is_empty(), "{:?}", checked.warnings);
    }

    #[test]
    fn refusals_carry_the_right_status() {
        let status = |bytes: &[u8]| {
            check_upload(bytes, &LIMITS, &recipes(), REGISTRY)
                .unwrap_err()
                .status
        };
        assert_eq!(status(b"junk"), StatusCode::BAD_REQUEST);
        let mut tiny = LIMITS;
        tiny.max_compressed_bytes = 10;
        assert_eq!(
            check_upload(&example(&[], None), &tiny, &recipes(), REGISTRY)
                .unwrap_err()
                .status,
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert_eq!(
            status(&example(&[], Some("id: x\n"))),
            StatusCode::UNPROCESSABLE_ENTITY,
            "assignment.yml doesn't parse"
        );
        let unknown_toolchain = "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n  toolchains: [cobol:1]\n";
        assert_eq!(
            status(&example(&[], Some(unknown_toolchain))),
            StatusCode::UNPROCESSABLE_ENTITY,
            "doesn't resolve against jobs' recipes"
        );
    }

    #[test]
    fn testing_without_tests_is_refused() {
        let yml = "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n  toolchains: [python:3.12]\ntesting:\n  framework: pytest:1\nfiles:\n  tests: hidden\n";
        let err =
            check_upload(&example(&[], Some(yml)), &LIMITS, &recipes(), REGISTRY).unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(err.error.contains("hidden/ not found"), "{}", err.error);
    }

    #[test]
    fn a_file_that_doesnt_parse_is_refused_with_where_and_how_to_fix_it() {
        let yml = "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n  toolchains:\n    - { version: python:3.12 }\n";
        let err =
            check_upload(&example(&[], Some(yml)), &LIMITS, &recipes(), REGISTRY).unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            err.error,
            "environment.toolchains[0]: `version:` is no longer a key\n --> assignment.yml:8:7\n  |\n8 |     - { version: python:3.12 }\n  |       ^\nhelp: write `id: python:3.12`"
        );
    }

    #[test]
    fn the_old_policy_key_is_refused_in_new_uploads_and_read_in_stored_ones() {
        let yml = "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\nassignment:\n  dates:\n    due: 2026-10-20T23:59:00Z\n";
        let bytes = example(&[], Some(yml));
        let err = check_upload(&bytes, &LIMITS, &recipes(), REGISTRY).unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(err.error.contains("renamed to `policy:`"), "{}", err.error);
        let stored = check_stored(&bytes, &LIMITS, &recipes(), REGISTRY).unwrap();
        assert!(
            stored.assignment.policy_block().dates.due.is_some(),
            "a rebuild reads it as it was"
        );
        let renamed = yml.replace("assignment:", "policy:");
        let checked =
            check_upload(&example(&[], Some(&renamed)), &LIMITS, &recipes(), REGISTRY).unwrap();
        assert_eq!(
            checked.assignment.policy_block(),
            stored.assignment.policy_block()
        );
    }

    #[test]
    fn a_results_block_is_refused() {
        let yml = "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\npolicy:\n  results:\n    visibility: { error: hidden }\n";
        let err =
            check_upload(&example(&[], Some(yml)), &LIMITS, &recipes(), REGISTRY).unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            err.error.contains("visibility lives in the tests"),
            "{}",
            err.error
        );
    }

    #[test]
    fn a_workspace_build_records_its_snapshot_excludes() {
        let a = Assignment {
            id: 1,
            course_id: "c".into(),
            slug: "x".into(),
            name: "X".into(),
            current_build_id: None,
        };
        let plan = |kind: &str, extra: &str| {
            let yml = format!(
                "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: {kind}\n{extra}"
            );
            let checked =
                check_upload(&example(&[], Some(&yml)), &LIMITS, &recipes(), REGISTRY).unwrap();
            Plan::from_checked(checked, &a, 1, "k".into()).unwrap()
        };
        let excluding = plan("workspace", "snapshot:\n  exclude: ['data/', '*.bin']\n");
        assert_eq!(
            excluding.snapshot_exclude.as_deref(),
            Some(r#"["data/","*.bin"]"#)
        );
        assert_eq!(
            plan("workspace", "").snapshot_exclude.as_deref(),
            Some("[]"),
            "the rebuildable folders only"
        );
        assert_eq!(plan("upload", "").snapshot_exclude, None, "no sessions");
        assert_eq!(plan("workspace", "").submission_dir, None, "all of it");
    }

    #[test]
    fn a_workspace_build_records_its_submission_dir() {
        let a = Assignment {
            id: 1,
            course_id: "c".into(),
            slug: "x".into(),
            name: "X".into(),
            current_build_id: None,
        };
        let yml = "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n    params: { submission_dir: src/ }\n";
        let checked =
            check_upload(&example(&[], Some(yml)), &LIMITS, &recipes(), REGISTRY).unwrap();
        let plan = Plan::from_checked(checked, &a, 1, "k".into()).unwrap();
        assert_eq!(plan.submission_dir.as_deref(), Some("src"));
    }

    #[test]
    fn a_workspace_build_records_its_runtime_params_with_the_files_values() {
        let yml = |params: &str| {
            format!(
                "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n    params: {{{params}}}\n"
            )
        };
        let checked = check_upload(
            &example(&[], Some(&yml("file_uploads: true"))),
            &LIMITS,
            &recipes(),
            REGISTRY,
        )
        .unwrap();
        assert!(
            !checked.containerfile.contains("file_uploads"),
            "not baked in"
        );
        let a = Assignment {
            id: 1,
            course_id: "c".into(),
            slug: "x".into(),
            name: "X".into(),
            current_build_id: None,
        };
        let plan = Plan::from_checked(checked, &a, 1, "k".into()).unwrap();
        let stored: Vec<serde_json::Value> = serde_json::from_str(&plan.runtime_params).unwrap();
        let file: Vec<(&str, &serde_json::Value)> = stored
            .iter()
            .map(|p| (p["name"].as_str().unwrap(), &p["file"]))
            .collect();
        assert_eq!(
            file,
            [
                ("file_uploads", &serde_json::json!(true)),
                ("file_downloads", &serde_json::Value::Null),
                ("web_preview", &serde_json::Value::Null),
                ("terminal", &serde_json::Value::Null),
                ("record_terminals", &serde_json::Value::Null),
            ]
        );
        let err = check_upload(
            &example(&[], Some(&yml("terminal: 'off'"))),
            &LIMITS,
            &recipes(),
            REGISTRY,
        )
        .unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            err.error.contains("expected true or false"),
            "{}",
            err.error
        );
    }

    #[test]
    fn a_workspace_group_is_refused_on_an_upload_assignment() {
        let yml = |kind: &str| {
            format!(
                "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: {kind}\npolicy:\n  attempts: 2\n  workspace:\n    time_limit: 90m\n"
            )
        };
        let err = check_upload(
            &example(&[], Some(&yml("upload"))),
            &LIMITS,
            &recipes(),
            REGISTRY,
        )
        .unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            err.error
                .contains("only workspace assignments have workspace settings"),
            "{}",
            err.error
        );
        let ok = check_upload(
            &example(&[], Some(&yml("workspace"))),
            &LIMITS,
            &recipes(),
            REGISTRY,
        )
        .unwrap();
        assert_eq!(
            ok.assignment.policy.workspace.unwrap().time_limit,
            Some("90m".parse().unwrap())
        );
    }

    #[test]
    fn host_rules_and_missing_solution_are_warnings() {
        let yml = "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n  network:\n    mode: deny\n    allow:\n      - host: pypi.org\n        ports: [443]\n";
        let bytes = tgz(&[Item::File("assignment.yml", yml.as_bytes(), 0o644)]);
        let checked = check_upload(&bytes, &LIMITS, &recipes(), REGISTRY).unwrap();
        assert_eq!(checked.warnings.len(), 2, "{:?}", checked.warnings);
        assert!(checked.warnings[0].contains("pypi.org:443"));
        assert!(checked.warnings[1].contains("validation will be skipped"));
    }

    #[test]
    fn web_preview_is_a_warning_naming_the_limits_it_gets_around() {
        let yml = |params: &str| {
            format!(
                "id: x\nname: X\nenvironment:\n  os: ubuntu-22\n  platform:\n    kind: workspace\n    params: {{{params}}}\n"
            )
        };
        let warned = |params: &str| {
            check_upload(
                &example(&[], Some(&yml(params))),
                &LIMITS,
                &recipes(),
                REGISTRY,
            )
            .unwrap()
            .warnings
            .into_iter()
            .filter(|w| w.contains("web_preview"))
            .collect::<Vec<_>>()
        };
        assert!(warned("").is_empty(), "off by default");
        let all = warned("web_preview: true");
        assert_eq!(all.len(), 1, "{all:?}");
        for limit in ["`file_downloads`", "`file_uploads`", "`record_terminals`"] {
            assert!(all[0].contains(limit), "{limit} in {}", all[0]);
        }
        let some = warned("web_preview: true, file_uploads: true, record_terminals: false");
        assert_eq!(some.len(), 1, "{some:?}");
        assert!(some[0].contains("Downloads off (`file_downloads`)"));
        assert!(!some[0].contains("`file_uploads`") && !some[0].contains("`record_terminals`"));
        assert!(
            warned("web_preview: true, file_uploads: true, file_downloads: true, record_terminals: false")
                .is_empty(),
            "nothing to get around"
        );
        let shell = warned(
            "web_preview: true, file_uploads: true, file_downloads: true, record_terminals: false, terminal: false",
        );
        assert_eq!(shell.len(), 1, "{shell:?}");
        assert!(
            shell[0].contains("Terminal off (`terminal`)"),
            "{}",
            shell[0]
        );
        assert!(
            !all[0].contains("`terminal`"),
            "the terminal is on by default"
        );
    }

    /// jobs' recipes plus a registry with namespace `vscode`, in a fresh folder.
    fn recipes_with_a_registry(name: &str) -> PathBuf {
        fn copy(from: &Path, to: &Path) {
            std::fs::create_dir_all(to).unwrap();
            for entry in std::fs::read_dir(from).unwrap() {
                let path = entry.unwrap().path();
                let target = to.join(path.file_name().unwrap());
                if path.is_dir() {
                    copy(&path, &target);
                } else {
                    std::fs::copy(&path, &target).unwrap();
                }
            }
        }
        let dir = std::env::temp_dir().join(format!("jobs-registry-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for sub in ["os", "platforms", "toolchains"] {
            copy(&recipes().join(sub), &dir.join(sub));
        }
        let digest = "sha256:".to_owned() + &"ab".repeat(32);
        std::fs::create_dir_all(dir.join("registries")).unwrap();
        std::fs::write(
            dir.join("registries/open-vsx.yaml"),
            format!("id: open-vsx\nnamespace: vscode\ncontract: 1\ninterface: {{ image: \"ghcr.io/x/open-vsx:1@{digest}\" }}\nneeds: {{ platform: workspace }}\ninstall: {{ build: \"i {{file}}\", session: \"i {{file}}\" }}\n"),
        )
        .unwrap();
        dir
    }

    fn with_packages(packages: &str) -> Vec<u8> {
        let original = std::fs::read_to_string(fixture().join("assignment.yml")).unwrap();
        let yml = original.replacen(
            "environment:\n",
            &format!("environment:\n  packages: {packages}\n"),
            1,
        );
        assert_ne!(yml, original);
        example(&[], Some(&yml))
    }

    #[test]
    fn valid_packages_are_accepted_with_a_warning() {
        let dir = recipes_with_a_registry("valid");
        let bytes = with_packages("[vscode:rust-lang.rust-analyzer@0.3.3113]");
        let checked = check_upload(&bytes, &LIMITS, &dir, REGISTRY);
        let _ = std::fs::remove_dir_all(&dir);
        let checked = checked.unwrap();
        assert_eq!(
            checked.warnings,
            ["packages aren't installed yet: rust-lang.rust-analyzer"]
        );
        let assignment = Assignment {
            id: 1,
            course_id: "c".into(),
            slug: "ll".into(),
            name: "LL".into(),
            current_build_id: None,
        };
        let plan = Plan::from_checked(checked, &assignment, 1, "k".into()).unwrap();
        assert_eq!(
            plan.warnings,
            ["packages aren't installed yet: rust-lang.rust-analyzer"],
            "the build keeps them"
        );
    }

    #[test]
    fn bad_packages_are_refused_with_their_suggestions() {
        let dir = recipes_with_a_registry("bad");
        let unknown = check_upload(
            &with_packages("[npm:left-pad@1.3.0]"),
            &LIMITS,
            &dir,
            REGISTRY,
        );
        let missing = check_upload(
            &with_packages("[vscode:rust-lang.rust-analyzer]"),
            &LIMITS,
            &dir,
            REGISTRY,
        );
        let _ = std::fs::remove_dir_all(&dir);
        let err = unknown.unwrap_err();
        assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            err.error,
            "package npm:left-pad@1.3.0: no registry has namespace \"npm\"\n  help: namespaces: vscode (open-vsx)"
        );
        let err = missing.unwrap_err();
        assert!(err.error.contains("needs an exact version\n  help: write it as vscode:rust-lang.rust-analyzer@<version>"), "{}", err.error);
        let err =
            check_upload(&with_packages("[numpy]"), &LIMITS, &recipes(), REGISTRY).unwrap_err();
        assert_eq!(
            err.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "doesn't parse"
        );
        assert!(err.error.contains("namespace"), "{}", err.error);
    }

    #[test]
    fn in_process_isolation_is_a_warning() {
        let original = std::fs::read_to_string(fixture().join("assignment.yml")).unwrap();
        let yml = original.replace(
            "framework: pytest:2",
            "framework: pytest:2\n  isolation: in-process",
        );
        let checked =
            check_upload(&example(&[], Some(&yml)), &LIMITS, &recipes(), REGISTRY).unwrap();
        assert_eq!(checked.warnings.len(), 1, "{:?}", checked.warnings);
        assert!(
            checked.warnings[0].contains("can read the tests"),
            "{:?}",
            checked.warnings
        );
    }

    #[test]
    fn an_unknown_isolation_is_refused_listing_the_modes() {
        let original = std::fs::read_to_string(fixture().join("assignment.yml")).unwrap();
        for value in ["process", "in_process"] {
            let yml = original.replace(
                "framework: pytest:2",
                &format!("framework: pytest:2\n  isolation: {value}"),
            );
            let err =
                check_upload(&example(&[], Some(&yml)), &LIMITS, &recipes(), REGISTRY).unwrap_err();
            assert_eq!(err.status, StatusCode::UNPROCESSABLE_ENTITY);
            assert!(
                err.error
                    .contains(&format!("`{value}` isn't one of the values here")),
                "{}",
                err.error
            );
            assert!(
                err.error
                    .contains("the modes are `isolated` (the default) and `in-process`"),
                "{}",
                err.error
            );
            assert!(!err.error.contains("did you mean"), "{}", err.error);
        }
    }

    #[test]
    fn pytest_module_names_that_clash_are_warnings() {
        let checked = check_upload(
            &example(
                &[
                    ("tests/linked_list.py", b"" as &[u8]),
                    ("starter/queue.py", b""),
                ],
                None,
            ),
            &LIMITS,
            &recipes(),
            REGISTRY,
        )
        .unwrap();
        assert_eq!(checked.warnings.len(), 2, "{:?}", checked.warnings);
        assert!(checked.warnings[0].starts_with(
            "`tests/linked_list.py` has the same module name as `starter/linked_list.py` and `solution/linked_list.py`"
        ));
        assert!(
            checked.warnings[1]
                .starts_with("`starter/queue.py` is named like Python's standard `queue` module")
        );

        let original = std::fs::read_to_string(fixture().join("assignment.yml")).unwrap();
        let other = original.replace("framework: pytest:2", "framework: catch2:3");
        assert_ne!(other, original);
        let paths = ["starter/queue.py".to_owned(), "tests/queue.py".to_owned()];
        let files = AssignmentFiles {
            starter: Some("starter".into()),
            tests: Some("tests".into()),
            solution: None,
        };
        let said = |yml: &str| name_warnings(&serde_yaml::from_str(yml).unwrap(), &files, &paths);
        assert_eq!(said(&original).len(), 2);
        assert!(said(&other).is_empty(), "pytest assignments only");
    }
}
