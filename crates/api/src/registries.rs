//! Package registries on this instance (admins only): which the recipes
//! define and where each is (off, starting, ready, failed, an update
//! available), and turning them on, up and off. jobs reads the recipes
//! (`/internal/registries`) and runs the interfaces.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use pedagog_core::api::registries::{
    EnableRegistry, RecipeRegistry, RegistryChanged, RegistryState, RegistryView,
};
use pedagog_store::db::registries::{self as db, RegistryRow};

use crate::auth::CurrentUser;
use crate::error::{ApiError, internal, refused};
use crate::state::AppState;
use crate::users::require_admin;

/// Pedagog's own variables for an interface (`PEDAGOG_LISTEN`, …).
const RESERVED_ENV_PREFIX: &str = "PEDAGOG_";

/// `GET /api/registries`.
pub async fn list(
    State(state): State<AppState>,
    current: CurrentUser,
) -> Result<Json<Vec<RegistryView>>, ApiError> {
    require_admin(&current)?;
    let recipes = recipe_registries(&state).await?;
    let rows = db::all(&state.pool)
        .await
        .map_err(|e| internal("reading the registries", e))?;
    Ok(Json(views(&recipes, &rows)))
}

/// `POST /api/registries/{id}/enable`: from the recipes' image or `image`,
/// with `env`. Enabling one that's on replaces both, and it starts again.
pub async fn enable(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<String>,
    Json(body): Json<EnableRegistry>,
) -> Result<Json<RegistryChanged>, ApiError> {
    require_admin(&current)?;
    let recipes = recipe_registries(&state).await?;
    let recipe = recipes
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| not_in_recipes(&id))?;
    check_env(&body.env)?;
    let image = match (&body.image, &recipe.image) {
        (Some(image), _) => check_image(image)?,
        (None, Some(image)) => image.clone(),
        (None, None) => {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                format!(
                    "the recipes have no image for {id} (building one isn't supported yet): \
                     give one with --image"
                ),
            ));
        }
    };
    let env = serde_json::to_string(&body.env).map_err(|e| internal("writing the env", e))?;
    let row = db::enable(&state.pool, &id, &image, &env, Some(current.user.id))
        .await
        .map_err(|e| internal("enabling the registry", e))?;
    tracing::info!(by = current.user.id, %id, %image, "registry enabled");
    let mut warnings = vec![network_warning(recipe)];
    if recipe.image.as_deref().is_some_and(|r| r != image) {
        warnings.push(format!("{id} runs {image}, not the recipes' image"));
    }
    Ok(Json(RegistryChanged {
        registry: view(&id, Some(recipe), Some(&row)),
        warnings,
    }))
}

