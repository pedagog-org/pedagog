//! An assignment's Policies tab (staff): the dates and limits in effect and
//! where each comes from, whose time limit won't fit their window, and the
//! students with a policy of their own. Instructors change them in popups
//! (`policies_popups.rs`); graders read them.

use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::use_params_map;
use pedagog_core::api::{
    DateField, FitWarning, ParamSetting, PolicyShown, Setting, StaffAssignmentPage,
    StudentPolicyView,
};
use pedagog_core::recipe::policy::workspace_key;

use super::policies_limits::{own_limits, said as said_limit};
use super::policies_params as params;
use super::policies_popups::{PolicyPopup, Which, misfit_line};
use super::table::fuzzy;
use crate::cache::{Kind, invalidate, use_cached};
use crate::components::icons::Icon;
use crate::components::{Failed, Loading};
use crate::session::use_session;
use crate::shell::Shell;

/// A date as people read it: a time in their zone, "always", or "no deadline".
pub fn said(value: &str) -> String {
    match value {
        "always" => "always".to_owned(),
        "none" => "no deadline".to_owned(),
        v => crate::time::moment(v).map_or(v.to_owned(), |m| m.text),
    }
}

/// A late-until date as people read it: a time, "never" or "always".
pub fn said_late(value: &str) -> String {
    match value {
        "none" => "never".to_owned(),
        v => said(v),
    }
}

/// A student's own policy in a line: "due Dec 22 · 11:59 PM, late until …",
/// with their runtime params named as the assignment's `params` declare them.
pub fn own_line(
    d: &StudentPolicyView,
    said: impl Fn(&str) -> String,
    params: &[ParamSetting],
) -> String {
    let late = |v: &str| match v {
        "none" => "no late work".to_owned(),
        "always" => "late work any time".to_owned(),
        v => format!("late until {}", said(v)),
    };
    [
        d.open.as_deref().map(|v| format!("opens {}", said(v))),
        d.due.as_deref().map(|v| format!("due {}", said(v))),
        d.late_due.as_deref().map(late),
    ]
    .into_iter()
    .flatten()
    .chain(own_limits(&d.limits))
    .chain(params::own_params(&d.params, params))
    .collect::<Vec<_>>()
    .join(", ")
}

/// How many students can't finish within their window, in a heading.
pub fn fit_heading(n: usize) -> String {
    match n {
        1 => "1 student can’t finish within their window".to_owned(),
        n => format!("{n} students can’t finish within their window"),
    }
}

