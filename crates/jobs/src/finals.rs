//! Final copies: an ended attempt's workspace as it ended, always kept.
//!
//! The daemon sends it when its stream says the attempt has ended (its
//! stopped session's token still may), and the sessions controller keeps
//! the pod [`FINAL_WAIT_SECS`] for it. If it doesn't come (the daemon is
//! gone, or the workspace had already stopped when the attempt ended), this
//! loop runs a Job that mounts the attempt's volume and sends it with a
//! token of its own; the daemon's stops working. A Job that fails is
//! removed after a while and made again, as long as the attempt has no
//! final copy and ended within [`WITHIN_SECS`].
//!
//! Retention: once an ended attempt's final copy is stored, the same tick
//! deletes its volume (and the store its checkpoint), when no pod or Job
//! uses it. If staff let it continue, a new volume is filled from the final
//! copy.

use std::collections::HashSet;
use std::time::Duration;

use pedagog_k8s::sessions::{FinalCopy, Sessions, pod_name};
use pedagog_store::db::sessions as sessions_db;
use pedagog_store::db::snapshots::{self as db, DoneVolume, FinalDue};
use sqlx::{PgConnection, PgPool};

use crate::config::SessionsConfig;
use crate::sessions::{api_address, hash_token, new_token};
use crate::state::AppState;

/// How long an ended attempt's pod waits for its daemon's final copy.
pub const FINAL_WAIT_SECS: i64 = 60;
/// Attempts that ended before this long ago are left alone.
const WITHIN_SECS: i64 = 7 * 86_400;
const TICK: Duration = Duration::from_secs(15);

/// How long a session stopped for idle keeps its pod for its daemon's last
/// checkpoint (its volume stays either way).
pub const CHECKPOINT_WAIT_SECS: i64 = 60;

/// The pods the controller keeps for now: their attempt ended, and their
/// daemon may still send its final copy; or they stopped for idle, and it
/// may still send a last checkpoint.
pub async fn holding(db: &mut PgConnection) -> sqlx::Result<HashSet<String>> {
    let mut held = db::awaiting_final(&mut *db, FINAL_WAIT_SECS).await?;
    held.extend(db::awaiting_checkpoint(&mut *db, CHECKPOINT_WAIT_SECS).await?);
    Ok(held.into_iter().map(pod_name).collect())
}

/// The loop; idle while sessions are off.
pub async fn run(state: AppState) {
    let (Some(config), Some(sessions)) = (state.config.sessions.clone(), state.sessions.clone())
    else {
        return std::future::pending().await;
    };
    loop {
        if let Err(e) = tick(&state.pool, &sessions, &config).await {
            tracing::warn!(error = %e, "final copies tick failed");
        }
        tokio::time::sleep(TICK).await;
    }
}

/// Of the attempts due a final copy, those to start a Job for: their last
/// session's pod is gone (its volume is free) and they have no Job yet.
/// Jobs are known by their attempt's uid: one left from before a database
/// reset or restore isn't this attempt's.
fn to_start<'a>(
    due: &'a [FinalDue],
    pods: &HashSet<i64>,
    jobs: &HashSet<String>,
) -> Vec<&'a FinalDue> {
    due.iter()
        .filter(|d| !pods.contains(&d.session) && !jobs.contains(&d.uid))
        .collect()
}

/// Of the ended attempts whose volume can go (their final copy is stored),
/// those no pod or final-copy Job still uses.
fn to_free<'a>(
    done: &'a [DoneVolume],
    pods: &HashSet<i64>,
    jobs: &HashSet<String>,
) -> Vec<&'a DoneVolume> {
    done.iter()
        .filter(|d| !d.session.is_some_and(|s| pods.contains(&s)) && !jobs.contains(&d.uid))
        .collect()
}

