//! The sessions controller: makes workspace sessions' pods and keeps them in
//! step with the store. Off unless `PEDAGOG_SESSIONS` turns sessions on.
//!
//! Every tick (or sooner, when a start is queued or a session stops), it:
//! - ends attempts whose end has come (the clock is the server's alone);
//! - stops sessions with no tab for [`IDLE_MS`] (the daemon's heartbeat);
//!   the idle clock starts when the session's workspace is ready, so one whose
//!   tab never connects stops as if its last heartbeat were then;
//! - marks sessions ready when their pod is (the clock's start on an
//!   attempt's first), and stops those whose pod went away, ended, or didn't
//!   get ready within [`START_MS`];
//! - deletes every session pod that isn't its live session's (its Service and
//!   route go with it; the attempt's volume stays), but keeps an ended
//!   attempt's for a while, for its daemon to send the final copy (see
//!   [`crate::finals`]);
//! - admits queued starts, oldest first, while the namespace's quota has room.
//!
//! Each of ending, reconciling and every admission takes an advisory lock
//! (one replica at a time) in a transaction of its own and runs its queries
//! there: a tick holds one pooled connection at a time, never waiting for a
//! second while it holds one.
//!
//! Each pod's daemon gets the api's address in its environment (session pods
//! have no DNS) and a fresh token in a Secret only its container mounts; the
//! store keeps the token's hash, set in the transaction that admits it.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::Duration;

use pedagog_core::clock::{EndedBy, millis};
use pedagog_core::recipe::policy::{AssignmentPolicy, PolicyEdits};
use pedagog_core::recipe::runtime::{self, RuntimeParam};
use pedagog_k8s::sessions::{PodState, SessionPod, SessionSize, Sessions, pod_name, volume_name};
use pedagog_k8s::{KubeError, is_refusal};
use pedagog_store::db::sessions::{self as db, Admitted, Change, Context, EndedHow, StopReason};
use sqlx::{PgPool, Postgres, Transaction};
use time::OffsetDateTime;

use crate::config::SessionsConfig;
use crate::state::AppState;

const TICK: Duration = Duration::from_secs(2);
/// No tab this long, and the workspace stops (its files are kept).
pub const IDLE_MS: i64 = 10 * 60_000;
/// A pod not ready this long after it was made won't be.
pub const START_MS: i64 = 10 * 60_000;
/// At most this many starts are admitted per tick.
const ADMIT_PER_TICK: usize = 8;

/// The controller's loop; runs for the life of the service (idle when
/// sessions are off).
pub async fn run(state: AppState) {
    let (Some(config), Some(sessions)) = (state.config.sessions.clone(), state.sessions.clone())
    else {
        return std::future::pending().await;
    };
    loop {
        if let Err(e) = tick(&state.pool, &sessions, &config).await {
            tracing::warn!(error = %e, "sessions tick failed");
        }
        tokio::select! {
            () = tokio::time::sleep(TICK) => {}
            () = state.wakes.wait(db::WAKE_CHANNEL) => {}
        }
    }
}

fn now_ms() -> i64 {
    millis(OffsetDateTime::now_utc())
}

/// The sessions namespace, as the controller uses it.
trait Cluster {
    async fn pods(&self) -> Result<Vec<PodState>, KubeError>;
    async fn delete(&self, pod: &str) -> Result<(), KubeError>;
    async fn fits(&self, size: &SessionSize) -> Result<bool, KubeError>;
    async fn create(
        &self,
        pod: &SessionPod,
        volume_size: &str,
        token: &str,
    ) -> Result<(), KubeError>;
}

impl Cluster for Sessions {
    async fn pods(&self) -> Result<Vec<PodState>, KubeError> {
        Sessions::pods(self).await
    }

    async fn delete(&self, pod: &str) -> Result<(), KubeError> {
        Sessions::delete(self, pod).await
    }

    async fn fits(&self, size: &SessionSize) -> Result<bool, KubeError> {
        Sessions::fits(self, size).await
    }

