use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use super::primitives::{
    Ingredient, OsId, ParamVal, Step, ToolchainId, ToolchainRef, Version, deserialize_one_or_many,
};
use super::yank::{Clearance, Yank};

#[derive(Debug, Deserialize)]
pub struct ToolchainRecipe {
    pub id: ToolchainId,
    pub version: Version,
    #[serde(deserialize_with = "deserialize_one_or_many")]
    pub os: Vec<OsId>,
    #[serde(default)]
    pub params: HashMap<String, ParamVal>,
    #[serde(default)]
    pub steps: Vec<Step>,
    /// Optional extras an assignment may select, with the versions known to be
    /// compatible with this toolchain, e.g. `gdb: ["14", "15"]`.
    #[serde(default)]
    pub addons: BTreeMap<ToolchainId, Vec<Version>>,
    /// Toolchains this one needs installed first, with the versions it accepts,
    /// e.g. `python: ["3.11", "3.12"]`.
    #[serde(default)]
    pub requires: BTreeMap<ToolchainId, Vec<Version>>,
    /// Whether this version installs side by side with other versions of the
    /// same toolchain. Two versions in one image require it on every version.
    #[serde(default)]
    pub coexist: bool,
    #[serde(default)]
    pub ingredients: Vec<Ingredient>,
    /// Yanks of this version; they leave out `versions`.
    #[serde(default)]
    pub yanked: Vec<Yank>,
    #[serde(default)]
    pub cleared: Vec<Clearance>,
    /// What to use instead when it's yanked.
    #[serde(default)]
    pub alternatives: Vec<ToolchainRef>,
}

impl ToolchainRecipe {
    pub fn tc(&self) -> ToolchainRef {
        ToolchainRef {
            id: self.id.clone(),
            version: self.version.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addons_parse_grouped_by_id() {
        let yaml = "id: gcc\nversion: \"13\"\nos: ubuntu-22\naddons:\n  gdb: [\"14\", \"15\"]\n  valgrind: [\"3\"]\n";
        let tc: ToolchainRecipe = serde_yaml::from_str(yaml).unwrap();
        let gdb: Vec<&str> = tc.addons[&ToolchainId::try_from("gdb".to_owned()).unwrap()]
            .iter()
            .map(Version::as_str)
            .collect();
        assert_eq!(gdb, ["14", "15"]);
        assert_eq!(tc.addons.len(), 2);
        assert!(!tc.coexist);
    }

    #[test]
    fn yanks_clearances_and_alternatives_parse() {
        let yaml = "id: python\nversion: \"3.8\"\nos: ubuntu-22\nyanked:\n  - { reason: end-of-life, note: no more fixes, since: 2026-12-19 }\ncleared:\n  - { signal: licence-changed, value: PSF-2.0, since: 2026-12-19, by: rconde }\nalternatives: [python:3.12]\n";
        let tc: ToolchainRecipe = serde_yaml::from_str(yaml).unwrap();
        assert_eq!(tc.yanked.len(), 1);
        assert_eq!(tc.cleared[0].value, "PSF-2.0");
        assert_eq!(tc.alternatives[0].to_string(), "python:3.12");
        assert_eq!(tc.tc().to_string(), "python:3.8");
        let plain: ToolchainRecipe =
            serde_yaml::from_str("id: gcc\nversion: \"13\"\nos: ubuntu-22\n").unwrap();
        assert!(
            plain.yanked.is_empty() && plain.cleared.is_empty() && plain.alternatives.is_empty()
        );
    }

    #[test]
    fn requires_parse_like_addons_and_default_to_none() {
        let yaml = "id: pedagog-c-cpp\nversion: \"1\"\nos: ubuntu-22\nrequires: { python: [\"3.11\", \"3.12\"], pedagog-pytest: [\"3\"] }\n";
        let tc: ToolchainRecipe = serde_yaml::from_str(yaml).unwrap();
        let python: Vec<&str> = tc.requires[&ToolchainId::try_from("python".to_owned()).unwrap()]
            .iter()
            .map(Version::as_str)
            .collect();
        assert_eq!(python, ["3.11", "3.12"]);
        assert_eq!(tc.requires.len(), 2);
        let plain: ToolchainRecipe =
            serde_yaml::from_str("id: gcc\nversion: \"13\"\nos: ubuntu-22\n").unwrap();
        assert!(plain.requires.is_empty());
        let list = "id: x\nversion: \"1\"\nos: ubuntu-22\nrequires: [python:3.12]\n";
        assert!(serde_yaml::from_str::<ToolchainRecipe>(list).is_err());
    }

    #[test]
    fn old_list_form_addons_are_rejected() {
        let yaml = "id: gcc\nversion: \"13\"\nos: ubuntu-22\naddons:\n  - gdb:14\n";
        assert!(serde_yaml::from_str::<ToolchainRecipe>(yaml).is_err());
    }
}
