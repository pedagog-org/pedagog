//! The registries an admin turned on (`registries`): the api enables,
//! upgrades and disables them; jobs runs each one's interface and settles its
//! state once a test call answers.
//!
//! `env` is a JSON object of strings, passed and read as text.

use sqlx::{PgConnection, PgPool};

/// Woken whenever a registry is enabled, changed or disabled.
pub const WAKE_CHANNEL: &str = "pedagog_registries";

/// Advisory lock key: one jobs replica reconciles registries at a time.
const CONTROLLER_LOCK: i64 = 0x7065_6461_676f_6703;

/// Where an enabled registry's interface is (`registries.state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum_macros::Display, strum_macros::EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum RegistryState {
    /// Rolling out, or waiting for its test call.
    Starting,
    Ready,
    /// Its rollout or its test call failed (see the reason).
    Failed,
}

/// An enabled registry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistryRow {
    pub id: String,
    pub image: String,
    /// A JSON object of strings.
    pub env: String,
    /// RFC 3339.
    pub enabled_at: String,
    /// Who enabled it, by email (none once that user is gone).
    pub enabled_by: Option<String>,
    pub state: RegistryState,
    /// Why it failed.
    pub reason: Option<String>,
}

struct Raw {
    id: String,
    image: String,
    env: String,
    enabled_at: String,
    enabled_by: Option<String>,
    state: String,
    reason: Option<String>,
}

impl Raw {
    fn row(self) -> sqlx::Result<RegistryRow> {
        let state = self
            .state
            .parse()
            .map_err(|_| sqlx::Error::Decode(format!("registry state {:?}", self.state).into()))?;
        Ok(RegistryRow {
            id: self.id,
            image: self.image,
            env: self.env,
            enabled_at: self.enabled_at,
            enabled_by: self.enabled_by,
            state,
            reason: self.reason,
        })
    }
}

