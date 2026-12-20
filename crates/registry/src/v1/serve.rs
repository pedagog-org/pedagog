use std::io::{Read, Write};

use super::wire::{self, Head, Operation, Outcome, Request, Response};
use super::{CONTRACT, Error, Registry};

/// Answers one request: reads it from stdin, writes the answer to stdout and
/// logs to stderr, on a single-threaded tokio runtime. Exits 0 whenever an
/// answer was written, errors included; a panic in the registry exits
/// non-zero.
#[cfg(not(feature = "listen"))]
pub fn serve(registry: impl Registry) -> ! {
    once(registry, std::env::args().nth(1))
}

/// Answers one request: reads it from stdin, writes the answer to stdout and
/// logs to stderr, on a single-threaded tokio runtime. Exits 0 whenever an
/// answer was written, errors included; a panic in the registry exits
/// non-zero.
///
/// With the argument `listen`, answers over HTTP until stopped instead:
/// `POST /v1/<operation>` takes and answers the same JSON, and `GET /ready`
/// says it's up. `PEDAGOG_LISTEN` is the address (default `0.0.0.0:8080`),
/// `PEDAGOG_CALL_DEADLINE` each call's time limit in seconds (default 15);
/// a call past it is dropped. `verify` is refused, since it reads files
/// shared with the interface.
#[cfg(feature = "listen")]
pub fn serve(registry: impl Registry + Send + Sync + 'static) -> ! {
    let operation = std::env::args().nth(1);
    if operation.as_deref() == Some("listen") {
        super::listen::listen(registry)
    }
    once(registry, operation)
}

fn once(registry: impl Registry, operation: Option<String>) -> ! {
    let mut input = String::new();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let answer = match (std::io::stdin().read_to_string(&mut input), runtime) {
        (Ok(_), Ok(runtime)) => runtime.block_on(respond(&registry, operation.as_deref(), &input)),
        (Err(e), _) => written(Err(Error::Invalid {
            why: format!("couldn't read the request: {e}"),
        })),
        (_, Err(e)) => written(Err(Error::Invalid {
            why: format!("couldn't start a runtime: {e}"),
        })),
    };
    let mut stdout = std::io::stdout().lock();
    let sent = stdout
        .write_all(answer.as_bytes())
        .and_then(|()| stdout.write_all(b"\n"))
        .and_then(|()| stdout.flush());
    match sent {
        Ok(()) => std::process::exit(0),
        Err(e) => {
            eprintln!("registry: couldn't write the answer: {e}");
            std::process::exit(1)
        }
    }
}

/// The answer to one request; `argv` is the operation the interface was
/// called for, if any.
pub(crate) async fn respond<R: Registry>(registry: &R, argv: Option<&str>, input: &str) -> String {
    let answer = answer(registry, argv, input).await;
    if let Err(error) = &answer {
        eprintln!("registry: {error}");
    }
    written(answer)
}

pub(crate) fn written(answer: Result<serde_json::Value, Error>) -> String {
    let response = Response {
        contract: CONTRACT,
        outcome: match answer {
            Ok(value) => Outcome::Ok(value),
            Err(error) => Outcome::Error(error),
        },
    };
    serde_json::to_string(&response).unwrap_or_else(|e| {
        eprintln!("registry: couldn't write the answer: {e}");
        format!(
            r#"{{"contract":{CONTRACT},"error":{{"kind":"invalid","why":"the registry couldn't write its answer"}}}}"#
        )
    })
}

