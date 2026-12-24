//! The Results tab: the class grouped by what needs a look (or as one list),
//! searched, sorted and filtered in the browser, with a peek at the selected
//! student beside it (inline under the row on narrow screens).

use std::collections::{HashMap, HashSet};

use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::{use_params_map, use_query_map};
use pedagog_core::api::{ResultRow, ResultsPage, StaffAssignmentPage};
use pedagog_core::view::Stage;

use super::live::{Batch, Refetch, batched, merge, plan};
use super::peek::Peek;
use super::results_popups::{Popup, Popups};
use super::table::{Category, SortBy, View, arrange, display_name, score, spread};
use crate::cache::{Kind, invalidate, use_cached};
use crate::components::icons::Icon;
use crate::components::{Failed, Loading};
use crate::shell::Shell;

pub const STAGES: [&str; 4] = [
    "Visible now",
    "After deadline",
    "After release",
    "Everything",
];
const PAGE: usize = 50;

/// Which toolbar menu is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Menu {
    Sort,
    Score,
    Filter,
    Who,
}

/// What the rows and the peek share.
#[derive(Clone, Copy)]
pub struct Ctx {
    pub selected: RwSignal<Option<i64>>,
    pub view: RwSignal<View>,
    pub flat: RwSignal<bool>,
    /// The stage students see now.
    pub star: Signal<usize>,
    pub course: StoredValue<String>,
    pub base: StoredValue<String>,
    /// Narrow screens show the peek under the row instead of beside the list.
    pub narrow: RwSignal<bool>,
}

fn is_narrow() -> bool {
    web_sys::window()
        .and_then(|w| w.match_media("(max-width: 900px)").ok().flatten())
        .is_some_and(|m| m.matches())
}

/// The route: `/courses/:course/assignments/:assignment/results`.
#[component]
pub fn Results() -> impl IntoView {
    let params = use_params_map();
    let query = use_query_map();
    let course = Signal::derive(move || params.with(|p| p.get("course").unwrap_or_default()));
    let slug = Signal::derive(move || params.with(|p| p.get("assignment").unwrap_or_default()));
    let base = move || format!("/courses/{}/assignments/{}", course.get(), slug.get());
    let dropped = RwSignal::new(false);
    let staff = RwSignal::new(false);
    let key = move || {
        format!(
            "{}/results{}",
            base(),
            who_query(dropped.get(), staff.get(), false)
        )
    };
    let page = use_cached(key, Kind::Revalidate, |path| async move {
        crate::api::get::<ResultsPage>(&path).await
    });
    let assignment = use_cached(base, Kind::Revalidate, |path| async move {
        crate::api::get::<StaffAssignmentPage>(&path).await
    });
    let refresh = move || invalidate(&format!("{}/results", base()));
    // The table shown: each fetch replaces it; live updates patch it in between.
    let live = RwSignal::new(None::<ResultsPage>);
    Effect::new(move || {
        if let Some(Ok(p)) = page.get() {
            live.set(Some(p));
        }
    });
    let flush = move |b: Batch| {
        let asked = match live.with_untracked(|l| l.as_ref().map(|p| plan(&b, &p.rows))) {
            Some(Refetch::Rows(ids)) => ids,
            Some(Refetch::All) => return refresh(),
            _ => return,
        };
        let who =
            who_query(dropped.get_untracked(), staff.get_untracked(), false).replace('?', "&");
        let ids: Vec<String> = asked.iter().map(i64::to_string).collect();
        let path = format!("{}/results?users={}{who}", base(), ids.join(","));
        leptos::task::spawn_local(async move {
            match crate::api::get::<ResultsPage>(&path).await {
                Ok(fresh) => live.update(|l| {
                    if let Some(p) = l {
                        merge(p, &asked, fresh);
                    }
                }),
                Err(_) => refresh(),
            }
        });
    };
    Effect::new(move || {
        crate::events::watch(course.get(), slug.get(), batched(flush), refresh);
    });
    // Rebuilt only when what's shown changes kind, not on every update.
    let shape = Memo::new(move |_| {
        live.with(|l| {
            l.as_ref().map(|p| {
                (
                    p.rows.iter().all(|r| r.submission.is_none()) && !dropped.get() && !staff.get(),
                    p.students,
                )
            })
        })
    });
    let failed = Memo::new(move |_| match page.get() {
        Some(Err(p)) => Some(p),
        _ => None,
    });
    let title = move || match assignment.get() {
        Some(Ok(a)) => a.assignment.name,
        _ => slug.get(),
    };
    // From the overview's cards: open just that category.
    let only = StoredValue::new(query.with_untracked(|q| q.get("show")));
    view! {
        <Shell course=course>
            <nav class="crumbs" aria-label="Breadcrumb">
                <A href=move || format!("/courses/{}", course.get())>"Assignments"</A>
                <span aria-hidden="true">"/"</span>
                <A href=base>{title}</A>
                <span aria-hidden="true">"/"</span>
                <span aria-current="page">"Results"</span>
            </nav>
            <div class="page-head" style="margin-bottom: 16px"><h1 class="title">{title}</h1></div>
            <nav class="tabs" aria-label="Assignment">
                <A href=base exact=true attr:class="tab">"Overview"</A>
                <A href=move || format!("{}/results", base()) attr:class="tab" attr:aria-current="page">
                    "Results "
                    <span class="count">{move || live.with(|l| l.as_ref().map(|p| p.submitted.to_string()).unwrap_or_default())}</span>
                </A>
                <A href=move || format!("{}/policies", base()) attr:class="tab">"Policies"</A>
            </nav>
            {move || match (shape.get(), failed.get()) {
                (None, Some(p)) => view! {
                    <Failed problem=p/>
                    <button class="btn btn-sm" type="button" style="margin-top: 12px" on:click=move |_| refresh()>"Try again"</button>
                }.into_any(),
                (None, None) => view! { <Loading rows=6/> }.into_any(),
                (Some((true, students)), _) => view! {
                    <div class="card"><div class="empty">
                        <span class="strong">"Nobody has submitted yet"</span>
                        <span class="small muted">{format!("{students} students can submit.")}</span>
                    </div></div>
                }.into_any(),
                (Some((false, _)), _) => view! {
                    <Table live=live course=course.get_untracked() base=base() dropped=dropped staff=staff only=only.get_value() refresh=refresh/>
                }.into_any(),
            }}
        </Shell>
    }
}

