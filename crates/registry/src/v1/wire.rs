//! The JSON that crosses stdin and stdout. Users of the crate never see it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Context, Error, File, Signal, Version, Wanted};

/// Read first, so another contract's request or answer is named as such
/// rather than failing to parse.
#[derive(Deserialize)]
pub(crate) struct Head {
    pub contract: Option<u32>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Request {
    pub contract: u32,
    #[serde(flatten)]
    pub operation: Operation,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "kebab-case")]
pub(crate) enum Operation {
    Versions {
        id: String,
    },
    Lock {
        wanted: Vec<Wanted>,
        context: Context,
    },
    Verify {
        file: File,
        /// Where the interface sees the downloaded file.
        path: PathBuf,
        #[serde(default)]
        signature: Option<PathBuf>,
    },
    Signals {
        ids: Vec<String>,
    },
}

impl Operation {
    pub fn name(&self) -> &'static str {
        match self {
            Operation::Versions { .. } => "versions",
            Operation::Lock { .. } => "lock",
            Operation::Verify { .. } => "verify",
            Operation::Signals { .. } => "signals",
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Response<T> {
    pub contract: u32,
    #[serde(flatten)]
    pub outcome: Outcome<T>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Outcome<T> {
    Ok(T),
    Error(Error),
}

// Answers are objects, so later contracts can add fields beside the lists.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Versions {
    pub versions: Vec<Version>,
}

// `lock` answers a `super::Lock`.

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Signals {
    pub signals: Vec<Signal>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::v1::{CONTRACT, Target};
    use serde_json::json;

    #[test]
    fn requests_carry_the_contract_and_operation() {
        let request = Request {
            contract: CONTRACT,
            operation: Operation::Lock {
                wanted: vec![Wanted {
                    id: "a".into(),
                    version: "1".into(),
                }],
                context: Context {
                    targets: vec![Target::LinuxArm64, Target::Any],
                    requires: [("python".into(), "3.12".into())].into(),
                    missing: Default::default(),
                },
            },
        };
        let value = serde_json::to_value(&request).unwrap();
        assert_eq!(
            value,
            json!({
                "contract": 1,
                "operation": "lock",
                "wanted": [{ "id": "a", "version": "1" }],
                "context": { "targets": ["linux-arm64", "any"], "requires": { "python": "3.12" } },
            })
        );
        assert_eq!(serde_json::from_value::<Request>(value).unwrap(), request);
    }

    #[test]
    fn lock_answers_with_and_without_notes() {
        let old: Response<crate::v1::Lock> =
            serde_json::from_value(json!({ "contract": 1, "ok": { "locked": [] } })).unwrap();
        let Outcome::Ok(old) = old.outcome else {
            panic!("an interface from before notes");
        };
        assert!(old.notes.is_empty());

        // How clients from before notes read the answer.
        #[derive(Deserialize)]
        struct BeforeNotes {
            locked: Vec<crate::v1::Locked>,
        }
        let new: Response<BeforeNotes> = serde_json::from_value(json!({
            "contract": 1,
            "ok": { "locked": [], "notes": [{ "id": "a.b", "text": "c.d is left out" }] },
        }))
        .unwrap();
        assert!(matches!(new.outcome, Outcome::Ok(BeforeNotes { locked }) if locked.is_empty()));
    }

    #[test]
    fn responses_are_ok_or_error() {
        let ok = Response {
            contract: CONTRACT,
            outcome: Outcome::Ok(Signals { signals: vec![] }),
        };
        assert_eq!(
            serde_json::to_value(&ok).unwrap(),
            json!({ "contract": 1, "ok": { "signals": [] } })
        );
        let error: Response<Signals> = serde_json::from_value(json!({
            "contract": 1, "error": { "kind": "invalid", "why": "no" }
        }))
        .unwrap();
        assert!(matches!(
            error.outcome,
            Outcome::Error(Error::Invalid { .. })
        ));
    }
}
