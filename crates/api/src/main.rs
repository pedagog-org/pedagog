//! The public api: login, courses, rosters, and (through `jobs`) assignments,
//! submissions and results, filtered by who's asking.
//!
//! `pedagog-api` serves; `pedagog-api add-admin <email>` makes someone an
//! admin (how the first admin gets in); `pedagog-api migrate-down [--force]
//! <version>` reverts the migrations above `<version>` (rolling an upgrade
//! back), once api and jobs are stopped.

mod assignments;
mod auth;
mod client_errors;
mod command;
mod config;
mod courses;
mod dev;
mod error;
mod events;
mod exports;
mod files;
mod http;
mod mail;
mod members;
mod notices;
mod policy;
mod records;
mod registries;
mod registry_calls;
mod results;
mod roster;
mod sessions;
mod state;
mod student;
mod student_policy;
mod submissions;
#[cfg(test)]
mod testing;
mod users;
mod web;

use std::sync::Arc;
use std::time::Duration;

use pedagog_store::db;
use tokio::net::TcpListener;
use tokio::task::JoinSet;

use crate::auth::Authenticator;
use crate::config::Config;
use crate::mail::Mailer;
use crate::state::AppState;

const CLEANUP_EVERY: Duration = Duration::from_secs(3600);

fn main() -> anyhow::Result<()> {
    // sqlx and lettre both use rustls; pick ring explicitly, as jobs does.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let _telemetry = pedagog_telemetry::init(concat!("pedagog-api@", env!("CARGO_PKG_VERSION")))?;
    let args: Vec<String> = std::env::args().collect();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    match args.get(1).map(String::as_str) {
        Some("add-admin") => {
            let [_, _, email] = args.as_slice() else {
                anyhow::bail!("usage: pedagog-api add-admin <email>");
            };
            runtime.block_on(add_admin(email))
        }
        Some("migrate-down") => {
            let (to, force) = down_to(&args[2..])?;
            runtime.block_on(migrate_down(to, force))
        }
        Some(other) => {
            anyhow::bail!("unknown command {other:?} (expected none, add-admin or migrate-down)")
        }
        None => runtime.block_on(serve()),
    }
}

fn database_url() -> anyhow::Result<String> {
    std::env::var(config::DATABASE_URL)
        .map_err(|_| anyhow::anyhow!("{} must be set", config::DATABASE_URL))
}

/// `migrate-down`'s version (one whole number, 0 or more) and whether it's
/// `--force`d.
fn down_to(args: &[String]) -> anyhow::Result<(i64, bool)> {
    let usage = format!(
        "usage: pedagog-api migrate-down [--force] <version> (reverts every migration \
         above it; 0 reverts all; this build's latest is {}; refused while api or jobs \
         is connected, unless --force)",
        db::latest_migration()
    );
    let force = args.iter().any(|a| a == "--force");
    let rest: Vec<&String> = args.iter().filter(|a| *a != "--force").collect();
    let [version] = rest.as_slice() else {
        anyhow::bail!("{usage}");
    };
    match version.parse::<i64>() {
        Ok(v) if v >= 0 => Ok((v, force)),
        _ => anyhow::bail!("{version:?} isn't a migration version; {usage}"),
    }
}

/// Revert migrations without running any first, once api and jobs are stopped.
async fn migrate_down(to: i64, force: bool) -> anyhow::Result<()> {
    let pool = db::connect(&database_url()?, "pedagog-api migrate-down").await?;
    let reverted = match db::migrate_down(&pool, to, force).await {
        Err(e @ db::DownError::InUse(_)) => anyhow::bail!("{e} (or --force)"),
        other => other?,
    };
    if reverted.is_empty() {
        println!("nothing above {to} to revert");
    } else {
        let list: Vec<String> = reverted.iter().map(i64::to_string).collect();
        println!("reverted {}; the database is at {to}", list.join(", "));
    }
    Ok(())
}

async fn add_admin(email: &str) -> anyhow::Result<()> {
    let pool = db::connect(&database_url()?, "pedagog-api add-admin").await?;
    db::run_migrations(&pool).await?;
    match db::accounts::set_role(&pool, email, pedagog_store::GlobalRole::Admin).await? {
        db::accounts::RoleSet::Set { user, .. } => println!("{} is an admin", user.email),
        db::accounts::RoleSet::LastAdmin => unreachable!("making an admin never removes one"),
    }
    Ok(())
}

