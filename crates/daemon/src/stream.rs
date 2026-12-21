//! The daemon's one stream to the api: `GET /api/session/stream` with the
//! session's token, as server-sent events, kept open and reopened with
//! backoff (the token may not be recorded yet when the pod starts, and the
//! api may restart).

use std::time::Duration;

use crate::mirror::now_ms;
use crate::{Config, Shared};

/// The api says something (a keep-alive at least) every 15 s: a stream
/// silent this long is gone.
const SILENT: Duration = Duration::from_secs(45);
/// The longest wait between tries.
const LONGEST: Duration = Duration::from_secs(60);

/// Server-sent events from a byte stream: each `(event, data)` once its
/// blank line arrives. Comments (keep-alives) and events without data are
/// dropped.
#[derive(Debug, Default)]
pub struct Parser {
    line: Vec<u8>,
    event: Option<String>,
    data: Vec<String>,
}

impl Parser {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for &b in bytes {
            if b != b'\n' {
                self.line.push(b);
                continue;
            }
            let line = String::from_utf8_lossy(&self.line)
                .trim_end_matches('\r')
                .to_owned();
            self.line.clear();
            if line.is_empty() {
                let event = self.event.take().unwrap_or_else(|| "message".into());
                if !self.data.is_empty() {
                    out.push((event, self.data.join("\n")));
                }
                self.data.clear();
                continue;
            }
            let (field, value) = line.split_once(':').unwrap_or((&line, ""));
            let value = value.strip_prefix(' ').unwrap_or(value);
            match field {
                "event" => self.event = Some(value.to_owned()),
                "data" => self.data.push(value.to_owned()),
                _ => {}
            }
        }
        out
    }
}

/// Waits between tries: `first`, doubling to [`LONGEST`], with up to a
/// quarter more at random so pods that lost the api together don't return
/// together.
#[derive(Debug)]
pub struct Backoff {
    first: Duration,
    next: Duration,
}

impl Backoff {
    pub fn new(first: Duration) -> Self {
        Backoff { first, next: first }
    }

    pub fn reset(&mut self) {
        self.next = self.first;
    }

    /// The next wait, with `jitter` (0 to 1) of a quarter more.
    pub fn next(&mut self, jitter: f64) -> Duration {
        let wait = self.next;
        self.next = (self.next * 2).min(LONGEST);
        wait + wait.mul_f64(jitter.clamp(0.0, 1.0) / 4.0)
    }
}

fn jitter() -> f64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    f64::from(nanos % 1000) / 1000.0
}

/// Follow the session for the life of the daemon.
pub async fn follow(config: Config, shared: Shared, client: reqwest::Client) {
    let mut backoff = Backoff::new(config.retry);
    loop {
        match once(&config, &shared, &client).await {
            Ok(heard) => {
                tracing::info!("the api closed the stream");
                if heard {
                    backoff.reset();
                }
            }
            Err((heard, why)) => {
                tracing::warn!(%why, "the stream to the api failed");
                if heard {
                    backoff.reset();
                }
            }
        }
        set_connected(&shared, false);
        tokio::time::sleep(backoff.next(jitter())).await;
    }
}

fn set_connected(shared: &Shared, connected: bool) {
    if let Ok(mut m) = shared.lock() {
        m.set_connected(connected);
    }
}

/// One stream, until it ends: whether any event came, or why it failed.
async fn once(
    config: &Config,
    shared: &Shared,
    client: &reqwest::Client,
) -> Result<bool, (bool, String)> {
    let token = std::fs::read_to_string(&config.token_file).map_err(|e| {
        (
            false,
            format!("reading {}: {e}", config.token_file.display()),
        )
    })?;
    let mut response = client
        .get(format!("{}/api/session/stream", config.api))
        .bearer_auth(token.trim())
        .header("accept", "text/event-stream")
        .send()
        .await
        .map_err(|e| (false, e.to_string()))?;
    let status = response.status();
    if !status.is_success() {
        let said = response.text().await.unwrap_or_default();
        return Err((false, format!("{status}: {}", said.trim())));
    }
    set_connected(shared, true);
    let mut parser = Parser::default();
    let mut heard = false;
    loop {
        let chunk = match tokio::time::timeout(SILENT, response.chunk()).await {
            Err(_) => return Err((heard, format!("nothing from the api in {SILENT:?}"))),
            Ok(Err(e)) => return Err((heard, e.to_string())),
            Ok(Ok(None)) => return Ok(heard),
            Ok(Ok(Some(chunk))) => chunk,
        };
        for (name, data) in parser.feed(&chunk) {
            heard = true;
            let applied = shared
                .lock()
                .map_err(|_| (heard, "the daemon's state is poisoned".to_owned()))?
                .apply(&name, &data, now_ms());
            if let Err(why) = applied {
                tracing::warn!(%why, "an event the daemon can't read");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_come_whole_however_the_bytes_are_cut() {
        let text = ": keep-alive\n\nevent: state\ndata: {\"a\":\ndata: 1}\r\n\r\nevent: clock\ndata: {}\n\nevent: empty\n\ndata: plain\n\n";
        let whole = Parser::default().feed(text.as_bytes());
        assert_eq!(
            whole,
            [
                ("state".to_owned(), "{\"a\":\n1}".to_owned()),
                ("clock".to_owned(), "{}".to_owned()),
                ("message".to_owned(), "plain".to_owned()),
            ]
        );
        let mut parser = Parser::default();
        let bytes: Vec<(String, String)> = text
            .as_bytes()
            .chunks(3)
            .flat_map(|c| parser.feed(c))
            .collect();
        assert_eq!(bytes, whole);
        let mut half = Parser::default();
        assert!(
            half.feed(b"event: state\ndata: {}\n").is_empty(),
            "not until the blank line"
        );
        assert_eq!(half.feed(b"\n").len(), 1);
    }

    #[test]
    fn waits_double_to_a_minute_and_start_over() {
        let mut b = Backoff::new(Duration::from_secs(1));
        let waits: Vec<u64> = (0..8).map(|_| b.next(0.0).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60]);
        b.reset();
        assert_eq!(
            b.next(1.0),
            Duration::from_millis(1250),
            "a quarter more at most"
        );
    }
}
