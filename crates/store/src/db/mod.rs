//! Postgres access (`feature = "db"`): generic pool/migration infra here, the
//! per-domain queries in submodules (`accounts`, `builds`, `assignments`,
//! `submissions`, `queue`, `sessions`, `snapshots`, `terminals`,
//! `registries`).

use std::str::FromStr;

use sqlx::PgPool;
use sqlx::migrate::{Migrate, MigrateError, Migrator};
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};

pub mod accounts;
pub mod assignments;
pub mod builds;
pub mod events;
pub mod history;
pub mod maintenance;
pub mod notices;
pub mod policies;
pub mod queue;
pub mod registries;
pub mod sessions;
pub mod snapshots;
pub mod submissions;
pub mod terminals;

/// Max pooled connections for a single service replica.
pub const MAX_CONNECTIONS: u32 = 5;

/// The services' `application_name`s, by which [`migrate_down`] sees them connected.
pub const API: &str = "pedagog-api";
pub const JOBS: &str = "pedagog-jobs";

/// Connect to Postgres as `application` (its `application_name`) and build a
/// bounded pool.
pub async fn connect(url: &str, application: &str) -> sqlx::Result<PgPool> {
    let options = PgConnectOptions::from_str(url)?.application_name(application);
    PgPoolOptions::new()
        .max_connections(MAX_CONNECTIONS)
        .connect_with(options)
        .await
}

/// Namespace for [`lock`]'s keys among Postgres advisory locks.
const LOCK_CLASS: i32 = 1;

/// Hold a transaction-level advisory lock on `key` for the rest of the
/// caller's transaction, waiting until no other transaction holds it. Works
/// across replicas; released by commit or rollback.
pub async fn lock(conn: &mut sqlx::PgConnection, key: &str) -> sqlx::Result<()> {
    sqlx::query!(
        "SELECT pg_advisory_xact_lock($1, hashtext($2))",
        LOCK_CLASS,
        key
    )
    .execute(conn)
    .await?;
    Ok(())
}

static MIGRATOR: Migrator = sqlx::migrate!("./migrations");

/// Apply the embedded migrations (idempotent — safe to run at every startup).
pub async fn run_migrations(pool: &PgPool) -> Result<(), MigrateError> {
    MIGRATOR.run(pool).await
}

/// Why [`migrate_down`] reverted nothing.
#[derive(Debug)]
pub enum DownError {
    /// These services are still connected to the database.
    InUse(Vec<String>),
    Migrate(MigrateError),
}

impl std::fmt::Display for DownError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DownError::InUse(services) => write!(
                f,
                "{} still connected to the database: stop them first",
                services.join(" and ")
            ),
            DownError::Migrate(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for DownError {}

impl From<MigrateError> for DownError {
    fn from(e: MigrateError) -> Self {
        DownError::Migrate(e)
    }
}

impl From<sqlx::Error> for DownError {
    fn from(e: sqlx::Error) -> Self {
        DownError::Migrate(e.into())
    }
}

/// Revert every applied migration above `to` with its down, newest first;
/// the versions reverted. `to` is 0 (revert them all) or a migration this
/// build knows, so a typo can't revert everything. Refused while api or jobs
/// is connected, unless `force`.
pub async fn migrate_down(pool: &PgPool, to: i64, force: bool) -> Result<Vec<i64>, DownError> {
    if to != 0 && !MIGRATOR.version_exists(to) {
        return Err(MigrateError::VersionNotPresent(to).into());
    }
    if !force {
        let connected = connected_services(pool).await?;
        if !connected.is_empty() {
            return Err(DownError::InUse(connected));
        }
    }
    let before = applied(pool).await?;
    MIGRATOR.undo(pool, to).await?;
    let after = applied(pool).await?;
    Ok(before
        .into_iter()
        .rev()
        .filter(|v| !after.contains(v))
        .collect())
}

/// The services ([`API`], [`JOBS`]) with a connection to this database.
async fn connected_services(pool: &PgPool) -> sqlx::Result<Vec<String>> {
    let services = [API.to_owned(), JOBS.to_owned()];
    sqlx::query_scalar!(
        r#"SELECT DISTINCT application_name AS "name!" FROM pg_stat_activity
            WHERE datname = current_database() AND application_name = ANY($1)
            ORDER BY 1"#,
        &services[..]
    )
    .fetch_all(pool)
    .await
}

/// The latest migration this build knows.
pub fn latest_migration() -> i64 {
    MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0)
}

