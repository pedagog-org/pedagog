use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::de::DeserializeOwned;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::wire::{self, Head, Operation, Outcome, Request, Response};
use super::{CONTRACT, CallError, Context, File, Locked, Signal, Verified, Version, Wanted};

/// Calls a registry interface, one operation per run.
pub struct Client<R> {
    runner: R,
}

impl Client<ProcessRunner> {
    /// An interface run as a process on this machine.
    pub fn process(program: impl Into<PathBuf>) -> Self {
        Client::new(ProcessRunner::new(program))
    }
}

impl Client<ContainerRunner> {
    /// An interface's image, run by `PEDAGOG_ENGINE` (podman by default).
    pub fn container(image: impl Into<String>) -> Self {
        Client::new(ContainerRunner::new(image))
    }
}

impl<R: Runner> Client<R> {
    pub fn new(runner: R) -> Self {
        Client { runner }
    }

    pub async fn versions(&self, id: &str) -> Result<Vec<Version>, CallError> {
        let answer: wire::Versions = self
            .call(Operation::Versions { id: id.into() }, &[])
            .await?;
        Ok(answer.versions)
    }

    pub async fn lock(
        &self,
        wanted: &[Wanted],
        context: &Context,
    ) -> Result<Vec<Locked>, CallError> {
        let operation = Operation::Lock {
            wanted: wanted.to_vec(),
            context: context.clone(),
        };
        let answer: wire::Lock = self.call(operation, &[]).await?;
        Ok(answer.locked)
    }

    /// Checks the file downloaded to `path` (and its signature, if apart)
    /// against `file`'s provenance. Both are shared with the interface read-only.
    pub async fn verify(
        &self,
        file: &File,
        path: &Path,
        signature: Option<&Path>,
    ) -> Result<Verified, CallError> {
        let mut shared = Vec::new();
        let path = self.share("file", path, &mut shared)?;
        let signature = signature
            .map(|signature| self.share("signature", signature, &mut shared))
            .transpose()?;
        let operation = Operation::Verify {
            file: file.clone(),
            path,
            signature,
        };
        self.call(operation, &shared).await
    }

    pub async fn signals(&self, ids: &[String]) -> Result<Vec<Signal>, CallError> {
        let answer: wire::Signals = self
            .call(Operation::Signals { ids: ids.to_vec() }, &[])
            .await?;
        Ok(answer.signals)
    }

    /// Shares a file's folder as `role` and says where the interface sees it.
    fn share(
        &self,
        role: &str,
        local: &Path,
        shared: &mut Vec<Shared>,
    ) -> Result<PathBuf, CallError> {
        let local = std::path::absolute(local).map_err(|e| CallError::Run {
            why: format!("{}: {e}", local.display()),
        })?;
        let (Some(folder), Some(name)) = (local.parent(), local.file_name()) else {
            return Err(CallError::Run {
                why: format!("{} isn't a file", local.display()),
            });
        };
        let seen_as = self.runner.seen_as(role, folder);
        let path = seen_as.join(name);
        shared.push(Shared {
            local: folder.to_owned(),
            seen_as,
        });
        Ok(path)
    }

    async fn call<T: DeserializeOwned>(
        &self,
        operation: Operation,
        shared: &[Shared],
    ) -> Result<T, CallError> {
        let name = operation.name();
        let request = serde_json::to_vec(&Request {
            contract: CONTRACT,
            operation,
        })
        .map_err(|e| CallError::Run {
            why: format!("couldn't write the request: {e}"),
        })?;
        let output = self
            .runner
            .run(&Call {
                operation: name,
                stdin: &request,
                shared,
            })
            .await
            .map_err(|e| CallError::Run { why: e.to_string() })?;
        let stderr = tail(&output.stderr);
        if !output.success {
            return Err(CallError::Crashed {
                status: output.status,
                stderr,
            });
        }
        let garbled = |why: String| CallError::Garbled {
            why,
            stderr: stderr.clone(),
        };
        let head: Head = serde_json::from_slice(&output.stdout)
            .map_err(|e| garbled(format!("{e} in {}", excerpt(&output.stdout))))?;
        match head.contract {
            Some(CONTRACT) => {}
            Some(theirs) => {
                return Err(CallError::Contract {
                    ours: CONTRACT,
                    theirs,
                });
            }
            None => return Err(garbled("it names no contract".into())),
        }
        let response: Response<T> =
            serde_json::from_slice(&output.stdout).map_err(|e| garbled(e.to_string()))?;
        match response.outcome {
            Outcome::Ok(answer) => Ok(answer),
            Outcome::Error(error) => Err(CallError::Registry(error)),
        }
    }
}

