//! Assignment builds: decide whether an upload needs a build, supersede an
//! attempt in flight, drive the Kaniko Job, then validate the image by running
//! the reference solution against the tests, and judge its results.
//!
//! Each stage can be resumed from the database and the cluster after a restart
//! ([`reconcile`]).

use std::time::Duration;

use pedagog_core::api::MadeCurrent;
use pedagog_core::recipe::render::Needed;
use pedagog_core::results::Results;
use pedagog_k8s::build::{BuildRequest, Context, IfBuilt, JobKey, JobState, Waited};
use pedagog_k8s::validate::ValidationRequest;
use pedagog_store::db::assignments::LogPhase;
use pedagog_store::db::queue;
use pedagog_store::db::{self as store_db, assignments as db, snapshots as snapshots_db};
use pedagog_store::objects::results_key;
use pedagog_store::{
    AssignmentBuild, AssignmentBuildStatus, AssignmentUpload, Notify, ValidationStatus,
};
use serde::Serialize;
use sqlx::PgConnection;

use crate::admission::Launch;
use crate::build_logs;
use crate::intake;
use crate::settings::{RunSettings, settings_of};
use crate::state::AppState;

/// Extra validity for presigned URLs beyond their Job's deadline.
const URL_MARGIN: Duration = Duration::from_secs(600);

/// The assignment part of its Jobs' names: course and slug.
pub fn job_id(course: &str, slug: &str) -> String {
    format!("{course}-{slug}")
}

/// An upload, rendered and ready to build and validate.
#[derive(Clone, Debug)]
pub struct Plan {
    pub assignment_id: i64,
    pub course: String,
    pub slug: String,
    pub upload_id: i64,
    pub tree_hash: String,
    pub object_key: String,
    pub containerfile: String,
    /// The ingredients its build `vend`s.
    pub ingredients: Vec<Needed>,
    pub has_solution: bool,
    pub settings: RunSettings,
    /// The file's `policy:` block as JSON.
    pub policy: String,
    /// The platform's runtime params as JSON.
    pub runtime_params: String,
    /// A workspace's `snapshot.exclude` as a JSON list (`None`: no session).
    pub snapshot_exclude: Option<String>,
    /// A workspace's `submission_dir` (`None`: the whole workspace).
    pub submission_dir: Option<String>,
    /// Who started this attempt.
    pub uploaded_by: Option<i64>,
    /// The build whose upload this builds again.
    pub rebuild_of: Option<i64>,
    /// Intake's warnings about the upload, kept with the build.
    pub warnings: Vec<String>,
}

impl Plan {
    /// Covers everything that goes into the image: the rendered Containerfile
    /// and the archive's files.
    pub fn image_hash(&self) -> String {
        let mut h = blake3::Hasher::new();
        h.update(self.containerfile.as_bytes());
        h.update(b"\0");
        h.update(self.tree_hash.as_bytes());
        h.finalize().to_hex().to_string()
    }

    pub fn image_ref(&self, registry: &str) -> String {
        let hash = self.image_hash();
        format!(
            "{registry}/pedagog/assignments/{}/{}:{}",
            self.course,
            self.slug,
            &hash[..16]
        )
    }

    /// Where a workspace's session image goes: beside the image, tagged
    /// `<tag>-session`. Uploads have none.
    pub fn session_image_ref(&self, registry: &str) -> Option<String> {
        self.settings
            .platform
            .has_session()
            .then(|| format!("{}-session", self.image_ref(registry)))
    }