async fn tick(pool: &PgPool, sessions: &Sessions, config: &SessionsConfig) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    if !sessions_db::try_controller_lock(&mut tx).await? {
        return Ok(());
    }
    let due = db::finals_due(pool, FINAL_WAIT_SECS, WITHIN_SECS).await?;
    let done = db::done_volumes(&mut *tx).await?;
    if due.is_empty() && done.is_empty() {
        return Ok(());
    }
    let pods: HashSet<i64> = sessions.pods().await?.iter().map(|p| p.session).collect();
    let jobs: HashSet<String> = sessions.final_jobs().await?.into_iter().collect();
    // Retention: an ended attempt's volume goes once its final copy is
    // stored, and its checkpoint with it.
    for d in to_free(&done, &pods, &jobs) {
        match sessions.delete_volume(&d.volume).await {
            Ok(()) => {
                if db::volume_deleted(&mut tx, d.attempt, &d.volume).await? {
                    tracing::info!(attempt = d.attempt, volume = %d.volume, "volume deleted: its final copy is stored");
                }
            }
            Err(e) => {
                tracing::warn!(attempt = d.attempt, error = %e, "couldn't delete a volume")
            }
        }
    }
    let mut api = None;
    for d in to_start(&due, &pods, &jobs) {
        if !sessions.has_volume(&d.volume).await? {
            tracing::warn!(attempt = d.attempt, volume = %d.volume, "no volume to take the final copy from");
            continue;
        }
        if api.is_none() {
            api = Some(api_address(&config.api).await?);
        }
        let token = new_token()?;
        if !db::set_final_token(pool, d.session, &hash_token(&token)).await? {
            continue;
        }
        let copy = FinalCopy {
            attempt: d.attempt,
            uid: d.uid.clone(),
            volume: d.volume.clone(),
            daemon_image: config.daemon_image.clone(),
            api: api.clone().unwrap_or_default(),
            snapshot_exclude: d.snapshot_exclude.clone().unwrap_or_else(|| "[]".into()),
        };
        match sessions.create_final(&copy, &token).await {
            Ok(()) => tracing::info!(attempt = d.attempt, "final copy Job started"),
            Err(e) => {
                tracing::warn!(attempt = d.attempt, error = %e, "couldn't start a final copy Job")
            }
        }
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn due(attempt: i64, session: i64) -> FinalDue {
        FinalDue {
            attempt,
            uid: format!("u{attempt}"),
            session,
            volume: format!("ws-attempt-u{attempt}"),
            snapshot_exclude: None,
        }
    }

    #[test]
    fn a_volume_goes_once_no_pod_or_job_uses_it() {
        let done = |attempt: i64, session: Option<i64>| DoneVolume {
            attempt,
            uid: format!("u{attempt}"),
            volume: format!("ws-attempt-u{attempt}"),
            session,
        };
        let all = [
            done(1, Some(10)),
            done(2, Some(20)),
            done(3, Some(30)),
            done(4, None),
        ];
        let pods = HashSet::from([20]);
        let jobs = HashSet::from(["u3".to_owned()]);
        let freed: Vec<i64> = to_free(&all, &pods, &jobs)
            .iter()
            .map(|d| d.attempt)
            .collect();
        assert_eq!(
            freed,
            [1, 4],
            "2's pod is still going; 3's final-copy Job may be reading it"
        );
    }

    #[test]
    fn a_job_starts_once_the_pod_is_gone_and_none_runs() {
        let all = [due(1, 10), due(2, 20), due(3, 30)];
        let pods = HashSet::from([20]);
        let jobs = HashSet::from(["u3".to_owned()]);
        let started: Vec<i64> = to_start(&all, &pods, &jobs)
            .iter()
            .map(|d| d.attempt)
            .collect();
        assert_eq!(
            started,
            [1],
            "2's pod still holds its volume; 3 has a Job already"
        );
        let stale = HashSet::from(["u1-before-a-reset".to_owned()]);
        assert_eq!(
            to_start(&all[..1], &HashSet::new(), &stale).len(),
            1,
            "another attempt's Job, though it had the same id"
        );
    }
}
