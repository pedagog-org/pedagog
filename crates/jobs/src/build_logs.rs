//! Each phase's pod log of a build attempt, whole, in Garage
//! (`logs/builds/{id}/{build,validation}.log.gz`) for the staff build page; the
//! attempt's row keeps only a failure's short reason and the log's length.
//! The nightly cleanup deletes logs [`KEEP_DAYS`] after their attempt ended.
//! While a phase runs, staff follow its pod's log ([`frames`]): each viewer
//! gets their own Kubernetes stream from the first line, nothing kept here.

use std::io::Write;

use flate2::Compression;
use flate2::write::GzEncoder;
use futures::{Stream, StreamExt};
use pedagog_k8s::build::JobKey;
use pedagog_store::db::assignments::{self as db, LogPhase};
use pedagog_store::objects::build_log_key;
use pedagog_store::{AssignmentBuild, AssignmentBuildStatus, ValidationStatus};

use crate::http::error::{Refused, internal, refused};
use crate::state::AppState;

pub const KEEP_DAYS: i32 = 180;
const MAX_REASON_CHARS: usize = 500;
/// At most this many lines go in one followed event.
const MOST_LINES: usize = 500;

/// A failure in a line: "timed out", else the log's last non-empty line.
pub fn reason(log: &str) -> String {
    if log.starts_with("timed out") {
        return "timed out".to_owned();
    }
    let last = log
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("failed (no log)");
    last.chars().take(MAX_REASON_CHARS).collect()
}

fn gzip(text: &str) -> std::io::Result<Vec<u8>> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(text.as_bytes())?;
    gz.finish()
}

/// Store a phase's log (best effort: a build never fails over its log).
pub async fn keep(state: &AppState, build: i64, phase: LogPhase, log: &str) {
    if log.is_empty() {
        return;
    }
    let lines = i32::try_from(log.lines().count()).unwrap_or(i32::MAX);
    let stored = async {
        state
            .objects
            .put(&build_log_key(build, phase.as_str()), gzip(log)?)
            .await?;
        db::log_stored(&state.pool, build, phase, lines).await?;
        anyhow::Ok(())
    };
    if let Err(e) = stored.await {
        tracing::warn!(build, phase = phase.as_str(), error = %e, "keeping a build log failed");
    }
}

/// The last `n` lines of `log` (all of it without `n`).
pub fn last_lines(log: &str, n: Option<usize>) -> &str {
    let Some(n) = n else { return log };
    let body = log.trim_end_matches('\n');
    match body.rmatch_indices('\n').nth(n.saturating_sub(1)) {
        Some((i, _)) if n > 0 => &log[i + 1..],
        _ if n == 0 => "",
        _ => log,
    }
}

#[derive(serde::Deserialize)]
pub struct LogQuery {
    tail: Option<usize>,
    /// Follow the running phase, as server-sent events.
    follow: Option<String>,
}

fn phase_named(name: &str) -> Option<LogPhase> {
    match name {
        "build" => Some(LogPhase::Build),
        "validation" => Some(LogPhase::Validation),
        _ => None,
    }
}

/// The Job that runs `phase` of `build`.
fn job_of(build: &AssignmentBuild, phase: LogPhase) -> JobKey {
    let id = crate::assignments::job_id(&build.course_id, &build.slug);
    match phase {
        LogPhase::Build => JobKey::assignment(&id, &build.image_hash),
        LogPhase::Validation => JobKey::validation(&id, build.id),
    }
}

fn running(build: &AssignmentBuild, phase: LogPhase) -> bool {
    match phase {
        LogPhase::Build => build.build_status == AssignmentBuildStatus::Running,
        LogPhase::Validation => build.validation_status == ValidationStatus::Running,
    }
}

