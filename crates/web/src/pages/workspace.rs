//! A workspace assignment, for a student: the countdown before it opens,
//! Start (with a confirm when the close cuts the time short), getting ready,
//! the workspace open in its own tab, stopped for later, can continue, and the
//! end; About this exam and the tips beside every one. Nothing about the
//! exam's content (its file rules, its starter files) shows here: that stays
//! inside the workspace.
//!
//! Start opens a Pedagog tab of its own (`?launch=start`), which starts the
//! session, shows getting ready, then asks for the one-time link and replaces
//! itself with VS Code. In Safe Exam Browser, or when the browser won't open
//! a tab, this tab does it all instead.

use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_navigate, use_query_map};
use pedagog_core::api::{
    Attempts, MyResults, MySession, SessionLink, SessionView, StartSession, StudentAssignmentPage,
    SubmissionRow, Window,
};
use pedagog_core::view::{ScoresNote, Until};

use crate::api::Problem;
use crate::cache::{Kind, invalidate, use_cached};
use crate::components::{Badge, Failed, Loading, moments};
use crate::describe::{Badge as Words, history_badge, window_badge};
use crate::pages::assignment::{Outcome, Tracked};
use crate::time::Moment;

/// What the page shows, from the student's latest attempt and the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    /// It opens later: the countdown.
    Before,
    /// It isn't open (closed, or no dates) and nothing was started.
    Closed,
    /// A fresh attempt can start.
    Ready(Next),
    /// Waiting for room, or the workspace is starting.
    Waiting(SessionView),
    /// The workspace is ready.
    Running(SessionView),
    /// Staff stopped it for later.
    Paused(SessionView),
    /// Staff let it continue.
    Resumable(SessionView),
    /// Its workspace stopped (idle, lost, couldn't start); the attempt goes on.
    Stopped(SessionView),
    /// The latest attempt ended; another may start.
    Ended(SessionView, Option<Next>),
}

/// The attempt a Start would begin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Next {
    pub number: u32,
    pub limit: Option<u32>,
    /// The close cuts the time limit short: confirm first.
    pub short: bool,
}

pub fn screen(window: Window, mine: &MySession) -> Screen {
    let next = || {
        let s = mine.starting.as_ref()?;
        let open = matches!(window, Window::Open | Window::OpenLate);
        let left = mine.attempts_limit.is_none_or(|l| mine.attempts_used < l);
        (open && left).then_some(Next {
            number: mine.attempts_used + 1,
            limit: mine.attempts_limit,
            short: s.short,
        })
    };
    match &mine.session {
        Some(s) if s.state == "ended" => Screen::Ended(s.clone(), next()),
        Some(s) => match (s.state.as_str(), s.session.as_str()) {
            ("paused", _) => Screen::Paused(s.clone()),
            ("resumable", _) => Screen::Resumable(s.clone()),
            ("starting" | "running", "ready") => Screen::Running(s.clone()),
            ("starting" | "running", "queued" | "starting") => Screen::Waiting(s.clone()),
            _ => Screen::Stopped(s.clone()),
        },
        None => match next() {
            Some(n) => Screen::Ready(n),
            None if window == Window::Upcoming => Screen::Before,
            None => Screen::Closed,
        },
    }
}

/// What a tab opened for the workspace does (`?launch=`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Launch {
    /// Start (or continue) the attempt, then open it.
    Start { short: bool },
    /// Open the workspace once it's ready.
    Open,
}

impl Launch {
    pub fn parse(q: Option<&str>) -> Option<Launch> {
        match q? {
            "start" => Some(Launch::Start { short: false }),
            "start-short" => Some(Launch::Start { short: true }),
            "open" => Some(Launch::Open),
            _ => None,
        }
    }

    pub fn query(self) -> &'static str {
        match self {
            Launch::Start { short: false } => "start",
            Launch::Start { short: true } => "start-short",
            Launch::Open => "open",
        }
    }
}

/// Safe Exam Browser: it adds ` SEB/<version>` to every user agent.
pub fn is_seb(user_agent: &str) -> bool {
    user_agent.split_whitespace().any(|w| w.starts_with("SEB/"))
}

fn seb() -> bool {
    web_sys::window()
        .and_then(|w| w.navigator().user_agent().ok())
        .is_some_and(|ua| is_seb(&ua))
}

/// Time to go, as a clock: `9:58`, `1:09:58`, or `3 days`.
pub fn countdown(ms: f64) -> String {
    let secs = (ms / 1000.0).ceil().max(0.0) as i64;
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h >= 48 {
        format!("{} days", h / 24)
    } else if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// `31 min` (whole minutes, down).
pub fn minutes(ms: i64) -> String {
    format!("{} min", ms.max(0) / 60_000)
}

/// How long it's been: `18 s`, `2 min 05 s`.
pub fn elapsed(secs: i64) -> String {
    let secs = secs.max(0);
    if secs < 60 {
        format!("{secs} s")
    } else {
        format!("{} min {:02} s", secs / 60, secs % 60)
    }
}

pub fn start_label(n: Next) -> String {
    match n.limit {
        Some(l) => format!("Start attempt {} of {l}", n.number),
        None => format!("Start attempt {}", n.number),
    }
}

/// What ended an attempt, as its badge.
pub fn ended_badge(how: Option<&str>) -> &'static str {
    match how {
        Some("time") => "Time ran out",
        Some("close") => "Closed",
        Some("student") => "You ended it",
        Some("staff") => "Ended by staff",
        Some("submit_end") => "Submitted and ended",
        _ => "Ended",
    }
}

/// Why a workspace stopped while its attempt goes on.
pub fn stopped_why(reason: Option<&str>) -> &'static str {
    match reason {
        Some("idle") => "Your workspace stopped after 10 minutes with no tab open.",
        Some("failed") => "Your workspace couldn’t start.",
        Some("lost") => "Your workspace stopped unexpectedly.",
        _ => "Your workspace stopped.",
    }
}

/// A checklist line's stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tick {
    Done,
    Now,
    Todo,
}

/// Getting ready: in line (only while queued), starting, opening VS Code.
pub fn checklist(session: &str, position: Option<i64>, secs: i64) -> Vec<(Tick, String)> {
    let start = "Starting the workspace".to_owned();
    let open = "Opening VS Code".to_owned();
    match session {
        "queued" => vec![
            (
                Tick::Now,
                position.map_or("In line for a workspace".into(), |p| {
                    format!("In line for a workspace · #{p}")
                }),
            ),
            (Tick::Todo, start),
            (Tick::Todo, open),
        ],
        "starting" => vec![
            (Tick::Now, format!("{start} · {}", elapsed(secs))),
            (Tick::Todo, open),
        ],
        _ => vec![(Tick::Done, start), (Tick::Now, open)],
    }
}

/// The tips: for a timed assignment, an exam's; untimed, those that apply.
/// `opens_at` while it hasn't opened yet; `seb` when VS Code opens in this window.
pub fn tips(timed: bool, opens_at: Option<&str>, seb: bool) -> Vec<String> {
    let mut t = vec![
        "Use a charged laptop with a current Chrome, Firefox, Edge or Safari, on a steady connection."
            .to_owned(),
    ];
    t.push(match opens_at {
        Some(at) => format!("Stay signed in to Pedagog; Start appears on this page at {at}."),
        None if seb => "Press Start when you’re settled; VS Code opens in this window.".into(),
        None => "Press Start when you’re settled; VS Code opens in a new tab.".into(),
    });
    if timed {
        t.push("Your clock starts when VS Code opens, not when you press Start, and keeps running if you close the tab.".into());
        t.push("Use one window: opening the exam somewhere else closes it here.".into());
        t.push("Submit as you go. Nothing is submitted for you when time runs out.".into());
        t.push(
            "If something goes wrong, tell your proctor right away. Lost time can be given back."
                .into(),
        );
    } else {
        t.push("Use one window: opening it somewhere else closes it here.".into());
        t.push("Submit as you go. Nothing is submitted for you.".into());
    }
    t
}

