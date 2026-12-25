//! The daemon's localhost API (`pedagog_core::api::local`), for the
//! `pedagog` command and the extension.
//!
//! There's no gate on it. Student code shares the pod's network, so it can
//! call anything here exactly as the student could with the command; so the
//! daemon only ever does what the student could do themselves, through the
//! api with the student's permissions. The token itself is never served.
//!
//! Routes: `GET /health`, `GET /v1/state`, `GET /v1/clock`,
//! `GET`/`POST /v1/restore` (copies), `POST /v1/submit`, `POST /v1/end`,
//! `GET /v1/attempts` and `GET /v1/results` (the command; the last three
//! passed on to the api), and `POST /v1/terminals` and
//! `POST /v1/terminals/{id}` (`pedagog shell`, while terminals are
//! recorded).
//!
//! Anything in the pod could open a terminal record of its own here, but
//! not add to another's (each has its own key), nor change what's recorded.
//!
//! A restore only reads: the daemon can't write the student's files, so it
//! says what to copy where, and the command or the extension (the
//! student's) does it.

use axum::Json;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use pedagog_core::api::{
    LocalClock, LocalState, RestoreRequest, TerminalEvents, TerminalOpen, TerminalOpened,
};

use crate::Shared;
use crate::keeper::{NotSubmitted, Refusal, SharedFiles};
use crate::mirror::now_ms;
use crate::record::SharedRecorder;
use crate::relay::Relay;

#[derive(Clone)]
struct Local {
    shared: Shared,
    files: Option<SharedFiles>,
    recorder: Option<SharedRecorder>,
    relay: Option<Relay>,
}

pub fn router(
    shared: Shared,
    files: Option<SharedFiles>,
    recorder: Option<SharedRecorder>,
    relay: Option<Relay>,
) -> Router {
    Router::new()
        .route("/health", get(|| async { "ok\n" }))
        .route("/v1/state", get(state))
        .route("/v1/clock", get(clock))
        .route("/v1/restore", get(restorable).post(restore))
        .route("/v1/terminals", post(open_terminal))
        .route("/v1/terminals/{id}", post(terminal_events))
        .route("/v1/submit", post(submit))
        .route("/v1/end", post(end))
        .route("/v1/attempts", get(attempts))
        .route("/v1/results", get(results))
        .fallback(|| async { said(404, "no such daemon endpoint") })
        .with_state(Local {
            shared,
            files,
            recorder,
            relay,
        })
}

async fn relayed(l: Local, method: Method, path: &str, body: Bytes) -> Response {
    match l.relay {
        Some(r) => r.ask(method, path, body).await,
        None => said(503, "this daemon doesn't reach Pedagog's server"),
    }
}

/// `POST /v1/end` (`core::api::EndSession`): `POST /api/session/end`.
async fn end(State(l): State<Local>, body: Bytes) -> Response {
    relayed(l, Method::POST, "/end", body).await
}

/// `GET /v1/attempts`: `GET /api/session/attempts`.
async fn attempts(State(l): State<Local>) -> Response {
    relayed(l, Method::GET, "/attempts", Bytes::new()).await
}

#[derive(serde::Deserialize)]
struct ResultsQuery {
    submission: Option<i64>,
}

/// `GET /v1/results[?submission=N]`: `GET /api/session/results`.
async fn results(State(l): State<Local>, Query(q): Query<ResultsQuery>) -> Response {
    let path = match q.submission {
        Some(n) => format!("/results?submission={n}"),
        None => "/results".to_owned(),
    };
    relayed(l, Method::GET, &path, Bytes::new()).await
}

fn said(status: u16, error: &str) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(serde_json::json!({ "error": error }))).into_response()
}

async fn state(State(l): State<Local>) -> Result<Json<LocalState>, StatusCode> {
    let mut state = l
        .shared
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .state(now_ms());
    if let Some(r) = &l.recorder {
        state.record = r.lock().ok().map(|r| r.summary());
    }
    Ok(Json(state))
}