/// `POST /api/registries/{id}/upgrade`: run the recipes' image, keeping the
/// env.
pub async fn upgrade(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<RegistryChanged>, ApiError> {
    require_admin(&current)?;
    let recipes = recipe_registries(&state).await?;
    let recipe = recipes
        .iter()
        .find(|r| r.id == id)
        .ok_or_else(|| not_in_recipes(&id))?;
    let Some(image) = &recipe.image else {
        return Err(refused(
            StatusCode::CONFLICT,
            format!("the recipes have no image for {id}"),
        ));
    };
    let row = db::get(&state.pool, &id)
        .await
        .map_err(|e| internal("reading the registry", e))?
        .ok_or_else(|| not_enabled(&id))?;
    if &row.image == image {
        return Err(refused(
            StatusCode::CONFLICT,
            format!("{id} already runs the recipes' image"),
        ));
    }
    let row = db::upgrade(&state.pool, &id, image)
        .await
        .map_err(|e| internal("upgrading the registry", e))?
        .ok_or_else(|| not_enabled(&id))?;
    tracing::info!(by = current.user.id, %id, %image, "registry upgraded");
    Ok(Json(RegistryChanged {
        registry: view(&id, Some(recipe), Some(&row)),
        warnings: Vec::new(),
    }))
}

/// `POST /api/registries/{id}/disable`: jobs then removes its interface.
pub async fn disable(
    State(state): State<AppState>,
    current: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<RegistryChanged>, ApiError> {
    require_admin(&current)?;
    if !db::disable(&state.pool, &id)
        .await
        .map_err(|e| internal("disabling the registry", e))?
    {
        return Err(not_enabled(&id));
    }
    tracing::info!(by = current.user.id, %id, "registry disabled");
    // It's off whether or not jobs can say what the recipes hold.
    let (recipe, warnings) = match recipe_registries(&state).await {
        Ok(recipes) => (recipes.into_iter().find(|r| r.id == id), Vec::new()),
        Err(e) => (None, vec![e.error]),
    };
    Ok(Json(RegistryChanged {
        registry: view(&id, recipe.as_ref(), None),
        warnings,
    }))
}

/// The recipes' registries, from jobs.
async fn recipe_registries(state: &AppState) -> Result<Vec<RecipeRegistry>, ApiError> {
    let url = format!("{}/internal/registries", state.config.jobs_url);
    let unreachable = |e: reqwest::Error| {
        tracing::error!(error = %e, "jobs is unreachable");
        refused(
            StatusCode::BAD_GATEWAY,
            "the build service is unreachable, so the recipes' registries aren't known",
        )
    };
    let reply = state.jobs.get(url).send().await.map_err(unreachable)?;
    if !reply.status().is_success() {
        return Err(refused(
            StatusCode::BAD_GATEWAY,
            format!(
                "the build service can't read the recipes' registries ({})",
                reply.status()
            ),
        ));
    }
    reply
        .json()
        .await
        .map_err(|e| internal("reading the recipes' registries", e))
}

fn not_in_recipes(id: &str) -> ApiError {
    refused(
        StatusCode::NOT_FOUND,
        format!("the recipes define no registry {id:?}"),
    )
}

fn not_enabled(id: &str) -> ApiError {
    refused(StatusCode::NOT_FOUND, format!("{id} isn't enabled"))
}

/// Environment variable names, but none of Pedagog's own.
fn check_env(env: &BTreeMap<String, String>) -> Result<(), ApiError> {
    for key in env.keys() {
        let mut chars = key.chars();
        let named = chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !named {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                format!("{key:?} isn't a variable name (letters, digits and _)"),
            ));
        }
        if key.starts_with(RESERVED_ENV_PREFIX) {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                format!("{key} is Pedagog's to set ({RESERVED_ENV_PREFIX}… variables are)"),
            ));
        }
    }
    Ok(())
}

fn check_image(image: &str) -> Result<String, ApiError> {
    let image = image.trim();
    if image.is_empty() || image.contains(char::is_whitespace) {
        return Err(refused(
            StatusCode::BAD_REQUEST,
            format!("{image:?} isn't an image reference"),
        ));
    }
    Ok(image.to_owned())
}

/// Until Cilium, the fence lets an interface reach any public address.
fn network_warning(recipe: &RecipeRegistry) -> String {
    let hosts = if recipe.network.is_empty() {
        "names no hosts".to_owned()
    } else {
        format!("names its hosts ({})", recipe.network.join(", "))
    };
    format!(
        "{}'s recipe {hosts}, but host rules aren't enforced yet: its interface can reach any public address",
        recipe.id
    )
}

/// `sha256:…` after the `@`, if pinned.
fn digest(image: &str) -> Option<&str> {
    image.split_once('@').map(|(_, digest)| digest)
}

/// The recipes name an image whose digest isn't the one running.
fn update_available(running: &str, recipes: Option<&str>) -> bool {
    recipes.is_some_and(|r| match (digest(r), digest(running)) {
        (Some(theirs), Some(ours)) => theirs != ours,
        _ => r != running,
    })
}

fn view(id: &str, recipe: Option<&RecipeRegistry>, row: Option<&RegistryRow>) -> RegistryView {
    let recipes_image = recipe.and_then(|r| r.image.clone());
    let Some(row) = row else {
        return RegistryView {
            id: id.to_owned(),
            state: RegistryState::Off,
            reason: None,
            image: None,
            env: BTreeMap::new(),
            enabled_at: None,
            enabled_by: None,
            recipes_image,
            in_recipes: recipe.is_some(),
            update_available: false,
        };
    };
    let state = match row.state {
        db::RegistryState::Starting => RegistryState::Starting,
        db::RegistryState::Ready => RegistryState::Ready,
        db::RegistryState::Failed => RegistryState::Failed,
    };
    RegistryView {
        id: id.to_owned(),
        state,
        reason: row.reason.clone(),
        image: Some(row.image.clone()),
        env: serde_json::from_str(&row.env).unwrap_or_default(),
        enabled_at: Some(row.enabled_at.clone()),
        enabled_by: row.enabled_by.clone(),
        update_available: update_available(&row.image, recipes_image.as_deref()),
        recipes_image,
        in_recipes: recipe.is_some(),
    }
}

