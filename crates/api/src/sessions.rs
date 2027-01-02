//! Workspace sessions: students start, follow, open and end them; staff
//! change their time, stop them for later, continue, end and restart them
//! (each in the student's History); the daemon follows its session (a stream
//! of server-sent events) and reports heartbeats with its session's token,
//! with its student's permissions; and Traefik asks ForwardAuth about every request to a
//! session's host. All of it is off (404, or 401 for ForwardAuth) unless
//! `PEDAGOG_SESSIONS` turns sessions on.
//!
//! A session's host gets its own cookie from a one-time link: the link's
//! request (`?pedagog_link=…`) is answered by ForwardAuth with the cookie and
//! a redirect to the same page without the link. Each link makes its tab the
//! newest; older tabs' cookies stop getting in. The app's sign-in cookie
//! never reaches a session host.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::time::Duration;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::header::{COOKIE, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use futures::Stream;
use pedagog_core::api::{
    ContinueSession, Heartbeat, MySession, SessionLink, SessionView, StaffMessage, StartSession,
    StartingView, StreamClock, StreamNotice, StreamState, TimeChange, TimeChanged, stream,
};
use pedagog_core::clock::{SHORTEST_NOTICE, from_millis, millis};
use pedagog_core::recipe::limits::Limit;
use pedagog_core::recipe::policy::Acceptance;
use pedagog_store::PlatformKind;
use pedagog_store::db::sessions::{
    self as db, AttemptState, Change, Context, EndedHow, Grant, Start, Started,
};
use pedagog_store::db::{accounts, assignments as builds_db};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::broadcast;

use crate::assignments::find;
use crate::auth::{CurrentUser, hash_token, new_token};
use crate::config::SessionHosts;
use crate::courses::{Need, require};
use crate::error::{ApiError, internal, refused, unauthorized};
use crate::events;
use crate::state::AppState;

/// A session host's cookie.
pub const TAB_COOKIE: &str = "pedagog_ws";
/// The one-time link's query parameter.
const LINK_PARAM: &str = "pedagog_link";
/// How long a one-time link works.
const LINK_SECS: i64 = 60;

pub(crate) fn hosts(state: &AppState) -> Result<&SessionHosts, ApiError> {
    state
        .config
        .sessions
        .as_ref()
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, "workspace sessions are off"))
}

pub(crate) fn now_ms() -> i64 {
    millis(OffsetDateTime::now_utc())
}

pub(crate) fn rfc3339(ms: i64) -> Option<String> {
    from_millis(ms).format(&Rfc3339).ok()
}

fn parse_time(what: &str, text: &str) -> Result<i64, ApiError> {
    OffsetDateTime::parse(text.trim(), &Rfc3339)
        .map(millis)
        .map_err(|_| {
            refused(
                StatusCode::BAD_REQUEST,
                format!("{what}: {text:?} isn't a time like 2026-12-01T10:30:00-05:00"),
            )
        })
}

/// A random code for a session's host: 4 of `a-z0-9`.
fn host_code() -> Result<String, ApiError> {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let mut bytes = [0u8; 4];
    getrandom::fill(&mut bytes).map_err(|e| internal("picking a host", e))?;
    // 256 isn't a multiple of 36: a slight bias, harmless in a host name.
    Ok(bytes
        .iter()
        .map(|b| ALPHABET[usize::from(*b) % ALPHABET.len()] as char)
        .collect())
}

/// When `c`'s attempt ends (ms), once its clock has started (or an end is set).
fn ends_ms(c: &Context) -> Result<Option<i64>, ApiError> {
    if c.attempt.ready_ms.is_none() && c.attempt.end_override_ms.is_none() {
        return Ok(None);
    }
    c.ending(now_ms())
        .map(|e| e.map(|(end, _)| end))
        .map_err(|e| internal("reading the clock", e))
}

pub(crate) async fn view(
    state: &AppState,
    hosts: &SessionHosts,
    c: &Context,
) -> Result<SessionView, ApiError> {
    let s = c
        .session
        .as_ref()
        .ok_or_else(|| internal("reading the session", "an attempt without one"))?;
    let session = match (s.stopped_ms, s.pod.as_ref(), s.ready_ms) {
        (Some(_), _, _) => "stopped",
        (None, None, _) => "queued",
        (None, Some(_), None) => "starting",
        (None, Some(_), Some(_)) => "ready",
    };
    let queue_position = if session == "queued" {
        db::queue_position(&state.pool, c.attempt.id)
            .await
            .map_err(|e| internal("reading the queue", e))?
    } else {
        None
    };
    let message_from = match c.attempt.message {
        Some(_) => db::message_from(&state.pool, c.attempt.id)
            .await
            .map_err(|e| internal("reading the message", e))?,
        None => None,
    };
    let a = &c.attempt;
    Ok(SessionView {
        id: s.id,
        attempt: c.attempt.number,
        state: c.attempt.state.to_string(),
        session: session.to_owned(),
        queue_position,
        ends_at: ends_ms(c)?.and_then(rfc3339),
        host: hosts.host(&c.slug, &s.host),
        stop_reason: s.stop_reason.map(|r| r.to_string()),
        ended_how: c.attempt.ended_how.map(|h| h.to_string()),
        message: a.message.clone(),
        message_by: message_from.as_ref().map(|(by, _)| by.clone()),
        message_at: message_from.and_then(|(_, at)| rfc3339(at)),
        queued_at: rfc3339(s.created_ms),
        stopped_at: s.stopped_ms.and_then(rfc3339),
        ended_at: a.ended_ms.and_then(rfc3339),
        saved_ms: a
            .paused_remaining_ms
            .filter(|_| a.state == AttemptState::Paused),
        granted_ms: a.pending_ms.filter(|_| a.state == AttemptState::Resumable),
    })
}

/// What starting a fresh attempt now would give `user`.
fn starting(p: &crate::policy::Policy, user: i64) -> StartingView {
    let s = p
        .clock_for(Some(user))
        .starting_at(OffsetDateTime::now_utc());
    StartingView {
        get_minutes: s.get.map(|d| d.whole_minutes()),
        limit_minutes: s.limit.map(|d| d.whole_minutes()),
        short: s.short(),
    }
}

/// `POST …/assignments/{a}/sessions`: start a fresh attempt's workspace, or
/// continue the open one's.
pub async fn start(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    body: Option<Json<StartSession>>,
) -> Result<Response, ApiError> {
    let hosts = hosts(&state)?;
    let access = require(&state, &course, &current, Need::Member).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let build = match a.current_build_id {
        Some(b) => builds_db::build_by_id(&state.pool, b)
            .await
            .map_err(|e| internal("reading the build", e))?,
        None => None,
    }
    .ok_or_else(|| refused(StatusCode::CONFLICT, format!("{slug} has no build yet")))?;
    let workspace = build
        .settings
        .as_ref()
        .is_some_and(|s| s.platform == PlatformKind::Workspace);
    if !workspace {
        return Err(refused(
            StatusCode::CONFLICT,
            format!("{slug} isn't a workspace assignment: submit files to it instead"),
        ));
    }
    if build.session_image_ref.is_none() {
        return Err(refused(
            StatusCode::CONFLICT,
            format!("{slug}'s build has no session image: its instructor needs to upload it again"),
        ));
    }
    let p = crate::policy::policy_of(&state, &a).await?;
    let me = current.user.id;
    if let Acceptance::Closed(why) = p.dates_for(Some(me)).acceptance(OffsetDateTime::now_utc()) {
        return Err(refused(
            StatusCode::CONFLICT,
            format!("you can't start {slug}: {why}"),
        ));
    }
    let open = db::latest(&state.pool, a.id, me)
        .await
        .map_err(|e| internal("reading your attempts", e))?
        .is_some_and(|c| c.attempt.state != AttemptState::Ended);
    let confirmed = body.is_some_and(|b| b.confirm_short);
    let fresh = starting(&p, me);
    if !open && fresh.short && !confirmed {
        return Err(refused(
            StatusCode::CONFLICT,
            format!(
                "the assignment closes before your time limit is up: you'd get {} of your {} \
                 minutes; start with confirm_short to go ahead",
                fresh.get_minutes.unwrap_or(0),
                fresh.limit_minutes.unwrap_or(0)
            ),
        ));
    }
    let attempts = p.rules_for(Some(me)).attempts;
    let mut session = None;
    for _ in 0..5 {
        let code = host_code()?;
        let s = Start {
            assignment_id: a.id,
            user_id: me,
            build_id: build.id,
            host: &code,
            attempts,
        };
        match db::start(&state.pool, &s)
            .await
            .map_err(|e| internal("starting your workspace", e))?
        {
            Ok(Started::HostTaken) => continue,
            Ok(started) => {
                session = started.session();
                break;
            }
            Err(why) => return Err(refused(StatusCode::CONFLICT, why.0)),
        }
    }
    let id = session.ok_or_else(|| internal("picking a host", "every code was taken"))?;
    let c = context(&state, id).await?;
    tracing::info!(user = me, session = id, "session started");
    Ok((StatusCode::CREATED, Json(view(&state, hosts, &c).await?)).into_response())
}