    async fn create(
        &self,
        pod: &SessionPod,
        volume_size: &str,
        token: &str,
    ) -> Result<(), KubeError> {
        Sessions::create(self, pod, volume_size, token).await
    }
}

async fn tick(
    pool: &PgPool,
    sessions: &impl Cluster,
    config: &SessionsConfig,
) -> anyhow::Result<()> {
    if !end_due(pool).await? {
        return Ok(());
    }
    let Some(mut tx) = locked(pool).await? else {
        return Ok(());
    };
    let pods = sessions.pods().await?;
    let open = db::open(&mut *tx).await?;
    let holding = crate::finals::holding(&mut tx).await?;
    for step in reconcile(&open, &pods, now_ms())
        .into_iter()
        .filter(|s| !matches!(s, Step::Delete(pod) if holding.contains(pod)))
    {
        let done = match &step {
            Step::Ready(session) => db::mark_ready_in(&mut tx, *session).await.map(drop),
            Step::Stop(session, reason) => db::stop_in(&mut tx, *session, *reason).await.map(drop),
            Step::Delete(pod) => {
                sessions.delete(pod).await?;
                Ok(())
            }
        };
        match done {
            Ok(()) => tracing::info!(?step, "session"),
            Err(e) => tracing::warn!(?step, error = %e, "a session step failed"),
        }
    }
    tx.commit().await?;
    admit(pool, sessions, config).await
}

/// A transaction holding the controller's lock; `None` if another replica
/// holds it.
async fn locked(pool: &PgPool) -> sqlx::Result<Option<Transaction<'static, Postgres>>> {
    let mut tx = pool.begin().await?;
    Ok(db::try_controller_lock(&mut tx).await?.then_some(tx))
}

/// End every attempt whose end has come. False if another replica holds the
/// lock.
async fn end_due(pool: &PgPool) -> anyhow::Result<bool> {
    let Some(mut tx) = locked(pool).await? else {
        return Ok(false);
    };
    let now = now_ms();
    for c in db::open(&mut *tx).await? {
        match c.ending(now) {
            Ok(Some((end, by))) if end <= now => {
                let how = match by {
                    EndedBy::Close => EndedHow::Close,
                    EndedBy::Limit | EndedBy::Set => EndedHow::Time,
                };
                let details = serde_json::json!({ "how": how.to_string() }).to_string();
                let change = Change {
                    actor: None,
                    details: &details,
                };
                if db::end_in(&mut tx, c.attempt.id, how, None, change).await? {
                    tracing::info!(attempt = c.attempt.id, %how, "attempt ended");
                }
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(attempt = c.attempt.id, error = %e, "can't read its clock"),
        }
    }
    tx.commit().await?;
    Ok(true)
}

/// One thing to do to bring the cluster and the store in step.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Ready(i64),
    Stop(i64, StopReason),
    Delete(String),
}

/// What `open`'s live sessions and the namespace's `pods` call for at `now`.
fn reconcile(open: &[Context], pods: &[PodState], now: i64) -> Vec<Step> {
    let live: HashMap<i64, _> = open
        .iter()
        .filter_map(|c| c.session.as_ref())
        .map(|s| (s.id, s))
        .collect();
    let mut steps: Vec<Step> = pods
        .iter()
        .filter(|p| {
            live.get(&p.session)
                .is_none_or(|s| s.pod.as_deref() != Some(p.name.as_str()))
        })
        .map(|p| Step::Delete(p.name.clone()))
        .collect();
    for s in live.values() {
        let Some(name) = &s.pod else {
            continue; // still queued
        };
        let pod = pods.iter().find(|p| &p.name == name);
        let step = match pod {
            None => Some(Step::Stop(s.id, StopReason::Lost)),
            Some(p) if p.over => Some(Step::Stop(s.id, StopReason::Lost)),
            Some(p) if p.ready && s.ready_ms.is_none() => Some(Step::Ready(s.id)),
            Some(p) if !p.ready && s.ready_ms.is_none() => p
                .made_ms
                .is_some_and(|made| now - made > START_MS)
                .then_some(Step::Stop(s.id, StopReason::Failed)),
            Some(_) => s
                .heartbeat_ms
                .or(s.ready_ms)
                .is_some_and(|beat| now - beat > IDLE_MS)
                .then_some(Step::Stop(s.id, StopReason::Idle)),
        };
        steps.extend(step);
    }
    steps.sort_by_key(|s| format!("{s:?}"));
    steps
}

