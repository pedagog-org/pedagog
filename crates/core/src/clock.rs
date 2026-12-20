//! A workspace attempt's clock: when it ends, what a student starting now
//! would get, and whether someone's time limit fits their window. Pure: the
//! server reads the times and the policy, and these say what follows.
//!
//! The window runs from open to the close (`late_due` if set, else `due`). An
//! attempt ends at the earlier of (first ready + the time limit) and the close,
//! plus any time staff added (which may pass the close); an end staff set wins.

use time::{Duration, OffsetDateTime};

use crate::recipe::policy::{AssignmentPolicy, Dates, Open, PolicyEdits, Rules};

/// One student's clock: their window and time limit, from their effective
/// dates and rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    /// When sessions may start; `None` if from now on.
    pub open: Option<OffsetDateTime>,
    /// The last moment work is accepted; `None` if never.
    pub close: Option<OffsetDateTime>,
    /// `None`: untimed.
    pub limit: Option<Duration>,
}

/// What the clock needs of an attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attempt {
    /// When its workspace was first ready: the clock's start.
    pub ready_at: OffsetDateTime,
    /// Time staff added (or took away).
    pub added: Duration,
    /// An end staff set, which wins over everything else.
    pub end_override: Option<OffsetDateTime>,
}

/// What a student starting now would get.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Starting {
    /// The time until their attempt would end; `None` if it has no end.
    pub get: Option<Duration>,
    /// Their full time limit.
    pub limit: Option<Duration>,
}

impl Starting {
    /// The close cuts their time limit short: warn them before they start.
    pub fn short(&self) -> bool {
        matches!((self.get, self.limit), (Some(get), Some(limit)) if get < limit)
    }
}

/// A time limit longer than the window it must fit in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Misfit {
    pub limit: Duration,
    /// Open to close.
    pub window: Duration,
}

impl Clock {
    pub fn of(dates: &Dates, rules: &Rules) -> Clock {
        Clock {
            open: match dates.open {
                Some(Open::At(at)) => Some(at.0),
                Some(Open::Always) | None => None,
            },
            close: dates.end(),
            limit: rules.time_limit.map(|l| l.duration()),
        }
    }

    /// Someone's clock: `own` (a student's own policy) over the course's
    /// edits over the file's.
    pub fn layered(
        file: &AssignmentPolicy,
        course: &PolicyEdits,
        own: Option<&PolicyEdits>,
    ) -> Clock {
        let dates = Dates::layered(&file.dates, &course.dates, own.map(|o| &o.dates));
        Clock::of(&dates, &Rules::of(file, course, own))
    }

    /// When `attempt` ends; `None` when nothing ends it (no limit, no close
    /// and no end set).
    pub fn end(&self, attempt: &Attempt) -> Option<OffsetDateTime> {
        if let Some(end) = attempt.end_override {
            return Some(end);
        }
        let by_limit = self.limit.map(|l| attempt.ready_at + l);
        let end = match (by_limit, self.close) {
            (Some(l), Some(c)) => Some(l.min(c)),
            (l, c) => l.or(c),
        };
        end.map(|e| e + attempt.added)
    }

    /// How long `attempt` has left at `now` (none below zero); `None` if
    /// nothing ends it.
    pub fn left(&self, attempt: &Attempt, now: OffsetDateTime) -> Option<Duration> {
        self.end(attempt).map(|e| (e - now).max(Duration::ZERO))
    }

    /// What starting at `now` would give, were the workspace ready at once.
    pub fn starting_at(&self, now: OffsetDateTime) -> Starting {
        let attempt = Attempt {
            ready_at: now,
            added: Duration::ZERO,
            end_override: None,
        };
        Starting {
            get: self.left(&attempt, now),
            limit: self.limit,
        }
    }

    /// The time limit doesn't fit between open and the close: someone who
    /// starts at open still can't have all of it.
    pub fn misfit(&self) -> Option<Misfit> {
        let (open, close, limit) = (self.open?, self.close?, self.limit?);
        let window = (close - open).max(Duration::ZERO);
        (limit > window).then_some(Misfit { limit, window })
    }
}

#[cfg(test)]
mod tests {
    use time::format_description::well_known::Rfc3339;

    use super::*;

    fn at(s: &str) -> OffsetDateTime {
        OffsetDateTime::parse(s, &Rfc3339).unwrap()
    }

    fn mins(m: i64) -> Duration {
        Duration::minutes(m)
    }