/// `GET …/assignments/{a}/sessions/mine`.
pub async fn mine(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let hosts = hosts(&state)?;
    let access = require(&state, &course, &current, Need::Member).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let latest = db::latest(&state.pool, a.id, current.user.id)
        .await
        .map_err(|e| internal("reading your attempts", e))?;
    let session = match &latest {
        Some(c) => Some(view(&state, hosts, c).await?),
        None => None,
    };
    let open = latest
        .as_ref()
        .is_some_and(|c| c.attempt.state != AttemptState::Ended);
    let p = crate::policy::policy_of(&state, &a).await?;
    let me = current.user.id;
    let starting = (!open).then(|| starting(&p, me));
    let used = db::attempts_used(&state.pool, a.id, me)
        .await
        .map_err(|e| internal("reading your attempts", e))?;
    Ok(Json(MySession {
        session,
        starting,
        limit_minutes: p.clock_for(Some(me)).limit.map(|d| d.whole_minutes()),
        attempts_used: u32::try_from(used).unwrap_or(u32::MAX),
        attempts_limit: match p.rules_for(Some(me)).attempts {
            Limit::Unlimited => None,
            Limit::Max(n) => Some(n),
        },
    })
    .into_response())
}

pub(crate) async fn context(state: &AppState, id: i64) -> Result<Context, ApiError> {
    db::session(&state.pool, id)
        .await
        .map_err(|e| internal("reading the session", e))?
        .ok_or_else(|| refused(StatusCode::NOT_FOUND, format!("no session {id}")))
}

/// Session `id` of `course`, if the caller may `need` it: its student, or
/// staff. Every staff action is the same for graders and instructors.
async fn session_for(
    state: &AppState,
    current: &CurrentUser,
    course: &str,
    id: i64,
    need: Need,
) -> Result<Context, ApiError> {
    let c = context(state, id).await?;
    if c.course_id != course {
        return Err(refused(StatusCode::NOT_FOUND, format!("no session {id}")));
    }
    let own = c.attempt.user_id == current.user.id;
    match need {
        Need::Member if own => {
            require(state, course, current, Need::Member).await?;
        }
        Need::Member => {
            require(state, course, current, Need::See).await?;
        }
        Need::See | Need::Manage => {
            require(state, course, current, need).await?;
        }
    }
    Ok(c)
}

/// `POST …/sessions/{id}/end`: the student ends their attempt (their
/// workspace is kept; nothing is submitted for them).
pub async fn end(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
) -> Result<Response, ApiError> {
    let hosts = hosts(&state)?;
    let c = session_for(&state, &current, &course, id, Need::Member).await?;
    if c.attempt.user_id != current.user.id {
        return Err(refused(
            StatusCode::FORBIDDEN,
            "only its student ends a session this way; staff use …/end",
        ));
    }
    end_own(&state, &c, EndedHow::Student).await?;
    let c = context(&state, id).await?;
    Ok(Json(view(&state, hosts, &c).await?).into_response())
}

/// The student ends their own attempt `c` (`student`, or `submit_end`).
pub(crate) async fn end_own(state: &AppState, c: &Context, how: EndedHow) -> Result<(), ApiError> {
    let details = serde_json::json!({ "how": how.to_string() }).to_string();
    let ended = db::end(
        &state.pool,
        c.attempt.id,
        how,
        None,
        Change {
            actor: None,
            details: &details,
        },
    )
    .await
    .map_err(|e| internal("ending your session", e))?;
    if ended {
        Ok(())
    } else {
        Err(refused(
            StatusCode::CONFLICT,
            "this attempt has already ended",
        ))
    }
}

/// `POST …/sessions/{id}/open`: a one-time link to the student's ready
/// workspace. Opening it makes its tab the newest.
pub async fn open(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
) -> Result<Response, ApiError> {
    let hosts = hosts(&state)?;
    let c = session_for(&state, &current, &course, id, Need::Member).await?;
    if c.attempt.user_id != current.user.id {
        return Err(refused(
            StatusCode::FORBIDDEN,
            "only its student opens a workspace",
        ));
    }
    let s = c
        .session
        .as_ref()
        .ok_or_else(|| internal("reading the session", "none"))?;
    let token = new_token().map_err(|e| internal("making a link", e))?;
    let issued = db::issue_link(&state.pool, s.id, &hash_token(&token), LINK_SECS)
        .await
        .map_err(|e| internal("making a link", e))?;
    if !issued {
        return Err(refused(
            StatusCode::CONFLICT,
            "the workspace isn't ready (or has stopped)",
        ));
    }
    Ok(Json(SessionLink {
        url: format!("{}/?{LINK_PARAM}={token}", hosts.origin(&c.slug, &s.host)),
        expires_at: rfc3339(now_ms() + LINK_SECS * 1000).unwrap_or_default(),
    })
    .into_response())
}

fn open_attempt(c: &Context) -> Result<(), ApiError> {
    if c.attempt.state == AttemptState::Ended {
        Err(refused(StatusCode::CONFLICT, "this attempt has ended"))
    } else {
        Ok(())
    }
}

/// `POST …/sessions/{id}/time` (staff): add time, take it away or set the
/// end (an earlier end no sooner than 2 minutes from
/// now). The new end may pass the close; the reply says so.
pub async fn time(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
    Json(body): Json<TimeChange>,
) -> Result<Response, ApiError> {
    let hosts = hosts(&state)?;
    let earlier = match (body.add_minutes, &body.set_end) {
        (Some(m), None) if m > 0 => false,
        (Some(m), None) if m < 0 => true,
        (None, Some(_)) => true,
        _ => {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "give add_minutes (not 0) or set_end",
            ));
        }
    };
    let c = session_for(&state, &current, &course, id, Need::See).await?;
    open_attempt(&c)?;
    let clock = c.clock().map_err(|e| internal("reading the clock", e))?;
    let before = c
        .ending(now_ms())
        .map_err(|e| internal("reading the clock", e))?
        .map(|(end, _)| end);
    let soonest = now_ms() + SHORTEST_NOTICE.whole_milliseconds() as i64;
    let after = match (body.add_minutes, &body.set_end) {
        (Some(m), _) => before.map(|b| b + m * 60_000),
        (_, Some(at)) => Some(parse_time("set_end", at)?),
        _ => None,
    };
    // Only an earlier end needs notice: adding time never cuts anyone short.
    let paused = c.attempt.state == AttemptState::Paused;
    if let Some(end) = after
        && end < soonest
        && earlier
        && !paused
    {
        return Err(refused(
            StatusCode::CONFLICT,
            "that would end it less than 2 minutes from now; set an end at least 2 minutes away",
        ));
    }
    if body.add_minutes.is_some_and(|m| m < 0) && before.is_none() {
        return Err(refused(
            StatusCode::CONFLICT,
            "this attempt has no end to bring forward; set one instead",
        ));
    }
    let note = body
        .note
        .as_deref()
        .map(str::trim)
        .filter(|n| !n.is_empty());
    let details = serde_json::json!({
        "minutes": body.add_minutes,
        "from": before.and_then(rfc3339),
        "to": after.and_then(rfc3339),
        "note": note,
    })
    .to_string();
    let change = Change {
        actor: Some(current.user.id),
        details: &details,
    };
    let done = match (body.add_minutes, after) {
        (Some(m), _) => {
            let minutes = i32::try_from(m)
                .map_err(|_| refused(StatusCode::BAD_REQUEST, "that's too many minutes"))?;
            db::add_time(&state.pool, c.attempt.id, minutes, change).await
        }
        (None, Some(at)) => db::set_end(&state.pool, c.attempt.id, at, change).await,
        (None, None) => Ok(false),
    }
    .map_err(|e| internal("changing the time", e))?;
    if !done {
        return Err(refused(StatusCode::CONFLICT, "this attempt has ended"));
    }
    let c = context(&state, id).await?;
    let passes_close =
        matches!((ends_ms(&c)?, clock.close), (Some(end), Some(close)) if end > millis(close));
    tracing::info!(
        by = current.user.id,
        session = id,
        ?body,
        "session time changed"
    );
    Ok(Json(TimeChanged {
        session: view(&state, hosts, &c).await?,
        passes_close,
    })
    .into_response())
}

