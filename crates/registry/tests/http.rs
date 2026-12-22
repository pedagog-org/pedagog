//! The fake registry interface (src/bin/fake-registry.rs) listening over
//! HTTP, called through `HttpRunner`.

// The helpers below panic like the tests do.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use pedagog_registry::v1::{
    Call, CallError, Client, Context, Error, HttpRunner, Missing, Runner, SignalKind, Target,
    Wanted,
};
use serde_json::Value;

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

/// The fake, listening on a free port until dropped.
struct Listening {
    child: Child,
    url: String,
    log: Receiver<String>,
}

impl Drop for Listening {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Listening {
    fn start(env: &[(&str, &str)]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_fake-registry"))
            .arg("listen")
            .env("PEDAGOG_LISTEN", "127.0.0.1:0")
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
        let address = loop {
            let line = lines.next().expect("the fake stopped before listening");
            if let Some(address) = line.unwrap().strip_prefix("registry: listening on ") {
                break address.to_owned();
            }
        };
        // Also keeps the pipe from filling.
        let (sender, log) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in lines.map_while(Result::ok) {
                let _ = sender.send(line);
            }
        });
        Listening {
            child,
            url: format!("http://{address}"),
            log,
        }
    }

    fn client(&self) -> Client<HttpRunner> {
        Client::http(&self.url)
    }

    /// A request as written, and its answer as JSON.
    fn raw(&self, operation: &str, request: &str) -> Value {
        let runner = HttpRunner::new(&self.url);
        let output = block_on(runner.run(&Call {
            operation,
            stdin: request.as_bytes(),
            shared: &[],
        }))
        .unwrap();
        assert!(output.success, "{}", output.status);
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Waits for a line of the fake's log.
    fn logs(&self, wanted: &str) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        loop {
            match self
                .log
                .recv_timeout(until.saturating_duration_since(Instant::now()))
            {
                Ok(line) if line == wanted => return true,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return false,
            }
        }
    }
}

fn invalid_why(answer: &Value) -> &str {
    assert_eq!(answer["contract"], 1, "{answer}");
    assert_eq!(answer["error"]["kind"], "invalid", "{answer}");
    answer["error"]["why"].as_str().unwrap()
}

#[test]
fn every_operation_but_verify_round_trips() {
    let fake = Listening::start(&[]);
    let client = fake.client();
    block_on(async {
        let versions = client.versions("ok.ext").await.unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].targets, [Target::LinuxArm64, Target::LinuxX64]);

        let wanted = [Wanted {
            id: "ok.ext".into(),
            version: "1.0.0".into(),
        }];
        let context = Context {
            targets: vec![Target::LinuxX64],
            requires: [("vscode".into(), "1.127.0".into())].into(),
            missing: [(
                "gone.ext".into(),
                Missing {
                    why: "its maker keeps it elsewhere".into(),
                    remedy: None,
                },
            )]
            .into(),
        };
        let lock = client.lock(&wanted, &context).await.unwrap();
        assert_eq!(lock.locked.len(), 2);
        assert_eq!(
            lock.locked[0].files[&Target::LinuxX64].name,
            "ok.ext-1.0.0@linux-x64.vsix"
        );
        assert_eq!(
            lock.notes[0].id.as_deref(),
            Some("ok.ext"),
            "notes come through"
        );
        assert_eq!(
            lock.notes[0].text, "gone.ext is left out: its maker keeps it elsewhere",
            "and what the registry lacks reaches it"
        );

        let signals = client.signals(&["old.ext".into()]).await.unwrap();
        assert_eq!(signals[0].kind, SignalKind::Deprecated);

        assert_eq!(
            client.versions("flaky.ext").await.unwrap_err(),
            CallError::Registry(Error::Unavailable {
                why: "rate limited".into(),
                retry_after: Some(30)
            })
        );
    });
}

#[test]
fn ready_once_listening() {
    let fake = Listening::start(&[]);
    block_on(async {
        let response = reqwest::get(format!("{}/ready", fake.url)).await.unwrap();
        assert_eq!(response.status(), 200);
        assert_eq!(response.text().await.unwrap(), "ready");
    });
}

#[test]
fn a_call_past_its_deadline_is_dropped_and_unavailable() {
    let fake = Listening::start(&[("PEDAGOG_CALL_DEADLINE", "1")]);
    let client = fake.client();
    let started = Instant::now();
    assert_eq!(
        block_on(client.versions("slow.ext")).unwrap_err(),
        CallError::Registry(Error::Unavailable {
            why: "the registry didn't answer within 1 s".into(),
            retry_after: None
        })
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    assert!(fake.logs("fake-registry: slow.ext was dropped"));
    assert_eq!(
        block_on(client.versions("ok.ext")).unwrap().len(),
        2,
        "still answers"
    );
}

#[test]
fn a_call_whose_caller_hangs_up_is_dropped() {
    let fake = Listening::start(&[]);
    let client = Client::new(HttpRunner::new(&fake.url).timeout(Duration::from_millis(500)));
    assert!(matches!(
        block_on(client.versions("slow.ext")),
        Err(CallError::Run { .. })
    ));
    assert!(fake.logs("fake-registry: slow.ext was dropped"));
}

#[test]
fn calls_that_share_files_are_refused() {
    let fake = Listening::start(&[]);
    let verify = r#"{"contract":1,"operation":"verify","path":"/etc/passwd","file":{"name":"a","url":"https://x/a","sha256":"ab","size":1}}"#;
    assert_eq!(
        invalid_why(&fake.raw("verify", verify)),
        "verify reads files shared with the interface, which a call over HTTP can't share"
    );
    assert_eq!(
        invalid_why(&fake.raw("versions", verify)),
        "the interface was called for `versions` but the request is for `verify`"
    );
}

#[test]
fn another_contract_is_named() {
    let fake = Listening::start(&[]);
    let answer = fake.raw(
        "signals",
        r#"{"contract":2,"operation":"signals","ids":[]}"#,
    );
    assert_eq!(
        invalid_why(&answer),
        "the request is for contract 2, but this registry interface speaks contract 1"
    );
}

#[test]
fn a_panic_is_a_crash() {
    let fake = Listening::start(&[]);
    assert_eq!(
        block_on(fake.client().versions("panic.ext")).unwrap_err(),
        CallError::Crashed {
            status: "HTTP 500 Internal Server Error".into(),
            stderr: "the registry panicked".into(),
        }
    );
}