/// The route: `/courses/:course/assignments/:assignment/policies`.
#[component]
pub fn Policies() -> impl IntoView {
    let params = use_params_map();
    let session = use_session();
    let course = Signal::derive(move || params.with(|p| p.get("course").unwrap_or_default()));
    let slug = Signal::derive(move || params.with(|p| p.get("assignment").unwrap_or_default()));
    let base = move || format!("/courses/{}/assignments/{}", course.get(), slug.get());
    let policy = use_cached(
        move || format!("{}/policy", base()),
        Kind::Revalidate,
        |path| async move { crate::api::get::<PolicyShown>(&path).await },
    );
    let students = use_cached(
        move || format!("{}/policy/students", base()),
        Kind::Revalidate,
        |path| async move { crate::api::get::<Vec<StudentPolicyView>>(&path).await },
    );
    let assignment = use_cached(base, Kind::Revalidate, |path| async move {
        crate::api::get::<StaffAssignmentPage>(&path).await
    });
    let refresh = move || invalidate(&format!("{}/policy", base()));
    let manages = Signal::derive(move || super::manages(&session, &course.get()));
    let popup = RwSignal::new(None::<Which>);
    let search = RwSignal::new(String::new());
    let title = move || match assignment.get() {
        Some(Ok(a)) => a.assignment.name,
        _ => slug.get(),
    };
    view! {
        <Shell course=course>
            <nav class="crumbs" aria-label="Breadcrumb">
                <A href=move || format!("/courses/{}", course.get())>"Assignments"</A>
                <span aria-hidden="true">"/"</span>
                <A href=base exact=true>{title}</A>
                <span aria-hidden="true">"/"</span>
                <span aria-current="page">"Policies"</span>
            </nav>
            <div class="page-head" style="margin-bottom: 16px"><h1 class="title">{title}</h1></div>
            <nav class="tabs" aria-label="Assignment">
                <A href=base exact=true attr:class="tab">"Overview"</A>
                <A href=move || format!("{}/results", base()) attr:class="tab">"Results"</A>
                <A href=move || format!("{}/policies", base()) attr:class="tab" attr:aria-current="page">"Policies"</A>
            </nav>
            <div class="stack g-5 sp-col">
                {move || match policy.get() {
                    Some(Ok(d)) if !d.fit.is_empty() => {
                        let own = students.get().and_then(Result::ok).unwrap_or_default();
                        Some(view! { <FitAlert fit=d.fit.clone() own=own manages=manages.get() popup=popup/> })
                    }
                    _ => None,
                }}
                <section class="card">
                    <div class="card-head">
                        <span class="stack g-1">
                            <h2 class="h2">"The assignment’s dates"</h2>
                            <span class="small muted">{move || match policy.get() { Some(Ok(d)) => format!("Now: {}", d.status), _ => String::new() }}</span>
                        </span>
                        {move || manages.get().then(|| view! {
                            <button class="btn btn-sm" type="button" on:click=move |_| popup.set(Some(Which::Course))>
                                <Icon name="clock" small=true/>"Change dates"
                            </button>
                        })}
                    </div>
                    <div class="card-pad">
                        {move || match policy.get() {
                            None => view! { <Loading rows=3/> }.into_any(),
                            Some(Err(p)) => view! { <Failed problem=p/> }.into_any(),
                            Some(Ok(d)) => view! {
                                <dl class="kv dates-kv">
                                    {field_row("Opens", d.open.clone(), d.file.open.clone(), said)}
                                    {field_row("Due", d.due.clone(), d.file.due.clone(), said)}
                                    {field_row("Late until", d.late_due.clone(), d.file.late_due.clone(), said_late)}
                                </dl>
                            }.into_any(),
                        }}
                    </div>
                </section>
                <section class="card">
                    <div class="card-head">
                        <span class="stack g-1">
                            <h2 class="h2">"Attempts and limits"</h2>
                            <span class="small muted">"How many tries students get and which one counts."</span>
                        </span>
                        {move || manages.get().then(|| view! {
                            <button class="btn btn-sm" type="button" on:click=move |_| popup.set(Some(Which::Limits))>
                                <Icon name="clock" small=true/>"Change limits"
                            </button>
                        })}
                    </div>
                    <div class="card-pad">
                        {move || match policy.get() {
                            None => view! { <Loading rows=2/> }.into_any(),
                            Some(Err(p)) => view! { <Failed problem=p/> }.into_any(),
                            Some(Ok(d)) => view! {
                                <div class="kv-groups">
                                    <dl class="kv dates-kv">
                                        {d.limits.iter().filter(|s| !workspace_key(&s.key)).map(limit_row).collect_view()}
                                    </dl>
                                    {d.workspace.then(|| view! {
                                        <h3 class="h3">"Workspace"</h3>
                                        <dl class="kv dates-kv">
                                            {d.limits.iter().filter(|s| workspace_key(&s.key)).map(limit_row).collect_view()}
                                            {d.param_lines().iter().map(|l| param_row(l)).collect_view()}
                                            {d.resources.clone().map(|r| view! {
                                                <dt>"Resources"</dt>
                                                <dd>{r}</dd>
                                            })}
                                        </dl>
                                    })}
                                </div>
                            }.into_any(),
                        }}
                    </div>
                </section>
                <section class="card">
                    <div class="card-head">
                        <span class="stack g-1">
                            <h2 class="h2">"Students with their own policy"</h2>
                            <span class="small muted">"Extensions and accommodations: these students’ own policies replace the assignment’s."</span>
                        </span>
                        {move || manages.get().then(|| view! {
                            <div class="row g-2">
                                <button class="btn btn-sm" type="button" on:click=move |_| popup.set(Some(Which::Student(None)))>
                                    <Icon name="usercheck" small=true/>"Add a student"
                                </button>
                                <button class="btn btn-sm" type="button" on:click=move |_| popup.set(Some(Which::Import))>
                                    <Icon name="upload" small=true/>"Import CSV"
                                </button>
                            </div>
                        })}
                    </div>
                    {move || match students.get() {
                        None => view! { <div class="card-pad"><Loading rows=2/></div> }.into_any(),
                        Some(Err(p)) => view! { <div class="card-pad"><Failed problem=p/></div> }.into_any(),
                        Some(Ok(list)) if list.is_empty() => view! {
                            <p class="card-pad small muted">"Nobody has their own policy; everyone follows the assignment’s."</p>
                        }.into_any(),
                        Some(Ok(list)) => {
                            let list = StoredValue::new(list);
                            let declared = StoredValue::new(
                                policy.get().and_then(Result::ok).map(|p| p.params).unwrap_or_default(),
                            );
                            view! {
                                <div class="card-pad" style="padding-bottom: 0">
                                    <div class="search">
                                        <Icon name="search"/>
                                        <input class="input" type="search" placeholder="Search name or email" aria-label="Search students"
                                            prop:value=move || search.get() on:input=move |e| search.set(event_target_value(&e))/>
                                    </div>
                                </div>
                                <ul class="own-list">
                                    {move || list.with_value(|l| l.iter()
                                        .filter(|d| fuzzy(&format!("{} {}", d.name, d.email), &search.get()))
                                        .map(|d| {
                                            let d = d.clone();
                                            let edit = d.clone();
                                            let gone = d.email.clone();
                                            view! {
                                                <li class="own-row">
                                                    <span class="stack g-1 grow">
                                                        <span class="row g-2">
                                                            <span class="strong5">{if d.name.trim().is_empty() { d.email.clone() } else { d.name.clone() }}</span>
                                                            {(!d.name.trim().is_empty()).then(|| view! { <span class="xs faint">{d.email.clone()}</span> })}
                                                            {d.earlier.then(|| view! {
                                                                <span class="badge b-warn" data-tip="One of their dates is now earlier than the assignment’s">
                                                                    <Icon name="alert" small=true/>"earlier than the assignment’s"
                                                                </span>
                                                            })}
                                                            {d.fit.as_ref().map(|f| view! {
                                                                <span class="badge b-warn" data-tip=misfit_line(f)>
                                                                    <Icon name="alert" small=true/>"won’t fit their window"
                                                                </span>
                                                            })}
                                                        </span>
                                                        <span class="small">{declared.with_value(|p| own_line(&d, said, p))}</span>
                                                        <span class="xs faint">
                                                            {(!d.note.is_empty()).then(|| format!("“{}” · ", d.note))}
                                                            {format!("set {}", said(&d.set_at))}
                                                            {d.set_by.clone().map(|b| format!(" by {b}"))}
                                                        </span>
                                                    </span>
                                                    {manages.get_untracked().then(|| view! {
                                                        <span class="row g-1 nw">
                                                            <button class="btn btn-sm btn-ghost" type="button"
                                                                on:click=move |_| popup.set(Some(Which::Student(Some(Box::new(edit.clone())))))>"Edit"</button>
                                                            <button class="btn btn-sm btn-danger-outline" type="button"
                                                                on:click=move |_| popup.set(Some(Which::Remove(gone.clone())))>"Remove"</button>
                                                        </span>
                                                    })}
                                                </li>
                                            }
                                        })
                                        .collect_view())}
                                </ul>
                            }.into_any()
                        }
                    }}
                </section>
            </div>
            {move || popup.get().map(|w| view! {
                <PolicyPopup which=w base=base() policy=policy.get_untracked().and_then(Result::ok)
                    own=students.get_untracked().and_then(Result::ok).unwrap_or_default()
                    close=move || popup.set(None) done=refresh/>
            })}
        </Shell>
    }
}