fn message(body: Option<Json<StaffMessage>>) -> Option<String> {
    body.and_then(|b| b.0.message)
        .map(|m| m.trim().to_owned())
        .filter(|m| !m.is_empty())
}

/// `POST …/sessions/{id}/stop` (staff): stop for later. The workspace
/// closes and the clock stops, keeping what's left for a Continue.
pub async fn stop(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
    body: Option<Json<StaffMessage>>,
) -> Result<Response, ApiError> {
    let hosts = hosts(&state)?;
    let c = session_for(&state, &current, &course, id, Need::See).await?;
    open_attempt(&c)?;
    let now = now_ms();
    let left = ends_ms(&c)?.map(|end| (end - now).max(0));
    let message = message(body);
    let details = serde_json::json!({ "left_ms": left, "message": message }).to_string();
    let done = db::stop_for_later(
        &state.pool,
        c.attempt.id,
        left,
        message.as_deref(),
        Change {
            actor: Some(current.user.id),
            details: &details,
        },
    )
    .await
    .map_err(|e| internal("stopping the session", e))?;
    if !done {
        return Err(refused(
            StatusCode::CONFLICT,
            "it's already stopped for later",
        ));
    }
    let c = context(&state, id).await?;
    Ok(Json(view(&state, hosts, &c).await?).into_response())
}

/// `POST …/sessions/{id}/continue` (staff): let a stopped-for-later
/// attempt start again, with what was left, N minutes, or until a time.
pub async fn resume(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
    body: Option<Json<ContinueSession>>,
) -> Result<Response, ApiError> {
    let hosts = hosts(&state)?;
    let c = session_for(&state, &current, &course, id, Need::See).await?;
    if c.attempt.state != AttemptState::Paused {
        return Err(refused(
            StatusCode::CONFLICT,
            "only an attempt stopped for later can continue",
        ));
    }
    let body = body.map(|b| b.0).unwrap_or_default();
    let grant = match (body.minutes, &body.until) {
        (Some(m), None) if m > 0 => Some(Grant::Ms(m * 60_000)),
        (None, Some(at)) => {
            let at = parse_time("until", at)?;
            if at <= now_ms() {
                return Err(refused(StatusCode::CONFLICT, "until must be in the future"));
            }
            Some(Grant::Until(at))
        }
        (None, None) => c.attempt.paused_remaining_ms.map(Grant::Ms),
        _ => {
            return Err(refused(
                StatusCode::BAD_REQUEST,
                "give minutes (more than 0) or until, or neither for the time that was left",
            ));
        }
    };
    let details = serde_json::json!({
        "ms": match grant { Some(Grant::Ms(ms)) => Some(ms), _ => None },
        "until": match grant { Some(Grant::Until(at)) => rfc3339(at), _ => None },
    })
    .to_string();
    let done = db::resume(
        &state.pool,
        c.attempt.id,
        grant,
        Change {
            actor: Some(current.user.id),
            details: &details,
        },
    )
    .await
    .map_err(|e| internal("continuing the session", e))?;
    if !done {
        return Err(refused(StatusCode::CONFLICT, "it isn't stopped for later"));
    }
    let c = context(&state, id).await?;
    Ok(Json(view(&state, hosts, &c).await?).into_response())
}

/// `POST …/sessions/{id}/end` for staff: end the attempt,
/// with a message for the student.
pub async fn staff_end(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
    body: Option<Json<StaffMessage>>,
) -> Result<Response, ApiError> {
    let hosts = hosts(&state)?;
    let c = session_for(&state, &current, &course, id, Need::See).await?;
    open_attempt(&c)?;
    let message = message(body);
    let details =
        serde_json::json!({ "how": EndedHow::Staff.to_string(), "message": message }).to_string();
    let done = db::end(
        &state.pool,
        c.attempt.id,
        EndedHow::Staff,
        message.as_deref(),
        Change {
            actor: Some(current.user.id),
            details: &details,
        },
    )
    .await
    .map_err(|e| internal("ending the session", e))?;
    if !done {
        return Err(refused(
            StatusCode::CONFLICT,
            "this attempt has already ended",
        ));
    }
    let c = context(&state, id).await?;
    Ok(Json(view(&state, hosts, &c).await?).into_response())
}

/// `POST …/sessions/{id}/end`: the student's own, or staff's.
pub async fn end_either(
    state: State<AppState>,
    current: CurrentUser,
    path: Path<(String, i64)>,
    body: Option<Json<StaffMessage>>,
) -> Result<Response, ApiError> {
    let own = context(&state, path.1)
        .await
        .is_ok_and(|c| c.attempt.user_id == current.user.id);
    if own {
        end(state, current, path).await
    } else {
        staff_end(state, current, path, body).await
    }
}

/// `POST …/sessions/{id}/restart` (staff): a new pod on the same
/// volume and host; the clock runs on.
pub async fn restart(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, id)): Path<(String, i64)>,
) -> Result<Response, ApiError> {
    let hosts = hosts(&state)?;
    let c = session_for(&state, &current, &course, id, Need::See).await?;
    open_attempt(&c)?;
    let restarted = db::restart(
        &state.pool,
        c.attempt.id,
        Change {
            actor: Some(current.user.id),
            details: "{}",
        },
    )
    .await
    .map_err(|e| internal("restarting the session", e))?
    .ok_or_else(|| refused(StatusCode::CONFLICT, "its workspace isn't running"))?;
    let c = context(&state, restarted).await?;
    Ok((StatusCode::CREATED, Json(view(&state, hosts, &c).await?)).into_response())
}

/// The daemon's token, from `Authorization: Bearer`.
pub(crate) fn daemon_token(headers: &HeaderMap) -> Result<String, ApiError> {
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|t| t.trim().to_owned())
        .ok_or_else(|| unauthorized("a session's token is needed"))
}

/// Whether `c`'s student still belongs to its course: the daemon has the
/// student's permissions, no more.
pub(crate) async fn still_member(state: &AppState, c: &Context) -> Result<bool, ApiError> {
    accounts::role_in(&state.pool, &c.course_id, c.attempt.user_id)
        .await
        .map(|role| role.is_some())
        .map_err(|e| internal("reading the student's role", e))
}

