//! Following a Job's pod log as it is written (`follow=true`), from its first
//! line, for staff watching a build or validation run.

use std::pin::Pin;
use std::time::Duration;

use futures::io::{AsyncBufRead, AsyncBufReadExt};
use futures::{Stream, StreamExt};
use kube::api::{ListParams, LogParams};

use crate::KubeClient;
use crate::build::{Builder, JobKey};

/// How long to wait before asking again for a log that isn't there yet (no
/// pod, or its container still waiting on init containers).
const RETRY: Duration = Duration::from_secs(2);
/// How long a Job may be missing before following gives up: a phase is marked
/// running just before its Job is created.
const MISSING_GRACE: Duration = Duration::from_secs(30);

type Reader = Pin<Box<dyn AsyncBufRead + Send>>;

impl Builder {
    /// `key`'s pod log, line by line, from its first line until its container
    /// ends. Waits while the pod is created or initializing; ends without a
    /// line if the Job ends before its container starts, or doesn't exist within
    /// half a minute.
    pub fn follow_logs(&self, key: &JobKey) -> impl Stream<Item = String> + Send + use<> {
        let client = self.client_for(key.kind).clone();
        let job = key.name();
        futures::stream::once(async move { open(&client, &job).await })
            .filter_map(futures::future::ready)
            .flat_map(lines)
    }
}

async fn open(client: &KubeClient, job: &str) -> Option<Reader> {
    let pods = client.pods();
    let lp = ListParams::default().labels(&format!("batch.kubernetes.io/job-name={job}"));
    let follow = LogParams {
        follow: true,
        ..LogParams::default()
    };
    let give_up = tokio::time::Instant::now() + MISSING_GRACE;
    loop {
        if let Ok(list) = pods.list(&lp).await
            && let Some(name) = newest(list.items)
            && let Ok(reader) = pods.log_stream(&name, &follow).await
        {
            return Some(Box::pin(reader));
        }
        match client.jobs().get_opt(job).await {
            Ok(Some(j)) if crate::build::active(&j) => {}
            Ok(None) if tokio::time::Instant::now() < give_up => {}
            // Ended (its pod is gone, or never ran), or never came.
            Ok(_) => return None,
            // A hiccup talking to the API: ask again.
            Err(_) => {}
        }
        tokio::time::sleep(RETRY).await;
    }
}

/// The name of the pod created last (a Job's pods don't retry, so usually its only one).
fn newest(pods: Vec<k8s_openapi::api::core::v1::Pod>) -> Option<String> {
    pods.into_iter()
        .max_by(|a, b| {
            a.metadata
                .creation_timestamp
                .cmp(&b.metadata.creation_timestamp)
        })
        .and_then(|p| p.metadata.name)
}

/// A reader's lines, without their line endings; bytes that aren't UTF-8 are
/// replaced. Ends at the end of the reader or its first error.
pub fn lines<R: AsyncBufRead + Unpin + Send + 'static>(
    reader: R,
) -> impl Stream<Item = String> + Send + use<R> {
    futures::stream::unfold(reader, |mut r| async move {
        let mut buf = Vec::new();
        match r.read_until(b'\n', &mut buf).await {
            Ok(0) | Err(_) => None,
            Ok(_) => {
                if buf.last() == Some(&b'\n') {
                    buf.pop();
                    if buf.last() == Some(&b'\r') {
                        buf.pop();
                    }
                }
                Some((String::from_utf8_lossy(&buf).into_owned(), r))
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read(bytes: &'static [u8]) -> Vec<String> {
        lines(futures::io::Cursor::new(bytes)).collect().await
    }

    #[tokio::test]
    async fn a_log_is_read_line_by_line() {
        assert_eq!(
            read(b"INFO step 1\r\nINFO step 2\nno newline").await,
            ["INFO step 1", "INFO step 2", "no newline"]
        );
        assert_eq!(read(b"").await, Vec::<String>::new());
        assert_eq!(read(b"\n\n").await, ["", ""]);
        assert_eq!(
            read(b"progress 10%\rprogress 90%\n").await,
            ["progress 10%\rprogress 90%"],
            "a bare carriage return stays in its line"
        );
        assert_eq!(read(b"bad \xff byte\n").await, ["bad \u{fffd} byte"]);
    }

    #[test]
    fn the_newest_pod_is_followed() {
        use k8s_openapi::api::core::v1::Pod;
        use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ObjectMeta, Time};
        let pod = |name: &str, secs: i64| Pod {
            metadata: ObjectMeta {
                name: Some(name.into()),
                creation_timestamp: Some(Time(
                    k8s_openapi::jiff::Timestamp::from_second(secs).unwrap(),
                )),
                ..ObjectMeta::default()
            },
            ..Pod::default()
        };
        assert_eq!(
            newest(vec![pod("old", 10), pod("new", 20)]).as_deref(),
            Some("new")
        );
        assert_eq!(newest(Vec::new()), None);
    }
}