    fn build_key(&self) -> JobKey {
        JobKey::assignment(&job_id(&self.course, &self.slug), &self.image_hash())
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case", tag = "status")]
pub enum Decision {
    /// A build attempt started (every upload builds: nothing is reused).
    Dispatched { build_id: i64 },
}

pub async fn dispatch(state: &AppState, plan: Plan) -> anyhow::Result<Decision> {
    let id = plan.assignment_id;
    // One dispatch decision per assignment at a time, across replicas. The
    // decision's queries run on the lock's own connection, so concurrent
    // dispatches can't exhaust the pool waiting for a second one.
    let mut tx = state.pool.begin().await?;
    store_db::lock(&mut tx, &format!("dispatch:{id}")).await?;
    let image_hash = plan.image_hash();
    if let Some(running) = db::in_flight_for(&mut *tx, id).await? {
        supersede(state, &mut tx, &running).await?;
    }
    let image_ref = plan.image_ref(&state.config.registry);
    let session_image_ref = plan.session_image_ref(&state.config.registry);
    let build_id = db::start_build(
        &mut *tx,
        &db::NewBuild {
            assignment_id: id,
            upload_id: plan.upload_id,
            image_hash: &image_hash,
            image_ref: &image_ref,
            session_image_ref: session_image_ref.as_deref(),
            settings: &plan.settings.to_stored()?,
            policy: &plan.policy,
            runtime_params: &plan.runtime_params,
            uploaded_by: plan.uploaded_by,
            rebuild_of: plan.rebuild_of,
        },
    )
    .await?;
    if let Some(exclude) = &plan.snapshot_exclude {
        snapshots_db::set_build_excludes(
            &mut *tx,
            build_id,
            exclude,
            plan.submission_dir.as_deref(),
        )
        .await?;
    }
    db::record_ingredients(
        &mut *tx,
        build_id,
        &crate::ingredients::checksums(&plan.ingredients),
    )
    .await?;
    db::record_upload_warnings(&mut *tx, build_id, &plan.warnings).await?;
    tx.commit().await?;
    tracing::info!(course = %plan.course, assignment = %plan.slug, build = build_id, image = %image_ref, "build dispatched");
    spawn(state, build_id, plan, Resume::Build);
    Ok(Decision::Dispatched { build_id })
}

/// Latest upload wins: mark the older attempt superseded, then stop its Jobs.
/// In that order: the caller's transaction holds the build's row until it
/// commits, so whoever sees a Job vanish can't mark the attempt failed first.
async fn supersede(
    state: &AppState,
    conn: &mut PgConnection,
    running: &AssignmentBuild,
) -> anyhow::Result<()> {
    db::supersede(conn, running.id).await?;
    stop_jobs(state, running).await;
    Ok(())
}

/// Stop a superseded attempt's build and validation Jobs.
async fn stop_jobs(state: &AppState, running: &AssignmentBuild) {
    let id = job_id(&running.course_id, &running.slug);
    for key in [
        JobKey::assignment(&id, &running.image_hash),
        JobKey::validation(&id, &running.uid),
    ] {
        if let Err(e) = state.builder.remove(&key).await {
            tracing::warn!(build = running.id, error = %e, "deleting a superseded Job failed");
        }
    }
    tracing::info!(course = %running.course_id, assignment = %running.slug, build = running.id, "superseded");
}

/// Why an earlier build can't be made current.
#[derive(Debug, PartialEq, Eq)]
pub enum NotMade {
    NoSuchBuild,
    AlreadyCurrent,
    NotUsable,
}

/// Make one of an assignment's earlier builds current, whatever is going on:
/// cancel the attempt in flight, then switch to it, or, when its image was
/// cleaned up, build its upload again (which becomes current once it
/// validates).
pub async fn make_current(
    state: &AppState,
    assignment_id: i64,
    build: i64,
    regrade: Option<Notify>,
    by: Option<i64>,
) -> anyhow::Result<Result<MadeCurrent, NotMade>> {
    let mut tx = state.pool.begin().await?;
    store_db::lock(&mut tx, &format!("dispatch:{assignment_id}")).await?;
    let flying = db::in_flight_for(&mut *tx, assignment_id).await?;
    let outcome = db::make_current(&mut tx, assignment_id, build, regrade).await?;
    tx.commit().await?;
    match outcome {
        None => Ok(Err(NotMade::NoSuchBuild)),
        Some(db::MadeCurrent::AlreadyCurrent) => Ok(Err(NotMade::AlreadyCurrent)),
        Some(db::MadeCurrent::NotUsable) => Ok(Err(NotMade::NotUsable)),
        Some(db::MadeCurrent::Current { cancelled }) => {
            if let Some(running) = flying.filter(|f| Some(f.id) == cancelled) {
                stop_jobs(state, &running).await;
            }
            tracing::info!(
                assignment = assignment_id,
                build,
                ?cancelled,
                "made current"
            );
            Ok(Ok(MadeCurrent::Current {
                cancelled,
                outdated: None,
            }))
        }
        Some(db::MadeCurrent::NeedsRebuild { upload_id }) => {
            let upload = db::get_upload(&state.pool, upload_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("build {build} has no upload {upload_id}"))?;
            let mut plan = plan_for(state, &state.pool, &upload).await?;
            plan.uploaded_by = by;
            plan.rebuild_of = Some(build);
            let Decision::Dispatched { build_id } = dispatch(state, plan).await?;
            if let Some(notify) = regrade {
                db::request_regrade(&state.pool, build_id, notify).await?;
            }
            tracing::info!(
                assignment = assignment_id,
                build,
                rebuild = build_id,
                "rebuilding to make current"
            );
            Ok(Ok(MadeCurrent::Rebuilding {
                build: build_id,
                cancelled: flying.map(|f| f.id),
            }))
        }
    }
}

/// Where an attempt picks up.
#[derive(Clone, Copy, Debug)]
enum Resume {
    /// Start the build Job, replacing one that already built this image (an
    /// identical upload still rebuilds: its base or ingredients may have moved).
    Build,
    /// The build Job exists; wait for it.
    AwaitBuild,
    /// The image is built; queue validation (admission starts it, the
    /// test-run watcher judges it).
    Validate,
}

fn spawn(state: &AppState, build_id: i64, plan: Plan, from: Resume) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(e) = run(&state, build_id, &plan, from).await {
            tracing::error!(build = build_id, error = %e, "build attempt failed to run");
            let message = e.to_string();
            match from {
                Resume::Build | Resume::AwaitBuild => {
                    let _ = db::finish_build(&state.pool, build_id, false, Some(&message)).await;
                }
                Resume::Validate => {
                    let problems = [format!("validation couldn't run: {message}")];
                    let _ = db::finish_validation(
                        &state.pool,
                        build_id,
                        ValidationStatus::Invalid,
                        None,
                        &problems,
                    )
                    .await;
                }
            }
        }
    });
}

