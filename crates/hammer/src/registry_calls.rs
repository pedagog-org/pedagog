//! `hammer registries versions | lock | signals`: a registry's answers, from
//! the logged-in instance (so they're the ones its builds use), or from the
//! registry's interface run here (`--local`, or no instance logged in).

use pedagog_registry::v1::{
    Client, ContainerRunner, Context, Locked, Note, Signal, Target, Version, Wanted,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::manage::Api;
use crate::segment;

/// Where a registry's calls go.
pub enum Via {
    /// The instance's api, at `host`.
    Instance { api: Api, host: String },
    /// The interface's image, run here by `engine` (podman or docker).
    Local {
        engine: String,
        image: String,
        why: WhyLocal,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WhyLocal {
    /// `--local` or `--image`.
    Asked,
    NoInstance,
}

/// Which way to go: the instance when logged in to one, unless asked
/// otherwise.
pub fn choose<S>(local: bool, session: Option<S>) -> Result<S, WhyLocal> {
    match session {
        _ if local => Err(WhyLocal::Asked),
        Some(session) => Ok(session),
        None => Err(WhyLocal::NoInstance),
    }
}

/// `PEDAGOG_ENGINE`, or podman, as the contract's container runner picks.
pub fn engine() -> String {
    std::env::var("PEDAGOG_ENGINE").unwrap_or_else(|_| "podman".into())
}

impl Via {
    /// Which way a call went, for its errors.
    pub fn named(&self, registry: &str) -> String {
        match self {
            Via::Instance { host, .. } => format!("{registry} on the instance at {host}"),
            Via::Local { engine, image, why } => {
                let because = match why {
                    WhyLocal::Asked => "",
                    WhyLocal::NoInstance => ", since no instance is logged in",
                };
                format!("{registry} run locally ({engine}, {image}{because})")
            }
        }
    }

    pub fn versions(&self, registry: &str, id: &str) -> Result<Vec<Version>, String> {
        let answer: VersionsAnswer = self.call(
            registry,
            "versions",
            serde_json::json!({ "id": id }),
            |client| async move {
                Ok(VersionsAnswer {
                    versions: client.versions(id).await?,
                })
            },
        )?;
        Ok(answer.versions)
    }

    pub fn lock(
        &self,
        registry: &str,
        wanted: &[Wanted],
        context: &Context,
    ) -> Result<LockAnswer, String> {
        self.call(
            registry,
            "lock",
            serde_json::json!({ "wanted": wanted, "context": context }),
            |client| async move {
                let lock = client.lock(wanted, context).await?;
                Ok(LockAnswer {
                    locked: lock.locked,
                    notes: lock.notes,
                    instance_targets: Vec::new(),
                })
            },
        )
    }

    pub fn signals(&self, registry: &str, ids: &[String]) -> Result<Vec<Signal>, String> {
        let answer: SignalsAnswer = self.call(
            registry,
            "signals",
            serde_json::json!({ "ids": ids }),
            |client| async move {
                Ok(SignalsAnswer {
                    signals: client.signals(ids).await?,
                })
            },
        )?;
        Ok(answer.signals)
    }

    /// `operation` through the api (`body`), or `local` on the interface run
    /// here; errors name which.
    fn call<T, F>(
        &self,
        registry: &str,
        operation: &str,
        body: serde_json::Value,
        local: impl FnOnce(Client<ContainerRunner>) -> F,
    ) -> Result<T, String>
    where
        T: DeserializeOwned,
        F: Future<Output = Result<T, pedagog_registry::v1::CallError>>,
    {
        let answer = match self {
            Via::Instance { api, .. } => api
                .post(
                    &format!("/registries/{}/{operation}", segment(registry)),
                    &body,
                )
                .and_then(|answer| {
                    serde_json::from_value(answer)
                        .map_err(|e| format!("the api's answer doesn't read: {e}"))
                }),
            Via::Local { engine, image, .. } => {
                let client = Client::new(ContainerRunner::with_engine(engine, image));
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| e.to_string())
                    .and_then(|runtime| runtime.block_on(local(client)).map_err(|e| e.to_string()))
            }
        };
        answer.map_err(|e| format!("{}: {e}", self.named(registry)))
    }
}

#[derive(Deserialize)]
struct VersionsAnswer {
    versions: Vec<Version>,
}

/// A lock, the interface's notes on it, and the targets the instance
/// builds for (none when run here).
#[derive(Deserialize)]
pub struct LockAnswer {
    pub locked: Vec<Locked>,
    #[serde(default)]
    pub notes: Vec<Note>,
    #[serde(default)]
    pub instance_targets: Vec<Target>,
}

#[derive(Deserialize)]
struct SignalsAnswer {
    signals: Vec<Signal>,
}

/// Both, when `--target` names none.
pub const DEFAULT_TARGETS: [Target; 2] = [Target::LinuxX64, Target::LinuxArm64];

/// The targets to lock for: those asked for, or both.
pub fn targets(asked: &[String]) -> Vec<Target> {
    if asked.is_empty() {
        DEFAULT_TARGETS.to_vec()
    } else {
        asked.iter().map(|t| t.as_str().into()).collect()
    }
}

/// What to say about the targets a lock was for: both when none were asked
/// for, and the instance's target if it leaves it out.
pub fn target_notes(defaulted: bool, locked_for: &[Target], instance: &[Target]) -> Vec<String> {
    let mut notes = Vec::new();
    if defaulted {
        let names: Vec<&str> = locked_for.iter().map(|t| t.as_str()).collect();
        notes.push(format!("locking for {}", names.join(" and ")));
    }
    notes.extend(
        instance
            .iter()
            .filter(|t| !locked_for.contains(t))
            .map(|t| format!("warning: this instance runs {t}; this lock has no files for it")),
    );
    notes
}

/// A registry's notes on a lock, as warning lines:
/// `note: [<label> ]<package>: <text>`, or `note: <text>` when about no one
/// package, with the text's later lines indented under its first.
pub fn note_lines(notes: &[Note]) -> Vec<String> {
    notes
        .iter()
        .flat_map(|note| {
            let about = match (&note.label, &note.id) {
                (Some(label), Some(id)) => format!("{label} {id}: "),
                (None, Some(id)) => format!("{id}: "),
                _ => String::new(),
            };
            // Later lines line up under the first's text.
            note.text.lines().enumerate().map(move |(n, line)| {
                if n == 0 {
                    format!("note: {about}{line}")
                } else {
                    format!("      {line}")
                }
            })
        })
        .collect()
}

pub fn versions_lines(versions: &[Version]) -> Vec<String> {
    if versions.is_empty() {
        return vec!["no versions".to_owned()];
    }
    versions
        .iter()
        .map(|v| {
            let mut line = v.version.clone();
            if v.prerelease {
                line.push_str(" (pre-release)");
            }
            if !v.targets.is_empty() {
                let targets: Vec<&str> = v.targets.iter().map(|t| t.as_str()).collect();
                line.push_str(&format!("  {}", targets.join(", ")));
            }
            if let Some(licence) = &v.licence {
                line.push_str(&format!("  {licence}"));
            }
            for (what, range) in &v.requires {
                line.push_str(&format!("  {what} {range}"));
            }
            line
        })
        .collect()
}

pub fn lock_lines(locked: &[Locked]) -> Vec<String> {
    locked
        .iter()
        .flat_map(|p| {
            let why = if p.requested { "asked for" } else { "needed" };
            let mut lines = vec![format!("{}@{} ({why})", p.id, p.version)];
            if !p.depends.is_empty() {
                lines.push(format!("  needs  {}", p.depends.join(", ")));
            }
            for (target, file) in &p.files {
                let d = &file.download;
                lines.push(format!(
                    "  {target}  {}  {} bytes  sha256 {}",
                    d.url, d.size, d.sha256
                ));
            }
            lines
        })
        .collect()
}

pub fn signals_lines(signals: &[Signal]) -> Vec<String> {
    if signals.is_empty() {
        return vec!["nothing to say".to_owned()];
    }
    signals
        .iter()
        .map(|s| {
            let mut line = match &s.version {
                Some(version) => format!("{}@{version}: {}", s.id, s.kind),
                None => format!("{}: {}", s.id, s.kind),
            };
            if let Some(replacement) = &s.replacement {
                line.push_str(&format!(", use {replacement}"));
            }
            if let Some(note) = &s.note {
                line.push_str(&format!(" ({note})"));
            }
            line
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    use super::*;

    #[test]
    fn the_instance_unless_local_or_logged_out() {
        assert_eq!(choose(false, Some("session")), Ok("session"));
        assert_eq!(choose(true, Some("session")), Err(WhyLocal::Asked));
        assert_eq!(choose(false, None::<&str>), Err(WhyLocal::NoInstance));
        assert_eq!(choose(true, None::<&str>), Err(WhyLocal::Asked));
    }

    /// An api answering one request with `status` and `body`; the request's
    /// first line and body come back on the channel.
    fn one_answer(status: &str, body: &str) -> (String, mpsc::Receiver<(String, String)>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let reply = format!(
            "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream);
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut length = 0;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                if header.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut request = vec![0; length];
            reader.read_exact(&mut request).unwrap();
            reader.get_mut().write_all(reply.as_bytes()).unwrap();
            tx.send((first.trim().to_owned(), String::from_utf8(request).unwrap()))
                .unwrap();
        });
        (host, rx)
    }

    fn instance(host: &str) -> Via {
        Via::Instance {
            api: Api::new(host, "token".into()).unwrap(),
            host: host.to_owned(),
        }
    }

    #[test]
    fn logged_in_calls_go_to_the_instances_route() {
        let (host, seen) = one_answer(
            "200 OK",
            r#"{"locked": [{"id": "a.b", "version": "1", "requested": true, "files": {}}],
                "notes": [{"id": "a.b", "text": "c.d isn't on Open VSX, so it's left out of this pack"}],
                "instance_targets": ["linux-arm64"]}"#,
        );
        let wanted = [Wanted {
            id: "a.b".into(),
            version: "1".into(),
        }];
        let context = Context {
            targets: vec![Target::LinuxArm64],
            requires: [("vscode".into(), "1.127.0".into())].into(),
            missing: [(
                "ms-python.vscode-pylance".into(),
                pedagog_registry::v1::Missing {
                    why: "Microsoft licenses Pylance only for its own VS Code.".into(),
                    remedy: None,
                },
            )]
            .into(),
        };
        let answer = instance(&host).lock("open-vsx", &wanted, &context).unwrap();
        assert_eq!(answer.locked[0].id, "a.b");
        assert_eq!(answer.instance_targets, [Target::LinuxArm64]);
        assert_eq!(
            note_lines(&answer.notes),
            ["note: a.b: c.d isn't on Open VSX, so it's left out of this pack"]
        );
        let (line, body) = seen.recv().unwrap();
        assert_eq!(line, "POST /api/registries/open-vsx/lock HTTP/1.1");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["wanted"][0]["version"], "1");
        assert_eq!(body["context"]["requires"]["vscode"], "1.127.0");
        assert_eq!(
            body["context"]["missing"]["ms-python.vscode-pylance"]["why"],
            "Microsoft licenses Pylance only for its own VS Code.",
            "what the recipes say the registry lacks goes with the lock"
        );

        let (host, seen) = one_answer("200 OK", r#"{"versions": [{"version": "2"}]}"#);
        let versions = instance(&host).versions("open-vsx", "a.b").unwrap();
        assert_eq!(versions_lines(&versions), ["2"]);
        assert_eq!(
            seen.recv().unwrap().0,
            "POST /api/registries/open-vsx/versions HTTP/1.1"
        );
    }

    #[test]
    fn an_instances_refusal_names_the_instance() {
        let (host, _) = one_answer(
            "409 Conflict",
            r#"{"error": "open-vsx is off on this instance: ask an admin to turn it on"}"#,
        );
        let error = instance(&host).signals("open-vsx", &[]).unwrap_err();
        assert_eq!(
            error,
            format!(
                "open-vsx on the instance at {host}: open-vsx is off on this instance: ask an admin to turn it on"
            )
        );
    }

    /// An engine standing in for podman: it records its arguments in
    /// `args`, then answers with `answer` (no single quotes) or fails.
    #[cfg(unix)]
    fn fake_engine(name: &str, answer: Option<&str>) -> (String, std::path::PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("hammer-engine-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let args = dir.join("args");
        let reply = match answer {
            Some(answer) => format!("cat > /dev/null\necho '{answer}'"),
            None => "echo 'Error: no such image' >&2\nexit 125".to_owned(),
        };
        let script = dir.join("engine");
        std::fs::write(
            &script,
            format!("#!/bin/sh\necho \"$@\" > '{}'\n{reply}\n", args.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        (script.display().to_string(), args)
    }

    #[cfg(unix)]
    #[test]
    fn local_calls_run_the_interfaces_image() {
        let (engine, args) = fake_engine(
            "ok",
            Some(
                r#"{"contract":1,"ok":{"signals":[{"id":"a.b","kind":"deprecated","replacement":"c.d"}]}}"#,
            ),
        );
        let local = Via::Local {
            engine,
            image: "localhost/registry-open-vsx:dev".into(),
            why: WhyLocal::Asked,
        };
        let signals = local.signals("open-vsx", &["a.b".into()]).unwrap();
        assert_eq!(signals_lines(&signals), ["a.b: deprecated, use c.d"]);
        assert_eq!(
            std::fs::read_to_string(args).unwrap().trim(),
            "run --rm -i localhost/registry-open-vsx:dev signals"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_local_lock_shows_the_interfaces_notes() {
        let (engine, args) = fake_engine(
            "notes",
            Some(
                r#"{"contract":1,"ok":{"locked":[{"id":"ms-python.python","version":"2026.14.0","requested":true,"files":{}}],"notes":[{"id":"ms-python.python","text":"Open VSX has no ms-python.vscode-pylance, so this pack goes without it"},{"text":"about the whole lock"}]}}"#,
            ),
        );
        let local = Via::Local {
            engine,
            image: "localhost/registry-open-vsx:dev".into(),
            why: WhyLocal::Asked,
        };
        let wanted = [Wanted {
            id: "ms-python.python".into(),
            version: "2026.14.0".into(),
        }];
        let answer = local
            .lock("open-vsx", &wanted, &Context::default())
            .unwrap();
        assert_eq!(
            note_lines(&answer.notes),
            [
                "note: ms-python.python: Open VSX has no ms-python.vscode-pylance, so this pack goes without it",
                "note: about the whole lock",
            ]
        );
        assert!(answer.instance_targets.is_empty());
        assert!(
            std::fs::read_to_string(args)
                .unwrap()
                .trim()
                .ends_with(" lock")
        );

        let (engine, _) = fake_engine("no-notes", Some(r#"{"contract":1,"ok":{"locked":[]}}"#));
        let older = Via::Local {
            engine,
            image: "localhost/registry-open-vsx:old".into(),
            why: WhyLocal::Asked,
        };
        let answer = older
            .lock("open-vsx", &wanted, &Context::default())
            .unwrap();
        assert!(
            note_lines(&answer.notes).is_empty(),
            "an interface from before notes"
        );
    }

    #[test]
    fn notes_name_what_the_package_is_and_indent_their_later_lines() {
        let pack = Note {
            id: Some("ms-python.python".into()),
            label: Some("extension pack".into()),
            text: "ms-python.vscode-pylance is left out.\n\
                   Open VSX doesn't have it: Microsoft licenses Pylance only for its own VS Code.\n\
                   For the same features, add detachhead.basedpyright (open source, on Open VSX)."
                .into(),
        };
        assert_eq!(
            note_lines(&[pack]),
            [
                "note: extension pack ms-python.python: ms-python.vscode-pylance is left out.",
                "      Open VSX doesn't have it: Microsoft licenses Pylance only for its own VS Code.",
                "      For the same features, add detachhead.basedpyright (open source, on Open VSX).",
            ]
        );
    }

    #[test]
    fn both_targets_by_default_and_a_warning_for_one_the_instance_runs() {
        let both = targets(&[]);
        assert_eq!(both, [Target::LinuxX64, Target::LinuxArm64]);
        assert_eq!(
            target_notes(true, &both, &[Target::LinuxArm64]),
            ["locking for linux-x64 and linux-arm64"]
        );
        let x64 = targets(&["linux-x64".into()]);
        assert_eq!(x64, [Target::LinuxX64]);
        assert_eq!(
            target_notes(false, &x64, &[Target::LinuxArm64]),
            ["warning: this instance runs linux-arm64; this lock has no files for it"]
        );
        assert!(target_notes(false, &x64, &[Target::LinuxX64]).is_empty());
        assert!(
            target_notes(false, &x64, &[]).is_empty(),
            "run here, or the instance can't say: nothing to compare with"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_local_failure_says_it_ran_locally_and_why() {
        let (engine, _) = fake_engine("fails", None);
        let local = Via::Local {
            engine: engine.clone(),
            image: "ghcr.io/x/registry-open-vsx@sha256:aa".into(),
            why: WhyLocal::NoInstance,
        };
        let error = local.versions("open-vsx", "a.b").unwrap_err();
        assert!(
            error.starts_with(&format!(
                "open-vsx run locally ({engine}, ghcr.io/x/registry-open-vsx@sha256:aa, \
                 since no instance is logged in): the registry interface crashed"
            )),
            "{error}"
        );
        assert!(error.contains("no such image"), "{error}");
    }

    #[test]
    fn answers_read_as_lines() {
        let version: Version = serde_json::from_value(serde_json::json!({
            "version": "2025.7.0", "prerelease": true, "licence": "MIT",
            "targets": ["linux-arm64", "linux-x64"], "requires": {"vscode": "^1.90.0"},
        }))
        .unwrap();
        assert_eq!(
            versions_lines(&[version]),
            ["2025.7.0 (pre-release)  linux-arm64, linux-x64  MIT  vscode ^1.90.0"]
        );
        let locked: Locked = serde_json::from_value(serde_json::json!({
            "id": "ms-python.debugpy", "version": "2025.6.0", "requested": false,
            "depends": ["ms-python.python"],
            "files": {"linux-x64": {"name": "d.vsix",
                "url": "https://x/d.vsix", "sha256": "ab", "size": 3}},
        }))
        .unwrap();
        assert_eq!(
            lock_lines(&[locked]),
            [
                "ms-python.debugpy@2025.6.0 (needed)",
                "  needs  ms-python.python",
                "  linux-x64  https://x/d.vsix  3 bytes  sha256 ab",
            ]
        );
        assert_eq!(signals_lines(&[]), ["nothing to say"]);
        assert_eq!(versions_lines(&[]), ["no versions"]);
    }
}
