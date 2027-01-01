//! One student's results, as staff see them: the submission shown (the one
//! that counts, or one picked), what can be done to it, its facts and stage
//! scores, every test in full, the run's details, and the History.

use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_params_map, use_query_map};
use pedagog_core::api::{
    Activated, HistoryEntry, RegradeQueued, StaffAssignmentPage, StaffStudentPage, StaffTest,
    SubmissionRow, UndoActivation,
};
use pedagog_core::results::{Status, Visibility};

use super::make_current::Tell;
use super::results::{STAGES, num};
use super::student_popups::{Pop, StudentPopups};
use crate::cache::{Kind, invalidate, use_cached};
use crate::components::icons::Icon;
use crate::components::results::{OpenAll, RunNotes, StaffTestView, opens};
use crate::components::{Failed, Loading, Said};
use crate::describe::size;
use crate::shell::Shell;

/// The route: `/courses/:course/assignments/:assignment/students/:email`,
/// with `?submission=` for another than the one that counts and `?submit` to
/// open "Submit for them…".
#[component]
pub fn Student() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let course = Signal::derive(move || params.with(|p| p.get("course").unwrap_or_default()));
    let slug = Signal::derive(move || params.with(|p| p.get("assignment").unwrap_or_default()));
    let email = Signal::derive(move || {
        let raw = params.with(|p| p.get("email").unwrap_or_default());
        js_sys::decode_uri_component(&raw).map_or(raw, String::from)
    });
    let shown = Signal::derive(move || query.with(|q| q.get("submission")?.parse::<i64>().ok()));
    let base = move || format!("/courses/{}/assignments/{}", course.get(), slug.get());
    let who = move || String::from(js_sys::encode_uri_component(&email.get()));
    let page = use_cached(
        move || match shown.get() {
            Some(s) => format!("{}/results/{}?submission={s}", base(), who()),
            None => format!("{}/results/{}", base(), who()),
        },
        Kind::Revalidate,
        |path| async move { crate::api::get::<StaffStudentPage>(&path).await },
    );
    let subs = use_cached(
        move || format!("{}/submissions?for={}", base(), who()),
        Kind::Revalidate,
        |path| async move { crate::api::get::<Vec<SubmissionRow>>(&path).await },
    );
    let assignment = use_cached(base, Kind::Revalidate, |path| async move {
        crate::api::get::<StaffAssignmentPage>(&path).await
    });
    let refresh = move || {
        invalidate(&format!("{}/results", base()));
        invalidate(&format!("{}/submissions", base()));
    };
    // Their own changes (and the assignment's) bring the page up to date.
    let flush = move |b: crate::staff::live::Batch| {
        let mine = page.with_untracked(|p| match p {
            Some(Ok(p)) => b.all || b.users.contains(&p.user) || b.emails.contains(&p.email),
            _ => false,
        });
        if mine {
            refresh();
        }
    };
    Effect::new(move || {
        crate::events::watch(
            course.get(),
            slug.get(),
            crate::staff::live::batched(flush),
            refresh,
        );
    });
    // Kept above the page, so a refetch after an action doesn't lose what it said.
    let notice = RwSignal::new(None::<(String, Option<UndoActivation>)>);
    let refused = RwSignal::new(None::<String>);
    let popup = RwSignal::new(
        query
            .with_untracked(|q| q.get("submit").is_some())
            .then_some(Pop::SubmitFor),
    );
    let title = move || match assignment.get() {
        Some(Ok(a)) => a.assignment.name,
        _ => slug.get(),
    };
    let name = move || match page.get() {
        Some(Ok(p)) => display(&p),
        _ => email.get(),
    };
    view! {
        <Shell course=course>
            <nav class="crumbs" aria-label="Breadcrumb">
                <A href=move || format!("/courses/{}", course.get())>"Assignments"</A>
                <span aria-hidden="true">"/"</span>
                <A href=base exact=true>{title}</A>
                <span aria-hidden="true">"/"</span>
                <A href=move || format!("{}/results", base())>"Results"</A>
                <span aria-hidden="true">"/"</span>
                <span aria-current="page">{name}</span>
            </nav>
            <div class="sp-col">
                {move || match (page.get(), subs.get(), assignment.get()) {
                    (Some(Err(p)), _, _) | (_, Some(Err(p)), _) | (_, _, Some(Err(p))) => view! {
                        <Failed problem=p/>
                        <button class="btn btn-sm" type="button" style="margin-top: 12px" on:click=move |_| refresh()>"Try again"</button>
                    }.into_any(),
                    (Some(Ok(p)), Some(Ok(s)), Some(Ok(a))) => view! {
                        <Page page=p subs=s assignment=a base=base() course=course.get_untracked() popup=popup notice=notice refused=refused refresh=refresh/>
                    }.into_any(),
                    _ => view! { <Loading rows=6/> }.into_any(),
                }}
            </div>
            // Here, not in the page, and read untracked: the refetch after it acts
            // mustn't rebuild it before it says what it did.
            {move || popup.get().and_then(|p| match (page.get_untracked(), subs.get_untracked(), assignment.get_untracked()) {
                (Some(Ok(pg)), Some(Ok(s)), Some(Ok(a))) => Some(view! {
                    <StudentPopups which=p page=pg subs=s base=base() course=course.get_untracked()
                        due=a.assignment.dates.due.clone() late_due=a.assignment.dates.late_due.clone()
                        close=move || popup.set(None) done=refresh/>
                }),
                _ => None,
            })}
        </Shell>
    }
}

/// The name shown: the email when the account has none.
pub fn display(p: &StaffStudentPage) -> String {
    if p.name.trim().is_empty() {
        p.email.clone()
    } else {
        p.name.clone()
    }
}

/// Under the name: the email (unless it's the name shown), role and assignment.
pub fn subline(p: &StaffStudentPage, assignment: &str) -> String {
    if display(p) == p.email {
        format!("{} · {assignment}", p.role)
    } else {
        format!("{} · {} · {assignment}", p.email, p.role)
    }
}

