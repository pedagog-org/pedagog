//! `serve` with the argument `listen`: the same requests and answers over
//! HTTP. Contract errors, refusals and calls past the deadline answer 200 with
//! the contract's error; a panic answers 500.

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
const DEFAULT_CALL_DEADLINE: u64 = 60;

pub(crate) fn listen(registry: impl Registry + Send + Sync + 'static) -> ! {
    match run(Arc::new(registry)) {
        Ok(()) => std::process::exit(0),
        Err(why) => {
            eprintln!("registry: {why}");
            std::process::exit(1)
        }
    }
}

fn run(registry: Arc<dyn Registry + Send + Sync>) -> Result<(), String> {
    let address = std::env::var(LISTEN).unwrap_or_else(|_| DEFAULT_LISTEN.into());
    let deadline = deadline(std::env::var(CALL_DEADLINE).ok().as_deref())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("couldn't start: {e}"))?;
    let served = runtime.block_on(async {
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
    });
    // A call past its deadline may still be running; don't wait for it.
    runtime.shutdown_background();
    served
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

#[derive(Clone)]
struct Served {
    registry: Arc<dyn Registry + Send + Sync>,
    deadline: Duration,
}

fn router(registry: Arc<dyn Registry + Send + Sync>, deadline: Duration) -> Router {
    Router::new()
        .route("/ready", get(|| async { "ready" }))
        .route("/v1/{operation}", post(call))
        .with_state(Served { registry, deadline })
}

async fn call(
    State(served): State<Served>,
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
    let registry = served.registry;
    let task = tokio::task::spawn_blocking(move || respond(&*registry, Some(&operation), &input));
    match tokio::time::timeout(served.deadline, task).await {
        Ok(Ok(answer)) => json(answer),
        Ok(Err(panicked)) => {
            eprintln!("registry: the call panicked: {panicked}");
            (StatusCode::INTERNAL_SERVER_ERROR, "the registry panicked").into_response()
        }
        Err(_) => {
            let why = format!(
                "the registry didn't answer within {} s",
                served.deadline.as_secs()
            );
            eprintln!("registry: {why}");
            json(written(Err(Error::Unavailable {
                why,
                retry_after: None,
            })))
        }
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
        assert_eq!(deadline(None), Ok(Duration::from_secs(60)));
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