/// A line's name, with a dot when it's edited for this assignment.
fn name(label: impl Into<String>, edited: bool) -> impl IntoView {
    let label = label.into();
    view! {
        <dt>
            {edited.then(|| view! { <span class="edit-dot" aria-hidden="true"></span> })}
            {label}
            {edited.then(|| view! { <span class="sr-only">" (edited)"</span> })}
        </dt>
    }
}

/// A line's value; when edited, the file's after it, struck through.
fn value(now: String, file: Option<String>) -> impl IntoView {
    view! {
        <dd class="row g-2">
            <span>{now}</span>
            {file.map(|f| view! { <span class="lrow-was" data-tip="Edited for this assignment">"· "<s>{f}</s></span> })}
        </dd>
    }
}

/// A line of runtime params (one, or a group's): edited if any of them is.
fn param_row(line: &[&ParamSetting]) -> impl IntoView + use<> {
    let edited = line.iter().any(|p| p.from == "course");
    view! {
        {name(params::line_name(line), edited)}
        {value(
            params::line_said(line, |p| p.value.clone()),
            edited.then(|| params::line_said(line, |p| p.file.clone())),
        )}
    }
}

fn limit_row(s: &Setting) -> impl IntoView {
    let edited = s.from == "course";
    view! {
        {name(super::policies_limits::label(&s.key), edited)}
        {value(said_limit(&s.key, &s.value), edited.then(|| said_limit(&s.key, &s.file)))}
    }
}