/// The server's time at the daemon's `local_ms`.
fn server_time(shared: &Shared) -> impl Fn(i64) -> String + '_ {
    move |local_ms| {
        shared
            .lock()
            .map(|m| m.now_text(local_ms))
            .unwrap_or_default()
    }
}

/// `POST /v1/terminals`.
async fn open_terminal(State(l): State<Local>, Json(req): Json<TerminalOpen>) -> Response {
    let Some(recorder) = &l.recorder else {
        return said(404, "terminals aren't recorded in this session");
    };
    let at = server_time(&l.shared)(now_ms());
    // Checked now, while the wrapper waits for this answer: it renames
    // itself once its terminal is open.
    let start = crate::procs::wrapper_start(std::path::Path::new("/proc"), req.pid);
    let opened: Result<TerminalOpened, _> = match recorder.lock() {
        Ok(mut r) => r.open(&req, &at, start),
        Err(_) => Err((500, "the record failed".into())),
    };
    match opened {
        Ok(t) => (StatusCode::CREATED, Json(t)).into_response(),
        Err((status, why)) => said(status, &why),
    }
}

/// `POST /v1/terminals/{id}`.
async fn terminal_events(
    State(l): State<Local>,
    Path(id): Path<u64>,
    Json(body): Json<TerminalEvents>,
) -> Response {
    let Some(recorder) = &l.recorder else {
        return said(404, "terminals aren't recorded in this session");
    };
    let done = match recorder.lock() {
        Ok(mut r) => r.events(id, body, now_ms(), server_time(&l.shared)),
        Err(_) => Err((500, "the record failed".into())),
    };
    match done {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err((status, why)) => said(status, &why),
    }
}

async fn clock(State(l): State<Local>) -> Result<Json<LocalClock>, StatusCode> {
    let m = l
        .shared
        .lock()
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(m.clock(now_ms())))
}

/// Run `f` on the copies, off the async threads (it reads files and waits
/// on the api).
async fn with_files<T: serde::Serialize + Send + 'static>(
    l: Local,
    f: impl FnOnce(&mut crate::keeper::Files) -> Result<T, Refusal> + Send + 'static,
) -> Response {
    let Some(files) = l.files else {
        return said(503, "this daemon keeps no copies");
    };
    let done = tokio::task::spawn_blocking(move || match files.lock() {
        Ok(mut files) => f(&mut files),
        Err(_) => Err((500, "the copies failed".into())),
    })
    .await;
    match done {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err((status, why))) => said(status, &why),
        Err(_) => said(500, "the copies failed"),
    }
}

async fn restorable(State(l): State<Local>) -> Response {
    with_files(l, |f| f.restorable()).await
}

async fn restore(State(l): State<Local>, Json(req): Json<RestoreRequest>) -> Response {
    with_files(l, move |f| f.restore(&req)).await
}

