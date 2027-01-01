//! A course's members: searched and filtered in the browser, with a peek at
//! one (beside the list, or under the row on narrow screens). Instructors
//! change roles, edit given and family names, drop and restore; graders see
//! it read-only and may drop themselves. Adding people and importing a roster
//! are popups (`members_popups.rs`).

use leptos::prelude::*;
use leptos_router::hooks::use_params_map;
use pedagog_core::api::{Member, MemberChange};

use super::members_popups::{MembersPopup, Which};
use super::table::fuzzy;
use crate::cache::{Kind, invalidate, use_cached};
use crate::components::icons::Icon;
use crate::components::{Failed, Loading, Said};
use crate::session::use_session;
use crate::shell::Shell;

const PAGE: usize = 50;

/// What's shown: the search, one role or all, and dropped members or not.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub search: String,
    /// The roles shown; none chosen shows everyone.
    pub roles: Vec<&'static str>,
    pub dropped: bool,
}

/// The members `f` shows, by family then given name.
pub fn arrange<'a>(members: &'a [Member], f: &Filter) -> Vec<&'a Member> {
    let mut out: Vec<&Member> = members
        .iter()
        .filter(|m| f.dropped || m.dropped_at.is_none())
        .filter(|m| f.roles.is_empty() || f.roles.contains(&m.role.as_str()))
        .filter(|m| fuzzy(&format!("{} {}", m.name, m.email), &f.search))
        .collect();
    out.sort_by_cached_key(|m| {
        pedagog_core::names::sort_key(m.given.as_deref(), m.family.as_deref(), &m.email)
    });
    out
}

/// The filter's hover box: "Everyone", or the roles chosen.
pub fn roles_said(roles: &[&str]) -> String {
    if roles.is_empty() {
        return "Everyone".to_owned();
    }
    let plural: Vec<String> = ROLES
        .iter()
        .filter(|(r, _)| roles.contains(r))
        .map(|(_, label)| (*label).to_owned())
        .collect();
    format!("Only {}", plural.join(" and ").to_lowercase())
}

const ROLES: [(&str, &str); 3] = [
    ("instructor", "Instructors"),
    ("grader", "Graders"),
    ("student", "Students"),
];

/// "12 students · 3 staff" (active ones).
pub fn tally(members: &[Member]) -> String {
    let active = members.iter().filter(|m| m.dropped_at.is_none());
    let students = active.clone().filter(|m| m.role == "student").count();
    let staff = active.count() - students;
    format!(
        "{students} {} · {staff} staff",
        if students == 1 { "student" } else { "students" }
    )
}

/// What adding (or changing) someone did, in a line.
pub fn change_line(c: &MemberChange) -> String {
    match c.change.as_str() {
        "added" => format!("Added {} as {}", c.email, c.role),
        "restored" => format!("Restored {} as {}", c.email, c.role),
        "changed" => format!(
            "{}: {} → {}",
            c.email,
            c.from.as_deref().unwrap_or("?"),
            c.role
        ),
        _ => format!("{} is already {}", c.email, c.role),
    }
}

fn shown(m: &Member) -> String {
    if m.name.trim().is_empty() {
        m.email.clone()
    } else {
        m.name.clone()
    }
}

fn when(s: &str) -> String {
    crate::time::moment(s).map_or(s.to_owned(), |m| m.text)
}

fn is_narrow() -> bool {
    web_sys::window()
        .and_then(|w| w.match_media("(max-width: 900px)").ok().flatten())
        .is_some_and(|m| m.matches())
}

