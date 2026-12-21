//! `/api/registries` (admins), and jobs' `/internal/registries` behind it;
//! jobs' `/internal/targets` for registry calls' locks.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// A registry the recipes define, as jobs reads it for the api.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecipeRegistry {
    pub id: String,
    /// The interface's image, pinned by digest; none when the recipe only
    /// builds it.
    pub image: Option<String>,
    /// The hosts its interface reaches (host rules), not enforced yet.
    #[serde(default)]
    pub network: Vec<String>,
}

/// jobs' `/internal/targets`: what the instance's nodes run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstanceTargets {
    pub targets: Vec<crate::recipe::primitives::Target>,
}

/// Where a registry is on this instance.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegistryState {
    Off,
    /// Its interface is rolling out, or waiting for its test call.
    Starting,
    Ready,
    Failed,
}

/// `GET /api/registries`: one registry, from the recipes or enabled here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryView {
    pub id: String,
    pub state: RegistryState,
    /// Why it failed.
    #[serde(default)]
    pub reason: Option<String>,
    /// The image it runs, when on.
    #[serde(default)]
    pub image: Option<String>,
    /// The interface's own variables, when on.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// When it was last enabled (RFC 3339).
    #[serde(default)]
    pub enabled_at: Option<String>,
    /// Who enabled it, by email.
    #[serde(default)]
    pub enabled_by: Option<String>,
    /// The recipes' image for it.
    #[serde(default)]
    pub recipes_image: Option<String>,
    /// The recipes define it (an enabled registry whose recipe is gone is
    /// still listed, so it can be disabled).
    pub in_recipes: bool,
    /// On, and the recipes name another digest: `upgrade` runs theirs.
    #[serde(default)]
    pub update_available: bool,
}

impl RegistryView {
    /// Its state in a few words: `ready, update available`, `failed: <why>`.
    pub fn status(&self) -> String {
        let mut status = match (self.state, &self.reason) {
            (RegistryState::Off, _) => "off".to_owned(),
            (RegistryState::Starting, _) => "starting".to_owned(),
            (RegistryState::Ready, _) => "ready".to_owned(),
            (RegistryState::Failed, Some(why)) => format!("failed: {why}"),
            (RegistryState::Failed, None) => "failed".to_owned(),
        };
        if self.update_available {
            status.push_str(", update available");
        }
        if !self.in_recipes {
            status.push_str(", not in the recipes");
        }
        status
    }
}

/// `POST /api/registries/<id>/enable`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnableRegistry {
    /// Instead of the recipes' image (a local build, say).
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// What `enable`, `upgrade` and `disable` did.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegistryChanged {
    pub registry: RegistryView,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(state: RegistryState) -> RegistryView {
        RegistryView {
            id: "open-vsx".into(),
            state,
            reason: None,
            image: None,
            env: BTreeMap::new(),
            enabled_at: None,
            enabled_by: None,
            recipes_image: None,
            in_recipes: true,
            update_available: false,
        }
    }

    #[test]
    fn a_status_says_what_needs_doing() {
        assert_eq!(view(RegistryState::Off).status(), "off");
        let mut failed = view(RegistryState::Failed);
        failed.reason = Some("the image can't be pulled".into());
        assert_eq!(failed.status(), "failed: the image can't be pulled");
        let mut ready = view(RegistryState::Ready);
        ready.update_available = true;
        assert_eq!(ready.status(), "ready, update available");
        ready.in_recipes = false;
        ready.update_available = false;
        assert_eq!(ready.status(), "ready, not in the recipes");
    }

    #[test]
    fn states_are_snake_case() {
        assert_eq!(
            serde_json::to_value(RegistryState::Starting).unwrap(),
            "starting"
        );
        let enable: EnableRegistry = serde_json::from_str("{}").unwrap();
        assert_eq!(enable, EnableRegistry::default());
    }
}
