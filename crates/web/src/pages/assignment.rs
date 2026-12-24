//! An assignment, for a student: its dates; the results of the submission
//! that counts (or one picked from the history), live while it grades; the
//! history; and submitting, with a check before sending, upload progress
//! and the receipt.

use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::{use_params_map, use_query_map};
use pedagog_core::api::{
    Attempts, MyResults, RunState, StudentAssignmentPage, SubmissionRow, SubmitReply, SubmitRules,
    Window,
};
use pedagog_core::view::ScoresNote;

use crate::api::Problem;
use crate::cache::{Kind, invalidate, use_cached};
use crate::components::dropzone::{Dropzone, Takes};
use crate::components::icons::Icon;
use crate::components::results::{Results, RunNotes, with_deadline};
use crate::components::steps::{Progress, progress};
use crate::components::{Badge, Failed, Loading, Said, When, moments};
use crate::describe::{history_badge, size, window_badge};
use crate::events::Live;
use crate::shell::Shell;
use crate::upload::{Picked, check};

/// Where the shown submission's run is, from the stream.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Tracked {
    submission: i64,
    status: Option<RunState>,
    position: Option<i64>,
    /// The furthest back in line it's been.
    furthest: Option<i64>,
}

impl Tracked {
    fn apply(&mut self, live: &Live) {
        match *live {
            Live::Position {
                submission,
                queue_position,
            } if submission == self.submission => {
                self.position = Some(queue_position);
                self.furthest = Some(
                    self.furthest
                        .map_or(queue_position, |f| f.max(queue_position)),
                );
            }
            Live::Run {
                submission, status, ..
            } if submission == self.submission => {
                self.status = Some(status);
                if status != RunState::Queued {
                    self.position = None;
                }
            }
            _ => {}
        }
    }
}

/// Staff get the overview; students their page.
#[component]
pub fn Assignment() -> impl IntoView {
    let params = use_params_map();
    let session = crate::session::use_session();
    let course = Signal::derive(move || params.with(|p| p.get("course").unwrap_or_default()));
    let slug = Signal::derive(move || params.with(|p| p.get("assignment").unwrap_or_default()));
    move || {
        if crate::staff::is_staff(&session, &course.get()) {
            view! { <crate::staff::overview::Overview course=course slug=slug/> }.into_any()
        } else {
            view! { <StudentAssignment/> }.into_any()
        }
    }
}

#[component]
fn StudentAssignment() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let course = Signal::derive(move || params.with(|p| p.get("course").unwrap_or_default()));
    let slug = Signal::derive(move || params.with(|p| p.get("assignment").unwrap_or_default()));
    let picked = Signal::derive(move || {
        query.with(|q| q.get("submission").and_then(|s| s.parse::<i64>().ok()))
    });
    let base = move || format!("/courses/{}/assignments/{}", course.get(), slug.get());

    let page = use_cached(base, Kind::Revalidate, |path| async move {
        crate::api::get::<StudentAssignmentPage>(&path).await
    });
    let results = use_cached(
        move || match picked.get() {
            Some(id) => format!("{}/my-results?submission={id}", base()),
            None => format!("{}/my-results", base()),
        },
        Kind::Revalidate,
        |path| async move {
            // No submissions yet: nothing to show, not a failure.
            match crate::api::get::<MyResults>(&path).await {
                Ok(r) => Ok(Some(r)),
                Err(p) if p.status == 404 => Ok(None),
                Err(p) => Err(p),
            }
        },
    );
    let history = use_cached(
        move || format!("{}/submissions", base()),
        Kind::Revalidate,
        |path| async move { crate::api::get::<Vec<SubmissionRow>>(&path).await },
    );
    let receipt = RwSignal::new(None::<SubmitReply>);
    let tracked = RwSignal::new(Tracked::default());
    let refresh = move || invalidate(&base());

    // Follow the shown submission; refetch when its run finishes.
    Effect::new(move || {
        if let Some(Ok(Some(r))) = results.get() {
            tracked.update(|t| {
                if t.submission != r.submission {
                    *t = Tracked {
                        submission: r.submission,
                        furthest: r.queue_position,
                        ..Default::default()
                    };
                }
                t.position = r.queue_position.or(t.position);
                t.status = Some(r.status);
            });
        }
    });
    Effect::new(move || {
        let (c, a) = (course.get(), slug.get());
        crate::events::watch(
            c,
            a,
            move |live| {
                // Staff changed their submissions, or results were released.
                if live.about_students() {
                    refresh();
                    return;
                }
                let before = tracked.get_untracked().status;
                tracked.update(|t| t.apply(&live));
                let now = tracked.get_untracked().status;
                if now != before && matches!(now, Some(RunState::Graded | RunState::Error)) {
                    refresh();
                }
            },
            refresh,
        );
    });

    // A workspace assignment's own page (and whether sessions are on), kept
    // apart so the page's refetches don't start it over.
    let workspace = Memo::new(move |_| {
        page.with(|p| match p {
            Some(Ok(p)) => Some((p.workspace, p.sessions)),
            _ => None,
        })
    });
    // The latest page that loaded: a failed refetch keeps it.
    let last_page =
        Memo::new(
            move |prev: Option<&Option<StudentAssignmentPage>>| match page.get() {
                Some(Ok(p)) => Some(p),
                _ => prev.cloned().flatten(),
            },
        );
    let title = move || match page.get() {
        Some(Ok(p)) => p.assignment.name,
        _ => slug.get(),
    };
    view! {
        <Shell course=course>
            <nav class="crumbs" aria-label="Breadcrumb">
                <A href=move || format!("/courses/{}", course.get())>"Assignments"</A>
                <span aria-hidden="true">"/"</span>
                <span aria-current="page">{title}</span>
            </nav>
            {move || match workspace.get() {
                Some((true, true)) => {
                    view! {
                        <crate::pages::workspace::Workspace page=last_page.into() course=course.get_untracked()
                            slug=slug.get_untracked() results=results history=history tracked=tracked/>
                    }
                    .into_any()
                }
                Some((true, false)) => (move || {
                    let Some(Ok(p)) = page.get() else { return ().into_any() };
                    let rows = match history.get() {
                        Some(Ok(rows)) => rows,
                        _ => Vec::new(),
                    };
                    let shown = match results.get() {
                        Some(Ok(r)) => r,
                        _ => None,
                    };
                    view! {
                        <Header page=p.clone()/>
                        <crate::pages::workspace::Unavailable page=p rows=rows results=shown
                            tracked=tracked course=course.get_untracked()/>
                    }
                    .into_any()
                })
                .into_any(),
                _ => ().into_any(),
            }}
            <Show when=move || workspace.get().is_none_or(|(w, _)| !w)>
            {move || match page.get() {
                None => view! { <Loading/> }.into_any(),
                Some(Err(p)) => view! { <Failed problem=p/> }.into_any(),
                Some(Ok(p)) => view! { <Header page=p/> }.into_any(),
            }}
            <div style="display: flex; flex-wrap: wrap; gap: 24px; align-items: flex-start">
                <div class="stack g-5" style="flex: 999 1 520px; min-width: 0">
                    {move || {
                        let deadline = match page.get() {
                            Some(Ok(p)) => p.assignment.dates.late_due.or(p.assignment.dates.due),
                            _ => None,
                        };
                        match results.get() {
                            None => view! { <Loading/> }.into_any(),
                            Some(Err(p)) => view! { <Failed problem=p/> }.into_any(),
                            Some(Ok(None)) => ().into_any(),
                            Some(Ok(Some(r))) => view! { <Outcome mine=r tracked=tracked deadline=deadline course=course.get_untracked()/> }.into_any(),
                        }
                    }}
                    <History history=history course=course slug=slug picked=picked
                        note=Signal::derive(move || match page.get() {
                            Some(Ok(p)) => p.scores_note,
                            _ => None,
                        })
                        deadline=Signal::derive(move || match page.get() {
                            Some(Ok(p)) => p.assignment.dates.late_due.or(p.assignment.dates.due)
                                .as_deref()
                                .and_then(crate::time::moment)
                                .map(|m| m.text),
                            _ => None,
                        })/>
                </div>
                {move || match page.get() {
                    Some(Ok(p)) => view! { <Submit page=p receipt=receipt base=Signal::derive(base) refresh=refresh/> }.into_any(),
                    _ => ().into_any(),
                }}
            </div>
            </Show>
        </Shell>
    }
}

