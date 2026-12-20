//! Workspace-only blocks of `assignment.yml`: `session:` (how a session's pod
//! may reach out) and `snapshot:` (what a workspace snapshot leaves out). Parsed
//! and checked here; sessions enforce them.

use serde::Deserialize;

use super::network::NetworkSpec;
use super::submission::Patterns;

/// The `session:` block.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSpec {
    /// Egress from a running session; omitted, it denies all egress, whatever
    /// `environment.network` allows.
    #[serde(default)]
    pub network: NetworkSpec,
}

/// The `snapshot:` block. Rebuildable folders and OS clutter are always left
/// out; `exclude` (gitignore-style, as in `submission:`) leaves out more.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(try_from = "RawSnapshot")]
pub struct SnapshotRules {
    pub exclude: Patterns,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSnapshot {
    #[serde(default)]
    exclude: Vec<String>,
}

impl TryFrom<RawSnapshot> for SnapshotRules {
    type Error = String;

    fn try_from(raw: RawSnapshot) -> Result<Self, Self::Error> {
        Ok(SnapshotRules {
            exclude: Patterns::new(raw.exclude)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::network::EgressTarget;

    fn session(yaml: &str) -> Result<SessionSpec, String> {
        serde_yaml::from_str(yaml).map_err(|e| e.to_string())
    }

    fn snapshot(yaml: &str) -> Result<SnapshotRules, String> {
        serde_yaml::from_str(yaml).map_err(|e| e.to_string())
    }

    #[test]
    fn session_network_defaults_to_deny() {
        let s = session("{}").unwrap();
        assert!(matches!(s.network, NetworkSpec::Deny { allow } if allow.is_empty()));
    }

    #[test]
    fn session_network_takes_the_build_policys_entries() {
        let s = session(
            "network:\n  mode: deny\n  allow:\n    - host: '*.pypi.org'\n      ports: [443]\n    - cidr: 10.0.0.0/8\n",
        )
        .unwrap();
        let NetworkSpec::Deny { allow } = s.network else {
            panic!("deny expected")
        };
        assert!(matches!(allow[0].target, EgressTarget::Host(_)));
        assert!(matches!(allow[1].target, EgressTarget::Cidr(_)));
        assert!(matches!(
            session("network:\n  mode: allow\n").unwrap().network,
            NetworkSpec::Allow
        ));
    }

    #[test]
    fn bad_session_network_is_refused() {
        let err = session("network:\n  mode: allow\n  allow:\n    - host: a.com\n").unwrap_err();
        assert!(err.contains("mode: deny"), "{err}");
        let err = session("network:\n  mode: deny\n  allow:\n    - host: 10.0.0.1\n").unwrap_err();
        assert!(err.contains("cidr"), "{err}");
        let err = session("netwrok:\n  mode: deny\n").unwrap_err();
        assert!(err.contains("unknown field `netwrok`"), "{err}");
    }

    #[test]
    fn snapshot_exclude_defaults_to_nothing_more() {
        let s = snapshot("{}").unwrap();
        assert!(s.exclude.sources().is_empty());
        assert!(!s.exclude.matches("data/big.bin"));
    }

    #[test]
    fn snapshot_exclude_matches_like_submission_patterns() {
        let s = snapshot("exclude: ['*.bin', /scratch/, build/out]\n").unwrap();
        assert!(s.exclude.matches("data/big.bin"));
        assert!(s.exclude.matches("scratch/notes.txt"));
        assert!(!s.exclude.matches("src/scratch/notes.txt"), "anchored");
        assert!(s.exclude.matches("build/out/a.o"));
        assert!(!s.exclude.matches("src/main.py"));
    }

    #[test]
    fn bad_snapshot_rules_are_refused() {
        let err = snapshot("exclude: ['a[']\n").unwrap_err();
        assert!(err.contains("invalid pattern"), "{err}");
        let err = snapshot("exclude: ['/']\n").unwrap_err();
        assert!(err.contains("empty pattern"), "{err}");
        let err = snapshot("include: ['*.py']\n").unwrap_err();
        assert!(err.contains("unknown field `include`"), "{err}");
    }
}