/// The route: `/courses/:course/members`.
#[component]
pub fn Members() -> impl IntoView {
    let params = use_params_map();
    let course = Signal::derive(move || params.with(|p| p.get("course").unwrap_or_default()));
    let session = use_session();
    let path = move || format!("/courses/{}/members?dropped=true", course.get());
    let list = use_cached(path, Kind::Revalidate, |path| async move {
        crate::api::get::<Vec<Member>>(&path).await
    });
    let refresh = move || invalidate(&format!("/courses/{}/members", course.get()));
    let manages = Signal::derive(move || super::manages(&session, &course.get()));
    let me = Signal::derive(move || session.me().map(|m| m.user.email).unwrap_or_default());
    let popup = RwSignal::new(None::<Which>);
    // Kept across refetches, so the search and the peek survive a change.
    let members = RwSignal::new(None::<Vec<Member>>);
    Effect::new(move || {
        if let Some(Ok(m)) = list.get() {
            members.set(Some(m));
        }
    });
    let loaded = Memo::new(move |_| members.with(Option::is_some));
    let failed = Memo::new(move |_| match list.get() {
        Some(Err(p)) => Some(p),
        _ => None,
    });
    view! {
        <Shell course=course>
            <div class="page-head" style="margin-bottom: 16px">
                <div class="stack g-1">
                    <h1 class="title">"Members"</h1>
                    <span class="small muted">{move || members.with(|m| m.as_deref().map(tally).unwrap_or_default())}</span>
                </div>
                {move || manages.get().then(|| view! {
                    <div class="row g-2">
                        <button class="btn btn-sm" type="button" on:click=move |_| popup.set(Some(Which::Add))><Icon name="usercheck" small=true/>"Add a person"</button>
                        <button class="btn btn-sm" type="button" on:click=move |_| popup.set(Some(Which::Import))><Icon name="upload" small=true/>"Import roster"</button>
                    </div>
                })}
            </div>
            {move || match (loaded.get(), failed.get()) {
                (true, _) => view! {
                    <List members=members course=course.get_untracked() manages=manages.get_untracked() me=me.get_untracked() refresh=refresh/>
                }.into_any(),
                (false, Some(p)) => view! { <Failed problem=p/> }.into_any(),
                (false, None) => view! { <Loading rows=6/> }.into_any(),
            }}
            {move || popup.get().map(|w| view! {
                <MembersPopup which=w course=course.get_untracked() close=move || popup.set(None) done=refresh/>
            })}
        </Shell>
    }
}

