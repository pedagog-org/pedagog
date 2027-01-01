//! One build: its outcome, who started it and how long it took, each phase's
//! log, the reference solution's results against what each test declares,
//! and (instructors) making it current. Live while it runs.

use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::use_params_map;
use pedagog_core::api::{BuildPage, StaffAssignmentPage};
use pedagog_core::results::Expect;

use crate::cache::{Kind, invalidate, use_cached};
use crate::components::results::{OpenAll, Test};
use crate::components::{Badge, Failed, Loading, Warned, When};
use crate::describe::{Badge as Words, points};
use crate::session::use_session;
use crate::shell::Shell;

use super::describe::{build_badge, running_phase, took, validation_badge};
use super::make_current::{Picked, dialog};

/// Lines shown before "Show all".
const TAIL: usize = 200;
/// Past this, "Show all" downloads the log instead of showing it.
const SHOW_AT_MOST: i32 = 20_000;

/// "expected to pass · failed".
pub fn expect_line(expected: Expect, status: pedagog_core::results::Status) -> String {
    use pedagog_core::results::Status;
    let expected = match expected {
        Expect::Pass => "pass",
        Expect::Fail => "fail",
    };
    let got = match status {
        Status::Pass => "passed",
        Status::Fail => "failed",
        Status::Error => "errored",
        Status::Skip => "was skipped",
    };
    format!("expected to {expected} · {got}")
}

#[component]
pub fn Build() -> impl IntoView {
    let params = use_params_map();
    let session = use_session();
    let course = Signal::derive(move || params.with(|p| p.get("course").unwrap_or_default()));
    let slug = Signal::derive(move || params.with(|p| p.get("assignment").unwrap_or_default()));
    let id = Signal::derive(move || {
        params.with(|p| {
            p.get("build")
                .and_then(|b| b.parse::<i64>().ok())
                .unwrap_or_default()
        })
    });
    let base = move || format!("/courses/{}/assignments/{}", course.get(), slug.get());
    let build = use_cached(
        move || format!("{}/builds/{}", base(), id.get()),
        Kind::Revalidate,
        |path| async move { crate::api::get::<BuildPage>(&path).await },
    );
    // For the name, and what's in flight (make current cancels it).
    let assignment = use_cached(base, Kind::Revalidate, |path| async move {
        crate::api::get::<StaffAssignmentPage>(&path).await
    });
    let refresh = move || invalidate(&base());
    Effect::new(move || {
        crate::events::watch(
            course.get(),
            slug.get(),
            move |l| {
                if !l.about_students() {
                    refresh()
                }
            },
            refresh,
        );
    });
    let picking = RwSignal::new(None::<Picked>);
    let name = move || match assignment.get() {
        Some(Ok(a)) => a.assignment.name,
        _ => slug.get(),
    };
    let logs = Memo::new(move |_| match build.get() {
        Some(Ok(b)) => Some(Logs {
            id: b.build.id,
            build_lines: b.build_log_lines,
            validation_lines: b.validation_log_lines,
            failed: b.build.build_status == "failed",
            live: running_phase(&b.build),
        }),
        _ => None,
    });
    view! {
        <Shell course=course>
            <nav class="crumbs" aria-label="Breadcrumb">
                <A href=move || format!("/courses/{}", course.get())>"Assignments"</A>
                <span aria-hidden="true">"/"</span>
                <A href=move || base()>{name}</A>
                <span aria-hidden="true">"/"</span>
                <span aria-current="page">{move || format!("build {}", id.get())}</span>
            </nav>
            {move || match build.get() {
                None => view! { <Loading/> }.into_any(),
                Some(Err(p)) => view! { <Failed problem=p/> }.into_any(),
                Some(Ok(b)) => {
                    let (in_flight, students, current) = match assignment.get() {
                        Some(Ok(a)) => (
                            a.builds.first().filter(|f| !f.finished && f.id != b.build.id).map(|f| f.id),
                            a.assignment.counts.submitted,
                            a.assignment.current_build,
                        ),
                        _ => (None, 0, None),
                    };
                    view! { <Page b=b base=base() manages=super::manages(&session, &course.get()) in_flight=in_flight students=students current=current picking=picking/> }.into_any()
                }
            }}
            // Apart from the page, which every event refetches: a live log
            // stays open (and in place) until its phase changes.
            {move || logs.get().map(|k| view! {
                <div class="stack g-5" style="margin-top: 24px">
                    <Log base=base() id=k.id phase="build" lines=k.build_lines open=k.failed live=k.live == Some("build")/>
                    <Log base=base() id=k.id phase="validation" lines=k.validation_lines open=false live=k.live == Some("validation")/>
                </div>
            })}
            {dialog(base, picking, refresh)}
        </Shell>
    }
}

