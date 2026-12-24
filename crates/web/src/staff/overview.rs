//! An assignment for staff: its window and release, what needs attention (a
//! failed build, raw errors reaching students), the summary cards (where
//! instructors release results or take them back), and its builds, each
//! openable and (instructors) makeable current. Live as builds progress.

use leptos::prelude::*;
use leptos_router::components::A;
use pedagog_core::api::{BuildSummary, BuildsPage, StaffAssignmentPage};

use crate::cache::{Kind, invalidate, use_cached};
use crate::components::{Badge, Failed, Loading, When, moments};
use crate::describe::window_badge;
use crate::session::use_session;
use crate::shell::Shell;

use super::describe::{build_badge, validation_badge};
use super::make_current::{Picked, dialog};
use super::release::{self, Ask};

/// The latest build, when it failed and isn't current: what to say.
pub fn failed_alert(latest: &BuildSummary, current: Option<i64>) -> Option<String> {
    if !latest.finished || latest.current {
        return None;
    }
    let what = if latest.build_status == "failed" {
        "didn’t build"
    } else if matches!(latest.validation_status.as_str(), "failed" | "invalid") {
        "failed validation"
    } else {
        return None;
    };
    let after = match current {
        Some(c) => format!("Build {c} is still current; students aren’t affected."),
        None => "No build is current yet, so students can’t submit.".to_owned(),
    };
    Some(format!("Build {} {what}. {after}", latest.id))
}

#[component]
pub fn Overview(course: Signal<String>, slug: Signal<String>) -> impl IntoView {
    let session = use_session();
    let base = move || format!("/courses/{}/assignments/{}", course.get(), slug.get());
    let refresh = move || invalidate(&base());
    Effect::new(move || {
        crate::events::watch(
            course.get(),
            slug.get(),
            // Its cards count students, which run events already cover.
            move |l| {
                if !matches!(l, crate::events::Live::Student { .. }) {
                    refresh()
                }
            },
            refresh,
        );
    });
    let manages = Signal::derive(move || super::manages(&session, &course.get()));
    view! {
        <Shell course=course>
            <Loaded course=course slug=slug manages=manages/>
        </Shell>
    }
}

/// The page under the shell: its data, and the dialogs that change it.
#[component]
fn Loaded(course: Signal<String>, slug: Signal<String>, manages: Signal<bool>) -> impl IntoView {
    let base = move || format!("/courses/{}/assignments/{}", course.get(), slug.get());
    let page = use_cached(base, Kind::Revalidate, |path| async move {
        crate::api::get::<StaffAssignmentPage>(&path).await
    });
    let refresh = move || invalidate(&base());
    let picking = RwSignal::new(None::<Picked>);
    let asking = RwSignal::new(None::<Ask>);
    let title = move || match page.get() {
        Some(Ok(p)) => p.assignment.name,
        _ => slug.get(),
    };
    view! {
        <nav class="crumbs" aria-label="Breadcrumb">
            <A href=move || format!("/courses/{}", course.get())>"Assignments"</A>
            <span aria-hidden="true">"/"</span>
            <span aria-current="page">{title}</span>
        </nav>
        {move || match page.get() {
            None => view! { <Loading/> }.into_any(),
            Some(Err(p)) => view! { <Failed problem=p/> }.into_any(),
            Some(Ok(p)) => view! { <Page page=p base=base() manages=manages.get() picking=picking asking=asking/> }.into_any(),
        }}
        {dialog(base, picking, refresh)}
        {release::dialog(base, asking, refresh)}
    }
}

/// The Results tab, opened on one category when given.
fn results_link(ui_base: &str, show: Option<&str>) -> String {
    match show {
        Some(c) => format!("{ui_base}/results?show={c}"),
        None => format!("{ui_base}/results"),
    }
}

