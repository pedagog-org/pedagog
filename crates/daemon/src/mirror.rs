//! The session as the api last said, and the server's clock: the daemon
//! keeps the difference between the server's time and its own, so its clock
//! is the server's even between events.

use std::collections::VecDeque;

use pedagog_core::api::{
    FileWarning, LocalClock, LocalCopy, LocalFiles, LocalState, SessionView, StreamClock,
    StreamNotice, StreamState, stream,
};
use pedagog_core::clock::{from_millis, millis};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// Notices kept for the extension and command.
const NOTICES_KEPT: usize = 50;
/// Warnings about copies kept for the extension and command.
const WARNINGS_KEPT: usize = 20;

#[derive(Debug, Default)]
pub struct Mirror {
    connected: bool,
    session: Option<SessionView>,
    /// The server's time less the daemon's (ms), once said.
    offset_ms: Option<i64>,
    workspace_up: bool,
    notices: VecDeque<StreamNotice>,
    files: LocalFiles,
}

pub fn now_ms() -> i64 {
    millis(OffsetDateTime::now_utc())
}

fn parse(text: &str) -> Result<i64, String> {
    OffsetDateTime::parse(text, &Rfc3339)
        .map(millis)
        .map_err(|e| format!("{text:?} isn't a time: {e}"))
}

fn text(ms: i64) -> Option<String> {
    from_millis(ms).format(&Rfc3339).ok()
}

impl Mirror {
    pub fn set_connected(&mut self, connected: bool) {
        self.connected = connected;
    }

    pub fn set_workspace_up(&mut self, up: bool) {
        self.workspace_up = up;
    }

    pub fn set_checkpoint(&mut self, copy: LocalCopy) {
        self.files.checkpoint = Some(copy);
    }

    pub fn set_final(&mut self, copy: LocalCopy) {
        self.files.final_copy = Some(copy);
    }

    /// Warn the student, unless the last warning says the same.
    pub fn warn(&mut self, w: FileWarning) {
        let kept = &mut self.files.warnings;
        if kept
            .last()
            .is_some_and(|l| l.kind == w.kind && l.message == w.message)
        {
            return;
        }
        if kept.len() == WARNINGS_KEPT {
            kept.remove(0);
        }
        kept.push(w);
    }

    /// The session, as the api last said.
    pub fn session(&self) -> Option<&SessionView> {
        self.session.as_ref()
    }

    /// The server's time now (RFC 3339), or the daemon's before it's said.
    pub fn now_text(&self, local_ms: i64) -> String {
        text(local_ms + self.offset_ms.unwrap_or_default()).unwrap_or_default()
    }

    /// Take the stream's event `name` with its `data`, received at `local_ms`.
    pub fn apply(&mut self, name: &str, data: &str, local_ms: i64) -> Result<(), String> {
        let json = |e: serde_json::Error| format!("a {name} event: {e}");
        match name {
            stream::STATE => {
                let s: StreamState = serde_json::from_str(data).map_err(json)?;
                self.offset_ms = Some(parse(&s.now)? - local_ms);
                self.session = Some(s.session);
            }
            stream::CLOCK => {
                let c: StreamClock = serde_json::from_str(data).map_err(json)?;
                self.offset_ms = Some(parse(&c.now)? - local_ms);
            }
            stream::NOTICE => {
                let n: StreamNotice = serde_json::from_str(data).map_err(json)?;
                if self.notices.len() == NOTICES_KEPT {
                    self.notices.pop_front();
                }
                self.notices.push_back(n);
            }
            // Newer servers may say more.
            _ => {}
        }
        Ok(())
    }

    /// The server's clock at the daemon's `local_ms`.
    pub fn clock(&self, local_ms: i64) -> LocalClock {
        let now = self.offset_ms.map(|offset| local_ms + offset);
        let ends = self
            .session
            .as_ref()
            .and_then(|s| s.ends_at.as_deref())
            .and_then(|e| parse(e).ok());
        LocalClock {
            now: now.and_then(text),
            ends_at: ends.and_then(text),
            left_ms: match (now, ends) {
                (Some(now), Some(ends)) => Some((ends - now).max(0)),
                _ => None,
            },
        }
    }