/// Admit queued starts while the quota has room, each under the lock (room
/// is read under it, so two replicas can't both see it).
async fn admit(
    pool: &PgPool,
    sessions: &impl Cluster,
    config: &SessionsConfig,
) -> anyhow::Result<()> {
    let mut api = None;
    for _ in 0..ADMIT_PER_TICK {
        let Some(mut claim) = locked(pool).await? else {
            return Ok(());
        };
        if !sessions.fits(&SessionSize::default()).await? {
            return Ok(());
        }
        let Some(next) = db::claim_next(&mut claim).await? else {
            return Ok(());
        };
        let Some(session) = next.context.session.clone() else {
            claim.commit().await?;
            continue;
        };
        if api.is_none() {
            api = Some(api_address(&config.api).await?);
        }
        let pod = match session_pod(&next, config, api.as_deref().unwrap_or_default()) {
            Ok(pod) => pod,
            Err(why) => {
                claim.commit().await?;
                fail(pool, session.id, &why).await;
                continue;
            }
        };
        if !sessions.fits(&pod.size).await? {
            drop(claim);
            return Ok(());
        }
        let token = new_token()?;
        match sessions.create(&pod, &config.volume_size, &token).await {
            Ok(()) => {
                db::admitted(&mut claim, session.id, &pod_name(session.id), &pod.volume).await?;
                db::set_token(&mut *claim, session.id, &hash_token(&token)).await?;
                claim.commit().await?;
                tracing::info!(session = session.id, host = %pod.host, "session admitted");
            }
            Err(e) if is_refusal(&e) && !exceeds_quota(&e) => {
                claim.commit().await?;
                fail(pool, session.id, &e.to_string()).await;
            }
            Err(e) => {
                drop(claim);
                tracing::warn!(session = session.id, error = %e, "couldn't make its pod; retrying");
                return Ok(());
            }
        }
    }
    Ok(())
}

/// The API refused a pod for the namespace's quota: it waits for room.
fn exceeds_quota(e: &KubeError) -> bool {
    matches!(e, KubeError::Api(s) if s.code == 403 && s.message.contains("exceeded quota"))
}

async fn fail(pool: &PgPool, session: i64, why: &str) {
    tracing::warn!(session, why, "a session can't start");
    if let Err(e) = db::stop(pool, session, StopReason::Failed).await {
        tracing::warn!(session, error = %e, "stopping it failed");
    }
}