/// `?dropped=true&staff=true&tests=true`, as far as asked.
pub fn who_query(dropped: bool, staff: bool, tests: bool) -> String {
    let q: Vec<&str> = [
        (dropped, "dropped=true"),
        (staff, "staff=true"),
        (tests, "tests=true"),
    ]
    .into_iter()
    .filter_map(|(on, s)| on.then_some(s))
    .collect();
    if q.is_empty() {
        String::new()
    } else {
        format!("?{}", q.join("&"))
    }
}

/// The categories open at first: all, or the one a card linked to.
fn opened(only: Option<&str>) -> HashSet<Category> {
    match only {
        Some("outdated") => [Category::Outdated].into(),
        Some("failed") => [Category::Failed].into(),
        Some("grading") => [Category::Grading].into(),
        _ => [
            Category::Failed,
            Category::Outdated,
            Category::Grading,
            Category::Graded,
            Category::NotSubmitted,
        ]
        .into(),
    }
}

/// The average graded score at a stage, out of its total.
pub fn average(rows: &[ResultRow], stage: usize) -> Option<(f64, f64)> {
    let graded: Vec<(f64, f64)> = rows
        .iter()
        .filter(|r| Category::of(r) == Category::Graded)
        .filter_map(|r| score(r, stage))
        .collect();
    let n = graded.len() as f64;
    (!graded.is_empty()).then(|| {
        let mean = graded.iter().map(|g| g.0).sum::<f64>() / n;
        ((mean * 10.0).round() / 10.0, graded[0].1)
    })
}

