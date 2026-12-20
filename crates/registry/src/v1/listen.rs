//! `serve` with the argument `listen`: the same requests and answers over
//! HTTP. Contract errors, refusals and calls past the deadline answer 200 with
//! the contract's error; a panic answers 500. A call past its deadline, or
//! whose caller hangs up, is dropped.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};

use super::serve::{respond, written};
use super::{Error, Registry};

const LISTEN: &str = "PEDAGOG_LISTEN";
const DEFAULT_LISTEN: &str = "0.0.0.0:8080";
const CALL_DEADLINE: &str = "PEDAGOG_CALL_DEADLINE";
const DEFAULT_CALL_DEADLINE: u64 = 15;

pub(crate) fn listen<R: Registry + Send + Sync + 'static>(registry: R) -> ! {
    match run(Arc::new(registry)) {
        Ok(()) => std::process::exit(0),
        Err(why) => {
            eprintln!("registry: {why}");
            std::process::exit(1)
        }
    }
}

fn run<R: Registry + Send + Sync + 'static>(registry: Arc<R>) -> Result<(), String> {
    let address = std::env::var(LISTEN).unwrap_or_else(|_| DEFAULT_LISTEN.into());
    let deadline = deadline(std::env::var(CALL_DEADLINE).ok().as_deref())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("couldn't start: {e}"))?;
    runtime.block_on(async {
        let listener = tokio::net::TcpListener::bind(&address)
            .await
            .map_err(|e| format!("couldn't listen on {address}: {e}"))?;
        let local = listener
            .local_addr()
            .map_err(|e| format!("couldn't listen on {address}: {e}"))?;
        eprintln!("registry: listening on {local}");
        axum::serve(listener, router(registry, deadline))
            .with_graceful_shutdown(stopped())
            .await
            .map_err(|e| format!("stopped listening: {e}"))
    })
}

fn deadline(value: Option<&str>) -> Result<Duration, String> {
    match value {
        None => Ok(Duration::from_secs(DEFAULT_CALL_DEADLINE)),
        Some(value) => match value.parse::<u64>() {
            Ok(seconds) if seconds > 0 => Ok(Duration::from_secs(seconds)),
            _ => Err(format!(
                "{CALL_DEADLINE} must be a whole number of seconds above 0, got {value:?}"
            )),
        },
    }
}

struct Served<R> {
    registry: Arc<R>,
    deadline: Duration,
}

impl<R> Clone for Served<R> {
    fn clone(&self) -> Self {
        Served {
            registry: self.registry.clone(),
            deadline: self.deadline,
        }
    }
}

fn router<R: Registry + Send + Sync + 'static>(registry: Arc<R>, deadline: Duration) -> Router {
    Router::new()
        .route("/ready", get(|| async { "ready" }))
        .route("/v1/{operation}", post(call::<R>))
        .with_state(Served { registry, deadline })
}

async fn call<R: Registry + Send + Sync + 'static>(
    State(served): State<Served<R>>,
    Path(operation): Path<String>,
    body: Bytes,
) -> Response {
    if operation == "verify" {
        return refused(
            "verify reads files shared with the interface, which a call over HTTP can't share",
        );
    }
    let Ok(input) = String::from_utf8(body.to_vec()) else {
        return refused("the request isn't UTF-8");
    };
    let Served { registry, deadline } = served;
    // Its own task, so a panic is caught as the task's.
    let mut task = Aborted(tokio::spawn(async move {
        tokio::time::timeout(deadline, respond(&*registry, Some(&operation), &input)).await
    }));
    match (&mut task.0).await {
        Ok(Ok(answer)) => json(answer),
        Ok(Err(_)) => {
            let why = format!("the registry didn't answer within {} s", deadline.as_secs());
            eprintln!("registry: {why}");
            json(written(Err(Error::Unavailable {
                why,
                retry_after: None,
            })))
        }
        Err(failed) => {
            eprintln!("registry: the call failed: {failed}");
            let why = if failed.is_panic() {
                "the registry panicked"
            } else {
                "the call was cancelled"
            };
            (StatusCode::INTERNAL_SERVER_ERROR, why).into_response()
        }
    }
}

/// Aborts the call when the caller hangs up and axum drops the handler.
struct Aborted<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for Aborted<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn refused(why: &str) -> Response {
    eprintln!("registry: {why}");
    json(written(Err(Error::Invalid { why: why.into() })))
}

fn json(answer: String) -> Response {
    ([(header::CONTENT_TYPE, "application/json")], answer).into_response()
}

/// Kubernetes stops a pod with SIGTERM, which PID 1 otherwise ignores.
async fn stopped() {
    #[cfg(unix)]
    if let Ok(mut terminate) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = tokio::signal::ctrl_c() => {}
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_deadline_is_whole_seconds_above_zero() {
        assert_eq!(deadline(None), Ok(Duration::from_secs(15)));
        assert_eq!(deadline(Some("5")), Ok(Duration::from_secs(5)));
        for bad in ["0", "-1", "1.5", "soon"] {
            let error = deadline(Some(bad)).unwrap_err();
            assert!(
                error.starts_with("PEDAGOG_CALL_DEADLINE must be"),
                "{error}"
            );
        }
    }
}