async fn run(state: &AppState, build_id: i64, plan: &Plan, from: Resume) -> anyhow::Result<()> {
    let image_ref = plan.image_ref(&state.config.registry);
    let build_key = plan.build_key();
    let deadline = state.config.assignment_build_deadline;
    if let Resume::Build = from {
        let url = state
            .objects
            .presign_get(&plan.object_key, deadline + URL_MARGIN)
            .await?;
        let ingredients =
            crate::ingredients::fetches(state, &plan.ingredients, deadline + URL_MARGIN).await?;
        let request = BuildRequest {
            dest: image_ref.clone(),
            session: plan.session_image_ref(&state.config.registry),
            containerfile: plan.containerfile.clone(),
            context: Context::Archive {
                url: url.to_string(),
                tree_hash: plan.tree_hash.clone(),
            },
            ingredients,
            deadline: Some(deadline),
            if_built: IfBuilt::Rebuild,
        };
        let outcome = state.builder.ensure(&build_key, &request).await?;
        tracing::info!(build = build_id, ?outcome, "build Job ensured");
    }
    if let Resume::Build | Resume::AwaitBuild = from {
        let waited = state.builder.wait(&build_key, Some(deadline)).await?;
        // The log is kept before the build ends, so a page that hears it end
        // finds it (a superseded attempt's isn't: its Job was deleted).
        let still_running = db::build_by_id(&state.pool, build_id)
            .await?
            .filter(|b| b.build_status == AssignmentBuildStatus::Running);
        match waited {
            Waited::Succeeded => {
                if let Some(b) = &still_running {
                    let log = state.builder.logs(&build_key).await;
                    build_logs::keep(state, b, LogPhase::Build, &log).await;
                }
                if !db::finish_build(&state.pool, build_id, true, None).await? {
                    return Ok(()); // superseded meanwhile
                }
                tracing::info!(build = build_id, "image built");
            }
            Waited::Failed { logs } => {
                let reason = build_logs::reason(&logs);
                if let Some(b) = &still_running {
                    build_logs::keep(state, b, LogPhase::Build, &logs).await;
                }
                if db::finish_build(&state.pool, build_id, false, Some(&reason)).await? {
                    tracing::warn!(build = build_id, %reason, "image build failed");
                }
                return Ok(());
            }
        }
    }
    if !plan.has_solution {
        db::finish_validation(&state.pool, build_id, ValidationStatus::Skipped, None, &[]).await?;
        tracing::info!(
            build = build_id,
            "validation skipped (no reference solution)"
        );
        return Ok(());
    }
    // Admission starts the validation; the test-run watcher judges it.
    if queue::enqueue_validation(&state.pool, build_id).await? {
        tracing::info!(build = build_id, "validation queued");
    }
    Ok(())
}