#[component]
fn Page(
    page: StaffAssignmentPage,
    base: String,
    manages: bool,
    picking: RwSignal<Option<Picked>>,
    asking: RwSignal<Option<Ask>>,
) -> impl IntoView {
    let a = page.assignment.clone();
    let m = moments(&a.dates);
    let latest = page.builds.first().cloned();
    let failed = latest
        .as_ref()
        .and_then(|b| failed_alert(b, a.current_build));
    let building = latest.clone().filter(|b| !b.finished);
    let in_flight = building.as_ref().map(|b| b.id);
    let ui_base = format!("/{}", base.trim_start_matches('/'));
    let current = page.builds.iter().find(|b| b.current).cloned();
    let students = a.counts.submitted;
    let due = m.due.clone();
    let late = m.late_due.clone();
    view! {
        <div class="page-head" style="margin-bottom: 16px">
            <div class="stack g-2">
                <div class="row g-3"><h1 class="title">{a.name.clone()}</h1><span class="mono small faint">{a.slug.clone()}</span></div>
                <div class="row g-2">
                    <Badge words=window_badge(a.window, &m)/>
                    {match &page.released_at {
                        Some(_) => view! { <span class="badge b-pass"><span class="gl" aria-hidden="true">"✓"</span>"Results released"</span> }.into_any(),
                        None => view! { <span class="badge"><span class="gl" aria-hidden="true">"○"</span>"Results not released"</span> }.into_any(),
                    }}
                </div>
            </div>
            {manages.then(|| view! { <A href=format!("{ui_base}/upload") attr:class="btn">"Upload new version"</A> })}
        </div>
        <nav class="tabs" aria-label="Assignment">
            <A href=ui_base.clone() attr:class="tab" attr:aria-current="page">"Overview"</A>
            <A href=format!("{ui_base}/results") attr:class="tab">"Results "<span class="count">{a.counts.submitted}</span></A>
            <A href=format!("{ui_base}/policies") attr:class="tab">"Policies"</A>
        </nav>
        <div class="stack g-5">
            {failed.zip(latest.clone()).map(|(said, b)| view! {
                <div class="alert alert-fail">
                    <span class="ic" aria-hidden="true">"✕"</span>
                    <div class="body"><span class="strong">{said}</span></div>
                    <A href=format!("{}/builds/{}", ui_base, b.id) attr:class="btn btn-sm">{format!("See build {}", b.id)}</A>
                </div>
            })}
            {building.map(|b| view! {
                <div class="alert alert-info" role="status">
                    <span class="ic" aria-hidden="true">"●"</span>
                    <div class="body"><span class="strong">{format!("Build {} is on its way.", b.id)}</span><span class="small muted">"The current build stays in use until it passes validation."</span></div>
                    <A href=format!("{}/builds/{}", ui_base, b.id) attr:class="btn btn-sm">{format!("Open build {}", b.id)}</A>
                </div>
            })}
            {page.students_see_raw_errors.then(|| view! {
                <div class="alert alert-warn">
                    <span class="ic" aria-hidden="true">"!"</span>
                    <div class="body">
                        <span class="strong">"Students see raw errors"</span>
                        <span class="small muted">"The current build’s test helper doesn’t clean up errors, so students who can see a test’s error get the framework’s report, test source included."</span>
                    </div>
                </div>
            })}
            <div class="grid-auto" style="grid-template-columns: repeat(auto-fit, minmax(min(220px, 100%), 1fr))">
                <div class="card card-pad stack g-1">
                    <span class="eyebrow">"Current build"</span>
                    {match current.clone() {
                        Some(b) => view! {
                            <span class="row g-2"><span style="font-size: 20px; font-weight: 600">{b.id}</span>{validation_badge(&b).map(|v| view! { <Badge words=v/> })}
                                <BuildWarnings n=b.warnings href=format!("{}/builds/{}", ui_base, b.id)/></span>
                            <span class="small muted">{page.current_since.clone().map(|s| view! { "since "<When rfc3339=s/> })}</span>
                        }
                        .into_any(),
                        None => view! { <span style="font-size: 20px; font-weight: 600">"None yet"</span><span class="small muted">"students can’t submit until one passes"</span> }.into_any(),
                    }}
                </div>
                <div class="card card-pad stack g-1">
                    <span class="eyebrow">"Submitted"</span>
                    <span style="font-size: 20px; font-weight: 600" class="num">{a.counts.submitted}" "<span class="small muted" style="font-weight: 400">{format!("of {} active students", a.counts.students)}</span></span>
                    <span class="small muted">{match (a.counts.not_graded, a.counts.regrading) {
                        (_, Some(r)) => format!("regrading {} of {}", r.done, r.total),
                        (0, None) => "all graded".to_owned(),
                        (n, None) => format!("{n} couldn’t be graded"),
                    }}</span>
                    <A href=results_link(&ui_base, (a.counts.not_graded > 0 && a.counts.regrading.is_none()).then_some("failed")) attr:class="small">"See them in Results →"</A>
                </div>
                {(a.counts.outdated > 0).then(|| view! {
                    <div class="card card-pad stack g-1">
                        <span class="eyebrow">"Outdated results"</span>
                        <span style="font-size: 20px; font-weight: 600" class="num c-warn">{a.counts.outdated}</span>
                        <span class="small muted">"graded on another build; they still count until regraded"</span>
                        <A href=results_link(&ui_base, Some("outdated")) attr:class="small">"See them in Results →"</A>
                    </div>
                })}
                <div class="card card-pad stack g-1">
                    <span class="eyebrow">"Due"</span>
                    <span style="font-size: 20px; font-weight: 600">{due.as_ref().map_or("No deadline".to_owned(), |d| d.day.clone())}</span>
                    <span class="small muted">{match (&due, &late) {
                        (Some(d), Some(l)) => format!("{} · late until {}", d.text, l.day),
                        (Some(d), None) if m.late_always => format!("{} · late work any time", d.text),
                        (Some(d), None) => d.text.clone(),
                        _ => a.status.clone(),
                    }}</span>
                </div>
                <div class="card card-pad stack g-1">
                    <span class="eyebrow">"Released"</span>
                    {match page.released_at.clone() {
                        Some(at) => view! { <span style="font-size: 20px; font-weight: 600"><When rfc3339=at/></span><span class="small muted">"students see everything but hidden tests"</span> }.into_any(),
                        None => view! { <span style="font-size: 20px; font-weight: 600">"Not yet"</span><span class="small muted">"students see visible parts; more after the deadline"</span> }.into_any(),
                    }}
                    {manages.then(|| {
                        let (ask, words) = if page.released_at.is_some() {
                            (Ask::TakeBack, "Take back…")
                        } else {
                            (Ask::Release, "Release results…")
                        };
                        view! { <button class="btn btn-sm btn-block" type="button" style="margin-top: 8px" on:click=move |_| asking.set(Some(ask))>{words}</button> }
                    })}
                </div>
            </div>
            <Builds builds=page.builds.clone() base=base.clone() ui_base=ui_base.clone() manages=manages
                pick=move |b: BuildSummary| picking.set(Some(Picked { target: b, in_flight, students }))/>
        </div>
    }
}

