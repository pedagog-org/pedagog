//! `hammer registries`: the package registries on the logged-in instance
//! (admins only): list them, and turn them on, up and off.

use pedagog_core::api::registries::{RegistryChanged, RegistryState, RegistryView};

use crate::manage::Api;
use crate::segment;

/// `K=V` from `--env`.
pub fn parse_env(s: &str) -> Result<(String, String), String> {
    match s.split_once('=') {
        Some((key, value)) if !key.is_empty() => Ok((key.to_owned(), value.to_owned())),
        _ => Err(format!("{s:?} isn't K=V")),
    }
}

fn read<T: serde::de::DeserializeOwned>(v: serde_json::Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| format!("the api's answer doesn't read: {e}"))
}

pub fn list(api: &Api) -> Result<Vec<String>, String> {
    let registries: Vec<RegistryView> = read(api.get("/registries")?)?;
    Ok(list_lines(&registries))
}

pub fn enable(
    api: &Api,
    id: &str,
    image: Option<String>,
    env: Vec<(String, String)>,
) -> Result<Vec<String>, String> {
    let mut vars = serde_json::Map::new();
    for (key, value) in env {
        if vars.insert(key.clone(), value.into()).is_some() {
            return Err(format!("--env {key} is given twice"));
        }
    }
    let body = serde_json::json!({ "image": image, "env": vars });
    let changed = read(api.post(&format!("/registries/{}/enable", segment(id)), &body)?)?;
    Ok(changed_lines("enabled", &changed))
}

pub fn upgrade(api: &Api, id: &str) -> Result<Vec<String>, String> {
    let changed = read(api.post(
        &format!("/registries/{}/upgrade", segment(id)),
        &serde_json::json!({}),
    )?)?;
    Ok(changed_lines("upgraded", &changed))
}

pub fn disable(api: &Api, id: &str) -> Result<Vec<String>, String> {
    let changed = read(api.post(
        &format!("/registries/{}/disable", segment(id)),
        &serde_json::json!({}),
    )?)?;
    Ok(changed_lines("disabled", &changed))
}

/// What to do next about a registry, if anything.
fn hint(r: &RegistryView) -> Option<String> {
    match r.state {
        RegistryState::Failed => Some(format!(
            "fix what failed, then `hammer registries enable {}` to start it again",
            r.id
        )),
        _ if r.update_available => Some(format!(
            "`hammer registries upgrade {}` runs the recipes' image",
            r.id
        )),
        _ => None,
    }
}

fn detail(r: &RegistryView) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(image) = &r.image {
        lines.push(format!("  image    {image}"));
    }
    if let Some(recipes) = &r.recipes_image
        && r.image.as_ref() != Some(recipes)
    {
        lines.push(format!("  recipes  {recipes}"));
    }
    if let Some(at) = &r.enabled_at {
        let by = r
            .enabled_by
            .as_deref()
            .map(|by| format!(" by {by}"))
            .unwrap_or_default();
        lines.push(format!("  enabled  {at}{by}"));
    }
    for (key, value) in &r.env {
        lines.push(format!("  env      {key}={value}"));
    }
    lines.extend(hint(r).map(|h| format!("  {h}")));
    lines
}

pub fn list_lines(registries: &[RegistryView]) -> Vec<String> {
    if registries.is_empty() {
        return vec!["the recipes define no registries".to_owned()];
    }
    let width = registries.iter().map(|r| r.id.len()).max().unwrap_or(0);
    registries
        .iter()
        .flat_map(|r| {
            let mut lines = vec![format!("{:width$}  {}", r.id, r.status())];
            lines.extend(detail(r));
            lines
        })
        .collect()
}