/// Judge a validation whose pod (made for the build `uid`) ended, or whose
/// Job is gone, from the results it uploaded, and end the attempt. Does
/// nothing if it isn't running (already settled, or superseded), so reports
/// of the same pod can repeat, or if the pod was another build's with the
/// same id (from before a database reset or restore).
pub async fn settle_validation(
    state: &AppState,
    build_id: i64,
    uid: &str,
    succeeded: bool,
) -> anyhow::Result<()> {
    let Some(build) = db::build_by_id(&state.pool, build_id).await? else {
        return Ok(());
    };
    let running = !build.finished && build.validation_status == ValidationStatus::Running;
    if !crate::grading::settles(running, &build.uid, uid) {
        return Ok(());
    }
    let key = results_key(&build.uid);
    let (uploaded, mut verdict) = match crate::grading::fetch_results(&state.objects, &key).await {
        Ok(bytes) => {
            let verdict = judge(bytes.as_deref());
            (bytes, verdict)
        }
        Err(size) => (
            None,
            Verdict {
                status: ValidationStatus::Invalid,
                results: None,
                problems: vec![crate::grading::too_large(size)],
            },
        ),
    };
    let log = state
        .builder
        .logs(&JobKey::validation(
            &job_id(&build.course_id, &build.slug),
            &build.uid,
        ))
        .await;
    if uploaded.is_none() && !succeeded {
        verdict.problems.push(format!(
            "the validation pod ended without results: {} (see the validation log)",
            build_logs::reason(&log)
        ));
    }
    build_logs::keep(state, &build, LogPhase::Validation, &log).await;
    if db::finish_validation(
        &state.pool,
        build_id,
        verdict.status,
        verdict.results.as_deref(),
        &verdict.problems,
    )
    .await?
    {
        tracing::info!(build = build_id, status = %verdict.status, "validated");
    }
    crate::grading::forget_results(&state.objects, &key).await;
    Ok(())
}

/// Start a released validation: mark it running and create its Job, in the
/// caller's release transaction.
pub async fn launch_validation(
    state: &AppState,
    conn: &mut PgConnection,
    build_id: i64,
) -> Result<(), Launch> {
    let build = db::build_by_id(&mut *conn, build_id)
        .await
        .map_err(Launch::transient)?
        .ok_or_else(|| Launch::permanent(format!("build {build_id} is missing")))?;
    let settings = settings_of(state, &mut *conn, &build)
        .await
        .map_err(Launch::permanent)?;
    let deadline = state.config.validation.deadline;
    let results_url = state
        .objects
        .presign_put(&results_key(&build.uid), deadline + URL_MARGIN)
        .await
        .map_err(Launch::transient)?;
    if !db::start_validation(&mut *conn, build_id)
        .await
        .map_err(Launch::transient)?
    {
        return Ok(()); // superseded meanwhile
    }
    let request = ValidationRequest {
        build_id,
        build_uid: build.uid.clone(),
        image: build.image_ref.clone(),
        init_image: state.config.init_image.clone(),
        results_url: results_url.to_string(),
        isolation: settings.isolation,
        egress: settings.egress,
        deadline,
        cpu: state.config.validation.cpu.clone(),
        memory: state.config.validation.memory.clone(),
        disk: state.config.validation.disk.clone(),
    };
    let key = JobKey::validation(&job_id(&build.course_id, &build.slug), &build.uid);
    let outcome = state
        .builder
        .ensure_validation(&key, &request)
        .await
        .map_err(Launch::kube)?;
    tracing::info!(build = build_id, ?outcome, "validation Job ensured");
    Ok(())
}

/// End a validation that can never start.
pub async fn fail_validation(state: &AppState, build_id: i64, message: &str) {
    let problems = [format!("validation {message}")];
    if let Err(e) = db::finish_validation(
        &state.pool,
        build_id,
        ValidationStatus::Invalid,
        None,
        &problems,
    )
    .await
    {
        tracing::error!(build = build_id, error = %e, "recording a failed validation failed");
    }
}

/// What a validation run's results.yaml says about the assignment.
#[derive(Debug, PartialEq, Eq)]
pub struct Verdict {
    pub status: ValidationStatus,
    /// The parsed results as JSON, when they can be trusted.
    pub results: Option<String>,
    pub problems: Vec<String>,
}

