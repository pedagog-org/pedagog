//! Every operation through `serve` and the process runner, against the fake
//! registry interface (src/bin/fake-registry.rs).

// The helpers below panic like the tests do.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

use pedagog_registry::v1::{
    CallError, Client, Context, Error, Note, ProcessRunner, SignalKind, Target, Verified, Wanted,
};

fn block_on<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(future)
}

fn fake() -> Client<ProcessRunner> {
    Client::process(env!("CARGO_BIN_EXE_fake-registry"))
}

fn misbehaving(how: &str) -> Client<ProcessRunner> {
    Client::new(ProcessRunner::new(env!("CARGO_BIN_EXE_fake-registry")).env("FAKE_REGISTRY", how))
}

fn context(targets: &[Target], vscode: &str) -> Context {
    Context {
        targets: targets.to_vec(),
        requires: [("vscode".into(), vscode.into())].into(),
        missing: Default::default(),
    }
}

fn ok_ext() -> Vec<Wanted> {
    vec![Wanted {
        id: "ok.ext".into(),
        version: "1.0.0".into(),
    }]
}

/// A scratch folder of its own for each test.
fn scratch(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("pedagog-registry-{name}-{}", std::process::id()))
}

#[test]
fn versions() {
    block_on(async {
        let versions = fake().versions("ok.ext").await.unwrap();
        assert_eq!(versions.len(), 2);
        assert_eq!(versions[0].version, "1.0.0");
        assert_eq!(versions[0].licence.as_deref(), Some("MIT"));
        assert_eq!(versions[0].targets, [Target::LinuxArm64, Target::LinuxX64]);
        assert_eq!(versions[0].requires["vscode"], "^1.90.0");
        assert!(versions[1].prerelease);
        assert_eq!(
            versions[1].targets,
            [Target::Any, Target::Other("linux-riscv64".into())]
        );
    });
}

#[test]
fn lock_includes_dependencies_per_target() {
    block_on(async {
        let lock = fake()
            .lock(
                &ok_ext(),
                &context(&[Target::LinuxArm64, Target::LinuxX64], "1.127.0"),
            )
            .await
            .unwrap();
        let [ok, dep] = lock.locked.as_slice() else {
            panic!("{lock:?}");
        };
        assert!(ok.requested);
        assert_eq!(ok.depends, ["dep.ext"]);
        assert_eq!(
            ok.files.keys().collect::<Vec<_>>(),
            [&Target::LinuxArm64, &Target::LinuxX64]
        );
        let arm = &ok.files[&Target::LinuxArm64];
        assert_eq!(arm.name, "ok.ext-1.0.0@linux-arm64.vsix");
        let provenance = arm.provenance.as_ref().unwrap();
        assert_eq!(provenance.kind, "fake-signature");
        assert_eq!(provenance.key.as_deref(), Some("fake-key-1"));
        assert_eq!(provenance.signature.as_ref().unwrap().size, 7);

        assert!(!dep.requested);
        assert_eq!(dep.licence, None);
        let any = &dep.files[&Target::Any];
        assert_eq!(any.provenance, None, "unsigned");
        assert_eq!(any.download.url, "https://fake.example/dep.ext-0.1.0.vsix");

        assert_eq!(
            lock.notes,
            [Note {
                id: Some("ok.ext".into()),
                label: Some("pack".into()),
                text: "gone.ext isn't in this registry, so it's left out".into(),
            }]
        );
    });
}