/// What was lost at each stage, for the stage rows' hover: `"Lost here: pop −3, len −1"`.
pub fn lost_at(tests: &[StaffTest], stage: usize) -> String {
    let lost: Vec<String> = tests
        .iter()
        .filter(|t| stage_of(t.visibility.score.value) == stage && t.score < t.max)
        .map(|t| {
            format!(
                "{} −{}",
                t.id.as_deref().unwrap_or(&t.name),
                num(t.max - t.score)
            )
        })
        .collect();
    if lost.is_empty() {
        "Nothing lost in this stage".to_owned()
    } else {
        format!("Lost here: {}", lost.join(", "))
    }
}

fn stage_of(v: Visibility) -> usize {
    match v {
        Visibility::Visible => 0,
        Visibility::AfterEnd => 1,
        Visibility::AfterPublish => 2,
        Visibility::Hidden => 3,
    }
}

/// A History entry in a sentence (`highest`: the highest-scoring
/// submission counts, not the latest).
pub fn history_line(h: &HistoryEntry, highest: bool) -> String {
    let pick = if highest {
        "the highest-scoring submission"
    } else {
        "the latest submission"
    };
    let who = h.actor.as_deref().unwrap_or("");
    let sub = |id: Option<i64>| id.map_or("a submission".to_owned(), |s| format!("#{s}"));
    let at = |v: &serde_json::Value| {
        v.as_str()
            .map(|s| crate::time::moment(s).map_or(s.to_owned(), |m| m.text))
            .unwrap_or_default()
    };
    let d = &h.details;
    let s = sub(h.submission);
    match h.kind.as_str() {
        "arrived" if who.is_empty() => format!("{s} arrived"),
        "arrived" => format!("{s} sent for them by {who}"),
        "retimed" => format!(
            "{who} changed {s}’s counted time: {} → {}",
            at(&d["from"]),
            at(&d["to"])
        ),
        "activated" => match d["via"].as_str() {
            Some("undo") => format!("{who} undid an activation: {s} counts again"),
            Some(via) => format!("{s} counts (made to by {who}, {via})"),
            None => format!("{who} made {s} count"),
        },
        "deactivated" if d["via"] == "undo" => {
            format!("{who} undid an activation: {pick} counts again")
        }
        "deactivated" => format!("{who} went back to {pick}"),
        "activation_ended" => format!("{s} arrived, so #{} stopped counting", d["ended"]),
        "regraded" => {
            let score = |s: &str, t: &str| match (d[s].as_f64(), d[t].as_f64()) {
                (Some(s), Some(t)) => format!("{}/{}", num(s), num(t)),
                _ => "—".to_owned(),
            };
            let after = match d["error_kind"].as_str() {
                Some(k) => format!("couldn’t be graded ({k})"),
                None => score("score", "total"),
            };
            let asked = if who.is_empty() {
                String::new()
            } else {
                format!(", asked by {who}")
            };
            format!(
                "{s} regraded on build {}: {} → {after}{asked}",
                d["build"],
                score("before_score", "before_total")
            )
        }
        other => format!("{s}: {other}"),
    }
}