/// Missing, unparseable or inconsistent results are `invalid` (untrusted, not
/// stored); consistent results where the solution disagrees with the tests
/// are `failed` (stored, with the mismatches); otherwise `passed`.
pub fn judge(uploaded: Option<&[u8]>) -> Verdict {
    let invalid = |problems: Vec<String>| Verdict {
        status: ValidationStatus::Invalid,
        results: None,
        problems,
    };
    let Some(bytes) = uploaded else {
        return invalid(vec![
            "no results.yaml was uploaded (the run crashed or timed out)".into(),
        ]);
    };
    let results: Results = match serde_yaml::from_slice(bytes) {
        Ok(r) => r,
        Err(e) => return invalid(vec![format!("results.yaml didn't parse: {e}")]),
    };
    let problems = results.problems();
    if !problems.is_empty() {
        return invalid(problems);
    }
    let json = serde_json::to_string(&results).ok();
    // The reference solution must load: a run that couldn't run its tests
    // would otherwise validate with whatever ran.
    if let Some(output) = results.run_error() {
        return Verdict {
            status: ValidationStatus::Failed,
            results: json,
            problems: vec![format!(
                "the tests couldn't all run with the reference solution:\n{output}"
            )],
        };
    }
    let mismatches: Vec<String> = results
        .solution_mismatches()
        .iter()
        .map(ToString::to_string)
        .collect();
    Verdict {
        status: if mismatches.is_empty() {
            ValidationStatus::Passed
        } else {
            ValidationStatus::Failed
        },
        results: json,
        problems: mismatches,
    }
}

/// After a restart: resume every attempt in flight from where the cluster says
/// it is, and dispatch uploads that never got an attempt.
pub async fn reconcile(state: &AppState) -> anyhow::Result<()> {
    for build in db::in_flight(&state.pool).await? {
        let upload = upload_of(state, &build).await?;
        let plan = match plan_for(state, &state.pool, &upload).await {
            Ok(plan) => plan,
            Err(e) => {
                let message = format!("can't resume after a restart: {e}");
                db::finish_build(&state.pool, build.id, false, Some(&message)).await?;
                continue;
            }
        };
        let from = match build.build_status {
            AssignmentBuildStatus::Running => {
                match state
                    .builder
                    .poll(&JobKey::assignment(
                        &job_id(&build.course_id, &build.slug),
                        &build.image_hash,
                    ))
                    .await?
                {
                    JobState::Gone => {
                        db::finish_build(&state.pool, build.id, false, Some("interrupted")).await?;
                        continue;
                    }
                    _ => Resume::AwaitBuild,
                }
            }
            AssignmentBuildStatus::Succeeded => match build.validation_status {
                ValidationStatus::Pending => Resume::Validate,
                // Queued: admission starts it; running: the test-run watcher
                // and sweep judge it (from its results, even if the Job is gone).
                _ => continue,
            },
            _ => continue,
        };
        tracing::info!(build = build.id, ?from, "resuming");
        spawn(state, build.id, plan, from);
    }
    for upload in db::uploads_without_builds(&state.pool).await? {
        match plan_for(state, &state.pool, &upload).await {
            Ok(plan) => {
                let decision = dispatch(state, plan).await?;
                tracing::info!(
                    upload = upload.id,
                    ?decision,
                    "dispatched an orphaned upload"
                );
            }
            Err(e) => {
                tracing::warn!(upload = upload.id, error = %e, "orphaned upload can't be planned")
            }
        }
    }
    Ok(())
}

async fn upload_of(state: &AppState, build: &AssignmentBuild) -> anyhow::Result<AssignmentUpload> {
    db::get_upload(&state.pool, build.upload_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("build {} has no upload {}", build.id, build.upload_id))
}

