//! The daemon's terminal endpoints, over plain HTTP on localhost: open a
//! terminal, then send what happens in it in batches.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use pedagog_core::api::{TerminalEvent, TerminalEvents, TerminalOpen, TerminalOpened};

const TIMEOUT: Duration = Duration::from_secs(2);
/// Output is sent this often, or sooner past [`BATCH_BYTES`].
const BATCH: Duration = Duration::from_millis(200);
const BATCH_BYTES: usize = 256 * 1024;

/// `POST path` with a JSON body: the status and the reply's body.
fn post(addr: &str, path: &str, body: &[u8]) -> Result<(u16, Vec<u8>), String> {
    request(addr, "POST", path, body, TIMEOUT)
}

/// `method path` with a JSON body (none if empty), waiting up to `wait`
/// for each part of the answer: the status and the reply's body.
pub fn request(
    addr: &str,
    method: &str,
    path: &str,
    body: &[u8],
    wait: Duration,
) -> Result<(u16, Vec<u8>), String> {
    let to: SocketAddr = addr.parse().map_err(|e| format!("{addr}: {e}"))?;
    let mut s = TcpStream::connect_timeout(&to, TIMEOUT).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(wait)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(TIMEOUT))
        .map_err(|e| e.to_string())?;
    let head = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    s.write_all(head.as_bytes())
        .and_then(|()| s.write_all(body))
        .map_err(|e| e.to_string())?;
    let mut reply = Vec::new();
    s.read_to_end(&mut reply).map_err(|e| e.to_string())?;
    reply_of(&reply)
}

fn reply_of(reply: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let end = reply
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("no reply")?;
    let head = String::from_utf8_lossy(&reply[..end]).to_ascii_lowercase();
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("a reply without a status: {head}"))?;
    let body = &reply[end + 4..];
    let body = if head.contains("transfer-encoding: chunked") {
        unchunk(body)
    } else {
        body.to_vec()
    };
    Ok((status, body))
}

fn unchunk(mut body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(eol) = body.windows(2).position(|w| w == b"\r\n") {
        let size = std::str::from_utf8(&body[..eol])
            .ok()
            .and_then(|s| usize::from_str_radix(s.split(';').next().unwrap_or("").trim(), 16).ok())
            .unwrap_or(0);
        let start = eol + 2;
        if size == 0 || body.len() < start + size {
            break;
        }
        out.extend_from_slice(&body[start..start + size]);
        body = body.get(start + size + 2..).unwrap_or_default();
    }
    out
}

/// What the daemon said to a terminal opening.
#[derive(Debug, PartialEq, Eq)]
pub enum Opening {
    Recorded(TerminalOpened),
    /// Terminals aren't recorded in this session (or the attempt has ended).
    NotRecorded,
    /// No answer: the terminal runs unrecorded.
    Unreachable(String),
}

/// `POST /v1/terminals`, tried three times while the daemon doesn't answer.
pub fn open(addr: &str, req: &TerminalOpen) -> Opening {
    let body = match serde_json::to_vec(req) {
        Ok(b) => b,
        Err(e) => return Opening::Unreachable(e.to_string()),
    };
    let mut why = String::new();
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(Duration::from_millis(300));
        }
        match post(addr, "/v1/terminals", &body) {
            Ok((201, reply)) => {
                return serde_json::from_slice(&reply)
                    .map_or_else(|e| Opening::Unreachable(e.to_string()), Opening::Recorded);
            }
            Ok((404 | 409, _)) => return Opening::NotRecorded,
            Ok((status, reply)) => {
                why = format!("{status}: {}", String::from_utf8_lossy(&reply));
            }
            Err(e) => why = e,
        }
    }
    Opening::Unreachable(why)
}

/// What the terminal sends its sender.
#[derive(Debug)]
pub enum Note {
    Event(TerminalEvent),
    Closed(Option<i32>),
}

/// Send `notes` to terminal `t`, in batches, until it closes (or its notes
/// stop). A batch that fails is dropped; once the daemon no longer knows the
/// terminal (it restarted), the rest are too.
pub fn send(addr: &str, t: &TerminalOpened, notes: &Receiver<Note>) {
    let path = format!("/v1/terminals/{}", t.id);
    let mut batch = Batch::default();
    let mut known = true;
    let mut flush = |b: &mut Batch, closed: bool, exit: Option<i32>| {
        let events = std::mem::take(&mut b.events);
        b.bytes = 0;
        b.due = None;
        if !known || (events.is_empty() && !closed) {
            return;
        }
        let body = TerminalEvents {
            key: t.key.clone(),
            events,
            closed,
            exit,
        };
        let Ok(body) = serde_json::to_vec(&body) else {
            return;
        };
        if let Ok((404, _)) = post(addr, &path, &body) {
            known = false;
        }
    };
    loop {
        let wait = batch.due.map_or(Duration::from_secs(3600), |d| {
            d.saturating_duration_since(Instant::now())
        });
        match notes.recv_timeout(wait) {
            Ok(Note::Event(e)) => {
                batch.add(e);
                if batch.bytes >= BATCH_BYTES {
                    flush(&mut batch, false, None);
                }
            }
            Ok(Note::Closed(exit)) => return flush(&mut batch, true, exit),
            Err(RecvTimeoutError::Timeout) => flush(&mut batch, false, None),
            Err(RecvTimeoutError::Disconnected) => return flush(&mut batch, true, None),
        }
    }
}