#[component]
fn Page(
    page: StaffStudentPage,
    subs: Vec<SubmissionRow>,
    assignment: StaffAssignmentPage,
    base: String,
    course: String,
    popup: RwSignal<Option<Pop>>,
    notice: RwSignal<Option<(String, Option<UndoActivation>)>>,
    refused: RwSignal<Option<String>>,
    refresh: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let navigate = use_navigate();
    let name = display(&page);
    let first = name
        .split([' ', ','])
        .find(|w| !w.is_empty())
        .unwrap_or(&name)
        .to_owned();
    let this = subs.iter().find(|s| s.id == page.submission).cloned();
    let counting = subs.iter().find(|s| s.counts).cloned();
    let id = page.submission;
    let run = page.run.clone();
    let status = run.as_ref().map(|r| r.status.clone()).unwrap_or_default();
    let busy = matches!(status.as_str(), "queued" | "grading");
    let regrading = busy && run.as_ref().is_some_and(|r| r.regrade);
    let outdated = run.as_ref().is_some_and(|r| r.outdated);
    let current = page.current_build;
    let highest = page.highest;
    let due = assignment.assignment.dates.due.clone();
    let menu = RwSignal::new(false);
    let stages_open = RwSignal::new(false);
    let picking = RwSignal::new(false);
    let when = |s: &str| crate::time::moment(s).map_or(s.to_owned(), |m| m.text);

    let act = {
        let course = course.clone();
        move |what: &'static str, tell: Option<Tell>| {
            let course = course.clone();
            refused.set(None);
            menu.set(false);
            leptos::task::spawn_local(async move {
                let path = format!("/courses/{course}/submissions/{id}");
                let body = serde_json::json!({ "tell": tell.unwrap_or(Tell::Changed).as_str() });
                let done = match what {
                    "activate" => crate::api::post::<Activated>(&format!("{path}/activate"), &body)
                        .await
                        .map(|a| {
                            let undo = UndoActivation {
                                previous: a.previous,
                                regrade_run: a.regrade_run,
                            };
                            let said = if a.regrade_run.is_some() {
                                "It counts now, and is being regraded on the current build."
                            } else {
                                "It counts now, until they submit something newer."
                            };
                            notice.set(Some((said.to_owned(), Some(undo))));
                        }),
                    "deactivate" => {
                        crate::api::delete::<serde_json::Value>(&format!("{path}/activate"))
                            .await
                            .map(|_| {
                                let pick = if highest { "highest-scoring" } else { "latest" };
                                notice.set(Some((
                                    format!("Their {pick} submission counts again."),
                                    None,
                                )));
                            })
                    }
                    _ => crate::api::post::<RegradeQueued>(&format!("{path}/regrade"), &body)
                        .await
                        .map(|q| {
                            notice.set(Some((
                                format!("Queued a regrade on build {}.", q.build),
                                None,
                            )));
                        }),
                };
                match done {
                    Ok(()) => refresh(),
                    Err(p) => refused.set(Some(p.message)),
                }
            });
        }
    };
    let act = StoredValue::new(act);
    let undo = {
        let course = course.clone();
        move |u: UndoActivation| {
            let course = course.clone();
            leptos::task::spawn_local(async move {
                let path = format!("/courses/{course}/submissions/{id}/activate/undo");
                match crate::api::post::<serde_json::Value>(&path, &u).await {
                    Ok(_) => {
                        notice.set(Some((
                            "Undone: what counted before counts again.".to_owned(),
                            None,
                        )));
                        refresh();
                    }
                    Err(p) => refused.set(Some(p.message)),
                }
            });
        }
    };
    let undo = StoredValue::new(undo);

    let pick = {
        let base = base.clone();
        let email = String::from(js_sys::encode_uri_component(&page.email));
        move |s: &SubmissionRow| {
            picking.set(false);
            notice.set(None);
            let to = if s.counts {
                format!("{base}/students/{email}")
            } else {
                format!("{base}/students/{email}?submission={}", s.id)
            };
            navigate(&to, Default::default());
        }
    };
    let pick = StoredValue::new(pick);
    let download = crate::api::url(&format!("/courses/{course}/submissions/{id}/download"));
    let tests = page.tests.clone().unwrap_or_default();
    let opened: Vec<RwSignal<bool>> = tests
        .iter()
        .map(|t| RwSignal::new(opens(t) && t.status != Status::Pass))
        .collect();
    let openable: Vec<RwSignal<bool>> = tests
        .iter()
        .zip(&opened)
        .filter(|(t, _)| opens(t))
        .map(|(_, o)| *o)
        .collect();
    // Extra credit isn't owed, so it isn't counted as passed or not.
    let owed = tests.iter().filter(|t| t.shown.extra_credit.is_none());
    let passed = owed.clone().filter(|t| t.status == Status::Pass).count();
    let owed_n = owed.count();
    let star = page
        .stages
        .as_ref()
        .and_then(|s| s.iter().position(|x| x.student_sees))
        .unwrap_or(0);

    let badges = {
        let mut out: Vec<AnyView> = Vec::new();
        if page.counts {
            let by = page
                .activated_by
                .clone()
                .map(|b| format!(" · activated by {b}"))
                .unwrap_or_else(|| {
                    if page.highest {
                        " · highest score".to_owned()
                    } else {
                        String::new()
                    }
                });
            out.push(view! { <span class="badge b-accent"><Icon name="star" small=true/>{format!("counts{by}")}</span> }.into_any());
        }
        if regrading {
            out.push(view! { <span class="badge b-info"><Icon name="refresh" small=true/>"Regrading"</span> }.into_any());
        } else if busy {
            out.push(view! { <span class="badge b-info"><Icon name="clock" small=true/>"Being graded"</span> }.into_any());
        } else if status == "error" {
            out.push(view! { <span class="badge b-fail"><Icon name="x" small=true/>"Couldn’t be graded"</span> }.into_any());
        }
        if outdated && !busy {
            let b = run.as_ref().map(|r| r.build).unwrap_or_default();
            out.push(view! {
                <span class="badge b-warn b-outline" data-tip=format!("Graded on build {b}; build {} is current. It still counts until regraded.", current.unwrap_or_default())>
                    <Icon name="history" small=true/>{format!("outdated · build {b}")}
                </span>
            }.into_any());
        }
        if let Some(l) = page.late.clone() {
            out.push(view! { <span class="badge b-warn"><Icon name="late" small=true/>{format!("late {l}")}</span> }.into_any());
        }
        out
    };

    let picker_rows = subs.clone();
    let regrade_head = format!(
        "Regrade this submission on build {}. Tell {first}:",
        current.unwrap_or_default()
    );
    let shown_at = when(&page.counted_at);
    let stages = page.stages.clone();
    let stage_tests = tests.clone();
    let failure = (status == "error").then(|| {
        let r = run.clone().unwrap_or_else(|| unreachable!());
        (
            super::peek::failure(r.error_kind.as_deref()),
            r.error.clone(),
            r.problems.clone(),
        )
    });

    view! {
        <div class="page-head" style="margin-bottom: 16px">
            <div class="stack g-1">
                <h1 class="title">{name.clone()}</h1>
                <span class="muted small">{subline(&page, &assignment.assignment.name)}</span>
            </div>
        </div>
        <div class="stack g-4">
            <section class="card">
                <div class="card-head">
                    <div class="pop-wrap">
                        <button type="button" class="btn btn-sm picker" aria-haspopup="true" aria-expanded=move || picking.get().to_string()
                            on:click=move |_| picking.update(|p| *p = !*p)>
                            <span class="muted xs">"Submission shown"</span>
                            <span class="strong5">{shown_at}</span>
                            {page.counts.then(|| view! { <Icon name="star" small=true/> })}
                            <span class="chev-d"><Icon name="chev" small=true/></span>
                        </button>
                        {move || picking.get().then(|| view! {
                            <div class="menu pop-menu pick-menu" role="menu">
                                {picker_rows.iter().map(|s| {
                                    let on = s.id == id;
                                    let row = s.clone();
                                    view! {
                                        <button type="button" class="srow" class:on=on role="menuitemradio" aria-checked=on.to_string()
                                            on:click=move |_| pick.with_value(|p| p(&row))>
                                            <span class="stack grow">
                                                <span class="strong5 small">{when(&s.counted_at)}</span>
                                                <span class="row g-1 sb">
                                                    {s.counts.then(|| view! { <span class="badge b-accent"><Icon name="star" small=true/>"counts"</span> })}
                                                    {s.late.clone().map(|l| view! { <span class="badge b-warn">{format!("late {l}")}</span> })}
                                                    {(s.status == Some(pedagog_core::api::RunState::Error)).then(|| view! { <span class="badge b-fail">"Couldn’t be graded"</span> })}
                                                    {s.submitted_by.clone().map(|b| view! { <span class="faint" data-tip=format!("Sent for them by {b}")><Icon name="send" small=true/></span> })}
                                                </span>
                                            </span>
                                            <span class="num small tscore">{match (s.score, s.total) {
                                                (Some(a), Some(b)) => view! { <span class="strong">{num(a)}</span><span class="faint">{format!("/{}", num(b))}</span> }.into_any(),
                                                _ => view! { <span class="faint">"—"</span> }.into_any(),
                                            }}</span>
                                        </button>
                                    }
                                }).collect_view()}
                            </div>
                        })}
                    </div>
                    <span class="row g-2 nw">{badges}</span>
                    <span class="spacer"></span>
                    <span class="row g-1 nw acts">
                        {match (page.counts, page.activated_by.is_some()) {
                            (false, _) => Some(view! {
                                <button type="button" class="btn btn-sm btn-ghost icon-btn" data-tip="Make this submission count" aria-label="Make this submission count"
                                    on:click=move |_| if outdated { popup.set(Some(Pop::ActivateOutdated)) } else { act.with_value(|a| a("activate", None)) }>
                                    <Icon name="pin"/>
                                </button>
                            }.into_any()),
                            (true, true) => Some(view! {
                                <button type="button" class="btn btn-sm btn-ghost icon-btn" data-tip="Go back to the latest submission" aria-label="Go back to the latest submission"
                                    on:click=move |_| act.with_value(|a| a("deactivate", None))>
                                    <Icon name="undo"/>
                                </button>
                            }.into_any()),
                            (true, false) => None,
                        }}
                        <div class="pop-wrap">
                            <button type="button" class="btn btn-sm btn-ghost icon-btn" disabled=busy aria-haspopup="true" aria-expanded=move || menu.get().to_string()
                                data-tip=if busy { "Being graded now".to_owned() } else { format!("Regrade on build {}…", current.unwrap_or_default()) }
                                aria-label="Regrade" on:click=move |_| menu.update(|m| *m = !*m)>
                                <Icon name="refresh"/>
                            </button>
                            {move || menu.get().then(|| view! {
                                <div class="menu pop-menu sp-menu" role="menu">
                                    <span class="xs faint pad2">{regrade_head.clone()}</span>
                                    {[(Tell::Never, "Never"), (Tell::Changed, "If their results change"), (Tell::Always, "Always")].into_iter().map(|(t, l)| view! {
                                        <button type="button" class="menu-item" role="menuitem" on:click=move |_| act.with_value(|a| a("regrade", Some(t)))>
                                            <span>{l}</span>{(t == Tell::Changed).then(|| view! { <span class="xs faint">"default"</span> })}
                                        </button>
                                    }).collect_view()}
                                </div>
                            })}
                        </div>
                        <button type="button" class="btn btn-sm btn-ghost icon-btn" data-tip="Change counted time…" aria-label="Change counted time"
                            on:click=move |_| popup.set(Some(Pop::Retime))><Icon name="clock"/></button>
                        <a class="btn btn-sm btn-ghost icon-btn" href=download download="" data-tip="Download this submission (.zip)" aria-label="Download this submission"><Icon name="download"/></a>
                        <button type="button" class="btn btn-sm btn-ghost icon-btn" data-tip=format!("Submit for {first}…") aria-label=format!("Submit for {first}")
                            on:click=move |_| popup.set(Some(Pop::SubmitFor))><Icon name="upload"/></button>
                    </span>
                </div>
                <div class="card-pad info2">
                    <div class="stack g-2">
                        <dl class="kv">
                            <dt><Icon name="clock" small=true/>"Counts at"</dt>
                            <dd>{when(&page.counted_at)}{this.as_ref().and_then(|s| s.retimed_by.clone()).map(|b| view! { " "<span class="faint xs">{format!("changed by {b}")}</span> })}</dd>
                            <dt><Icon name="inbox" small=true/>"Arrived"</dt><dd>{when(&page.created_at)}</dd>
                            <dt><Icon name="user" small=true/>"Sent by"</dt>
                            <dd>{match page.submitted_by.clone() { Some(b) => view! { {b}" "<span class="faint">"for them"</span> }.into_any(), None => view! { {first.clone()} }.into_any() }}</dd>
                            <dt><Icon name="late" small=true/>"Late"</dt>
                            <dd>{match page.late.clone() { Some(l) => view! { <span class="c-warn">{l}</span> }.into_any(), None => view! { "On time" }.into_any() }}
                                {due.clone().map(|d| view! { <span class="faint">{format!(" · due {}", when(&d))}</span> })}</dd>
                            <OwnPolicy base=base.clone() email=page.email.clone()/>
                            {this.as_ref().map(|s| view! { <dt><Icon name="files" small=true/>"Files"</dt><dd>{format!("{} {} · {}", s.files, if s.files == 1 { "file" } else { "files" }, size(s.size_bytes))}</dd> })}
                            {run.as_ref().map(|r| view! {
                                <dt><Icon name="layers" small=true/>"Build"</dt>
                                <dd>{r.build}{r.outdated.then(|| view! { <span class="faint">{format!(" (current is {})", current.unwrap_or_default())}</span> })}</dd>
                            })}
                        </dl>
                        {match (&counting, page.counts, page.activated_by.is_some()) {
                            (Some(c), false, _) => Some(view! { <p class="small muted iconline"><Icon name="pin" small=true/>{format!("This one doesn’t count; {} does.", when(&c.counted_at))}</p> }.into_any()),
                            (_, true, true) => Some(view! { <p class="small muted">{format!("It counts until {first} submits something newer.")}</p> }.into_any()),
                            _ => None,
                        }}
                    </div>
                    {stages.filter(|s| s.len() == 4 && !busy).map(|s| {
                        let total = s[3].clone();
                        let seen = s[star].clone();
                        let first = first.clone();
                        view! {
                            <div class="stg-list">
                                <button type="button" class="stg stg-h" aria-expanded=move || stages_open.get().to_string() on:click=move |_| stages_open.update(|o| *o = !*o)>
                                    <span class="chev-r" class:rot=move || stages_open.get()><Icon name="chev" small=true/></span>
                                    <span class="small strong5">{move || if stages_open.get() { "Score by stage" } else { "Score" }}</span>
                                    {move || (!stages_open.get()).then(|| view! {
                                        <span class="pbar"><span style=format!("width: {}%", pct(total.score, total.total))></span></span>
                                        <span class="num strong small">{num(total.score)}<span class="faint" style="font-weight: 400">{format!("/{}", num(total.total))}</span></span>
                                    })}
                                </button>
                                {move || if stages_open.get() {
                                    s.iter().enumerate().map(|(i, x)| view! {
                                        <div class="stg" class:on=i == star tabindex="0" data-tip=lost_at(&stage_tests, i)>
                                            <span class="small">{(i == star).then(|| view! { <Icon name="star" small=true/>" " })}{STAGES[i]}
                                                {(i == 3).then(|| view! { <span class="xs faint">" · staff only"</span> })}
                                            </span>
                                            <span class="pbar"><span style=format!("width: {}%", pct(x.score, x.total))></span></span>
                                            <span class="num strong small">{num(x.score)}<span class="faint" style="font-weight: 400">{format!("/{}", num(x.total))}</span></span>
                                        </div>
                                    }).collect_view().into_any()
                                } else {
                                    view! { <span class="xs faint stg-note"><Icon name="star" small=true/>{format!(" {first} sees {} / {} now", num(seen.score), num(seen.total))}</span> }.into_any()
                                }}
                            </div>
                        }
                    })}
                </div>
            </section>
            {move || notice.get().map(|(said, u)| view! {
                <div class="alert alert-info" role="status">
                    <span class="ic" aria-hidden="true">"●"</span>
                    <div class="body"><span>{said}</span></div>
                    {u.map(|u| view! { <button class="btn btn-sm" type="button" on:click=move |_| { let u = u.clone(); undo.with_value(|f| f(u)) }>"Undo"</button> })}
                </div>
            })}
            {move || refused.get().map(|m| view! {
                <div class="alert alert-fail" role="alert"><span class="ic" aria-hidden="true">"✕"</span><div class="body"><Said text=m/></div></div>
            })}
            {regrading.then(|| view! {
                <div class="alert alert-info"><span class="ic" aria-hidden="true">"●"</span><div class="body">
                    <span class="strong">{format!("Regrading on build {}.", current.unwrap_or_default())}</span>
                    <span class="small">{format!("No score until it finishes; {first} sees that it’s being regraded.")}</span>
                </div></div>
            })}
            {page.earlier.clone().filter(|_| regrading).and_then(|e| e.stages.map(|s| (e.build, s))).map(|(b, s)| view! {
                <div class="card card-pad stack g-2">
                    <span class="small"><span class="strong">"Earlier results"</span>{format!(" · build {b}, outdated")}</span>
                    <dl class="kv">{s.into_iter().enumerate().map(|(i, x)| view! { <dt>{STAGES[i]}</dt><dd class="num">{format!("{} / {}", num(x.score), num(x.total))}</dd> }).collect_view()}</dl>
                </div>
            })}
            {(busy && !regrading).then(|| view! { <p class="small muted">"Being graded for the first time."</p> })}
            {failure.map(|(why, err, problems)| view! {
                <div class="alert alert-fail"><span class="ic" aria-hidden="true">"✕"</span><div class="body">
                    <span class="strong">{format!("Couldn’t be graded: {why}")}</span>
                    {err.map(|e| view! { <pre class="code small err-box">{e}</pre> })}
                    {problems.into_iter().map(problem_view).collect_view()}
                </div></div>
            })}
            <RunNotes notes=page.notes.clone() heading="Noted by the tests (the student sees this)"/>
            {(!tests.is_empty()).then(|| {
                let n = owed_n;
                view! {
                    <div class="tests">
                        <div class="tests-head">
                            <OpenAll tests=openable.clone()/>
                            <span>"Test "<span class="faint" style="font-weight: 400">{format!("· {passed} of {n} passed")}</span></span>
                            <span>"Result"</span><span style="text-align: right">"Points"</span>
                        </div>
                        {tests.clone().into_iter().zip(opened.clone()).map(|(t, o)| view! { <StaffTestView test=t open=o/> }).collect_view()}
                    </div>
                }
            })}
            {run_details(page.run_output.as_deref(), run.as_ref().and_then(|r| r.log_tail.as_deref())).map(|(output, log)| view! {
                <details class="card staff-card">
                    <summary class="card-head">
                        <span class="chev-r"><Icon name="chev" small=true/></span>
                        <span class="strong iconline"><Icon name="terminal"/>"Run details"</span>
                        <span class="xs faint">"what the tests printed, and how the grading run went"</span>
                    </summary>
                    <div class="card-pad stack g-3">
                        {output.map(|o| view! {
                            <div class="stack g-1"><span class="small strong">"Test runner output"</span><pre class="code small out">{o}</pre></div>
                        })}
                        {log.map(|l| view! {
                            <div class="stack g-1"><span class="small strong">"Grading log"</span><pre class="code small out">{l}</pre></div>
                        })}
                    </div>
                </details>
            })}
            <History path=format!("{base}/results/{}/history", String::from(js_sys::encode_uri_component(&page.email))) highest=page.highest/>
        </div>
    }
}