/// Re-derives an upload's plan from its stored archive.
pub(crate) async fn plan_for<'e>(
    state: &AppState,
    db: impl sqlx::PgExecutor<'e>,
    upload: &AssignmentUpload,
) -> anyhow::Result<Plan> {
    let assignment = db::assignment_by_id(db, upload.assignment_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("upload {} has no assignment", upload.id))?;
    let bytes = state.objects.get(&upload.object_key).await?;
    let config = state.config.clone();
    let checked = tokio::task::spawn_blocking(move || {
        intake::check_stored(
            &bytes,
            &config.limits,
            &config.recipes_dir,
            &config.registry,
        )
    })
    .await?
    .map_err(|r| anyhow::anyhow!(r.error))?;
    Plan::from_checked(checked, &assignment, upload.id, upload.object_key.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(containerfile: &str, tree: &str) -> Plan {
        Plan {
            assignment_id: 1,
            course: "cop3502-f26".into(),
            slug: "ll".into(),
            upload_id: 1,
            tree_hash: tree.into(),
            object_key: "assignments/cop3502-f26/ll/t.tgz".into(),
            containerfile: containerfile.into(),
            ingredients: Vec::new(),
            has_solution: true,
            settings: crate::settings::RunSettings {
                platform: pedagog_core::recipe::platform::PlatformKind::Upload,
                isolation: pedagog_core::recipe::assignment::Isolation::Process,
                egress: pedagog_k8s::validate::Egress::Deny,
                submission: Default::default(),
            },
            policy: "{}".into(),
            runtime_params: "[]".into(),
            snapshot_exclude: None,
            submission_dir: None,
            uploaded_by: None,
            rebuild_of: None,
            warnings: Vec::new(),
        }
    }

    #[test]
    fn image_hash_covers_containerfile_and_files() {
        let base = plan("FROM a\n", "tree-1");
        assert_eq!(base.image_hash(), plan("FROM a\n", "tree-1").image_hash());
        assert_ne!(base.image_hash(), plan("FROM b\n", "tree-1").image_hash());
        assert_ne!(base.image_hash(), plan("FROM a\n", "tree-2").image_hash());
        let image = base.image_ref("reg:5000");
        assert!(
            image.starts_with("reg:5000/pedagog/assignments/cop3502-f26/ll:"),
            "{image}"
        );
        assert_eq!(image.rsplit(':').next().unwrap().len(), 16);
    }

    #[test]
    fn only_workspaces_get_a_session_image_beside_theirs() {
        let upload = plan("FROM a\n", "tree-1");
        assert_eq!(upload.session_image_ref("reg:5000"), None);
        let mut workspace = upload.clone();
        workspace.settings.platform = pedagog_core::recipe::platform::PlatformKind::Workspace;
        assert_eq!(
            workspace.session_image_ref("reg:5000"),
            Some(format!("{}-session", workspace.image_ref("reg:5000")))
        );
    }

    #[test]
    fn decisions_serialize_with_a_status_tag() {
        let json = serde_json::to_value(Decision::Dispatched { build_id: 7 }).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"status": "dispatched", "build_id": 7})
        );
    }

    const FIXTURE: &[u8] = include_bytes!("../../core/testdata/pedagog-pytest-results.json");

    #[test]
    fn real_results_pass() {
        let v = judge(Some(FIXTURE));
        assert_eq!(v.status, ValidationStatus::Passed, "{:?}", v.problems);
        assert!(v.problems.is_empty());
        assert!(v.results.unwrap().contains("\"pop-front\""));
    }

    #[test]
    fn mismatches_fail_and_keep_the_results() {
        // The stretch goal is declared to fail; make the solution pass it.
        let text = std::str::from_utf8(FIXTURE).unwrap().replacen(
            "\"status\": \"fail\"",
            "\"status\": \"pass\"",
            1,
        );
        let v = judge(Some(text.as_bytes()));
        assert_eq!(v.status, ValidationStatus::Failed);
        assert!(v.results.is_some());
        assert_eq!(
            v.problems,
            ["reverse: expected the solution to fail, but it passed"]
        );
    }

    #[test]
    fn a_solution_whose_tests_cant_run_fails() {
        let text = std::str::from_utf8(FIXTURE).unwrap().replacen(
            "{",
            r#"{"run": {"status": "error", "output": "solution.py: SyntaxError"},"#,
            1,
        );
        let v = judge(Some(text.as_bytes()));
        assert_eq!(v.status, ValidationStatus::Failed);
        assert!(v.problems[0].contains("SyntaxError"), "{:?}", v.problems);
    }

    #[test]
    fn untrustworthy_results_are_invalid_and_not_kept() {
        for (bytes, needle) in [
            (None, "no results.yaml"),
            (Some(&b"{not yaml"[..]), "didn't parse"),
        ] {
            let v = judge(bytes);
            assert_eq!(v.status, ValidationStatus::Invalid);
            assert!(v.results.is_none());
            assert!(v.problems[0].contains(needle), "{:?}", v.problems);
        }
        // Consistent shape, inconsistent numbers: the summary doesn't add up.
        let text =
            std::str::from_utf8(FIXTURE)
                .unwrap()
                .replacen("\"total\": 10.0", "\"total\": 99.0", 1);
        let v = judge(Some(text.as_bytes()));
        assert_eq!(v.status, ValidationStatus::Invalid);
        assert!(v.problems[0].contains("summary"), "{:?}", v.problems);
    }
}