/// `GET /internal/builds/{id}/log/{phase}[?tail=n]`: a phase's stored log as
/// text, or while none is stored, its pod's log so far. With `?follow`, the
/// running phase's log as server-sent events ([`Frame`]).
pub async fn serve(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::extract::Path((build, phase)): axum::extract::Path<(i64, String)>,
    axum::extract::Query(q): axum::extract::Query<LogQuery>,
) -> Result<axum::response::Response, Refused> {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    let Some(phase) = phase_named(&phase) else {
        return Err(refused(StatusCode::NOT_FOUND, format!("no {phase} log")));
    };
    let row = db::build_by_id(&state.pool, build);
    if q.follow.is_some() {
        let b = row
            .await
            .map_err(|e| internal("reading the build", e))?
            .ok_or_else(|| refused(StatusCode::NOT_FOUND, format!("no build {build}")))?;
        let lines = running(&b, phase).then(|| {
            state
                .builder
                .follow_logs(&job_of(&b, phase), Some(&b.started_at))
        });
        return Ok(sse(frames(lines)).into_response());
    }
    let text = match stored(&state, build, phase).await? {
        Some(text) => text,
        None => match row.await.map_err(|e| internal("reading the build", e))? {
            Some(b) => state.builder.logs(&job_of(&b, phase)).await,
            None => String::new(),
        },
    };
    if text.is_empty() {
        return Err(refused(
            StatusCode::NOT_FOUND,
            format!("build {build} has no {} log kept", phase.as_str()),
        ));
    }
    Ok((
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; charset=utf-8",
        )],
        last_lines(&text, q.tail).to_owned(),
    )
        .into_response())
}

/// A phase's log from Garage, if it was kept.
async fn stored(state: &AppState, build: i64, phase: LogPhase) -> Result<Option<String>, Refused> {
    use std::io::Read;

    let Ok(gz) = state
        .objects
        .get(&build_log_key(build, phase.as_str()))
        .await
    else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        let mut text = String::new();
        flate2::read::GzDecoder::new(gz.as_slice())
            .read_to_string(&mut text)
            .map(|_| Some(text))
    })
    .await
    .map_err(|e| internal("reading the log", e))?
    .map_err(|e| internal("reading the log", e))
}

/// What a followed log sends: its lines as they come, then the end.
#[derive(Debug, PartialEq, Eq)]
pub enum Frame {
    /// Whatever lines were ready together.
    Lines(Vec<String>),
    /// The phase's pod ended (`running`), or the phase wasn't running.
    End { running: bool },
}

impl Frame {
    /// As a server-sent event: `lines` (`{"lines": [...]}`, JSON so a carriage
    /// return can't end the event) or `end` (`{"running": bool}`).
    fn event(&self) -> axum::response::sse::Event {
        let (name, data) = match self {
            Frame::Lines(lines) => ("lines", serde_json::json!({ "lines": lines })),
            Frame::End { running } => ("end", serde_json::json!({ "running": running })),
        };
        axum::response::sse::Event::default()
            .event(name)
            .data(data.to_string())
    }
}

/// A phase's lines (`None` when it isn't running) as frames.
pub fn frames(
    lines: Option<impl Stream<Item = String> + Send + 'static>,
) -> impl Stream<Item = Frame> + Send + 'static {
    let running = lines.is_some();
    futures::stream::iter(lines)
        .flatten()
        .ready_chunks(MOST_LINES)
        .map(Frame::Lines)
        .chain(futures::stream::once(async move { Frame::End { running } }))
}

pub fn sse(
    frames: impl Stream<Item = Frame> + Send + 'static,
) -> axum::response::sse::Sse<
    impl Stream<Item = Result<axum::response::sse::Event, std::convert::Infallible>>,
> {
    use axum::response::sse::{KeepAlive, Sse};
    Sse::new(frames.map(|f| Ok(f.event())))
        .keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(15)))
}