/// How a registry interface is run: a local process, a container, or one
/// that listens over HTTP.
pub trait Runner {
    /// Where the interface sees a local folder shared with it as `role`.
    fn seen_as(&self, role: &str, local: &Path) -> PathBuf;

    fn run(&self, call: &Call<'_>) -> impl Future<Output = io::Result<Output>> + Send;
}

/// One call to a registry interface.
pub struct Call<'a> {
    pub operation: &'a str,
    pub stdin: &'a [u8],
    /// Folders the interface reads, shared read-only.
    pub shared: &'a [Shared],
}

pub struct Shared {
    pub local: PathBuf,
    pub seen_as: PathBuf,
}

pub struct Output {
    pub success: bool,
    /// How it ended, for messages (`exit status: 101`).
    pub status: String,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Runs `<program> [args…] <operation>` on this machine, which sees local
/// paths as they are.
pub struct ProcessRunner {
    program: PathBuf,
    args: Vec<String>,
    env: Vec<(String, String)>,
}

impl ProcessRunner {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        ProcessRunner {
            program: program.into(),
            args: Vec::new(),
            env: Vec::new(),
        }
    }

    /// An argument before the operation.
    pub fn arg(mut self, arg: impl Into<String>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }
}

impl Runner for ProcessRunner {
    fn seen_as(&self, _role: &str, local: &Path) -> PathBuf {
        local.to_owned()
    }

    async fn run(&self, call: &Call<'_>) -> io::Result<Output> {
        let mut command = Command::new(&self.program);
        command
            .args(&self.args)
            .arg(call.operation)
            .envs(self.env.iter().map(|(k, v)| (k, v)));
        run(command, call.stdin).await
    }
}

/// Runs `<engine> run --rm -i <image> <operation>`, sharing folders under
/// `/pedagog/verify/<role>`.
pub struct ContainerRunner {
    engine: String,
    image: String,
}

impl ContainerRunner {
    /// With the engine from `PEDAGOG_ENGINE`, or podman.
    pub fn new(image: impl Into<String>) -> Self {
        let engine = std::env::var("PEDAGOG_ENGINE").unwrap_or_else(|_| "podman".into());
        ContainerRunner::with_engine(engine, image)
    }

    pub fn with_engine(engine: impl Into<String>, image: impl Into<String>) -> Self {
        ContainerRunner {
            engine: engine.into(),
            image: image.into(),
        }
    }

    fn command(&self, call: &Call<'_>) -> io::Result<Command> {
        let mut command = Command::new(&self.engine);
        command.args(["run", "--rm", "-i"]);
        for shared in call.shared {
            let local = shared.local.to_string_lossy();
            // `-v` splits on colons.
            if local.contains(':') {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("can't share {local} with a container: it has a colon"),
                ));
            }
            command
                .arg("-v")
                .arg(format!("{local}:{}:ro", shared.seen_as.display()));
        }
        command.arg(&self.image).arg(call.operation);
        Ok(command)
    }
}

impl Runner for ContainerRunner {
    fn seen_as(&self, role: &str, _local: &Path) -> PathBuf {
        Path::new("/pedagog/verify").join(role)
    }

    async fn run(&self, call: &Call<'_>) -> io::Result<Output> {
        run(self.command(call)?, call.stdin).await
    }
}

