//! Terminal records, from a session's daemon (with its session's token, as
//! for its copies): the attempt's record goes in with each checkpoint,
//! replacing the last, and once more as the attempt ends; a new pod's daemon
//! reads it back to carry on from it.
//!
//! - `GET /api/session/record` ([`RecordState`]): the record so far and the
//!   student's `terminal_output_limit`;
//! - `PUT /api/session/record` ([`RecordUpload`]): the record, capped again
//!   to the limit here (a policy may have changed), then [`RecordSaved`].
//!
//! Like the copies: a live session's token does both; once stopped, its
//! ended attempt's final record (before the final copy), or after a stop for
//! idle, one last checkpoint's.

use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use pedagog_core::api::{RecordSaved, RecordState, RecordUpload};
use pedagog_core::terminals::TerminalRecord;
use pedagog_store::db::terminals::{self as db, NewRecord};
use pedagog_store::objects::terminal_record_key;

use crate::error::{ApiError, internal, refused};
use crate::files::{holder, objects, rules};
use crate::sessions::rfc3339;
use crate::state::AppState;

fn count(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// `GET /api/session/record`.
pub async fn get(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<RecordState>, ApiError> {
    let objects = objects(&state)?;
    let c = holder(&state, &headers).await?.live()?.c;
    let limit = rules(&c)?.terminal_output_limit.get();
    let row = db::get(&state.pool, c.attempt.id)
        .await
        .map_err(|e| internal("reading the terminal record", e))?;
    let Some(row) = row else {
        return Ok(Json(RecordState {
            limit,
            record: None,
            finished: false,
        }));
    };
    let bytes = objects
        .get(&row.object)
        .await
        .map_err(|e| internal("reading the terminal record", e))?;
    let record: TerminalRecord =
        serde_json::from_slice(&bytes).map_err(|e| internal("reading the terminal record", e))?;
    Ok(Json(RecordState {
        limit,
        record: Some(record),
        finished: row.finished,
    }))
}

/// `PUT /api/session/record`.
pub async fn put(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<RecordUpload>,
) -> Result<Json<RecordSaved>, ApiError> {
    let objects = objects(&state)?;
    let h = holder(&state, &headers).await?;
    let allowed = if body.finished {
        h.may_send_final()
    } else {
        h.live || h.may_send_stop_checkpoint()
    };
    if !allowed {
        let why = if body.finished {
            "the final terminal record is sent once the attempt has ended"
        } else {
            "this session has stopped"
        };
        return Err(refused(StatusCode::CONFLICT, why));
    }
    let c = h.c;
    let limit = rules(&c)?.terminal_output_limit.get();
    let mut record = TerminalRecord::default();
    record.append(body.record, limit);
    let json = serde_json::to_vec(&record).map_err(|e| internal("writing the record", e))?;
    let key = terminal_record_key(&c.attempt.uid, body.finished);
    let finished = db::get(&state.pool, c.attempt.id)
        .await
        .map_err(|e| internal("reading the terminal record", e))?
        .is_some_and(|r| r.finished);
    if finished {
        return Err(refused(
            StatusCode::CONFLICT,
            "this attempt's terminal record is final",
        ));
    }
    objects
        .put(&key, json)
        .await
        .map_err(|e| internal("storing the terminal record", e))?;
    let new = NewRecord {
        attempt: c.attempt.id,
        object: &key,
        terminals: count(record.terminals.len()),
        commands: count(record.commands.len()),
        outside: count(record.outside.len()),
        output_bytes: i64::try_from(record.output_bytes).unwrap_or(i64::MAX),
        finished: body.finished,
    };
    let row = db::save(&state.pool, &new)
        .await
        .map_err(|e| internal("recording the terminal record", e))?
        .ok_or_else(|| {
            refused(
                StatusCode::CONFLICT,
                "this attempt's terminal record is final",
            )
        })?;
    Ok(Json(RecordSaved {
        saved_at: rfc3339(row.saved_ms).unwrap_or_default(),
        limit,
    }))
}

#[cfg(test)]
mod tests {
    use pedagog_core::terminals::{EDGE, Terminal};
    use pedagog_store::db::sessions as store;
    use sqlx::PgPool;

    use crate::files::tests::{alices_session, send};

    fn record(output: &str) -> serde_json::Value {
        let mut r = pedagog_core::terminals::TerminalRecord::default();
        r.terminals.push(Terminal {
            id: 1,
            label: "Terminal 1".into(),
            command: None,
            opened_at: "2026-12-21T10:00:00Z".into(),
            closed_at: None,
            exit: None,
        });
        r.add_output(1, "2026-12-21T10:00:01Z", output, u64::MAX);
        serde_json::to_value(r).unwrap()
    }

    async fn put(url: &str, finished: bool, output: &str) -> (u16, serde_json::Value) {
        let body = serde_json::json!({"final": finished, "record": record(output)});
        let r = reqwest::Client::new()
            .put(format!("{url}/session/record"))
            .bearer_auth("daemon-token")
            .json(&body)
            .send()
            .await
            .unwrap();
        let status = r.status().as_u16();
        (status, r.json().await.unwrap_or_default())
    }

    async fn get(url: &str) -> (u16, serde_json::Value) {
        let r = send(
            reqwest::Method::GET,
            &format!("{url}/session/record"),
            "daemon-token",
            None,
        )
        .await;
        let status = r.status().as_u16();
        (status, r.json().await.unwrap_or_default())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_record_is_kept_with_the_attempt_and_read_back(pool: PgPool) -> sqlx::Result<()> {
        let (url, _) = alices_session(&pool, None).await;
        let (status, state) = get(&url).await;
        assert_eq!(status, 200, "{state}");
        assert_eq!(state["limit"], 10_000_000, "10MB unless a policy says");
        assert_eq!(state["record"], serde_json::Value::Null);
        let (status, saved) = put(&url, false, "hello\n").await;
        assert_eq!(status, 200, "{saved}");
        assert!(saved["saved_at"].as_str().is_some());
        put(&url, false, "hello again\n").await;
        let (_, state) = get(&url).await;
        assert_eq!(state["record"]["output"][0]["text"], "hello again\n");
        assert_eq!(state["finished"], false);
        let (status, _) = put(&url, true, "x").await;
        assert_eq!(status, 409, "not final before the attempt ends");
        let nobody = send(
            reqwest::Method::GET,
            &format!("{url}/session/record"),
            "someone-else",
            None,
        )
        .await;
        assert_eq!(nobody.status(), 401);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn the_api_caps_a_record_to_the_students_limit(pool: PgPool) -> sqlx::Result<()> {
        let policy = serde_json::json!({"workspace": {"terminal_output_limit": "1KB"}});
        let (url, _) = alices_session(&pool, Some(policy)).await;
        let (status, saved) = put(&url, false, &"y".repeat(5000)).await;
        assert_eq!((status, saved["limit"].as_u64()), (200, Some(1000)));
        let (_, state) = get(&url).await;
        let r: pedagog_core::terminals::TerminalRecord =
            serde_json::from_value(state["record"].clone()).unwrap();
        assert_eq!(r.output_bytes, 5000);
        assert_eq!(r.kept_bytes(), 1000.min(2 * EDGE));
        assert_eq!(r.gap.unwrap().bytes, 4000);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_ended_attempts_final_record_comes_once_before_its_final_copy(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (url, id) = alices_session(&pool, None).await;
        put(&url, false, "during\n").await;
        let attempt = store::session(&pool, id).await?.unwrap().attempt.id;
        let change = store::Change {
            actor: None,
            details: "{}",
        };
        store::end(&pool, attempt, store::EndedHow::Time, None, change).await?;
        assert_eq!(get(&url).await.0, 401, "stopped: nothing to read back");
        assert_eq!(put(&url, false, "late\n").await.0, 409);
        let (status, saved) = put(&url, true, "during\nthe end\n").await;
        assert_eq!(status, 200, "{saved}");
        assert_eq!(put(&url, true, "again\n").await.0, 409, "once");
        let row = pedagog_store::db::terminals::get(&pool, attempt)
            .await?
            .unwrap();
        assert!(row.finished && row.object.ends_with("/final.json"));
        assert_eq!(row.output_bytes, 15);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn an_idle_stop_saves_one_last_record(pool: PgPool) -> sqlx::Result<()> {
        let (url, id) = alices_session(&pool, None).await;
        store::stop(&pool, id, store::StopReason::Idle).await?;
        assert_eq!(put(&url, false, "before the stop\n").await.0, 200);
        assert_eq!(put(&url, true, "x").await.0, 409, "not ended");
        Ok(())
    }
}