/// What the Run details card shows: the test runner's output and the grading
/// log, each only when it has something in it; none when both are empty.
fn run_details(
    output: Option<&str>,
    log: Option<&str>,
) -> Option<(Option<String>, Option<String>)> {
    let some = |t: Option<&str>| t.filter(|t| !t.trim().is_empty()).map(str::to_owned);
    match (some(output), some(log)) {
        (None, None) => None,
        both => Some(both),
    }
}

fn pct(score: f64, total: f64) -> f64 {
    if total > 0.0 {
        (score / total * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    }
}

/// Their own policy, when they have one (from the Policies tab's list).
#[component]
fn OwnPolicy(base: String, email: String) -> impl IntoView {
    let list = use_cached(
        {
            let base = base.clone();
            move || format!("{base}/policy/students")
        },
        Kind::Revalidate,
        |path| async move { crate::api::get::<Vec<pedagog_core::api::StudentPolicyView>>(&path).await },
    );
    // Names their runtime params, if they have any.
    let policy = use_cached(
        {
            let base = base.clone();
            move || format!("{base}/policy")
        },
        Kind::Revalidate,
        |path| async move { crate::api::get::<pedagog_core::api::PolicyShown>(&path).await },
    );
    move || {
        let params = policy
            .get()
            .and_then(Result::ok)
            .map(|p| p.params)
            .unwrap_or_default();
        list.get()
            .and_then(Result::ok)
            .and_then(|l| l.into_iter().find(|d| d.email == email))
            .map(|d| {
                view! {
                    <dt><Icon name="clock" small=true/>"Own policy"</dt>
                    <dd>{super::policies::own_line(&d, super::policies::said, &params)}" "
                        <A href=format!("{base}/policies") attr:class="small">"Policies tab"</A>
                    </dd>
                }
            })
    }
}

/// The History, read when it's opened.
#[component]
fn History(path: String, highest: bool) -> impl IntoView {
    let entries = use_cached(
        move || path.clone(),
        Kind::Revalidate,
        |path| async move { crate::api::get::<Vec<HistoryEntry>>(&path).await },
    );
    // Shown only when there's something in it (or it couldn't be read).
    move || {
        match entries.get() {
        None => None,
        Some(Ok(list)) if list.is_empty() => None,
        Some(Err(p)) => Some(history_card(view! { <Failed problem=p/> }.into_any())),
        Some(Ok(list)) => Some(history_card(
            view! {
                <ul class="hist-list">
                    {list.iter().map(|h| view! {
                        <li><span class="faint small">{crate::time::moment(&h.at).map_or(h.at.clone(), |m| m.text)}</span>" "<span class="small">{history_line(h, highest)}</span></li>
                    }).collect_view()}
                </ul>
            }
            .into_any(),
        )),
    }
    }
}

/// One of a run's problems: a line as text; a traceback (several lines) in a
/// code box that keeps them.
fn problem_view(p: String) -> AnyView {
    if p.contains('\n') {
        view! { <pre class="code small err-box">{p}</pre> }.into_any()
    } else {
        view! { <span class="small">{p}</span> }.into_any()
    }
}

fn history_card(body: AnyView) -> AnyView {
    view! {
        <details class="card staff-card">
            <summary class="card-head">
                <span class="chev-r"><Icon name="chev" small=true/></span>
                <span class="strong iconline"><Icon name="history"/>"History"</span>
                <span class="xs faint">"arrivals, counted-time changes, activations and regrades"</span>
            </summary>
            <div class="card-pad">{body}</div>
        </details>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_details_show_only_what_has_something_in_it() {
        assert_eq!(run_details(None, None), None);
        assert_eq!(
            run_details(Some(""), Some("  \n")),
            None,
            "blank is nothing"
        );
        assert_eq!(
            run_details(Some("collected 12 items"), Some("")),
            Some((Some("collected 12 items".into()), None))
        );
        assert_eq!(
            run_details(None, Some("pod exited 0")),
            Some((None, Some("pod exited 0".into())))
        );
    }

    fn entry(kind: &str, actor: Option<&str>, details: serde_json::Value) -> HistoryEntry {
        HistoryEntry {
            at: "2026-10-21T14:00:00Z".into(),
            actor: actor.map(str::to_owned),
            kind: kind.into(),
            submission: Some(12),
            details,
        }
    }

    #[test]
    fn history_reads_as_sentences() {
        let null = serde_json::Value::Null;
        assert_eq!(
            history_line(&entry("arrived", None, null.clone()), false),
            "#12 arrived"
        );
        assert_eq!(
            history_line(&entry("arrived", Some("ta@x"), null.clone()), false),
            "#12 sent for them by ta@x"
        );
        assert_eq!(
            history_line(&entry("activated", Some("ta@x"), null.clone()), false),
            "ta@x made #12 count"
        );
        assert_eq!(
            history_line(
                &entry(
                    "activated",
                    Some("ta@x"),
                    serde_json::json!({"via": "undo"})
                ),
                false
            ),
            "ta@x undid an activation: #12 counts again"
        );
        assert_eq!(
            history_line(
                &entry(
                    "regraded",
                    None,
                    serde_json::json!({
                        "build": 15, "before_score": 7.0, "before_total": 10.0, "score": 9.5, "total": 10.0
                    })
                ),
                false
            ),
            "#12 regraded on build 15: 7/10 → 9.5/10"
        );
        assert_eq!(
            history_line(
                &entry(
                    "deactivated",
                    Some("ta@x"),
                    serde_json::json!({"via": "undo"})
                ),
                false
            ),
            "ta@x undid an activation: the latest submission counts again"
        );
        assert_eq!(
            history_line(&entry("deactivated", Some("ta@x"), null.clone()), true),
            "ta@x went back to the highest-scoring submission"
        );
        assert_eq!(
            history_line(
                &entry("activation_ended", None, serde_json::json!({"ended": 9})),
                false
            ),
            "#12 arrived, so #9 stopped counting"
        );
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use leptos_router::components::Router;
    use pedagog_core::api::{
        AssignmentCounts, DatesView, PartShown, StaffAssignment, StaffRun, StaffVisibility,
        StageScore, SubmitRules, Window,
    };
    use pedagog_core::view::{ShownTest, Stage};
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::staff::student_popups::{Pop, StudentPopups};
    use crate::testing::{all, mount, text, until};

    wasm_bindgen_test_configure!(run_in_browser);

    fn part(value: Visibility, shown: bool) -> PartShown {
        PartShown {
            value,
            shown,
            why: "because".into(),
        }
    }

    fn test(name: &str, status: Status, error: &str, sanitized: &str) -> StaffTest {
        let score = if status == Status::Pass { 2.0 } else { 0.0 };
        StaffTest {
            name: name.into(),
            node: format!("tests/test_ll.py::{name}"),
            id: Some(name.into()),
            status,
            score,
            max: 2.0,
            visibility: StaffVisibility {
                score: part(Visibility::Visible, true),
                feedback: part(Visibility::Visible, true),
                stdout: part(Visibility::Visible, true),
                error: part(Visibility::AfterPublish, false),
                name: part(Visibility::Visible, true),
            },
            items: vec![],
            feedback: String::new(),
            stdout: String::new(),
            error: error.into(),
            trace: String::new(),
            error_sanitized: sanitized.into(),
            students_get: (!error.is_empty()).then(|| {
                if sanitized.is_empty() {
                    "raw"
                } else {
                    "sanitized"
                }
                .into()
            }),
            shown: ShownTest {
                name: name.into(),
                number: None,
                status,
                score,
                max: 2.0,
                extra_credit: None,
                feedback: None,
                stdout: None,
                error: (!error.is_empty()).then(|| error.into()),
                error_sanitized: !sanitized.is_empty(),
                withheld: None,
            },
        }
    }

    fn student() -> StaffStudentPage {
        StaffStudentPage {
            user: 2,
            email: "l.nguyen@ufl.edu".into(),
            name: "Nguyen, Linh".into(),
            role: "student".into(),
            submission: 7,
            counts: true,
            activated_by: None,
            counted_at: "2026-10-20T22:00:00Z".into(),
            created_at: "2026-10-20T22:00:00Z".into(),
            submitted_by: None,
            late: None,
            run: Some(StaffRun {
                id: 1,
                status: "graded".into(),
                error_kind: None,
                error: None,
                problems: vec![],
                log_tail: Some("run 1 start".into()),
                build: 14,
                outdated: false,
                regrade: false,
            }),
            current_build: Some(14),
            earlier: None,
            run_output: Some("collected 3 items".into()),
            run_output_sanitized: None,
            notes: vec![
                "Your module _golden was ignored because a test helper has that name.".into(),
            ],
            warnings: vec![],
            stages: Some(
                Stage::ALL
                    .iter()
                    .enumerate()
                    .map(|(i, s)| StageScore {
                        stage: *s,
                        score: 2.0,
                        total: 6.0,
                        passed: 1,
                        tests: 3,
                        student_sees: i == 0,
                    })
                    .collect(),
            ),
            student_is_told: None,
            tests: Some(vec![
                test("push", Status::Pass, "", ""),
                test(
                    "pop",
                    Status::Fail,
                    "AssertionError: assert 3 == 4\ntest source",
                    "linked_list.py:9: AssertionError",
                ),
                test("len", Status::Fail, "IndexError", ""),
            ]),
            rules: Some(SubmitRules {
                required: vec!["linked_list.py".into()],
                max_bytes: Some(1 << 20),
                unpack_archives: true,
                strip_wrapper: true,
            }),
            highest: false,
            attempts: None,
        }
    }

    fn assignment() -> StaffAssignmentPage {
        StaffAssignmentPage {
            course: "c".into(),
            assignment: StaffAssignment {
                slug: "ll".into(),
                name: "Linked lists".into(),
                dates: DatesView {
                    open: None,
                    due: Some("2026-10-20T23:59:00Z".into()),
                    late_due: Some("2099-01-01T00:00:00Z".into()),
                },
                window: Window::Open,
                status: "open".into(),
                current_build: Some(14),
                latest_build: None,
                counts: AssignmentCounts::default(),
            },
            current_since: None,
            released_at: None,
            students_see_raw_errors: false,
            builds: vec![],
        }
    }

    fn click(root: &web_sys::HtmlElement, css: &str) {
        root.query_selector(css)
            .unwrap()
            .unwrap_or_else(|| panic!("no {css}"))
            .unchecked_into::<web_sys::HtmlElement>()
            .click();
    }

    fn page() -> web_sys::HtmlElement {
        mount(|| {
            view! {
                <Router>
                    <Page page=student() subs=vec![] assignment=assignment() base="/courses/c/assignments/ll".into() course="c".into()
                        popup=RwSignal::new(None) notice=RwSignal::new(None) refused=RwSignal::new(None) refresh=|| ()/>
                </Router>
            }
        })
    }

    #[wasm_bindgen_test]
    async fn tests_open_only_with_something_in_them() {
        let page = page();
        until("the tests", || all(&page, "details.test[open]").len() == 2).await;
        assert_eq!(
            all(&page, ".test.flat").len(),
            1,
            "push passed with nothing to show"
        );
        assert_eq!(all(&page, "details.test").len(), 2);
        assert_eq!(
            all(&page, "details.test[open]").len(),
            2,
            "the failures open"
        );
        let pop = text(&page, "details.test:nth-of-type(1) .test-body");
        assert!(
            pop.contains("The error the student sees") && pop.contains("shown on release"),
            "{pop}"
        );
        assert!(
            pop.contains("The raw error") && pop.contains("staff only"),
            "{pop}"
        );
        assert!(text(&page, ".tests-head").contains("1 of 3 passed"));
    }

    #[wasm_bindgen_test]
    async fn the_runs_notes_say_the_student_sees_them() {
        let page = page();
        until("the notes", || !all(&page, ".run-notes").is_empty()).await;
        assert_eq!(
            text(&page, ".run-notes .body"),
            "Noted by the tests (the student sees this)\
             Your module _golden was ignored because a test helper has that name."
        );
    }

    #[wasm_bindgen_test]
    async fn one_button_closes_and_opens_every_test() {
        let page = page();
        until("the button", || {
            page.query_selector(".hbtn").unwrap().is_some()
        })
        .await;
        click(&page, ".hbtn");
        until("closed all", || all(&page, "details.test[open]").is_empty()).await;
        assert!(all(&page, "details.test[open]").is_empty(), "closed all");
        assert_eq!(
            page.query_selector(".hbtn")
                .unwrap()
                .unwrap()
                .get_attribute("aria-label")
                .unwrap(),
            "Open all"
        );
        click(&page, ".hbtn");
        until("opened all", || all(&page, "details.test[open]").len() == 2).await;
        assert_eq!(all(&page, "details.test[open]").len(), 2, "opened all");
    }

    #[wasm_bindgen_test]
    async fn the_score_opens_into_stages_with_what_was_lost() {
        let page = page();
        let sees = || {
            text(&page, ".stg-note").contains("Linh sees 2 / 6 now")
                || text(&page, ".stg-note").contains("Nguyen sees 2 / 6 now")
        };
        until("what they see", sees).await;
        assert!(sees());
        click(&page, ".stg-h");
        until("the stages", || all(&page, ".stg:not(.stg-h)").len() == 4).await;
        let rows = all(&page, ".stg:not(.stg-h)");
        assert_eq!(rows.len(), 4);
        assert_eq!(
            rows[0].get_attribute("data-tip").unwrap(),
            "Lost here: pop −2, len −2"
        );
        assert_eq!(
            rows[1].get_attribute("data-tip").unwrap(),
            "Nothing lost in this stage"
        );
    }

    #[wasm_bindgen_test]
    async fn submitting_for_them_past_their_attempts_asks_to_go_over() {
        let popup = mount(|| {
            let page = StaffStudentPage {
                attempts: Some(pedagog_core::api::Attempts { used: 3, limit: 3 }),
                ..student()
            };
            view! {
                <StudentPopups which=Pop::SubmitFor page=page subs=vec![] base="/courses/c/assignments/ll".into() course="c".into()
                    due=None late_due=None close=|| () done=|| ()/>
            }
        });
        until("the attempts warning", || {
            !text(&popup, ".over-limit").is_empty()
        })
        .await;
        assert!(text(&popup, ".over-limit").contains("This would be attempt 4 of their 3."));
        assert!(text(&popup, ".over-limit").contains("Go over their limit"));
        let over = &all(&popup, ".over-limit input[type=checkbox]")[0];
        assert!(!over.unchecked_ref::<web_sys::HtmlInputElement>().checked());

        // Not one of their attempts: nothing to go over.
        all(&popup, ".dialog-b input[type=checkbox]")[0]
            .unchecked_ref::<web_sys::HtmlElement>()
            .click();
        until("the warning gone", || all(&popup, ".over-limit").is_empty()).await;
        assert!(all(&popup, ".over-limit").is_empty());

        let room = mount(|| {
            let page = StaffStudentPage {
                attempts: Some(pedagog_core::api::Attempts { used: 1, limit: 3 }),
                ..student()
            };
            view! {
                <StudentPopups which=Pop::SubmitFor page=page subs=vec![] base="/courses/c/assignments/ll".into() course="c".into()
                    due=None late_due=None close=|| () done=|| ()/>
            }
        });
        until("the popup", || !all(&room, ".dialog-b").is_empty()).await;
        assert!(all(&room, ".over-limit").is_empty(), "attempts left");
    }

    #[wasm_bindgen_test]
    async fn submitting_for_them_offers_due_and_late_until_but_not_the_future() {
        let popup = mount(|| {
            view! {
                <StudentPopups which=Pop::SubmitFor page=student() subs=vec![] base="/courses/c/assignments/ll".into() course="c".into()
                    due=Some("2026-10-20T23:59:00Z".into()) late_due=Some("2099-01-01T00:00:00Z".into()) close=|| () done=|| ()/>
            }
        });
        until("the popup", || !all(&popup, ".dialog-b").is_empty()).await;
        assert!(text(&popup, ".dialog-b").contains("must include linked_list.py"));
        assert!(text(&popup, ".dialog-b").contains("Count toward their attempts"));
        let ticks = all(&popup, ".dialog-b input[type=checkbox]");
        assert_eq!(ticks.len(), 1);
        assert!(
            ticks[0]
                .unchecked_ref::<web_sys::HtmlInputElement>()
                .checked(),
            "it uses one of their attempts by default"
        );
        let send = popup
            .query_selector(".dialog-f .btn-primary")
            .unwrap()
            .unwrap();
        assert!(send.has_attribute("disabled"), "nothing picked yet");
        let radios = all(&popup, "input[name=sf-at]");
        radios
            .last()
            .unwrap()
            .unchecked_ref::<web_sys::HtmlElement>()
            .click();
        until("the deadline chips", || all(&popup, ".chipbtn").len() == 2).await;
        let chips = all(&popup, ".chipbtn");
        assert_eq!(chips.len(), 2);
        assert!(
            !chips[0].has_attribute("disabled"),
            "the deadline has passed"
        );
        assert!(
            chips[1].has_attribute("disabled"),
            "late until is still ahead"
        );
        chips[0].unchecked_ref::<web_sys::HtmlElement>().click();
        let input = || -> Option<web_sys::HtmlInputElement> {
            Some(
                popup
                    .query_selector("input[type=datetime-local]")
                    .unwrap()?
                    .unchecked_into(),
            )
        };
        until("the due date filled in", || {
            input().map(|i| i.value()) == crate::time::to_input("2026-10-20T23:59:00Z")
        })
        .await;
        let input = input().unwrap();
        assert_eq!(
            Some(input.value()),
            crate::time::to_input("2026-10-20T23:59:00Z")
        );
    }
}
