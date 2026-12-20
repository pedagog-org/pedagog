use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use reqwest::Client as Http;
use reqwest::header::CONTENT_TYPE;

use super::{Call, Client, Output, Runner};

/// Longer than an interface's own default deadline (15 s), so it answers first.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);

impl Client<HttpRunner> {
    /// An interface listening at `url` (`http://registry-open-vsx:8080`).
    pub fn http(url: impl Into<String>) -> Self {
        Client::new(HttpRunner::new(url))
    }
}

/// Calls an interface that listens (`serve` with the argument `listen`) with
/// `POST <url>/v1/<operation>`, over plain HTTP. It can't share files, so
/// `verify` is refused.
pub struct HttpRunner {
    url: String,
    timeout: Duration,
    http: Http,
}

impl HttpRunner {
    pub fn new(url: impl Into<String>) -> Self {
        HttpRunner {
            url: url.into().trim_end_matches('/').to_owned(),
            timeout: DEFAULT_TIMEOUT,
            http: Http::new(),
        }
    }

    /// How long to wait for an answer (20 s by default, past the interface's
    /// own 15 s deadline so its answer arrives first).
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

impl Runner for HttpRunner {
    fn seen_as(&self, _role: &str, local: &Path) -> PathBuf {
        local.to_owned()
    }

    async fn run(&self, call: &Call<'_>) -> io::Result<Output> {
        if !call.shared.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "{} reads files shared with the interface, which a call over HTTP can't share",
                    call.operation
                ),
            ));
        }
        let url = format!("{}/v1/{}", self.url, call.operation);
        let failed = |e: reqwest::Error| io::Error::other(format!("{url}: {}", chain(&e)));
        let response = self
            .http
            .post(&url)
            .header(CONTENT_TYPE, "application/json")
            .body(call.stdin.to_vec())
            .timeout(self.timeout)
            .send()
            .await
            .map_err(failed)?;
        let status = response.status();
        let body = response.bytes().await.map_err(failed)?.to_vec();
        Ok(answered(status, body))
    }
}

/// A 2xx carries the answer; anything else is the interface failing, its body
/// the log.
fn answered(status: reqwest::StatusCode, body: Vec<u8>) -> Output {
    let (stdout, stderr) = if status.is_success() {
        (body, Vec::new())
    } else {
        (Vec::new(), body)
    };
    Output {
        success: status.is_success(),
        status: format!("HTTP {status}"),
        stdout,
        stderr,
    }
}

/// reqwest's errors name their causes only through `source`.
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v1::{CallError, Download, File, Shared, block_on};

    #[test]
    fn shared_files_are_refused_before_calling() {
        let runner = HttpRunner::new("http://127.0.0.1:9/");
        assert_eq!(runner.url, "http://127.0.0.1:9");
        let shared = [Shared {
            local: "/tmp/x".into(),
            seen_as: "/tmp/x".into(),
        }];
        let error = block_on(runner.run(&Call {
            operation: "verify",
            stdin: b"{}",
            shared: &shared,
        }))
        .err()
        .unwrap();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);

        let file = File {
            name: "a.vsix".into(),
            download: Download {
                url: "https://example.org/a.vsix".into(),
                sha256: "ab".into(),
                size: 1,
            },
            provenance: None,
        };
        let client = Client::http("http://127.0.0.1:9");
        let error = block_on(client.verify(&file, Path::new("/tmp/x/a.vsix"), None)).unwrap_err();
        assert!(
            matches!(&error, CallError::Run { why } if why.starts_with("verify reads files shared")),
            "{error:?}"
        );
    }

    #[test]
    fn only_a_success_carries_an_answer() {
        let ok = answered(reqwest::StatusCode::OK, b"{}".to_vec());
        assert!(ok.success);
        assert_eq!(ok.stdout, b"{}");
        let failed = answered(
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            b"the registry panicked".to_vec(),
        );
        assert!(!failed.success);
        assert_eq!(failed.status, "HTTP 500 Internal Server Error");
        assert!(failed.stdout.is_empty());
        assert_eq!(failed.stderr, b"the registry panicked");
    }
}