/// `POST /v1/submit`: a submit's receipt (201); over the size limit, a 413
/// with [`pedagog_core::api::OverLimit`]; else the refusal's status and
/// `error`.
async fn submit(State(l): State<Local>) -> Response {
    let Some(files) = l.files else {
        return said(503, "this daemon keeps no copies");
    };
    let shared = l.shared.clone();
    let done = tokio::task::spawn_blocking(move || match files.lock() {
        Ok(mut files) => files.submit(&shared),
        Err(_) => Err(NotSubmitted::Said(500, "the copies failed".into())),
    })
    .await;
    match done {
        Ok(Ok(receipt)) => (StatusCode::CREATED, Json(receipt)).into_response(),
        Ok(Err(NotSubmitted::Over(over))) => {
            (StatusCode::PAYLOAD_TOO_LARGE, Json(over)).into_response()
        }
        Ok(Err(NotSubmitted::Said(status, why))) => said(status, &why),
        Err(_) => said(500, "the copies failed"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use pedagog_core::snapshot::Rules;

    use super::*;
    use crate::keeper::tests::{Fake, fake_api, files, running, serve_blocking};
    use crate::walk::tests::Temp;

    async fn serve(recorder: Option<SharedRecorder>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = router(Shared::default(), None, recorder, None);
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    async fn post(url: &str, body: serde_json::Value) -> reqwest::Response {
        reqwest::Client::new()
            .post(url)
            .header("content-type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .unwrap()
    }

    async fn state_of(url: &str) -> serde_json::Value {
        let text = reqwest::get(format!("{url}/v1/state"))
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        serde_json::from_str(&text).unwrap()
    }

    #[tokio::test]
    async fn pedagog_shell_streams_each_terminal_to_the_record() {
        let recorder = SharedRecorder::default();
        let url = serve(Some(recorder.clone())).await;
        let opened = post(
            &format!("{url}/v1/terminals"),
            serde_json::json!({"pid": 42}),
        )
        .await;
        assert_eq!(opened.status(), 201);
        let t: TerminalOpened = serde_json::from_str(&opened.text().await.unwrap()).unwrap();
        assert_eq!(t.label, "Terminal 1");
        let events = serde_json::json!({"key": t.key, "events": [
            {"kind": "command", "ms": 0, "line": "pytest"},
            {"kind": "output", "ms": 0, "text": "1 passed\n"},
        ], "closed": true, "exit": 0});
        let sent = post(&format!("{url}/v1/terminals/{}", t.id), events).await;
        assert_eq!(sent.status(), 204);
        let forged = serde_json::json!({"key": "nope", "events": []});
        let refused = post(&format!("{url}/v1/terminals/{}", t.id), forged).await;
        assert_eq!(refused.status(), 404);
        {
            let r = recorder.lock().unwrap();
            assert_eq!(r.record().commands[0].line, "pytest");
            assert_eq!(r.record().output[0].text, "1 passed\n");
            assert_eq!(r.record().terminals[0].exit, Some(0));
        }
        let state = state_of(&url).await;
        assert_eq!(state["record"]["terminals"], 1, "{state}");
    }

    #[tokio::test]
    async fn without_record_terminals_terminals_arent_recorded() {
        let url = serve(None).await;
        let opened = post(
            &format!("{url}/v1/terminals"),
            serde_json::json!({"pid": 42}),
        )
        .await;
        assert_eq!(opened.status(), 404, "pedagog shell runs bash unrecorded");
        let state = state_of(&url).await;
        assert_eq!(state["record"], serde_json::Value::Null, "nothing to tell");
    }

    fn body(r: reqwest::blocking::Response) -> serde_json::Value {
        serde_json::from_str(&r.text().unwrap()).unwrap()
    }

    #[test]
    fn submit_answers_with_the_receipt_or_the_apis_refusal() {
        let t = Temp::new("local-submit");
        let store = Fake::default();
        let shared = running();
        let kept = Arc::new(Mutex::new(files(
            &t,
            &fake_api(store.clone()),
            Rules::default(),
        )));
        let local = serve_blocking(router(shared.clone(), Some(kept), None, None));
        let post = || {
            reqwest::blocking::Client::new()
                .post(format!("{local}/v1/submit"))
                .send()
                .unwrap()
        };

        t.write("ws/main.py", b"print(1)");
        let r = post();
        assert_eq!(r.status(), 201);
        let done = body(r);
        assert_eq!(done["submission_id"], 1);
        assert_eq!(done["files"][0], "main.py");

        store.lock().unwrap().limit = Some(1);
        let r = post();
        assert_eq!(r.status(), 413);
        let over = body(r);
        assert_eq!(over["limit"], 1);

        store.lock().unwrap().limit = None;
        std::fs::remove_file(t.0.join("ws/main.py")).unwrap();
        let r = post();
        assert_eq!(r.status(), 422);
        assert_eq!(body(r)["error"], "nothing to submit");

        let none = serve_blocking(router(shared, None, None, None));
        let r = reqwest::blocking::Client::new()
            .post(format!("{none}/v1/submit"))
            .send()
            .unwrap();
        assert_eq!(r.status(), 503);
    }
}