/// When results show, from what the current build's tests keep hidden
/// (`after` is when the exam closes).
pub fn results_said(note: &ScoresNote, after: Option<&str>) -> String {
    if note.hidden.is_empty() {
        return "Every test shows right away".into();
    }
    let mut when: Vec<String> = Vec::new();
    for g in &note.hidden {
        let w = match g.until {
            Until::Deadline => {
                after.map_or("after the exam closes".into(), |a| format!("after {a}"))
            }
            Until::Release => "when your instructor releases them".into(),
            Until::Never => "never".into(),
        };
        if !when.contains(&w) {
            when.push(w);
        }
    }
    if when == ["never"] {
        "Some tests show right away; the rest aren’t shown".into()
    } else {
        when.retain(|w| w != "never");
        format!("Some tests show right away; the rest {}", when.join(" or "))
    }
}

/// `9:00 AM` on today's date, else `Wed, Feb 10 · 9:00 AM`.
pub fn short(m: &Moment, today: &str) -> String {
    match m.text.split_once(" · ") {
        Some((day, clock)) if day == today => clock.to_owned(),
        _ => m.text.clone(),
    }
}

/// The window: `Wed, Feb 10 · 9:00 AM to 10:30 AM. Start by 9:15 AM to get
/// your full 75 minutes.`
pub fn window_said(
    open: Option<&Moment>,
    close: Option<&Moment>,
    limit: Option<i64>,
    start_by: Option<&Moment>,
) -> Option<String> {
    let range = match (open, close) {
        (Some(o), Some(c)) => format!("{} to {}", o.text, short(c, &o.day)),
        (None, Some(c)) => format!("Until {}", c.text),
        (Some(o), None) => format!("From {}", o.text),
        (None, None) => return None,
    };
    let by = match (start_by, limit) {
        (Some(b), Some(l)) if open.is_none_or(|o| b.ms >= o.ms) => {
            let day = open.or(close).map(|m| m.day.clone()).unwrap_or_default();
            format!(" Start by {} to get your full {l} minutes.", short(b, &day))
        }
        _ => String::new(),
    };
    Some(format!("{range}.{by}"))
}

/// The submissions in your list, as prototyped: when, which, whether it
/// counts, and its score (no files).
pub fn numbered(rows: &[SubmissionRow]) -> Vec<(u32, &SubmissionRow)> {
    let n = rows.len();
    rows.iter()
        .enumerate()
        .map(|(i, r)| (u32::try_from(n - i).unwrap_or(u32::MAX), r))
        .collect()
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// Open `url` in a tab of its own; `false` if the browser wouldn't.
#[cfg(not(test))]
fn open_tab(url: &str) -> bool {
    web_sys::window()
        .and_then(|w| w.open_with_url_and_target(url, "_blank").ok().flatten())
        .is_some()
}

/// Leave this page for `url`, replacing it in the tab's history.
#[cfg(not(test))]
fn replace_with(url: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.location().replace(url);
    }
}