/// What the log cards show.
#[derive(Clone, Debug, PartialEq)]
struct Logs {
    id: i64,
    build_lines: Option<i32>,
    validation_lines: Option<i32>,
    failed: bool,
    live: Option<&'static str>,
}

#[component]
fn Page(
    b: BuildPage,
    base: String,
    manages: bool,
    in_flight: Option<i64>,
    students: i64,
    current: Option<i64>,
    picking: RwSignal<Option<Picked>>,
) -> impl IntoView {
    let s = b.build.clone();
    let mismatches = b.tests.iter().filter(|t| !t.as_expected).count();
    let still = match current {
        Some(c) if c != s.id => format!("Build {c} is still current; students aren’t affected."),
        _ => String::new(),
    };
    let ui_base = base.clone();
    let summary = s.clone();
    view! {
        <div class="page-head" style="margin-bottom: 20px">
            <div class="stack g-2">
                <h1 class="title">{format!("Build {}", s.id)}</h1>
                <div class="row g-2">
                    <Badge words=build_badge(&s.build_status)/>
                    {validation_badge(&s).map(|v| view! { <Badge words=v/> })}
                    {if s.current {
                        view! { <span class="badge b-accent"><span class="gl" aria-hidden="true">"★"</span>"Current"</span> }.into_any()
                    } else {
                        view! { <span class="badge b-outline">"Not current"</span> }.into_any()
                    }}
                </div>
            </div>
            <div class="row g-2">
                {(manages && s.usable).then(|| view! {
                    <button class="btn" type="button" on:click=move |_| picking.set(Some(Picked { target: summary.clone(), in_flight, students }))>
                        {if s.image_deleted { "Rebuild and make current…" } else { "Make current…" }}
                    </button>
                })}
                {manages.then(|| view! { <A href=format!("{ui_base}/upload") attr:class="btn">"Upload a fix"</A> })}
            </div>
        </div>
        <div class="stack g-5">
            <dl class="kv card card-pad" style="grid-template-columns: max-content minmax(0, 1fr) max-content minmax(0, 1fr)">
                <dt>"Started"</dt><dd><When rfc3339=s.started_at.clone()/></dd>
                <dt>"By"</dt><dd>{s.uploaded_by.clone().unwrap_or_else(|| "—".into())}</dd>
                <dt>"Image"</dt><dd class="mono small" style="overflow-wrap: anywhere">{if s.image_deleted { format!("{} (cleaned up)", b.image_ref) } else { b.image_ref.clone() }}</dd>
                <dt>"Took"</dt><dd>{took(&s.build_status, b.build_ms, b.validation_ms)}</dd>
                {s.rebuild_of.map(|r| view! { <dt>"Rebuild of"</dt><dd><A href=format!("{base}/builds/{r}")>{format!("build {r}")}</A></dd> })}
            </dl>
            {(s.build_status == "failed").then(|| view! {
                <div class="alert alert-fail"><span class="ic" aria-hidden="true">"✕"</span><div class="body">
                    <span class="strong">{format!("The image didn’t build: {}", b.error.clone().unwrap_or_default())}</span>
                    <span class="small muted">{still.clone()}</span>
                </div></div>
            })}
            {(s.finished && matches!(s.validation_status.as_str(), "failed" | "invalid")).then(|| view! {
                <div class="alert alert-fail"><span class="ic" aria-hidden="true">"✕"</span><div class="body">
                    <span class="strong">{if mismatches > 0 {
                        format!("The reference solution disagrees with the tests: {mismatches} {}", if mismatches == 1 { "mismatch" } else { "mismatches" })
                    } else {
                        "Validation couldn’t judge this build".to_owned()
                    }}</span>
                    <ul class="bullets mono small keep-lines">{b.validation_problems.iter().map(|p| view! { <li>{p.clone()}</li> }).collect_view()}</ul>
                    <span class="small muted">"A failed validation never replaces the current build. "{still.clone()}</span>
                </div></div>
            })}
            {(s.current && s.finished).then(|| view! {
                <div class="alert alert-pass" role="status"><span class="ic" aria-hidden="true">"✓"</span><div class="body"><span class="strong">{format!("Build {} is current: students’ submissions are graded with it.", s.id)}</span></div></div>
            })}
            <Warnings upload=b.upload_warnings.clone() validation=b.validation_warnings.clone() notes=b.validation_notes.clone()/>
            {(!b.tests.is_empty()).then(|| {
                let expected = b.tests.len() - mismatches;
                // Not as expected starts open.
                let opened: Vec<RwSignal<bool>> = b.tests.iter().map(|t| RwSignal::new(!t.as_expected)).collect();
                view! {
                    <section class="stack g-3" aria-labelledby="ref-h">
                        <div class="row between">
                            <h2 class="h2" id="ref-h">"Reference solution’s results"</h2>
                            <span class="small muted">{format!("{expected} of {} tests as expected · {} / {} points · every part shown", b.tests.len(), points(b.score.unwrap_or(0.0)), points(b.total.unwrap_or(0.0)))}</span>
                        </div>
                        <div class="tests">
                            <div class="tests-head"><OpenAll tests=opened.clone()/><span>"Test · expected vs. got"</span><span>"Validation"</span><span style="text-align: right">"Points"</span></div>
                            {b.tests.clone().into_iter().zip(opened).map(|(t, open)| {
                                let note = expect_line(t.expected, t.test.status);
                                let verdict = if t.as_expected {
                                    Words { class: "b-pass", glyph: "✓", text: "As expected".into() }
                                } else {
                                    Words { class: "b-fail", glyph: "✕", text: "Not as expected".into() }
                                };
                                view! { <Test test=t.test open=open verdict=verdict note=note/> }
                            }).collect_view()}
                        </div>
                    </section>
                }
            })}
        </div>
    }
}