#[component]
fn List(
    members: RwSignal<Option<Vec<Member>>>,
    course: String,
    manages: bool,
    me: String,
    refresh: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let filter = RwSignal::new(Filter::default());
    let menu = RwSignal::new(false);
    let selected = RwSignal::new(None::<String>);
    let shown_n = RwSignal::new(PAGE);
    let narrow = RwSignal::new(is_narrow());
    let resized = window_event_listener(leptos::ev::resize, move |_| narrow.set(is_narrow()));
    on_cleanup(move || resized.remove());
    let arranged = Memo::new(move |_| {
        let f = filter.get();
        members.with(|m| {
            arrange(m.as_deref().unwrap_or_default(), &f)
                .into_iter()
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    let ctx = PeekCtx {
        said: RwSignal::new(None),
        refused: RwSignal::new(None),
        course: StoredValue::new(course),
        me: StoredValue::new(me),
        manages,
        refresh: StoredValue::new(Box::new(refresh) as Box<dyn Fn() + Send + Sync>),
    };
    let peek_of =
        move |email: &str| members.with(|m| m.iter().flatten().find(|m| m.email == email).cloned());
    // What the peek said is about the member it was said of.
    Effect::new(move || {
        selected.track();
        ctx.said.set(None);
        ctx.refused.set(None);
    });
    view! {
        <div class="toolbar rtools">
            <div class="search">
                <Icon name="search"/>
                <input class="input" type="search" placeholder="Search name or email" aria-label="Search members"
                    prop:value=move || filter.with(|f| f.search.clone())
                    on:input=move |e| filter.update(|f| f.search = event_target_value(&e))/>
            </div>
            <div class="pop-wrap">
                <button type="button" class="btn btn-sm btn-ghost icon-btn" class:is-on=move || filter.with(|f| !f.roles.is_empty())
                    data-tip=move || filter.with(|f| roles_said(&f.roles))
                    aria-label="Role" aria-haspopup="true" aria-expanded=move || menu.get().to_string() on:click=move |_| menu.update(|m| *m = !*m)>
                    <Icon name="filter"/>
                </button>
                {move || menu.get().then(|| view! {
                    <div class="menu pop-menu" role="group" aria-label="Roles shown">
                        <span class="xs faint">"Filter by"</span>
                        {ROLES.iter().map(|&(r, label)| view! {
                            <label class="check small">
                                <input type="checkbox" prop:checked=move || filter.with(|f| f.roles.contains(&r))
                                    on:change=move |e| {
                                        let on = event_target_checked(&e);
                                        filter.update(|f| {
                                            f.roles.retain(|x| *x != r);
                                            if on { f.roles.push(r); }
                                        });
                                    }/>
                                <span>{label}</span>
                            </label>
                        }).collect_view()}
                        <span class="xs faint">"None ticked shows everyone."</span>
                    </div>
                })}
            </div>
            <button type="button" class="btn btn-sm btn-ghost icon-btn" class:is-on=move || filter.with(|f| f.dropped)
                data-tip=move || if filter.with(|f| f.dropped) { "Showing dropped members too" } else { "Showing active members only" }
                aria-label="Show dropped members" aria-pressed=move || filter.with(|f| f.dropped).to_string()
                on:click=move |_| filter.update(|f| f.dropped = !f.dropped)>
                {move || if filter.with(|f| f.dropped) { view! { <Icon name="eye"/> } } else { view! { <Icon name="eyeoff"/> } }}
            </button>
        </div>
        <div class="tri" on:click=move |_| menu.set(false)>
            <div class="tri-list">
                <div class="flat-h"><span class="small muted num">{move || format!("{} shown", arranged.with(Vec::len))}</span></div>
                {move || arranged.with(Vec::is_empty).then(|| view! { <p class="small muted pad">"No members match."</p> })}
                {move || {
                    let all = arranged.get();
                    let left = all.len().saturating_sub(shown_n.get());
                    view! {
                        {all.into_iter().take(shown_n.get()).map(|m| {
                            let email = m.email.clone();
                            let on = email.clone();
                            let under = email.clone();
                            view! {
                                <button type="button" class="titem mitem" class:on=move || selected.with(|s| s.as_deref() == Some(on.as_str()))
                                    on:click=move |_| selected.update(|s| *s = if s.as_deref() == Some(email.as_str()) { None } else { Some(email.clone()) })>
                                    <span class="stack tname">
                                        <span class="strong5 ell">{shown(&m)}</span>
                                        {(!m.name.trim().is_empty()).then(|| view! { <span class="xs faint ell">{m.email.clone()}</span> })}
                                    </span>
                                    <span class="tbadges">
                                        {m.dropped_at.is_some().then(|| view! { <span class="badge b-outline">"dropped"</span> })}
                                        <span class=format!("chip chip-{}", m.role)>{m.role.clone()}</span>
                                    </span>
                                </button>
                                {move || (narrow.get() && selected.with(|s| s.as_deref() == Some(under.as_str())))
                                    .then(|| peek_of(&under).map(|m| view! { <div class="inpeek"><MemberPeek m=m ctx=ctx/></div> }))}
                            }
                        }).collect_view()}
                        {(left > 0).then(|| view! {
                            <button class="btn btn-sm btn-ghost more" type="button" on:click=move |_| shown_n.update(|n| *n += PAGE)>
                                {format!("Show {} more ({left} left)", left.min(PAGE))}
                            </button>
                        })}
                    }
                }}
            </div>
            {move || (!narrow.get()).then(|| view! {
                <aside class="tri-peek card">
                    {move || match selected.get().and_then(|e| peek_of(&e)) {
                        Some(m) => view! { <MemberPeek m=m ctx=ctx/> }.into_any(),
                        None => view! { <div class="card-pad small muted">"Pick someone to see more."</div> }.into_any(),
                    }}
                </aside>
            })}
        </div>
    }
}

#[derive(Clone, Copy)]
struct PeekCtx {
    said: RwSignal<Option<String>>,
    refused: RwSignal<Option<String>>,
    course: StoredValue<String>,
    me: StoredValue<String>,
    manages: bool,
    refresh: StoredValue<Box<dyn Fn() + Send + Sync>>,
}

/// One member: who added them and when; for instructors, their role, names,
/// and dropping or restoring them.
#[component]
fn MemberPeek(m: Member, ctx: PeekCtx) -> impl IntoView {
    let email = m.email.clone();
    let path = format!(
        "/courses/{}/members/{}",
        ctx.course.get_value(),
        String::from(js_sys::encode_uri_component(&email))
    );
    let (said, refused) = (ctx.said, ctx.refused);
    let busy = RwSignal::new(false);
    let given = RwSignal::new(m.given.clone().unwrap_or_default());
    let family = RwSignal::new(m.family.clone().unwrap_or_default());
    let dropped = m.dropped_at.is_some();
    let mine = ctx.me.get_value() == email;
    let role_now = RwSignal::new(m.role.clone());
    let confirming = RwSignal::new(false);
    let (given0, family0, role0) = (
        given.get_untracked(),
        family.get_untracked(),
        m.role.clone(),
    );
    let changed = {
        let (g, f, r) = (given0.clone(), family0.clone(), role0.clone());
        move || given.with(|x| *x != g) || family.with(|x| *x != f) || role_now.with(|x| *x != r)
    };
    let changed = StoredValue::new(changed);
    let complete =
        move || given.with(|g| !g.trim().is_empty()) && family.with(|f| !f.trim().is_empty());
    // Nothing happens until Save: the names, then the role, as changed.
    let save = {
        let path = path.clone();
        move |_| {
            let path = path.clone();
            let names = (given.get_untracked(), family.get_untracked());
            let names_changed = names.0 != given0 || names.1 != family0;
            let role = role_now.get_untracked();
            let role_changed = role != role0;
            busy.set(true);
            refused.set(None);
            said.set(None);
            leptos::task::spawn_local(async move {
                let mut lines = Vec::new();
                let mut failed = None;
                if names_changed {
                    let body =
                        serde_json::json!({ "given": names.0.trim(), "family": names.1.trim() });
                    match crate::api::put::<serde_json::Value>(&format!("{path}/name"), &body).await
                    {
                        Ok(_) => lines.push("Names saved.".to_owned()),
                        Err(p) => failed = Some(p.message),
                    }
                }
                if role_changed && failed.is_none() {
                    match crate::api::put::<MemberChange>(
                        &path,
                        &serde_json::json!({ "role": role }),
                    )
                    .await
                    {
                        Ok(c) => lines.push(change_line(&c)),
                        Err(p) => failed = Some(p.message),
                    }
                }
                if !lines.is_empty() {
                    said.set(Some(lines.join(" ")));
                    ctx.refresh.with_value(|r| r());
                }
                refused.set(failed);
                busy.set(false);
            });
        }
    };
    let membership = {
        let path = path.clone();
        let role = m.role.clone();
        move |drop: bool| {
            let path = path.clone();
            let role = role.clone();
            busy.set(true);
            refused.set(None);
            said.set(None);
            confirming.set(false);
            leptos::task::spawn_local(async move {
                let done = if drop {
                    crate::api::delete::<serde_json::Value>(&path)
                        .await
                        .map(|_| {
                            "Dropped. They keep their history, and can be restored.".to_owned()
                        })
                } else {
                    crate::api::put::<MemberChange>(&path, &serde_json::json!({ "role": role }))
                        .await
                        .map(|c| change_line(&c))
                };
                match done {
                    Ok(s) => {
                        said.set(Some(s));
                        ctx.refresh.with_value(|r| r());
                    }
                    Err(p) => refused.set(Some(p.message)),
                }
                busy.set(false);
            });
        }
    };
    let membership = StoredValue::new(membership);
    let who = shown(&m);
    // A popup: dropping takes their access (restorable), so it asks first.
    let confirm = move || {
        let who = who.clone();
        confirming.get().then(|| view! {
            <div class="backdrop">
                <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="drop-h">
                    <h2 class="dialog-h" id="drop-h">{if mine { "Drop yourself?".to_owned() } else { format!("Drop {who}?") }}</h2>
                    <div class="dialog-b">
                        <p>{if mine {
                            "You lose access to this course. An instructor can restore you.".to_owned()
                        } else {
                            "They lose access to this course and keep their submissions and history. You can restore them later.".to_owned()
                        }}</p>
                    </div>
                    <div class="dialog-f">
                        <button class="btn btn-ghost" type="button" on:click=move |_| confirming.set(false)>"Cancel"</button>
                        <button class="btn btn-danger" type="button" disabled=move || busy.get()
                            on:click=move |_| membership.with_value(|f| f(true))>{if mine { "Drop myself" } else { "Drop" }}</button>
                    </div>
                </div>
            </div>
        })
    };
    view! {
        <div class="card-head">
            <span class="stack"><span class="strong">{shown(&m)}</span><span class="xs faint">{m.email.clone()}</span></span>
            <span class=format!("chip chip-{}", m.role)>{m.role.clone()}</span>
        </div>
        <div class="card-pad stack g-3">
            <dl class="kv">
                <dt>"Joined"</dt><dd>{when(&m.joined_at)}<span class="faint">{format!(" · {}", m.source)}</span></dd>
                {m.added_by.clone().map(|b| view! { <dt>"Added by"</dt><dd>{b}</dd> })}
                {m.dropped_at.clone().map(|d| view! { <dt>"Dropped"</dt><dd>{when(&d)}</dd> })}
                {m.preferred.clone().map(|p| view! { <dt>"Goes by"</dt><dd>{p}<span class="faint">" (set by them)"</span></dd> })}
            </dl>
            {(ctx.manages && !dropped).then(|| view! {
                <div class="stack g-3">
                    <div class="grid2">
                        <label class="stack g-1 small">"Given name"
                            <input class="input" prop:value=move || given.get() on:input=move |e| given.set(event_target_value(&e))/>
                        </label>
                        <label class="stack g-1 small">"Family name"
                            <input class="input" prop:value=move || family.get() on:input=move |e| family.set(event_target_value(&e))/>
                        </label>
                    </div>
                    <label class="stack g-1 small">"Role"
                        <select class="input sel" prop:value=move || role_now.get() on:change=move |e| role_now.set(event_target_value(&e))>
                            {["student", "grader", "instructor"].into_iter().map(|r| view! {
                                <option value=r selected=move || role_now.with(|x| x == r)>{r}</option>
                            }).collect_view()}
                        </select>
                    </label>
                    <div class="row g-2">
                        <button class="btn btn-sm btn-primary" type="button" on:click=save
                            disabled=move || busy.get() || !changed.with_value(|c| c()) || !complete()>"Save changes"</button>
                        {move || changed.with_value(|c| c()).then(|| view! {
                            <button class="btn btn-sm btn-ghost" type="button"
                                on:click={ let (g, f, r) = (m.given.clone(), m.family.clone(), m.role.clone()); move |_| {
                                    given.set(g.clone().unwrap_or_default());
                                    family.set(f.clone().unwrap_or_default());
                                    role_now.set(r.clone());
                                } }>"Discard"</button>
                        })}
                        <span class="spacer"></span>
                        <button class="btn btn-sm btn-danger-outline" type="button" disabled=move || busy.get() || confirming.get()
                            on:click=move |_| confirming.set(true)>{if mine { "Drop myself" } else { "Drop" }}</button>
                    </div>
                </div>
            })}
            {move || said.get().map(|s| view! { <p class="small" role="status">{s}</p> })}
            {move || refused.get().map(|m| view! {
                <div class="alert alert-fail small" role="alert"><div class="body"><Said text=m/></div></div>
            })}
            {match (dropped, ctx.manages, mine) {
                (true, true, _) => Some(view! {
                    <div class="row g-2">
                        <button class="btn btn-sm" type="button" disabled=move || busy.get()
                            on:click=move |_| membership.with_value(|f| f(false))>
                            <Icon name="undo" small=true/>"Restore"
                        </button>
                    </div>
                }.into_any()),
                (false, true, _) => Some(view! { {confirm} }.into_any()),
                (false, false, true) => Some(view! {
                    <div class="row g-2">
                        <span class="spacer"></span>
                        <button class="btn btn-sm btn-danger-outline" type="button" disabled=move || busy.get() || confirming.get()
                            on:click=move |_| confirming.set(true)>"Drop myself"</button>
                    </div>
                    {confirm}
                }.into_any()),
                _ => None,
            }}
        </div>
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn member(name: &str, email: &str, role: &str) -> Member {
        let (given, family) = pedagog_core::names::split(name);
        Member {
            email: email.into(),
            name: pedagog_core::names::display(given.as_deref(), family.as_deref(), None),
            given,
            family,
            preferred: None,
            role: role.into(),
            source: "manual".into(),
            added_by: None,
            joined_at: "2026-08-20T12:00:00Z".into(),
            dropped_at: None,
        }
    }

    fn class() -> Vec<Member> {
        let mut gone = member("Okafor, Ade", "a.okafor@ufl.edu", "student");
        gone.dropped_at = Some("2026-09-01T12:00:00Z".into());
        vec![
            member("Nguyen, Linh", "l.nguyen@ufl.edu", "student"),
            member("Acosta, Farah", "f.acosta@ufl.edu", "student"),
            member("Brandt, Mia", "m.brandt@ufl.edu", "grader"),
            gone,
        ]
    }

    #[test]
    fn members_are_filtered_and_sorted_by_family_name() {
        let all = class();
        let emails = |f: &Filter| {
            arrange(&all, f)
                .iter()
                .map(|m| m.email.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            emails(&Filter::default()),
            ["f.acosta@ufl.edu", "m.brandt@ufl.edu", "l.nguyen@ufl.edu"],
            "dropped hidden"
        );
        let f = Filter {
            dropped: true,
            roles: vec!["student"],
            ..Default::default()
        };
        assert_eq!(
            emails(&f),
            ["f.acosta@ufl.edu", "l.nguyen@ufl.edu", "a.okafor@ufl.edu"]
        );
        let f = Filter {
            search: "acsota".into(),
            ..Default::default()
        };
        assert_eq!(emails(&f), ["f.acosta@ufl.edu"], "one typo");
        let f = Filter {
            roles: vec!["instructor", "grader"],
            ..Default::default()
        };
        assert_eq!(emails(&f), ["m.brandt@ufl.edu"], "several roles at once");
        assert_eq!(
            roles_said(&["grader", "instructor"]),
            "Only instructors and graders"
        );
        assert_eq!(roles_said(&[]), "Everyone");
        assert_eq!(tally(&all), "2 students · 1 staff");
    }

    #[test]
    fn changes_read_as_a_line() {
        let c = |change: &str, from: Option<&str>| MemberChange {
            email: "a@x".into(),
            role: "grader".into(),
            change: change.into(),
            from: from.map(str::to_owned),
        };
        assert_eq!(change_line(&c("added", None)), "Added a@x as grader");
        assert_eq!(
            change_line(&c("changed", Some("student"))),
            "a@x: student → grader"
        );
        assert_eq!(change_line(&c("unchanged", None)), "a@x is already grader");
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use leptos_router::components::Router;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::tests::member;
    use super::*;
    use crate::testing::{all, mount, text, until};

    wasm_bindgen_test_configure!(run_in_browser);

    fn list(manages: bool) -> web_sys::HtmlElement {
        let mut gone = member("Okafor, Ade", "a.okafor@ufl.edu", "student");
        gone.dropped_at = Some("2026-09-01T12:00:00Z".into());
        let members = RwSignal::new(Some(vec![
            member("Nguyen, Linh", "l.nguyen@ufl.edu", "student"),
            member("Brandt, Mia", "m.brandt@ufl.edu", "grader"),
            gone,
        ]));
        mount(move || {
            view! {
                <Router>
                    <List members=members course="c".into() manages=manages me="m.brandt@ufl.edu".into() refresh=|| ()/>
                </Router>
            }
        })
    }

    fn click(root: &web_sys::HtmlElement, css: &str) {
        root.query_selector(css)
            .unwrap()
            .unwrap_or_else(|| panic!("no {css}"))
            .unchecked_into::<web_sys::HtmlElement>()
            .click();
    }

    fn names(root: &web_sys::HtmlElement) -> Vec<String> {
        all(root, ".mitem .tname .strong5")
            .iter()
            .filter_map(|e| e.text_content())
            .collect()
    }

    #[wasm_bindgen_test]
    async fn the_list_filters_by_role_and_shows_dropped_on_request() {
        let page = list(true);
        until("the list", || names(&page) == ["Mia Brandt", "Linh Nguyen"]).await;
        assert_eq!(
            names(&page),
            ["Mia Brandt", "Linh Nguyen"],
            "by family name, dropped hidden"
        );
        click(&page, "button[aria-label='Show dropped members']");
        until("the dropped member", || names(&page).len() == 3).await;
        assert_eq!(names(&page).len(), 3);
        click(&page, "button[aria-label=Role]");
        until("the role menu", || {
            page.query_selector(".pop-menu label:nth-of-type(2) input")
                .unwrap()
                .is_some()
        })
        .await;
        click(&page, ".pop-menu label:nth-of-type(2) input");
        until("graders only", || names(&page) == ["Mia Brandt"]).await;
        assert_eq!(names(&page), ["Mia Brandt"], "graders only");
    }

    #[wasm_bindgen_test]
    async fn changes_wait_for_save_and_discard_puts_them_back() {
        let page = list(true);
        until("the rows", || all(&page, ".mitem").len() >= 2).await;
        click(&page, ".mitem:nth-of-type(2)");
        until("the peek's role", || {
            page.query_selector(".tri-peek select, .inpeek select")
                .unwrap()
                .is_some()
        })
        .await;
        let select: web_sys::HtmlSelectElement = page
            .query_selector(".tri-peek select, .inpeek select")
            .unwrap()
            .unwrap()
            .unchecked_into();
        assert_eq!(select.value(), "student");
        select.set_value("grader");
        select
            .dispatch_event(&web_sys::Event::new("change").unwrap())
            .unwrap();
        until("discard", || {
            text(&page, ".tri-peek, .inpeek").contains("Discard")
        })
        .await;
        assert!(text(&page, ".tri-peek, .inpeek").contains("Discard"));
        click(&page, ".tri-peek .btn-ghost, .inpeek .btn-ghost");
        until("the change put back", || {
            select.value() == "student" && !text(&page, ".tri-peek, .inpeek").contains("Discard")
        })
        .await;
        assert_eq!(
            select.value(),
            "student",
            "the dropdown shows the role again"
        );
        assert!(!text(&page, ".tri-peek, .inpeek").contains("Discard"));
    }

    #[wasm_bindgen_test]
    async fn instructors_manage_from_the_peek_and_graders_only_drop_themselves() {
        let page = list(true);
        until("the rows", || !all(&page, ".mitem").is_empty()).await;
        click(&page, ".mitem");
        until("the peek", || {
            let peek = text(&page, ".tri-peek, .inpeek");
            peek.contains("Save changes") && peek.contains("Role")
        })
        .await;
        let peek = text(&page, ".tri-peek, .inpeek");
        assert!(
            peek.contains("Save changes") && peek.contains("Role"),
            "{peek}"
        );
        let grader = list(false);
        until("the rows", || all(&grader, ".mitem").len() >= 2).await;
        let rows = all(&grader, ".mitem");
        rows[1].unchecked_ref::<web_sys::HtmlElement>().click();
        until("Linh's peek", || {
            text(&grader, ".tri-peek, .inpeek").contains("l.nguyen@ufl.edu")
        })
        .await;
        assert!(
            !text(&grader, ".tri-peek, .inpeek").contains("Drop"),
            "not their own row"
        );
        rows[0].unchecked_ref::<web_sys::HtmlElement>().click();
        until("drop myself", || {
            text(&grader, ".tri-peek, .inpeek").contains("Drop myself")
        })
        .await;
        assert!(text(&grader, ".tri-peek, .inpeek").contains("Drop myself"));
    }
}
