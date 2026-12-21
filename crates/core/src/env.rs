//! Runtime environment selection via `PEDAGOG_ENV`.

/// Environment variable naming the deployment environment.
pub const PEDAGOG_ENV: &str = "PEDAGOG_ENV";

/// Environment variable turning workspace sessions on.
pub const PEDAGOG_SESSIONS: &str = "PEDAGOG_SESSIONS";

/// Whether workspace sessions are on: [`PEDAGOG_SESSIONS`] is `on`, `true`
/// or `1`. Off by default.
pub fn sessions_on(value: Option<&str>) -> bool {
    matches!(value.map(str::trim), Some("on" | "true" | "1"))
}

/// Deployment environment. Callers `match` on this rather than `is_dev`/`is_prod`
/// booleans, so adding a variant forces every branch to be revisited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Env {
    Dev,
    Prod,
}

impl Env {
    /// Read [`PEDAGOG_ENV`]. Unset or unrecognized defaults to [`Env::Prod`] —
    /// fail safe, so a misconfigured deployment is never silently treated as dev.
    pub fn current() -> Env {
        Self::parse(std::env::var(PEDAGOG_ENV).ok().as_deref())
    }

    // Split out so tests exercise the mapping without mutating process-global env
    // (`std::env::set_var` is `unsafe` and racy under the 2024 edition).
    fn parse(value: Option<&str>) -> Env {
        match value {
            Some("dev") => Env::Dev,
            Some("prod") => Env::Prod,
            other => {
                tracing::warn!(
                    ?other,
                    "PEDAGOG_ENV unset or unrecognized; defaulting to prod"
                );
                Env::Prod
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_known_values() {
        assert_eq!(Env::parse(Some("dev")), Env::Dev);
        assert_eq!(Env::parse(Some("prod")), Env::Prod);
    }

    #[test]
    fn defaults_to_prod_when_unset() {
        assert_eq!(Env::parse(None), Env::Prod);
    }

    #[test]
    fn sessions_are_off_unless_turned_on() {
        for on in ["on", "true", "1"] {
            assert!(sessions_on(Some(on)), "{on}");
        }
        for off in [None, Some(""), Some("off"), Some("yes"), Some("0")] {
            assert!(!sessions_on(off), "{off:?}");
        }
    }

    #[test]
    fn defaults_to_prod_on_unknown() {
        assert_eq!(Env::parse(Some("staging")), Env::Prod);
        assert_eq!(Env::parse(Some("")), Env::Prod);
    }
}
