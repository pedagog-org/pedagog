//! The session daemon: Pedagog's own process in each session pod, in its own
//! container and as its own user, beside code-server (where student code
//! runs). It alone holds the session's token. It:
//! - follows its session on the api (a stream of server-sent events),
//!   mirroring the server's clock, staff's changes and notices, and
//!   reconnecting with backoff ([`stream`]);
//! - polls code-server's `/healthz` and reports when it last had a tab as
//!   the session's heartbeat ([`workspace`]);
//! - serves the `pedagog` command and the extension on localhost ([`local`]);
//! - copies the workspace (read-only to it): checkpoints, the final copy,
//!   the student's copies into `~/history`, and restores ([`keeper`]);
//! - while terminals are recorded, keeps the terminal record: each
//!   terminal's commands and output, streamed by `pedagog shell`
//!   ([`record`]), and the programs run outside a terminal, sampled from the
//!   process list ([`procs`]).
//!
//! The pod's other steps run it too: `install DIR` copies the `pedagog`
//! command into `DIR/bin` ([`install`]); `refill DIR` refills a lost volume
//! from the checkpoint, and `final DIR` takes an ended attempt's final copy
//! when its daemon couldn't ([`keeper`]).
//!
//! Settings (the controller sets them): `PEDAGOG_API`, the api's address
//! (session pods have no DNS); `PEDAGOG_TOKEN_FILE`, the mounted token;
//! `PEDAGOG_WORKSPACE`, code-server's address; `PEDAGOG_WORKSPACE_DIR` and
//! `PEDAGOG_HISTORY_DIR`, the workspace's files and `~/history`;
//! `PEDAGOG_SNAPSHOT_EXCLUDE`, the assignment's `snapshot.exclude` (JSON);
//! `PEDAGOG_PARAM_RECORD_TERMINALS`, the session's `record_terminals`
//! runtime param (`true` records; absent, as on a platform without it, or
//! `false`, doesn't).
//! `PEDAGOG_SUBMISSION_DIR`, what a submit takes (relative to the workspace).

mod copies;
mod history;
mod install;
mod keeper;
mod local;
mod mirror;
mod procs;
mod record;
mod relay;
mod stream;
mod walk;
mod workspace;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mirror::Mirror;

/// What the daemon is told.
#[derive(Clone, Debug)]
pub struct Config {
    /// The api's address, `http://<ip>:<port>`.
    pub api: String,
    pub token_file: PathBuf,
    /// code-server's address, `http://127.0.0.1:<port>`.
    pub workspace: String,
    /// Where the localhost API listens.
    pub listen: String,
    /// The first wait before reconnecting (it doubles, to a minute at most).
    pub retry: Duration,
    /// How often code-server's `/healthz` is polled.
    pub poll: Duration,
    /// The workspace's files, and `~/history`.
    pub workspace_dir: PathBuf,
    pub history_dir: PathBuf,
    /// `snapshot.exclude` as stored (a JSON list).
    pub exclude: Option<String>,
    /// What a submit takes, relative to the workspace (`.`: all of it).
    pub submission_dir: String,
    /// How often the workspace is checkpointed, if it changed.
    pub checkpoint_every: Duration,
    /// Keep a terminal record (`record_terminals`).
    pub record_terminals: bool,
}

impl Config {
    fn from_env() -> Result<Self, String> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Ok(Config {
            api: var("PEDAGOG_API")
                .ok_or("PEDAGOG_API must be the api's address")?
                .trim_end_matches('/')
                .to_owned(),
            token_file: var("PEDAGOG_TOKEN_FILE")
                .unwrap_or_else(|| "/var/run/pedagog/token".into())
                .into(),
            workspace: var("PEDAGOG_WORKSPACE")
                .unwrap_or_else(|| "http://127.0.0.1:8080".into())
                .trim_end_matches('/')
                .to_owned(),
            listen: var("PEDAGOG_DAEMON_ADDR")
                .unwrap_or_else(|| pedagog_core::api::local::ADDR.into()),
            retry: Duration::from_secs(1),
            poll: Duration::from_secs(15),
            workspace_dir: var("PEDAGOG_WORKSPACE_DIR")
                .unwrap_or_else(|| "/home/student/workspace".into())
                .into(),
            history_dir: var("PEDAGOG_HISTORY_DIR")
                .unwrap_or_else(|| "/home/student/history".into())
                .into(),
            exclude: var("PEDAGOG_SNAPSHOT_EXCLUDE"),
            submission_dir: var("PEDAGOG_SUBMISSION_DIR").unwrap_or_else(|| ".".into()),
            checkpoint_every: CHECKPOINT_EVERY,
            record_terminals: var("PEDAGOG_PARAM_RECORD_TERMINALS").as_deref() == Some("true"),
        })
    }

    /// The folder a submit takes its files from.
    pub fn submission_root(&self) -> PathBuf {
        match self.submission_dir.trim_matches('/') {
            "" | "." => self.workspace_dir.clone(),
            dir => self.workspace_dir.join(dir),
        }
    }
}

