//! The command's side of the daemon's `/v1` endpoints: what it asks, what
//! it's told, and how a refusal is said (what, then a `help:` line).

use std::io::{BufRead, Write};
use std::time::Duration;

use pedagog_core::api::OverLimit;

use crate::daemon;

/// How long a quick question waits for its answer.
const QUICK: Duration = Duration::from_secs(30);
/// A submit or a restore copies files first: as long as the daemon's own
/// calls to the api may take.
pub const SLOW: Duration = Duration::from_secs(600);

/// Where the daemon is, and how often to look again while following
/// grading.
#[derive(Clone, Debug)]
pub struct Ctx {
    pub addr: String,
    pub poll: Duration,
}

/// The command's terminal: what it prints, and what the student answers.
pub struct Io<'a> {
    pub out: &'a mut dyn Write,
    pub err: &'a mut dyn Write,
    pub input: &'a mut dyn BufRead,
    /// The student can be asked (stdin is a terminal).
    pub interactive: bool,
}

impl Io<'_> {
    pub fn say(&mut self, line: impl AsRef<str>) {
        let _ = writeln!(self.out, "{}", line.as_ref());
    }

    /// `error: what`, any detail lines, then `help: …`; exit status 1.
    pub fn fail(&mut self, what: &str, details: &[String], help: Option<&str>) -> i32 {
        let _ = writeln!(self.err, "error: {what}");
        for d in details {
            let _ = writeln!(self.err, "  {d}");
        }
        if let Some(h) = help {
            let _ = writeln!(self.err, "help: {h}");
        }
        1
    }

    /// Ask a yes-or-no question; anything but yes is no.
    pub fn confirm(&mut self, question: &str) -> bool {
        let _ = write!(self.out, "{question} [y/N] ");
        let _ = self.out.flush();
        let mut answer = String::new();
        if self.input.read_line(&mut answer).is_err() {
            return false;
        }
        matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
    }
}

/// Why the daemon didn't give what was asked.
#[derive(Debug, PartialEq)]
pub enum Refusal {
    /// It didn't answer: not in a session, or it isn't running.
    Unreachable(String),
    /// It, or the api through it, said no: the status and its `error`.
    Said(u16, String),
    /// A copy over the student's size limit.
    Over(OverLimit),
}

impl Refusal {
    /// Say it, with the help that fits `status` from `helps` (or the
    /// general help for each kind).
    pub fn fail(&self, io: &mut Io, helps: &dyn Fn(u16) -> Option<String>) -> i32 {
        match self {
            Refusal::Unreachable(why) => io.fail(
                &format!("Pedagog's daemon isn't answering ({why})"),
                &[],
                Some(
                    "the pedagog command works only in a workspace session; if you're in \
                     one, wait a moment and try again",
                ),
            ),
            Refusal::Over(over) => {
                let mut details = vec!["the biggest folders and files:".to_owned()];
                details.extend(
                    over.biggest
                        .iter()
                        .map(|h| format!("  {} ({})", h.path, crate::say::size(h.bytes))),
                );
                io.fail(
                    &over.error,
                    &details,
                    Some(
                        "delete what you don't need, or move it out of your workspace, then \
                         try again",
                    ),
                )
            }
            Refusal::Said(status, what) => {
                let help = helps(*status).or_else(|| general_help(*status));
                io.fail(what, &[], help.as_deref())
            }
        }
    }
}

fn general_help(status: u16) -> Option<String> {
    match status {
        401 => Some(
            "this session has ended or stopped; your files are saved. Open the assignment \
             in Pedagog to see where things stand"
                .into(),
        ),
        403 => Some("ask your course staff about your access to this course".into()),
        500.. => Some("try again in a moment; if it keeps failing, tell your course staff".into()),
        _ => None,
    }
}

/// What a refusal's body says: its `error`, or the text itself.
fn said(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_owned))
        .unwrap_or_else(|| text.trim().to_owned())
}

/// The answer's body, or why there isn't one.
fn ask(
    ctx: &Ctx,
    method: &str,
    path: &str,
    body: &[u8],
    wait: Duration,
) -> Result<Vec<u8>, Refusal> {
    let (status, reply) =
        daemon::request(&ctx.addr, method, path, body, wait).map_err(Refusal::Unreachable)?;
    if (200..300).contains(&status) {
        return Ok(reply);
    }
    if status == 413
        && let Ok(over) = serde_json::from_slice::<OverLimit>(&reply)
    {
        return Err(Refusal::Over(over));
    }
    let mut what = said(&reply);
    if what.is_empty() {
        what = format!("the daemon said {status} to {path}");
    }
    Err(Refusal::Said(status, what))
}

pub fn get(ctx: &Ctx, path: &str) -> Result<Vec<u8>, Refusal> {
    ask(ctx, "GET", path, b"", QUICK)
}

pub fn post(ctx: &Ctx, path: &str, body: &[u8], wait: Duration) -> Result<Vec<u8>, Refusal> {
    ask(ctx, "POST", path, body, wait)
}