/// Every enabled registry, by id.
pub async fn all(pool: &PgPool) -> sqlx::Result<Vec<RegistryRow>> {
    sqlx::query_as!(
        Raw,
        r#"SELECT r.id, r.image, r.env::text AS "env!",
                  to_char(r.enabled_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "enabled_at!",
                  u.email AS "enabled_by?", r.state, r.reason
             FROM registries r LEFT JOIN users u ON u.id = r.enabled_by
            ORDER BY r.id"#
    )
    .fetch_all(pool)
    .await?
    .into_iter()
    .map(Raw::row)
    .collect()
}

/// One enabled registry.
pub async fn get(pool: &PgPool, id: &str) -> sqlx::Result<Option<RegistryRow>> {
    sqlx::query_as!(
        Raw,
        r#"SELECT r.id, r.image, r.env::text AS "env!",
                  to_char(r.enabled_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "enabled_at!",
                  u.email AS "enabled_by?", r.state, r.reason
             FROM registries r LEFT JOIN users u ON u.id = r.enabled_by
            WHERE r.id = $1"#,
        id
    )
    .fetch_optional(pool)
    .await?
    .map(Raw::row)
    .transpose()
}

async fn wake(pool: &PgPool) -> sqlx::Result<()> {
    sqlx::query!("SELECT pg_notify($1, '')", WAKE_CHANNEL)
        .execute(pool)
        .await?;
    Ok(())
}

/// Turn a registry on with `image` and `env`, or, when it's on, replace
/// both: either way it starts again.
pub async fn enable(
    pool: &PgPool,
    id: &str,
    image: &str,
    env: &str,
    by: Option<i64>,
) -> sqlx::Result<RegistryRow> {
    sqlx::query!(
        "INSERT INTO registries (id, image, env, enabled_by)
         VALUES ($1, $2, $3::text::jsonb, $4)
         ON CONFLICT (id) DO UPDATE
            SET image = EXCLUDED.image, env = EXCLUDED.env, enabled_at = now(),
                enabled_by = EXCLUDED.enabled_by, state = 'starting', reason = NULL",
        id,
        image,
        env,
        by
    )
    .execute(pool)
    .await?;
    wake(pool).await?;
    get(pool, id).await?.ok_or_else(|| sqlx::Error::RowNotFound)
}

/// Run an enabled registry from another image (its env kept); none if it's
/// off.
pub async fn upgrade(pool: &PgPool, id: &str, image: &str) -> sqlx::Result<Option<RegistryRow>> {
    let changed = sqlx::query!(
        "UPDATE registries SET image = $2, state = 'starting', reason = NULL WHERE id = $1",
        id,
        image
    )
    .execute(pool)
    .await?;
    if changed.rows_affected() == 0 {
        return Ok(None);
    }
    wake(pool).await?;
    get(pool, id).await
}

/// Turn a registry off; false if it was off.
pub async fn disable(pool: &PgPool, id: &str) -> sqlx::Result<bool> {
    let gone = sqlx::query!("DELETE FROM registries WHERE id = $1", id)
        .execute(pool)
        .await?;
    if gone.rows_affected() == 0 {
        return Ok(false);
    }
    wake(pool).await?;
    Ok(true)
}

/// What a test call found, for the interface that was tested: nothing
/// changes unless the registry is still starting with that `image` and `env`
/// (an admin may have changed it meanwhile). Ready when `failed` is none.
pub async fn settle(
    pool: &PgPool,
    id: &str,
    image: &str,
    env: &str,
    failed: Option<&str>,
) -> sqlx::Result<bool> {
    let state = if failed.is_some() {
        RegistryState::Failed
    } else {
        RegistryState::Ready
    };
    let done = sqlx::query!(
        "UPDATE registries SET state = $5, reason = $6
          WHERE id = $1 AND image = $2 AND env = $3::text::jsonb AND state = $4",
        id,
        image,
        env,
        RegistryState::Starting.to_string(),
        state.to_string(),
        failed
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Start a registry again whose interface went missing.
pub async fn restart(pool: &PgPool, id: &str) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "UPDATE registries SET state = 'starting', reason = NULL
          WHERE id = $1 AND state <> 'starting'",
        id
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Take the controller's lock for the rest of `conn`'s transaction; false
/// if another replica holds it.
pub async fn try_controller_lock(conn: &mut PgConnection) -> sqlx::Result<bool> {
    sqlx::query_scalar!(
        r#"SELECT pg_try_advisory_xact_lock($1) AS "locked!""#,
        CONTROLLER_LOCK
    )
    .fetch_one(conn)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: &str = "ghcr.io/pedagog-org/registry-open-vsx:0.1.0@sha256:aa";
    const NEWER: &str = "ghcr.io/pedagog-org/registry-open-vsx:0.2.0@sha256:bb";

    #[sqlx::test]
    async fn enabling_starts_and_records_who(pool: PgPool) -> sqlx::Result<()> {
        let admin = crate::db::accounts::upsert_user(&pool, "root@ufl.edu", "Root").await?;
        assert!(all(&pool).await?.is_empty());
        let r = enable(
            &pool,
            "open-vsx",
            IMAGE,
            r#"{"OPEN_VSX_URL": "http://replay"}"#,
            Some(admin.id),
        )
        .await?;
        assert_eq!(r.state, RegistryState::Starting);
        assert_eq!(r.image, IMAGE);
        assert_eq!(r.enabled_by.as_deref(), Some("root@ufl.edu"));
        assert!(r.enabled_at.ends_with('Z'));
        assert_eq!(
            r.env, r#"{"OPEN_VSX_URL": "http://replay"}"#,
            "as Postgres writes it"
        );
        assert_eq!(all(&pool).await?, [r]);
        Ok(())
    }

    #[sqlx::test]
    async fn a_test_call_settles_only_what_it_tested(pool: PgPool) -> sqlx::Result<()> {
        enable(&pool, "open-vsx", IMAGE, "{}", None).await?;
        assert!(
            !settle(&pool, "open-vsx", NEWER, "{}", None).await?,
            "another image"
        );
        assert!(
            !settle(&pool, "open-vsx", IMAGE, r#"{"A": "1"}"#, None).await?,
            "another env"
        );
        assert!(settle(&pool, "open-vsx", IMAGE, "{}", Some("unavailable: down")).await?);
        let r = get(&pool, "open-vsx").await?.unwrap();
        assert_eq!(
            (r.state, r.reason.as_deref()),
            (RegistryState::Failed, Some("unavailable: down"))
        );
        assert!(
            !settle(&pool, "open-vsx", IMAGE, "{}", None).await?,
            "settled once"
        );

        let r = upgrade(&pool, "open-vsx", NEWER).await?.unwrap();
        assert_eq!((r.state, r.reason), (RegistryState::Starting, None));
        assert!(settle(&pool, "open-vsx", NEWER, "{}", None).await?);
        assert_eq!(
            get(&pool, "open-vsx").await?.unwrap().state,
            RegistryState::Ready
        );
        Ok(())
    }

    #[sqlx::test]
    async fn enabling_again_replaces_and_restarts(pool: PgPool) -> sqlx::Result<()> {
        enable(&pool, "open-vsx", IMAGE, r#"{"A": "1"}"#, None).await?;
        settle(&pool, "open-vsx", IMAGE, r#"{"A": "1"}"#, None).await?;
        let r = enable(&pool, "open-vsx", NEWER, "{}", None).await?;
        assert_eq!(
            (r.image.as_str(), r.env.as_str(), r.state),
            (NEWER, "{}", RegistryState::Starting)
        );
        assert_eq!(all(&pool).await?.len(), 1);
        Ok(())
    }

    #[sqlx::test]
    async fn only_an_enabled_registry_upgrades_or_disables(pool: PgPool) -> sqlx::Result<()> {
        assert_eq!(upgrade(&pool, "open-vsx", NEWER).await?, None);
        assert!(!disable(&pool, "open-vsx").await?);
        enable(&pool, "open-vsx", IMAGE, "{}", None).await?;
        assert!(disable(&pool, "open-vsx").await?);
        assert_eq!(get(&pool, "open-vsx").await?, None);
        Ok(())
    }

    #[sqlx::test]
    async fn a_lost_interface_starts_again(pool: PgPool) -> sqlx::Result<()> {
        enable(&pool, "open-vsx", IMAGE, "{}", None).await?;
        assert!(!restart(&pool, "open-vsx").await?, "already starting");
        settle(&pool, "open-vsx", IMAGE, "{}", Some("crashed")).await?;
        assert!(restart(&pool, "open-vsx").await?);
        let r = get(&pool, "open-vsx").await?.unwrap();
        assert_eq!((r.state, r.reason), (RegistryState::Starting, None));
        Ok(())
    }

    #[sqlx::test]
    async fn bad_rows_are_refused(pool: PgPool) -> sqlx::Result<()> {
        assert!(enable(&pool, "Open VSX", IMAGE, "{}", None).await.is_err());
        assert!(enable(&pool, "open-vsx", "", "{}", None).await.is_err());
        assert!(enable(&pool, "open-vsx", IMAGE, "[]", None).await.is_err());
        Ok(())
    }

    #[sqlx::test]
    async fn one_controller_at_a_time(pool: PgPool) -> sqlx::Result<()> {
        let mut first = pool.begin().await?;
        assert!(try_controller_lock(&mut first).await?);
        let mut second = pool.begin().await?;
        assert!(!try_controller_lock(&mut second).await?);
        first.commit().await?;
        assert!(try_controller_lock(&mut second).await?);
        Ok(())
    }
}