#[component]
fn Header(page: StudentAssignmentPage) -> impl IntoView {
    let a = page.assignment;
    let m = moments(&a.dates);
    let now = crate::time::now_millis();
    let due_rel = m.due.as_ref().map(|d| crate::time::relative(d.ms, now));
    view! {
        <header class="stack g-3" style="margin-bottom: 24px">
            <div class="row g-3"><h1 class="title">{a.name}</h1><Badge words=window_badge(a.window, &m)/></div>
            <dl style="display: flex; flex-wrap: wrap; gap: 8px 32px; font-size: 13.5px">
                {a.dates.open.clone().filter(|o| o != "always").map(|o| view! {
                    <div class="stack">
                        <dt class="eyebrow">{if a.window == Window::Upcoming { "Opens" } else { "Opened" }}</dt>
                        <dd style="margin: 0"><When rfc3339=o/></dd>
                    </div>
                })}
                {a.dates.due.clone().map(|d| view! {
                    <div class="stack">
                        <dt class="eyebrow">"Due"</dt>
                        <dd style="margin: 0" class="strong"><When rfc3339=d/>" "<span style="color: var(--accent-text)">{due_rel.map(|r| format!("· {r}"))}</span></dd>
                    </div>
                })}
                {a.dates.late_due.clone().map(|l| view! {
                    <div class="stack">
                        <dt class="eyebrow">"Late until"</dt>
                        {if l == "always" {
                            view! { <dd style="margin: 0">"Any time: late work is always accepted"</dd> }.into_any()
                        } else {
                            view! { <dd style="margin: 0"><When rfc3339=l/>" "<span class="faint">"· then submissions are refused"</span></dd> }.into_any()
                        }}
                    </div>
                })}
                {(a.dates.due.is_none() && a.window == Window::Open).then(|| view! {
                    <div class="stack"><dt class="eyebrow">"Due"</dt><dd style="margin: 0">"No deadline"</dd></div>
                })}
            </dl>
        </header>
    }
}

/// The shown submission: grading (live), couldn't be graded, or results.
#[component]
pub(crate) fn Outcome(
    mine: MyResults,
    tracked: RwSignal<Tracked>,
    deadline: Option<String>,
    course: String,
    /// A link to download its files (none on a workspace's pages).
    #[prop(default = true)]
    downloads: bool,
) -> impl IntoView {
    let at = crate::time::clock(&mine.counted_at);
    let counts = mine.counts;
    let grading_note = grading_note(&at, counts, mine.counts_hidden);
    move || {
        let t = tracked.get();
        // Until the stream follows this submission, what my-results said.
        let (status, position, furthest) = if t.submission == mine.submission {
            (t.status.unwrap_or(mine.status), t.position, t.furthest)
        } else {
            (mine.status, mine.queue_position, mine.queue_position)
        };
        match status {
            RunState::Queued | RunState::Grading => view! {
                <section class="card card-pad stack g-4" aria-labelledby="res-h" aria-live="polite">
                    <div class="row between">
                        <h2 class="h2" id="res-h">"Grading your submission"</h2>
                        <span class="badge b-info"><span class="live-dot" aria-hidden="true"></span>"Grading"</span>
                    </div>
                    <Progress steps=progress(status, position, furthest, &at)/>
                    <p class="small muted">{grading_note.clone()}</p>
                </section>
            }
            .into_any(),
            RunState::Error => view! {
                <section class="card card-pad stack g-3" aria-labelledby="res-err-h">
                    <div class="row between">
                        <h2 class="h2" id="res-err-h">{format!("Your submission from {at}")}</h2>
                        <span class="badge b-fail"><span class="gl" aria-hidden="true">"✕"</span>"Couldn’t be graded"</span>
                    </div>
                    <p style="font-size: 16px; font-weight: 500">{capitalized(mine.why.as_deref().unwrap_or("it couldn’t be graded"))}"."</p>
                    {mine.detail.clone().map(|d| view! { <pre class="code" style="color: var(--fail)">{d}</pre> })}
                    <RunNotes notes=mine.notes.clone() heading=NOTES_HEADING/>
                    <p class="muted">{capitalized(mine.next.as_deref().unwrap_or_default())}"."</p>
                    {counts.then(|| view! { <p class="small faint">"This is the submission that counts until you submit again."</p> })}
                </section>
            }
            .into_any(),
            RunState::Graded => match mine.results.clone() {
                // Graded, but the stream got here before the results.
                None => view! { <Loading rows=2/> }.into_any(),
                Some(view) => view! {
                    <section class="stack g-4" aria-labelledby="res-h2">
                        <div class="row between">
                            <h2 class="h2" id="res-h2">"Your results"</h2>
                            <span class="small muted">"from your submission at "<When rfc3339=mine.counted_at.clone()/>
                                {counts.then(|| view! { <span class="badge b-accent" style="margin-left: 6px"><span class="gl" aria-hidden="true">"★"</span>"Counts"</span> })}
                                {downloads.then(|| view! { <DownloadLink href=download_url(&course, mine.submission) label="Download the files of this submission".into() text="Download"/> })}
                            </span>
                        </div>
                        <RunNotes notes=mine.notes.clone() heading=NOTES_HEADING/>
                        <Results view=view deadline=deadline.as_deref().and_then(crate::time::moment).map(|m| m.text)/>
                    </section>
                }
                .into_any(),
            },
        }
    }
}

const NOTES_HEADING: &str = "Noted by the tests";

/// Under a submission being graded: whether it's the one that counts, unless
/// that isn't said (their highest-scoring one counts, and scores are hidden).
fn grading_note(at: &str, counts: bool, counts_hidden: bool) -> String {
    let which = if counts_hidden {
        "Your highest-scoring submission counts.".to_owned()
    } else if counts {
        format!("Your submission from {at} is the one that counts.")
    } else {
        format!("Your submission from {at} is not the one that counts.")
    };
    format!("Your results appear here when grading finishes; no need to reload. {which}")
}

/// "2 of 3 attempts left", while some are (nothing when unlimited).
fn attempts_left(attempts: Option<Attempts>) -> Option<String> {
    attempts.filter(|a| a.left() > 0).map(Attempts::said)
}