async fn serve() -> anyhow::Result<()> {
    let config = Config::from_env()?;
    let pool = db::connect(&config.database_url, db::API).await?;
    db::run_migrations(&pool).await?;
    let mailer = Mailer::smtp(&config.smtp)?;
    tracing::info!(
        smtp = %config.smtp.host, port = config.smtp.port, tls = ?config.smtp.tls,
        login = config.smtp.login.is_some(), "starting pedagog-api"
    );
    if config.dev_sign_in {
        tracing::warn!(
            "TESTING MODE ({}): anyone can sign in as anyone, with no code. Never set it where real people sign in.",
            config::DEV_SIGN_IN
        );
    }
    // Workspace copies go to object storage through the api (the daemon
    // never holds its credentials).
    let objects = match std::env::var(pedagog_store::objects::S3_ENDPOINT) {
        Ok(_) => Some(pedagog_store::objects::Objects::connect(
            &pedagog_store::objects::ObjectsConfig::from_env().map_err(anyhow::Error::msg)?,
        )?),
        Err(_) => None,
    };
    anyhow::ensure!(
        config.sessions.is_none() || objects.is_some(),
        "sessions are on, so object storage must be set ({}, …)",
        pedagog_store::objects::S3_ENDPOINT
    );
    let state = AppState {
        pool,
        config: Arc::new(config),
        mailer,
        auth: Authenticator::EmailCode,
        jobs: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(300))
            .build()?,
        events: events::Hub::new(),
        client_errors: Default::default(),
        objects,
        manifests: Default::default(),
        blob_uploads: Arc::new(tokio::sync::Semaphore::new(state::BLOB_UPLOADS)),
    };

    // Background work owned here: if it stops, the service exits and is restarted.
    let mut background = JoinSet::new();
    background.spawn(cleanup(state.clone()));
    background.spawn(notices::run(state.clone()));
    background.spawn(events::listen(state.pool.clone(), state.events.clone()));

    let addr = state.config.listen_addr.clone();
    let internal_addr = state.config.internal_listen_addr.clone();
    let web = state.config.web_dir.clone();
    let internal = http::internal_router(state.clone());
    let router = http::router(state)?;
    let listener = TcpListener::bind(&addr).await?;
    let internal_listener = TcpListener::bind(&internal_addr).await?;
    tracing::info!(%addr, %internal_addr, web = ?web, "listening");
    tokio::select! {
        served = axum::serve(listener, router) => served?,
        served = axum::serve(internal_listener, internal) => served?,
        Some(stopped) = background.join_next() => {
            anyhow::bail!("a background task stopped: {stopped:?}");
        }
    }
    Ok(())
}

/// Forget expired sessions and login codes, hourly.
async fn cleanup(state: AppState) {
    loop {
        match db::accounts::delete_expired(&state.pool).await {
            Ok(n) if n > 0 => tracing::info!(removed = n, "expired sessions and codes removed"),
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "removing expired sessions failed"),
        }
        tokio::time::sleep(CLEANUP_EVERY).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn migrate_down_takes_one_version_and_maybe_force() {
        assert_eq!(down_to(&args(&["26"])).unwrap(), (26, false));
        assert_eq!(down_to(&args(&["0"])).unwrap(), (0, false));
        assert_eq!(down_to(&args(&["--force", "26"])).unwrap(), (26, true));
        assert_eq!(down_to(&args(&["26", "--force"])).unwrap(), (26, true));
        for bad in [
            &[][..],
            &["--force"],
            &["26", "25"],
            &["-1"],
            &["latest"],
            &["0026_runtime_params"],
            &["--forced", "26"],
        ] {
            let why = down_to(&args(bad)).unwrap_err().to_string();
            assert!(
                why.contains("usage: pedagog-api migrate-down [--force] <version>"),
                "{bad:?}: {why}"
            );
            assert!(
                why.contains(&format!("latest is {}", db::latest_migration())),
                "{why}"
            );
        }
    }
}
