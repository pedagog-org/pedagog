//! code-server, beside the daemon: whether it answers, and when it last had
//! a tab. Its `/healthz` says `lastHeartbeat` (ms), which moves while a tab
//! is connected (and not for `/healthz` itself); the daemon passes it on as
//! the session's heartbeat, which the controller's idle stop reads.

use pedagog_core::api::Heartbeat;
use pedagog_core::clock::from_millis;
use serde::Deserialize;
use time::format_description::well_known::Rfc3339;

use crate::{Config, Shared};

/// code-server's `/healthz`.
#[derive(Debug, Deserialize)]
struct Healthz {
    #[serde(rename = "lastHeartbeat", default)]
    last_heartbeat: i64,
}

/// Poll code-server and report its tabs, for the life of the daemon.
pub async fn watch(config: Config, shared: Shared, client: reqwest::Client) {
    let mut tick = tokio::time::interval(config.poll);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The last tab the api has heard of.
    let mut reported = 0;
    loop {
        tick.tick().await;
        let health = healthz(&config, &client).await;
        if let Ok(mut m) = shared.lock() {
            m.set_workspace_up(health.is_some());
        }
        let Some(last) = health.map(|h| h.last_heartbeat) else {
            continue;
        };
        if last <= reported {
            continue; // no tab yet, or nothing new
        }
        match beat(&config, &client, last).await {
            Ok(()) => reported = last,
            Err(why) => tracing::warn!(%why, "the heartbeat failed"),
        }
    }
}

async fn healthz(config: &Config, client: &reqwest::Client) -> Option<Healthz> {
    let response = client
        .get(format!("{}/healthz", config.workspace))
        .timeout(std::time::Duration::from_secs(5))
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    serde_json::from_slice(&response.bytes().await.ok()?).ok()
}

/// `POST /api/session/heartbeat`: code-server last had a tab at `last` (ms).
async fn beat(config: &Config, client: &reqwest::Client, last: i64) -> Result<(), String> {
    let token = std::fs::read_to_string(&config.token_file)
        .map_err(|e| format!("reading {}: {e}", config.token_file.display()))?;
    let body = Heartbeat {
        last_tab: from_millis(last)
            .format(&Rfc3339)
            .map_err(|e| e.to_string())?,
    };
    let response = client
        .post(format!("{}/api/session/heartbeat", config.api))
        .bearer_auth(token.trim())
        .header("content-type", "application/json")
        .body(serde_json::to_vec(&body).map_err(|e| e.to_string())?)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    match response.status() {
        s if s.is_success() => Ok(()),
        s => Err(format!(
            "{s}: {}",
            response.text().await.unwrap_or_default().trim()
        )),
    }
}
