use std::fmt;

use serde::{Deserialize, Serialize};

/// What a registry answers when it can't do what was asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Error {
    /// No such package or version.
    NotFound { what: String },
    /// It exists, but not for this context (a target, a VS Code version).
    Incompatible { why: String },
    /// The registry upstream is down or limiting us; try again later.
    Unavailable {
        why: String,
        /// Seconds to wait, when upstream says.
        #[serde(default)]
        retry_after: Option<u64>,
    },
    /// The request doesn't make sense.
    Invalid { why: String },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound { what } => write!(f, "not found: {what}"),
            Error::Incompatible { why } => write!(f, "incompatible: {why}"),
            Error::Unavailable {
                why,
                retry_after: Some(seconds),
            } => write!(f, "unavailable: {why} (retry after {seconds} s)"),
            Error::Unavailable { why, .. } => write!(f, "unavailable: {why}"),
            Error::Invalid { why } => write!(f, "invalid: {why}"),
        }
    }
}

impl std::error::Error for Error {}

/// Why a call to a registry interface failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallError {
    /// The registry answered with an error.
    Registry(Error),
    /// The interface couldn't be started or given its request.
    Run { why: String },
    /// It exited unsuccessfully: it crashed rather than answer.
    Crashed { status: String, stderr: String },
    /// It exited successfully but its answer doesn't read.
    Garbled { why: String, stderr: String },
    /// It speaks another contract version.
    Contract { ours: u32, theirs: u32 },
}

impl fmt::Display for CallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CallError::Registry(error) => write!(f, "the registry says {error}"),
            CallError::Run { why } => write!(f, "couldn't run the registry interface: {why}"),
            CallError::Crashed { status, stderr } => {
                write!(f, "the registry interface crashed ({status})")?;
                stderr_tail(f, stderr)
            }
            CallError::Garbled { why, stderr } => {
                write!(f, "the registry interface's answer doesn't read: {why}")?;
                stderr_tail(f, stderr)
            }
            CallError::Contract { ours, theirs } => write!(
                f,
                "the registry interface speaks contract {theirs}, but this Pedagog speaks contract {ours}"
            ),
        }
    }
}

fn stderr_tail(f: &mut fmt::Formatter<'_>, stderr: &str) -> fmt::Result {
    if stderr.trim().is_empty() {
        Ok(())
    } else {
        write!(f, "; its log ends:\n{}", stderr.trim_end())
    }
}

impl std::error::Error for CallError {}

impl From<Error> for CallError {
    fn from(error: Error) -> Self {
        CallError::Registry(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn errors_are_tagged_by_kind() {
        assert_eq!(
            serde_json::to_value(Error::Unavailable {
                why: "rate limited".into(),
                retry_after: Some(30)
            })
            .unwrap(),
            json!({ "kind": "unavailable", "why": "rate limited", "retry_after": 30 })
        );
        assert_eq!(
            serde_json::from_value::<Error>(json!({ "kind": "not-found", "what": "a@1" })).unwrap(),
            Error::NotFound { what: "a@1".into() }
        );
        assert_eq!(
            serde_json::from_value::<Error>(json!({ "kind": "unavailable", "why": "down" }))
                .unwrap(),
            Error::Unavailable {
                why: "down".into(),
                retry_after: None
            }
        );
    }

    #[test]
    fn errors_read_as_sentences() {
        assert_eq!(
            Error::Unavailable {
                why: "rate limited".into(),
                retry_after: Some(30)
            }
            .to_string(),
            "unavailable: rate limited (retry after 30 s)"
        );
        assert_eq!(
            CallError::Contract { ours: 1, theirs: 2 }.to_string(),
            "the registry interface speaks contract 2, but this Pedagog speaks contract 1"
        );
        assert_eq!(
            CallError::Crashed {
                status: "exit status: 101".into(),
                stderr: "thread 'main' panicked\n".into()
            }
            .to_string(),
            "the registry interface crashed (exit status: 101); its log ends:\nthread 'main' panicked"
        );
    }
}