    /// An exam open 9:00–11:00 (due), timed at 75 minutes.
    fn exam() -> Clock {
        Clock {
            open: Some(at("2026-12-01T09:00:00Z")),
            close: Some(at("2026-12-01T11:00:00Z")),
            limit: Some(mins(75)),
        }
    }

    fn ready(s: &str) -> Attempt {
        Attempt {
            ready_at: at(s),
            added: Duration::ZERO,
            end_override: None,
        }
    }

    #[test]
    fn an_early_start_gets_the_whole_limit() {
        assert_eq!(
            exam().end(&ready("2026-12-01T09:05:00Z")),
            Some(at("2026-12-01T10:20:00Z"))
        );
    }

    #[test]
    fn the_close_cuts_a_late_start() {
        let late = ready("2026-12-01T10:30:00Z");
        assert_eq!(exam().end(&late), Some(at("2026-12-01T11:00:00Z")));
        assert_eq!(
            exam().left(&late, at("2026-12-01T10:45:00Z")),
            Some(mins(15))
        );
        assert_eq!(
            exam().left(&late, at("2026-12-01T11:30:00Z")),
            Some(Duration::ZERO),
            "never below zero"
        );
    }

    #[test]
    fn the_close_is_late_due_when_there_is_one() {
        let dates: Dates = serde_json::from_str(
            r#"{"open": "2026-12-01T09:00:00Z", "due": "2026-12-01T10:00:00Z", "late_due": "2026-12-01T11:00:00Z"}"#,
        )
        .unwrap();
        let rules = Rules {
            time_limit: Some("75m".parse().unwrap()),
            ..Rules::default()
        };
        let clock = Clock::of(&dates, &rules);
        assert_eq!(clock, exam());
        let always: Dates =
            serde_json::from_str(r#"{"due": "2026-12-01T10:00:00Z", "late_due": "always"}"#)
                .unwrap();
        assert_eq!(
            Clock::of(&always, &rules).close,
            None,
            "late work taken always never closes"
        );
    }

    #[test]
    fn a_students_own_close_moves_their_end() {
        let file: AssignmentPolicy = serde_yaml::from_str(
            "dates:\n  open: \"2026-12-01T09:00:00Z\"\n  due: \"2026-12-01T11:00:00Z\"\nworkspace:\n  time_limit: 75m\n",
        )
        .unwrap();
        let course = PolicyEdits::default();
        let own: PolicyEdits =
            serde_json::from_str(r#"{"dates": {"due": "2026-12-01T12:00:00Z"}}"#).unwrap();
        let clock = |own: Option<&PolicyEdits>| Clock::layered(&file, &course, own);
        let late = ready("2026-12-01T10:30:00Z");
        assert_eq!(clock(None).end(&late), Some(at("2026-12-01T11:00:00Z")));
        assert_eq!(
            clock(Some(&own)).end(&late),
            Some(at("2026-12-01T11:45:00Z")),
            "their own close leaves the whole limit"
        );
    }

    #[test]
    fn a_change_to_the_course_can_make_an_extension_stop_fitting() {
        let file: AssignmentPolicy = serde_yaml::from_str(
            "dates:\n  open: \"2026-12-01T09:00:00Z\"\n  due: \"2026-12-01T11:00:00Z\"\nworkspace:\n  time_limit: 60m\n",
        )
        .unwrap();
        let mut own: PolicyEdits =
            serde_json::from_str(r#"{"dates": {"due": "2026-12-01T12:00:00Z"}}"#).unwrap();
        own.set_key("time_limit", "1.5x").unwrap();
        let mut course = PolicyEdits::default();
        assert_eq!(Clock::layered(&file, &course, Some(&own)).misfit(), None);
        course.set_key("time_limit", "2h").unwrap();
        assert_eq!(
            Clock::layered(&file, &course, None).misfit(),
            None,
            "two hours fit the course's window"
        );
        assert_eq!(
            Clock::layered(&file, &course, Some(&own)).misfit(),
            None,
            "1.5 × 2 hours: exactly their three hours"
        );
        course.set_key("time_limit", "150m").unwrap();
        assert_eq!(
            Clock::layered(&file, &course, Some(&own)).misfit(),
            Some(Misfit {
                limit: mins(225),
                window: mins(180)
            }),
            "1.5 × 150 minutes won't fit their three hours"
        );
        assert_eq!(
            Clock::layered(&file, &course, None).misfit(),
            Some(Misfit {
                limit: mins(150),
                window: mins(120)
            })
        );
    }

    #[test]
    fn a_multiplier_follows_the_courses_limit() {
        let file: AssignmentPolicy =
            serde_yaml::from_str("workspace:\n  time_limit: 60m\n").unwrap();
        let mut course = PolicyEdits::default();
        let mut own = PolicyEdits::default();
        own.set_key("time_limit", "1.5x").unwrap();
        let limit = |course: &PolicyEdits| Rules::of(&file, course, Some(&own)).time_limit;
        assert_eq!(
            limit(&course),
            Some("90m".parse().unwrap()),
            "1.5 × the file's"
        );
        course.set_key("time_limit", "80m").unwrap();
        assert_eq!(
            limit(&course),
            Some("2h".parse().unwrap()),
            "1.5 × the course's"
        );
        course.set_key("time_limit", "none").unwrap();
        assert_eq!(limit(&course), None, "a multiple of no limit");

        let mut fixed = PolicyEdits::default();
        fixed.set_key("time_limit", "100m").unwrap();
        course.set_key("time_limit", "30m").unwrap();
        assert_eq!(
            Rules::of(&file, &course, Some(&fixed)).time_limit,
            Some("100m".parse().unwrap()),
            "a fixed length doesn't follow"
        );
    }

    #[test]
    fn added_time_may_cross_the_close() {
        let mut late = ready("2026-12-01T10:30:00Z");
        late.added = mins(10);
        assert_eq!(exam().end(&late), Some(at("2026-12-01T11:10:00Z")));
        let mut early = ready("2026-12-01T09:00:00Z");
        early.added = mins(-5);
        assert_eq!(
            exam().end(&early),
            Some(at("2026-12-01T10:10:00Z")),
            "taken away"
        );
    }

    #[test]
    fn an_end_set_by_staff_wins() {
        let mut a = ready("2026-12-01T09:00:00Z");
        a.added = mins(30);
        a.end_override = Some(at("2026-12-01T12:00:00Z"));
        assert_eq!(exam().end(&a), Some(at("2026-12-01T12:00:00Z")));
        let untimed = Clock {
            open: None,
            close: None,
            limit: None,
        };
        assert_eq!(untimed.end(&a), Some(at("2026-12-01T12:00:00Z")));
    }

    #[test]
    fn untimed_with_no_close_never_ends() {
        let open_lab = Clock {
            open: None,
            close: None,
            limit: None,
        };
        let mut a = ready("2026-12-01T09:00:00Z");
        a.added = mins(15);
        assert_eq!(open_lab.end(&a), None, "added time has nothing to add to");
        assert_eq!(open_lab.left(&a, at("2026-12-02T09:00:00Z")), None);
        let start = open_lab.starting_at(at("2026-12-01T09:00:00Z"));
        assert_eq!((start.get, start.short()), (None, false));

        let no_limit = Clock {
            limit: None,
            ..exam()
        };
        assert_eq!(
            no_limit.end(&ready("2026-12-01T09:30:00Z")),
            Some(at("2026-12-01T11:00:00Z")),
            "untimed ends at the close"
        );
        let no_close = Clock {
            close: None,
            ..exam()
        };
        assert_eq!(
            no_close.end(&ready("2026-12-01T10:30:00Z")),
            Some(at("2026-12-01T11:45:00Z")),
            "the limit alone"
        );
    }

    #[test]
    fn a_late_starter_is_told_what_they_will_get() {
        let early = exam().starting_at(at("2026-12-01T09:00:00Z"));
        assert_eq!((early.get, early.short()), (Some(mins(75)), false));
        let late = exam().starting_at(at("2026-12-01T10:30:00Z"));
        assert_eq!((late.get, late.limit), (Some(mins(30)), Some(mins(75))));
        assert!(late.short(), "30 minutes, not 75");
        let after = exam().starting_at(at("2026-12-01T11:30:00Z"));
        assert_eq!(after.get, Some(Duration::ZERO));
    }

    #[test]
    fn the_fit_check_flags_a_limit_longer_than_the_window() {
        assert_eq!(exam().misfit(), None, "75 minutes fit in two hours");
        let extra = Clock {
            limit: Some(mins(150)),
            ..exam()
        };
        assert_eq!(
            extra.misfit(),
            Some(Misfit {
                limit: mins(150),
                window: mins(120)
            })
        );
        let exactly = Clock {
            limit: Some(mins(120)),
            ..exam()
        };
        assert_eq!(exactly.misfit(), None, "exactly the window fits");
        for open_ended in [
            Clock {
                open: None,
                ..extra
            },
            Clock {
                close: None,
                ..extra
            },
            Clock {
                limit: None,
                ..extra
            },
        ] {
            assert_eq!(open_ended.misfit(), None, "{open_ended:?}");
        }
    }
}