/// Checkpoints, if the workspace changed.
const CHECKPOINT_EVERY: Duration = Duration::from_secs(120);

/// The session as the daemon knows it, shared by its tasks.
pub type Shared = Arc<Mutex<Mirror>>;

fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let done = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["install", dir] => install::install(dir),
        ["refill", dir] => keeper::refill(dir),
        ["final", dir] => keeper::final_copy(dir),
        [] => serve(),
        _ => Err("usage: pedagog-daemon [install DIR | refill DIR | final DIR]".into()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            tracing::error!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn serve() -> Result<(), String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let config = Config::from_env()?;
    let shared = Shared::default();
    let recorder = config
        .record_terminals
        .then(record::SharedRecorder::default);
    // Its blocking client is made off the async threads.
    let mut kept = keeper::Files::new(
        copies::Api::new(&config.api, &config.token_file)?,
        walk::Walker::new(
            &config.workspace_dir,
            pedagog_core::snapshot::Rules::from_json(config.exclude.as_deref())?,
        ),
        walk::Walker::new(
            config.submission_root(),
            pedagog_core::snapshot::Rules::default(),
        ),
        history::History::new(&config.history_dir, history::BUDGET),
    );
    if let Some(r) = &recorder {
        kept = kept.with_record(r.clone());
        let (s, r) = (shared.clone(), r.clone());
        std::thread::Builder::new()
            .name("processes".into())
            .spawn(move || procs::watch(std::path::Path::new("/proc"), s, r))
            .map_err(|e| format!("starting the process list: {e}"))?;
    }
    let files: keeper::SharedFiles = Arc::new(Mutex::new(kept));
    let (f, s, every) = (files.clone(), shared.clone(), config.checkpoint_every);
    std::thread::Builder::new()
        .name("copies".into())
        .spawn(move || keeper::keep(f, s, every))
        .map_err(|e| format!("starting the copies: {e}"))?;
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| format!("starting: {e}"))?
        .block_on(run(config, shared, Some(files), recorder))
}

async fn run(
    config: Config,
    shared: Shared,
    files: Option<keeper::SharedFiles>,
    recorder: Option<record::SharedRecorder>,
) -> Result<(), String> {
    let listener = tokio::net::TcpListener::bind(&config.listen)
        .await
        .map_err(|e| format!("listening on {}: {e}", config.listen))?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| format!("an HTTP client: {e}"))?;
    tracing::info!(api = %config.api, listen = %config.listen, "following the session");
    tokio::spawn(stream::follow(
        config.clone(),
        shared.clone(),
        client.clone(),
    ));
    tokio::spawn(workspace::watch(
        config.clone(),
        shared.clone(),
        client.clone(),
    ));
    let relay = relay::Relay::new(&config.api, &config.token_file, client);
    let app = local::router(shared, files, recorder, Some(relay));
    tokio::select! {
        served = axum::serve(listener, app) => served.map_err(|e| format!("serving: {e}")),
        () = terminated() => Ok(()),
    }
}