/// A build's warnings as a count, linking to its page; nothing without any.
#[component]
fn BuildWarnings(n: usize, href: String) -> impl IntoView {
    (n > 0).then(|| {
        let said = format!("{n} {}", if n == 1 { "warning" } else { "warnings" });
        view! {
            <A href=href attr:class="badge b-warn build-warnings" attr:title="See them on the build’s page">
                <span class="gl" aria-hidden="true">"!"</span>{said}
            </A>
        }
    })
}

#[component]
fn Builds(
    builds: Vec<BuildSummary>,
    base: String,
    ui_base: String,
    manages: bool,
    pick: impl Fn(BuildSummary) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let more = RwSignal::new(Vec::<BuildSummary>::new());
    let next = RwSignal::new(builds.last().map(|b| b.id).filter(|_| builds.len() >= 10));
    let loading = RwSignal::new(false);
    let load_more = move |_| {
        let Some(before) = next.get_untracked() else {
            return;
        };
        loading.set(true);
        let path = format!("{base}/builds?before={before}");
        leptos::task::spawn_local(async move {
            if let Ok(page) = crate::api::get::<BuildsPage>(&path).await {
                more.update(|m| m.extend(page.builds));
                next.set(page.next);
            }
            loading.set(false);
        });
    };
    let row = move |b: BuildSummary| {
        let href = format!("{ui_base}/builds/{}", b.id);
        let target = b.clone();
        view! {
            <tr>
                <td><A href=href.clone() attr:class="rowlink mono">{format!("build {}", b.id)}</A>
                    {b.rebuild_of.map(|r| view! { <div class="xs faint">{format!("rebuild of {r}")}</div> })}</td>
                <td class="nowrap"><When rfc3339=b.started_at.clone()/></td>
                <td class="muted">{b.uploaded_by.clone().unwrap_or_else(|| "—".into())}</td>
                <td><Badge words=build_badge(&b.build_status)/></td>
                <td class="nowrap">{validation_badge(&b).map(|v| view! { <Badge words=v/> })}" "<BuildWarnings n=b.warnings href=href.clone()/></td>
                <td>{b.current.then(|| view! { <span class="badge b-accent"><span class="gl" aria-hidden="true">"★"</span>"Current"</span> })}</td>
                <td style="text-align: right" class="nowrap">
                    {(manages && b.usable).then(|| view! {
                        <button class="btn btn-sm" type="button"
                            title=if b.image_deleted { "Its image was cleaned up: it’s built again first" } else { "Students’ new submissions are graded with this build" }
                            on:click=move |_| pick(target.clone())>
                            {if b.image_deleted { "Rebuild and make current…" } else { "Make current…" }}
                        </button>
                    })}
                    " "<A href=href attr:class="btn btn-ghost btn-sm" attr:aria-label=format!("Open build {}", b.id)>"Open"</A>
                </td>
            </tr>
        }
    };
    let row2 = row.clone();
    view! {
        <section class="stack g-3" aria-labelledby="builds-h">
            <h2 class="h2" id="builds-h">"Builds"</h2>
            {if builds.is_empty() {
                view! { <p class="muted">"No builds yet."</p> }.into_any()
            } else {
                view! {
                    <div class="table-wrap">
                        <table class="dt">
                            <thead><tr><th>"Build"</th><th>"Uploaded"</th><th>"By"</th><th>"Build"</th><th>"Validation"</th><th>"Current"</th><th><span class="sr-only">"Actions"</span></th></tr></thead>
                            <tbody>
                                {builds.into_iter().map(row).collect_view()}
                                {move || more.get().into_iter().map(row2.clone()).collect_view()}
                            </tbody>
                        </table>
                    </div>
                }
                .into_any()
            }}
            {move || next.get().map(|_| view! {
                <div><button class="btn btn-sm" type="button" disabled=move || loading.get() on:click=load_more.clone()>"Show older builds"</button></div>
            })}
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cards_link_to_a_category() {
        assert_eq!(
            results_link("/courses/c/assignments/a", None),
            "/courses/c/assignments/a/results"
        );
        assert_eq!(
            results_link("/courses/c/assignments/a", Some("outdated")),
            "/courses/c/assignments/a/results?show=outdated"
        );
    }

    pub(super) fn build(build: &str, validation: &str) -> BuildSummary {
        BuildSummary {
            id: 14,
            build_status: build.into(),
            validation_status: validation.into(),
            finished: true,
            current: false,
            started_at: "2026-10-20T13:58:00Z".into(),
            uploaded_by: None,
            rebuild_of: None,
            image_deleted: false,
            usable: false,
            warnings: 0,
        }
    }

    #[test]
    fn a_failed_latest_build_says_the_current_one_stays() {
        assert_eq!(
            failed_alert(&build("succeeded", "failed"), Some(13)).as_deref(),
            Some(
                "Build 14 failed validation. Build 13 is still current; students aren’t affected."
            )
        );
        assert_eq!(
            failed_alert(&build("failed", "pending"), None).as_deref(),
            Some("Build 14 didn’t build. No build is current yet, so students can’t submit.")
        );
        assert_eq!(failed_alert(&build("succeeded", "passed"), Some(14)), None);
        assert_eq!(
            failed_alert(&build("superseded", "pending"), Some(13)),
            None
        );
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use leptos_router::components::Router;
    use pedagog_core::api::{AssignmentCounts, DatesView, StaffAssignment, Window};
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::testing::{FakeApi, all, mount, text, until};

    wasm_bindgen_test_configure!(run_in_browser);

    const AT: &str = "2026-12-18T15:00:00Z";

    fn page(slug: &str, released_at: Option<&str>) -> String {
        serde_json::to_string(&StaffAssignmentPage {
            course: "c".into(),
            assignment: StaffAssignment {
                slug: slug.into(),
                name: "Linked lists".into(),
                dates: DatesView::default(),
                window: Window::NoDates,
                status: "not open".into(),
                current_build: None,
                latest_build: None,
                counts: AssignmentCounts::default(),
            },
            current_since: None,
            released_at: released_at.map(Into::into),
            students_see_raw_errors: false,
            builds: vec![],
        })
        .unwrap()
    }

    fn overview(slug: &'static str, manages: bool) -> web_sys::HtmlElement {
        mount(move || {
            view! {
                <Router>
                    <Loaded course=Signal::stored("c".to_owned()) slug=Signal::stored(slug.to_owned()) manages=Signal::stored(manages)/>
                </Router>
            }
        })
    }

    fn released(root: &web_sys::HtmlElement) -> Option<web_sys::HtmlElement> {
        all(root, ".card")
            .into_iter()
            .find(|c| {
                c.query_selector(".eyebrow")
                    .ok()
                    .flatten()
                    .and_then(|e| e.text_content())
                    .as_deref()
                    == Some("Released")
            })
            .map(JsCast::unchecked_into)
    }

    fn card(root: &web_sys::HtmlElement) -> web_sys::HtmlElement {
        released(root).expect("the Released card")
    }

    fn buttons(root: &web_sys::HtmlElement) -> Vec<String> {
        all(root, "button")
            .iter()
            .filter_map(|b| b.text_content())
            .collect()
    }

    fn click(root: &web_sys::HtmlElement, words: &str) {
        all(root, "button")
            .into_iter()
            .find(|b| b.text_content().as_deref() == Some(words))
            .unwrap_or_else(|| panic!("no {words} button"))
            .unchecked_into::<web_sys::HtmlElement>()
            .click();
    }

    #[wasm_bindgen_test]
    async fn a_builds_warnings_show_as_a_count_linking_to_its_page() {
        let shown = |builds: Vec<BuildSummary>| {
            let mut p: StaffAssignmentPage = serde_json::from_str(&page("ll", None)).unwrap();
            p.assignment.current_build = Some(14);
            p.builds = builds;
            mount(move || {
                view! {
                    <Router>
                        <Page page=p base="/courses/c/assignments/ll".into() manages=false
                            picking=RwSignal::new(None) asking=RwSignal::new(None)/>
                    </Router>
                }
            })
        };
        let build = |id: i64, warnings: usize| BuildSummary {
            id,
            current: id == 14,
            warnings,
            ..super::tests::build("succeeded", "passed")
        };
        let root = shown(vec![build(15, 1), build(14, 3), build(13, 0)]);
        until("the builds", || !all(&root, "tbody tr").is_empty()).await;
        let current = all(&root, ".card")
            .into_iter()
            .find(|c| {
                c.text_content()
                    .unwrap_or_default()
                    .starts_with("Current build")
            })
            .expect("the Current build card");
        let badge = current
            .query_selector(".build-warnings")
            .unwrap()
            .expect("its warnings");
        assert_eq!(badge.text_content().unwrap(), "!3 warnings");
        assert_eq!(
            badge.get_attribute("href").unwrap(),
            "/courses/c/assignments/ll/builds/14"
        );
        let rows: Vec<String> = all(&root, "tbody .build-warnings")
            .iter()
            .map(|b| {
                format!(
                    "{} {}",
                    b.get_attribute("href").unwrap(),
                    b.text_content().unwrap()
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                "/courses/c/assignments/ll/builds/15 !1 warning",
                "/courses/c/assignments/ll/builds/14 !3 warnings"
            ],
            "build 13 has none"
        );

        let none = shown(vec![build(14, 0)]);
        until("the builds", || !all(&none, "tbody tr").is_empty()).await;
        assert!(all(&none, ".build-warnings").is_empty());
    }

    #[wasm_bindgen_test]
    async fn an_instructor_releases_after_confirming_and_the_card_updates() {
        let get = "GET /api/courses/c/assignments/one";
        let post = "POST /api/courses/c/assignments/one/release";
        let api = FakeApi::new(&[
            (get, 200, &page("one", None)),
            (get, 200, &page("one", Some(AT))),
            (
                post,
                200,
                r#"{"released": true, "already": false, "told": 3}"#,
            ),
        ]);
        let root = overview("one", true);
        until("the Released card", || released(&root).is_some()).await;
        let released = card(&root);
        assert!(released.text_content().unwrap().contains("Not yet"));
        assert_eq!(buttons(&released), ["Release results…"]);

        click(&released, "Release results…");
        until("the dialog", || !all(&root, "[role=dialog]").is_empty()).await;
        let asked = text(&root, "[role=dialog]");
        assert!(
            asked.contains("after_publish") && asked.contains("after_end"),
            "{asked}"
        );
        click(&root, "Cancel");
        until("the dialog gone", || all(&root, "[role=dialog]").is_empty()).await;
        assert!(all(&root, "[role=dialog]").is_empty());
        assert_eq!(
            api.calls("/courses/c/assignments/one"),
            [get],
            "nothing sent"
        );

        click(&card(&root), "Release results…");
        until("the dialog", || !all(&root, "[role=dialog]").is_empty()).await;
        click(&root, "Release results");
        until("the refetched page", || {
            api.calls("/courses/c/assignments/one").len() >= 3
                && !text(&root, "[role=dialog] [role=status]").is_empty()
                && self::released(&root)
                    .is_some_and(|c| c.query_selector("time").unwrap().is_some())
        })
        .await;
        assert_eq!(
            api.calls("/courses/c/assignments/one"),
            [get, post, get],
            "released, then refetched"
        );
        assert_eq!(
            text(&root, "[role=dialog] [role=status]"),
            "Results are released; 3 students are emailed."
        );
        assert!(
            !text(&root, "[role=dialog]").contains("after_publish"),
            "what it asked is gone"
        );
        let released = card(&root);
        assert_eq!(
            released
                .query_selector("time")
                .unwrap()
                .expect("the release date")
                .get_attribute("datetime")
                .as_deref(),
            Some(AT)
        );
        assert_eq!(buttons(&released), ["Take back…"]);
        click(&root, "Done");
        until("the dialog gone", || all(&root, "[role=dialog]").is_empty()).await;
        assert!(all(&root, "[role=dialog]").is_empty());
    }

    #[wasm_bindgen_test]
    async fn taking_back_warns_and_shows_the_apis_warning() {
        let get = "GET /api/courses/c/assignments/two";
        let delete = "DELETE /api/courses/c/assignments/two/release";
        let api = FakeApi::new(&[
            (get, 200, &page("two", Some(AT))),
            (get, 200, &page("two", None)),
            (
                delete,
                200,
                r#"{"released": false, "warning": "students may already have seen the released results"}"#,
            ),
        ]);
        let root = overview("two", true);
        until("the Released card", || released(&root).is_some()).await;
        click(&card(&root), "Take back…");
        until("the dialog", || !all(&root, "[role=dialog]").is_empty()).await;
        assert!(text(&root, "[role=dialog]").contains("Students may already have seen them"));
        click(&root, "Take back");
        until("the refetched page", || {
            api.calls("/courses/c/assignments/two").len() >= 3
                && !text(&root, "[role=dialog] [role=status]").is_empty()
                && released(&root)
                    .and_then(|c| c.text_content())
                    .is_some_and(|t| t.contains("Not yet"))
        })
        .await;
        assert_eq!(api.calls("/courses/c/assignments/two"), [get, delete, get]);
        assert_eq!(
            text(&root, "[role=dialog] [role=status]"),
            "Results are no longer released."
        );
        assert!(
            text(&root, "[role=dialog]")
                .contains("Students may already have seen the released results."),
            "the api's warning"
        );
        let released = card(&root);
        assert!(released.text_content().unwrap().contains("Not yet"));
        assert_eq!(buttons(&released), ["Release results…"]);
    }

    #[wasm_bindgen_test]
    async fn a_refused_release_says_why_and_changes_nothing() {
        let get = "GET /api/courses/c/assignments/three";
        let post = "POST /api/courses/c/assignments/three/release";
        let api = FakeApi::new(&[
            (get, 200, &page("three", None)),
            (
                post,
                403,
                r#"{"error": "only c's instructors can do that"}"#,
            ),
        ]);
        let root = overview("three", true);
        until("the Released card", || released(&root).is_some()).await;
        click(&card(&root), "Release results…");
        until("the dialog", || !all(&root, "[role=dialog]").is_empty()).await;
        click(&root, "Release results");
        until("the refusal", || {
            !text(&root, "[role=dialog] [role=alert] .body").is_empty()
        })
        .await;
        assert_eq!(
            api.calls("/courses/c/assignments/three"),
            [get, post],
            "no refetch"
        );
        assert_eq!(
            text(&root, "[role=dialog] [role=alert] .body"),
            "only c's instructors can do that"
        );
        assert_eq!(buttons(&card(&root)), ["Release results…"]);
    }

    #[wasm_bindgen_test]
    async fn graders_see_the_release_without_buttons() {
        let _api = FakeApi::new(&[
            (
                "GET /api/courses/c/assignments/four",
                200,
                &page("four", Some(AT)),
            ),
            (
                "GET /api/courses/c/assignments/five",
                200,
                &page("five", None),
            ),
        ]);
        let released = overview("four", false);
        let not_yet = overview("five", false);
        until("both Released cards", || {
            self::released(&released).is_some() && self::released(&not_yet).is_some()
        })
        .await;
        let four = card(&released);
        assert!(four.query_selector("time").unwrap().is_some(), "the date");
        assert!(buttons(&four).is_empty());
        let five = card(&not_yet);
        assert!(five.text_content().unwrap().contains("Not yet"));
        assert!(buttons(&five).is_empty());
    }
}