/// An answer's body as `$t`, or a refusal saying it made no sense.
macro_rules! read {
    ($answer:expr, $t:ty) => {
        $answer.and_then(|body| {
            serde_json::from_slice::<$t>(&body).map_err(|e| {
                $crate::ask::Refusal::Said(
                    502,
                    format!("the daemon's answer didn't make sense ({e})"),
                )
            })
        })
    };
}
pub(crate) use read;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::io::Read;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// What a fake daemon answers a request (method, path with its query,
    /// body): a status and a body.
    pub(crate) type Answer = Box<dyn Fn(&str, &str, &str) -> (u16, String) + Send>;

    /// A daemon on a free port that answers with `answer`, keeping what it
    /// was asked.
    pub(crate) struct Fake {
        pub ctx: Ctx,
        pub asked: Arc<Mutex<Vec<(String, String, String)>>>,
    }

    pub(crate) fn fake(answer: Answer) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or("").to_owned();
                let path = parts.next().unwrap_or("").to_owned();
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
                let body = String::from_utf8(body).unwrap();
                let (status, reply) = answer(&method, &path, &body);
                kept.lock().unwrap().push((method, path, body));
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\ncontent-length: {}\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        Fake {
            ctx: Ctx {
                addr,
                poll: Duration::from_millis(1),
            },
            asked,
        }
    }

    /// A terminal whose output is kept, answering `input` to questions.
    pub(crate) struct Term {
        pub out: Vec<u8>,
        pub err: Vec<u8>,
        pub input: std::io::Cursor<Vec<u8>>,
        pub interactive: bool,
    }

    impl Term {
        pub(crate) fn new(input: &str) -> Self {
            Term {
                out: Vec::new(),
                err: Vec::new(),
                input: std::io::Cursor::new(input.as_bytes().to_vec()),
                interactive: true,
            }
        }

        pub(crate) fn io(&mut self) -> Io<'_> {
            Io {
                out: &mut self.out,
                err: &mut self.err,
                input: &mut self.input,
                interactive: self.interactive,
            }
        }

        pub(crate) fn out(&self) -> String {
            String::from_utf8_lossy(&self.out).into_owned()
        }

        pub(crate) fn err(&self) -> String {
            String::from_utf8_lossy(&self.err).into_owned()
        }
    }

    /// A port nothing listens on.
    pub(crate) fn nobody() -> Ctx {
        let free = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = free.local_addr().unwrap().to_string();
        drop(free);
        Ctx {
            addr,
            poll: Duration::from_millis(1),
        }
    }

    #[test]
    fn a_refusal_says_what_and_how_to_fix_it() {
        let d = fake(Box::new(|_, _, _| {
            (409, r#"{"error":"this attempt has already ended"}"#.into())
        }));
        let r = get(&d.ctx, "/v1/attempts").unwrap_err();
        assert_eq!(
            r,
            Refusal::Said(409, "this attempt has already ended".into())
        );
        let mut t = Term::new("");
        let code = r.fail(&mut t.io(), &|_| Some("look at `pedagog attempts`".into()));
        assert_eq!(code, 1);
        assert_eq!(
            t.err(),
            "error: this attempt has already ended\nhelp: look at `pedagog attempts`\n"
        );
    }

    #[test]
    fn without_a_daemon_the_student_is_told_where_the_command_works() {
        let r = get(&nobody(), "/v1/attempts").unwrap_err();
        let mut t = Term::new("");
        r.fail(&mut t.io(), &|_| None);
        let err = t.err();
        assert!(
            err.starts_with("error: Pedagog's daemon isn't answering ("),
            "{err}"
        );
        assert!(err.contains("help: the pedagog command works only in a workspace session"));
    }

    #[test]
    fn over_the_limit_names_the_biggest() {
        let over = r#"{"error":"your workspace is 250 MB, over its 200 MB limit","bytes":250000000,"limit":200000000,"biggest":[{"path":"data/","bytes":180000000}]}"#;
        let d = fake(Box::new(move |_, _, _| (413, over.into())));
        let r = post(&d.ctx, "/v1/submit", b"", QUICK).unwrap_err();
        let mut t = Term::new("");
        r.fail(&mut t.io(), &|_| None);
        assert_eq!(
            t.err(),
            "error: your workspace is 250 MB, over its 200 MB limit\n  \
             the biggest folders and files:\n    data/ (180 MB)\n\
             help: delete what you don't need, or move it out of your workspace, then try again\n"
        );
    }

    #[test]
    fn only_yes_is_yes() {
        for (answer, yes) in [
            ("y\n", true),
            ("YES\n", true),
            ("\n", false),
            ("n\n", false),
        ] {
            let mut t = Term::new(answer);
            assert_eq!(t.io().confirm("End?"), yes, "{answer:?}");
            assert_eq!(t.out(), "End? [y/N] ");
        }
    }
}