#[test]
fn verify_passes_files_by_path() {
    block_on(async {
        let lock = fake()
            .lock(&ok_ext(), &context(&[Target::LinuxX64], "1.127.0"))
            .await
            .unwrap();
        let file = &lock.locked[0].files[&Target::LinuxX64];
        let dir = scratch("verify");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(&file.name);
        std::fs::write(&path, "contents").unwrap();
        let signature = dir.join("good.sig");
        std::fs::write(&signature, "signed:contents").unwrap();
        let bad = dir.join("bad.sig");
        std::fs::write(&bad, "signed:something else").unwrap();

        assert_eq!(
            fake().verify(file, &path, Some(&signature)).await.unwrap(),
            Verified::Matches {
                key: Some("fake-key-1".into())
            }
        );
        assert!(matches!(
            fake().verify(file, &path, Some(&bad)).await.unwrap(),
            Verified::Mismatch { why } if why.contains("doesn't match")
        ));
        assert!(matches!(
            fake().verify(file, &dir.join("missing.vsix"), Some(&signature)).await,
            Err(CallError::Registry(Error::Invalid { why })) if why.contains("missing.vsix")
        ));
        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn signals() {
    block_on(async {
        let signals = fake()
            .signals(&["old.ext".into(), "fine.ext".into(), "odd.ext".into()])
            .await
            .unwrap();
        assert_eq!(signals.len(), 2);
        assert_eq!(signals[0].kind, SignalKind::Deprecated);
        assert_eq!(signals[0].replacement.as_deref(), Some("new.ext"));
        assert_eq!(signals[1].kind, SignalKind::Other("quarantined".into()));
        assert_eq!(signals[1].version.as_deref(), Some("1.0.0"));
    });
}

#[test]
fn each_error_kind_comes_back() {
    block_on(async {
        assert_eq!(
            fake().versions("nope").await.unwrap_err(),
            CallError::Registry(Error::NotFound {
                what: "nope".into()
            })
        );
        assert_eq!(
            fake().versions("flaky.ext").await.unwrap_err(),
            CallError::Registry(Error::Unavailable {
                why: "rate limited".into(),
                retry_after: Some(30)
            })
        );
        assert!(matches!(
            fake()
                .lock(&ok_ext(), &context(&[Target::LinuxX64], "1.0.0"))
                .await,
            Err(CallError::Registry(Error::Incompatible { .. }))
        ));
        assert!(matches!(
            fake().lock(&ok_ext(), &context(&[Target::Other("linux-riscv64".into())], "1.127.0")).await,
            Err(CallError::Registry(Error::Incompatible { why })) if why == "ok.ext has no file for linux-riscv64"
        ));
    });
}

#[test]
fn an_operation_that_disagrees_with_the_request_is_invalid() {
    block_on(async {
        let client =
            Client::new(ProcessRunner::new(env!("CARGO_BIN_EXE_fake-registry")).arg("signals"));
        assert!(matches!(
            client.versions("ok.ext").await,
            Err(CallError::Registry(Error::Invalid { why })) if why.contains("`signals`")
        ));
    });
}

#[test]
fn a_crash_is_a_clear_error() {
    block_on(async {
        let error = misbehaving("crash").signals(&[]).await.unwrap_err();
        assert!(
            matches!(&error, CallError::Crashed { stderr, .. } if stderr == "fake-registry: crashing on purpose"),
            "{error:?}"
        );
        assert!(
            error
                .to_string()
                .starts_with("the registry interface crashed (")
        );
    });
}

#[test]
fn garbage_is_a_clear_error() {
    block_on(async {
        let error = misbehaving("garbage").signals(&[]).await.unwrap_err();
        assert!(
            matches!(&error, CallError::Garbled { why, .. } if why.contains("this is not json")),
            "{error:?}"
        );
    });
}

#[test]
fn another_contract_is_named() {
    block_on(async {
        assert_eq!(
            misbehaving("contract-2").signals(&[]).await.unwrap_err(),
            CallError::Contract { ours: 1, theirs: 2 }
        );
    });
}

#[test]
fn a_large_request_to_a_chatty_interface_doesnt_stall() {
    // Both are past a pipe's buffer, so writing all of one before reading the
    // other leaves each side waiting on the other.
    let ids: Vec<String> = (0..20_000).map(|n| format!("quiet-{n:05}.ext")).collect();
    block_on(async {
        let answered = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            misbehaving("chatty").signals(&ids),
        )
        .await
        .expect("the call stalled");
        assert_eq!(answered.unwrap(), vec![]);
    });
}
