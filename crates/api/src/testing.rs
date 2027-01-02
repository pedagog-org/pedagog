//! Test harness: a real api on a free port, mail kept in memory.

use std::sync::{Arc, Mutex};

use sqlx::PgPool;

use crate::auth::Authenticator;
use crate::config::{AuthLimits, Config, Smtp, TlsMode};
use crate::mail::{Mail, Mailer};
use crate::state::AppState;

/// The image the stand-in jobs says the recipes name for `open-vsx`.
pub const RECIPES_IMAGE: &str = "ghcr.io/pedagog-org/registry-open-vsx:0.2.0@sha256:bb";

/// What the stand-in jobs was asked: `(path and query, body length)`.
pub type JobsSeen = Arc<Mutex<Vec<(String, usize)>>>;

/// A stand-in for jobs' upload endpoint: records the request and answers as
/// jobs would.
async fn stub_jobs() -> (String, JobsSeen) {
    use axum::extract::{Path, RawQuery};
    let seen: JobsSeen = Arc::default();
    let recorded = seen.clone();
    let submissions = seen.clone();
    let app = axum::Router::new()
        .route(
            "/internal/courses/{course}/assignments",
            axum::routing::post(
                move |Path(course): Path<String>,
                      RawQuery(q): RawQuery,
                      headers: axum::http::HeaderMap,
                      body: axum::body::Bytes| {
                    let recorded = recorded.clone();
                    async move {
                        let path = format!("/internal/courses/{course}/assignments");
                        let full = q.map(|q| format!("{path}?{q}")).unwrap_or(path);
                        let content_type = headers
                            .get("content-type")
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("");
                        recorded
                            .lock()
                            .unwrap()
                            .push((format!("{full} {content_type}"), body.len()));
                        (
                            axum::http::StatusCode::CREATED,
                            axum::Json(serde_json::json!({
                                "course": course, "assignment": "linked-list", "upload_id": 1,
                                "tree_hash": "t", "size_bytes": 3, "policy": {},
                                "build": {"status": "dispatched", "build_id": 1}, "warnings": []
                            })),
                        )
                    }
                },
            ),
        )
        .route(
            "/internal/courses/{course}/assignments/{slug}/builds/{build}/current",
            axum::routing::post({
                let recorded = seen.clone();
                move |Path((course, slug, build)): Path<(String, String, i64)>,
                      RawQuery(q): RawQuery| {
                    let recorded = recorded.clone();
                    async move {
                        let path = format!(
                            "/internal/courses/{course}/assignments/{slug}/builds/{build}/current"
                        );
                        let full = q.map(|q| format!("{path}?{q}")).unwrap_or(path);
                        recorded.lock().unwrap().push((full, 0));
                        axum::Json(pedagog_core::api::MadeCurrent::Current {
                            cancelled: None,
                            outdated: None,
                        })
                    }
                }
            }),
        )
        .route(
            "/internal/builds/{build}/log/{phase}",
            axum::routing::get(
                |Path((build, phase)): Path<(i64, String)>, RawQuery(q): RawQuery| async move {
                    use axum::response::IntoResponse;
                    use futures::StreamExt;
                    if q.as_deref() != Some("follow") {
                        return format!("{phase} log of {build} ({})\n", q.unwrap_or_default())
                            .into_response();
                    }
                    // A phase writing one line, then ending.
                    let events = futures::stream::iter([
                        format!("event: lines\ndata: {{\"lines\":[\"{phase} of {build}\"]}}\n\n"),
                        "event: end\ndata: {\"running\":true}\n\n".to_owned(),
                    ])
                    .then(|e| async move {
                        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                        Ok::<_, std::io::Error>(e)
                    });
                    (
                        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
                        axum::body::Body::from_stream(events),
                    )
                        .into_response()
                },
            ),
        )
        .route(
            "/internal/courses/{course}/assignments/{slug}/submissions",
            axum::routing::post(
                move |Path((course, slug)): Path<(String, String)>,
                      RawQuery(q): RawQuery,
                      body: axum::body::Bytes| {
                    let recorded = submissions.clone();
                    async move {
                        let path =
                            format!("/internal/courses/{course}/assignments/{slug}/submissions");
                        let full = q.map(|q| format!("{path}?{q}")).unwrap_or(path);
                        recorded.lock().unwrap().push((full, body.len()));
                        (
                            axum::http::StatusCode::CREATED,
                            axum::Json(pedagog_core::api::Submitted {
                                submission_id: 1,
                                run_id: 1,
                                build_id: 1,
                                tree_hash: "t".into(),
                                queue_position: Some(1),
                                receipt: pedagog_core::api::Receipt {
                                    files: vec!["a.py".into()],
                                    size_bytes: 3,
                                    ..Default::default()
                                },
                            }),
                        )
                    }
                },
            ),
        )
        .route(
            "/internal/attempts/{attempt}/submissions",
            // Records the archive's entries ("path", "path*" for executables)
            // and answers as submission 1.
            axum::routing::post({
                let recorded = seen.clone();
                move |Path(attempt): Path<i64>, RawQuery(q): RawQuery, body: axum::body::Bytes| {
                    let recorded = recorded.clone();
                    async move {
                        use std::io::Read;
                        let mut archive =
                            tar::Archive::new(flate2::read::GzDecoder::new(body.as_ref()));
                        let mut files = Vec::new();
                        let mut entries = Vec::new();
                        for e in archive.entries().unwrap() {
                            let mut e = e.unwrap();
                            let path = e.path().unwrap().display().to_string();
                            let x = if e.header().mode().unwrap() & 0o111 != 0 {
                                "*"
                            } else {
                                ""
                            };
                            let mut text = String::new();
                            e.read_to_string(&mut text).unwrap();
                            entries.push(format!("{path}{x}={text}"));
                            files.push(path);
                        }
                        let path = format!("/internal/attempts/{attempt}/submissions");
                        let full = q.map(|q| format!("{path}?{q}")).unwrap_or(path);
                        recorded
                            .lock()
                            .unwrap()
                            .push((format!("{full} {}", entries.join(",")), body.len()));
                        (
                            axum::http::StatusCode::CREATED,
                            axum::Json(pedagog_core::api::Submitted {
                                submission_id: 1,
                                run_id: 1,
                                build_id: 1,
                                tree_hash: "t".into(),
                                queue_position: Some(1),
                                receipt: pedagog_core::api::Receipt {
                                    files,
                                    ..Default::default()
                                },
                            }),
                        )
                    }
                }
            }),
        )
        .route(
            "/internal/submissions/{id}/archive",
            axum::routing::get(|RawQuery(q): RawQuery| async move {
                format!("zip {}", q.unwrap_or_default()).into_bytes()
            }),
        )
        .route(
            "/internal/archives",
            // What it was asked for, as the zip's bytes.
            axum::routing::post(|body: String| async move { body.into_bytes() }),
        )
        .route(
            "/internal/registries",
            axum::routing::get(|| async {
                axum::Json(vec![pedagog_core::api::registries::RecipeRegistry {
                    id: "open-vsx".into(),
                    image: Some(RECIPES_IMAGE.into()),
                    network: vec!["open-vsx.org".into()],
                }])
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, seen)
}

/// The stand-in interfaces' calls: `(registry, operation, request)`.
pub type RegistriesSeen = Arc<Mutex<Vec<(String, String, serde_json::Value)>>>;

/// Stand-ins for registries' interfaces, at `<url>/<id>/v1/<operation>`:
/// each answers as a registry would, and `gone`'s fails as a crashed one.
async fn stub_registries() -> (String, RegistriesSeen) {
    use axum::extract::Path;
    use axum::http::StatusCode;
    use serde_json::json;
    let seen: RegistriesSeen = Arc::default();
    let recorded = seen.clone();
    let app = axum::Router::new().route(
        "/{registry}/v1/{operation}",
        axum::routing::post(
            move |Path((registry, operation)): Path<(String, String)>,
                  axum::Json(request): axum::Json<serde_json::Value>| {
                let recorded = recorded.clone();
                async move {
                    let answer = match operation.as_str() {
                        _ if registry == "gone" => {
                            return (StatusCode::INTERNAL_SERVER_ERROR, "it panicked".to_owned());
                        }
                        "versions" if request["id"] == "nobody.nothing" => {
                            json!({"error": {"kind": "not-found", "what": "nobody.nothing"}})
                        }
                        "versions" => json!({"ok": {"versions": [{"version": "2025.6.0"}]}}),
                        "lock" => json!({"ok": {
                            "locked": [{
                                "id": request["wanted"][0]["id"],
                                "version": request["wanted"][0]["version"],
                                "requested": true,
                                "files": {},
                            }],
                            "notes": [{
                                "id": request["wanted"][0]["id"],
                                "text": "the stand-in left something out",
                            }],
                        }}),
                        _ => json!({"ok": {"signals": []}}),
                    };
                    recorded
                        .lock()
                        .unwrap()
                        .push((registry, operation, request));
                    let mut answer = answer;
                    answer["contract"] = json!(1);
                    (StatusCode::OK, answer.to_string())
                }
            },
        ),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await });
    (url, seen)
}

/// [`serve`], with registries' interfaces at stand-ins, and their calls.
pub async fn serve_registries(pool: PgPool) -> (String, Arc<Mutex<Vec<Mail>>>, RegistriesSeen) {
    let (registries, seen) = stub_registries().await;
    let (url, outbox, _) =
        serve_configured(pool, |c| c.registry_url = format!("{registries}/{{id}}")).await;
    (url, outbox, seen)
}

/// A running api on a free port, with mail kept in memory.
pub async fn serve(pool: PgPool) -> (String, Arc<Mutex<Vec<Mail>>>) {
    let (url, outbox, _) = serve_full(pool).await;
    (url, outbox)
}

/// [`serve`], plus what the stand-in jobs was asked.
pub async fn serve_full(pool: PgPool) -> (String, Arc<Mutex<Vec<Mail>>>, JobsSeen) {
    serve_configured(pool, |_| {}).await
}

/// [`serve`] in testing mode (`PEDAGOG_DEV_SIGN_IN`).
pub async fn serve_dev(pool: PgPool) -> String {
    serve_configured(pool, |c| c.dev_sign_in = true).await.0
}

/// [`serve`], with workspace sessions on at `*.ws.localhost:18443` (or off),
/// and the internal service too: (the api's url, the internal service's,
/// the outbox).
pub async fn serve_sessions(pool: PgPool, on: bool) -> (String, String, Arc<Mutex<Vec<Mail>>>) {
    let sessions = on.then(|| crate::config::SessionHosts {
        domain: "ws.localhost".into(),
        port: Some(18443),
    });
    let (url, outbox, _, internal) = serve_internal(pool, |c| c.sessions = sessions).await;
    (url, internal, outbox)
}

async fn serve_configured(
    pool: PgPool,
    tweak: impl FnOnce(&mut Config),
) -> (String, Arc<Mutex<Vec<Mail>>>, JobsSeen) {
    let (url, outbox, seen, _) = serve_internal(pool, tweak).await;
    (url, outbox, seen)
}

/// [`serve_sessions`] with sessions on, and what the stand-in jobs was asked.
pub async fn serve_sessions_jobs(pool: PgPool) -> (String, Arc<Mutex<Vec<Mail>>>, JobsSeen) {
    let sessions = Some(crate::config::SessionHosts {
        domain: "ws.localhost".into(),
        port: Some(18443),
    });
    let (url, outbox, seen, _) = serve_internal(pool, |c| c.sessions = sessions).await;
    (url, outbox, seen)
}

/// [`serve_configured`], and the internal service: its url last.
async fn serve_internal(
    pool: PgPool,
    tweak: impl FnOnce(&mut Config),
) -> (String, Arc<Mutex<Vec<Mail>>>, JobsSeen, String) {
    let (jobs_url, seen) = stub_jobs().await;
    let (mailer, outbox) = Mailer::memory();
    let mut config = config(jobs_url);
    tweak(&mut config);
    // Its own pool on the test's database: sqlx draws every test's pool from
    // one shared set of 20 connections, and a connection the server still
    // holds when a test ends isn't handed back, which starved later tests.
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(5)
        .idle_timeout(std::time::Duration::from_secs(1))
        .connect_with((*pool.connect_options()).clone())
        .await
        .expect("connecting the test server's pool");
    let state = AppState {
        pool,
        config: Arc::new(config),
        mailer,
        auth: Authenticator::EmailCode,
        jobs: reqwest::Client::new(),
        events: crate::events::Hub::new(),
        client_errors: Default::default(),
        objects: Some(pedagog_store::objects::Objects::in_memory()),
        manifests: Default::default(),
        blob_uploads: Arc::new(tokio::sync::Semaphore::new(crate::state::BLOB_UPLOADS)),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/api", listener.local_addr().unwrap());
    let inside = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let internal = format!("http://{}", inside.local_addr().unwrap());
    // Sessions' tests follow live updates (the daemon's stream).
    if state.config.sessions.is_some() {
        tokio::spawn(crate::events::listen(
            state.pool.clone(),
            state.events.clone(),
        ));
    }
    let internal_router = crate::http::internal_router(state.clone());
    tokio::spawn(async move { axum::serve(inside, internal_router).await });
    tokio::spawn(async move { axum::serve(listener, crate::http::router(state).unwrap()).await });
    (url, outbox, seen, internal)
}

pub async fn post(url: &str, body: serde_json::Value, token: Option<&str>) -> reqwest::Response {
    let client = reqwest::Client::new();
    let mut req = client
        .post(url)
        .header("content-type", "application/json")
        .body(body.to_string());
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    req.send().await.unwrap()
}

pub fn code_in(outbox: &Arc<Mutex<Vec<Mail>>>) -> String {
    let mail = outbox.lock().unwrap().last().cloned().unwrap();
    mail.subject.rsplit(' ').next().unwrap().to_owned()
}

pub async fn get(url: &str, token: &str) -> reqwest::Response {
    reqwest::Client::new()
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
}

/// Log `email` in (it must be a user) and return a CLI token.
pub async fn login(url: &str, outbox: &Arc<Mutex<Vec<Mail>>>, email: &str) -> String {
    post(
        &format!("{url}/auth/start"),
        serde_json::json!({ "email": email }),
        None,
    )
    .await;
    let code = code_in(outbox);
    let reply = post(
        &format!("{url}/auth/finish"),
        serde_json::json!({ "email": email, "code": code, "client": "cli" }),
        None,
    )
    .await;
    let body: serde_json::Value = serde_json::from_str(&reply.text().await.unwrap()).unwrap();
    body["token"].as_str().unwrap().to_owned()
}

pub async fn put_json(url: &str, body: serde_json::Value, token: &str) -> reqwest::Response {
    reqwest::Client::new()
        .put(url)
        .bearer_auth(token)
        .header("content-type", "application/json")
        .body(body.to_string())
        .send()
        .await
        .unwrap()
}

pub async fn delete(url: &str, token: &str) -> reqwest::Response {
    reqwest::Client::new()
        .delete(url)
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
}

pub async fn post_csv(url: &str, token: &str, csv: &str) -> reqwest::Response {
    reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .header("content-type", "text/csv")
        .body(csv.to_owned())
        .send()
        .await
        .unwrap()
}

pub async fn json(r: reqwest::Response) -> serde_json::Value {
    serde_json::from_str(&r.text().await.unwrap()).unwrap()
}

/// An app state over `pool` and its outbox, for calling handlers' helpers
/// directly.
pub fn state(pool: PgPool) -> (AppState, Arc<Mutex<Vec<Mail>>>) {
    let (mailer, outbox) = Mailer::memory();
    let state = AppState {
        pool,
        config: Arc::new(config(String::new())),
        mailer,
        auth: Authenticator::EmailCode,
        jobs: reqwest::Client::new(),
        events: crate::events::Hub::new(),
        client_errors: Default::default(),
        objects: Some(pedagog_store::objects::Objects::in_memory()),
        manifests: Default::default(),
        blob_uploads: Arc::new(tokio::sync::Semaphore::new(crate::state::BLOB_UPLOADS)),
    };
    (state, outbox)
}

fn config(jobs_url: String) -> Config {
    Config {
        database_url: String::new(),
        listen_addr: String::new(),
        internal_listen_addr: String::new(),
        public_url: "https://pedagog.example".into(),
        cookie_secure: true,
        smtp: Smtp {
            host: "unused".into(),
            port: 25,
            tls: TlsMode::None,
            login: None,
            from_name: "Pedagog".into(),
            from_address: "pedagog@ufl.edu".into(),
            reply_to: None,
        },
        limits: AuthLimits::default(),
        login_domain: "ufl.edu".into(),
        jobs_url,
        // Nothing listens there.
        registry_url: "http://127.0.0.1:9/{id}".into(),
        instance_target: pedagog_core::recipe::primitives::Target::LinuxArm64,
        max_upload_bytes: 1 << 20,
        mail_per_second: 1000,
        web_dir: None,
        dev_sign_in: false,
        sessions: None,
    }
}

/// cop3502-f26 with prof, ta (grader), alice and bob (students) and an
/// open `linked-list`; returns the assignment and its build.
pub async fn course(pool: &PgPool) -> sqlx::Result<(i64, i64)> {
    use pedagog_store::db::assignments::*;
    use pedagog_store::{
        BuildSettings, CourseRole, Isolation, JoinSource, PlatformKind, ValidationStatus,
    };
    let prof = pedagog_store::db::accounts::upsert_user(pool, "prof@ufl.edu", "Prof").await?;
    pedagog_store::db::accounts::create_course(
        pool,
        "cop3502-f26",
        "Programming 1",
        prof.id,
        &[prof.id],
    )
    .await?;
    let me = pedagog_store::db::accounts::Actor {
        id: prof.id,
        admin: false,
    };
    for (email, name, role) in [
        ("ta@ufl.edu", "Tara", CourseRole::Grader),
        ("alice@ufl.edu", "Alice", CourseRole::Student),
        ("bob@ufl.edu", "", CourseRole::Student),
        ("cat@ufl.edu", "Cat", CourseRole::Student),
    ] {
        let u = pedagog_store::db::accounts::upsert_user(pool, email, name).await?;
        pedagog_store::db::accounts::add_member(
            pool,
            "cop3502-f26",
            u.id,
            role,
            JoinSource::Manual,
            me,
        )
        .await?
        .unwrap();
    }
    let a = upsert_assignment(pool, "cop3502-f26", "linked-list", "Linked List").await?;
    let up = record_upload(pool, a.id, "tree", "k", 1).await?;
    let settings = BuildSettings {
        platform: PlatformKind::Upload,
        isolation: Isolation::Isolated,
        egress: r#"{"mode":"deny"}"#.into(),
        submission: "{}".into(),
    };
    let b = start_build(
        pool,
        &NewBuild {
            assignment_id: a.id,
            upload_id: up.id,
            image_hash: "h",
            image_ref: "r",
            session_image_ref: None,
            settings: &settings,
            policy: r#"{"dates": {"open": "always"}}"#,
            runtime_params: "[]",
            uploaded_by: None,
            rebuild_of: None,
        },
    )
    .await?;
    finish_build(pool, b, true, None).await?;
    finish_validation(pool, b, ValidationStatus::Skipped, None, &[]).await?;
    Ok((a.id, b))
}
