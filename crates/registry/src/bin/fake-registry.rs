//! A registry interface for the tests. `FAKE_REGISTRY` makes it misbehave:
//! `crash`, `garbage`, `contract-2`, or `chatty` (a megabyte of log before
//! reading its request). `versions` of `slow.ext` takes a minute
//! and logs `fake-registry: slow.ext was dropped` if dropped first; of
//! `panic.ext` it panics.

use std::collections::BTreeMap;
use std::path::Path;

use pedagog_registry::v1::{
    self, Context, Download, Error, File, Lock, Locked, Note, Opaque, Provenance, Registry, Signal,
    SignalKind, Target, Verified, Version, Wanted,
};

struct Fake;

/// Logs when the call holding it is dropped before it finishes.
struct Unfinished(bool);

impl Drop for Unfinished {
    fn drop(&mut self) {
        if !self.0 {
            eprintln!("fake-registry: slow.ext was dropped");
        }
    }
}

fn file(name: &str, provenance: Option<Provenance>) -> File {
    File {
        name: name.into(),
        download: Download {
            url: format!("https://fake.example/{name}"),
            sha256: "0".repeat(64),
            size: 42,
        },
        provenance,
    }
}

fn signed(name: &str) -> Provenance {
    Provenance {
        kind: "fake-signature".into(),
        key: Some("fake-key-1".into()),
        signature: Some(Download {
            url: format!("https://fake.example/{name}.sig"),
            sha256: "1".repeat(64),
            size: 7,
        }),
        data: Opaque::new(&BTreeMap::from([("scheme", "prefix")])).unwrap_or_default(),
    }
}

impl Registry for Fake {
    async fn versions(&self, id: &str) -> Result<Vec<Version>, Error> {
        match id {
            "ok.ext" => Ok(vec![
                Version {
                    version: "1.0.0".into(),
                    prerelease: false,
                    licence: Some("MIT".into()),
                    targets: vec![Target::LinuxArm64, Target::LinuxX64],
                    requires: [("vscode".into(), "^1.90.0".into())].into(),
                },
                Version {
                    version: "2.0.0-pre".into(),
                    prerelease: true,
                    licence: None,
                    targets: vec![Target::Any, Target::Other("linux-riscv64".into())],
                    requires: BTreeMap::new(),
                },
            ]),
            "slow.ext" => {
                let mut unfinished = Unfinished(false);
                tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                unfinished.0 = true;
                Ok(vec![])
            }
            #[allow(clippy::panic)]
            "panic.ext" => panic!("panicking on purpose"),
            "flaky.ext" => Err(Error::Unavailable {
                why: "rate limited".into(),
                retry_after: Some(30),
            }),
            _ => Err(Error::NotFound { what: id.into() }),
        }
    }

    /// `ok.ext`'s pack also names `gone.ext`, which it leaves out with a note,
    /// giving the context's reason when it has one.
    async fn lock(&self, wanted: &[Wanted], context: &Context) -> Result<Lock, Error> {
        if context.requires.get("vscode").map(String::as_str) == Some("1.0.0") {
            return Err(Error::Incompatible {
                why: "ok.ext 1.0.0 needs vscode ^1.90.0".into(),
            });
        }
        let mut locked = Vec::new();
        for want in wanted {
            if want.id != "ok.ext" || want.version != "1.0.0" {
                return Err(Error::NotFound {
                    what: format!("{}@{}", want.id, want.version),
                });
            }
            let mut files = BTreeMap::new();
            for target in &context.targets {
                match target {
                    Target::LinuxArm64 | Target::LinuxX64 => {
                        let name = format!("ok.ext-1.0.0@{target}.vsix");
                        files.insert(target.clone(), file(&name, Some(signed(&name))));
                    }
                    _ => {
                        return Err(Error::Incompatible {
                            why: format!("ok.ext has no file for {target}"),
                        });
                    }
                }
            }
            locked.push(Locked {
                id: "ok.ext".into(),
                version: "1.0.0".into(),
                requested: true,
                licence: Some("MIT".into()),
                depends: vec!["dep.ext".into()],
                files,
            });
        }
        let mut notes = Vec::new();
        if !locked.is_empty() {
            locked.push(Locked {
                id: "dep.ext".into(),
                version: "0.1.0".into(),
                requested: false,
                licence: None,
                depends: vec![],
                files: [(Target::Any, file("dep.ext-0.1.0.vsix", None))].into(),
            });
            let text = match context.missing.get("gone.ext") {
                Some(missing) => format!("gone.ext is left out: {}", missing.why),
                None => "gone.ext isn't in this registry, so it's left out".into(),
            };
            notes.push(Note {
                id: Some("ok.ext".into()),
                label: Some("pack".into()),
                text,
            });
        }
        Ok(Lock { locked, notes })
    }

    /// A signature here is `signed:` and then the file's contents.
    async fn verify(
        &self,
        file: &File,
        path: &Path,
        signature: Option<&Path>,
    ) -> Result<Verified, Error> {
        let read = |path: &Path| {
            std::fs::read_to_string(path).map_err(|e| Error::Invalid {
                why: format!("{}: {e}", path.display()),
            })
        };
        let contents = read(path)?;
        let Some(provenance) = &file.provenance else {
            return Err(Error::Invalid {
                why: format!("{} has no provenance", file.name),
            });
        };
        let data: BTreeMap<String, String> = provenance.data.read()?;
        if data.get("scheme").map(String::as_str) != Some("prefix") {
            return Err(Error::Invalid {
                why: "unknown scheme".into(),
            });
        }
        let Some(signature) = signature else {
            return Err(Error::Invalid {
                why: "no signature given".into(),
            });
        };
        if read(signature)? == format!("signed:{contents}") {
            Ok(Verified::Matches {
                key: provenance.key.clone(),
            })
        } else {
            Ok(Verified::Mismatch {
                why: format!("{}'s signature doesn't match it", file.name),
            })
        }
    }

    async fn signals(&self, ids: &[String]) -> Result<Vec<Signal>, Error> {
        Ok(ids
            .iter()
            .filter_map(|id| match id.as_str() {
                "old.ext" => Some(Signal {
                    id: id.clone(),
                    kind: SignalKind::Deprecated,
                    version: None,
                    replacement: Some("new.ext".into()),
                    note: Some("use new.ext".into()),
                }),
                "odd.ext" => Some(Signal {
                    id: id.clone(),
                    kind: SignalKind::Other("quarantined".into()),
                    version: Some("1.0.0".into()),
                    replacement: None,
                    note: None,
                }),
                _ => None,
            })
            .collect())
    }
}

fn main() {
    match std::env::var("FAKE_REGISTRY").as_deref() {
        Ok("crash") => {
            eprintln!("fake-registry: crashing on purpose");
            std::process::exit(3);
        }
        Ok("garbage") => println!("this is not json"),
        Ok("contract-2") => println!(r#"{{"contract":2,"answer":{{}}}}"#),
        Ok("chatty") => {
            for n in 0..16_384 {
                eprintln!("fake-registry: chatter line {n:05} before reading the request");
            }
            v1::serve(Fake)
        }
        _ => v1::serve(Fake),
    }
}
