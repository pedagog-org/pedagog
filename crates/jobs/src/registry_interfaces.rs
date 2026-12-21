//! Package registries' interfaces: runs each enabled registry's interface in
//! its namespace (`pedagog_k8s::registries`) and settles its state.
//!
//! It first installs the namespace's internet egress policy, with
//! `PEDAGOG_BLOCKED_CIDRS` (retried each tick until it's in). Then every tick
//! (or sooner, when a registry is enabled, changed or disabled),
//! under an advisory lock (one replica at a time), it:
//! - deletes the Deployment of every registry that's off (its Service and
//!   pods go with it);
//! - applies the Deployment of each enabled registry that has none, or runs
//!   another image or env; a settled registry whose Deployment went missing
//!   starts again;
//! - once a starting registry's rollout is done, calls `signals([])` on it
//!   through `HttpRunner`: an answer makes it ready, an error failed with the
//!   reason. A rollout that fails makes it failed too.
//!
//! The recipes' registries are read for the api (`/internal/registries`).

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use pedagog_core::api::registries::RecipeRegistry;
use pedagog_k8s::registries::{Interface, Registries, Rollout, Running};
use pedagog_registry::v1::{CallError, Client};
use pedagog_store::db::registries::{self as db, RegistryRow, RegistryState};
use sqlx::postgres::PgListener;

use crate::state::AppState;

const TICK: Duration = Duration::from_secs(5);
/// A Service can lag its pod's readiness: a test call that can't connect is
/// tried this many times, this far apart.
const TEST_TRIES: u32 = 3;
const TEST_PAUSE: Duration = Duration::from_secs(2);

/// The controller's loop; runs for the life of the service.
pub async fn run(state: AppState) {
    let mut wakes = None;
    let mut fenced = false;
    loop {
        if wakes.is_none() {
            wakes = listen(&state).await;
        }
        if !fenced {
            match state
                .registries
                .apply_fence(&state.config.blocked_cidrs)
                .await
            {
                Ok(()) => fenced = true,
                Err(e) => {
                    tracing::error!(error = %e, "installing the registries' egress policy failed")
                }
            }
        }
        if let Err(e) = tick(&state, &state.registries).await {
            tracing::warn!(error = %e, "registries tick failed");
        }
        match wakes.as_mut() {
            Some(listener) => {
                tokio::select! {
                    () = tokio::time::sleep(TICK) => {}
                    woke = listener.recv() => {
                        if let Err(e) = woke {
                            tracing::warn!(error = %e, "the registries controller's wake-ups failed; reconnecting");
                            wakes = None;
                        }
                    }
                }
            }
            None => tokio::time::sleep(TICK).await,
        }
    }
}

async fn listen(state: &AppState) -> Option<PgListener> {
    let connected = async {
        let mut listener = PgListener::connect_with(&state.pool).await?;
        listener.listen(db::WAKE_CHANNEL).await?;
        Ok::<_, sqlx::Error>(listener)
    };
    match connected.await {
        Ok(listener) => Some(listener),
        Err(e) => {
            tracing::warn!(error = %e, "can't listen for registry wake-ups; ticking only");
            None
        }
    }
}

async fn tick(state: &AppState, registries: &Registries) -> anyhow::Result<()> {
    let mut tx = state.pool.begin().await?;
    if !db::try_controller_lock(&mut tx).await? {
        return Ok(());
    }
    let rows = db::all(&state.pool).await?;
    let running = registries.running().await?;
    for step in reconcile(&rows, &running) {
        let done: anyhow::Result<()> = async {
            match &step {
                Step::Delete(name) => registries.delete(name).await?,
                Step::Apply { interface, restart } => {
                    registries.apply(interface).await?;
                    if *restart {
                        db::restart(&state.pool, &interface.id).await?;
                    }
                }
                Step::Test(row) => {
                    let failed = test_call(&registries.url(&row.id), TEST_PAUSE).await.err();
                    settle(state, row, failed.as_deref()).await?;
                }
                Step::Fail(row, why) => settle(state, row, Some(why)).await?,
            }
            Ok(())
        }
        .await;
        match done {
            Ok(()) => tracing::info!(step = %step, "registry"),
            Err(e) => tracing::warn!(step = %step, error = %e, "a registry step failed"),
        }
    }
    tx.commit().await?;
    Ok(())
}

async fn settle(state: &AppState, row: &RegistryRow, failed: Option<&str>) -> sqlx::Result<()> {
    if db::settle(&state.pool, &row.id, &row.image, &row.env, failed).await? {
        match failed {
            None => tracing::info!(registry = %row.id, "registry ready"),
            Some(why) => tracing::warn!(registry = %row.id, why, "registry failed"),
        }
    }
    Ok(())
}