/// The upload's warnings, validation's, and what the tests noted running the
/// reference solution, in one alert, each under its source.
#[component]
fn Warnings(upload: Vec<String>, validation: Vec<String>, notes: Vec<String>) -> impl IntoView {
    let n = upload.len() + validation.len() + notes.len();
    let group = |label: &'static str, warnings: Vec<String>, after: Option<&'static str>| {
        (!warnings.is_empty()).then(|| {
            view! {
                <div class="stack g-1">
                    <span class="eyebrow">{label}</span>
                    {warnings.into_iter().map(|w| view! { <Warned text=w/> }).collect_view()}
                    {after.map(|a| view! { <span class="small muted">{a}</span> })}
                </div>
            }
        })
    };
    (n > 0).then(|| {
        view! {
            <div class="alert alert-warn"><span class="ic" aria-hidden="true">"!"</span><div class="body">
                <span class="strong">{format!("{n} {}", if n == 1 { "warning" } else { "warnings" })}</span>
                {group("From the upload", upload, None)}
                {group("From validation", validation, None)}
                {group("Noted by the tests on the reference solution", notes,
                    Some("Students whose files have the same names get the same note with their results."))}
            </div></div>
        }
    })
}

/// A phase's log: live while it runs; then its last lines, and all of it on
/// request.
#[component]
fn Log(
    base: String,
    id: i64,
    phase: &'static str,
    lines: Option<i32>,
    open: bool,
    live: bool,
) -> impl IntoView {
    let heading = if phase == "build" {
        "Build log"
    } else {
        "Validation log"
    };
    let path = format!("{base}/builds/{id}/log?phase={phase}");
    if live {
        return view! {
            <details class="stack g-3" open=true>
                <summary class="h2" style="cursor: pointer">{format!("{heading} · live")}</summary>
                <super::live_log::LiveLog path=path/>
            </details>
        }
        .into_any();
    }
    let Some(lines) = lines else {
        return view! {
            <section class="stack g-2">
                <h2 class="h2">{heading}</h2>
                <p class="small muted">"No log kept (logs are kept 180 days, from builds since they were kept)."</p>
            </section>
        }
        .into_any();
    };
    let text = RwSignal::new(None::<Result<String, String>>);
    let all = RwSignal::new(false);
    let fetch = {
        let path = path.clone();
        move |whole: bool| {
            let path = if whole {
                path.clone()
            } else {
                format!("{path}&tail={TAIL}")
            };
            leptos::task::spawn_local(async move {
                text.set(Some(
                    crate::api::get_text(&path).await.map_err(|p| p.message),
                ));
                all.set(whole);
            });
        }
    };
    let shown = RwSignal::new(open);
    let load = fetch.clone();
    Effect::new(move || {
        if shown.get() && text.with_untracked(Option::is_none) {
            load(false);
        }
    });
    let earlier = (lines as usize).saturating_sub(TAIL);
    let download = crate::api::url(&path);
    view! {
        <details class="stack g-3" open=open on:toggle=move |e| {
            shown.set(event_target::<web_sys::Element>(&e).has_attribute("open"));
        }>
            <summary class="h2" style="cursor: pointer">{format!("{heading} · {lines} lines")}</summary>
            {move || match text.get() {
                None => view! { <Loading rows=2/> }.into_any(),
                Some(Err(m)) => view! { <p class="small muted">{m}</p> }.into_any(),
                Some(Ok(t)) => {
                    let partial = !all.get() && earlier > 0;
                    let more = fetch.clone();
                    view! {
                        <div class="codewrap">
                            <pre class="code" style="max-height: 480px">
                                {partial.then(|| view! { <span class="dim">{format!("… {earlier} earlier lines\n")}</span> })}
                                {crate::components::ansi::styled(&crate::components::ansi::spans(&t))}
                            </pre>
                        </div>
                        <div class="code-foot">
                            <span>{if partial { format!("Last {TAIL} of {lines} lines") } else { format!("{lines} lines") }}</span>
                            {partial.then(|| if lines > SHOW_AT_MOST {
                                view! { <a class="btn-link" href=download.clone() download="">"Download the whole log"</a> }.into_any()
                            } else {
                                view! { <button class="btn-link" type="button" on:click=move |_| more(true)>"Show all"</button> }.into_any()
                            })}
                        </div>
                    }
                    .into_any()
                }
            }}
        </details>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use pedagog_core::results::Status;

    use super::*;

    #[test]
    fn a_reference_test_says_what_it_declared_and_did() {
        assert_eq!(
            expect_line(Expect::Pass, Status::Fail),
            "expected to pass · failed"
        );
        assert_eq!(
            expect_line(Expect::Fail, Status::Fail),
            "expected to fail · failed"
        );
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use leptos_router::components::Router;
    use pedagog_core::api::{BuildSummary, ReferenceTest};
    use pedagog_core::results::Status;
    use pedagog_core::view::ShownTest;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::testing::{all, framed, mount, text, until};

    wasm_bindgen_test_configure!(run_in_browser);

    const HOST_RULES: &str = "network host rules aren't enforced yet (egress proxy pending); unreachable during validation: pypi.org:443";
    const RAW_ERRORS: &str = "this test helper doesn't sanitize errors";

    fn page(upload: &[&str], validation: &[&str]) -> web_sys::HtmlElement {
        page_with(upload, validation, vec![])
    }

    fn page_with(
        upload: &[&str],
        validation: &[&str],
        tests: Vec<ReferenceTest>,
    ) -> web_sys::HtmlElement {
        built(upload, validation, &[], tests, "reg/ll:1")
    }

    fn noted(upload: &[&str], validation: &[&str], notes: &[&str]) -> web_sys::HtmlElement {
        built(upload, validation, notes, vec![], "reg/ll:1")
    }

    fn built(
        upload: &[&str],
        validation: &[&str],
        notes: &[&str],
        tests: Vec<ReferenceTest>,
        image: &str,
    ) -> web_sys::HtmlElement {
        let b = BuildPage {
            build: BuildSummary {
                id: 14,
                build_status: "succeeded".into(),
                validation_status: "passed".into(),
                finished: true,
                current: false,
                started_at: "2026-12-18T15:00:00Z".into(),
                uploaded_by: None,
                rebuild_of: None,
                image_deleted: false,
                usable: true,
                warnings: 0,
            },
            course: "c".into(),
            assignment: "ll".into(),
            image_ref: image.into(),
            session_image_ref: None,
            error: None,
            validation_problems: vec![],
            upload_warnings: upload.iter().map(|w| w.to_string()).collect(),
            validation_warnings: validation.iter().map(|w| w.to_string()).collect(),
            validation_notes: notes.iter().map(|w| w.to_string()).collect(),
            build_ms: Some(1000),
            validation_ms: Some(1000),
            build_log_lines: None,
            validation_log_lines: None,
            tests,
            score: None,
            total: None,
        };
        mount(move || {
            view! {
                <Router>
                    <Page b=b base="/courses/c/assignments/ll".into() manages=false in_flight=None students=0 current=None picking=RwSignal::new(None)/>
                </Router>
            }
        })
    }

    fn groups(root: &web_sys::HtmlElement) -> Vec<String> {
        all(root, ".alert-warn .eyebrow")
            .iter()
            .filter_map(|e| e.text_content())
            .collect()
    }

    #[wasm_bindgen_test]
    async fn the_uploads_warnings_show_apart_from_validations() {
        let root = page(&[HOST_RULES], &[RAW_ERRORS]);
        until("the warnings", || !all(&root, ".alert-warn").is_empty()).await;
        assert_eq!(text(&root, ".alert-warn .strong"), "2 warnings");
        assert_eq!(groups(&root), ["From the upload", "From validation"]);
        let shown = text(&root, ".alert-warn");
        let (upload, validation) = shown.split_once("From validation").unwrap();
        assert!(upload.contains(HOST_RULES), "{shown}");
        assert!(validation.contains(RAW_ERRORS), "{shown}");
    }

    #[wasm_bindgen_test]
    async fn what_the_tests_noted_on_the_solution_shows_with_validation() {
        let note = "Your module `_golden` was ignored because a test helper has that name.";
        let root = noted(&[], &[RAW_ERRORS], &[note]);
        until("the warnings", || !all(&root, ".alert-warn").is_empty()).await;
        assert_eq!(text(&root, ".alert-warn .strong"), "2 warnings");
        assert_eq!(
            groups(&root),
            [
                "From validation",
                "Noted by the tests on the reference solution"
            ]
        );
        let shown = text(&root, ".alert-warn");
        let (_, noted) = shown.split_once("on the reference solution").unwrap();
        assert!(
            noted.contains("Your module _golden was ignored")
                && noted.contains("get the same note"),
            "{shown}"
        );
        let code = all(&root, ".alert-warn code.inline");
        assert_eq!(code.len(), 1, "backticks are code");
        assert_eq!(code[0].text_content().unwrap(), "_golden");
    }

    #[wasm_bindgen_test]
    async fn a_warnings_help_is_a_line_of_its_own() {
        let root = page(
            &["`web_preview` is on\n  help: leave `web_preview` off for exams"],
            &[],
        );
        until("the warning", || !all(&root, ".alert-warn").is_empty()).await;
        let lines: Vec<String> = all(&root, ".alert-warn .small")
            .iter()
            .filter_map(|e| e.text_content())
            .collect();
        assert_eq!(
            lines,
            ["web_preview is on", "help: leave web_preview off for exams"]
        );
        assert_eq!(text(&root, ".alert-warn .small.muted"), lines[1]);
    }

    /// The web_preview warning core gives with every limit it names on.
    fn every_limit_got_around() -> String {
        use pedagog_core::recipe::runtime::{
            ParamEdits, RuntimeKind, RuntimeParam, RuntimeValue, layered, web_preview_note,
        };
        let p = |name: &str, label: &str, default: bool| RuntimeParam {
            name: name.into(),
            kind: RuntimeKind::Bool,
            label: label.into(),
            group: None,
            info: None,
            default: RuntimeValue::Bool(default),
            file: None,
        };
        let ps = [
            p("file_uploads", "Uploads", false),
            p("file_downloads", "Downloads", false),
            p("web_preview", "Web preview", true),
            p("terminal", "Terminal", false),
            p("record_terminals", "Terminal records", true),
        ];
        web_preview_note(&layered(&ps, &ParamEdits::new(), None)).expect("a warning")
    }

    #[wasm_bindgen_test]
    async fn the_web_preview_warning_lists_each_limit() {
        let warning = every_limit_got_around();
        let root = page(&[&warning], &[]);
        until("the warning", || !all(&root, ".alert-warn").is_empty()).await;
        let items: Vec<String> = all(&root, ".alert-warn ul li")
            .iter()
            .filter_map(|e| e.text_content())
            .map(|t| t.split_once(':').map(|(l, _)| l.to_owned()).unwrap_or(t))
            .collect();
        assert_eq!(
            items,
            [
                "Downloads off (file_downloads)",
                "Uploads off (file_uploads)",
                "Terminal off (terminal)",
                "Terminal records on (record_terminals)",
            ],
            "one item per limit"
        );
        // Drawn with pedagog.css in a frame of its own, as a reader sees it.
        let document = web_sys::window()
            .and_then(|w| w.document())
            .expect("a document");
        let frame = document.create_element("iframe").expect("an iframe");
        let alert = all(&root, ".alert-warn")[0].outer_html();
        frame
            .set_attribute(
                "srcdoc",
                &format!(
                    "<style>{}</style><div style=\"width: 900px\">{alert}</div>",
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
                && inner().query_selector("li").ok().flatten().is_some()
        })
        .await;
        let inner = inner();
        let li = inner.query_selector("li").ok().flatten().expect("an item");
        let style = inner
            .default_view()
            .and_then(|w| w.get_computed_style(&li).ok().flatten())
            .expect("a style");
        assert_eq!(
            style.get_property_value("list-style-type").ok().as_deref(),
            Some("disc"),
            "bullets"
        );
        let shown: web_sys::HtmlElement = inner
            .query_selector(".alert-warn")
            .ok()
            .flatten()
            .expect("the alert")
            .unchecked_into();
        assert_eq!(
            shown.inner_text().lines().collect::<Vec<_>>(),
            [
                "!",
                "1 warning",
                "From the upload",
                "the workspace recipe turns web_preview on by default, so students can open web \
                 servers they run in the workspace in their browser (/proxy/<port>/). Those pages \
                 run outside code-server's controls, so they get around these limits:",
                "Downloads off (file_downloads): a file server the student starts, e.g. python3 \
                 -m http.server 8000, lets their browser download any file in the workspace",
                "Uploads off (file_uploads): a page with an upload form saves whatever their \
                 browser sends, even files it fetched from the internet, so files get in when the \
                 workspace has no internet access",
                "Terminal off (terminal): a program they run some other way, from a notebook or \
                 in the debug console, can serve a terminal as a web page, which gives them a shell",
                "Terminal records on (record_terminals): what they type in a terminal served as a \
                 web page isn't recorded; the programs it starts are still sampled, so staff see \
                 what ran but not what was typed",
                "help: leave web_preview off for exams and any assignment that relies on these \
                 limits",
            ],
            "each on its own line, the limits as bullets"
        );
    }

    #[wasm_bindgen_test]
    async fn only_the_uploads_warnings_or_none() {
        let root = page(&[HOST_RULES], &[]);
        until("the warning", || !all(&root, ".alert-warn").is_empty()).await;
        assert_eq!(text(&root, ".alert-warn .strong"), "1 warning");
        assert_eq!(groups(&root), ["From the upload"]);

        let root = page(&[], &[]);
        until("the page", || !text(&root, "h1").is_empty()).await;
        assert!(all(&root, ".alert-warn").is_empty());
    }

    fn reference(name: &str, status: Status, expected: Expect, as_expected: bool) -> ReferenceTest {
        ReferenceTest {
            test: ShownTest {
                name: name.into(),
                number: None,
                status,
                score: 0.0,
                max: 1.0,
                extra_credit: None,
                feedback: None,
                stdout: None,
                error: None,
                error_sanitized: false,
                withheld: None,
            },
            expected,
            as_expected,
        }
    }

    #[wasm_bindgen_test]
    async fn one_button_opens_and_closes_every_reference_test() {
        let root = page_with(
            &[],
            &[],
            vec![
                reference("append", Status::Pass, Expect::Pass, true),
                reference("pop_front", Status::Fail, Expect::Pass, false),
                reference("catches_bug", Status::Fail, Expect::Fail, true),
            ],
        );
        until("the tests", || all(&root, "details.test").len() == 3).await;
        assert_eq!(
            all(&root, "details.test[open]").len(),
            1,
            "the one not as expected"
        );
        crate::testing::opens_and_closes_all(&root, 3).await;
    }

    /// Every verdict badge fits its column: "Not as expected" isn't pushed
    /// into its own padding, on a desktop or a phone.
    #[wasm_bindgen_test]
    async fn the_verdicts_fit_their_column() {
        let root = page_with(
            &[],
            &[],
            vec![
                reference("append", Status::Pass, Expect::Pass, true),
                reference("pop_front", Status::Fail, Expect::Pass, false),
            ],
        );
        until("the tests", || all(&root, "details.test").len() == 2).await;
        let html = root.inner_html();
        for width in [1100, 700, 360] {
            let page = framed(&html, width, ".test .badge").await;
            let list = page
                .query_selector_all(".test > summary .badge")
                .expect("a selector");
            let badges: Vec<web_sys::HtmlElement> = (0..list.length())
                .filter_map(|i| list.item(i))
                .map(JsCast::unchecked_into)
                .collect();
            assert_eq!(badges.len(), 2);
            for b in &badges {
                let what = b.text_content().unwrap_or_default();
                assert!(
                    b.scroll_width() <= b.client_width(),
                    "{what} overflows its badge at {width}px ({} > {})",
                    b.scroll_width(),
                    b.client_width()
                );
            }
        }
    }

    /// Each label sits on its value's first line, even in a row that a
    /// wrapping image reference makes taller: it's one line tall, not
    /// stretched to the row (where its text would centre).
    #[wasm_bindgen_test]
    async fn the_labels_sit_on_their_values_first_line() {
        let image = format!(
            "registry-service.pedagog-data.svc:5000/pedagog/assignments/c/ll:{}",
            "e34adfdf425c1e0b".repeat(4)
        );
        let root = built(&[], &[], &[], vec![], &image);
        until("the details", || !all(&root, ".kv dt").is_empty()).await;
        let html = root.inner_html();
        for width in [1100, 700, 360] {
            let page = framed(&html, width, ".kv dt").await;
            let cells = |sel: &str| -> Vec<web_sys::HtmlElement> {
                let list = page.query_selector_all(sel).expect("a selector");
                (0..list.length())
                    .filter_map(|i| list.item(i))
                    .map(JsCast::unchecked_into)
                    .collect()
            };
            let labels = cells(".kv dt");
            let line = labels
                .iter()
                .map(|dt| dt.offset_height())
                .min()
                .expect("labels");
            let tall = cells(".kv dd.mono")[0].offset_height();
            assert!(tall > line, "the image reference wraps at {width}px");
            for dt in &labels {
                let what = dt.text_content().unwrap_or_default();
                assert_eq!(dt.offset_height(), line, "{what} is stretched at {width}px");
            }
        }
    }
}