/// Why the submit control is off when the window is open but every attempt
/// is used ("You've used all 3 of your attempts.").
fn used_up(attempts: Option<Attempts>, window: Window) -> Option<String> {
    if !matches!(window, Window::Open | Window::OpenLate) {
        return None;
    }
    attempts
        .and_then(Attempts::used_up)
        .map(|why| format!("{}.", capitalized(&why)))
}

/// Which submission counts, beside the submission rules.
fn which_counts(highest: bool) -> &'static str {
    if highest {
        "Your highest-scoring submission counts; earlier ones stay in your history."
    } else {
        "Submitting again replaces which one counts; earlier ones stay in your history."
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// The rows shown at once (the latest, and the one that counts or is the
/// best you can see, if older), and the rest, latest first.
fn split_history(rows: Vec<SubmissionRow>) -> (Vec<SubmissionRow>, Vec<SubmissionRow>) {
    let mut shown = Vec::new();
    let mut rest = Vec::new();
    for (i, r) in rows.into_iter().enumerate() {
        if i == 0 || r.counts || r.best_you_can_see {
            shown.push(r);
        } else {
            rest.push(r);
        }
    }
    (shown, rest)
}

/// Where a submission's files download from (owner and staff).
fn download_url(course: &str, submission: i64) -> String {
    crate::api::url(&format!(
        "/courses/{course}/submissions/{submission}/download"
    ))
}

#[component]
fn History(
    history: ReadSignal<Option<Result<Vec<SubmissionRow>, Problem>>, LocalStorage>,
    course: Signal<String>,
    slug: Signal<String>,
    picked: Signal<Option<i64>>,
    /// What the list says about the tests behind its scores.
    note: Signal<Option<ScoresNote>>,
    /// When the deadline is, in words, for "the deadline" in the note.
    deadline: Signal<Option<String>>,
) -> impl IntoView {
    let row = move |h: SubmissionRow| view! { <HistoryRow h=h course=course.get_untracked() slug=slug.get_untracked() picked=picked.get_untracked()/> };
    move || match history.get() {
        Some(Ok(rows)) if !rows.is_empty() => {
            let starred = rows.iter().any(|r| r.best_you_can_see);
            let note = note.get().unwrap_or_default();
            let (shown, rest) = split_history(rows);
            let more = rest.len();
            view! {
                <section class="stack g-3" aria-labelledby="hist-h">
                    <h2 class="h2" id="hist-h">"Your submissions"</h2>
                    <div class="card" style="overflow: hidden">
                        <ul style="list-style: none; padding: 0; margin: 0">{shown.into_iter().map(row).collect_view()}</ul>
                        {(more > 0).then(|| view! {
                            <details class="history-more">
                                <summary class="row g-2 small" style="cursor: pointer; padding: 10px 20px">
                                    <svg class="i i-sm chev" viewBox="0 0 24 24" aria-hidden="true"><path d="m9 6 6 6-6 6"/></svg>
                                    {format!("{more} earlier submission{}", if more == 1 { "" } else { "s" })}
                                </summary>
                                <ul style="list-style: none; padding: 0; margin: 0">{rest.into_iter().map(row).collect_view()}</ul>
                            </details>
                        })}
                        {note.kinds().map(|k| view! {
                            <p class="hidden-note kinds-note" style="margin: 0">
                                <Icon name="eyeoff"/>
                                <span>{k}</span>
                            </p>
                        })}
                        {note.hidden_lines().into_iter().map(|line| view! {
                            <p class="hidden-note hidden-tests-note" style="margin: 0">
                                <Icon name="lock"/>
                                <span>{with_deadline(line, deadline.get())}</span>
                            </p>
                        }).collect_view()}
                        {starred.then(|| view! {
                            <p class="hidden-note best-note" style="margin: 0">
                                <Icon name="info"/>
                                <span>{BEST_NOTE}</span>
                            </p>
                        })}
                    </div>
                </section>
            }
            .into_any()
        }
        _ => ().into_any(),
    }
}

/// Under the list while one is marked best you can see.
const BEST_NOTE: &str =
    "Hidden tests count too, so the submission that counts may not be the one marked ★.";

/// Under a submission in your list: what staff did with it, else its files.
fn submission_note(h: &SubmissionRow) -> String {
    let mut said = vec![];
    if let Some(by) = &h.submitted_by {
        said.push(format!("Submitted by {by} on your behalf"));
    }
    if let Some(by) = &h.retimed_by {
        said.push(format!("Counted time changed by {by}"));
    }
    if let (true, Some(by)) = (h.counts, &h.activated_by) {
        said.push(format!("Staff chose this submission to count ({by})"));
    }
    if said.is_empty() {
        return format!(
            "{} file{} · {}",
            h.files,
            if h.files == 1 { "" } else { "s" },
            size(h.size_bytes)
        );
    }
    said.join(" · ")
}

#[component]
fn HistoryRow(
    h: SubmissionRow,
    course: String,
    slug: String,
    picked: Option<i64>,
) -> impl IntoView {
    let href = format!("/courses/{course}/assignments/{slug}?submission={}", h.id);
    let current = (picked == Some(h.id)).then_some("true");
    let when = crate::time::moment(&h.counted_at)
        .map(|m| m.text)
        .unwrap_or_default();
    let note = submission_note(&h);
    let (late_class, late) = match &h.late {
        Some(l) => ("b-warn", format!("Late by {l}")),
        None => ("b-outline", "On time".to_owned()),
    };
    let label = format!("Download your submission from {when}");
    view! {
        <li class="row" style="border-bottom: 1px solid var(--border); padding-right: 12px">
            <A href=href attr:aria-current=current attr:style="flex: 1; display: flex; flex-wrap: wrap; gap: 6px 20px; align-items: center; padding: 12px 8px 12px 20px; text-decoration: none; color: var(--text); min-width: 0">
                <span class="stack g-1" style="flex: 1 1 240px; min-width: 0">
                    <span class="row g-2"><span class="strong">{when}</span><span class=format!("badge {late_class}")>{late}</span></span>
                    <span class="small muted">{note}</span>
                </span>
                <span class="row g-2">
                    <Badge words=history_badge(h.status, h.shown)/>
                    {h.counts.then(|| view! { <span class="badge b-accent"><span class="gl" aria-hidden="true">"★"</span>"Counts"</span> })}
                    {h.best_you_can_see.then(|| view! { <span class="badge b-outline best"><span class="gl" aria-hidden="true">"★"</span>"Best you can see"</span> })}
                </span>
            </A>
            <DownloadLink href=download_url(&course, h.id) label=label/>
        </li>
    }
}

#[component]
fn DownloadLink(
    href: String,
    label: String,
    #[prop(optional)] text: Option<&'static str>,
) -> impl IntoView {
    view! {
        <a class="btn btn-ghost btn-sm" href=href download="" aria-label=label.clone() title=label>
            <svg class="i i-sm" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 4v12M7 11l5 5 5-5M4 20h16"/></svg>
            {text}
        </a>
    }
}

/// The submit column: pick, check, send, receipt.
#[component]
fn Submit(
    page: StudentAssignmentPage,
    receipt: RwSignal<Option<SubmitReply>>,
    base: Signal<String>,
    refresh: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let files = RwSignal::new_local(Vec::<Picked>::new());
    let sending = RwSignal::new(None::<f64>);
    let refused = RwSignal::new(None::<String>);
    let rules = page.rules.clone().unwrap_or_default();
    let accepting = page.assignment.accepting;
    let closed_why = page.assignment.status.clone();
    let window = page.assignment.window;
    let due = moments(&page.assignment.dates).due;
    let checked = {
        let rules = rules.clone();
        Memo::new(move |_| {
            let list: Vec<(String, u64)> =
                files.with(|f| f.iter().map(|p| (p.path.clone(), p.size)).collect());
            check(&list, &rules)
        })
    };
    let add = move |more: Vec<Picked>| {
        refused.set(None);
        files.update(|f| {
            for p in more {
                f.retain(|x| x.path != p.path);
                f.push(p);
            }
        });
    };
    let send = move || {
        let list = files.get_untracked();
        if list.is_empty() || !checked.get_untracked().ok() {
            return;
        }
        refused.set(None);
        sending.set(Some(0.0));
        let path = format!("{}/submissions", base.get_untracked());
        leptos::task::spawn_local(async move {
            match crate::upload::send::<SubmitReply>(&path, &list, move |p| sending.set(Some(p)))
                .await
            {
                Ok(r) => {
                    receipt.set(Some(r));
                    files.set(Vec::new());
                    refresh();
                }
                Err(p) => refused.set(Some(p.message)),
            }
            sending.set(None);
        });
    };
    // Once there's a submission, a small card until asked for the drop zone.
    let submitted = page.assignment.mine.is_some();
    let expanded = RwSignal::new(!submitted);
    let compact =
        move || !expanded.get() && files.with(Vec::is_empty) && receipt.with(Option::is_none);
    let title = move || {
        if receipt.with(Option::is_some) {
            "Receipt"
        } else if submitted {
            "Submit again"
        } else {
            "Submit"
        }
    };
    let rules_line = format!("{} {}", rules_sentence(&rules), which_counts(page.highest));
    let attempts = page.assignment.attempts;
    let used_up = used_up(attempts, window);
    let left = attempts_left(attempts);
    let on_files = Callback::new(add);
    view! {
        <aside class="card submit-col" style="flex: 1 1 340px; max-width: 100%" aria-labelledby="sub-h">
            <div class="card-head"><h2 class="h2" id="sub-h">{title}</h2></div>
            <div class="card-pad stack g-4">
                {move || if let Some(r) = receipt.get() {
                    view! { <Receipt reply=r again=move || { receipt.set(None); expanded.set(true); }/> }.into_any()
                } else if let Some(why) = used_up.clone() {
                    view! {
                        <div class="stack g-3">
                            <p class="strong attempts-left">"No attempts left"</p>
                            <p class="small muted">{why}</p>
                            <button class="btn btn-block" type="button" disabled=true>"Choose files to submit"</button>
                        </div>
                    }
                    .into_any()
                } else if !accepting {
                    let why = if window == Window::Upcoming || window == Window::NoDates || window == Window::Closed {
                        format!("Submissions aren’t open: {closed_why}.")
                    } else {
                        "This assignment isn’t ready for submissions yet.".to_owned()
                    };
                    view! { <p class="muted">{why}</p> }.into_any()
                } else if compact() {
                    view! {
                        <div class="stack g-3">
                            {left.clone().map(|l| view! { <p class="small strong attempts-left">{l}</p> })}
                            <p class="small muted">{rules_line.clone()}</p>
                            <button class="btn btn-block" type="button" on:click=move |_| expanded.set(true)>
                                <svg class="i" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 16V4M7 9l5-5 5 5M4 20h16"/></svg>
                                "Choose files to submit"
                            </button>
                        </div>
                    }
                    .into_any()
                } else if files.with(Vec::is_empty) {
                    view! {
                        <div class="stack g-3">
                            <Dropzone title="Drop your files or folder here" hint="or one .zip / .tar.gz archive"
                                takes=Takes::FilesOrFolder on_files=on_files/>
                            {left.clone().map(|l| view! { <p class="small strong attempts-left">{l}</p> })}
                            <p class="small muted">{rules_line.clone()}</p>
                        </div>
                    }
                    .into_any()
                } else {
                    view! { <Chosen files=files checked=checked sending=sending refused=refused send=send max=rules.max_bytes due=due.clone()/> }.into_any()
                }}
            </div>
        </aside>
    }
}

/// "Must include linked_list.py. Up to 10.0 MB."
fn rules_sentence(r: &SubmitRules) -> String {
    let mut parts = Vec::new();
    if !r.required.is_empty() {
        parts.push(format!("Must include {}.", r.required.join(", ")));
    }
    if let Some(max) = r.max_bytes {
        parts.push(format!("Up to {}.", size(max)));
    }
    parts.join(" ")
}

#[component]
fn Chosen(
    files: RwSignal<Vec<Picked>, LocalStorage>,
    checked: Memo<crate::upload::Check>,
    sending: RwSignal<Option<f64>>,
    refused: RwSignal<Option<String>>,
    send: impl Fn() + Copy + Send + Sync + 'static,
    max: Option<u64>,
    due: Option<crate::time::Moment>,
) -> impl IntoView {
    let summary = move || {
        let c = checked.get();
        let n = files.with(Vec::len);
        let of = max.map(|m| format!(" of {}", size(m))).unwrap_or_default();
        format!(
            "{n} file{} · {}{of}",
            if n == 1 { "" } else { "s" },
            size(c.total)
        )
    };
    let timing = due.map(|d| {
        let now = crate::time::now_millis();
        if d.ms >= now {
            format!("On time: due {}.", crate::time::relative(d.ms, now))
        } else {
            "Late: the due date has passed.".to_owned()
        }
    });
    view! {
        <div class="stack g-3">
            <ul class="filelist" aria-label="Files to submit">
                {move || files.get().into_iter().map(|f| {
                    let path = f.path.clone();
                    let label = format!("Remove {}", f.path);
                    view! {
                        <li>
                            <span class="fn">{f.path.clone()}</span>
                            <span class="row g-2">
                                <span class="small faint num">{size(f.size)}</span>
                                <button class="btn btn-ghost btn-sm" type="button" aria-label=label
                                    disabled=move || sending.get().is_some()
                                    on:click=move |_| files.update(|l| l.retain(|x| x.path != path))>"✕"</button>
                            </span>
                        </li>
                    }
                }).collect_view()}
            </ul>
            <div class="row between small">
                <span class="muted">{summary}</span>
                <button class="btn-link" type="button" disabled=move || sending.get().is_some() on:click=move |_| { files.set(Vec::new()); refused.set(None); }>"Clear"</button>
            </div>
            {move || {
                let c = checked.get();
                let mut problems = Vec::new();
                if !c.missing.is_empty() {
                    problems.push(format!("missing required files: {}", c.missing.join(", ")));
                }
                if c.over_limit {
                    problems.push(format!("larger than the limit ({})", max.map(size).unwrap_or_default()));
                }
                if let Some(r) = refused.get() {
                    problems.push(r);
                }
                (!problems.is_empty()).then(|| view! {
                    <div class="alert alert-fail" role="alert"><span class="ic" aria-hidden="true">"✕"</span><div class="body">
                        {problems.into_iter().map(|p| view! { <Said text=p/> }).collect_view()}
                    </div></div>
                })
            }}
            {move || match sending.get() {
                Some(share) => view! {
                    <div class="stack g-2" role="status" aria-live="polite">
                        <div class="row between small"><span class="muted">"Uploading"</span><span class="num">{format!("{:.0}%", share * 100.0)}</span></div>
                        <div class="meter" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow=format!("{:.0}", share * 100.0) aria-label="Upload progress">
                            <span style=format!("width: {:.0}%", share * 100.0)></span>
                        </div>
                    </div>
                }
                .into_any(),
                None => view! {
                    <button class="btn btn-primary btn-lg btn-block" type="button"
                        disabled=move || !checked.get().ok()
                        on:click=move |_| send()>
                        {move || { let n = files.with(Vec::len); format!("Submit {n} file{}", if n == 1 { "" } else { "s" }) }}
                    </button>
                }
                .into_any(),
            }}
            {timing.map(|t| view! { <p class="xs faint">{t}</p> })}
        </div>
    }
}

#[component]
fn Receipt(reply: SubmitReply, again: impl Fn() + 'static) -> impl IntoView {
    let r = reply.submitted.receipt;
    let at = crate::time::clock(&reply.counted_at);
    let on_time = match &reply.late {
        Some(l) => format!("late by {l}"),
        None => "on time".to_owned(),
    };
    let queued = match reply.submitted.queue_position {
        Some(p) => format!("Queued for grading (#{p} in line)."),
        None => "Queued for grading.".to_owned(),
    };
    let mut notes = Vec::new();
    if let Some(a) = &r.unpacked {
        notes.push(format!("Archive {a} unpacked"));
    }
    if let Some(s) = &r.stripped {
        notes.push(format!("wrapping folder {s}/ removed"));
    }
    notes.push(size(r.size_bytes));
    let list = |items: Vec<String>, ignored: bool| {
        view! {
            <ul class="filelist">
                {items.into_iter().map(|f| view! { <li class=ignored.then_some("is-ignored")><span class="fn">{f}</span></li> }).collect_view()}
            </ul>
        }
    };
    view! {
        <div class="stack g-4" role="status">
            <div class="alert alert-pass"><span class="ic" aria-hidden="true">"✓"</span><div class="body">
                <span class="strong">{format!("Submitted at {at} · {on_time}")}</span>
                <span class="small muted">{queued}</span>
            </div></div>
            <div class="stack g-2"><span class="eyebrow">{format!("Kept ({})", r.files.len())}</span>{list(r.files, false)}</div>
            {(!r.ignored.is_empty()).then(|| view! {
                <div class="stack g-2"><span class="eyebrow">{format!("Ignored by the assignment’s rules ({})", r.ignored.len())}</span>{list(r.ignored.clone(), true)}</div>
            })}
            {(r.junk > 0).then(|| view! { <p class="small muted">{format!("Dropped {} file{} of clutter (.DS_Store, __MACOSX/ and the like).", r.junk, if r.junk == 1 { "" } else { "s" })}</p> })}
            <p class="small muted">{notes.join(" · ")}</p>
            {reply.attempts.map(|a| view! { <p class="small strong attempts-left">{a.said()}</p> })}
            <button class="btn btn-block" type="button" disabled=reply.attempts.is_some_and(|a| a.left() == 0)
                on:click=move |_| again()>"Submit again"</button>
        </div>
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn attempts_left_and_used_up_by_state() {
        let a = |used| Some(Attempts { used, limit: 3 });
        assert_eq!(attempts_left(None), None, "unlimited: nothing");
        assert_eq!(attempts_left(a(1)).as_deref(), Some("2 of 3 attempts left"));
        assert_eq!(attempts_left(a(3)), None);
        assert_eq!(used_up(a(2), Window::Open), None);
        assert_eq!(
            used_up(a(3), Window::OpenLate).as_deref(),
            Some("You've used all 3 of your attempts.")
        );
        assert_eq!(used_up(a(3), Window::Closed), None, "the window says why");
        assert_eq!(used_up(None, Window::Open), None);
    }

    #[test]
    fn which_counts_is_said_by_the_rule_unless_it_is_hidden() {
        assert!(which_counts(false).starts_with("Submitting again replaces"));
        assert!(which_counts(true).starts_with("Your highest-scoring submission counts"));
        assert!(
            grading_note("3:05 PM", true, false).ends_with("from 3:05 PM is the one that counts.")
        );
        assert!(grading_note("3:05 PM", false, false).ends_with("is not the one that counts."));
        let hidden = grading_note("3:05 PM", false, true);
        assert!(
            hidden.ends_with("Your highest-scoring submission counts.") && !hidden.contains("3:05"),
            "{hidden}"
        );
    }

    #[test]
    fn your_list_says_what_staff_did() {
        let row = SubmissionRow {
            id: 1,
            counted_at: "2026-10-20T23:00:00Z".into(),
            late: None,
            submitted_by: Some("ta@ufl.edu".into()),
            staff: false,
            status: None,
            counts: true,
            activated_by: Some("ta@ufl.edu".into()),
            best_you_can_see: false,
            retimed_by: Some("prof@ufl.edu".into()),
            shown: None,
            files: 1,
            size_bytes: 10,
            created_at: None,
            score: None,
            total: None,
        };
        assert_eq!(
            submission_note(&row),
            "Submitted by ta@ufl.edu on your behalf · Counted time changed by prof@ufl.edu · Staff chose this submission to count (ta@ufl.edu)"
        );
    }

    #[test]
    fn the_stream_moves_only_the_shown_submission() {
        let mut t = Tracked {
            submission: 7,
            ..Default::default()
        };
        t.apply(&Live::Position {
            submission: 7,
            queue_position: 14,
        });
        t.apply(&Live::Position {
            submission: 7,
            queue_position: 3,
        });
        assert_eq!((t.position, t.furthest), (Some(3), Some(14)));
        t.apply(&Live::Run {
            submission: 8,
            status: RunState::Graded,
            student: None,
            score: None,
            total: None,
        });
        assert_eq!(t.status, None, "someone else's run");
        t.apply(&Live::Run {
            submission: 7,
            status: RunState::Grading,
            student: None,
            score: None,
            total: None,
        });
        assert_eq!((t.status, t.position), (Some(RunState::Grading), None));
    }

    /// A graded submission in your list.
    pub(crate) fn row(id: i64, counts: bool) -> SubmissionRow {
        SubmissionRow {
            id,
            counted_at: String::new(),
            late: None,
            submitted_by: None,
            staff: false,
            status: Some(RunState::Graded),
            counts,
            activated_by: None,
            best_you_can_see: false,
            retimed_by: None,
            shown: None,
            files: 1,
            size_bytes: 1,
            created_at: None,
            score: None,
            total: None,
        }
    }

    #[test]
    fn the_history_shows_the_latest_and_the_one_that_counts() {
        let ids = |rows: &[SubmissionRow]| rows.iter().map(|r| r.id).collect::<Vec<_>>();
        let (shown, rest) = split_history(vec![
            row(4, false),
            row(3, false),
            row(2, true),
            row(1, false),
        ]);
        assert_eq!(
            (ids(&shown), ids(&rest)),
            (vec![4, 2], vec![3, 1]),
            "an activated older one stays in view"
        );
        let (shown, rest) = split_history(vec![row(2, true), row(1, false)]);
        assert_eq!((ids(&shown), ids(&rest)), (vec![2], vec![1]));
        let best = SubmissionRow {
            best_you_can_see: true,
            ..row(2, false)
        };
        let (shown, rest) = split_history(vec![row(3, false), best, row(1, false)]);
        assert_eq!(
            (ids(&shown), ids(&rest)),
            (vec![3, 2], vec![1]),
            "the best you can see stays in view"
        );
        assert_eq!(
            download_url("cop3502-f26", 7),
            "/api/courses/cop3502-f26/submissions/7/download"
        );
    }

    #[test]
    fn the_rules_are_said_in_a_line() {
        let r = SubmitRules {
            required: vec!["linked_list.py".into()],
            max_bytes: Some(10 << 20),
            ..Default::default()
        };
        assert_eq!(
            rules_sentence(&r),
            "Must include linked_list.py. Up to 10.0 MB."
        );
        assert_eq!(rules_sentence(&SubmitRules::default()), "");
    }
}

#[cfg(all(test, target_arch = "wasm32"))]
mod browser {
    use pedagog_core::api::{Receipt as Kept, Submitted};
    use pedagog_core::results::Status;
    use pedagog_core::view::{HiddenGroup, ShownTest, StudentView, Until};
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::testing::{all, mount, text};

    wasm_bindgen_test_configure!(run_in_browser);

    fn mine(status: RunState, results: Option<StudentView>) -> MyResults {
        MyResults {
            submission: 7,
            counts: true,
            activated: false,
            activated_by: None,
            retimed_by: None,
            counted_at: "2026-10-20T15:05:00-04:00".into(),
            submitted_by: None,
            late: None,
            status,
            queue_position: (status == RunState::Queued).then_some(3),
            why: (status == RunState::Error)
                .then(|| "the tests couldn't run with your code".into()),
            next: (status == RunState::Error).then(|| "check your files and submit again".into()),
            detail: (status == RunState::Error)
                .then(|| "linked_list.py, line 2: SyntaxError: expected ':'".into()),
            notes: vec![],
            results,
            counts_hidden: false,
            deadline: None,
        }
    }

    fn graded() -> StudentView {
        let test = |name: &str, status, score, max| ShownTest {
            name: name.into(),
            number: None,
            status,
            score,
            max,
            extra_credit: None,
            feedback: None,
            stdout: None,
            error: Some("AttributeError".into()).filter(|_| status == Status::Fail),
            error_sanitized: false,
            withheld: None,
        };
        StudentView {
            tests: vec![
                test("append", Status::Pass, 2.0, 2.0),
                test("pop_front", Status::Fail, 3.0, 4.0),
            ],
            score: 5.0,
            total: 6.0,
            hidden_until: vec!["the deadline".into(), "release".into()],
            hidden_never: true,
            points_total: None,
            hidden: vec![
                hidden(Until::Deadline, 1, 0, 2.0, 0.0),
                HiddenGroup {
                    named: vec![pedagog_core::view::NamedHidden {
                        name: "handles empty list".into(),
                        points: 2.0,
                        extra_credit: 0.0,
                    }],
                    ..hidden(Until::Release, 2, 1, 6.0, 2.0)
                },
                hidden(Until::Never, 1, 0, 3.0, 0.0),
            ],
        }
    }

    fn hidden(until: Until, tests: usize, parts: usize, points: f64, extra: f64) -> HiddenGroup {
        HiddenGroup {
            until,
            tests,
            parts,
            points,
            extra_credit: extra,
            named: Vec::new(),
        }
    }

    fn outcome(m: MyResults) -> web_sys::HtmlElement {
        mount(move || {
            let tracked = RwSignal::new(Tracked::default());
            view! { <Outcome mine=m tracked=tracked deadline=None course="cop3502-f26".to_owned()/> }
        })
    }

    #[wasm_bindgen_test]
    fn graded_results_show_the_score_and_open_the_failures() {
        let page = outcome(mine(RunState::Graded, Some(graded())));
        assert_eq!(text(&page, ".score .big"), "5");
        assert_eq!(all(&page, "details.test").len(), 2);
        assert_eq!(all(&page, "details.test[open]").len(), 1, "the failing one");
        assert_eq!(all(&page, ".badge.b-accent").len(), 1, "it counts");
        assert_eq!(
            text(&page, ".score .of"),
            "/ 6",
            "nothing worth points hidden"
        );
    }

    #[wasm_bindgen_test]
    async fn one_button_opens_and_closes_every_test() {
        let page = outcome(mine(RunState::Graded, Some(graded())));
        crate::testing::opens_and_closes_all(&page, 2).await;
        assert_eq!(all(&page, ".hidden-note").len(), 4, "the hidden notes stay");

        // One test still opens on its own.
        page.query_selector("details.test summary")
            .unwrap()
            .unwrap()
            .unchecked_into::<web_sys::HtmlElement>()
            .click();
        crate::testing::until("the one test open", || {
            all(&page, "details.test[open]").len() == 1
        })
        .await;
        crate::testing::settle(20).await;
        assert_eq!(all(&page, "details.test[open]").len(), 1, "just that one");
        assert_eq!(
            page.query_selector(".tests-head .hbtn")
                .unwrap()
                .unwrap()
                .get_attribute("aria-label")
                .as_deref(),
            Some("Open all")
        );
    }

    #[wasm_bindgen_test]
    fn the_score_says_the_real_total_while_points_are_hidden() {
        let before = outcome(mine(
            RunState::Graded,
            Some(StudentView {
                points_total: Some(17.0),
                ..graded()
            }),
        ));
        assert_eq!(text(&before, ".score .big"), "5");
        assert_eq!(text(&before, ".score .of"), "/ 6 now · 17 points total");

        // Released, nothing hidden: just the score.
        let after = outcome(mine(
            RunState::Graded,
            Some(StudentView {
                score: 14.0,
                total: 17.0,
                points_total: None,
                hidden: vec![],
                hidden_until: vec![],
                hidden_never: false,
                ..graded()
            }),
        ));
        assert_eq!(text(&after, ".score .of"), "/ 17");

        let row = |points_total| SubmissionRow {
            shown: Some(pedagog_core::api::Shown {
                score: 5.0,
                total: 6.0,
                points_total,
            }),
            ..super::tests::row(1, true)
        };
        let list = history(vec![row(Some(17.0))]);
        assert!(
            list.inner_html().contains("5 / 6 now · 17 points total"),
            "the list row too"
        );
        let released = history(vec![row(None)]);
        assert!(released.inner_html().contains("5 / 6"));
        assert!(!released.inner_html().contains("now ·"));
    }

    #[wasm_bindgen_test]
    fn tests_say_when_their_details_or_name_are_hidden() {
        use pedagog_core::view::Withheld;
        let mut view = graded();
        view.tests[0].withheld = Some(Withheld::Details {
            until: Some(Until::Deadline),
        });
        view.tests[1].name = "Test 4".into();
        view.tests[1].error = None;
        view.tests[1].withheld = Some(Withheld::ScoreOnly);
        let page = outcome(mine(RunState::Graded, Some(view)));
        let said: Vec<String> = all(&page, ".withheld")
            .iter()
            .map(|n| n.text_content().unwrap_or_default())
            .collect();
        assert_eq!(said, ["details after the deadline", "score only"]);
        assert_eq!(text(&page, "details.test:nth-of-type(2) .tname"), "Test 4");
        assert!(page.inner_html().contains("Details after the deadline."));
        assert!(!page.inner_html().contains("No details for this test."));

        let visible = outcome(mine(RunState::Graded, Some(graded())));
        assert!(
            all(&visible, ".withheld").is_empty(),
            "a visible test says nothing"
        );
    }

    #[wasm_bindgen_test]
    fn the_deadline_carries_its_date_as_a_tooltip() {
        use pedagog_core::view::Withheld;
        let mut view = graded();
        view.tests[0].withheld = Some(Withheld::Details {
            until: Some(Until::Deadline),
        });
        let page = mount(move || {
            view! { <crate::components::results::Results view=view deadline=Some("Fri, Oct 23 · 11:59 PM".to_owned())/> }
        });
        let tips = all(&page, ".tip-term");
        assert_eq!(
            tips.len(),
            3,
            "the hidden line, the label and the sentence inside"
        );
        for tip in &tips {
            assert_eq!(tip.text_content().unwrap_or_default(), "the deadline");
            assert_eq!(
                tip.get_attribute("data-tip").as_deref(),
                Some("Fri, Oct 23 · 11:59 PM")
            );
            assert_eq!(
                tip.get_attribute("tabindex").as_deref(),
                Some("0"),
                "keyboard too"
            );
        }
        assert!(!page.inner_html().contains("(Fri"), "not inline");
        assert_eq!(
            text(&page, ".hidden-note"),
            "1 hidden test · 2 points · results after the deadline"
        );

        let list = noted(
            vec![super::tests::row(1, true)],
            Some(ScoresNote {
                hidden: vec![hidden(Until::Deadline, 1, 0, 2.0, 0.0)],
                ..ScoresNote::default()
            }),
        );
        assert_eq!(
            all(&list, ".hidden-tests-note .tip-term")[0]
                .get_attribute("data-tip")
                .as_deref(),
            Some("Fri, Oct 23 · 11:59 PM")
        );
    }

    #[wasm_bindgen_test]
    fn hidden_tests_are_a_line_per_timing_with_a_lock() {
        let page = outcome(mine(RunState::Graded, Some(graded())));
        let lines: Vec<String> = all(&page, ".hidden-note")
            .iter()
            .map(|n| n.text_content().unwrap_or_default())
            .collect();
        assert_eq!(
            lines,
            [
                "1 hidden test · 2 points · results after the deadline",
                "handles empty list · 2 points · results when released",
                "2 hidden tests and 1 hidden part · 6 points, plus up to 2 extra credit · results when released",
                "1 hidden test · 3 points · results not shown",
            ]
        );
        assert_eq!(all(&page, ".hidden-note svg").len(), 4, "a lock on each");
        assert_eq!(
            all(&page, "details.test").len(),
            2,
            "hidden tests aren't listed as tests"
        );

        let mut unnamed = graded();
        unnamed.tests[1].name = "Test 4".into();
        let none = outcome(mine(
            RunState::Graded,
            Some(StudentView {
                hidden: vec![],
                hidden_until: vec![],
                hidden_never: false,
                ..unnamed
            }),
        ));
        assert!(
            all(&none, ".hidden-note").is_empty(),
            "nothing worth points hidden: nothing said"
        );
        let names: Vec<String> = all(&none, ".tname")
            .iter()
            .map(|n| n.text_content().unwrap_or_default())
            .collect();
        assert_eq!(
            names,
            ["append", "Test 4"],
            "a hidden name goes by its number"
        );
    }

    #[wasm_bindgen_test]
    fn nested_parts_open_where_they_failed_and_say_their_path_deep_down() {
        let r: pedagog_core::results::Results = serde_json::from_str(include_str!(
            "../../../core/testdata/pedagog-pytest-3-results.json"
        ))
        .unwrap();
        let view = pedagog_core::view::student_view(&r, &r.visibilities(), true, true);
        let page = mount(move || view! { <Results view=view deadline=None/> });
        assert!(all(&page, "details.sub").len() > 10, "every part is a row");
        let open: Vec<String> = all(&page, "details.sub[open] > summary span:nth-child(2)")
            .iter()
            .filter_map(|e| e.text_content())
            .collect();
        assert_eq!(
            open,
            ["Column space", "C spans col(A)", "each vector belongs"],
            "A4's failing branch, down to the failing check"
        );
        assert!(
            all(&page, ".subs.deep").is_empty(),
            "four levels: all indented"
        );

        // Six levels: the fifth and sixth stop indenting and say their path.
        let part =
            |name: &str, parts: Vec<pedagog_core::view::ShownItem>| pedagog_core::view::ShownItem {
                name: name.into(),
                score: 1.0,
                max: 2.0,
                extra_credit: false,
                steps: vec![],
                text: String::new(),
                parts,
            };
        let mut deep = part("Column 2", vec![]);
        for name in ["Each column", "C spans col(A)", "Column space", "A4"] {
            deep = part(name, vec![deep]);
        }
        let mut view = graded();
        view.tests[0].feedback = Some(vec![deep]);
        let page = mount(move || view! { <Results view=view deadline=None/> });
        assert_eq!(
            text(&page, ".subs.deep > .path"),
            "A4 › Column space › C spans col(A) › Each column"
        );
    }

    #[wasm_bindgen_test]
    fn a_sanitized_error_shows_its_summary_and_folds_the_chain() {
        let mut view = graded();
        view.tests[1].error = Some(
            "linked_list.py:42: AttributeError: oops\n\ntest_ll.py:70, in test_find\n    items.find(3)".into(),
        );
        view.tests[1].error_sanitized = true;
        let page = outcome(mine(RunState::Graded, Some(view)));
        let blocks = all(&page, ".part pre.code");
        assert_eq!(
            blocks[0].text_content().unwrap_or_default(),
            "linked_list.py:42: AttributeError: oops"
        );
        assert_eq!(all(&page, "details.chain").len(), 1);
        assert_eq!(all(&page, "details.chain[open]").len(), 0, "folded");
    }

    #[wasm_bindgen_test]
    fn a_queued_run_shows_its_place_and_an_error_what_to_do() {
        let page = outcome(mine(RunState::Queued, None));
        assert_eq!(text(&page, ".step.now .lbl"), "Queued");
        assert_eq!(text(&page, ".step.now .sub"), "#3 in line");
        let page = outcome(mine(RunState::Error, None));
        assert!(text(&page, "p").starts_with("The tests couldn't run"));
        assert_eq!(all(&page, ".badge.b-fail").len(), 1);
        assert!(
            text(&page, "pre.code").contains("SyntaxError"),
            "what stopped it"
        );
    }

    #[wasm_bindgen_test]
    fn the_runs_notes_show_graded_or_not() {
        let note = "Your module `_golden` was ignored because a test helper has that name.";
        assert!(
            all(
                &outcome(mine(RunState::Graded, Some(graded()))),
                ".run-notes"
            )
            .is_empty(),
            "none, nothing shown"
        );
        for status in [RunState::Graded, RunState::Error] {
            let page = outcome(MyResults {
                notes: vec![note.into()],
                ..mine(
                    status,
                    Some(graded()).filter(|_| status == RunState::Graded),
                )
            });
            assert_eq!(
                text(&page, ".run-notes .body"),
                "Noted by the testsYour module _golden was ignored because a test helper has that name.",
                "{status:?}"
            );
            assert_eq!(text(&page, ".run-notes code.inline"), "_golden");
        }
    }

    #[wasm_bindgen_test]
    fn missing_required_files_hold_back_submitting() {
        let page = mount(|| {
            let files = RwSignal::new_local(Vec::<Picked>::new());
            let rules = SubmitRules {
                required: vec!["linked_list.py".into()],
                max_bytes: Some(10 << 20),
                unpack_archives: true,
                strip_wrapper: true,
            };
            let blob = web_sys::File::new_with_str_sequence(
                &js_sys::Array::of1(&"x".into()),
                "linkedlist.py",
            )
            .ok();
            files.set(
                blob.map(|f| Picked {
                    path: "linkedlist.py".into(),
                    size: 1,
                    file: std::rc::Rc::new(f),
                })
                .into_iter()
                .collect(),
            );
            let checked = Memo::new(move |_| {
                let list: Vec<(String, u64)> =
                    files.with(|f| f.iter().map(|p| (p.path.clone(), p.size)).collect());
                check(&list, &rules)
            });
            view! {
                <Chosen files=files checked=checked sending=RwSignal::new(None) refused=RwSignal::new(None)
                    send=|| {} max=Some(10 << 20) due=None/>
            }
        });
        assert!(text(&page, "[role=alert]").contains("missing required files: linked_list.py"));
        let button = &all(&page, "button.btn-primary")[0];
        assert!(button.has_attribute("disabled"));
        assert_eq!(button.text_content().unwrap_or_default(), "Submit 1 file");
    }

    #[wasm_bindgen_test]
    fn the_receipt_lists_what_was_kept_and_ignored() {
        let page = mount(|| {
            let reply = SubmitReply {
                attempts: None,
                submitted: Submitted {
                    submission_id: 7,
                    run_id: 9,
                    build_id: 1,
                    tree_hash: "t".into(),
                    queue_position: Some(2),
                    receipt: Kept {
                        files: vec!["linked_list.py".into(), "node.py".into()],
                        ignored: vec!["scratch_test.py".into()],
                        junk: 2,
                        rebuildable: 0,
                        unpacked: None,
                        stripped: Some("hw3".into()),
                        size_bytes: 8_300,
                        skipped: vec![],
                    },
                },
                for_: "ana@ufl.edu".into(),
                submitted_by: None,
                staff: false,
                counted_at: "2026-10-20T15:05:00-04:00".into(),
                late: None,
                due: None,
            };
            view! { <Receipt reply=reply again=|| {}/> }
        });
        assert!(text(&page, ".alert-pass .strong").ends_with("on time"));
        assert_eq!(all(&page, ".filelist li").len(), 3);
        assert_eq!(all(&page, ".filelist li.is-ignored").len(), 1);
        assert!(page.inner_html().contains("wrapping folder hw3/ removed"));
    }

    fn open_page(attempts: Option<Attempts>) -> StudentAssignmentPage {
        StudentAssignmentPage {
            assignment: pedagog_core::api::StudentAssignment {
                slug: "ll".into(),
                name: "Linked List".into(),
                dates: pedagog_core::api::DatesView::default(),
                window: Window::Open,
                status: "open".into(),
                accepting: attempts.is_none_or(|a| a.left() > 0),
                mine: None,
                attempts,
            },
            rules: Some(SubmitRules::default()),
            highest: false,
            scores_note: None,
            workspace: false,
            sessions: false,
        }
    }

    fn submit_card(attempts: Option<Attempts>) -> web_sys::HtmlElement {
        mount(move || {
            view! {
                <Submit page=open_page(attempts) receipt=RwSignal::new(None)
                    base=Signal::derive(|| "/courses/c/assignments/ll".to_owned()) refresh=|| {}/>
            }
        })
    }

    #[wasm_bindgen_test]
    fn attempts_left_show_beside_the_submit_control_when_limited() {
        let unlimited = submit_card(None);
        assert!(all(&unlimited, ".attempts-left").is_empty());

        let some = submit_card(Some(Attempts { used: 1, limit: 3 }));
        assert_eq!(text(&some, ".attempts-left"), "2 of 3 attempts left");

        let none = submit_card(Some(Attempts { used: 3, limit: 3 }));
        assert_eq!(text(&none, ".attempts-left"), "No attempts left");
        assert!(
            none.inner_html()
                .contains("You've used all 3 of your attempts.")
        );
        let button = &all(&none, "button.btn-block")[0];
        assert!(button.has_attribute("disabled"));
    }

    fn history(rows: Vec<SubmissionRow>) -> web_sys::HtmlElement {
        noted(rows, None)
    }

    fn noted(rows: Vec<SubmissionRow>, note: Option<ScoresNote>) -> web_sys::HtmlElement {
        mount(move || {
            let (rows, _) = signal_local(Some(Ok(rows)));
            view! {
                <leptos_router::components::Router>
                    <History history=rows course=Signal::derive(|| "c".to_owned())
                        slug=Signal::derive(|| "ll".to_owned()) picked=Signal::derive(|| None)
                        note=Signal::derive(move || note.clone())
                        deadline=Signal::derive(|| Some("Fri, Oct 23 · 11:59 PM".to_owned()))/>
                </leptos_router::components::Router>
            }
        })
    }

    #[wasm_bindgen_test]
    fn the_list_says_what_its_scores_include_and_leave_out() {
        use super::tests::row;
        let note = ScoresNote {
            details_hidden: 2,
            score_only: 1,
            hidden: vec![hidden(Until::Release, 2, 0, 5.0, 0.0)],
        };
        let page = noted(vec![row(1, true)], Some(note));
        assert_eq!(
            text(&page, ".kinds-note"),
            "Scores include 2 tests with hidden details and 1 score-only test."
        );
        assert_eq!(
            text(&page, ".hidden-tests-note"),
            "2 hidden tests (5 points) aren't included: results when released."
        );
        assert_eq!(all(&page, ".hidden-tests-note svg").len(), 1, "a lock");

        // Every score shown, no score-only tests: nothing to say.
        let none = noted(vec![row(1, true)], Some(ScoresNote::default()));
        assert!(all(&none, ".kinds-note, .hidden-tests-note").is_empty());
    }

    #[wasm_bindgen_test]
    fn the_best_you_can_see_is_starred_until_which_counts_is_named() {
        use super::tests::row;
        // Under highest, before it's named: none counts; ★ on the best shown.
        let before = history(vec![
            row(3, false),
            SubmissionRow {
                best_you_can_see: true,
                ..row(2, false)
            },
        ]);
        let best = all(&before, ".badge.best");
        assert_eq!(best.len(), 1);
        assert_eq!(best[0].text_content().unwrap(), "★Best you can see");
        assert!(
            all(&before, ".badge.b-accent").is_empty(),
            "nothing says Counts"
        );
        assert_eq!(
            text(&before, ".best-note"),
            "Hidden tests count too, so the submission that counts may not be the one marked ★."
        );

        // Named (or under latest): Counts on the real one, no ★ and no note.
        let named = history(vec![row(3, false), row(2, true)]);
        assert!(all(&named, ".badge.best").is_empty());
        assert!(all(&named, ".best-note").is_empty());
        assert_eq!(text(&named, ".badge.b-accent"), "★Counts");
    }
}