#[derive(Debug, Default)]
struct Batch {
    events: Vec<TerminalEvent>,
    bytes: usize,
    due: Option<Instant>,
}

impl Batch {
    /// Output after output joins it, at the first's time.
    fn add(&mut self, e: TerminalEvent) {
        self.due.get_or_insert_with(|| Instant::now() + BATCH);
        match (self.events.last_mut(), e) {
            (
                Some(TerminalEvent::Output { text, .. }),
                TerminalEvent::Output { text: more, .. },
            ) => {
                self.bytes += more.len();
                text.push_str(&more);
            }
            (_, e) => {
                self.bytes += match &e {
                    TerminalEvent::Output { text, .. } => text.len(),
                    TerminalEvent::Command { line, .. } => line.len(),
                };
                self.events.push(e);
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::io::BufRead;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// A daemon on a free port: what it was sent (path, body), each reply's
    /// status from `answer`.
    pub(crate) struct Fake {
        pub addr: String,
        pub sent: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
    }

    pub(crate) fn fake(answer: fn(&str) -> u16) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let kept = sent.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
                let mut length = 0;
                loop {
                    let mut h = String::new();
                    reader.read_line(&mut h).unwrap();
                    if h == "\r\n" {
                        break;
                    }
                    if let Some(n) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let status = answer(&path);
                kept.lock()
                    .unwrap()
                    .push((path, serde_json::from_slice(&body).unwrap()));
                let reply = if status == 201 {
                    r#"{"id":1,"key":"k","label":"Terminal 1"}"#
                } else {
                    ""
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\ncontent-length: {}\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        Fake { addr, sent }
    }

    pub(crate) fn recording(path: &str) -> u16 {
        if path == "/v1/terminals" { 201 } else { 204 }
    }

    fn opened() -> TerminalOpened {
        TerminalOpened {
            id: 1,
            key: "k".into(),
            label: "Terminal 1".into(),
        }
    }

    #[test]
    fn a_terminal_opens_with_its_pid_and_command() {
        let d = fake(recording);
        let req = TerminalOpen {
            pid: 42,
            command: Some("make".into()),
        };
        assert_eq!(open(&d.addr, &req), Opening::Recorded(opened()));
        let sent = d.sent.lock().unwrap();
        assert_eq!(sent[0].0, "/v1/terminals");
        assert_eq!(sent[0].1, serde_json::json!({"pid": 42, "command": "make"}));
    }

    #[test]
    fn unrecorded_or_unanswered_runs_without_a_record() {
        let d = fake(|_| 404);
        let req = TerminalOpen {
            pid: 1,
            command: None,
        };
        assert_eq!(open(&d.addr, &req), Opening::NotRecorded);
        // A port nothing listens on.
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = free.local_addr().unwrap().to_string();
        drop(free);
        assert!(matches!(open(&addr, &req), Opening::Unreachable(_)));
    }

    #[test]
    fn output_goes_in_batches_and_the_close_with_its_exit() {
        let d = fake(recording);
        let (tx, rx) = std::sync::mpsc::channel();
        for (ms, text) in [(1, "a"), (2, "b")] {
            tx.send(Note::Event(TerminalEvent::Output {
                ms,
                text: text.into(),
            }))
            .unwrap();
        }
        tx.send(Note::Event(TerminalEvent::Command {
            ms: 3,
            line: "ls".into(),
        }))
        .unwrap();
        tx.send(Note::Closed(Some(2))).unwrap();
        send(&d.addr, &opened(), &rx);
        let sent = d.sent.lock().unwrap();
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].0, "/v1/terminals/1");
        assert_eq!(
            sent[0].1,
            serde_json::json!({
                "key": "k",
                "events": [
                    {"kind": "output", "ms": 1, "text": "ab"},
                    {"kind": "command", "ms": 3, "line": "ls"},
                ],
                "closed": true,
                "exit": 2,
            })
        );
    }

    #[test]
    fn a_big_burst_is_sent_before_its_time() {
        let d = fake(recording);
        let (tx, rx) = std::sync::mpsc::channel();
        let big = "x".repeat(BATCH_BYTES);
        tx.send(Note::Event(TerminalEvent::Output { ms: 1, text: big }))
            .unwrap();
        tx.send(Note::Event(TerminalEvent::Output {
            ms: 2,
            text: "y".into(),
        }))
        .unwrap();
        drop(tx);
        send(&d.addr, &opened(), &rx);
        let sent = d.sent.lock().unwrap();
        assert_eq!(sent.len(), 2, "the burst, then the rest as it closes");
        assert_eq!(sent[1].1["events"][0]["text"], "y");
        assert_eq!(sent[1].1["closed"], true);
    }

    #[test]
    fn a_terminal_the_daemon_forgot_sends_no_more() {
        let d = fake(|_| 404);
        let (tx, rx) = std::sync::mpsc::channel();
        let big = "x".repeat(BATCH_BYTES);
        tx.send(Note::Event(TerminalEvent::Output { ms: 1, text: big }))
            .unwrap();
        tx.send(Note::Closed(Some(0))).unwrap();
        send(&d.addr, &opened(), &rx);
        assert_eq!(d.sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn a_chunked_reply_is_read() {
        let reply = b"HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4\r\n\":1}\r\n0\r\n\r\n";
        assert_eq!(reply_of(reply).unwrap(), (201, b"{\"a\":1}".to_vec()));
    }
}