/// A daemon's session-scoped token: 32 random bytes, as hex.
pub(crate) fn new_token() -> anyhow::Result<String> {
    let mut bytes = [0u8; 32];
    rustls::crypto::ring::default_provider()
        .secure_random
        .fill(&mut bytes)
        .map_err(|_| anyhow::anyhow!("no randomness for a session's token"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// What the store keeps of a token: its blake3 hash, as the api hashes the
/// token it's shown.
pub(crate) fn hash_token(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

/// The api's address for pods without DNS: `http://<ip>:<port>`.
pub(crate) async fn api_address(service: &str) -> anyhow::Result<String> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host(service).await?.collect();
    let addr = addrs
        .iter()
        .find(|a| a.is_ipv4())
        .or(addrs.first())
        .ok_or_else(|| anyhow::anyhow!("{service} resolves to nothing"))?;
    Ok(format!("http://{addr}"))
}

/// A session's pod, from what its start was admitted with.
fn session_pod(next: &Admitted, config: &SessionsConfig, api: &str) -> Result<SessionPod, String> {
    let c = &next.context;
    let session = c.session.as_ref().ok_or("no live session")?;
    let image = next
        .image
        .clone()
        .ok_or("its build has no session image (upload the assignment again)")?;
    let params: Vec<RuntimeParam> = next
        .runtime_params
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| format!("its build's runtime params: {e}"))?
        .unwrap_or_default();
    let course: PolicyEdits = serde_json::from_str(&c.policies.course)
        .map_err(|e| format!("the course's policy: {e}"))?;
    let own: Option<PolicyEdits> = c
        .policies
        .own
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| format!("the student's own policy: {e}"))?;
    let env = runtime::session_env(
        &params,
        &course.workspace.params,
        own.as_ref().map(|o| &o.workspace.params),
    );
    Ok(SessionPod {
        session: session.id,
        attempt: c.attempt.id,
        image,
        volume: next
            .volume
            .clone()
            .unwrap_or_else(|| volume_name(&c.attempt.uid)),
        host: format!("{}-{}.{}", c.slug, session.host, config.domain),
        env,
        size: size_of(c.policies.file.as_deref()),
        daemon_image: config.daemon_image.clone(),
        api: api.to_owned(),
        snapshot_exclude: next.snapshot_exclude.clone().unwrap_or_else(|| "[]".into()),
        submission_dir: next.submission_dir.clone(),
    })
}

/// The file's `policy.workspace.resources` (its requests and limits both),
/// else the namespace's defaults.
fn size_of(file: Option<&str>) -> SessionSize {
    let resources = file
        .and_then(|f| serde_json::from_str::<AssignmentPolicy>(f).ok())
        .and_then(|p| p.workspace)
        .and_then(|w| w.resources);
    let mut size = SessionSize::default();
    if let Some(r) = resources {
        if let Some(cpu) = r.cpu {
            size.cpu_request = cpu.to_string();
            size.cpu_limit = cpu.to_string();
        }
        if let Some(memory) = r.memory {
            size.memory_request = memory.to_string();
            size.memory_limit = memory.to_string();
        }
    }
    size
}

#[cfg(test)]
mod tests {
    use super::*;

    use pedagog_store::db::sessions::{AttemptRow, AttemptState, Policies, SessionRow};

    fn context(session: Option<SessionRow>) -> Context {
        Context {
            attempt: AttemptRow {
                id: 3,
                uid: "u0123456789abcde".into(),
                assignment_id: 1,
                user_id: 2,
                number: 1,
                build_id: Some(5),
                state: AttemptState::Running,
                ready_ms: None,
                added_minutes: 0,
                end_override_ms: None,
                paused_remaining_ms: None,
                pending_ms: None,
                ended_ms: None,
                ended_how: None,
                message: None,
            },
            session,
            course_id: "c".into(),
            slug: "ll".into(),
            policies: Policies {
                file: None,
                course: "{}".into(),
                own: None,
            },
        }
    }

    fn live(id: i64, pod: Option<&str>) -> SessionRow {
        SessionRow {
            id,
            attempt_id: 3,
            host: "a1b2".into(),
            pod: pod.map(str::to_owned),
            created_ms: 0,
            ready_ms: None,
            stopped_ms: None,
            stop_reason: None,
            heartbeat_ms: None,
            tab_nonce: None,
        }
    }

    fn pod(session: i64, ready: bool, over: bool) -> PodState {
        PodState {
            session,
            name: pod_name(session),
            ready,
            over,
            made_ms: Some(0),
        }
    }

    #[test]
    fn pods_follow_their_sessions() {
        let queued = context(Some(live(1, None)));
        let starting = context(Some(live(2, Some("ws-2"))));
        let mut ready = live(3, Some("ws-3"));
        ready.ready_ms = Some(10);
        let ready = context(Some(ready));
        let gone = context(Some(live(4, Some("ws-4"))));
        let steps = reconcile(
            &[queued, starting, ready, gone],
            &[
                pod(1, false, false), // a leftover of a rolled-back admission
                pod(2, true, false),
                pod(3, true, false),
                pod(9, true, false), // its session stopped
            ],
            1_000,
        );
        assert_eq!(
            steps,
            [
                Step::Delete("ws-1".into()),
                Step::Delete("ws-9".into()),
                Step::Ready(2),
                Step::Stop(4, StopReason::Lost),
            ]
        );
    }

    #[test]
    fn idle_and_stuck_workspaces_stop() {
        let mut beat = live(1, Some("ws-1"));
        beat.ready_ms = Some(0);
        beat.heartbeat_ms = Some(0);
        let mut silent = live(2, Some("ws-2"));
        silent.ready_ms = Some(0);
        let stuck = live(3, Some("ws-3"));
        let crashed = live(4, Some("ws-4"));
        // Never a tab either, but ready a minute later than the others.
        let mut later = live(5, Some("ws-5"));
        later.ready_ms = Some(60_000);
        let open = [beat, silent, stuck, crashed, later].map(|s| context(Some(s)));
        let pods = [
            pod(1, true, false),
            pod(2, true, false),
            pod(3, false, false),
            pod(4, false, true),
            pod(5, true, false),
        ];
        assert_eq!(
            reconcile(&open, &pods, IDLE_MS),
            [Step::Stop(4, StopReason::Lost)],
            "not yet"
        );
        assert_eq!(
            reconcile(&open, &pods, IDLE_MS + 1),
            [
                Step::Stop(1, StopReason::Idle),
                Step::Stop(2, StopReason::Idle),
                Step::Stop(3, StopReason::Failed),
                Step::Stop(4, StopReason::Lost),
            ],
            "a session that never heard a heartbeat is idle from its start"
        );
        assert_eq!(
            reconcile(&open, &pods, 60_000 + IDLE_MS + 1)
                .iter()
                .filter(|s| **s == Step::Stop(5, StopReason::Idle))
                .count(),
            1,
            "the limit counts from its own start (not yet at IDLE_MS + 1, above)"
        );
    }

    #[test]
    fn a_pod_is_told_its_params_and_the_api() {
        let mut c = context(Some(live(7, None)));
        c.policies.own = Some(r#"{"workspace": {"params": {"terminal": false}}}"#.into());
        c.policies.file = Some(r#"{"workspace": {"resources": {"memory": "2Gi"}}}"#.into());
        let next = Admitted {
            context: c,
            image: Some("reg/ll:1-session".into()),
            runtime_params: Some(
                r#"[{"name": "terminal", "type": "bool", "label": "Terminal", "default": true}]"#
                    .into(),
            ),
            volume: None,
            snapshot_exclude: Some(r#"["data/"]"#.into()),
            submission_dir: Some("src".into()),
        };
        let config = SessionsConfig {
            namespace: "pedagog-sessions".into(),
            domain: "ws.localhost".into(),
            api: "pedagog-api.pedagog-system.svc:8080".into(),
            volume_size: "1Gi".into(),
            daemon_image: "reg/pedagog/daemon:dev".into(),
        };
        let pod = session_pod(&next, &config, "http://10.96.0.9:8080").unwrap();
        assert_eq!(pod.host, "ll-a1b2.ws.localhost");
        assert_eq!(
            pod.volume, "ws-attempt-u0123456789abcde",
            "by uid: a reused attempt id doesn't get an old volume"
        );
        assert_eq!(pod.image, "reg/ll:1-session");
        assert!(
            pod.env
                .contains(&("PEDAGOG_PARAM_TERMINAL".into(), "false".into()))
        );
        assert_eq!(pod.api, "http://10.96.0.9:8080", "for its daemon");
        assert!(
            !pod.env.iter().any(|(name, _)| name == "PEDAGOG_API"),
            "not for code-server, where student code runs"
        );
        assert_eq!(pod.daemon_image, "reg/pedagog/daemon:dev");
        assert_eq!(
            pod.snapshot_exclude, r#"["data/"]"#,
            "for its daemon's copies"
        );
        assert_eq!(
            pod.submission_dir.as_deref(),
            Some("src"),
            "for its daemon's submits"
        );
        assert_eq!(
            (
                pod.size.memory_request.as_str(),
                pod.size.cpu_request.as_str()
            ),
            ("2Gi", "250m")
        );
        let no_image = Admitted {
            image: None,
            ..next
        };
        assert!(session_pod(&no_image, &config, "x").is_err());
    }

    #[test]
    fn each_token_is_new_and_kept_only_as_its_hash() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_ne!(a, b);
        assert_eq!(a.len(), 64);
        assert_eq!(hash_token(&a), hash_token(&a));
        assert_ne!(hash_token(&a), a);
    }

    /// A namespace with room for every pod, which become ready when told.
    #[derive(Default)]
    struct Fake {
        pods: std::sync::Mutex<Vec<PodState>>,
    }

    impl Fake {
        fn names(&self) -> Vec<String> {
            let pods = self.pods.lock().unwrap();
            pods.iter().map(|p| p.name.clone()).collect()
        }

        fn ready(&self) {
            for p in self.pods.lock().unwrap().iter_mut() {
                p.ready = true;
            }
        }
    }

    impl Cluster for Fake {
        async fn pods(&self) -> Result<Vec<PodState>, KubeError> {
            Ok(self.pods.lock().unwrap().clone())
        }

        async fn delete(&self, pod: &str) -> Result<(), KubeError> {
            self.pods.lock().unwrap().retain(|p| p.name != pod);
            Ok(())
        }

        async fn fits(&self, _: &SessionSize) -> Result<bool, KubeError> {
            Ok(true)
        }

        async fn create(&self, p: &SessionPod, _: &str, _: &str) -> Result<(), KubeError> {
            let made = PodState {
                made_ms: Some(now_ms()),
                ..pod(p.session, false, false)
            };
            self.pods.lock().unwrap().push(made);
            Ok(())
        }
    }

    /// Alice's queued start at a workspace assignment; returns (attempt, session).
    async fn queued(pool: &PgPool) -> anyhow::Result<(i64, i64)> {
        use pedagog_store::db::{accounts, assignments as builds};
        use pedagog_store::{BuildSettings, Isolation, PlatformKind, ValidationStatus};

        sqlx::query("INSERT INTO courses (id, name) VALUES ('c', 'C')")
            .execute(pool)
            .await?;
        let a = builds::upsert_assignment(pool, "c", "ws", "Workspace").await?;
        let up = builds::record_upload(pool, a.id, "tree", "k", 1).await?;
        let settings = BuildSettings {
            platform: PlatformKind::Workspace,
            isolation: Isolation::Isolated,
            egress: r#"{"mode":"deny"}"#.into(),
            submission: "{}".into(),
        };
        let build = builds::start_build(
            pool,
            &builds::NewBuild {
                assignment_id: a.id,
                upload_id: up.id,
                image_hash: "img",
                image_ref: "reg/ws:1",
                session_image_ref: Some("reg/ws:1-session"),
                settings: &settings,
                policy: "{}",
                runtime_params: "[]",
                uploaded_by: None,
                rebuild_of: None,
            },
        )
        .await?;
        builds::finish_build(pool, build, true, None).await?;
        builds::finish_validation(pool, build, ValidationStatus::Skipped, None, &[]).await?;
        let alice = accounts::upsert_user(pool, "alice@ufl.edu", "").await?.id;
        let start = db::Start {
            assignment_id: a.id,
            user_id: alice,
            build_id: build,
            host: "aaaa",
            attempts: pedagog_core::recipe::limits::Limit::Unlimited,
        };
        let session = db::start(pool, &start)
            .await?
            .map_err(|r| anyhow::anyhow!("{r:?}"))?
            .session()
            .expect("queued");
        let attempt = db::session(pool, session).await?.expect("it").attempt.id;
        Ok((attempt, session))
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_tick_needs_only_one_pooled_connection(pool: PgPool) -> anyhow::Result<()> {
        let real = sqlx::postgres::PgPoolOptions::new()
            .max_connections(pedagog_store::db::MAX_CONNECTIONS)
            .acquire_timeout(Duration::from_secs(2))
            .connect_with((*pool.connect_options()).clone())
            .await?;
        let (attempt, session) = queued(&real).await?;
        let config = SessionsConfig {
            namespace: "pedagog-sessions".into(),
            domain: "ws.localhost".into(),
            api: "127.0.0.1:8080".into(),
            volume_size: "1Gi".into(),
            daemon_image: "reg/pedagog/daemon:dev".into(),
        };
        let cluster = Fake::default();
        // The rest of the pool is busy (requests, other controllers' ticks).
        let mut busy = Vec::new();
        for _ in 1..pedagog_store::db::MAX_CONNECTIONS {
            busy.push(real.acquire().await?);
        }
        let s = async |id| db::session(&real, id).await.map(|c| c.expect("it"));

        let mut other = sqlx::Connection::begin(&mut *busy[0]).await?;
        assert!(db::try_controller_lock(&mut other).await?);
        tick(&real, &cluster, &config).await?;
        assert!(cluster.names().is_empty(), "another replica has the lock");
        other.rollback().await?;

        tick(&real, &cluster, &config).await?;
        assert_eq!(cluster.names(), [pod_name(session)], "admitted");
        let admitted = s(session).await?.session.expect("live");
        assert_eq!(admitted.pod, Some(pod_name(session)));

        cluster.ready();
        tick(&real, &cluster, &config).await?;
        assert!(s(session).await?.session.expect("live").ready_ms.is_some());

        db::set_end(&real, attempt, now_ms() - 1, Change::default()).await?;
        tick(&real, &cluster, &config).await?;
        let ended = s(session).await?;
        assert_eq!(ended.attempt.state, db::AttemptState::Ended);
        assert_eq!(
            ended.session.expect("its last").stop_reason,
            Some(StopReason::Ended)
        );
        assert_eq!(
            cluster.names(),
            [pod_name(session)],
            "held for its final copy"
        );

        sqlx::query("UPDATE attempts SET final_manifest = 'm' WHERE id = $1")
            .bind(attempt)
            .execute(&real)
            .await?;
        tick(&real, &cluster, &config).await?;
        assert!(cluster.names().is_empty(), "its pod is deleted");
        drop(busy);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_idle_stop_holds_the_pod_for_a_last_checkpoint(pool: PgPool) -> anyhow::Result<()> {
        let (attempt, session) = queued(&pool).await?;
        let config = SessionsConfig {
            namespace: "pedagog-sessions".into(),
            domain: "ws.localhost".into(),
            api: "127.0.0.1:8080".into(),
            volume_size: "1Gi".into(),
            daemon_image: "reg/pedagog/daemon:dev".into(),
        };
        let cluster = Fake::default();
        tick(&pool, &cluster, &config).await?;
        cluster.ready();
        tick(&pool, &cluster, &config).await?;
        db::stop(&pool, session, StopReason::Idle).await?;
        tick(&pool, &cluster, &config).await?;
        assert_eq!(
            cluster.names(),
            [pod_name(session)],
            "held for its last checkpoint"
        );
        let copy = pedagog_store::db::snapshots::NewSnapshot {
            attempt,
            kind: "checkpoint",
            manifest: "m/last",
            files: 1,
            bytes: 1,
            submission: None,
        };
        pedagog_store::db::snapshots::record(&pool, &copy).await?;
        tick(&pool, &cluster, &config).await?;
        assert!(cluster.names().is_empty(), "it came: the pod is deleted");
        Ok(())
    }

    #[tokio::test]
    async fn the_api_is_resolved_to_an_address() {
        assert_eq!(
            api_address("127.0.0.1:8080").await.unwrap(),
            "http://127.0.0.1:8080"
        );
    }
}