/// One thing to do to bring the namespace and the store in step.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Delete(String),
    /// `restart`: the registry had settled, so it starts again.
    Apply {
        interface: Interface,
        restart: bool,
    },
    Test(RegistryRow),
    Fail(RegistryRow, String),
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Step::Delete(name) => write!(f, "delete {name}"),
            Step::Apply { interface, .. } => {
                write!(f, "apply {} ({})", interface.id, interface.image)
            }
            Step::Test(row) => write!(f, "test {}", row.id),
            Step::Fail(row, why) => write!(f, "fail {}: {why}", row.id),
        }
    }
}

/// The interface a registry's row asks for.
fn interface(row: &RegistryRow) -> Result<Interface, String> {
    let env: BTreeMap<String, String> = serde_json::from_str(&row.env)
        .map_err(|e| format!("its env isn't a map of strings: {e}"))?;
    Ok(Interface {
        id: row.id.clone(),
        image: row.image.clone(),
        env: env.into_iter().collect(),
    })
}

/// What the enabled `rows` and the namespace's `running` Deployments call for.
fn reconcile(rows: &[RegistryRow], running: &[Running]) -> Vec<Step> {
    let mut steps: Vec<Step> = running
        .iter()
        .filter(|r| !rows.iter().any(|row| row.id == r.id))
        .map(|r| Step::Delete(r.name.clone()))
        .collect();
    for row in rows {
        let starting = row.state == RegistryState::Starting;
        let wanted = match interface(row) {
            Ok(wanted) => wanted,
            Err(why) => {
                if starting {
                    steps.push(Step::Fail(row.clone(), why));
                }
                continue;
            }
        };
        let step = match running.iter().find(|r| r.id == row.id) {
            Some(r) if r.runs(&wanted) => match (&r.rollout, starting) {
                (Rollout::Done, true) => Some(Step::Test(row.clone())),
                (Rollout::Failed(why), true) => Some(Step::Fail(row.clone(), why.clone())),
                _ => None,
            },
            _ => Some(Step::Apply {
                interface: wanted,
                restart: !starting,
            }),
        };
        steps.extend(step);
    }
    steps
}

/// `signals([])` on the interface at `url`: none when it answers. A call
/// that can't connect is tried again after `pause`.
async fn test_call(url: &str, pause: Duration) -> Result<(), String> {
    let client = Client::http(url);
    let mut unreachable = String::new();
    for attempt in 1..=TEST_TRIES {
        match client.signals(&[]).await {
            Ok(_) => return Ok(()),
            Err(CallError::Run { why }) => {
                unreachable = why;
                if attempt < TEST_TRIES {
                    tokio::time::sleep(pause).await;
                }
            }
            Err(e) => return Err(format!("its test call failed: {e}")),
        }
    }
    Err(format!("its interface can't be reached: {unreachable}"))
}