/// The live session whose daemon holds the request's token (its hash, and
/// the session): 401 for a wrong token or a stopped session, 403 once its
/// student has left the course.
async fn daemon_session(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(String, Context), ApiError> {
    let hash = hash_token(&daemon_token(headers)?);
    let c = db::by_token(&state.pool, &hash)
        .await
        .map_err(|e| internal("reading the session", e))?
        .ok_or_else(|| unauthorized("this session has stopped, or the token isn't one"))?;
    if !still_member(state, &c).await? {
        return Err(refused(
            StatusCode::FORBIDDEN,
            "this session's student is no longer in its course",
        ));
    }
    Ok((hash, c))
}

/// `POST /api/session/heartbeat` (the daemon, with its session's token).
pub async fn heartbeat(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(body): Json<Heartbeat>,
) -> Result<Response, ApiError> {
    hosts(&state)?;
    let (hash, _) = daemon_session(&state, &headers).await?;
    let at = parse_time("last_tab", &body.last_tab)?;
    let live = db::heartbeat(&state.pool, &hash, at)
        .await
        .map_err(|e| internal("recording the heartbeat", e))?;
    if !live {
        return Err(unauthorized(
            "this session has stopped, or the token isn't one",
        ));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

/// How often the daemon's stream says the server's time (and re-reads the
/// session, in case a change wasn't announced).
const CLOCK_EVERY: Duration = Duration::from_secs(10);
/// History kinds the student is told about in VS Code.
const NOTICES: [&str; 6] = [
    "time_added",
    "end_set",
    "stopped",
    "continued",
    "ended",
    "restarted",
];

fn now_text() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default()
}

fn event(name: &str, body: &impl serde::Serialize) -> Event {
    Event::default()
        .event(name)
        .data(serde_json::to_string(body).unwrap_or_default())
}

/// `GET /api/session/stream` (the daemon, with its session's token):
/// server-sent events of its session (first, and on every change), the
/// server's time, and what staff (or the clock) changed. It ends once the
/// session has stopped (after saying so) or its student left the course.
pub async fn stream(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>>>, ApiError> {
    let hosts = hosts(&state)?.clone();
    let (_, c) = daemon_session(&state, &headers).await?;
    let session = c
        .session
        .as_ref()
        .map(|s| s.id)
        .ok_or_else(|| internal("reading the session", "a token without one"))?;
    let mut tick = tokio::time::interval(CLOCK_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut follow = Follow {
        rx: state.events.subscribe(),
        state,
        hosts,
        session,
        assignment: c.attempt.assignment_id,
        user: c.attempt.user_id,
        tick,
        last: None,
        out: VecDeque::new(),
        over: false,
    };
    follow.show(Some(c)).await;
    let events = futures::stream::unfold(follow, |mut f| async move {
        loop {
            if let Some(e) = f.out.pop_front() {
                return Some((Ok(e), f));
            }
            if f.over {
                return None;
            }
            tokio::select! {
                got = f.rx.recv() => match got {
                    Ok(change) => f.take(&change).await,
                    Err(broadcast::error::RecvError::Lagged(_)) => f.refresh().await,
                    Err(broadcast::error::RecvError::Closed) => return None,
                },
                _ = f.tick.tick() => {
                    f.out.push_back(event(stream::CLOCK, &StreamClock { now: now_text() }));
                    f.refresh().await;
                }
            }
        }
    });
    Ok(Sse::new(events).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))))
}

/// One daemon's stream.
struct Follow {
    state: AppState,
    hosts: SessionHosts,
    session: i64,
    assignment: i64,
    user: i64,
    rx: broadcast::Receiver<events::Change>,
    tick: tokio::time::Interval,
    /// The session as last sent.
    last: Option<SessionView>,
    out: VecDeque<Event>,
    /// The session stopped or its student left: end once `out` is sent.
    over: bool,
}

impl Follow {
    async fn take(&mut self, change: &events::Change) {
        match change {
            events::Change::Student {
                assignment,
                user,
                what,
            } if *assignment == self.assignment && *user == self.user => {
                self.refresh().await;
                if NOTICES.contains(&what.as_str()) {
                    let message = match what.as_str() {
                        "stopped" | "ended" => self.last.as_ref().and_then(|v| v.message.clone()),
                        _ => None,
                    };
                    self.out.push_back(event(
                        stream::NOTICE,
                        &StreamNotice {
                            what: what.clone(),
                            at: now_text(),
                            message,
                        },
                    ));
                }
            }
            events::Change::Assignment { assignment, .. } if *assignment == self.assignment => {
                self.refresh().await;
            }
            _ => {}
        }
    }

    async fn refresh(&mut self) {
        match db::session(&self.state.pool, self.session).await {
            Ok(c) => self.show(c).await,
            Err(e) => {
                tracing::warn!(session = self.session, error = %e, "reading a daemon's session failed")
            }
        }
    }

    /// Queue `c`'s state if it changed; over once it has stopped, or its
    /// student left the course.
    async fn show(&mut self, c: Option<Context>) {
        let Some(c) = c else {
            self.over = true;
            return;
        };
        let shown = async {
            if !still_member(&self.state, &c).await? {
                return Ok(None);
            }
            view(&self.state, &self.hosts, &c).await.map(Some)
        };
        match shown.await {
            Ok(Some(v)) => {
                if self.last.as_ref() != Some(&v) {
                    self.out.push_back(event(
                        stream::STATE,
                        &StreamState {
                            now: now_text(),
                            session: v.clone(),
                        },
                    ));
                }
                self.over = v.session == "stopped";
                self.last = Some(v);
            }
            Ok(None) => self.over = true,
            Err(e) => {
                tracing::warn!(session = self.session, error = %e.error, "showing a daemon its session failed")
            }
        }
    }
}

/// Why ForwardAuth turned a request away (said to the browser).
fn denied(why: &str) -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(
            axum::http::header::CONTENT_TYPE,
            "text/plain; charset=utf-8",
        )],
        format!("{why}\n"),
    )
        .into_response()
}

/// Whether the browser is loading a tab's page, which may be sent elsewhere
/// (not a fetch, a socket, an asset or a webview's frame).
fn navigation(headers: &HeaderMap) -> bool {
    if header(headers, "x-forwarded-method").is_some_and(|m| m != "GET") {
        return false;
    }
    match header(headers, "sec-fetch-dest") {
        Some(dest) => dest == "document",
        None => header(headers, "accept").is_some_and(|a| a.contains("text/html")),
    }
}

/// To the assignment's page in Pedagog, which says why the workspace closed.
fn to_assignment(public_url: &str, course: &str, slug: &str) -> Response {
    // Absolute: Traefik resolves a relative one against the api's own address.
    let page = format!("{public_url}/courses/{course}/assignments/{slug}");
    (StatusCode::FOUND, [(LOCATION, page)]).into_response()
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

fn tab_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == TAB_COOKIE)
        .map(|(_, value)| value.to_owned())
}

/// The one-time link in `uri`, and `uri` without it.
fn take_link(uri: &str) -> Option<(String, String)> {
    let (path, query) = uri.split_once('?')?;
    let mut link = None;
    let rest: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            match pair
                .strip_prefix(LINK_PARAM)
                .and_then(|p| p.strip_prefix('='))
            {
                Some(value) => {
                    link = Some(value.to_owned());
                    false
                }
                None => true,
            }
        })
        .collect();
    // One leading slash: `//evil.example` or `@evil.example` must stay a path.
    let path = format!("/{}", path.trim_start_matches('/'));
    let without = if rest.is_empty() {
        path
    } else {
        format!("{path}?{}", rest.join("&"))
    };
    Some((link?, without))
}

/// `GET /internal/forward-auth` (Traefik, for every request to a session's
/// host): 200 lets it through. A request with a one-time link gets the
/// host's cookie and a redirect without the link. A page load of a workspace
/// that's closed, or with a used link, goes to its assignment's page.
pub async fn forward_auth(State(state): State<AppState>, headers: HeaderMap) -> Response {
    match check(&state, &headers).await {
        Ok(response) => response,
        Err(e) => {
            tracing::warn!(error = %e.error, "forward-auth failed");
            denied("something went wrong on our side; open the workspace again from Pedagog")
        }
    }
}

