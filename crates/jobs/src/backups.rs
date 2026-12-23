//! How recent the nightly backup is (docs/SETUP.md, Backups). jobs only reads
//! the CronJob's status: it never runs a backup or holds a backups key.

use pedagog_k8s::maintenance::{CronJobState, Maintenance};

/// The CronJob in the data namespace that takes the nightly backups.
pub const CRONJOB: &str = "postgres-backup";
const HOUR: i64 = 3600;
/// A day and a bit: one missed night is a warning.
const WARN_AFTER: i64 = 26 * HOUR;
/// Two missed nights is an error.
const ERROR_AFTER: i64 = 50 * HOUR;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Staleness {
    /// No such CronJob: backups aren't installed.
    Missing,
    /// Suspended on purpose (kind's are).
    Suspended,
    Fresh,
    /// Hours since the last success, or since the CronJob was made if it never
    /// succeeded.
    Warn {
        hours: i64,
        ever: bool,
    },
    Error {
        hours: i64,
        ever: bool,
    },
}

/// The nightly backup's staleness at `now` (Unix seconds).
pub fn staleness(state: Option<CronJobState>, now: i64) -> Staleness {
    let Some(state) = state else {
        return Staleness::Missing;
    };
    if state.suspended {
        return Staleness::Suspended;
    }
    let ever = state.last_success.is_some();
    let Some(since) = state.last_success.or(state.created) else {
        return Staleness::Fresh;
    };
    let age = now - since;
    let hours = age / HOUR;
    if age > ERROR_AFTER {
        Staleness::Error { hours, ever }
    } else if age > WARN_AFTER {
        Staleness::Warn { hours, ever }
    } else {
        Staleness::Fresh
    }
}

/// Read the CronJob and log how stale the backups are; warnings and errors
/// reach GlitchTip.
pub async fn check(maintenance: &Maintenance) -> anyhow::Result<()> {
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    let help = "help: see the postgres-backup Job's logs in pedagog-data (docs/SETUP.md, Backups)";
    match staleness(maintenance.cronjob(CRONJOB).await?, now) {
        Staleness::Missing => {
            tracing::warn!(
                cronjob = CRONJOB,
                "backups: there's no backup CronJob. {help}"
            )
        }
        Staleness::Suspended => {
            tracing::info!(cronjob = CRONJOB, "backups: nightly backups are suspended")
        }
        Staleness::Fresh => tracing::debug!(
            cronjob = CRONJOB,
            "backups: the last nightly backup is recent"
        ),
        Staleness::Warn { hours, ever } => {
            tracing::warn!(hours, "backups: {}. {help}", said(hours, ever))
        }
        Staleness::Error { hours, ever } => {
            tracing::error!(hours, "backups: {}. {help}", said(hours, ever))
        }
    }
    Ok(())
}

fn said(hours: i64, ever: bool) -> String {
    if ever {
        format!("the last nightly backup succeeded {hours} h ago")
    } else {
        format!("no nightly backup has succeeded in the {hours} h since they were set up")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000_000;

    fn state(suspended: bool, last_success: Option<i64>, created: Option<i64>) -> CronJobState {
        CronJobState {
            suspended,
            last_success,
            created,
        }
    }

    #[test]
    fn one_missed_night_warns_and_two_are_an_error() {
        let after = |hours: i64| staleness(Some(state(false, Some(NOW - hours * HOUR), None)), NOW);
        assert_eq!(after(0), Staleness::Fresh);
        assert_eq!(after(26), Staleness::Fresh);
        assert_eq!(
            after(27),
            Staleness::Warn {
                hours: 27,
                ever: true
            }
        );
        assert_eq!(
            after(50),
            Staleness::Warn {
                hours: 50,
                ever: true
            }
        );
        assert_eq!(
            after(51),
            Staleness::Error {
                hours: 51,
                ever: true
            }
        );
    }

    #[test]
    fn a_new_cronjob_gets_a_night_before_it_warns() {
        let made = |hours: i64| staleness(Some(state(false, None, Some(NOW - hours * HOUR))), NOW);
        assert_eq!(made(2), Staleness::Fresh);
        assert_eq!(
            made(30),
            Staleness::Warn {
                hours: 30,
                ever: false
            }
        );
        assert_eq!(
            made(60),
            Staleness::Error {
                hours: 60,
                ever: false
            }
        );
        assert!(said(30, false).contains("no nightly backup has succeeded"));
    }

    #[test]
    fn suspended_or_missing_cronjobs_say_so() {
        assert_eq!(staleness(None, NOW), Staleness::Missing);
        assert_eq!(
            staleness(Some(state(true, Some(NOW - 100 * HOUR), None)), NOW),
            Staleness::Suspended
        );
        assert_eq!(
            staleness(Some(state(false, None, None)), NOW),
            Staleness::Fresh
        );
    }
}