/// The students whose time limit won't fit their window, each with a way to
/// give them their own close.
#[component]
fn FitAlert(
    fit: Vec<FitWarning>,
    own: Vec<StudentPolicyView>,
    manages: bool,
    popup: RwSignal<Option<Which>>,
) -> impl IntoView {
    let heading = fit_heading(fit.len());
    view! {
        <div class="alert alert-warn" role="status">
            <span class="ic" aria-hidden="true">"!"</span>
            <div class="body">
                <span class="strong">{heading}</span>
                <span class="small">"Their time limit is longer than the time from open to their close, so even starting at open they can’t have all of it. Give them their own close, or a shorter limit."</span>
                <ul class="fit-list small">
                    {fit.into_iter().map(|f| {
                        let mine = own.iter().find(|d| d.email == f.email).cloned().unwrap_or_else(|| StudentPolicyView {
                            email: f.email.clone(),
                            name: f.name.clone(),
                            ..Default::default()
                        });
                        let who = if f.name.trim().is_empty() { f.email.clone() } else { f.name.clone() };
                        view! {
                            <li class="row g-2">
                                <span class="strong5">{who}</span>
                                <span class="faint">{misfit_line(&f)}</span>
                                {manages.then(|| view! {
                                    <button class="btn-link small" type="button"
                                        on:click=move |_| popup.set(Some(Which::Student(Some(Box::new(mine.clone())))))>"Set their own close…"</button>
                                })}
                            </li>
                        }
                    }).collect_view()}
                </ul>
            </div>
        </div>
    }
}

fn field_row(
    label: &'static str,
    f: Option<DateField>,
    file: Option<String>,
    say: fn(&str) -> String,
) -> AnyView {
    match f {
        Some(f) => {
            let edited = f.from == "course";
            let file = edited.then(|| file.as_deref().map_or_else(|| "not set".to_owned(), say));
            view! { {name(label, edited)}{value(say(&f.value), file)} }.into_any()
        }
        None => view! { <dt>{label}</dt><dd class="faint">"not set"</dd> }.into_any(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn own_policies_read_in_a_line() {
        let d = StudentPolicyView {
            email: "l@x".into(),
            name: "Linh".into(),
            open: None,
            due: Some("D".into()),
            late_due: Some("none".into()),
            note: String::new(),
            set_by: None,
            set_at: String::new(),
            earlier: false,
            ..Default::default()
        };
        let plain = |v: &str| {
            if v == "none" {
                "no deadline".to_owned()
            } else {
                v.to_owned()
            }
        };
        assert_eq!(own_line(&d, plain, &[]), "due D, no late work");
        let forever = StudentPolicyView {
            late_due: Some("always".into()),
            ..d
        };
        assert_eq!(own_line(&forever, plain, &[]), "due D, late work any time");
        let extra = StudentPolicyView {
            limits: [("time_limit", "1.5x"), ("attempts", "2")]
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect(),
            params: [("terminal".to_owned(), "false".to_owned())].into(),
            ..forever
        };
        let terminal = ParamSetting {
            name: "terminal".into(),
            label: "Terminal".into(),
            group: None,
            info: None,
            kind: pedagog_core::recipe::runtime::RuntimeKind::Bool,
            value: "true".into(),
            from: "default".into(),
            file: "true".into(),
        };
        assert_eq!(
            own_line(&extra, plain, &[terminal]),
            "due D, late work any time, 2 attempts, 1.5× the time, terminal: off"
        );
    }

    #[test]
    fn the_fit_warning_counts_students() {
        assert_eq!(fit_heading(1), "1 student can’t finish within their window");
        assert_eq!(
            fit_heading(3),
            "3 students can’t finish within their window"
        );
    }
}