/// The registries the recipes in `dir` define, by id.
pub fn recipe_registries(dir: &Path) -> anyhow::Result<Vec<RecipeRegistry>> {
    let store = crate::dispatch::load_store(dir)?;
    Ok(store
        .registries()
        .into_iter()
        .map(|r| RecipeRegistry {
            id: r.id.to_string(),
            image: r.interface.image.as_ref().map(|i| i.reference.clone()),
            network: r.network.iter().map(ToString::to_string).collect(),
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGE: &str = "ghcr.io/pedagog-org/registry-open-vsx:0.1.0@sha256:aa";

    fn row(id: &str, state: RegistryState) -> RegistryRow {
        RegistryRow {
            id: id.into(),
            image: IMAGE.into(),
            env: r#"{"OPEN_VSX_URL": "http://replay"}"#.into(),
            enabled_at: "2026-12-20T00:00:00Z".into(),
            enabled_by: None,
            state,
            reason: None,
        }
    }

    fn running(row: &RegistryRow, rollout: Rollout) -> Running {
        let mut env = interface(row).unwrap().env;
        env.push(("PEDAGOG_LISTEN".into(), "0.0.0.0:8080".into()));
        env.push(("PEDAGOG_CALL_DEADLINE".into(), "15".into()));
        Running {
            id: row.id.clone(),
            name: format!("registry-{}", row.id),
            image: Some(row.image.clone()),
            env,
            rollout,
        }
    }

    #[test]
    fn deployments_follow_the_enabled_registries() {
        let new = row("new", RegistryState::Starting);
        let rolling = row("rolling", RegistryState::Starting);
        let rolled = row("rolled", RegistryState::Starting);
        let stuck = row("stuck", RegistryState::Starting);
        let ready = row("ready", RegistryState::Ready);
        let lost = row("lost", RegistryState::Ready);
        let off = row("off", RegistryState::Ready);
        let steps = reconcile(
            &[
                new.clone(),
                rolling.clone(),
                rolled.clone(),
                stuck.clone(),
                ready.clone(),
                lost.clone(),
            ],
            &[
                running(&off, Rollout::Done),
                running(&rolling, Rollout::Progressing),
                running(&rolled, Rollout::Done),
                running(&stuck, Rollout::Failed("its image can't be pulled".into())),
                running(&ready, Rollout::Done),
            ],
        );
        assert_eq!(
            steps,
            [
                Step::Delete("registry-off".into()),
                Step::Apply {
                    interface: interface(&new).unwrap(),
                    restart: false,
                },
                Step::Test(rolled),
                Step::Fail(stuck, "its image can't be pulled".into()),
                Step::Apply {
                    interface: interface(&lost).unwrap(),
                    restart: true,
                },
            ]
        );
    }

    #[test]
    fn a_changed_registry_is_applied_again() {
        let mut upgraded = row("open-vsx", RegistryState::Starting);
        let before = running(&upgraded, Rollout::Done);
        upgraded.image = "ghcr.io/pedagog-org/registry-open-vsx:0.2.0@sha256:bb".into();
        assert_eq!(
            reconcile(
                std::slice::from_ref(&upgraded),
                std::slice::from_ref(&before)
            ),
            [Step::Apply {
                interface: interface(&upgraded).unwrap(),
                restart: false,
            }],
            "not tested until the new image rolls out"
        );
        let mut changed = row("open-vsx", RegistryState::Starting);
        changed.env = "{}".into();
        assert!(matches!(
            reconcile(&[changed], &[before])[..],
            [Step::Apply { .. }]
        ));
    }

    #[test]
    fn a_failed_registry_waits_for_an_admin() {
        let failed = row("open-vsx", RegistryState::Failed);
        assert_eq!(
            reconcile(
                std::slice::from_ref(&failed),
                &[running(&failed, Rollout::Failed("crashing".into()))]
            ),
            []
        );
        let mut garbled = row("open-vsx", RegistryState::Starting);
        garbled.env = "[]".into();
        assert!(matches!(
            &reconcile(std::slice::from_ref(&garbled), &[])[..],
            [Step::Fail(_, why)] if why.starts_with("its env isn't a map of strings")
        ));
    }

    /// An interface stand-in answering `signals` with `answer`.
    async fn interface_answering(answer: serde_json::Value) -> String {
        let app = axum::Router::new().route(
            "/v1/signals",
            axum::routing::post(move || async move { axum::Json(answer) }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    #[tokio::test]
    async fn the_test_call_reports_what_went_wrong() {
        let ok =
            interface_answering(serde_json::json!({"contract": 1, "ok": {"signals": []}})).await;
        assert_eq!(test_call(&ok, Duration::ZERO).await, Ok(()));
        let down = interface_answering(serde_json::json!({
            "contract": 1, "error": {"kind": "unavailable", "why": "open-vsx.org is down"}
        }))
        .await;
        assert_eq!(
            test_call(&down, Duration::ZERO).await,
            Err("its test call failed: the registry says unavailable: open-vsx.org is down".into())
        );
        let newer =
            interface_answering(serde_json::json!({"contract": 2, "ok": {"signals": []}})).await;
        assert!(
            test_call(&newer, Duration::ZERO)
                .await
                .unwrap_err()
                .contains("speaks contract 2")
        );
    }

    #[tokio::test]
    async fn an_unreachable_interface_is_tried_again_then_failed() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let why = test_call(&url, Duration::ZERO).await.unwrap_err();
        assert!(why.starts_with("its interface can't be reached: "), "{why}");
    }

    #[test]
    fn the_recipes_registries_are_read() {
        let dir =
            std::env::temp_dir().join(format!("jobs-recipe-registries-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("registries")).unwrap();
        let digest = "sha256:".to_owned() + &"ab".repeat(32);
        std::fs::write(
            dir.join("registries/open-vsx.yaml"),
            format!(
                "id: open-vsx\nnamespace: vscode\ncontract: 1\n\
                 interface: {{ image: \"ghcr.io/x/open-vsx:1@{digest}\" }}\n\
                 network: [open-vsx.org]\n\
                 install: {{ build: \"i {{file}}\", session: \"i {{file}}\" }}\n"
            ),
        )
        .unwrap();
        let found = recipe_registries(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            found.unwrap(),
            [RecipeRegistry {
                id: "open-vsx".into(),
                image: Some(format!("ghcr.io/x/open-vsx:1@{digest}")),
                network: vec!["open-vsx.org".into()],
            }]
        );
    }
}