pub fn changed_lines(did: &str, changed: &RegistryChanged) -> Vec<String> {
    let r = &changed.registry;
    let mut lines = vec![format!("{} {did}: {}", r.id, r.status())];
    lines.extend(detail(r));
    lines.extend(changed.warnings.iter().map(|w| format!("warning: {w}")));
    if r.state == RegistryState::Starting {
        lines.push("`hammer registries list` shows when it's ready".to_owned());
    }
    lines
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const OLD: &str = "ghcr.io/pedagog-org/registry-open-vsx:0.1.0@sha256:aa";
    const NEW: &str = "ghcr.io/pedagog-org/registry-open-vsx:0.2.0@sha256:bb";

    fn off() -> RegistryView {
        RegistryView {
            id: "open-vsx".into(),
            state: RegistryState::Off,
            reason: None,
            image: None,
            env: BTreeMap::new(),
            enabled_at: None,
            enabled_by: None,
            recipes_image: Some(NEW.into()),
            in_recipes: true,
            update_available: false,
        }
    }

    fn on(state: RegistryState) -> RegistryView {
        RegistryView {
            state,
            image: Some(OLD.into()),
            env: BTreeMap::from([("OPEN_VSX_URL".into(), "http://replay".into())]),
            enabled_at: Some("2026-12-20T15:00:00Z".into()),
            enabled_by: Some("root@ufl.edu".into()),
            update_available: true,
            ..off()
        }
    }

    #[test]
    fn env_is_k_equals_v() {
        assert_eq!(
            parse_env("OPEN_VSX_URL=http://x?a=b"),
            Ok(("OPEN_VSX_URL".into(), "http://x?a=b".into()))
        );
        assert_eq!(parse_env("EMPTY="), Ok(("EMPTY".into(), String::new())));
        assert!(parse_env("=x").is_err());
        assert!(parse_env("NOVALUE").is_err());
    }

    #[test]
    fn the_list_says_where_each_registry_is_and_what_to_do() {
        let mut pypi = off();
        pypi.id = "pypi".into();
        pypi.recipes_image = None;
        assert_eq!(
            list_lines(&[on(RegistryState::Ready), pypi]),
            [
                "open-vsx  ready, update available",
                &format!("  image    {OLD}"),
                &format!("  recipes  {NEW}"),
                "  enabled  2026-12-20T15:00:00Z by root@ufl.edu",
                "  env      OPEN_VSX_URL=http://replay",
                "  `hammer registries upgrade open-vsx` runs the recipes' image",
                "pypi      off",
            ]
        );
        assert_eq!(list_lines(&[]), ["the recipes define no registries"]);
    }

    #[test]
    fn a_failure_says_why_and_how_to_try_again() {
        let mut failed = on(RegistryState::Failed);
        failed.reason = Some("its image can't be pulled: not found".into());
        let lines = list_lines(&[failed]);
        assert_eq!(
            lines[0],
            "open-vsx  failed: its image can't be pulled: not found, update available"
        );
        assert!(
            lines
                .last()
                .unwrap()
                .contains("`hammer registries enable open-vsx`")
        );
    }

    #[test]
    fn enabling_shows_the_warnings_and_where_to_look() {
        let mut starting = on(RegistryState::Starting);
        starting.image = Some(NEW.into());
        starting.update_available = false;
        starting.env.clear();
        let lines = changed_lines(
            "enabled",
            &RegistryChanged {
                registry: starting,
                warnings: vec!["host rules aren't enforced yet".into()],
            },
        );
        assert_eq!(
            lines,
            [
                "open-vsx enabled: starting",
                &format!("  image    {NEW}"),
                "  enabled  2026-12-20T15:00:00Z by root@ufl.edu",
                "warning: host rules aren't enforced yet",
                "`hammer registries list` shows when it's ready",
            ]
        );
        let disabled = changed_lines(
            "disabled",
            &RegistryChanged {
                registry: off(),
                warnings: Vec::new(),
            },
        );
        assert_eq!(
            disabled,
            ["open-vsx disabled: off", &format!("  recipes  {NEW}")]
        );
    }
}