/// Every registry in the recipes, and any enabled one they no longer define,
/// by id.
fn views(recipes: &[RecipeRegistry], rows: &[RegistryRow]) -> Vec<RegistryView> {
    let mut ids: Vec<&str> = recipes
        .iter()
        .map(|r| r.id.as_str())
        .chain(rows.iter().map(|r| r.id.as_str()))
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids.into_iter()
        .map(|id| {
            view(
                id,
                recipes.iter().find(|r| r.id == id),
                rows.iter().find(|r| r.id == id),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    use pedagog_store::db::accounts;
    use sqlx::PgPool;

    use crate::testing::{RECIPES_IMAGE, get, json, login, post, serve_full};

    const LOCAL: &str = "localhost/registry-open-vsx:dev";

    #[test]
    fn an_update_is_another_digest() {
        let old = "ghcr.io/x/open-vsx:0.1.0@sha256:aa";
        let new = "ghcr.io/x/open-vsx:0.2.0@sha256:bb";
        assert!(!update_available(old, Some(old)));
        assert!(
            !update_available("ghcr.io/x/open-vsx@sha256:aa", Some(old)),
            "the same digest under another tag"
        );
        assert!(update_available(old, Some(new)));
        assert!(update_available(LOCAL, Some(new)), "a local build");
        assert!(!update_available(old, None), "nothing in the recipes");
    }

    #[test]
    fn variables_are_named_and_not_pedagogs() {
        let env = |k: &str| BTreeMap::from([(k.to_owned(), "x".to_owned())]);
        assert!(check_env(&env("OPEN_VSX_URL")).is_ok());
        assert!(check_env(&env("_x1")).is_ok());
        for bad in ["", "1A", "A-B", "A B", "PEDAGOG_LISTEN"] {
            assert_eq!(
                check_env(&env(bad)).unwrap_err().status,
                StatusCode::BAD_REQUEST,
                "{bad:?}"
            );
        }
        assert!(check_image(" a b ").is_err());
        assert_eq!(check_image(" x:1 ").unwrap(), "x:1");
    }

    /// root (an admin) and prof (staff, not an admin), with tokens.
    async fn admin_and_staff(pool: &PgPool) -> (String, String, String) {
        let (url, outbox, _) = serve_full(pool.clone()).await;
        let root = accounts::upsert_user(pool, "root@ufl.edu", "Root")
            .await
            .unwrap();
        accounts::set_role(pool, &root.email, pedagog_store::GlobalRole::Admin)
            .await
            .unwrap();
        accounts::upsert_user(pool, "prof@ufl.edu", "Prof")
            .await
            .unwrap();
        let admin = login(&url, &outbox, "root@ufl.edu").await;
        let staff = login(&url, &outbox, "prof@ufl.edu").await;
        (url, admin, staff)
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn only_admins_manage_registries(pool: PgPool) {
        let (url, _, staff) = admin_and_staff(&pool).await;
        let r = get(&format!("{url}/registries"), &staff).await;
        assert_eq!(r.status(), 403);
        for action in ["enable", "upgrade", "disable"] {
            let r = post(
                &format!("{url}/registries/open-vsx/{action}"),
                serde_json::json!({}),
                Some(&staff),
            )
            .await;
            assert_eq!(r.status(), 403, "{action}");
        }
        assert!(db::all(&pool).await.unwrap().is_empty());
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_registry_is_enabled_upgraded_and_disabled(pool: PgPool) {
        let (url, admin, _) = admin_and_staff(&pool).await;
        let list = json(get(&format!("{url}/registries"), &admin).await).await;
        assert_eq!(list[0]["id"], "open-vsx");
        assert_eq!(list[0]["state"], "off");
        assert_eq!(list[0]["recipes_image"], RECIPES_IMAGE);

        let r = post(
            &format!("{url}/registries/open-vsx/enable"),
            serde_json::json!({"image": LOCAL, "env": {"OPEN_VSX_URL": "http://replay"}}),
            Some(&admin),
        )
        .await;
        assert_eq!(r.status(), 200);
        let changed: RegistryChanged = r.json().await.unwrap();
        assert_eq!(changed.registry.state, RegistryState::Starting);
        assert_eq!(changed.registry.image.as_deref(), Some(LOCAL));
        assert_eq!(changed.registry.env["OPEN_VSX_URL"], "http://replay");
        assert_eq!(changed.registry.enabled_by.as_deref(), Some("root@ufl.edu"));
        assert!(changed.registry.update_available);
        assert!(
            changed.warnings[0].contains("names its hosts (open-vsx.org)")
                && changed.warnings[0].contains("aren't enforced yet"),
            "{:?}",
            changed.warnings
        );
        assert!(changed.warnings[1].contains("not the recipes' image"));

        // jobs' test call.
        assert!(
            db::settle(
                &pool,
                "open-vsx",
                LOCAL,
                r#"{"OPEN_VSX_URL": "http://replay"}"#,
                None
            )
            .await
            .unwrap()
        );
        let list = json(get(&format!("{url}/registries"), &admin).await).await;
        assert_eq!(list[0]["state"], "ready");
        assert_eq!(list[0]["update_available"], true);

        let upgrade = format!("{url}/registries/open-vsx/upgrade");
        let changed: RegistryChanged = post(&upgrade, serde_json::json!({}), Some(&admin))
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(changed.registry.image.as_deref(), Some(RECIPES_IMAGE));
        assert_eq!(changed.registry.state, RegistryState::Starting);
        assert!(!changed.registry.update_available);
        assert_eq!(
            changed.registry.env["OPEN_VSX_URL"], "http://replay",
            "the env is kept"
        );
        let again = post(&upgrade, serde_json::json!({}), Some(&admin)).await;
        assert_eq!(again.status(), 409);

        let disable = format!("{url}/registries/open-vsx/disable");
        let changed: RegistryChanged = post(&disable, serde_json::json!({}), Some(&admin))
            .await
            .json()
            .await
            .unwrap();
        assert_eq!(changed.registry.state, RegistryState::Off);
        assert!(changed.registry.in_recipes);
        assert!(db::all(&pool).await.unwrap().is_empty());
        let again = post(&disable, serde_json::json!({}), Some(&admin)).await;
        assert_eq!(again.status(), 404);
        assert_eq!(json(again).await["error"], "open-vsx isn't enabled");
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn refusals_say_why(pool: PgPool) {
        let (url, admin, _) = admin_and_staff(&pool).await;
        let r = post(
            &format!("{url}/registries/pypi/enable"),
            serde_json::json!({}),
            Some(&admin),
        )
        .await;
        assert_eq!(r.status(), 404);
        assert_eq!(
            json(r).await["error"],
            "the recipes define no registry \"pypi\""
        );
        let r = post(
            &format!("{url}/registries/open-vsx/upgrade"),
            serde_json::json!({}),
            Some(&admin),
        )
        .await;
        assert_eq!(r.status(), 404, "not enabled");
        let r = post(
            &format!("{url}/registries/open-vsx/enable"),
            serde_json::json!({"env": {"PEDAGOG_LISTEN": "0.0.0.0:1"}}),
            Some(&admin),
        )
        .await;
        assert_eq!(r.status(), 400);
        assert!(db::all(&pool).await.unwrap().is_empty());
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_enabled_registry_the_recipes_dropped_is_still_listed(pool: PgPool) {
        let (url, admin, _) = admin_and_staff(&pool).await;
        db::enable(&pool, "gone", LOCAL, "{}", None).await.unwrap();
        let list: Vec<RegistryView> = get(&format!("{url}/registries"), &admin)
            .await
            .json()
            .await
            .unwrap();
        let ids: Vec<&str> = list.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["gone", "open-vsx"]);
        assert!(!list[0].in_recipes);
        assert_eq!(list[0].state, RegistryState::Starting);
        assert!(!list[0].update_available);
    }
}