async fn check(state: &AppState, headers: &HeaderMap) -> Result<Response, ApiError> {
    let Some(hosts) = state.config.sessions.as_ref() else {
        return Ok(denied("workspace sessions are off"));
    };
    let Some((slug, code)) = header(headers, "x-forwarded-host").and_then(|h| hosts.parse_host(h))
    else {
        return Ok(denied("this isn't a workspace's address"));
    };
    let live = db::by_host(&state.pool, &code)
        .await
        .map_err(|e| internal("reading the session", e))?
        .filter(|c| c.slug == slug);
    let Some(c) = live else {
        let course = if navigation(headers) {
            db::course_by_host(&state.pool, &slug, &code)
                .await
                .map_err(|e| internal("reading the session", e))?
        } else {
            None
        };
        return Ok(match course {
            Some(course) => to_assignment(&state.config.public_url, &course, &slug),
            None => denied("this workspace has stopped; open it again from Pedagog"),
        });
    };
    let uri = header(headers, "x-forwarded-uri").unwrap_or("/");
    if let Some((link, without)) = take_link(uri) {
        let tab = new_token().map_err(|e| internal("making a cookie", e))?;
        let redeemed = db::redeem_link(&state.pool, &code, &hash_token(&link), &hash_token(&tab))
            .await
            .map_err(|e| internal("using the link", e))?;
        if !redeemed {
            return Ok(if navigation(headers) {
                to_assignment(&state.config.public_url, &c.course_id, &slug)
            } else {
                denied(
                    "this link was used already or has expired; open the workspace again from Pedagog",
                )
            });
        }
        let cookie = format!("{TAB_COOKIE}={tab}; Path=/; HttpOnly; Secure; SameSite=Lax");
        // Absolute: Traefik resolves a relative one against the api's own address.
        let back = format!("{}{without}", hosts.origin(&slug, &code));
        return Ok((StatusCode::FOUND, [(LOCATION, back), (SET_COOKIE, cookie)]).into_response());
    }
    let Some(s) = c.session.as_ref() else {
        return Ok(denied("this workspace has stopped"));
    };
    let newest = match (tab_cookie(headers), &s.tab_nonce) {
        (Some(cookie), Some(nonce)) => hash_token(&cookie) == *nonce,
        _ => false,
    };
    if !newest {
        return Ok(denied(
            "this tab isn't the workspace's newest; use the newest tab, or open it again from Pedagog",
        ));
    }
    if s.ready_ms.is_none() || c.attempt.state != AttemptState::Running {
        return Ok(denied("this workspace isn't running"));
    }
    let ended = c
        .ending(now_ms())
        .map_err(|e| internal("reading the clock", e))?
        .is_some_and(|(end, _)| end <= now_ms());
    if ended {
        return Ok(denied("this attempt's time is up"));
    }
    Ok(StatusCode::OK.into_response())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use pedagog_store::db::accounts;
    use pedagog_store::db::sessions as store;
    use sqlx::PgPool;

    use crate::testing::{get, json, login, post, serve_sessions};

    const LAB: &str = "/courses/cop3502-f26/assignments/lab";

    /// [`crate::testing::course`], with `lab`: a workspace assignment with a
    /// session image, open now, closing in `close_minutes`, timed at
    /// `limit` minutes.
    pub(crate) async fn lab(pool: &PgPool, close_minutes: i64, limit: i64) -> sqlx::Result<i64> {
        use pedagog_store::db::assignments::*;
        use pedagog_store::{BuildSettings, Isolation, ValidationStatus};
        crate::testing::course(pool).await?;
        let a = upsert_assignment(pool, "cop3502-f26", "lab", "Lab").await?;
        let up = record_upload(pool, a.id, "tree-lab", "k-lab", 1).await?;
        let settings = BuildSettings {
            platform: PlatformKind::Workspace,
            isolation: Isolation::Isolated,
            egress: r#"{"mode":"deny"}"#.into(),
            submission: "{}".into(),
        };
        let close = (OffsetDateTime::now_utc() + time::Duration::minutes(close_minutes))
            .format(&Rfc3339)
            .unwrap();
        let policy = serde_json::json!({
            "dates": {"open": "always", "due": close},
            "attempts": 2,
            "workspace": {"time_limit": format!("{limit}m")},
        })
        .to_string();
        let b = start_build(
            pool,
            &NewBuild {
                assignment_id: a.id,
                upload_id: up.id,
                image_hash: "h-lab",
                image_ref: "r-lab",
                session_image_ref: Some("r-lab-session"),
                settings: &settings,
                policy: &policy,
                runtime_params: "[]",
                uploaded_by: None,
                rebuild_of: None,
            },
        )
        .await?;
        finish_build(pool, b, true, None).await?;
        finish_validation(pool, b, ValidationStatus::Skipped, None, &[]).await?;
        Ok(a.id)
    }

    /// What the controller does: admit the next start and mark it ready.
    pub(crate) async fn ready(pool: &PgPool) -> sqlx::Result<()> {
        let mut tx = pool.begin().await?;
        let next = store::claim_next(&mut tx).await?.expect("a start waiting");
        let s = next.context.session.unwrap().id;
        store::admitted(&mut tx, s, &format!("ws-{s}"), "vol").await?;
        tx.commit().await?;
        store::mark_ready(pool, s).await?;
        Ok(())
    }

    /// Traefik asking `base` about a request to `host` for `uri`, with `cookie`.
    async fn ask(
        base: &str,
        host: &str,
        uri: &str,
        cookie: Option<&str>,
    ) -> (u16, Option<String>, Option<String>) {
        ask_with(base, host, uri, cookie, &[]).await
    }

    /// The browser's headers on a page load.
    const PAGE: &[(&str, &str)] = &[
        ("accept", "text/html,application/xhtml+xml,*/*;q=0.8"),
        ("sec-fetch-mode", "navigate"),
        ("sec-fetch-dest", "document"),
        ("x-forwarded-method", "GET"),
    ];

    /// [`ask`], the request's own headers `extra` copied as Traefik does.
    async fn ask_with(
        base: &str,
        host: &str,
        uri: &str,
        cookie: Option<&str>,
        extra: &[(&str, &str)],
    ) -> (u16, Option<String>, Option<String>) {
        let mut req = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
            .get(format!("{base}/internal/forward-auth"))
            .header("x-forwarded-host", host)
            .header("x-forwarded-uri", uri)
            .header("x-forwarded-proto", "https");
        if let Some(c) = cookie {
            req = req.header("cookie", format!("{TAB_COOKIE}={c}"));
        }
        for (name, value) in extra {
            req = req.header(*name, *value);
        }
        let r = req.send().await.unwrap();
        let h = |n: &str| r.headers().get(n).map(|v| v.to_str().unwrap().to_owned());
        let (location, cookie) = (h("location"), h("set-cookie"));
        (r.status().as_u16(), location, cookie)
    }

    /// Open a one-time link and follow it as Traefik would: the tab's cookie.
    async fn open_tab(url: &str, internal: &str, id: i64, token: &str) -> (String, String) {
        let link = json(
            post(
                &format!("{url}/courses/cop3502-f26/sessions/{id}/open"),
                serde_json::json!({}),
                Some(token),
            )
            .await,
        )
        .await;
        let full = link["url"].as_str().unwrap().to_owned();
        let rest = full.strip_prefix("https://").unwrap();
        let (host, uri) = rest.split_once('/').unwrap();
        let (status, location, cookie) = ask(internal, host, &format!("/{uri}"), None).await;
        let back = format!("https://{host}/");
        assert_eq!(
            (status, location.as_deref()),
            (302, Some(back.as_str())),
            "{full}"
        );
        let cookie = cookie.unwrap();
        assert!(
            cookie.contains("HttpOnly") && cookie.contains("Secure"),
            "{cookie}"
        );
        let value = cookie
            .split(';')
            .next()
            .unwrap()
            .split_once('=')
            .unwrap()
            .1
            .to_owned();
        (host.to_owned(), value)
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn sessions_are_off_unless_turned_on(pool: PgPool) -> sqlx::Result<()> {
        lab(&pool, 120, 60).await?;
        let (url, internal, outbox) = serve_sessions(pool, false).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let r = post(
            &format!("{url}{LAB}/sessions"),
            serde_json::json!({}),
            Some(&alice),
        )
        .await;
        assert_eq!(r.status(), 404);
        assert_eq!(
            ask(&internal, "lab-aaaa.ws.localhost", "/", None).await.0,
            401
        );
        let page = json(get(&format!("{url}{LAB}"), &alice).await).await;
        assert_eq!(
            (&page["workspace"], &page["sessions"]),
            (&serde_json::json!(true), &serde_json::json!(false)),
            "the page says why there's no Start"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_start_waits_then_opens_in_the_newest_tab(pool: PgPool) -> sqlx::Result<()> {
        lab(&pool, 120, 60).await?;
        let (url, internal, outbox) = serve_sessions(pool.clone(), true).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let bob = login(&url, &outbox, "bob@ufl.edu").await;

        let started = post(
            &format!("{url}{LAB}/sessions"),
            serde_json::json!({}),
            Some(&alice),
        )
        .await;
        assert_eq!(started.status(), 201);
        let s: SessionView = serde_json::from_value(json(started).await).unwrap();
        assert_eq!(
            (s.session.as_str(), s.queue_position, s.attempt),
            ("queued", Some(1), 1)
        );
        assert!(
            s.host.starts_with("lab-") && s.host.ends_with(".ws.localhost"),
            "{}",
            s.host
        );
        assert_eq!(s.ends_at, None, "the clock starts when it's ready");
        let again = json(
            post(
                &format!("{url}{LAB}/sessions"),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        assert_eq!(again["id"], s.id, "starting twice is harmless");
        let early = post(
            &format!("{url}/courses/cop3502-f26/sessions/{}/open", s.id),
            serde_json::json!({}),
            Some(&alice),
        )
        .await;
        assert_eq!(early.status(), 409, "not ready yet");

        ready(&pool).await?;
        let mine: MySession = serde_json::from_value(
            json(get(&format!("{url}{LAB}/sessions/mine"), &alice).await).await,
        )
        .unwrap();
        let me = mine.session.unwrap();
        assert_eq!(
            (me.session.as_str(), me.state.as_str()),
            ("ready", "running")
        );
        let ends = OffsetDateTime::parse(&me.ends_at.unwrap(), &Rfc3339).unwrap();
        let left = ends - OffsetDateTime::now_utc();
        assert!((59..=60).contains(&left.whole_minutes()), "{left}");
        assert_eq!(mine.starting, None, "an attempt is open");
        assert_eq!(
            (mine.limit_minutes, mine.attempts_used, mine.attempts_limit),
            (Some(60), 1, Some(2)),
            "the time limit and attempts, for About this exam"
        );
        assert!(me.queued_at.is_some() && me.stopped_at.is_none());

        // The student's page says it's a workspace, without its file rules.
        let page: pedagog_core::api::StudentAssignmentPage =
            serde_json::from_value(json(get(&format!("{url}{LAB}"), &alice).await).await).unwrap();
        assert_eq!(
            (page.workspace, page.sessions, page.rules),
            (true, true, None)
        );

        // Bob can't open Alice's workspace.
        let theirs = post(
            &format!("{url}/courses/cop3502-f26/sessions/{}/open", s.id),
            serde_json::json!({}),
            Some(&bob),
        )
        .await;
        assert_eq!(theirs.status(), 403);

        let (host, first) = open_tab(&url, &internal, s.id, &alice).await;
        assert_eq!(ask(&internal, &host, "/", Some(&first)).await.0, 200);
        // Not where the public route reaches: the api's own port.
        let public = url.trim_end_matches("/api");
        assert_eq!(ask(public, &host, "/", Some(&first)).await.0, 404);
        assert_eq!(ask(&internal, &host, "/", Some("a-guess")).await.0, 401);
        assert_eq!(ask(&internal, &host, "/", None).await.0, 401);
        let wrong_slug = host.replacen("lab-", "linked-list-", 1);
        assert_eq!(ask(&internal, &wrong_slug, "/", Some(&first)).await.0, 401);

        // A link works once.
        let link = json(
            post(
                &format!("{url}/courses/cop3502-f26/sessions/{}/open", s.id),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        let uri = format!(
            "/{}",
            link["url"]
                .as_str()
                .unwrap()
                .strip_prefix("https://")
                .unwrap()
                .split_once('/')
                .unwrap()
                .1
        );
        assert_eq!(ask(&internal, &host, &uri, None).await.0, 302);
        assert_eq!(ask(&internal, &host, &uri, None).await.0, 401, "used");

        // The newest tab wins; the older one is turned away.
        let (_, second) = open_tab(&url, &internal, s.id, &alice).await;
        assert_eq!(ask(&internal, &host, "/", Some(&second)).await.0, 200);
        assert_eq!(
            ask(&internal, &host, "/", Some(&first)).await.0,
            401,
            "an older tab"
        );

        // Wrong user: Bob's own cookie doesn't open Alice's host.
        post(
            &format!("{url}{LAB}/sessions"),
            serde_json::json!({}),
            Some(&bob),
        )
        .await;
        ready(&pool).await?;
        let bobs = json(get(&format!("{url}{LAB}/sessions/mine"), &bob).await).await;
        let (bob_host, bob_tab) = open_tab(
            &url,
            &internal,
            bobs["session"]["id"].as_i64().unwrap(),
            &bob,
        )
        .await;
        assert_eq!(ask(&internal, &bob_host, "/", Some(&bob_tab)).await.0, 200);
        assert_eq!(
            ask(&internal, &host, "/", Some(&bob_tab)).await.0,
            401,
            "wrong user"
        );

        // Ended: turned away, and the attempt is over.
        let ended = json(
            post(
                &format!("{url}/courses/cop3502-f26/sessions/{}/end", s.id),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        assert_eq!(
            (ended["state"].as_str(), ended["ended_how"].as_str()),
            (Some("ended"), Some("student"))
        );
        assert_eq!(
            ask(&internal, &host, "/", Some(&second)).await.0,
            401,
            "ended"
        );
        let mine = json(get(&format!("{url}{LAB}/sessions/mine"), &alice).await).await;
        assert_eq!(
            mine["starting"]["limit_minutes"], 60,
            "a fresh attempt next"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_link_sends_the_browser_back_to_its_own_host(pool: PgPool) -> sqlx::Result<()> {
        lab(&pool, 120, 60).await?;
        let (url, internal, outbox) = serve_sessions(pool.clone(), true).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let s = json(
            post(
                &format!("{url}{LAB}/sessions"),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        let id = s["id"].as_i64().unwrap();
        ready(&pool).await?;
        let link = |uri: &'static str| {
            let (url, alice) = (url.clone(), alice.clone());
            async move {
                let full = json(
                    post(
                        &format!("{url}/courses/cop3502-f26/sessions/{id}/open"),
                        serde_json::json!({}),
                        Some(&alice),
                    )
                    .await,
                )
                .await["url"]
                    .as_str()
                    .unwrap()
                    .to_owned();
                let (host, query) = full
                    .strip_prefix("https://")
                    .unwrap()
                    .split_once("/?")
                    .unwrap();
                (host.to_owned(), uri.replace("LINK", query))
            }
        };

        let (host, uri) = link("/x/y?folder=/w&LINK&b=2").await;
        assert_eq!(host, s["host"].as_str().unwrap().to_owned() + ":18443");
        let (status, location, cookie) = ask(&internal, &host, &uri, None).await;
        assert_eq!(status, 302);
        assert_eq!(
            location.as_deref(),
            Some(format!("https://{host}/x/y?folder=/w&b=2").as_str()),
            "the session's own origin, the path and the other params kept"
        );
        assert!(
            cookie.is_some_and(|c| c.starts_with(&format!("{TAB_COOKIE}="))),
            "the tab's cookie"
        );

        // A uri that would read as another host stays a path on this one.
        for (hostile, path) in [
            ("//evil.example/?LINK", "/evil.example/"),
            ("@evil.example/?LINK", "/@evil.example/"),
        ] {
            let (_, uri) = link(hostile).await;
            let (status, location, _) = ask(&internal, &host, &uri, None).await;
            assert_eq!(
                (status, location.as_deref()),
                (302, Some(format!("https://{host}{path}").as_str())),
                "{hostile}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_page_load_is_a_navigation() {
        let of = |pairs: &[(&str, &str)]| {
            let mut h = HeaderMap::new();
            for (n, v) in pairs {
                h.insert(
                    axum::http::HeaderName::from_bytes(n.as_bytes()).unwrap(),
                    v.parse().unwrap(),
                );
            }
            navigation(&h)
        };
        assert!(of(PAGE));
        assert!(
            of(&[("accept", "text/html")]),
            "no Sec-Fetch headers: by Accept"
        );
        for (not, pairs) in [
            (
                "a fetch",
                &[("accept", "*/*"), ("sec-fetch-dest", "empty")][..],
            ),
            (
                "a websocket",
                &[("sec-fetch-mode", "websocket"), ("sec-fetch-dest", "empty")],
            ),
            (
                "a webview's frame",
                &[("accept", "text/html"), ("sec-fetch-dest", "iframe")],
            ),
            (
                "a form's post",
                &[
                    ("accept", "text/html"),
                    ("sec-fetch-dest", "document"),
                    ("x-forwarded-method", "POST"),
                ],
            ),
            ("no headers", &[]),
        ] {
            assert!(!of(pairs), "{not}");
        }
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_page_load_of_a_closed_workspace_goes_to_its_assignment(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        lab(&pool, 120, 60).await?;
        let (url, internal, outbox) = serve_sessions(pool.clone(), true).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let s = json(
            post(
                &format!("{url}{LAB}/sessions"),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        let id = s["id"].as_i64().unwrap();
        ready(&pool).await?;
        let (host, tab) = open_tab(&url, &internal, id, &alice).await;
        let page = format!("https://pedagog.example{LAB}");
        let fetch = &[("accept", "*/*"), ("sec-fetch-dest", "empty")];

        // A used link: a page load goes to Pedagog, which opens it again.
        let link = json(
            post(
                &format!("{url}/courses/cop3502-f26/sessions/{id}/open"),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        let uri = format!(
            "/{}",
            link["url"]
                .as_str()
                .unwrap()
                .strip_prefix("https://")
                .unwrap()
                .split_once('/')
                .unwrap()
                .1
        );
        assert_eq!(ask(&internal, &host, &uri, None).await.0, 302);
        let (status, location, _) = ask_with(&internal, &host, &uri, None, PAGE).await;
        assert_eq!(
            (status, location.as_deref()),
            (302, Some(page.as_str())),
            "a used link"
        );
        assert_eq!(
            ask_with(&internal, &host, &uri, None, fetch).await.0,
            401,
            "a used link, fetched"
        );

        post(
            &format!("{url}/courses/cop3502-f26/sessions/{id}/end"),
            serde_json::json!({}),
            Some(&alice),
        )
        .await;
        let (status, location, _) = ask_with(&internal, &host, "/", Some(&tab), PAGE).await;
        assert_eq!(
            (status, location.as_deref()),
            (302, Some(page.as_str())),
            "ended, reloaded"
        );
        let (status, location, _) = ask_with(&internal, &host, "/x.js", Some(&tab), fetch).await;
        assert_eq!((status, location), (401, None), "ended, fetched");
        assert_eq!(
            ask(&internal, &host, "/", Some(&tab)).await.0,
            401,
            "ended, no browser headers"
        );
        let never = format!("lab-zzzz{}", &host[8..]);
        assert_ne!(never, host);
        assert_eq!(
            ask_with(&internal, &never, "/", None, PAGE).await.0,
            401,
            "a host that never was"
        );
        let wrong_slug = host.replacen("lab-", "linked-list-", 1);
        assert_eq!(
            ask_with(&internal, &wrong_slug, "/", None, PAGE).await.0,
            401,
            "another assignment's host"
        );
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_session_past_its_end_is_turned_away(pool: PgPool) -> sqlx::Result<()> {
        lab(&pool, 120, 60).await?;
        let (url, internal, outbox) = serve_sessions(pool.clone(), true).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let s = json(
            post(
                &format!("{url}{LAB}/sessions"),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        let id = s["id"].as_i64().unwrap();
        ready(&pool).await?;
        let (host, tab) = open_tab(&url, &internal, id, &alice).await;
        assert_eq!(ask(&internal, &host, "/", Some(&tab)).await.0, 200);
        // A minute left: a grader may still add one (no notice needed).
        let attempt = store::session(&pool, id).await?.unwrap().attempt.id;
        store::set_end(&pool, attempt, now_ms() + 60_000, Change::default()).await?;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let more = post(
            &format!("{url}/courses/cop3502-f26/sessions/{id}/time"),
            serde_json::json!({"add_minutes": 1}),
            Some(&ta),
        )
        .await;
        assert_eq!(more.status(), 200);
        // Its end passes before the controller's next tick.
        store::set_end(&pool, attempt, now_ms() - 1_000, Change::default()).await?;
        assert_eq!(ask(&internal, &host, "/", Some(&tab)).await.0, 401);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn a_short_start_is_confirmed_first(pool: PgPool) -> sqlx::Result<()> {
        lab(&pool, 30, 60).await?;
        let (url, _, outbox) = serve_sessions(pool.clone(), true).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let mine = json(get(&format!("{url}{LAB}/sessions/mine"), &alice).await).await;
        assert_eq!(mine["session"], serde_json::Value::Null);
        assert_eq!(mine["starting"]["short"], true);
        assert_eq!(mine["starting"]["limit_minutes"], 60);
        assert!(mine["starting"]["get_minutes"].as_i64().unwrap() <= 30);
        let r = post(
            &format!("{url}{LAB}/sessions"),
            serde_json::json!({}),
            Some(&alice),
        )
        .await;
        assert_eq!(r.status(), 409);
        assert!(r.text().await.unwrap().contains("of your 60 minutes"));
        let r = post(
            &format!("{url}{LAB}/sessions"),
            serde_json::json!({"confirm_short": true}),
            Some(&alice),
        )
        .await;
        assert_eq!(r.status(), 201);
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn staff_change_the_time_and_history_says_so(pool: PgPool) -> sqlx::Result<()> {
        let a = lab(&pool, 120, 60).await?;
        let (url, _, outbox) = serve_sessions(pool.clone(), true).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let bob = login(&url, &outbox, "bob@ufl.edu").await;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let prof = login(&url, &outbox, "prof@ufl.edu").await;
        let s = json(
            post(
                &format!("{url}{LAB}/sessions"),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        let id = s["id"].as_i64().unwrap();
        ready(&pool).await?;
        let at = |id: i64, what: &str| format!("{url}/courses/cop3502-f26/sessions/{id}/{what}");
        let end_of = |v: &serde_json::Value| {
            OffsetDateTime::parse(v["session"]["ends_at"].as_str().unwrap(), &Rfc3339).unwrap()
        };

        // Graders add time; it may pass the close (here, it does at 90 more).
        let plus = post(
            &at(id, "time"),
            serde_json::json!({"add_minutes": 10, "note": "fire alarm"}),
            Some(&ta),
        )
        .await;
        assert_eq!(plus.status(), 200);
        let plus = json(plus).await;
        assert_eq!(plus["passes_close"], false);
        let past = json(
            post(
                &at(id, "time"),
                serde_json::json!({"add_minutes": 90}),
                Some(&ta),
            )
            .await,
        )
        .await;
        assert_eq!(past["passes_close"], true, "{past}");
        assert_eq!((end_of(&past) - end_of(&plus)).whole_minutes(), 90);

        // Graders take time away as instructors do, never under 2 minutes.
        let minus = json(
            post(
                &at(id, "time"),
                serde_json::json!({"add_minutes": -5}),
                Some(&ta),
            )
            .await,
        )
        .await;
        assert_eq!((end_of(&past) - end_of(&minus)).whole_minutes(), 5);
        let too_soon = post(
            &at(id, "time"),
            serde_json::json!({"add_minutes": -1000}),
            Some(&ta),
        )
        .await;
        assert_eq!(too_soon.status(), 409);
        let set = (OffsetDateTime::now_utc() + time::Duration::minutes(45))
            .replace_nanosecond(0)
            .unwrap();
        let set_end = json(
            post(
                &at(id, "time"),
                serde_json::json!({"set_end": set.format(&Rfc3339).unwrap()}),
                Some(&prof),
            )
            .await,
        )
        .await;
        assert_eq!(end_of(&set_end), set);
        let nothing = post(&at(id, "time"), serde_json::json!({}), Some(&prof)).await;
        assert_eq!(nothing.status(), 400);
        let theirs = post(
            &at(id, "time"),
            serde_json::json!({"add_minutes": 5}),
            Some(&alice),
        )
        .await;
        assert_eq!(theirs.status(), 403, "students don't add their own time");

        // Stop for later keeps what's left; Continue gives it back. Graders
        // do every staff action, as instructors do.
        let stopped = json(
            post(
                &at(id, "stop"),
                serde_json::json!({"message": "fire drill"}),
                Some(&ta),
            )
            .await,
        )
        .await;
        assert_eq!(
            (stopped["state"].as_str(), stopped["session"].as_str()),
            (Some("paused"), Some("stopped"))
        );
        assert_eq!(stopped["message"], "fire drill");
        let mine = json(get(&format!("{url}{LAB}/sessions/mine"), &alice).await).await;
        let paused = &mine["session"];
        assert_eq!(
            (paused["message_by"].as_str(), paused["state"].as_str()),
            (Some("Tara"), Some("paused")),
            "the student sees who sent it: {paused}"
        );
        assert!(paused["message_at"].is_string() && paused["stopped_at"].is_string());
        let saved = paused["saved_ms"].as_i64().unwrap();
        assert!(
            (44 * 60_000..=45 * 60_000).contains(&saved),
            "what was left is kept: {saved}"
        );
        assert!(paused["granted_ms"].is_null() && paused["ended_at"].is_null());
        let refused = post(
            &format!("{url}{LAB}/sessions"),
            serde_json::json!({}),
            Some(&alice),
        )
        .await;
        assert_eq!(refused.status(), 409, "waits for staff");
        let resumed = json(post(&at(id, "continue"), serde_json::json!({}), Some(&ta)).await).await;
        assert_eq!(resumed["state"], "resumable");
        assert_eq!(
            resumed["granted_ms"], saved,
            "Continue gives back what was kept"
        );
        assert!(resumed["saved_ms"].is_null());
        let next = json(
            post(
                &format!("{url}{LAB}/sessions"),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        assert_eq!(next["attempt"], 1, "the same attempt");
        let next_id = next["id"].as_i64().unwrap();
        ready(&pool).await?;
        let running = json(get(&format!("{url}{LAB}/sessions/mine"), &alice).await).await;
        let left = OffsetDateTime::parse(running["session"]["ends_at"].as_str().unwrap(), &Rfc3339)
            .unwrap()
            - OffsetDateTime::now_utc();
        assert!(
            (44..=45).contains(&left.whole_minutes()),
            "what was left: {left}"
        );

        let restarted = post(&at(next_id, "restart"), serde_json::json!({}), Some(&ta)).await;
        assert_eq!(restarted.status(), 201);
        let restarted = json(restarted).await;
        assert_eq!(
            (restarted["session"].as_str(), restarted["host"].as_str()),
            (Some("queued"), running["session"]["host"].as_str())
        );
        let by_bob = post(&at(next_id, "end"), serde_json::json!({}), Some(&bob)).await;
        assert_eq!(by_bob.status(), 403, "another student doesn't end it");
        let ended = json(
            post(
                &at(next_id, "end"),
                serde_json::json!({"message": "see me"}),
                Some(&ta),
            )
            .await,
        )
        .await;
        assert_eq!(
            (ended["ended_how"].as_str(), ended["message"].as_str()),
            (Some("staff"), Some("see me"))
        );
        assert_eq!(ended["message_by"], "Tara");
        assert!(ended["ended_at"].is_string(), "{ended}");

        let alice_id = accounts::upsert_user(&pool, "alice@ufl.edu", "").await?.id;
        let history = pedagog_store::db::history::for_student(&pool, a, alice_id).await?;
        let kinds: Vec<String> = history.iter().rev().map(|h| h.kind.to_string()).collect();
        assert_eq!(
            kinds,
            [
                "time_added",
                "time_added",
                "time_added",
                "end_set",
                "stopped",
                "continued",
                "restarted",
                "ended"
            ]
        );
        assert_eq!(history.last().unwrap().actor.as_deref(), Some("ta@ufl.edu"));
        assert!(history.last().unwrap().details.contains("fire alarm"));
        Ok(())
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn the_daemon_beats_with_its_sessions_token(pool: PgPool) -> sqlx::Result<()> {
        lab(&pool, 120, 60).await?;
        let (url, _, outbox) = serve_sessions(pool.clone(), true).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let s = json(
            post(
                &format!("{url}{LAB}/sessions"),
                serde_json::json!({}),
                Some(&alice),
            )
            .await,
        )
        .await;
        let id = s["id"].as_i64().unwrap();
        ready(&pool).await?;
        store::set_token(&pool, id, &hash_token("daemon-token")).await?;
        let beat = |token: &'static str| {
            let url = url.clone();
            async move {
                post(
                    &format!("{url}/session/heartbeat"),
                    serde_json::json!({"last_tab": "2026-12-20T10:00:00Z"}),
                    Some(token),
                )
                .await
                .status()
            }
        };
        assert_eq!(beat("daemon-token").await, 204);
        assert_eq!(beat("someone-else").await, 401);
        // A sign-in token isn't a session's.
        let r = post(
            &format!("{url}/session/heartbeat"),
            serde_json::json!({"last_tab": "2026-12-20T10:00:00Z"}),
            Some(&alice),
        )
        .await;
        assert_eq!(r.status(), 401);
        let c = store::session(&pool, id).await?.unwrap();
        assert!(c.session.unwrap().heartbeat_ms.is_some());
        Ok(())
    }

    /// A daemon's stream, read an event at a time.
    struct Events {
        response: reqwest::Response,
        buffer: String,
        ended: bool,
    }

    impl Events {
        async fn open(url: &str, token: &str) -> reqwest::Response {
            get(&format!("{url}/session/stream"), token).await
        }

        async fn of(url: &str, token: &str) -> Events {
            let response = Self::open(url, token).await;
            assert_eq!(response.status(), 200);
            assert_eq!(
                response.headers()["content-type"].to_str().unwrap(),
                "text/event-stream"
            );
            Events {
                response,
                buffer: String::new(),
                ended: false,
            }
        }

        /// The next event named `name` within `secs` (others are skipped).
        async fn next(&mut self, name: &str, secs: u64) -> Option<serde_json::Value> {
            let until = tokio::time::Instant::now() + std::time::Duration::from_secs(secs);
            loop {
                if let Some(i) = self.buffer.find("\n\n") {
                    let block: String = self.buffer.drain(..i + 2).collect();
                    let field = |f: &str| {
                        block
                            .lines()
                            .find_map(|l| l.strip_prefix(f))
                            .map(|v| v.trim().to_owned())
                    };
                    if field("event:").as_deref() == Some(name) {
                        return Some(serde_json::from_str(&field("data:").unwrap()).unwrap());
                    }
                    continue;
                }
                match tokio::time::timeout_at(until, self.response.chunk()).await {
                    Ok(Ok(Some(bytes))) => {
                        self.buffer.push_str(std::str::from_utf8(&bytes).unwrap())
                    }
                    Ok(_) => {
                        self.ended = true;
                        return None;
                    }
                    Err(_) => return None,
                }
            }
        }
    }

    fn ends_at(state: &serde_json::Value) -> OffsetDateTime {
        OffsetDateTime::parse(state["session"]["ends_at"].as_str().unwrap(), &Rfc3339).unwrap()
    }

    #[sqlx::test(migrations = "../store/migrations")]
    async fn the_daemon_follows_its_own_session(pool: PgPool) -> sqlx::Result<()> {
        lab(&pool, 120, 60).await?;
        let (url, _, outbox) = serve_sessions(pool.clone(), true).await;
        let alice = login(&url, &outbox, "alice@ufl.edu").await;
        let bob = login(&url, &outbox, "bob@ufl.edu").await;
        let ta = login(&url, &outbox, "ta@ufl.edu").await;
        let mut ids = Vec::new();
        for (who, token) in [(&alice, "alice-daemon"), (&bob, "bob-daemon")] {
            let s = json(
                post(
                    &format!("{url}{LAB}/sessions"),
                    serde_json::json!({}),
                    Some(who),
                )
                .await,
            )
            .await;
            let id = s["id"].as_i64().unwrap();
            ready(&pool).await?;
            store::set_token(&pool, id, &hash_token(token)).await?;
            ids.push(id);
        }
        let (alices, bobs) = (ids[0], ids[1]);

        // Only a live session's own token: not a guess, nor a sign-in token.
        for token in ["a-guess", alice.as_str()] {
            assert_eq!(Events::open(&url, token).await.status(), 401, "{token}");
        }
        let none = reqwest::Client::new()
            .get(format!("{url}/session/stream"))
            .send()
            .await
            .unwrap();
        assert_eq!(none.status(), 401);

        // Each daemon sees its own session first, and the server's time.
        let mut mine = Events::of(&url, "alice-daemon").await;
        let first = mine.next(stream::STATE, 5).await.expect("its state");
        assert_eq!(first["session"]["id"], alices);
        assert!(OffsetDateTime::parse(first["now"].as_str().unwrap(), &Rfc3339).is_ok());
        assert!(mine.next(stream::CLOCK, 5).await.is_some());
        let mut theirs = Events::of(&url, "bob-daemon").await;
        assert_eq!(
            theirs.next(stream::STATE, 5).await.unwrap()["session"]["id"],
            bobs
        );
        theirs.next(stream::CLOCK, 5).await.unwrap();

        // Staff add time: the stream says the new end, and why.
        let added = post(
            &format!("{url}/courses/cop3502-f26/sessions/{alices}/time"),
            serde_json::json!({"add_minutes": 5, "note": "fire alarm"}),
            Some(&ta),
        )
        .await;
        assert_eq!(added.status(), 200);
        let later = mine.next(stream::STATE, 5).await.expect("the new end");
        assert_eq!((ends_at(&later) - ends_at(&first)).whole_minutes(), 5);
        let notice = mine.next(stream::NOTICE, 5).await.expect("a notice");
        assert_eq!(notice["what"], "time_added");
        assert_eq!(
            notice["message"],
            serde_json::Value::Null,
            "staff's note stays theirs"
        );
        // Another student's daemon hears nothing of it.
        assert_eq!(theirs.next(stream::STATE, 2).await, None);
        assert!(!theirs.ended);

        // Ended: the last state says so, the stream ends, and the token is done.
        let ended = post(
            &format!("{url}/courses/cop3502-f26/sessions/{alices}/end"),
            serde_json::json!({"message": "see me"}),
            Some(&ta),
        )
        .await;
        assert_eq!(ended.status(), 200);
        let last = mine.next(stream::STATE, 5).await.expect("the end");
        assert_eq!(
            (
                last["session"]["state"].as_str(),
                last["session"]["session"].as_str(),
                last["session"]["message"].as_str()
            ),
            (Some("ended"), Some("stopped"), Some("see me"))
        );
        assert_eq!(mine.next(stream::STATE, 5).await, None);
        assert!(mine.ended, "the stream ends with the session");
        assert_eq!(Events::open(&url, "alice-daemon").await.status(), 401);
        let beat = post(
            &format!("{url}/session/heartbeat"),
            serde_json::json!({"last_tab": "2026-12-20T10:00:00Z"}),
            Some("alice-daemon"),
        )
        .await;
        assert_eq!(beat.status(), 401);

        // A restart is a new session: the old token has expired.
        let restarted = json(
            post(
                &format!("{url}/courses/cop3502-f26/sessions/{bobs}/restart"),
                serde_json::json!({}),
                Some(&ta),
            )
            .await,
        )
        .await;
        assert_eq!(
            theirs.next(stream::STATE, 5).await.unwrap()["session"]["stop_reason"],
            "restarted"
        );
        assert_eq!(Events::open(&url, "bob-daemon").await.status(), 401);
        ready(&pool).await?;
        let next = restarted["id"].as_i64().unwrap();
        store::set_token(&pool, next, &hash_token("bob-daemon-2")).await?;
        Events::of(&url, "bob-daemon-2").await;
        // The student's permissions: none once they've left the course.
        sqlx::query("UPDATE memberships SET dropped_at = now() WHERE user_id = (SELECT id FROM users WHERE email = 'bob@ufl.edu')")
            .execute(&pool)
            .await?;
        assert_eq!(Events::open(&url, "bob-daemon-2").await.status(), 403);
        Ok(())
    }

    #[test]
    fn the_link_comes_off_the_uri() {
        assert_eq!(
            take_link("/?pedagog_link=abc"),
            Some(("abc".into(), "/".into()))
        );
        assert_eq!(
            take_link("/x?folder=/w&pedagog_link=abc"),
            Some(("abc".into(), "/x?folder=/w".into()))
        );
        assert_eq!(
            take_link("?pedagog_link=abc"),
            Some(("abc".into(), "/".into()))
        );
        assert_eq!(
            take_link("//evil.example?pedagog_link=abc"),
            Some(("abc".into(), "/evil.example".into()))
        );
        assert_eq!(take_link("/?folder=/w"), None);
        assert_eq!(take_link("/"), None);
    }
}