    pub fn state(&self, local_ms: i64) -> LocalState {
        LocalState {
            connected: self.connected,
            session: self.session.clone(),
            clock: self.clock(local_ms),
            workspace_up: self.workspace_up,
            notices: self.notices.iter().cloned().collect(),
            files: self.files.clone(),
            record: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn view(ends_at: Option<&str>) -> SessionView {
        SessionView {
            id: 7,
            attempt: 1,
            state: "running".into(),
            session: "ready".into(),
            queue_position: None,
            ends_at: ends_at.map(str::to_owned),
            host: "ll-a1b2.ws.localhost".into(),
            stop_reason: None,
            ended_how: None,
            message: None,
            ..Default::default()
        }
    }

    fn ms(text: &str) -> i64 {
        parse(text).unwrap()
    }

    #[test]
    fn the_clock_is_the_servers() {
        let mut m = Mirror::default();
        assert_eq!(m.clock(0), LocalClock::default(), "nothing said yet");
        let state = StreamState {
            now: "2026-12-20T10:00:00Z".into(),
            session: view(Some("2026-12-20T11:00:00Z")),
        };
        // The daemon's own clock is 3 s behind the server's.
        let local = ms("2026-12-20T09:59:57Z");
        m.apply(
            stream::STATE,
            &serde_json::to_string(&state).unwrap(),
            local,
        )
        .unwrap();
        let c = m.clock(local + 60_000);
        assert_eq!(c.now.as_deref(), Some("2026-12-20T10:01:00Z"));
        assert_eq!(c.ends_at.as_deref(), Some("2026-12-20T11:00:00Z"));
        assert_eq!(c.left_ms, Some(59 * 60_000));
        // A clock event moves the offset (now 1 s behind).
        m.apply(
            stream::CLOCK,
            r#"{"now": "2026-12-20T10:30:00.000Z"}"#,
            ms("2026-12-20T10:29:59Z"),
        )
        .unwrap();
        assert_eq!(m.clock(ms("2026-12-20T10:59:59Z")).left_ms, Some(0));
        assert_eq!(
            m.clock(ms("2026-12-20T11:30:00Z")).left_ms,
            Some(0),
            "never below 0"
        );
    }

    #[test]
    fn notices_are_kept_and_strange_events_ignored() {
        let mut m = Mirror::default();
        for i in 0..60 {
            let n = format!(
                r#"{{"what": "time_added", "at": "2026-12-20T10:00:{:02}Z"}}"#,
                i % 60
            );
            m.apply(stream::NOTICE, &n, 0).unwrap();
        }
        let state = m.state(0);
        assert_eq!(state.notices.len(), NOTICES_KEPT);
        assert_eq!(state.notices[0].at, "2026-12-20T10:00:10Z", "the oldest go");
        assert!(m.apply("later", "{}", 0).is_ok());
        assert!(m.apply(stream::STATE, "not json", 0).is_err());
        assert!(!state.connected && !state.workspace_up && state.session.is_none());
    }

    #[test]
    fn a_warning_repeated_is_kept_once() {
        let mut m = Mirror::default();
        let w = |message: &str| FileWarning {
            at: "2026-12-20T10:00:00Z".into(),
            kind: pedagog_core::api::SnapshotKind::Checkpoint,
            message: message.into(),
            over: None,
        };
        m.warn(w("too big"));
        m.warn(w("too big"));
        m.warn(w("unreadable"));
        m.warn(w("too big"));
        let said: Vec<_> = m
            .state(0)
            .files
            .warnings
            .into_iter()
            .map(|w| w.message)
            .collect();
        assert_eq!(said, ["too big", "unreadable", "too big"]);
        for i in 0..30 {
            m.warn(w(&i.to_string()));
        }
        let kept = m.state(0).files.warnings;
        assert_eq!(
            (kept.len(), kept[0].message.as_str()),
            (WARNINGS_KEPT, "10")
        );
    }
}