#[component]
fn Table(
    live: RwSignal<Option<ResultsPage>>,
    course: String,
    base: String,
    dropped: RwSignal<bool>,
    staff: RwSignal<bool>,
    only: Option<String>,
    refresh: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let star = Signal::derive(move || {
        live.with(|l| {
            l.as_ref()
                .and_then(|p| Stage::ALL.iter().position(|s| *s == p.student_stage))
                .unwrap_or(0)
        })
    });
    let ctx = Ctx {
        selected: RwSignal::new(None),
        view: RwSignal::new(View::default()),
        flat: RwSignal::new(false),
        star,
        course: StoredValue::new(course),
        base: StoredValue::new(base),
        narrow: RwSignal::new(is_narrow()),
    };
    let resized = window_event_listener(leptos::ev::resize, move |_| ctx.narrow.set(is_narrow()));
    on_cleanup(move || resized.remove());
    let v = ctx.view;
    let flat = ctx.flat;
    let stat = move |f: fn(&ResultsPage) -> i64| live.with(|l| l.as_ref().map_or(0, f));
    let menu = RwSignal::new(None::<Menu>);
    let popup = RwSignal::new(None::<Popup>);
    let open = RwSignal::new(opened(only.as_deref()));
    let look_open = RwSignal::new(true);
    let shown_per: RwSignal<HashMap<Option<Category>, usize>> = RwSignal::new(HashMap::new());

    let sorted = Memo::new(move |_| {
        let view = v.get();
        live.with(|l| {
            l.as_ref()
                .map(|p| {
                    arrange(&p.rows, &view)
                        .into_iter()
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    // While the pointer is over the list, rows update in place but keep their
    // places; they move when it leaves (or the view changes).
    let frozen = RwSignal::new(None::<(View, Vec<(i64, Category)>)>);
    let layout = move || {
        sorted.with(|a| {
            a.iter()
                .map(|r| (r.user, Category::of(r)))
                .collect::<Vec<_>>()
        })
    };
    let arranged = Memo::new(move |_| {
        let view = v.get();
        match frozen.get().filter(|(at, _)| *at == view) {
            Some((_, order)) => live.with(|l| {
                let by: HashMap<i64, &ResultRow> = l
                    .iter()
                    .flat_map(|p| &p.rows)
                    .map(|r| (r.user, r))
                    .collect();
                order
                    .iter()
                    .filter_map(|(u, c)| by.get(u).map(|r| ((*r).clone(), *c)))
                    .collect::<Vec<_>>()
            }),
            None => sorted.with(|a| a.iter().map(|r| (r.clone(), Category::of(r))).collect()),
        }
    });
    let avg = move || {
        let stage = v.with(|v| v.stage);
        match sorted.with(|a| average(a, stage)) {
            Some((s, t)) => format!("{s} / {t}"),
            None => "—".to_owned(),
        }
    };
    let chart = move || {
        let stage = v.with(|v| v.stage);
        let bins = sorted.with(|a| spread(&a.iter().collect::<Vec<_>>(), stage));
        let most = bins.iter().copied().max().unwrap_or(0).max(1) as f64;
        let total = sorted.with(|a| average(a, stage)).map_or(0.0, |(_, t)| t);
        let bin = |i: usize| num((total * i as f64 / 10.0).round());
        view! {
            <svg viewBox="0 0 184 40" class="hist" role="img" aria-label="Spread of scores">
                {bins.iter().enumerate().map(|(i, b)| {
                    let h = (28.0 * *b as f64 / most).max(1.0);
                    view! { <rect x=(i * 16 + 12).to_string() y=(30.0 - h).to_string() width="13" height=h.to_string() rx="1.5" class="bar"><title>{format!("{}–{}: {b} students", bin(i), bin(i + 1))}</title></rect> }
                }).collect_view()}
                <text x="12" y="39" class="tl">"0"</text>
                <text x="171" y="39" class="tl" text-anchor="end">{num(total)}</text>
            </svg>
        }
    };
    let toggle =
        move |m: Menu| menu.update(|open| *open = if *open == Some(m) { None } else { Some(m) });
    let more = move |key: Option<Category>, left: usize| {
        view! {
            <button class="btn btn-sm btn-ghost more" type="button"
                on:click=move |_| shown_per.update(|m| *m.entry(key).or_insert(1) += 1)>
                {format!("Show {} more ({left} left)", left.min(PAGE))}
            </button>
        }
    };
    let limit =
        move |key: Option<Category>| shown_per.with(|m| m.get(&key).copied().unwrap_or(1)) * PAGE;
    let outdated_n = move || stat(|p| p.outdated);
    let regrade = move || {
        let outdated_n = outdated_n();
        let current = live.with_untracked(|l| l.as_ref().and_then(|p| p.current_build));
        view! {
            <button class="btn btn-sm btn-ghost icon-btn mini" type="button"
                data-tip=match current { Some(b) => format!("Regrade the {outdated_n} outdated on build {b}"), None => format!("Regrade the {outdated_n} outdated") }
                aria-label=format!("Regrade the {outdated_n} outdated") on:click=move |_| popup.set(Some(Popup::RegradeOutdated))>
                <Icon name="refresh"/>
            </button>
        }
    };
    let count = move |cat: Category| arranged.with(|a| a.iter().filter(|r| r.1 == cat).count());
    // A group with no rows (after the search and filters) isn't shown.
    let list = move |cat: Category, label: &'static str, icon: &'static str, sub: bool| {
        move || {
            (count(cat) > 0).then(|| {
            let all = arranged.with(|a| a.iter().filter(|r| r.1 == cat).map(|r| r.0.clone()).collect::<Vec<_>>());
            view! {
                <section class=if sub { "subsec" } else { "grp" }>
                    <div class=if sub { "ghead sub" } else { "ghead" }>
                        <button type="button" class="gtoggle" aria-expanded=move || open.with(|o| o.contains(&cat)).to_string()
                            on:click=move |_| open.update(|o| { if !o.remove(&cat) { o.insert(cat); } })>
                            <Icon name="chev"/><Icon name=icon/><span>{label}</span><span class="count num">{all.len()}</span>
                        </button>
                        {(cat == Category::Outdated && outdated_n() > 0).then(regrade)}
                    </div>
                    {move || open.with(|o| o.contains(&cat)).then(|| {
                        let left = all.len().saturating_sub(limit(Some(cat)));
                        view! {
                            <div class="gbody">
                                {all.iter().take(limit(Some(cat))).cloned().map(|r| view! { <Row r=r ctx=ctx/> }).collect_view()}
                                {(left > 0).then(|| more(Some(cat), left))}
                            </div>
                        }
                    })}
                </section>
            }
        })
        }
    };

    let selected_row = move || {
        ctx.selected.get().and_then(|id| {
            live.with(|l| {
                l.iter()
                    .flat_map(|p| &p.rows)
                    .find(|r| r.user == id)
                    .cloned()
            })
        })
    };
    let only_said = move || {
        v.with(|v| {
            [
                (v.only_late, "late"),
                (v.only_activated, "activated"),
                (v.only_sent, "sent for them"),
            ]
            .into_iter()
            .filter_map(|(on, s)| on.then_some(s))
            .collect::<Vec<_>>()
        })
    };
    view! {
        <div class="tri-top" on:click=move |_| menu.set(None)>
            <div class="stack g-2">
                <span class="strong num">{move || format!("{} of {} submitted · average ", stat(|p| p.submitted as i64), stat(|p| p.students as i64))}{avg}{move || format!(" ({})", STAGES[v.with(|v| v.stage)].to_lowercase())}</span>
                <span class="small muted">{move || format!("★ Students currently see the “{}” score.", STAGES[star.get()])}</span>
            </div>
            {chart}
        </div>
        <div class="toolbar rtools">
            <div class="search">
                <Icon name="search"/>
                <input class="input" type="search" placeholder="Search name or email" aria-label="Search students"
                    prop:value=move || v.with(|v| v.search.clone())
                    on:input=move |e| v.update(|v| v.search = event_target_value(&e))/>
            </div>
            <button type="button" class="btn btn-sm btn-ghost icon-btn"
                data-tip=move || if flat.get() { "One list · click to group by what needs a look" } else { "Grouped · click for one list of everyone" }
                aria-label=move || if flat.get() { "Switch to grouped" } else { "Switch to one list" }
                on:click=move |_| flat.update(|f| *f = !*f)>
                {move || if flat.get() { view! { <Icon name="rows"/> } } else { view! { <Icon name="layers"/> } }}
            </button>
            <div class="pop-wrap">
                <button type="button" class="btn btn-sm btn-ghost icon-btn" class:is-on=move || v.with(|v| v.sort != SortBy::Name || v.reverse)
                    data-tip=move || v.with(|v| { let (a, b) = v.sort.orders(); format!("Sort: {}, {}", v.sort.label().to_lowercase(), if v.reverse { b } else { a }) })
                    aria-label="Sort" aria-haspopup="true" aria-expanded=move || (menu.get() == Some(Menu::Sort)).to_string() on:click=move |_| toggle(Menu::Sort)>
                    <Icon name="sort"/>
                </button>
                {move || (menu.get() == Some(Menu::Sort)).then(|| view! {
                    <div class="menu pop-menu sp-menu" role="menu">
                        <span class="xs faint pad2">{move || if flat.get() { "Sort the list by" } else { "Sort every category by" }}</span>
                        {SortBy::ALL.iter().map(|&s| view! {
                            <button type="button" class="menu-item" class:is-active=move || v.with(|v| v.sort == s) role="menuitemradio"
                                aria-checked=move || v.with(|v| v.sort == s).to_string()
                                on:click=move |_| { v.update(|v| { if v.sort != s { v.reverse = false; } v.sort = s; }); menu.set(None); }>
                                <span class="stack"><span class="strong5">{s.label()}</span><span class="xs faint">{s.orders().0}</span></span>
                                {move || v.with(|v| v.sort == s).then(|| view! { <Icon name="check"/> })}
                            </button>
                        }).collect_view()}
                        <div class="menu-sep"></div>
                        <button type="button" class="menu-item" on:click=move |_| { v.update(|v| v.reverse = !v.reverse); menu.set(None); }>
                            <span>{move || v.with(|v| { let (a, b) = v.sort.orders(); format!("Reverse: {}", if v.reverse { a } else { b }) })}</span>
                        </button>
                    </div>
                })}
            </div>
            <div class="pop-wrap">
                <button type="button" class="btn btn-sm btn-ghost icon-btn" class:is-on=move || v.with(|v| v.stage != 3)
                    data-tip=move || format!("Score shown: {}", STAGES[v.with(|v| v.stage)].to_lowercase())
                    aria-label="Score shown" aria-haspopup="true" aria-expanded=move || (menu.get() == Some(Menu::Score)).to_string() on:click=move |_| toggle(Menu::Score)>
                    <Icon name="gauge"/>
                </button>
                {move || (menu.get() == Some(Menu::Score)).then(|| view! {
                    <div class="menu pop-menu sp-menu" role="menu">
                        <span class="xs faint pad2">"The score the bars, sort and chart use"</span>
                        {(0..4).map(|i| view! {
                            <button type="button" class="menu-item" class:is-active=move || v.with(|v| v.stage == i) role="menuitemradio"
                                aria-checked=move || v.with(|v| v.stage == i).to_string()
                                on:click=move |_| { v.update(|v| v.stage = i); menu.set(None); }>
                                <span class="stack"><span class="strong5">{STAGES[i]}</span>{move || (i == star.get()).then(|| view! { <span class="xs faint">"★ what students see now"</span> })}</span>
                                {move || v.with(|v| v.stage == i).then(|| view! { <Icon name="check"/> })}
                            </button>
                        }).collect_view()}
                    </div>
                })}
            </div>
            <div class="pop-wrap">
                <button type="button" class="btn btn-sm btn-ghost icon-btn" class:is-on=move || !only_said().is_empty()
                    data-tip=move || { let o = only_said(); if o.is_empty() { "Filter".to_owned() } else { format!("Filtered: only {}", o.join(", ")) } }
                    aria-label="Filter" aria-haspopup="true" aria-expanded=move || (menu.get() == Some(Menu::Filter)).to_string() on:click=move |_| toggle(Menu::Filter)>
                    <Icon name="filter"/>
                    {move || { let n = only_said().len(); (n > 0).then(|| view! { <span class="dot">{n}</span> }) }}
                </button>
                {move || (menu.get() == Some(Menu::Filter)).then(|| view! {
                    <div class="menu pop-menu" role="group" aria-label="Only show">
                        <span class="xs faint">"Only show"</span>
                        <label class="check small"><input type="checkbox" prop:checked=move || v.with(|v| v.only_late) on:change=move |e| v.update(|v| v.only_late = event_target_checked(&e))/><span>"Late submissions"</span></label>
                        <label class="check small"><input type="checkbox" prop:checked=move || v.with(|v| v.only_activated) on:change=move |e| v.update(|v| v.only_activated = event_target_checked(&e))/><span>"Activated by staff"</span></label>
                        <label class="check small"><input type="checkbox" prop:checked=move || v.with(|v| v.only_sent) on:change=move |e| v.update(|v| v.only_sent = event_target_checked(&e))/><span>"Sent for them by staff"</span></label>
                    </div>
                })}
            </div>
            <div class="pop-wrap">
                <button type="button" class="btn btn-sm btn-ghost icon-btn" class:is-on=move || dropped.get() || staff.get()
                    data-tip=move || who_said(dropped.get(), staff.get())
                    aria-label="Who’s shown" aria-haspopup="true" aria-expanded=move || (menu.get() == Some(Menu::Who)).to_string() on:click=move |_| toggle(Menu::Who)>
                    {move || if dropped.get() || staff.get() { view! { <Icon name="eye"/> } } else { view! { <Icon name="eyeoff"/> } }}
                </button>
                {move || (menu.get() == Some(Menu::Who)).then(|| view! {
                    <div class="menu pop-menu" role="group" aria-label="Also show">
                        <span class="xs faint">"Also show"</span>
                        <label class="check small"><input type="checkbox" prop:checked=move || dropped.get() on:change=move |e| dropped.set(event_target_checked(&e))/><span>"Dropped students"</span></label>
                        <label class="check small"><input type="checkbox" prop:checked=move || staff.get() on:change=move |e| staff.set(event_target_checked(&e))/><span>"Staff submissions"</span></label>
                    </div>
                })}
            </div>
            <button type="button" class="btn btn-sm btn-ghost icon-btn" data-tip="Export CSV" aria-label="Export CSV" on:click=move |_| { menu.set(None); popup.set(Some(Popup::Export)); }><Icon name="table"/></button>
            <button type="button" class="btn btn-sm btn-ghost icon-btn" data-tip="Download all submissions" aria-label="Download all submissions" on:click=move |_| { menu.set(None); popup.set(Some(Popup::DownloadAll)); }><Icon name="download"/></button>
        </div>
        {move || {
            let searching = v.with(|v| !v.search.trim().is_empty());
            let o = only_said();
            (searching || !o.is_empty()).then(|| view! {
                <p class="small muted" style="margin: -4px 0 10px">
                    {move || format!("{} match", sorted.with(Vec::len))}
                    {searching.then_some(" (words in any order; one typo allowed from 4 letters)")}
                    {(!o.is_empty()).then(|| view! {
                        {format!(", only {} ", o.join(", "))}
                        <button type="button" class="btn-link small" on:click=move |_| v.update(|v| { v.only_late = false; v.only_activated = false; v.only_sent = false; })>"clear"</button>
                    })}
                </p>
            })
        }}
        <div class="tri" on:click=move |_| menu.set(None)>
            <div class="tri-list" on:mouseenter=move |_| frozen.set(Some((v.get_untracked(), layout())))
                on:mouseleave=move |_| frozen.set(None)>
                {move || if flat.get() {
                    view! {
                        <div class="flat-h"><span class="small muted num">{move || format!("{} students", sorted.with(Vec::len))}</span></div>
                        {move || {
                            let all: Vec<ResultRow> = arranged.with(|a| a.iter().map(|r| r.0.clone()).collect());
                            let left = all.len().saturating_sub(limit(None));
                            view! {
                                {all.into_iter().take(limit(None)).map(|r| view! { <Row r=r ctx=ctx/> }).collect_view()}
                                {(left > 0).then(|| more(None, left))}
                            }
                        }}
                    }.into_any()
                } else {
                    let look = move || arranged.with(|a| a.iter().filter(|r| r.1.needs_a_look()).count());
                    view! {
                        {move || arranged.with(Vec::is_empty).then(|| view! { <p class="small muted pad">"No students match."</p> })}
                        {move || (look() > 0).then(|| view! {
                            <section class="grp">
                                <div class="ghead look">
                                    <button type="button" class="gtoggle" aria-expanded=move || look_open.get().to_string() on:click=move |_| look_open.update(|o| *o = !*o)>
                                        <Icon name="chev"/><Icon name="alert"/><span>"Needs a look"</span>
                                        <span class="count num">{look}</span>
                                    </button>
                                </div>
                                {move || look_open.get().then(|| view! {
                                    {list(Category::Failed, "Couldn’t be graded", "x", true)}
                                    {list(Category::Outdated, "Outdated", "history", true)}
                                    {list(Category::Grading, "Being graded", "clock", true)}
                                })}
                            </section>
                        })}
                        {list(Category::Graded, "Graded", "check", false)}
                        {list(Category::NotSubmitted, "Not submitted", "inbox", false)}
                    }.into_any()
                }}
            </div>
            {move || (!ctx.narrow.get()).then(|| view! {
                <aside class="tri-peek card">
                    {move || match selected_row() {
                        Some(r) => view! { <Peek row=r ctx=ctx/> }.into_any(),
                        None => view! { <div class="card-pad small muted">"Pick a student to see more."</div> }.into_any(),
                    }}
                </aside>
            })}
        </div>
        {move || popup.get().map(|p| view! {
            <Popups which=p base=ctx.base.get_value() page=live.get_untracked().unwrap_or_else(|| unreachable!("the table shows a page")) dropped=dropped.get_untracked() staff=staff.get_untracked()
                close=move || popup.set(None) done=refresh/>
        })}
    }
}

/// The eye's hover box.
pub fn who_said(dropped: bool, staff: bool) -> String {
    match (dropped, staff) {
        (false, false) => "Showing active students only".to_owned(),
        (true, false) => "Also showing dropped students".to_owned(),
        (false, true) => "Also showing staff submissions".to_owned(),
        (true, true) => "Also showing dropped students and staff submissions".to_owned(),
    }
}

/// One student's row, with the peek under it on narrow screens.
#[component]
fn Row(r: ResultRow, ctx: Ctx) -> impl IntoView {
    let id = r.user;
    let cat = Category::of(&r);
    let flat = ctx.flat.get_untracked();
    let peek = r.clone();
    let row = r.clone();
    let sc = move || score(&r, ctx.view.with(|v| v.stage));
    view! {
        <button type="button" class="titem" class:on=move || ctx.selected.get() == Some(id)
            aria-expanded=move || (ctx.selected.get() == Some(id)).to_string()
            on:click=move |_| ctx.selected.update(|s| *s = if *s == Some(id) { None } else { Some(id) })>
            <span class="stack tname">
                <span class="row g-2 nw"><span class="strong5 ell">{display_name(&row).to_owned()}</span>{kind_chip(&row)}{marks(&row)}</span>
                {(!row.name.trim().is_empty()).then(|| view! { <span class="xs faint ell">{row.email.clone()}</span> })}
            </span>
            <span class="tbadges">{badges(&row, cat, flat)}</span>
            {move || match sc() {
                Some((s, t)) => view! {
                    <span class="pbar"><span style=format!("width: {}%", if t > 0.0 { s / t * 100.0 } else { 0.0 })></span></span>
                    <span class="num tscore"><span class="strong">{num(s)}</span><span class="faint">{format!("/{}", num(t))}</span></span>
                }.into_any(),
                None if row.submission.is_some() => view! { <span class="pbar none"></span><span class="num tscore faint">"—"</span> }.into_any(),
                None => view! { <span></span><span></span> }.into_any(),
            }}
        </button>
        {move || (ctx.narrow.get() && ctx.selected.get() == Some(id)).then(|| {
            let p = peek.clone();
            view! { <div class="inpeek"><Peek row=p ctx=ctx/></div> }
        })}
    }
}

/// A score without a needless `.0`.
pub fn num(x: f64) -> String {
    if x.fract() == 0.0 {
        format!("{x:.0}")
    } else {
        format!("{}", (x * 100.0).round() / 100.0)
    }
}

pub fn kind_chip(r: &ResultRow) -> Option<AnyView> {
    match r.role.as_deref() {
        Some("student") if r.dropped => {
            Some(view! { <span class="chip">"dropped"</span> }.into_any())
        }
        Some("student") => None,
        _ => Some(view! { <span class="chip chip-staff">"staff"</span> }.into_any()),
    }
}

fn marks(r: &ResultRow) -> AnyView {
    view! {
        {r.activated_by.clone().map(|by| view! { <span class="acc" data-tip=format!("Activated by {by}")><Icon name="usercheck" small=true/></span> })}
        {r.submitted_by.clone().map(|by| view! { <span class="faint" data-tip=format!("Sent for them by {by}")><Icon name="send" small=true/></span> })}
    }
    .into_any()
}

/// The late, outdated and status badges; "Not submitted" only where no
/// category says it.
pub fn badges(r: &ResultRow, cat: Category, flat: bool) -> AnyView {
    let late = r
        .late
        .clone()
        .filter(|_| r.late_minutes.is_some_and(|m| m > 0))
        .map(|l| view! { <span class="badge b-warn"><Icon name="late" small=true/>{format!("late {l}")}</span> });
    let outdated = (cat == Category::Outdated).then(|| view! {
        <span class="badge b-warn b-outline" data-tip="Graded on another build than the current one; it still counts until regraded.">
            <Icon name="history" small=true/>{format!("outdated · build {}", r.build.unwrap_or_default())}
        </span>
    });
    let status = match cat {
        Category::Failed => Some(view! { <span class="badge b-fail"><Icon name="x" small=true/>"Couldn’t be graded"</span> }.into_any()),
        Category::Grading if r.regrading => Some(view! { <span class="badge b-info"><Icon name="refresh" small=true/>"Regrading"</span> }.into_any()),
        Category::Grading => Some(view! { <span class="badge b-info"><Icon name="clock" small=true/>"Being graded"</span> }.into_any()),
        Category::NotSubmitted if flat => Some(view! { <span class="badge b-outline"><Icon name="inbox" small=true/>"Not submitted"</span> }.into_any()),
        _ => None,
    };
    let own = r.own_policy.then(|| view! {
        <span class="badge b-outline" data-tip="They have their own policy (the Policies tab); lateness follows it.">
            <Icon name="clock" small=true/>"own policy"
        </span>
    });
    view! { {late}{own}{outdated}{status} }.into_any()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::staff::table::tests::row;

    #[test]
    fn the_query_names_only_what_is_asked() {
        assert_eq!(who_query(false, false, false), "");
        assert_eq!(who_query(true, false, false), "?dropped=true");
        assert_eq!(
            who_query(true, true, true),
            "?dropped=true&staff=true&tests=true"
        );
    }

    #[test]
    fn a_card_opens_just_its_category() {
        assert_eq!(opened(Some("outdated")), [Category::Outdated].into());
        assert_eq!(opened(None).len(), 5);
    }

    #[test]
    fn the_average_counts_graded_rows_at_the_stage() {
        let mut b = row("B", "b@x");
        b.stages.as_mut().unwrap()[3].score = 51.0;
        let mut c = row("C", "c@x");
        c.submission = None;
        let rows = [row("A", "a@x"), b, c];
        assert_eq!(average(&rows, 3), Some((45.5, 60.0)));
        assert_eq!(average(&rows, 0), Some((10.0, 60.0)));
        assert_eq!(average(&[], 3), None);
        assert_eq!(num(7.0), "7");
        assert_eq!(num(7.25), "7.25");
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use leptos_router::components::Router;
    use pedagog_core::api::RunState;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::staff::table::tests::row;
    use crate::testing::{all, mount, settle, text, until};

    wasm_bindgen_test_configure!(run_in_browser);

    fn class() -> ResultsPage {
        let person = |user: i64, name: &str, email: &str, top: f64| {
            let mut r = row(name, email);
            r.user = user;
            r.submission = Some(user);
            r.stages.as_mut().unwrap()[3].score = top;
            r
        };
        let farah = person(1, "Acosta, Farah", "f.acosta@ufl.edu", 50.0);
        let mut linh = person(2, "Kowalski, Linh", "l.kowalski@ufl.edu", 20.0);
        linh.late = Some("3 hours".into());
        linh.late_minutes = Some(180);
        let mut old = person(3, "Okafor, Ade", "a.okafor@ufl.edu", 30.0);
        old.outdated = true;
        let mut failed = person(4, "Brandt, Mia", "m.brandt@ufl.edu", 0.0);
        failed.status = Some(RunState::Error);
        failed.stages = None;
        let mut busy = person(5, "Chen, Wei", "w.chen@ufl.edu", 0.0);
        busy.status = Some(RunState::Grading);
        busy.stages = None;
        let mut none = person(6, "Diaz, Sol", "s.diaz@ufl.edu", 0.0);
        none.submission = None;
        none.status = None;
        none.stages = None;
        ResultsPage {
            rows: vec![farah, linh, old, failed, busy, none],
            submitted: 5,
            students: 6,
            student_stage: Stage::AfterDeadline,
            current_build: Some(15),
            outdated: 1,
        }
    }

    fn mounted() -> (
        web_sys::HtmlElement,
        RwSignal<bool>,
        RwSignal<Option<ResultsPage>>,
    ) {
        let dropped = RwSignal::new(false);
        let live = RwSignal::new(Some(class()));
        let page = mount(move || {
            view! {
                <Router>
                    <Table live=live course="c".into() base="/courses/c/assignments/a".into()
                        dropped=dropped staff=RwSignal::new(false) only=None refresh=|| ()/>
                </Router>
            }
        });
        (page, dropped, live)
    }

    fn table() -> (web_sys::HtmlElement, RwSignal<bool>) {
        let (page, dropped, _) = mounted();
        (page, dropped)
    }

    fn heads(root: &web_sys::HtmlElement) -> Vec<String> {
        all(root, ".gtoggle")
            .iter()
            .filter_map(|e| e.text_content())
            .collect()
    }

    fn has(root: &web_sys::HtmlElement, css: &str) -> bool {
        root.query_selector(css).unwrap().is_some()
    }

    fn pointer(root: &web_sys::HtmlElement, event: &str) {
        root.query_selector(".tri-list")
            .unwrap()
            .unwrap()
            .dispatch_event(&web_sys::Event::new(event).unwrap())
            .unwrap();
    }

    #[wasm_bindgen_test]
    async fn rows_update_in_place_and_move_when_the_pointer_leaves() {
        let (page, _, live) = mounted();
        until("the list", || has(&page, ".tri-list")).await;
        pointer(&page, "mouseenter");
        live.update(|l| {
            let wei = l
                .as_mut()
                .unwrap()
                .rows
                .iter_mut()
                .find(|r| r.user == 5)
                .unwrap();
            let graded = row("x", "x@x");
            wei.status = graded.status;
            wei.stages = graded.stages;
        });
        let wei = || {
            all(&page, ".titem")
                .into_iter()
                .find(|e| e.text_content().unwrap_or_default().contains("Chen, Wei"))
        };
        until("Wei's score", || {
            wei().is_some_and(|w| w.text_content().unwrap().contains("40/60"))
        })
        .await;
        assert!(
            heads(&page).contains(&"Being graded1".to_owned()),
            "held in place: {:?}",
            heads(&page)
        );
        let wei = wei().unwrap();
        assert!(
            wei.text_content().unwrap().contains("40/60"),
            "but its score shows"
        );
        pointer(&page, "mouseleave");
        until("the rows moved", || {
            let now = heads(&page);
            !now.iter().any(|h| h.starts_with("Being graded"))
                && now.contains(&"Graded3".to_owned())
        })
        .await;
        let now = heads(&page);
        assert!(
            !now.iter().any(|h| h.starts_with("Being graded"))
                && now.contains(&"Graded3".to_owned()),
            "{now:?}"
        );
    }

    #[wasm_bindgen_test]
    async fn events_are_collected_for_a_second() {
        let _owner = crate::testing::owner();
        let got = RwSignal::new(Vec::<Batch>::new());
        let on = batched(move |b| got.update(|g| g.push(b)));
        on(crate::events::Live::Student {
            user: 1,
            what: None,
        });
        on(crate::events::Live::Student {
            user: 2,
            what: None,
        });
        on(crate::events::Live::Position {
            submission: 1,
            queue_position: 2,
        });
        // Half the second: a batch sent this early is the bug.
        settle(500).await;
        assert!(got.with_untracked(Vec::is_empty), "still collecting");
        until("the batch", || !got.with_untracked(Vec::is_empty)).await;
        let batches = got.get_untracked();
        assert_eq!(batches.len(), 1, "one fetch for both");
        assert_eq!(batches[0].users.iter().copied().collect::<Vec<_>>(), [1, 2]);
    }

    fn click(root: &web_sys::HtmlElement, css: &str) {
        root.query_selector(css)
            .unwrap()
            .unwrap_or_else(|| panic!("no {css}"))
            .unchecked_into::<web_sys::HtmlElement>()
            .click();
    }

    fn names(root: &web_sys::HtmlElement) -> Vec<String> {
        all(root, ".titem .tname .strong5")
            .iter()
            .filter_map(|e| e.text_content())
            .collect()
    }

    fn search(root: &web_sys::HtmlElement, typed: &str) {
        let input: web_sys::HtmlInputElement = root
            .query_selector("input[type=search]")
            .unwrap()
            .unwrap()
            .unchecked_into();
        input.set_value(typed);
        input
            .dispatch_event(&web_sys::Event::new("input").unwrap())
            .unwrap();
    }

    /// With one student, the selected row is the list's last: its background
    /// stays inside the rounded corners, and its own bottom border tucks under
    /// the list's instead of doubling it.
    #[wasm_bindgen_test]
    async fn the_last_row_stays_inside_the_lists_corners() {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .expect("a document");
        let frame = document.create_element("iframe").expect("an iframe");
        frame
            .set_attribute("style", "width: 600px; height: 300px; border: 0")
            .expect("a style");
        frame
            .set_attribute(
                "srcdoc",
                &format!(
                    "<style>body {{ margin: 0 }} {}</style><div class=\"tri-list\"><section class=\"grp\"><div class=\"ghead\">Graded</div><button class=\"titem on\">one</button></section></div>",
                    include_str!("../../style/pedagog.css")
                ),
            )
            .expect("the page");
        document
            .body()
            .expect("a body")
            .append_child(&frame)
            .expect("appended");
        let inner = || -> web_sys::Document {
            js_sys::Reflect::get(&frame, &"contentDocument".into())
                .expect("its document")
                .unchecked_into()
        };
        until("the frame's page", || {
            inner().ready_state() == "complete"
                && inner().query_selector(".titem").ok().flatten().is_some()
        })
        .await;
        let inner = inner();
        let find = |sel: &str| inner.query_selector(sel).ok().flatten().expect("rendered");
        let list = find(".tri-list");
        let style = inner
            .default_view()
            .expect("a window")
            .get_computed_style(&list)
            .ok()
            .flatten()
            .expect("a style");
        assert_eq!(
            style.get_property_value("overflow").ok().as_deref(),
            Some("hidden"),
            "the corners clip the rows"
        );
        let bottom = |e: &web_sys::Element| {
            let e: &web_sys::HtmlElement = e.unchecked_ref();
            e.offset_top() + e.offset_height()
        };
        assert_eq!(
            bottom(&find(".titem")),
            bottom(&list),
            "the last row's border sits under the list's"
        );
    }

    #[wasm_bindgen_test]
    async fn rows_are_grouped_by_what_needs_a_look() {
        let (page, _) = table();
        let groups = [
            "Needs a look3",
            "Couldn’t be graded1",
            "Outdated1",
            "Being graded1",
            "Graded2",
            "Not submitted1",
        ];
        until("the groups", || heads(&page) == groups).await;
        let heads: Vec<String> = all(&page, ".gtoggle")
            .iter()
            .filter_map(|e| e.text_content())
            .collect();
        assert_eq!(heads, groups);
        assert_eq!(all(&page, ".ghead .mini").len(), 1, "regrade the outdated");
        assert!(text(&page, ".tri-top").contains("5 of 6 submitted · average 35 / 60"));
        click(&page, "button[aria-label='Switch to one list']");
        until("one list", || has(&page, ".flat-h")).await;
        assert_eq!(all(&page, ".titem").len(), 6);
        assert_eq!(text(&page, ".flat-h"), "6 students");
    }

    #[wasm_bindgen_test]
    async fn empty_groups_are_not_shown() {
        let (page, _) = table();
        click(&page, "button[aria-label=Filter]");
        until("the filter menu", || {
            has(&page, ".pop-menu input[type=checkbox]")
        })
        .await;
        click(&page, ".pop-menu input[type=checkbox]");
        until("the late student's group", || heads(&page) == ["Graded1"]).await;
        let heads: Vec<String> = all(&page, ".gtoggle")
            .iter()
            .filter_map(|e| e.text_content())
            .collect();
        assert_eq!(heads, ["Graded1"], "only the late student's group");
        search(&page, "nobody here");
        until("no match", || {
            text(&page, ".tri-list") == "No students match."
        })
        .await;
        assert!(all(&page, ".gtoggle").is_empty());
        assert_eq!(text(&page, ".tri-list"), "No students match.");
    }

    #[wasm_bindgen_test]
    async fn sort_score_and_filters_change_the_list() {
        let (page, _) = table();
        click(&page, "button[aria-label='Switch to one list']");
        until("one list", || has(&page, ".flat-h")).await;
        assert_eq!(names(&page)[0], "Acosta, Farah", "by name");
        click(&page, "button[aria-label=Sort]");
        until("the sort menu", || {
            has(&page, "[aria-label=Sort] ~ .sp-menu")
        })
        .await;
        click(&page, ".sp-menu .menu-item:nth-of-type(3)");
        until("highest first", || {
            names(&page)[..3] == ["Acosta, Farah", "Okafor, Ade", "Kowalski, Linh"]
        })
        .await;
        assert_eq!(
            &names(&page)[..3],
            ["Acosta, Farah", "Okafor, Ade", "Kowalski, Linh"],
            "highest first"
        );
        assert_eq!(text(&page, ".titem .tscore"), "50/60");

        click(&page, "button[aria-label='Score shown']");
        until("the score menu", || {
            has(&page, "[aria-label='Score shown'] ~ .sp-menu")
        })
        .await;
        click(&page, ".sp-menu .menu-item:nth-of-type(1)");
        until("the visible score", || {
            text(&page, ".titem .tscore") == "10/60"
        })
        .await;
        assert_eq!(text(&page, ".titem .tscore"), "10/60", "visible now");

        click(&page, "button[aria-label=Filter]");
        until("the filter menu", || {
            has(&page, ".pop-menu input[type=checkbox]")
        })
        .await;
        click(&page, ".pop-menu input[type=checkbox]");
        until("only late", || names(&page) == ["Kowalski, Linh"]).await;
        assert_eq!(names(&page), ["Kowalski, Linh"], "only late");
        assert_eq!(text(&page, "button[aria-label=Filter] .dot"), "1");
    }

    #[wasm_bindgen_test]
    async fn search_forgives_order_and_a_typo() {
        let (page, _) = table();
        click(&page, "button[aria-label='Switch to one list']");
        for typed in ["acosta farah", "acsota"] {
            search(&page, typed);
            until(typed, || names(&page) == ["Acosta, Farah"]).await;
            assert_eq!(names(&page), ["Acosta, Farah"], "{typed}");
        }
    }

    #[wasm_bindgen_test]
    async fn the_eye_asks_for_dropped_students() {
        let (page, dropped) = table();
        let eye = || {
            page.query_selector("button[aria-label='Who’s shown']")
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            eye().get_attribute("data-tip").unwrap(),
            "Showing active students only"
        );
        click(&page, "button[aria-label='Who’s shown']");
        until("the menu", || has(&page, ".pop-menu input[type=checkbox]")).await;
        click(&page, ".pop-menu input[type=checkbox]");
        until("the eye's tip", || {
            eye().get_attribute("data-tip").as_deref() == Some("Also showing dropped students")
        })
        .await;
        assert!(dropped.get_untracked());
        assert_eq!(
            eye().get_attribute("data-tip").unwrap(),
            "Also showing dropped students"
        );
    }

    #[wasm_bindgen_test]
    async fn narrow_screens_peek_under_the_row() {
        let ctx = Ctx {
            selected: RwSignal::new(Some(2)),
            view: RwSignal::new(View::default()),
            flat: RwSignal::new(false),
            star: Signal::stored(1),
            course: StoredValue::new("c".into()),
            base: StoredValue::new("/courses/c/assignments/a".into()),
            narrow: RwSignal::new(true),
        };
        let r = class().rows[1].clone();
        let page = mount(move || view! { <Router><Row r=r ctx=ctx/></Router> });
        until("the peek", || {
            text(&page, ".inpeek .card-head").contains("l.kowalski@ufl.edu")
        })
        .await;
        assert!(text(&page, ".inpeek .card-head").contains("l.kowalski@ufl.edu"));
        ctx.narrow.set(false);
        until("the peek gone", || all(&page, ".inpeek").is_empty()).await;
        assert!(
            all(&page, ".inpeek").is_empty(),
            "wide screens peek beside the list"
        );
    }
}