/// SIGTERM (the pod's stopping) or Ctrl-C. As its container's first
/// process, the daemon must stop on its own.
async fn terminated() {
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => drop(s.recv().await),
            Err(_) => std::future::pending().await,
        }
    };
    tokio::select! {
        () = term => {}
        _ = tokio::signal::ctrl_c() => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::{get, post};

    /// What the stand-in api was asked: stream requests, and heartbeats
    /// (their token and body).
    #[derive(Default)]
    struct Asked {
        streams: usize,
        beats: Vec<(String, String)>,
    }

    type Seen = Arc<Mutex<Asked>>;

    fn state_event(ends_at: &str) -> String {
        let session = serde_json::json!({
            "id": 7, "attempt": 1, "state": "running", "session": "ready",
            "queue_position": null, "ends_at": ends_at, "host": "ll-a1b2.ws.localhost",
            "stop_reason": null, "ended_how": null, "message": null,
        });
        format!(
            "event: state\ndata: {}\n\n",
            serde_json::json!({"now": "2026-12-20T10:00:00Z", "session": session})
        )
    }

    /// The api: refuses the first stream (its token isn't recorded yet),
    /// then sends the session and closes, then the session with 5 more
    /// minutes.
    async fn stream(State(seen): State<Seen>, headers: HeaderMap) -> Response {
        let n = {
            let mut asked = seen.lock().unwrap();
            asked.streams += 1;
            asked.streams
        };
        assert_eq!(headers["authorization"], "Bearer s3cret");
        match n {
            1 => StatusCode::UNAUTHORIZED.into_response(),
            2 => state_event("2026-12-20T11:00:00Z").into_response(),
            _ => state_event("2026-12-20T11:05:00Z").into_response(),
        }
    }

    async fn beat(State(seen): State<Seen>, headers: HeaderMap, body: String) -> StatusCode {
        let token = headers["authorization"].to_str().unwrap().to_owned();
        seen.lock().unwrap().beats.push((token, body));
        StatusCode::NO_CONTENT
    }

    async fn serve(app: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    #[tokio::test]
    async fn the_daemon_mirrors_the_session_and_reports_tabs() {
        let seen = Seen::default();
        let api = serve(
            axum::Router::new()
                .route("/api/session/stream", get(stream))
                .route("/api/session/heartbeat", post(beat))
                .with_state(seen.clone()),
        )
        .await;
        // code-server, last with a tab at 2026-12-20T10:00:00Z.
        let workspace = serve(axum::Router::new().route(
            "/healthz",
            get(|| async { r#"{"status":"alive","lastHeartbeat":1797760800000}"# }),
        ))
        .await;
        let dir = std::env::temp_dir().join(format!("pedagog-daemon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("token"), "s3cret\n").unwrap();
        let config = Config {
            api,
            token_file: dir.join("token"),
            workspace,
            listen: "127.0.0.1:0".into(),
            retry: Duration::from_millis(10),
            poll: Duration::from_millis(50),
            workspace_dir: dir.join("ws"),
            history_dir: dir.join("history"),
            exclude: None,
            submission_dir: ".".into(),
            checkpoint_every: Duration::from_secs(60),
            record_terminals: false,
        };
        let shared = Shared::default();
        let client = reqwest::Client::new();
        tokio::spawn(stream::follow(
            config.clone(),
            shared.clone(),
            client.clone(),
        ));
        tokio::spawn(workspace::watch(
            config.clone(),
            shared.clone(),
            client.clone(),
        ));
        let local = serve(local::router(shared, None, None, None)).await;

        let mut last = serde_json::Value::Null;
        for _ in 0..200 {
            let r = client
                .get(format!("{local}/v1/state"))
                .send()
                .await
                .unwrap();
            last = serde_json::from_str(&r.text().await.unwrap()).unwrap();
            if last["clock"]["ends_at"] == "2026-12-20T11:05:00Z" && last["workspace_up"] == true {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(last["clock"]["ends_at"], "2026-12-20T11:05:00Z", "{last}");
        assert_eq!(last["session"]["id"], 7);
        assert_eq!(last["workspace_up"], true);
        let clock: serde_json::Value = serde_json::from_str(
            &client
                .get(format!("{local}/v1/clock"))
                .send()
                .await
                .unwrap()
                .text()
                .await
                .unwrap(),
        )
        .unwrap();
        assert!(clock["left_ms"].as_i64().is_some(), "{clock}");
        let health = client.get(format!("{local}/health")).send().await.unwrap();
        assert_eq!(health.status(), 200);
        let missing = client
            .get(format!("{local}/v1/token"))
            .send()
            .await
            .unwrap();
        assert_eq!(missing.status(), 404, "the token is never served");

        let asked = seen.lock().unwrap();
        assert!(
            asked.streams >= 3,
            "reconnected after a refusal and a close"
        );
        assert_eq!(
            asked.beats,
            [(
                "Bearer s3cret".to_owned(),
                r#"{"last_tab":"2026-12-20T10:00:00Z"}"#.to_owned()
            )],
            "the tab, once: it hasn't moved since"
        );
        drop(asked);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