/// Delete the logs of attempts that ended more than [`KEEP_DAYS`] ago.
pub async fn expire(state: &AppState) -> anyhow::Result<usize> {
    let builds = db::expired_logs(&state.pool, KEEP_DAYS).await?;
    for &build in &builds {
        for phase in [LogPhase::Build, LogPhase::Validation] {
            // Absent already (a phase that never ran) is fine.
            let _ = state
                .objects
                .delete(&build_log_key(build, phase.as_str()))
                .await;
        }
        db::logs_forgotten(&state.pool, build).await?;
    }
    Ok(builds.len())
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use super::*;

    #[test]
    fn a_failure_is_its_last_line_or_a_timeout() {
        assert_eq!(
            reason("Step 7/9\nERROR: no matching numpy\nbuild failed: exit status 1\n\n"),
            "build failed: exit status 1"
        );
        assert_eq!(reason("timed out\nStep 3/9\n"), "timed out");
        assert_eq!(reason(""), "failed (no log)");
        assert_eq!(reason(&"é".repeat(600)).chars().count(), 500);
    }

    #[test]
    fn a_tail_is_the_last_lines() {
        let log = "a\nb\nc\n";
        assert_eq!(last_lines(log, Some(2)), "b\nc\n");
        assert_eq!(last_lines(log, Some(5)), log);
        assert_eq!(last_lines(log, None), log);
        assert_eq!(last_lines(log, Some(0)), "");
        assert_eq!(last_lines("a\nb", Some(1)), "b");
    }

    #[test]
    fn logs_are_gzipped_whole() {
        let log = "line 1\nline 2\n";
        let mut back = String::new();
        flate2::read::GzDecoder::new(gzip(log).unwrap().as_slice())
            .read_to_string(&mut back)
            .unwrap();
        assert_eq!(back, log);
    }

    async fn collected(lines: Option<Vec<&'static str>>) -> Vec<Frame> {
        let lines = lines.map(|l| futures::stream::iter(l.into_iter().map(String::from)));
        frames(lines).collect().await
    }

    #[tokio::test]
    async fn a_followed_log_sends_its_lines_then_ends() {
        assert_eq!(
            collected(Some(vec!["Step 1/3", "Step 2/3"])).await,
            [
                Frame::Lines(vec!["Step 1/3".into(), "Step 2/3".into()]),
                Frame::End { running: true }
            ]
        );
        assert_eq!(
            collected(None).await,
            [Frame::End { running: false }],
            "a phase that isn't running ends at once"
        );
        let sizes: Vec<usize> = collected(Some(vec!["x"; MOST_LINES + 1]))
            .await
            .iter()
            .filter_map(|f| match f {
                Frame::Lines(l) => Some(l.len()),
                Frame::End { .. } => None,
            })
            .collect();
        assert_eq!(sizes, [MOST_LINES, 1]);
    }

    /// A fake pod log, written a line at a time while a viewer follows it.
    #[tokio::test]
    async fn a_viewer_gets_lines_as_they_are_written() {
        let (tx, rx) = futures::channel::mpsc::unbounded::<String>();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(Some(rx)));
        let app = axum::Router::new().route(
            "/log",
            axum::routing::get(move || {
                let rx = rx.lock().unwrap().take();
                async move { sse(frames(rx)) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/log", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });

        let mut stream = reqwest::get(&url).await.unwrap();
        assert_eq!(stream.headers()["content-type"], "text/event-stream");
        tx.unbounded_send("INFO[0001] Unpacking rootfs\r100%".into())
            .unwrap();
        let first = String::from_utf8(stream.chunk().await.unwrap().unwrap().to_vec()).unwrap();
        assert_eq!(
            first,
            "event: lines\ndata: {\"lines\":[\"INFO[0001] Unpacking rootfs\\r100%\"]}\n\n"
        );
        tx.unbounded_send("Pushed".into()).unwrap();
        drop(tx);
        let mut rest = String::new();
        while let Some(chunk) = stream.chunk().await.unwrap() {
            rest.push_str(&String::from_utf8_lossy(&chunk));
        }
        assert_eq!(
            rest,
            "event: lines\ndata: {\"lines\":[\"Pushed\"]}\n\nevent: end\ndata: {\"running\":true}\n\n"
        );
    }
}