async fn answer<R: Registry>(
    registry: &R,
    argv: Option<&str>,
    input: &str,
) -> Result<serde_json::Value, Error> {
    let unreadable = |e: serde_json::Error| Error::Invalid {
        why: format!("the request doesn't read: {e}"),
    };
    let head: Head = serde_json::from_str(input).map_err(unreadable)?;
    match head.contract {
        Some(CONTRACT) => {}
        Some(other) => {
            return Err(Error::Invalid {
                why: format!(
                    "the request is for contract {other}, but this registry interface speaks contract {CONTRACT}"
                ),
            });
        }
        None => {
            return Err(Error::Invalid {
                why: "the request names no contract".into(),
            });
        }
    }
    let Request { operation, .. } = serde_json::from_str(input).map_err(unreadable)?;
    if let Some(argv) = argv
        && argv != operation.name()
    {
        return Err(Error::Invalid {
            why: format!(
                "the interface was called for `{argv}` but the request is for `{}`",
                operation.name()
            ),
        });
    }
    eprintln!("registry: {}", operation.name());
    let value = match operation {
        Operation::Versions { id } => serde_json::to_value(wire::Versions {
            versions: registry.versions(&id).await?,
        }),
        Operation::Lock { wanted, context } => serde_json::to_value(wire::Lock {
            locked: registry.lock(&wanted, &context).await?,
        }),
        Operation::Verify {
            file,
            path,
            signature,
        } => serde_json::to_value(registry.verify(&file, &path, signature.as_deref()).await?),
        Operation::Signals { ids } => serde_json::to_value(wire::Signals {
            signals: registry.signals(&ids).await?,
        }),
    };
    value.map_err(|e| Error::Invalid {
        why: format!("couldn't write the answer: {e}"),
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::*;
    use crate::v1::{Context, File, Locked, Signal, Verified, Version, Wanted, block_on};

    /// Answers `versions` and refuses everything else as unavailable.
    struct OneTrick;

    impl Registry for OneTrick {
        async fn versions(&self, id: &str) -> Result<Vec<Version>, Error> {
            if id != "a" {
                return Err(Error::NotFound { what: id.into() });
            }
            Ok(vec![Version {
                version: "1.0.0".into(),
                prerelease: false,
                licence: None,
                targets: vec![],
                requires: Default::default(),
            }])
        }

        async fn lock(&self, _: &[Wanted], _: &Context) -> Result<Vec<Locked>, Error> {
            Err(Error::Unavailable {
                why: "down".into(),
                retry_after: Some(5),
            })
        }

        async fn verify(&self, _: &File, _: &Path, _: Option<&Path>) -> Result<Verified, Error> {
            Err(Error::Unavailable {
                why: "down".into(),
                retry_after: None,
            })
        }

        async fn signals(&self, _: &[String]) -> Result<Vec<Signal>, Error> {
            Err(Error::Unavailable {
                why: "down".into(),
                retry_after: None,
            })
        }
    }

    fn respond_json(argv: Option<&str>, input: &str) -> Value {
        serde_json::from_str(&block_on(respond(&OneTrick, argv, input))).unwrap()
    }

    #[test]
    fn answers_carry_the_contract() {
        let answer = respond_json(
            Some("versions"),
            r#"{"contract":1,"operation":"versions","id":"a"}"#,
        );
        assert_eq!(answer["contract"], 1);
        assert_eq!(answer["ok"]["versions"][0]["version"], "1.0.0");
    }

    #[test]
    fn registry_errors_are_answers() {
        assert_eq!(
            respond_json(None, r#"{"contract":1,"operation":"versions","id":"b"}"#),
            json!({ "contract": 1, "error": { "kind": "not-found", "what": "b" } })
        );
        assert_eq!(
            respond_json(
                None,
                r#"{"contract":1,"operation":"lock","wanted":[],"context":{"targets":[]}}"#
            )["error"],
            json!({ "kind": "unavailable", "why": "down", "retry_after": 5 })
        );
    }

    fn invalid_why(answer: Value) -> String {
        assert_eq!(answer["error"]["kind"], "invalid", "{answer}");
        answer["error"]["why"].as_str().unwrap().to_owned()
    }

    #[test]
    fn another_contract_is_named() {
        let why = invalid_why(respond_json(
            None,
            r#"{"contract":2,"operation":"whatever","new":true}"#,
        ));
        assert_eq!(
            why,
            "the request is for contract 2, but this registry interface speaks contract 1"
        );
        let why = invalid_why(respond_json(None, r#"{"operation":"versions","id":"a"}"#));
        assert_eq!(why, "the request names no contract");
    }

    #[test]
    fn the_operation_must_agree_with_the_arguments() {
        let why = invalid_why(respond_json(
            Some("lock"),
            r#"{"contract":1,"operation":"versions","id":"a"}"#,
        ));
        assert_eq!(
            why,
            "the interface was called for `lock` but the request is for `versions`"
        );
    }

    #[test]
    fn unreadable_requests_are_invalid() {
        let why = invalid_why(respond_json(None, "not json"));
        assert!(why.starts_with("the request doesn't read"), "{why}");
        let why = invalid_why(respond_json(None, r#"{"contract":1,"operation":"fly"}"#));
        assert!(why.contains("fly"), "{why}");
    }
}