/// Dropping the call kills the process.
async fn run(mut command: Command, stdin: &[u8]) -> io::Result<Output> {
    let program = command
        .as_std()
        .get_program()
        .to_string_lossy()
        .into_owned();
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| io::Error::new(e.kind(), format!("{program}: {e}")))?;
    // Written while the output is read: an interface that logs a pipe's worth
    // before reading would otherwise wait on us as we wait on it.
    let writer = child.stdin.take().map(|mut input| {
        let request = stdin.to_vec();
        tokio::spawn(async move {
            // An interface that exits without reading is judged by its answer.
            match input.write_all(&request).await {
                Err(e) if e.kind() != io::ErrorKind::BrokenPipe => Err(e),
                _ => Ok(()),
            }
        })
    });
    let output = child.wait_with_output().await?;
    if let Some(writer) = writer {
        writer.await.map_err(io::Error::other)??;
    }
    Ok(Output {
        success: output.status.success(),
        status: output.status.to_string(),
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

/// The end of an interface's log, for messages.
fn tail(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(20)..].join("\n")
}

fn excerpt(stdout: &[u8]) -> String {
    let text = String::from_utf8_lossy(stdout);
    let text = text.trim();
    match text.char_indices().nth(80) {
        Some((end, _)) => format!("{:?}…", &text[..end]),
        None => format!("{text:?}"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::v1::{Download, Error, Target, block_on};

    /// Answers every call with fixed output and remembers the requests.
    struct Canned {
        output: fn() -> Output,
        requests: Mutex<Vec<(String, serde_json::Value)>>,
    }

    impl Canned {
        fn new(output: fn() -> Output) -> Self {
            Canned {
                output,
                requests: Mutex::new(Vec::new()),
            }
        }
    }

    impl Runner for Canned {
        fn seen_as(&self, role: &str, _: &Path) -> PathBuf {
            Path::new("/seen").join(role)
        }

        async fn run(&self, call: &Call<'_>) -> io::Result<Output> {
            self.requests.lock().unwrap().push((
                call.operation.to_owned(),
                serde_json::from_slice(call.stdin).unwrap(),
            ));
            Ok((self.output)())
        }
    }

    fn answered(stdout: &str) -> Output {
        Output {
            success: true,
            status: "exit status: 0".into(),
            stdout: stdout.as_bytes().to_vec(),
            stderr: b"registry: signals\n".to_vec(),
        }
    }

    #[test]
    fn a_crash_is_named_with_its_log() {
        let client = Client::new(Canned::new(|| Output {
            success: false,
            status: "exit status: 101".into(),
            stdout: vec![],
            stderr: b"thread 'main' panicked at src/main.rs:1:1\n".to_vec(),
        }));
        assert_eq!(
            block_on(client.signals(&[])).unwrap_err(),
            CallError::Crashed {
                status: "exit status: 101".into(),
                stderr: "thread 'main' panicked at src/main.rs:1:1".into(),
            }
        );
    }

    #[test]
    fn garbage_is_named_with_an_excerpt() {
        let client = Client::new(Canned::new(|| answered("hello there")));
        let CallError::Garbled { why, stderr } = block_on(client.signals(&[])).unwrap_err() else {
            panic!("not garbled");
        };
        assert!(why.ends_with(r#"in "hello there""#), "{why}");
        assert_eq!(stderr, "registry: signals");

        let client = Client::new(Canned::new(|| answered(r#"{"ok":{"signals":[]}}"#)));
        assert!(matches!(
            block_on(client.signals(&[])),
            Err(CallError::Garbled { why, .. }) if why == "it names no contract"
        ));

        let client = Client::new(Canned::new(|| {
            answered(r#"{"contract":1,"ok":{"nope":1}}"#)
        }));
        assert!(matches!(
            block_on(client.signals(&[])),
            Err(CallError::Garbled { .. })
        ));
    }

    #[test]
    fn another_contract_is_named_before_reading_the_rest() {
        let client = Client::new(Canned::new(|| {
            answered(r#"{"contract":2,"result":{"whatever":"changed"}}"#)
        }));
        assert_eq!(
            block_on(client.signals(&[])).unwrap_err(),
            CallError::Contract { ours: 1, theirs: 2 }
        );
    }

    #[test]
    fn registry_errors_come_back_typed() {
        let client = Client::new(Canned::new(|| {
            answered(r#"{"contract":1,"error":{"kind":"incompatible","why":"needs vscode 1.99"}}"#)
        }));
        assert_eq!(
            block_on(client.versions("a")).unwrap_err(),
            CallError::Registry(Error::Incompatible {
                why: "needs vscode 1.99".into()
            })
        );
    }

    #[test]
    fn verify_passes_paths_as_the_runner_sees_them() {
        let client = Client::new(Canned::new(|| {
            answered(r#"{"contract":1,"ok":{"result":"matches","key":"k"}}"#)
        }));
        let file = File {
            name: "a.vsix".into(),
            download: Download {
                url: "https://example.org/a.vsix".into(),
                sha256: "ab".into(),
                size: 1,
            },
            provenance: None,
        };
        let verified = client.verify(
            &file,
            Path::new("/tmp/x/a.vsix"),
            Some(Path::new("/tmp/y/a.sigzip")),
        );
        let verified = block_on(verified).unwrap();
        assert_eq!(
            verified,
            Verified::Matches {
                key: Some("k".into())
            }
        );
        let requests = client.runner.requests.lock().unwrap();
        let (operation, request) = &requests[0];
        assert_eq!(operation, "verify");
        assert_eq!(request["path"], "/seen/file/a.vsix");
        assert_eq!(request["signature"], "/seen/signature/a.sigzip");
    }

    fn call<'a>(shared: &'a [Shared]) -> Call<'a> {
        Call {
            operation: "verify",
            stdin: b"{}",
            shared,
        }
    }

    #[test]
    fn containers_run_the_operation_with_folders_read_only() {
        let runner = ContainerRunner::with_engine("docker", "ghcr.io/x/registry:1@sha256:ab");
        assert_eq!(
            runner.seen_as("file", Path::new("/tmp/x")),
            Path::new("/pedagog/verify/file")
        );
        let shared = [Shared {
            local: "/tmp/x".into(),
            seen_as: "/pedagog/verify/file".into(),
        }];
        let command = runner.command(&call(&shared)).unwrap();
        assert_eq!(command.as_std().get_program(), "docker");
        let args: Vec<_> = command
            .as_std()
            .get_args()
            .map(|a| a.to_string_lossy())
            .collect();
        assert_eq!(
            args,
            [
                "run",
                "--rm",
                "-i",
                "-v",
                "/tmp/x:/pedagog/verify/file:ro",
                "ghcr.io/x/registry:1@sha256:ab",
                "verify"
            ]
        );
    }

    #[test]
    fn containers_refuse_folders_with_colons() {
        let runner = ContainerRunner::with_engine("podman", "img");
        let shared = [Shared {
            local: "/tmp/a:b".into(),
            seen_as: "/pedagog/verify/file".into(),
        }];
        let error = runner.command(&call(&shared)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn a_missing_program_is_a_run_error() {
        let client = Client::process("/nonexistent/registry-program");
        let context = Context {
            targets: vec![Target::Any],
            requires: Default::default(),
        };
        let error = block_on(client.lock(&[], &context)).unwrap_err();
        assert!(
            matches!(&error, CallError::Run { why } if why.contains("/nonexistent/registry-program")),
            "{error:?}"
        );
    }

    #[test]
    fn logs_are_cut_to_their_end() {
        let log: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        let tail = tail(log.as_bytes());
        assert!(tail.starts_with("line 11\n"), "{tail}");
        assert!(tail.ends_with("line 30"), "{tail}");
    }
}
