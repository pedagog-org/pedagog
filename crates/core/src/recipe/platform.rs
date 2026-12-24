use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use super::primitives::{Ingredient, OsId, ParamHook, ParamVal, deserialize_one_or_many};
use super::submission::RelPath;

/// The `workspace` param naming the folder submitted from a session, relative
/// to `/home/student/workspace` (`.` for all of it).
pub const SUBMISSION_DIR: &str = "submission_dir";

#[derive(Debug, Deserialize)]
pub struct PlatformRecipe {
    pub platform: PlatformKind,
    #[serde(deserialize_with = "deserialize_one_or_many")]
    pub os: Vec<OsId>,
    pub hooks: PlatformHookDefs,
    #[serde(default)]
    pub ingredients: Vec<Ingredient>,
    /// What it offers packages, for registries' `{platform.<key>}`
    /// (`vscode: "1.127.0"`).
    #[serde(default)]
    pub provides: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PlatformKind {
    /// A code-server session; submissions come from the session workspace.
    Workspace,
    /// No session; submissions are uploaded files or archives.
    Upload,
}

impl PlatformKind {
    pub fn as_str(&self) -> &str {
        match self {
            PlatformKind::Workspace => "workspace",
            PlatformKind::Upload => "upload",
        }
    }

    /// Whether this kind runs a session, and so needs an entrypoint.
    pub fn has_session(&self) -> bool {
        matches!(self, PlatformKind::Workspace)
    }
}

impl TryFrom<String> for PlatformKind {
    type Error = String;

    fn try_from(s: String) -> Result<Self, Self::Error> {
        match s.as_str() {
            "workspace" => Ok(PlatformKind::Workspace),
            "upload" => Ok(PlatformKind::Upload),
            other => {
                let kinds = ["workspace", "upload"];
                let help = match crate::recipe::problem::closest(other, &kinds) {
                    Some(near) => {
                        format!("did you mean `{near}`? (the kinds are `workspace` and `upload`)")
                    }
                    None => "write `workspace` or `upload`".to_owned(),
                };
                Err(crate::recipe::problem::problem(
                    &format!("unknown platform kind {other:?}"),
                    &help,
                ))
            }
        }
    }
}

impl<'de> Deserialize<'de> for PlatformKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        PlatformKind::try_from(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl std::fmt::Display for PlatformKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `submission_dir`, when resolved, must stay inside the workspace.
pub fn check_submission_dir(params: &HashMap<String, ParamVal>) -> Result<(), String> {
    match params.get(SUBMISSION_DIR) {
        Some(ParamVal::Str(dir)) if dir != "." => {
            RelPath::try_from(dir.trim_end_matches('/').to_owned())
                .map(|_| ())
                .map_err(|e| format!("{SUBMISSION_DIR}: {e}"))
        }
        _ => Ok(()),
    }
}

#[derive(Debug, Deserialize)]
pub struct PlatformHookDefs {
    pub build: ParamHook,
    /// Exec-form argv; each item is interpolated with the platform params.
    /// Empty for kinds without a session.
    #[serde(default)]
    pub entrypoint: Vec<String>,
    /// Interpolated like `entrypoint`, then parsed as non-zero port numbers.
    #[serde(default)]
    pub ports: Vec<String>,
}

// ---- PlatformSpec -----------------------------------------------------------

/// Platform kind + assignment-provided param overrides.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlatformSpec {
    pub kind: PlatformKind,
    #[serde(default)]
    pub params: HashMap<String, ParamVal>,
}