/// Applied migration versions, oldest first.
async fn applied(pool: &PgPool) -> Result<Vec<i64>, MigrateError> {
    let mut conn = pool.acquire().await?;
    conn.ensure_migrations_table(&MIGRATOR.table_name).await?;
    let applied = conn.list_applied_migrations(&MIGRATOR.table_name).await?;
    Ok(applied.into_iter().map(|m| m.version).collect())
}

/// Run settings for builds made in tests.
#[cfg(test)]
pub(crate) fn test_settings() -> crate::BuildSettings {
    crate::BuildSettings {
        platform: crate::PlatformKind::Upload,
        isolation: crate::Isolation::Isolated,
        egress: r#"{"mode":"deny"}"#.into(),
        submission: "{}".into(),
    }
}

/// An assignment of course `c` (created as needed), for tests.
#[cfg(test)]
pub(crate) async fn test_assignment(pool: &PgPool, slug: &str) -> sqlx::Result<crate::Assignment> {
    sqlx::query!("INSERT INTO courses (id, name) VALUES ('c', 'C') ON CONFLICT DO NOTHING")
        .execute(pool)
        .await?;
    assignments::upsert_assignment(pool, "c", slug, "Linked List").await
}

/// A build attempt of an upload, with test settings and the default policy.
#[cfg(test)]
pub(crate) fn test_build<'a>(
    upload: &crate::AssignmentUpload,
    image_hash: &'a str,
    image_ref: &'a str,
) -> assignments::NewBuild<'a> {
    static SETTINGS: std::sync::LazyLock<crate::BuildSettings> =
        std::sync::LazyLock::new(test_settings);
    assignments::NewBuild {
        assignment_id: upload.assignment_id,
        upload_id: upload.id,
        image_hash,
        image_ref,
        session_image_ref: None,
        settings: &SETTINGS,
        policy: "{}",
        runtime_params: "[]",
        uploaded_by: None,
        rebuild_of: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Refuses two migrations with one number, as when two branches each took
    /// the next free number (plans don't claim numbers: a PR takes one at merge).
    fn unique_numbers<'a>(files: impl IntoIterator<Item = &'a str>) -> Result<(), String> {
        let mut names: std::collections::BTreeMap<&str, std::collections::BTreeSet<&str>> =
            Default::default();
        for file in files {
            let stem = file
                .strip_suffix(".up.sql")
                .or_else(|| file.strip_suffix(".down.sql"))
                .unwrap_or(file);
            if let Some((number, _)) = stem.split_once('_') {
                names.entry(number).or_default().insert(stem);
            }
        }
        let next = names
            .keys()
            .filter_map(|n| n.parse::<u32>().ok())
            .max()
            .unwrap_or(0)
            + 1;
        let clashes: Vec<String> = names
            .iter()
            .filter(|(_, stems)| stems.len() > 1)
            .map(|(number, stems)| {
                let stems: Vec<String> = stems.iter().map(|s| format!("`{s}`")).collect();
                format!(
                    "error: migrations share the number {number}: {}\n  \
                     --> crates/store/migrations/\n  \
                     = note: sqlx knows a migration by its number, so only one of them can apply\n  \
                     = help: rebase on origin/main, then renumber this branch's migration to {next:04} \
                     (its .up.sql and .down.sql) and run `cargo xtask db-prepare`",
                    stems.join(" and ")
                )
            })
            .collect();
        if clashes.is_empty() {
            Ok(())
        } else {
            Err(clashes.join("\n"))
        }
    }

    #[test]
    fn migration_numbers_are_unique() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
        let files: Vec<String> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        if let Err(clashes) = unique_numbers(files.iter().map(String::as_str)) {
            panic!("\n{clashes}");
        }
    }

    #[test]
    fn two_migrations_with_one_number_are_refused_with_the_next_free_one() {
        assert_eq!(
            unique_numbers([
                "0036_uids.up.sql",
                "0036_uids.down.sql",
                "0037_isolated.up.sql",
                "0037_isolated.down.sql",
            ]),
            Ok(())
        );
        let err = unique_numbers([
            "0036_uids.up.sql",
            "0037_isolated.up.sql",
            "0037_isolated.down.sql",
            "0037_teams.up.sql",
            "0037_teams.down.sql",
        ])
        .unwrap_err();
        assert_eq!(
            err,
            "error: migrations share the number 0037: `0037_isolated` and `0037_teams`\n  \
             --> crates/store/migrations/\n  \
             = note: sqlx knows a migration by its number, so only one of them can apply\n  \
             = help: rebase on origin/main, then renumber this branch's migration to 0038 \
             (its .up.sql and .down.sql) and run `cargo xtask db-prepare`"
        );
    }

    /// The schema outside sqlx's own table, one line per object, and each
    /// table's row count (a down must undo the rows its up inserted too).
    async fn schema(pool: &PgPool) -> Vec<String> {
        sqlx::query_scalar::<_, String>(
            r#"
            SELECT format('relation %s %s', c.relkind, c.relname)
              FROM pg_class c
             WHERE c.relnamespace = 'public'::regnamespace AND c.relname NOT LIKE '\_sqlx\_migrations%'
            UNION ALL
            SELECT format('column %s.%s %s %s %s', table_name, column_name, data_type,
                          is_nullable, column_default)
              FROM information_schema.columns
             WHERE table_schema = 'public' AND table_name <> '_sqlx_migrations'
            UNION ALL
            SELECT 'index ' || indexdef
              FROM pg_indexes
             WHERE schemaname = 'public' AND tablename <> '_sqlx_migrations'
            UNION ALL
            SELECT format('constraint %s %s %s', conrelid::regclass, conname,
                          pg_get_constraintdef(oid))
              FROM pg_constraint
             WHERE connamespace = 'public'::regnamespace
               AND conrelid::regclass::text <> '_sqlx_migrations'
            UNION ALL
            SELECT format('type %s %s %s', t.typname, t.typtype,
                          (SELECT string_agg(enumlabel, ',' ORDER BY enumsortorder)
                             FROM pg_enum WHERE enumtypid = t.oid))
              FROM pg_type t
              LEFT JOIN pg_class c ON c.oid = t.typrelid
             WHERE t.typnamespace = 'public'::regnamespace
               AND (t.typrelid = 0 OR c.relkind = 'c')
               AND t.typname NOT LIKE '\_%'
            UNION ALL
            SELECT format('function %s %s', p.oid::regprocedure, md5(pg_get_functiondef(p.oid)))
              FROM pg_proc p
             WHERE p.pronamespace = 'public'::regnamespace
            UNION ALL
            SELECT format('trigger %s', pg_get_triggerdef(t.oid))
              FROM pg_trigger t
              JOIN pg_class c ON c.oid = t.tgrelid
             WHERE NOT t.tgisinternal AND c.relnamespace = 'public'::regnamespace
            UNION ALL
            SELECT 'extension ' || extname FROM pg_extension
            UNION ALL
            SELECT format('rows %s %s', c.relname,
                          (xpath('/row/n/text()',
                                 query_to_xml(format('SELECT count(*) AS n FROM %I', c.relname),
                                              false, true, '')))[1]::text)
              FROM pg_class c
             WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r'
               AND c.relname <> '_sqlx_migrations'
            ORDER BY 1
            "#,
        )
        .fetch_all(pool)
        .await
        .expect("schema")
    }

    /// Every migration's version, in order.
    fn versions() -> Vec<i64> {
        MIGRATOR
            .iter()
            .filter(|m| m.migration_type.is_up_migration())
            .map(|m| m.version)
            .collect()
    }

    #[sqlx::test(migrations = false)]
    async fn every_migration_s_down_undoes_its_up(pool: PgPool) -> Result<(), DownError> {
        let empty = schema(&pool).await;
        let mut previous = 0;
        for version in MIGRATOR
            .iter()
            .filter(|m| m.migration_type.is_up_migration())
        {
            let version = version.version;
            let before = schema(&pool).await;
            MIGRATOR.run_to(version, &pool).await?;
            let after = schema(&pool).await;
            assert_eq!(migrate_down(&pool, previous, false).await?, [version]);
            assert_eq!(
                schema(&pool).await,
                before,
                "{version}'s down undoes its up"
            );
            MIGRATOR.run_to(version, &pool).await?;
            assert_eq!(
                schema(&pool).await,
                after,
                "{version} applies again after its down"
            );
            previous = version;
        }
        assert_eq!(previous, latest_migration());

        let full = schema(&pool).await;
        let all: Vec<i64> = versions().into_iter().rev().collect();
        assert_eq!(
            migrate_down(&pool, 0, false).await?,
            all,
            "down to 0 reverts all"
        );
        assert_eq!(schema(&pool).await, empty);
        run_migrations(&pool).await?;
        assert_eq!(schema(&pool).await, full, "up again after all the downs");
        Ok(())
    }

    #[sqlx::test]
    async fn migrating_down_reverts_only_above_a_known_version(
        pool: PgPool,
    ) -> Result<(), DownError> {
        let latest = latest_migration();
        // Numbers may skip one taken by another branch.
        let [.., third, second, _] = versions()[..] else {
            panic!("fewer than three migrations");
        };
        assert!(matches!(
            migrate_down(&pool, latest + 1, false).await,
            Err(DownError::Migrate(MigrateError::VersionNotPresent(v))) if v == latest + 1
        ));
        assert!(matches!(
            migrate_down(&pool, -1, false).await,
            Err(DownError::Migrate(MigrateError::VersionNotPresent(-1)))
        ));
        assert_eq!(migrate_down(&pool, latest, false).await?, [] as [i64; 0]);
        assert_eq!(migrate_down(&pool, third, false).await?, [latest, second]);
        assert_eq!(applied(&pool).await?.last(), Some(&third));
        run_migrations(&pool).await?;
        assert_eq!(applied(&pool).await?.last(), Some(&latest));
        Ok(())
    }

    /// A connection to the test's database as `application`.
    async fn connected_as(pool: &PgPool, application: &str) -> sqlx::PgConnection {
        use sqlx::Connection;
        let options = (*pool.connect_options())
            .clone()
            .application_name(application);
        sqlx::PgConnection::connect_with(&options)
            .await
            .expect("connecting")
    }

    #[sqlx::test]
    async fn migrating_down_waits_for_api_and_jobs_to_stop(pool: PgPool) -> Result<(), DownError> {
        let latest = latest_migration();
        // The one before it (numbers may skip one taken by another branch).
        let [.., before, _] = versions()[..] else {
            panic!("fewer than two migrations");
        };
        let psql = connected_as(&pool, "psql").await;
        assert_eq!(
            migrate_down(&pool, latest, false).await?,
            [] as [i64; 0],
            "others don't count"
        );

        let jobs = connected_as(&pool, JOBS).await;
        let api = connected_as(&pool, API).await;
        let refused = migrate_down(&pool, before, false).await;
        assert!(
            matches!(&refused, Err(DownError::InUse(s)) if s == &[API, JOBS]),
            "{refused:?}"
        );
        assert_eq!(
            refused.unwrap_err().to_string(),
            "pedagog-api and pedagog-jobs still connected to the database: stop them first"
        );
        assert_eq!(
            applied(&pool).await?.last(),
            Some(&latest),
            "nothing reverted"
        );

        assert_eq!(migrate_down(&pool, before, true).await?, [latest], "forced");
        drop((psql, jobs, api));
        Ok(())
    }

    #[sqlx::test]
    async fn a_lock_is_held_until_the_transaction_ends(pool: PgPool) -> sqlx::Result<()> {
        let mut first = pool.begin().await?;
        lock(&mut first, "dispatch:ll").await?;

        let mut other = pool.begin().await?;
        lock(&mut other, "dispatch:hw2").await?; // another key doesn't wait
        other.commit().await?;

        let waiting = {
            let pool = pool.clone();
            tokio::spawn(async move {
                let mut second = pool.begin().await?;
                lock(&mut second, "dispatch:ll").await?;
                second.commit().await
            })
        };
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(!waiting.is_finished(), "the same key waits");
        first.commit().await?;
        tokio::time::timeout(std::time::Duration::from_secs(5), waiting)
            .await
            .expect("released by the commit")
            .expect("task")?;
        Ok(())
    }
}