#[cfg(test)]
thread_local! {
    /// What the page opened (`tab …`) or went to (`go …`), for tests.
    pub static WENT: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Whether a new tab opens, for tests.
    pub static TABS_OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

#[cfg(test)]
fn open_tab(url: &str) -> bool {
    let opens = TABS_OPEN.with(std::cell::Cell::get);
    if opens {
        WENT.with(|w| w.borrow_mut().push(format!("tab {url}")));
    }
    opens
}

#[cfg(test)]
fn replace_with(url: &str) {
    WENT.with(|w| w.borrow_mut().push(format!("go {url}")));
}

/// The close (RFC 3339), for "the deadline" in results.
fn deadline_of(page: &StudentAssignmentPage) -> Option<String> {
    let d = &page.assignment.dates;
    d.late_due
        .clone()
        .filter(|l| l != "always")
        .or(d.due.clone())
}

/// The page's own address, without its query.
fn here(course: &str, slug: &str) -> String {
    format!("/courses/{course}/assignments/{slug}")
}

/// A workspace assignment's page: fetches the student's session and follows
/// it; `?launch=` makes this tab the workspace's.
#[component]
pub fn Workspace(
    /// The assignment, refetched as it changes (kept out of the tab's own
    /// state, so a refetch never restarts what this tab is doing).
    page: Signal<Option<StudentAssignmentPage>>,
    course: String,
    slug: String,
    results: ReadSignal<Option<Result<Option<MyResults>, Problem>>, LocalStorage>,
    history: ReadSignal<Option<Result<Vec<SubmissionRow>, Problem>>, LocalStorage>,
    tracked: RwSignal<Tracked>,
) -> impl IntoView {
    let base = here(&course, &slug);
    let mine_key = format!("{base}/sessions/mine");
    let mine = {
        let key = mine_key.clone();
        use_cached(
            move || key.clone(),
            Kind::Revalidate,
            |path| async move { crate::api::get::<MySession>(&path).await },
        )
    };
    let query = use_query_map();
    let launch = Memo::new(move |_| query.with(|q| Launch::parse(q.get("launch").as_deref())));
    let navigate = use_navigate();
    let problem = RwSignal::new(None::<Problem>);
    let confirming = RwSignal::new(false);
    let now = RwSignal::new(crate::time::now_millis());
    if let Ok(h) = set_interval_with_handle(
        move || now.set(crate::time::now_millis()),
        std::time::Duration::from_secs(1),
    ) {
        on_cleanup(move || h.clear());
    }
    let current = Memo::new(move |_| match mine.get() {
        Some(Ok(m)) => page.with(|p| p.as_ref().map(|p| screen(p.assignment.window, &m))),
        _ => None,
    });

    // While in line, where it stands moves without an event: ask every 5 s.
    // Once it opens, the page fetches what it gives.
    {
        let (key, base) = (mine_key.clone(), base.clone());
        let last = StoredValue::new(crate::time::now_millis());
        let opened = StoredValue::new(false);
        Effect::new(move || {
            let t = now.get();
            match current.get() {
                Some(Screen::Waiting(s))
                    if s.session == "queued" && t - last.get_value() >= 5000.0 =>
                {
                    last.set_value(t);
                    invalidate(&key);
                }
                Some(Screen::Before)
                    if page
                        .with(|p| p.as_ref().and_then(|p| moments(&p.assignment.dates).open))
                        .is_some_and(|o| t >= o.ms)
                        && !opened.get_value() =>
                {
                    opened.set_value(true);
                    invalidate(&base);
                }
                _ => {}
            }
        });
    }

    // A tab for the workspace: start, then open it once it's ready.
    let start_path = format!("{base}/sessions");
    {
        let (navigate, base, key) = (navigate.clone(), base.clone(), mine_key.clone());
        Effect::new(move || {
            let Some(Launch::Start { short }) = launch.get() else {
                return;
            };
            // From here a reload only opens, never starts again.
            navigate(
                &format!("{base}?launch=open"),
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
            let (path, navigate, base, key) = (
                start_path.clone(),
                navigate.clone(),
                base.clone(),
                key.clone(),
            );
            leptos::task::spawn_local(async move {
                let body = StartSession {
                    confirm_short: short,
                };
                match crate::api::post::<SessionView>(&path, &body).await {
                    Ok(_) => invalidate(&key),
                    Err(p) => {
                        problem.set(Some(p));
                        navigate(
                            &base,
                            NavigateOptions {
                                replace: true,
                                ..Default::default()
                            },
                        );
                    }
                }
            });
        });
    }
    let opening = RwSignal::new(false);
    {
        let (navigate, base, course) = (navigate.clone(), base.clone(), course.clone());
        Effect::new(move || {
            if launch.get() != Some(Launch::Open) {
                return;
            }
            match current.get() {
                None | Some(Screen::Ready(_) | Screen::Waiting(_)) => {}
                Some(Screen::Running(s)) => {
                    if opening.get_untracked() {
                        return;
                    }
                    opening.set(true);
                    let path = format!("/courses/{course}/sessions/{}/open", s.id);
                    let (navigate, base) = (navigate.clone(), base.clone());
                    leptos::task::spawn_local(async move {
                        match crate::api::post::<SessionLink>(&path, &serde_json::json!({})).await {
                            Ok(link) => replace_with(&link.url),
                            Err(p) => {
                                problem.set(Some(p));
                                opening.set(false);
                                navigate(
                                    &base,
                                    NavigateOptions {
                                        replace: true,
                                        ..Default::default()
                                    },
                                );
                            }
                        }
                    });
                }
                // Nothing to open: an ordinary page again.
                Some(_) => navigate(
                    &base,
                    NavigateOptions {
                        replace: true,
                        ..Default::default()
                    },
                ),
            }
        });
    }

    let go = {
        let (navigate, base) = (navigate.clone(), base.clone());
        Callback::new(move |l: Launch| {
            problem.set(None);
            let url = format!("{base}?launch={}", l.query());
            if seb() || !open_tab(&url) {
                navigate(&url, Default::default());
            }
        })
    };
    let launching = Signal::derive(move || launch.get().is_some());
    let course = StoredValue::new(course);
    move || {
        let rows = match history.get() {
            Some(Ok(rows)) => rows,
            _ => Vec::new(),
        };
        let shown = match results.get() {
            Some(Ok(r)) => r,
            _ => None,
        };
        match (mine.get(), page.get()) {
            (None, _) | (_, None) => view! { <Loading/> }.into_any(),
            (Some(Err(p)), _) => view! { <Failed problem=p/> }.into_any(),
            (Some(Ok(m)), Some(page)) => view! {
                <SessionPage page=page mine=m rows=rows results=shown tracked=tracked
                    course=course.get_value() now=now.into() launching=launching
                    opening=opening.into() problem=problem confirming=confirming go=go seb=seb()/>
            }
            .into_any(),
        }
    }
}

/// The page for one state of the student's session: what the api said,
/// drawn; `go` opens the workspace (a new tab, else this one).
#[component]
pub fn SessionPage(
    page: StudentAssignmentPage,
    mine: MySession,
    rows: Vec<SubmissionRow>,
    results: Option<MyResults>,
    tracked: RwSignal<Tracked>,
    course: String,
    now: Signal<f64>,
    /// This tab is the workspace's (`?launch=`).
    launching: Signal<bool>,
    /// The one-time link is on its way.
    opening: Signal<bool>,
    problem: RwSignal<Option<Problem>>,
    /// The late-start confirm is open.
    confirming: RwSignal<bool>,
    go: Callback<Launch>,
    /// In Safe Exam Browser: VS Code opens in this window.
    seb: bool,
) -> impl IntoView {
    let a = &page.assignment;
    let m = moments(&a.dates);
    let close = m.late_due.clone().or(m.due.clone());
    let today = crate::time::moment_at(now.get_untracked())
        .map(|t| t.day)
        .unwrap_or_default();
    let at = move |mo: &Moment| short(mo, &today);
    let timed = mine.limit_minutes.is_some();
    let screen = screen(a.window, &mine);
    let ms = |rfc: &Option<String>| rfc.as_deref().and_then(crate::time::moment);
    let badge = match &screen {
        Screen::Paused(_) => Words {
            class: "b-staff",
            glyph: "❚❚",
            text: "Stopped for later".into(),
        },
        Screen::Resumable(_) => Words {
            class: "b-info",
            glyph: "▶",
            text: "You can continue".into(),
        },
        _ => match (a.window, &m.open, &close) {
            (Window::Upcoming, Some(o), _) => Words {
                class: "b-info",
                glyph: "●",
                text: format!("Opens at {}", at(o)),
            },
            (Window::Open | Window::OpenLate, _, Some(c)) => Words {
                class: "b-pass",
                glyph: "●",
                text: format!("Open · closes {}", at(c)),
            },
            (w, _, _) => window_badge(w, &m),
        },
    };
    let opens_at = (screen == Screen::Before)
        .then(|| m.open.as_ref().map(&at))
        .flatten();
    let message = |s: &SessionView| {
        s.message.clone().map(|text| {
            let who = match (&s.message_by, ms(&s.message_at)) {
                (Some(by), Some(when)) => Some(format!("{by} · {}", at(&when))),
                (Some(by), None) => Some(by.clone()),
                _ => None,
            };
            view! {
                <div class="msg" role="note">
                    {who.map(|w| view! { <span class="who">{w}</span> })}
                    <span>{text}</span>
                </div>
            }
        })
    };
    let close_at = close.as_ref().map(&at);
    let get = mine.starting.as_ref().and_then(|s| s.get_minutes);
    let ready_card = |n: Next| {
        let (have, sub) = match (mine.limit_minutes, get) {
            (Some(limit), Some(get)) if n.short => (
                format!("{get} min"),
                format!(
                    "The exam closes at {}, so not the full {limit}.",
                    close_at.clone().unwrap_or_default()
                ),
            ),
            (Some(limit), _) => (
                format!("{} min", get.unwrap_or(limit)),
                match &close_at {
                    Some(c) => {
                        format!("from when your workspace is ready · until {c} at the latest")
                    }
                    None => "from when your workspace is ready".into(),
                },
            ),
            (None, _) => match &close_at {
                Some(c) => (format!("Until {c}"), String::new()),
                None => ("No time limit".into(), String::new()),
            },
        };
        view! {
            <section class="card card-pad stack g-4 startcard" aria-labelledby="start-h">
                <div class="row between" style="align-items: flex-start">
                    <div class="stack g-1">
                        <span class="eyebrow" id="start-h">"You’ll have"</span>
                        <span class="big">{have}</span>
                        {(!sub.is_empty()).then(|| view! { <span class="small muted">{sub}</span> })}
                    </div>
                    <button class="btn btn-primary btn-lg" type="button" on:click=move |_| {
                        if n.short {
                            confirming.set(true);
                        } else {
                            go.run(Launch::Start { short: false });
                        }
                    }>{start_label(n)}</button>
                </div>
            </section>
        }
    };
    let continue_card = |s: &SessionView, have: Option<String>, sub: String| {
        let label = format!("Continue attempt {}", s.attempt);
        view! {
            <section class="card card-pad stack g-4 startcard" aria-labelledby="go-on-h">
                <div class="row between" style="align-items: flex-start">
                    <div class="stack g-1" id="go-on-h">
                        {have.map(|h| view! { <span class="eyebrow">"You’ll have"</span><span class="big">{h}</span> })}
                        <span class="small muted">{sub}</span>
                    </div>
                    <button class="btn btn-primary btn-lg" type="button"
                        on:click=move |_| go.run(Launch::Start { short: false })>{label}</button>
                </div>
                {message(s)}
            </section>
        }
    };
    let launch_tab = launching.get_untracked();
    let waiting_card = |s: &SessionView| {
        let session = s.session.clone();
        let position = s.queue_position;
        let since = ms(&s.queued_at).map(|q| q.ms);
        let opens = if launch_tab {
            "this page opens VS Code by itself."
        } else {
            "VS Code opens by itself in its own tab."
        };
        let intro = if timed {
            format!(
                "Your time starts when it opens, not now. This usually takes under a minute; {opens}"
            )
        } else {
            format!("This usually takes under a minute; {opens}")
        };
        view! {
            <section class="card card-pad stack g-4" aria-labelledby="ready-h" aria-live="polite">
                <div class="row g-3">
                    <span class="spinner spinner-lg" aria-hidden="true"></span>
                    <h2 class="h2" id="ready-h">"Getting your workspace ready"</h2>
                </div>
                <p class="muted">{intro}</p>
                <ul class="checklist">
                    {move || {
                        let secs = since.map_or(0, |q| ((now.get() - q) / 1000.0) as i64);
                        checklist(&session, position, secs).into_iter().map(|(tick, line)| {
                            let (class, glyph) = match tick {
                                Tick::Done => ("done", "✓"),
                                Tick::Now => ("now", "◌"),
                                Tick::Todo => ("todo", "○"),
                            };
                            view! { <li class=class><span aria-hidden="true">{glyph}</span>{line}</li> }
                        }).collect_view()
                    }}
                </ul>
                {move || (timed && since.is_some_and(|q| now.get() - q > 120_000.0)).then(|| view! {
                    <p class="small faint">"Taking more than 2 minutes? Tell your proctor; no time is lost while you wait."</p>
                })}
            </section>
        }
    };
    let submissions = numbered(&rows)
        .into_iter()
        .map(|(n, r)| {
            let when = crate::time::moment(&r.counted_at).map(|w| at(&w)).unwrap_or_default();
            let score = history_badge(r.status, r.shown).text;
            let counts = r.counts;
            view! {
                <span class="mono">{when}</span>
                <span>{format!("Submission {n}")}
                    {counts.then(|| view! { <span class="badge b-accent" style="margin-left: 6px"><span class="gl" aria-hidden="true">"★"</span>"Counts"</span> })}
                </span>
                <span class="muted">{score}</span>
            }
        })
        .collect_view();
    let has_rows = !rows.is_empty();
    let used_up = mine
        .attempts_limit
        .and_then(|limit| {
            Attempts {
                used: mine.attempts_used,
                limit,
            }
            .used_up()
        })
        .map(|why| format!("{}.", capitalized(&why)));
    let cards = match screen.clone() {
        Screen::Before => {
            let open = m.open.clone();
            let opens_ms = open.as_ref().map(|o| o.ms);
            let label = open.as_ref().map_or("Start".into(), |o| format!("Start at {}", at(o)));
            view! {
                <section class="card card-pad stack g-4 startcard" aria-labelledby="before-h">
                    <div class="row between" style="align-items: flex-end">
                        <div class="stack g-1">
                            <span class="eyebrow" id="before-h">"Starts in"</span>
                            <span class="big countdown" role="timer">{move || opens_ms.map(|o| countdown(o - now.get()))}</span>
                            <span class="small muted">{open.map(|o| o.text)}</span>
                        </div>
                        <button class="btn btn-primary btn-lg" type="button" disabled=true>{label}</button>
                    </div>
                    <p class="small muted">"This page updates by itself; you don’t need to reload."</p>
                </section>
            }
            .into_any()
        }
        Screen::Closed => view! {
            <section class="card card-pad"><p class="muted">{format!("{}.", capitalized(&a.status))}</p></section>
        }
        .into_any(),
        Screen::Ready(n) => ready_card(n).into_any(),
        Screen::Waiting(s) => waiting_card(&s).into_any(),
        Screen::Running(s) if launch_tab || opening.get_untracked() => waiting_card(&s).into_any(),
        Screen::Running(s) => {
            let ends = ms(&s.ends_at).map(|e| format!("Ends at {}", at(&e)));
            view! {
                <section class="card card-pad stack g-4" aria-labelledby="open-h">
                    <div class="row between" style="align-items: flex-start">
                        <div class="stack g-1">
                            <h2 class="h2" id="open-h">"Your workspace is open in its own tab"</h2>
                            {ends.map(|e| view! { <span class="small muted">{e}</span> })}
                        </div>
                        <button class="btn btn-primary btn-lg" type="button"
                            on:click=move |_| go.run(Launch::Open)>"Open VS Code"</button>
                    </div>
                </section>
            }
            .into_any()
        }
        Screen::Paused(s) => {
            let saved = s.saved_ms.filter(|_| timed).map(minutes);
            let n = a.mine.as_ref().map_or(0, |m| m.submissions);
            let with = match n {
                0 => String::new(),
                1 => ", with your submission".into(),
                n => format!(", with your {n} submissions"),
            };
            let work = ms(&s.stopped_at).map(|t| format!("Saved as it was at {}{with}", at(&t)));
            view! {
                <section class="card card-pad stack g-4" aria-labelledby="paused-h">
                    <h2 class="h2" id="paused-h">"Your attempt is stopped for later"</h2>
                    {message(&s)}
                    <dl class="facts">
                        {saved.map(|t| view! { <dt>"Time saved"</dt><dd><b>{t}</b>", counted from when you continue"</dd> })}
                        {work.map(|w| view! { <dt>"Your work"</dt><dd>{w}</dd> })}
                    </dl>
                    <p class="small muted">"You can’t open it until your instructor lets you continue."</p>
                </section>
            }
            .into_any()
        }
        Screen::Resumable(s) => {
            let (have, sub) = match (s.granted_ms, ms(&s.ends_at)) {
                (Some(g), _) => (
                    Some(minutes(g)),
                    "from when your workspace is ready · same files and submissions",
                ),
                (None, Some(e)) => (Some(format!("Until {}", at(&e))), "same files and submissions"),
                (None, None) => (None, "same files and submissions"),
            };
            continue_card(&s, have, capitalized(sub)).into_any()
        }
        Screen::Stopped(s) => {
            let why = stopped_why(s.stop_reason.as_deref());
            let (have, sub) = match ms(&s.ends_at) {
                Some(e) if timed => (
                    Some(minutes((e.ms - now.get_untracked()) as i64)),
                    format!("{why} Your clock kept running: ends {}.", at(&e)),
                ),
                _ => (None, format!("{why} Your work is saved.")),
            };
            continue_card(&s, have, sub).into_any()
        }
        Screen::Ended(s, next) => {
            let ended = ms(&s.ended_at).map(|e| at(&e)).unwrap_or_default();
            let heading = if mine.attempts_limit == Some(1) {
                format!("Your attempt ended at {ended}")
            } else {
                format!("Attempt {} ended at {ended}", s.attempt)
            };
            let used_up = next.is_none().then_some(used_up).flatten();
            view! {
                <section class="card card-pad stack g-4" aria-labelledby="ended-h">
                    <div class="row between">
                        <h2 class="h2" id="ended-h">{heading}</h2>
                        <span class="badge">{ended_badge(s.ended_how.as_deref())}</span>
                    </div>
                    {message(&s)}
                    <p class="muted">"Your work is saved."</p>
                    {has_rows.then(|| view! { <div class="att" aria-label="Your submissions">{submissions}</div> })}
                    {used_up.map(|u| view! { <p class="small muted">{u}</p> })}
                </section>
                {next.map(ready_card)}
            }
            .into_any()
        }
    };
    let short_dialog = mine.starting.as_ref().filter(|s| s.short).map(|s| {
        let (get, limit) = (s.get_minutes.unwrap_or(0), s.limit_minutes.unwrap_or(0));
        let only = (mine.attempts_limit == Some(1)).then_some(" This is your only attempt.");
        let c = close_at.clone().unwrap_or_default();
        move || {
            confirming.get().then(|| view! {
                <div class="backdrop" style="position: fixed">
                    <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="late-h">
                        <h2 class="dialog-h" id="late-h">{format!("Start with {get} minutes?")}</h2>
                        <div class="dialog-b">
                            <p>"The exam closes at "<b>{c.clone()}</b>", so you’ll have "<b>{format!("{get} minutes")}</b>
                                {format!(", not {limit}.")}{only}</p>
                            <p class="small">"If you have an accommodation or were told you’d get more time, ask your instructor before starting."</p>
                        </div>
                        <div class="dialog-f">
                            <button class="btn" type="button" on:click=move |_| confirming.set(false)>"Not yet"</button>
                            <button class="btn btn-primary" type="button" on:click=move |_| {
                                confirming.set(false);
                                go.run(Launch::Start { short: true });
                            }>"Start anyway"</button>
                        </div>
                    </div>
                </div>
            })
        }
    });

    // About this exam.
    let start_by = match (&close, mine.limit_minutes) {
        (Some(c), Some(l)) => crate::time::moment_at(c.ms - (l as f64) * 60_000.0),
        _ => None,
    };
    let window_line = window_said(
        m.open.as_ref(),
        close.as_ref(),
        mine.limit_minutes,
        start_by.as_ref(),
    );
    let results_line = page
        .scores_note
        .as_ref()
        .map(|n| results_said(n, close_at.as_deref()));
    let about = if timed {
        "About this exam"
    } else {
        "About this assignment"
    };
    let attempts = mine
        .attempts_limit
        .map_or("No limit".to_owned(), |l| l.to_string());
    let deadline = deadline_of(&page);
    view! {
        <header class="row g-3" style="margin-bottom: 24px">
            <h1 class="title">{a.name.clone()}</h1>
            <Badge words=badge/>
        </header>
        {move || problem.get().map(|p| view! { <Failed problem=p/> })}
        <div class="sa">
            <div class="sa-main">
                {cards}
                {results.map(|r| view! { <Outcome mine=r tracked=tracked deadline=deadline course=course downloads=false/> })}
                <section class="card card-pad stack g-3" aria-labelledby="about-h">
                    <h2 class="h2" id="about-h">{about}</h2>
                    <dl class="facts">
                        <dt>"Format"</dt>
                        <dd>{if timed { "Timed, in VS Code in your browser" } else { "In VS Code in your browser" }}</dd>
                        {mine.limit_minutes.map(|l| view! { <dt>"Time limit"</dt><dd>{format!("{l} minutes, counted from when your workspace opens")}</dd> })}
                        {window_line.map(|w| view! { <dt>"Window"</dt><dd>{w}</dd> })}
                        <dt>"Attempts"</dt><dd>{attempts}</dd>
                        {results_line.map(|r| view! { <dt>"Results"</dt><dd>{r}</dd> })}
                    </dl>
                </section>
            </div>
            <div class="sa-side">
                <section class="card card-pad stack g-3" aria-labelledby="tips-h">
                    <h2 class="h2" id="tips-h">"Before you start"</h2>
                    <ul class="small tips">
                        {tips(timed, opens_at.as_deref(), seb).into_iter().map(|t| view! { <li>{t}</li> }).collect_view()}
                    </ul>
                </section>
            </div>
        </div>
        {short_dialog}
    }
}

/// A workspace assignment while workspaces are off for this instance: what
/// the student has (results, submissions), and why there's no Start.
#[component]
pub fn Unavailable(
    page: StudentAssignmentPage,
    rows: Vec<SubmissionRow>,
    results: Option<MyResults>,
    tracked: RwSignal<Tracked>,
    course: String,
) -> impl IntoView {
    let deadline = deadline_of(&page);
    let list = numbered(&rows)
        .into_iter()
        .map(|(n, r)| {
            let when = crate::time::moment(&r.counted_at).map(|w| w.text).unwrap_or_default();
            view! {
                <span class="mono">{when}</span>
                <span>{format!("Submission {n}")}
                    {r.counts.then(|| view! { <span class="badge b-accent" style="margin-left: 6px"><span class="gl" aria-hidden="true">"★"</span>"Counts"</span> })}
                </span>
                <span class="muted">{history_badge(r.status, r.shown).text}</span>
            }
        })
        .collect_view();
    view! {
        <div class="stack g-5">
            <div class="alert alert-info" role="note">
                <span class="ic" aria-hidden="true">"i"</span>
                <div class="body"><span>"Workspaces aren’t turned on for this instance of Pedagog yet, so this assignment can’t be started."</span></div>
            </div>
            {results.map(|r| view! { <Outcome mine=r tracked=tracked deadline=deadline course=course downloads=false/> })}
            {(!rows.is_empty()).then(|| view! {
                <section class="card card-pad stack g-3" aria-labelledby="subs-h">
                    <h2 class="h2" id="subs-h">"Your submissions"</h2>
                    <div class="att">{list}</div>
                </section>
            })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pedagog_core::api::StartingView;
    use pedagog_core::view::HiddenGroup;

    pub(super) fn view_of(state: &str, session: &str) -> SessionView {
        SessionView {
            id: 9,
            attempt: 1,
            state: state.into(),
            session: session.into(),
            host: "lab-a1b2.ws.localhost".into(),
            ..Default::default()
        }
    }

    pub(super) fn mine(session: Option<SessionView>, used: u32, limit: Option<u32>) -> MySession {
        let open = session.as_ref().is_some_and(|s| s.state != "ended");
        MySession {
            starting: (!open).then_some(StartingView {
                get_minutes: Some(75),
                limit_minutes: Some(75),
                short: false,
            }),
            session,
            limit_minutes: Some(75),
            attempts_used: used,
            attempts_limit: limit,
        }
    }

    #[test]
    fn the_screen_follows_the_attempt_and_the_window() {
        let fresh = mine(None, 0, Some(1));
        assert_eq!(screen(Window::Upcoming, &fresh), Screen::Before);
        assert_eq!(
            screen(Window::Open, &fresh),
            Screen::Ready(Next {
                number: 1,
                limit: Some(1),
                short: false
            })
        );
        assert_eq!(screen(Window::Closed, &fresh), Screen::Closed);
        assert_eq!(screen(Window::NoDates, &fresh), Screen::Closed);
        let at = |state: &str, session: &str| {
            screen(
                Window::Open,
                &mine(Some(view_of(state, session)), 1, Some(1)),
            )
        };
        assert!(matches!(at("starting", "queued"), Screen::Waiting(_)));
        assert!(matches!(at("starting", "starting"), Screen::Waiting(_)));
        assert!(matches!(at("starting", "ready"), Screen::Running(_)));
        assert!(matches!(at("running", "ready"), Screen::Running(_)));
        assert!(matches!(at("paused", "stopped"), Screen::Paused(_)));
        assert!(matches!(at("resumable", "stopped"), Screen::Resumable(_)));
        assert!(matches!(at("stopped", "stopped"), Screen::Stopped(_)));
        assert!(
            matches!(at("ended", "stopped"), Screen::Ended(_, None)),
            "none left"
        );
        let another = screen(
            Window::Open,
            &mine(Some(view_of("ended", "stopped")), 1, Some(3)),
        );
        assert!(
            matches!(
                another,
                Screen::Ended(
                    _,
                    Some(Next {
                        number: 2,
                        limit: Some(3),
                        ..
                    })
                )
            ),
            "{another:?}"
        );
        let closed = screen(
            Window::Closed,
            &mine(Some(view_of("ended", "stopped")), 1, Some(3)),
        );
        assert!(matches!(closed, Screen::Ended(_, None)), "closed: no next");
    }

    #[test]
    fn a_launch_says_what_its_tab_does() {
        for l in [
            Launch::Start { short: false },
            Launch::Start { short: true },
            Launch::Open,
        ] {
            assert_eq!(Launch::parse(Some(l.query())), Some(l));
        }
        assert_eq!(Launch::parse(Some("nope")), None);
        assert_eq!(Launch::parse(None), None);
        assert!(is_seb(
            "Mozilla/5.0 (Macintosh) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Safari/605.1.15 SEB/3.3"
        ));
        assert!(!is_seb("Mozilla/5.0 (X11; Linux x86_64) Chrome/131.0"));
    }

    #[test]
    fn times_read_as_clocks() {
        assert_eq!(countdown(600_000.0), "10:00");
        assert_eq!(countdown(599_001.0), "10:00", "rounds up to the second");
        assert_eq!(countdown(3_725_000.0), "1:02:05");
        assert_eq!(countdown(3.0 * 86_400_000.0), "3 days");
        assert_eq!(countdown(-5.0), "0:00");
        assert_eq!(minutes(31 * 60_000 + 59_000), "31 min");
        assert_eq!(elapsed(18), "18 s");
        assert_eq!(elapsed(125), "2 min 05 s");
        let n = |limit| Next {
            number: 2,
            limit,
            short: false,
        };
        assert_eq!(start_label(n(Some(3))), "Start attempt 2 of 3");
        assert_eq!(start_label(n(None)), "Start attempt 2");
    }

    #[test]
    fn getting_ready_shows_the_line_only_while_queued() {
        let queued = checklist("queued", Some(3), 0);
        assert_eq!(
            queued[0],
            (Tick::Now, "In line for a workspace · #3".into())
        );
        assert_eq!(queued.len(), 3);
        let starting = checklist("starting", None, 18);
        assert_eq!(
            starting,
            vec![
                (Tick::Now, "Starting the workspace · 18 s".into()),
                (Tick::Todo, "Opening VS Code".into())
            ]
        );
        assert_eq!(
            checklist("ready", None, 40)[1],
            (Tick::Now, "Opening VS Code".into())
        );
    }

    #[test]
    fn the_tips_fit_an_exam_or_a_lab() {
        let exam = tips(true, Some("9:00 AM"), false);
        assert!(exam[1].ends_with("Start appears on this page at 9:00 AM."));
        assert!(exam.iter().any(|t| t.contains("proctor")));
        let lab = tips(false, None, false);
        assert!(
            lab.iter()
                .all(|t| !t.contains("proctor") && !t.contains("clock"))
        );
        assert!(lab[1].ends_with("VS Code opens in a new tab."));
        assert!(tips(false, None, true)[1].ends_with("VS Code opens in this window."));
    }

    #[test]
    fn when_results_show_is_read_from_the_hidden_tests() {
        let group = |until| HiddenGroup {
            until,
            tests: 1,
            parts: 0,
            points: 2.0,
            extra_credit: 0.0,
            named: vec![],
        };
        assert_eq!(
            results_said(&ScoresNote::default(), None),
            "Every test shows right away"
        );
        let after = ScoresNote {
            hidden: vec![group(Until::Deadline)],
            ..Default::default()
        };
        assert_eq!(
            results_said(&after, Some("10:30 AM")),
            "Some tests show right away; the rest after 10:30 AM"
        );
        let mixed = ScoresNote {
            hidden: vec![group(Until::Release), group(Until::Never)],
            ..Default::default()
        };
        assert_eq!(
            results_said(&mixed, None),
            "Some tests show right away; the rest when your instructor releases them"
        );
    }

    fn moment(ms: f64, day: &str, clock: &str) -> Moment {
        Moment {
            ms,
            day: day.into(),
            text: format!("{day} · {clock}"),
            zone: String::new(),
        }
    }

    #[test]
    fn the_window_says_when_to_start_for_the_full_time() {
        let open = moment(0.0, "Wed, Feb 10", "9:00 AM");
        let close = moment(90.0 * 60_000.0, "Wed, Feb 10", "10:30 AM");
        let by = moment(15.0 * 60_000.0, "Wed, Feb 10", "9:15 AM");
        assert_eq!(
            window_said(Some(&open), Some(&close), Some(75), Some(&by)).as_deref(),
            Some(
                "Wed, Feb 10 · 9:00 AM to 10:30 AM. Start by 9:15 AM to get your full 75 minutes."
            )
        );
        let too_late = moment(-1.0, "Wed, Feb 10", "8:59 AM");
        assert_eq!(
            window_said(Some(&open), Some(&close), Some(91), Some(&too_late)).as_deref(),
            Some("Wed, Feb 10 · 9:00 AM to 10:30 AM."),
            "the limit doesn't fit: no start-by"
        );
        assert_eq!(window_said(None, None, None, None), None);
        assert_eq!(short(&close, "Wed, Feb 10"), "10:30 AM");
        assert_eq!(short(&close, "Thu, Feb 11"), "Wed, Feb 10 · 10:30 AM");
        assert_eq!(ended_badge(Some("time")), "Time ran out");
        assert_eq!(
            stopped_why(Some("idle")),
            "Your workspace stopped after 10 minutes with no tab open."
        );
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use pedagog_core::api::{DatesView, StartingView, StudentAssignment, SubmitRules};
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::tests::{mine, view_of};
    use super::*;
    use crate::testing::{FakeApi, all, mount, settle, text, until};

    wasm_bindgen_test_configure!(run_in_browser);

    /// Now plus `minutes`, as RFC 3339.
    fn iso(minutes: f64) -> String {
        let d = js_sys::Date::new(&(js_sys::Date::now() + minutes * 60_000.0).into());
        String::from(d.to_iso_string())
    }

    /// A timed exam, open 10 minutes ago and closing in 90, whose file rules
    /// (which must never show here) name `linked_list.py`.
    fn page(window: Window) -> StudentAssignmentPage {
        let (open, due) = match window {
            Window::Upcoming => (iso(10.0), iso(100.0)),
            Window::Closed => (iso(-100.0), iso(-10.0)),
            _ => (iso(-10.0), iso(90.0)),
        };
        StudentAssignmentPage {
            assignment: StudentAssignment {
                slug: "lab".into(),
                name: "Exam 1: Linked lists".into(),
                dates: DatesView {
                    open: Some(open),
                    due: Some(due),
                    late_due: None,
                },
                window,
                status: if window == Window::Closed {
                    "it's closed: the deadline has passed".into()
                } else {
                    "open".into()
                },
                accepting: true,
                mine: None,
                attempts: None,
            },
            rules: Some(SubmitRules {
                required: vec!["linked_list.py".into()],
                ..Default::default()
            }),
            highest: false,
            scores_note: None,
            workspace: true,
            sessions: true,
        }
    }

    fn went() -> Vec<String> {
        WENT.with(|w| w.borrow().clone())
    }

    fn forget() {
        WENT.with(|w| w.borrow_mut().clear());
    }

    fn show(page: StudentAssignmentPage, mine: MySession, launching: bool) -> web_sys::HtmlElement {
        mount(move || {
            let go = Callback::new(|l: Launch| {
                WENT.with(|w| w.borrow_mut().push(format!("launch {}", l.query())));
            });
            view! {
                <SessionPage page=page mine=mine rows=vec![] results=None
                    tracked=RwSignal::new(Tracked::default()) course="c".to_owned()
                    now=Signal::derive(crate::time::now_millis) launching=Signal::derive(move || launching)
                    opening=Signal::derive(|| false) problem=RwSignal::new(None)
                    confirming=RwSignal::new(false) go=go seb=false/>
            }
        })
    }

    /// Nothing about the exam's content: its file rules, starter files or
    /// what's submitted stay inside the workspace.
    fn nothing_about_files(root: &web_sys::HtmlElement) {
        let html = root.inner_html();
        for word in [
            "linked_list.py",
            "Must include",
            "What’s submitted",
            "Submitted:",
            "starter",
            "Not saved",
        ] {
            assert!(!html.contains(word), "{word:?} shows outside the workspace");
        }
        assert!(all(root, "a[download]").is_empty(), "no downloads");
    }

    fn click(root: &web_sys::HtmlElement, selector: &str, label: &str) {
        all(root, selector)
            .into_iter()
            .find(|b| b.text_content().unwrap_or_default() == label)
            .unwrap_or_else(|| panic!("no {label:?}"))
            .unchecked_into::<web_sys::HtmlElement>()
            .click();
    }

    #[wasm_bindgen_test]
    async fn before_it_opens_a_countdown_and_start_waits() {
        let root = show(page(Window::Upcoming), mine(None, 0, Some(1)), false);
        assert!(text(&root, ".badge").starts_with("●Opens at "));
        assert!(text(&root, "button").starts_with("Start at "));
        let count = text(&root, ".countdown");
        assert!(count == "10:00" || count == "9:59", "{count}");
        assert!(all(&root, "button.btn-primary")[0].has_attribute("disabled"));
        assert!(root.inner_html().contains("This page updates by itself"));
        assert!(text(&root, ".tips").contains("Start appears on this page at"));
        assert_eq!(text(&root, "#about-h"), "About this exam");
        nothing_about_files(&root);
    }

    #[wasm_bindgen_test]
    async fn ready_starts_attempt_one_of_one() {
        forget();
        let root = show(page(Window::Open), mine(None, 0, Some(1)), false);
        assert_eq!(text(&root, ".startcard .big"), "75 min");
        assert!(
            text(&root, ".startcard .small")
                .starts_with("from when your workspace is ready · until")
        );
        assert!(text(&root, ".badge").starts_with("●Open · closes"));
        let facts = text(&root, ".facts");
        assert!(
            facts.contains("Timed, in VS Code in your browser"),
            "{facts}"
        );
        assert!(facts.contains("75 minutes, counted from when your workspace opens"));
        assert!(facts.contains("Start by"), "{facts}");
        click(&root, "button", "Start attempt 1 of 1");
        assert_eq!(went(), ["launch start"]);
        nothing_about_files(&root);
    }

    #[wasm_bindgen_test]
    async fn a_short_start_is_confirmed() {
        forget();
        let short = MySession {
            starting: Some(StartingView {
                get_minutes: Some(30),
                limit_minutes: Some(75),
                short: true,
            }),
            ..mine(None, 0, Some(1))
        };
        let root = show(page(Window::Open), short, false);
        assert_eq!(text(&root, ".startcard .big"), "30 min");
        assert!(text(&root, ".startcard .small").ends_with("so not the full 75."));
        click(&root, "button", "Start attempt 1 of 1");
        until("the confirm", || !all(&root, "[role=dialog]").is_empty()).await;
        assert_eq!(text(&root, ".dialog-h"), "Start with 30 minutes?");
        assert!(text(&root, ".dialog-b").contains("This is your only attempt."));
        assert!(went().is_empty(), "nothing starts before the confirm");
        click(&root, "button", "Not yet");
        until("closed", || all(&root, "[role=dialog]").is_empty()).await;
        click(&root, "button", "Start attempt 1 of 1");
        until("the confirm again", || {
            !all(&root, "[role=dialog]").is_empty()
        })
        .await;
        click(&root, "button", "Start anyway");
        assert_eq!(went(), ["launch start-short"]);
    }

    #[wasm_bindgen_test]
    async fn getting_ready_follows_the_line_then_the_start() {
        let queued = SessionView {
            queue_position: Some(3),
            queued_at: Some(iso(-0.5)),
            ..view_of("starting", "queued")
        };
        let root = show(page(Window::Open), mine(Some(queued), 1, Some(1)), true);
        assert_eq!(text(&root, "#ready-h"), "Getting your workspace ready");
        let lines: Vec<String> = all(&root, ".checklist li")
            .iter()
            .map(|l| l.text_content().unwrap())
            .collect();
        assert_eq!(
            lines,
            [
                "◌In line for a workspace · #3",
                "○Starting the workspace",
                "○Opening VS Code"
            ]
        );
        assert!(
            root.inner_html()
                .contains("this page opens VS Code by itself")
        );
        assert!(
            !root.inner_html().contains("Tell your proctor"),
            "not before 2 minutes"
        );

        let slow = SessionView {
            queued_at: Some(iso(-3.0)),
            ..view_of("starting", "starting")
        };
        let root = show(page(Window::Open), mine(Some(slow), 1, Some(1)), false);
        let first = text(&root, ".checklist li");
        assert!(
            first.starts_with("◌Starting the workspace · 3 min"),
            "{first}"
        );
        assert_eq!(
            all(&root, ".checklist li").len(),
            2,
            "no line once out of it"
        );
        assert!(
            root.inner_html()
                .contains("VS Code opens by itself in its own tab")
        );
        assert!(root.inner_html().contains("Tell your proctor"));
        nothing_about_files(&root);
    }

    #[wasm_bindgen_test]
    async fn a_running_workspace_can_be_opened_again() {
        forget();
        let running = SessionView {
            ends_at: Some(iso(40.0)),
            ..view_of("running", "ready")
        };
        let root = show(
            page(Window::Open),
            mine(Some(running.clone()), 1, Some(1)),
            false,
        );
        assert_eq!(
            text(&root, "#open-h"),
            "Your workspace is open in its own tab"
        );
        assert!(root.inner_html().contains("Ends at "));
        click(&root, "button", "Open VS Code");
        assert_eq!(went(), ["launch open"]);
        // The workspace's own tab says it's opening instead.
        let tab = show(page(Window::Open), mine(Some(running), 1, Some(1)), true);
        assert_eq!(text(&tab, ".checklist li.now"), "◌Opening VS Code");
    }

    #[wasm_bindgen_test]
    fn stopped_for_later_says_who_and_what_was_kept() {
        let paused = SessionView {
            message: Some("Fire alarm in CSE E119. We’ll finish in office hours.".into()),
            message_by: Some("Dana Reyes".into()),
            message_at: Some(iso(-2.0)),
            stopped_at: Some(iso(-2.0)),
            saved_ms: Some(31 * 60_000 + 20_000),
            ..view_of("paused", "stopped")
        };
        let mut p = page(Window::Open);
        p.assignment.mine = Some(pedagog_core::api::Mine {
            submission: 1,
            status: pedagog_core::api::RunState::Graded,
            shown: None,
            late: None,
            submissions: 2,
        });
        let root = show(p, mine(Some(paused), 1, Some(1)), false);
        assert_eq!(text(&root, ".badge"), "❚❚Stopped for later");
        assert!(text(&root, ".msg .who").starts_with("Dana Reyes · "));
        assert!(text(&root, ".msg").contains("Fire alarm"));
        let facts = text(&root, ".sa-main .facts");
        assert!(
            facts.contains("31 min, counted from when you continue"),
            "{facts}"
        );
        assert!(facts.contains("with your 2 submissions"), "{facts}");
        assert!(
            all(&root, ".startcard button").is_empty(),
            "no way in until staff continue"
        );
        assert!(!root.inner_html().contains("email"), "no emails promised");
        nothing_about_files(&root);
    }

    #[wasm_bindgen_test]
    fn no_message_is_shown_unless_staff_wrote_one() {
        let root = show(
            page(Window::Open),
            mine(Some(view_of("paused", "stopped")), 1, Some(1)),
            false,
        );
        assert!(all(&root, ".msg").is_empty());
    }

    #[wasm_bindgen_test]
    fn continue_gives_the_time_staff_granted() {
        forget();
        let resumable = SessionView {
            granted_ms: Some(31 * 60_000),
            message: Some("Go ahead whenever you’re settled.".into()),
            ..view_of("resumable", "stopped")
        };
        let root = show(page(Window::Open), mine(Some(resumable), 1, Some(1)), false);
        assert_eq!(text(&root, ".badge"), "▶You can continue");
        assert_eq!(text(&root, ".startcard .big"), "31 min");
        assert!(root.inner_html().contains("Go ahead whenever"));
        click(&root, "button", "Continue attempt 1");
        assert_eq!(went(), ["launch start"]);
    }

    #[wasm_bindgen_test]
    fn a_stopped_workspace_continues_on_a_running_clock() {
        let idle = SessionView {
            stop_reason: Some("idle".into()),
            ends_at: Some(iso(20.5)),
            ..view_of("stopped", "stopped")
        };
        let root = show(page(Window::Open), mine(Some(idle), 1, Some(1)), false);
        let said = text(&root, ".startcard .small");
        assert!(said.starts_with("Your workspace stopped after 10 minutes with no tab open. Your clock kept running: ends "), "{said}");
        assert_eq!(text(&root, ".startcard .big"), "20 min");
        assert!(!all(&root, ".startcard button").is_empty());
    }

    #[wasm_bindgen_test]
    fn the_end_says_why_and_offers_the_next_attempt() {
        let ended = SessionView {
            ended_how: Some("time".into()),
            ended_at: Some(iso(-1.0)),
            message: Some("See me after class.".into()),
            ..view_of("ended", "stopped")
        };
        let root = mount(move || {
            let rows = vec![
                crate::pages::assignment::tests::row(2, true),
                crate::pages::assignment::tests::row(1, false),
            ];
            view! {
                <SessionPage page=page(Window::Open) mine=mine(Some(ended), 1, Some(3)) rows=rows results=None
                    tracked=RwSignal::new(Tracked::default()) course="c".to_owned()
                    now=Signal::derive(crate::time::now_millis) launching=Signal::derive(|| false)
                    opening=Signal::derive(|| false) problem=RwSignal::new(None)
                    confirming=RwSignal::new(false) go=Callback::new(|_| {}) seb=false/>
            }
        });
        assert!(text(&root, "#ended-h").starts_with("Attempt 1 ended at "));
        assert_eq!(text(&root, "#ended-h + .badge"), "Time ran out");
        assert!(root.inner_html().contains("See me after class."));
        let list = text(&root, ".att");
        assert!(
            list.contains("Submission 2★Counts") && list.contains("Submission 1"),
            "{list}"
        );
        assert!(!list.contains("file"), "no file counts: {list}");
        assert!(
            all(&root, "button")
                .iter()
                .any(|b| b.text_content().unwrap() == "Start attempt 2 of 3")
        );
        nothing_about_files(&root);

        let last = show(
            page(Window::Open),
            mine(Some(view_of("ended", "stopped")), 1, Some(1)),
            false,
        );
        assert!(text(&last, "#ended-h").starts_with("Your attempt ended at "));
        assert!(last.inner_html().contains("You've used your one attempt."));
        assert!(all(&last, ".startcard").is_empty());
    }

    #[wasm_bindgen_test]
    fn a_closed_window_says_so() {
        let root = show(page(Window::Closed), mine(None, 0, Some(1)), false);
        assert_eq!(
            text(&root, ".sa-main .card p"),
            "It's closed: the deadline has passed."
        );
        assert!(all(&root, ".startcard").is_empty());
    }

    #[wasm_bindgen_test]
    fn a_lab_gets_its_own_words() {
        let lab = MySession {
            limit_minutes: None,
            starting: Some(StartingView {
                get_minutes: Some(90),
                limit_minutes: None,
                short: false,
            }),
            ..mine(None, 0, None)
        };
        let root = show(page(Window::Open), lab, false);
        assert_eq!(text(&root, "#about-h"), "About this assignment");
        assert!(text(&root, ".facts").contains("In VS Code in your browser"));
        assert!(text(&root, ".facts").contains("No limit"));
        assert!(!root.inner_html().contains("proctor"));
        assert!(text(&root, ".startcard .big").starts_with("Until "));
        assert!(
            all(&root, "button")
                .iter()
                .any(|b| b.text_content().unwrap() == "Start attempt 1")
        );
    }

    #[wasm_bindgen_test]
    fn with_workspaces_off_it_says_why_there_is_no_start() {
        let root = mount(|| {
            view! {
                <Unavailable page=page(Window::Open) rows=vec![crate::pages::assignment::tests::row(1, true)]
                    results=None tracked=RwSignal::new(Tracked::default()) course="c".to_owned()/>
            }
        });
        assert_eq!(
            text(&root, ".alert"),
            "iWorkspaces aren’t turned on for this instance of Pedagog yet, so this assignment can’t be started."
        );
        assert!(all(&root, "button").is_empty());
        assert!(text(&root, ".att").contains("Submission 1"));
        nothing_about_files(&root);
    }

    fn set_url(path: &str) {
        js_sys::Function::new_with_args("p", "history.replaceState(null, '', p)")
            .call1(&wasm_bindgen::JsValue::NULL, &path.into())
            .unwrap();
    }

    fn live(window: Window) -> web_sys::HtmlElement {
        mount(move || {
            let page = Signal::derive(move || Some(page(window)));
            let (results, _) = signal_local(Some(Ok(None)));
            let (history, _) = signal_local(Some(Ok(Vec::new())));
            view! {
                <leptos_router::components::Router>
                    <Workspace page=page course="c".to_owned() slug="lab".to_owned()
                        results=results history=history tracked=RwSignal::new(Tracked::default())/>
                </leptos_router::components::Router>
            }
        })
    }

    const MINE: &str = "GET /api/courses/c/assignments/lab/sessions/mine";

    fn json<T: serde::Serialize>(v: &T) -> String {
        serde_json::to_string(v).unwrap()
    }

    #[wasm_bindgen_test]
    async fn start_opens_a_tab_of_its_own() {
        forget();
        set_url("/courses/c/assignments/lab");
        let api = FakeApi::new(&[(MINE, 200, &json(&mine(None, 0, Some(1))))]);
        let root = live(Window::Open);
        until("the start card", || {
            !all(&root, ".startcard button").is_empty()
        })
        .await;
        TABS_OPEN.with(|t| t.set(true));
        click(&root, "button", "Start attempt 1 of 1");
        assert_eq!(went(), ["tab /courses/c/assignments/lab?launch=start"]);
        settle(50).await;
        assert!(
            api.calls("/courses/c/assignments/lab/sessions")
                .iter()
                .all(|c| c.starts_with("GET")),
            "this tab doesn't start it: {:?}",
            api.calls("")
        );
    }

    /// In Safe Exam Browser, or when the browser won't open a tab, this tab
    /// starts it, gets it ready and becomes VS Code.
    #[wasm_bindgen_test]
    async fn without_a_new_tab_this_one_starts_and_becomes_vs_code() {
        forget();
        set_url("/courses/c/assignments/lab");
        let queued = SessionView {
            queue_position: Some(1),
            queued_at: Some(iso(0.0)),
            ..view_of("starting", "queued")
        };
        let ready = view_of("running", "ready");
        let link = SessionLink {
            url: "https://lab-a1b2.ws.localhost/?pedagog_link=t0k3n".into(),
            expires_at: iso(1.0),
        };
        let api = FakeApi::new(&[
            (MINE, 200, &json(&mine(None, 0, Some(1)))),
            (MINE, 200, &json(&mine(Some(queued.clone()), 1, Some(1)))),
            (MINE, 200, &json(&mine(Some(ready), 1, Some(1)))),
            (
                "POST /api/courses/c/assignments/lab/sessions",
                201,
                &json(&queued),
            ),
            ("POST /api/courses/c/sessions/9/open", 200, &json(&link)),
        ]);
        let root = live(Window::Open);
        until("the start card", || {
            !all(&root, ".startcard button").is_empty()
        })
        .await;
        TABS_OPEN.with(|t| t.set(false));
        click(&root, "button", "Start attempt 1 of 1");
        until("getting ready", || {
            text(&root, "#ready-h") == "Getting your workspace ready"
        })
        .await;
        assert_eq!(
            web_sys::window().unwrap().location().search().unwrap(),
            "?launch=open",
            "a reload opens, never starts again"
        );
        // Ready: the next refetch (the stream's event, here a poll) opens it.
        crate::cache::invalidate("/courses/c/assignments/lab/sessions/mine");
        until("VS Code", || went().iter().any(|w| w.starts_with("go "))).await;
        assert_eq!(
            went(),
            ["go https://lab-a1b2.ws.localhost/?pedagog_link=t0k3n"]
        );
        let starts = api.calls("/courses/c/assignments/lab/sessions");
        assert_eq!(
            starts.iter().filter(|c| c.starts_with("POST")).count(),
            1,
            "started once: {starts:?}"
        );
        assert_eq!(
            api.calls("/courses/c/sessions/9/open").len(),
            1,
            "one link, asked for when ready"
        );
        TABS_OPEN.with(|t| t.set(true));
        set_url("/courses/c/assignments/lab");
    }

    #[wasm_bindgen_test]
    async fn a_refused_start_says_why_and_stays_an_ordinary_page() {
        forget();
        set_url("/courses/c/assignments/lab?launch=start");
        let _api = FakeApi::new(&[
            (MINE, 200, &json(&mine(None, 0, Some(1)))),
            (
                "POST /api/courses/c/assignments/lab/sessions",
                409,
                r#"{"error": "you can't start lab: it's closed: the deadline has passed"}"#,
            ),
        ]);
        let root = live(Window::Open);
        until("the refusal", || {
            root.inner_html().contains("you can't start lab")
        })
        .await;
        until("an ordinary page", || {
            web_sys::window()
                .unwrap()
                .location()
                .search()
                .unwrap()
                .is_empty()
        })
        .await;
        assert!(went().is_empty());
    }
}
