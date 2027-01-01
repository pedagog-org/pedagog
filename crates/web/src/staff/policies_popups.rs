//! The Policies tab's popups: changing the assignment's dates or limits (or
//! resetting them to the file's), a student's own policy, importing students'
//! own policies from a CSV, and removing one.

use leptos::prelude::*;
use pedagog_core::api::{DateField, Member, PolicyImport, PolicyShown, StudentPolicyView};
use pedagog_core::recipe::policy::{KEYS, workspace_key};

use super::policies::{said, said_late};
use super::policies_fit::{
    Layers, edits, extensions, own_note, own_warning, wide_note, wide_warnings,
};
use super::policies_limits::LimitRow;
use super::policies_params::{self as params, ParamRow};
use crate::components::dropzone::{Dropzone, Takes};
use crate::components::icons::Icon;
use crate::components::{Said, Warned};

#[derive(Clone, Debug, PartialEq)]
pub enum Which {
    Course,
    /// The assignment's limits: attempts, counting and the workspace group.
    Limits,
    /// Add (`None`) or edit a student's own policy.
    Student(Option<Box<StudentPolicyView>>),
    Import,
    /// Remove this student's own policy.
    Remove(String),
}

/// One date's choice: what's below it (the file's, or the assignment's for a
/// student), a time (a `datetime-local` value), or the special value
/// (`always` to open, `none` for a deadline).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    Below,
    At(String),
    /// `always` or `none`.
    Special(String),
}

/// A stored value as a pick.
fn pick_of(value: Option<&str>, to_input: impl Fn(&str) -> String) -> Pick {
    match value {
        None => Pick::Below,
        Some(v @ ("always" | "none")) => Pick::Special(v.to_owned()),
        Some(v) => Pick::At(to_input(v)),
    }
}

/// A pick as the api wants it (`None`: leave it to what's below), given a
/// converter from `datetime-local` to RFC 3339.
pub fn value_of(p: &Pick, from_input: impl Fn(&str) -> Option<String>) -> Option<String> {
    match p {
        Pick::Below => None,
        Pick::Special(word) => Some(word.clone()),
        Pick::At(v) => from_input(v),
    }
}

/// A new due date past the late-until below it moves late-until along, keeping
/// the same late window: `(due, late)` below and the new due, in ms.
pub fn grace_fill(below: (Option<f64>, Option<f64>), new_due: f64) -> Option<f64> {
    match below {
        (Some(due), Some(late)) if new_due > late => Some(new_due + (late - due)),
        _ => None,
    }
}

/// Where a new time starts: the date below it when that's a time, else now.
pub fn start_at(
    below: Option<&str>,
    to_input: impl Fn(&str) -> Option<String>,
    now: impl FnOnce() -> String,
) -> String {
    below
        .filter(|v| !matches!(*v, "always" | "none"))
        .and_then(to_input)
        .unwrap_or_else(now)
}

fn to_input(v: &str) -> String {
    crate::time::to_input(v).unwrap_or_default()
}

fn from_input(v: &str) -> Option<String> {
    crate::time::from_input(v)
}

const OPENS: &[(&str, &str)] = &[("always", "Always")];
const DUE: &[(&str, &str)] = &[("none", "No deadline")];
const LATE: &[(&str, &str)] = &[("none", "Never"), ("always", "Always")];

/// A date as its line shows it: "Always", "Dec 22 · 11:59 PM".
fn capital(v: String) -> String {
    let mut c = v.chars();
    c.next()
        .map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

/// One date's line in a `.lrows` list, like a limit's: its value, marked
/// when edited; clicking it opens the choices: what's below, a time, or the
/// special values.
#[component]
fn PickRow(
    label: &'static str,
    icon: &'static str,
    pick: RwSignal<Pick>,
    /// The date below, as stored (`None`: not set).
    below: Option<String>,
    /// Whose date is below: "The file’s", "The assignment’s".
    whose: &'static str,
    say: fn(&str) -> String,
    /// The special words it offers and their labels (`none` → "Never").
    specials: &'static [(&'static str, &'static str)],
    /// The line whose choices are open; one at a time.
    open: RwSignal<Option<String>>,
) -> impl IntoView {
    let below = StoredValue::new(below);
    let below_said =
        move || below.with_value(|b| b.as_deref().map_or_else(|| "not set".to_owned(), say));
    let kind = move || match pick.get() {
        Pick::Below => "below".to_owned(),
        Pick::At(_) => "at".to_owned(),
        Pick::Special(w) => w,
    };
    let now = move || match pick.get() {
        Pick::Below => below_said(),
        Pick::At(v) => from_input(&v).map_or(v, |iso| say(&iso)),
        Pick::Special(w) => say(&w),
    };
    let edited = move || pick.with(|p| !matches!(p, Pick::Below));
    let is_open = move || open.with(|o| o.as_deref() == Some(label));
    let choose = move |k: &str| {
        pick.set(match k {
            "at" => Pick::At(match pick.get_untracked() {
                Pick::At(v) => v,
                _ => below.with_value(|b| {
                    start_at(b.as_deref(), crate::time::to_input, || {
                        to_input(&crate::time::iso_now())
                    })
                }),
            }),
            "below" => Pick::Below,
            w => Pick::Special(w.to_owned()),
        });
    };
    let time = move || match pick.get() {
        Pick::At(v) => Some(view! {
            <input class="input sel" type="datetime-local" aria-label=format!("{label}: time") prop:value=v
                on:input=move |e| pick.set(Pick::At(event_target_value(&e)))/>
        }),
        _ => None,
    };
    let radio = move |k: &'static str, text: String| {
        view! {
            <label class="lrow-pick">
                <input type="radio" name=format!("date-{label}") prop:checked=move || kind() == k on:change=move |_| choose(k)/>
                <span>{text}</span>
                {move || (k == "at" && kind() == "at").then(time)}
            </label>
        }
    };
    view! {
        <button type="button" class="lrow" aria-expanded=move || is_open().to_string()
            on:click=move |_| open.update(|o| *o = if o.as_deref() == Some(label) { None } else { Some(label.to_owned()) })>
            <span class="lrow-ic"><Icon name=icon/></span>
            <span class="lrow-name">
                {move || edited().then(|| view! { <span class="edit-dot" aria-hidden="true"></span> })}
                {label}
                {move || edited().then(|| view! { <span class="sr-only">" (edited)"</span> })}
            </span>
            <span class="lrow-now">
                <span>{move || capital(now())}</span>
                {move || edited().then(|| view! { <span class="lrow-was">"· "<s>{capital(below_said())}</s></span> })}
                <span class="lrow-chev" aria-hidden="true">{move || if is_open() { "▾" } else { "›" }}</span>
            </span>
        </button>
        {move || is_open().then(|| view! {
            <div class="lrow-edit" role="radiogroup" aria-label=label>
                {radio("below", format!("{whose} ({})", below_said()))}
                {radio("at", "A time".to_owned())}
                {specials.iter().map(|&(w, t)| radio(w, t.to_owned())).collect_view()}
            </div>
        })}
    }
}

/// The students whose name or email matches, at most `most`.
pub fn matching<'a>(list: &'a [Member], search: &str, most: usize) -> Vec<&'a Member> {
    list.iter()
        .filter(|m| super::table::fuzzy(&format!("{} {}", m.name, m.email), search))
        .take(most)
        .collect()
}

/// A chosen student: their name and email.
#[component]
fn Picked(name: String, email: String) -> impl IntoView {
    let named = !name.trim().is_empty();
    view! {
        <span class="row g-2">
            <span class="strong5">{if named { name } else { email.clone() }}</span>
            {named.then(|| view! { <span class="xs faint">{email}</span> })}
        </span>
    }
}

/// Picks one of the course's students by name or email, listing each with
/// both (the browser's own autocomplete is off).
#[component]
fn StudentPick(email: RwSignal<String>, students: Signal<Vec<Member>>) -> impl IntoView {
    const MOST: usize = 8;
    let search = RwSignal::new(String::new());
    let lit = RwSignal::new(0usize);
    let open = RwSignal::new(false);
    let input = NodeRef::<leptos::html::Input>::new();
    let shown = move || {
        students.with(|l| {
            matching(l, &search.get(), MOST)
                .into_iter()
                .cloned()
                .collect::<Vec<_>>()
        })
    };
    let choose = move |m: &Member| {
        email.set(m.email.clone());
        search.set(String::new());
        open.set(false);
    };
    let keys = move |e: web_sys::KeyboardEvent| {
        let n = shown().len();
        match e.key().as_str() {
            "ArrowDown" if n > 0 => {
                e.prevent_default();
                open.set(true);
                lit.update(|i| *i = (*i + 1) % n);
            }
            "ArrowUp" if n > 0 => {
                e.prevent_default();
                lit.update(|i| *i = (*i + n - 1) % n);
            }
            "Enter" => {
                e.prevent_default();
                if let Some(m) = shown().get(lit.get_untracked()) {
                    choose(m);
                }
            }
            "Escape" if open.get_untracked() => {
                e.stop_propagation();
                open.set(false);
            }
            _ => {}
        }
    };
    view! {
        <div class="stack g-1 small">
            "Student"
            {move || {
                let chosen = email.get();
                if chosen.is_empty() {
                    view! {
                        <div class="search pick">
                            <Icon name="search"/>
                            <input class="input" type="text" node_ref=input autocomplete="off" spellcheck="false"
                                placeholder="Search name or email" aria-label="Student"
                                role="combobox" aria-autocomplete="list" aria-controls="dp-students"
                                aria-expanded=move || open.get().to_string()
                                prop:value=move || search.get()
                                on:input=move |e| { search.set(event_target_value(&e)); lit.set(0); open.set(true); }
                                on:focus=move |_| open.set(true)
                                on:blur=move |_| open.set(false)
                                on:keydown=keys/>
                            {move || open.get().then(|| {
                                let list = shown();
                                view! {
                                    <ul class="menu pick-list" id="dp-students" role="listbox">
                                        {if list.is_empty() {
                                            view! { <li class="menu-item faint">"No student matches"</li> }.into_any()
                                        } else {
                                            list.into_iter().enumerate().map(|(i, m)| {
                                                let pick = m.clone();
                                                view! {
                                                    <li class="menu-item" role="option"
                                                        class:is-active=move || lit.get() == i
                                                        aria-selected=move || (lit.get() == i).to_string()
                                                        on:mousedown=move |e| { e.prevent_default(); choose(&pick); }
                                                        on:mouseenter=move |_| lit.set(i)>
                                                        <Picked name=m.name.clone() email=m.email.clone()/>
                                                    </li>
                                                }
                                            }).collect_view().into_any()
                                        }}
                                    </ul>
                                }
                            })}
                        </div>
                    }.into_any()
                } else {
                    let name = students.with(|l| l.iter().find(|m| m.email == chosen).map(|m| m.name.clone())).unwrap_or_default();
                    view! {
                        <div class="row g-2 picked">
                            <Picked name=name email=chosen/>
                            <button class="btn btn-sm btn-ghost" type="button"
                                on:click=move |_| { email.set(String::new()); request_animation_frame(move || { if let Some(i) = input.get() { let _ = i.focus(); } }); }>"Change"</button>
                        </div>
                    }.into_any()
                }
            }}
        </div>
    }
}

/// Where a popup says what a save did: its words, and the save's warnings.
#[derive(Clone, Copy)]
struct Saved {
    said_back: RwSignal<Option<String>>,
    warned: RwSignal<Vec<String>>,
}

impl Saved {
    fn show(self, said: String, warnings: Vec<String>) {
        self.warned.set(warnings);
        self.said_back.set(Some(said));
    }
}

#[component]
pub fn PolicyPopup(
    which: Which,
    base: String,
    policy: Option<PolicyShown>,
    /// The students with their own policy, to check a change against.
    #[prop(optional)]
    own: Vec<StudentPolicyView>,
    close: impl Fn() + Copy + Send + Sync + 'static,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let busy = RwSignal::new(false);
    let said_back = RwSignal::new(None::<String>);
    let refused = RwSignal::new(None::<String>);
    // A save's warnings about the values then in effect.
    let warned = RwSignal::new(Vec::<String>::new());
    let saved = Saved { said_back, warned };
    let policy = policy.unwrap_or_default();
    let (title, body, go): (String, AnyView, AnyView) = match which {
        Which::Course => course(&base, &policy, &own, busy, refused, done, close),
        Which::Limits => limits(&base, &policy, &own, busy, saved, refused, done, close),
        Which::Student(d) => student(&base, &policy, d.map(|d| *d), busy, saved, refused, done),
        Which::Import => import(&base, busy, said_back, refused, done),
        Which::Remove(email) => remove(&base, email, busy, said_back, refused, done),
    };
    view! {
        <div class="backdrop">
            <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="dp-h">
                <h2 class="dialog-h" id="dp-h">{title}</h2>
                <div class="dialog-b stack g-4">
                    <div class="stack g-4" class:is-hidden=move || said_back.with(Option::is_some)>{body}</div>
                    {move || said_back.get().map(|s| view! { <p role="status">{s}</p> })}
                    {move || {
                        let w = warned.get();
                        let n = w.len();
                        (n > 0).then(|| view! {
                            <div class="alert alert-warn"><span class="ic" aria-hidden="true">"!"</span><div class="body">
                                <span class="strong">{format!("{n} {}", if n == 1 { "warning" } else { "warnings" })}</span>
                                {w.into_iter().map(|w| view! { <Warned text=w/> }).collect_view()}
                            </div></div>
                        })
                    }}
                    {move || refused.get().map(|m| view! {
                        <div class="alert alert-fail small" role="alert"><div class="body"><Said text=m/></div></div>
                    })}
                </div>
                <div class="dialog-f">
                    {move || if said_back.with(Option::is_some) {
                        view! { <button class="btn btn-primary" type="button" on:click=move |_| close()>"Done"</button> }.into_any()
                    } else {
                        view! { <button class="btn btn-ghost" type="button" on:click=move |_| close()>"Cancel"</button> }.into_any()
                    }}
                    <span class:is-hidden=move || said_back.with(Option::is_some)>{go}</span>
                </div>
            </div>
        </div>
    }
}

fn course(
    base: &str,
    d: &PolicyShown,
    own: &[StudentPolicyView],
    busy: RwSignal<bool>,
    refused: RwSignal<Option<String>>,
    done: impl Fn() + Copy + Send + Sync + 'static,
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> (String, AnyView, AnyView) {
    let course_value = |f: &Option<DateField>| {
        f.as_ref()
            .filter(|f| f.from == "course")
            .map(|f| f.value.clone())
    };
    let start = [
        course_value(&d.open),
        course_value(&d.due),
        course_value(&d.late_due),
    ];
    let picks = start
        .clone()
        .map(|v| RwSignal::new(pick_of(v.as_deref(), to_input)));
    let [open, due, late] = picks;
    let file = d.file.clone();
    let open_line = RwSignal::new(None);
    let path = format!("{base}/policy");
    let save = move |_| {
        let names = ["open", "due", "late_due"];
        let mut set = serde_json::Map::new();
        let mut reset = Vec::new();
        for (i, p) in [open, due, late].iter().enumerate() {
            let now = p.get_untracked();
            if now == pick_of(start[i].as_deref(), to_input) {
                continue;
            }
            match value_of(&now, from_input) {
                Some(v) => {
                    set.insert(names[i].to_owned(), v.into());
                }
                None => reset.push(names[i]),
            }
        }
        if set.is_empty() && reset.is_empty() {
            return close();
        }
        let path = path.clone();
        busy.set(true);
        refused.set(None);
        leptos::task::spawn_local(async move {
            let mut saved = false;
            if !set.is_empty() {
                match crate::api::put::<PolicyShown>(&path, &serde_json::Value::Object(set)).await {
                    Ok(_) => saved = true,
                    Err(p) => {
                        refused.set(Some(p.message));
                        busy.set(false);
                        return;
                    }
                }
            }
            if !reset.is_empty() {
                match crate::api::delete::<PolicyShown>(&format!(
                    "{path}?fields={}",
                    reset.join(",")
                ))
                .await
                {
                    Ok(_) => saved = true,
                    Err(p) => refused.set(Some(p.message)),
                }
            }
            if saved {
                done();
                if refused.with_untracked(Option::is_none) {
                    close();
                }
            }
            busy.set(false);
        });
    };
    let (layers, own) = (
        StoredValue::new(Layers::of(d)),
        StoredValue::new(extensions(own)),
    );
    let warnings = move || {
        let dates = [open, due, late].map(|p| value_of(&p.get(), from_input));
        layers
            .with_value(|l| {
                let changed = l.as_ref()?.with_dates(edits(dates, [])?.dates);
                Some(own.with_value(|own| wide_warnings(&changed, own)))
            })
            .unwrap_or_default()
    };
    let body = view! {
        <p class="small muted">"Each date is the assignment file’s unless you change it here. Click one to change it. “No deadline” takes the file’s away; without a due date there’s no late window either."</p>
        <div class="lrows">
            <PickRow label="Opens" icon="calendar" pick=open below=file.open.clone() whose="The file’s" say=said specials=OPENS open=open_line/>
            <PickRow label="Due" icon="clock" pick=due below=file.due.clone() whose="The file’s" say=said specials=DUE open=open_line/>
            <PickRow label="Late until" icon="late" pick=late below=file.late_due.clone() whose="The file’s" say=said_late specials=LATE open=open_line/>
        </div>
        {wide_note(warnings)}
    }
    .into_any();
    let go = view! { <button class="btn btn-primary" type="button" disabled=move || busy.get() on:click=save>"Save"</button> }.into_any();
    ("Change the assignment’s dates".to_owned(), body, go)
}

/// One limit in a popup: its key, its pick, where it started, and what's
/// below it.
type LimitPick = (
    &'static str,
    RwSignal<Option<String>>,
    Option<String>,
    String,
);

#[allow(clippy::too_many_arguments)]
fn limits(
    base: &str,
    d: &PolicyShown,
    own: &[StudentPolicyView],
    busy: RwSignal<bool>,
    saved_to: Saved,
    refused: RwSignal<Option<String>>,
    done: impl Fn() + Copy + Send + Sync + 'static,
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> (String, AnyView, AnyView) {
    let picks: Vec<LimitPick> = KEYS
        .iter()
        .filter_map(|&k| d.limit(k).map(|s| (k, s)))
        .map(|(k, s)| {
            let start = (s.from == "course").then(|| s.value.clone());
            (k, RwSignal::new(start.clone()), start, s.file.clone())
        })
        .collect();
    let picks = StoredValue::new(picks);
    let lines = params::picks(
        d,
        |p| (p.from == "course").then(|| p.value.clone()),
        |p| p.file.clone(),
    );
    let flat = StoredValue::new(lines.concat());
    let path = format!("{base}/policy");
    let save = move |_| {
        let mut set = serde_json::Map::new();
        let mut reset = Vec::new();
        picks.with_value(|ps| {
            for (k, pick, start, _) in ps {
                match pick.get_untracked() {
                    now if now == *start => {}
                    Some(v) => {
                        set.insert((*k).to_owned(), v.into());
                    }
                    None => reset.push((*k).to_owned()),
                }
            }
        });
        let mut changed = serde_json::Map::new();
        flat.with_value(|ps| {
            for p in ps {
                match p.pick.get_untracked() {
                    now if now == p.start => {}
                    Some(v) => {
                        changed.insert(p.param.name.clone(), v.into());
                    }
                    None => reset.push(format!("params.{}", p.param.name)),
                }
            }
        });
        // Only a save that changes a runtime param shows what it warns.
        let params_changed = !changed.is_empty() || reset.iter().any(|f| f.starts_with("params."));
        if !changed.is_empty() {
            set.insert("params".to_owned(), changed.into());
        }
        if set.is_empty() && reset.is_empty() {
            return close();
        }
        let path = path.clone();
        busy.set(true);
        refused.set(None);
        leptos::task::spawn_local(async move {
            let mut saved = None;
            if !set.is_empty() {
                match crate::api::put::<PolicyShown>(&path, &serde_json::Value::Object(set)).await {
                    Ok(d) => saved = Some(d.warnings),
                    Err(p) => {
                        refused.set(Some(p.message));
                        busy.set(false);
                        return;
                    }
                }
            }
            if !reset.is_empty() {
                match crate::api::delete::<PolicyShown>(&format!(
                    "{path}?fields={}",
                    reset.join(",")
                ))
                .await
                {
                    Ok(d) => saved = Some(d.warnings),
                    Err(p) => refused.set(Some(p.message)),
                }
            }
            if let Some(warnings) = saved {
                done();
                if params_changed && !warnings.is_empty() {
                    saved_to.show("Saved.".to_owned(), warnings);
                } else if refused.with_untracked(Option::is_none) {
                    close();
                }
            }
            busy.set(false);
        });
    };
    let open = RwSignal::new(None);
    let row = move |(k, pick, _, file): &LimitPick| {
        view! { <LimitRow key=k pick=*pick below=file.clone() whose="The file’s" open=open/> }
    };
    let workspace = d.workspace;
    let (layers, own) = (
        StoredValue::new(Layers::of(d)),
        StoredValue::new(extensions(own)),
    );
    let warnings = move || {
        let now: Vec<_> =
            picks.with_value(|ps| ps.iter().map(|(k, p, ..)| (*k, p.get())).collect());
        layers
            .with_value(|l| {
                let changed = l.as_ref()?.with_limits(now)?;
                Some(own.with_value(|own| wide_warnings(&changed, own)))
            })
            .unwrap_or_default()
    };
    let body = view! {
        <p class="small muted">"Each limit is the assignment file’s unless you change it here. Click one to change it."</p>
        <div class="stack g-2">
            <h3 class="lrows-h">"Attempts"</h3>
            <div class="lrows">{picks.with_value(|ps| ps.iter().filter(|p| !workspace_key(p.0)).map(row).collect_view())}</div>
        </div>
        {workspace.then(|| view! {
            <div class="stack g-2">
                <h3 class="lrows-h">"Workspace"</h3>
                <div class="lrows">
                    {picks.with_value(|ps| ps.iter().filter(|p| workspace_key(p.0)).map(row).collect_view())}
                    {lines.into_iter().map(|line| view! { <ParamRow line=line whose="The file’s" open=open/> }).collect_view()}
                </div>
            </div>
        })}
        {wide_note(warnings)}
    }
    .into_any();
    let go = view! { <button class="btn btn-primary" type="button" disabled=move || busy.get() on:click=save>"Save"</button> }.into_any();
    ("Change the assignment’s limits".to_owned(), body, go)
}

#[allow(clippy::too_many_arguments)]
fn student(
    base: &str,
    d: &PolicyShown,
    editing: Option<StudentPolicyView>,
    busy: RwSignal<bool>,
    saved_to: Saved,
    refused: RwSignal<Option<String>>,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> (String, AnyView, AnyView) {
    let value = |f: &Option<DateField>| f.as_ref().map(|f| f.value.clone());
    let (a_open, a_due, a_late) = (value(&d.open), value(&d.due), value(&d.late_due));
    let email = RwSignal::new(
        editing
            .as_ref()
            .map(|e| e.email.clone())
            .unwrap_or_default(),
    );
    let note = RwSignal::new(editing.as_ref().map(|e| e.note.clone()).unwrap_or_default());
    let open = RwSignal::new(pick_of(
        editing.as_ref().and_then(|e| e.open.as_deref()),
        to_input,
    ));
    let due = RwSignal::new(pick_of(
        editing.as_ref().and_then(|e| e.due.as_deref()),
        to_input,
    ));
    let late = RwSignal::new(pick_of(
        editing.as_ref().and_then(|e| e.late_due.as_deref()),
        to_input,
    ));
    let late_touched = RwSignal::new(editing.as_ref().is_some_and(|e| e.late_due.is_some()));
    // A later due date takes late-until along, keeping the assignment's late window.
    let below = (
        a_due.as_deref().and_then(crate::time::millis),
        a_late.as_deref().and_then(crate::time::millis),
    );
    Effect::new(move || {
        if let Pick::At(v) = due.get()
            && !late_touched.get_untracked()
            && let Some(ms) = from_input(&v).as_deref().and_then(crate::time::millis)
            && let Some(l) = grace_fill(below, ms)
        {
            let iso = String::from(
                js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(l)).to_iso_string(),
            );
            late.set(Pick::At(to_input(&iso)));
        }
    });
    Effect::new(move || {
        late.track();
        if !matches!(late.get_untracked(), Pick::Below)
            && due.with_untracked(|d| matches!(d, Pick::Below))
        {
            late_touched.set(true);
        }
    });
    let students = crate::cache::use_cached(
        {
            let course = base.split('/').nth(2).unwrap_or_default().to_owned();
            move || format!("/courses/{course}/members?role=student")
        },
        crate::cache::Kind::Revalidate,
        |path| async move { crate::api::get::<Vec<Member>>(&path).await },
    );
    // The limits this popup changes; others they have (from a CSV or hammer) are kept.
    let had = editing
        .as_ref()
        .map(|e| e.limits.clone())
        .unwrap_or_default();
    let own: Vec<(&'static str, RwSignal<Option<String>>, String)> = own_keys(d.workspace)
        .into_iter()
        .map(|k| {
            let below = d.limit(k).map(|s| s.value.clone()).unwrap_or_default();
            (k, RwSignal::new(had.get(k).cloned()), below)
        })
        .collect();
    let kept: Vec<(String, String)> = had
        .into_iter()
        .filter(|(k, _)| !own.iter().any(|o| o.0 == k))
        .collect();
    let (own, kept) = (StoredValue::new(own), StoredValue::new(kept));
    // Their own runtime params; those the assignment no longer has are dropped.
    let had_params = editing
        .as_ref()
        .map(|e| e.params.clone())
        .unwrap_or_default();
    let param_lines = params::picks(d, |p| had_params.get(&p.name).cloned(), |p| p.value.clone());
    let had_params = StoredValue::new(had_params);
    let own_params = StoredValue::new(param_lines.concat());
    let open_limit = RwSignal::new(None);
    let adding = editing.is_none();
    let base = base.to_owned();
    let save = move |_| {
        let who = email.get_untracked().trim().to_lowercase();
        if who.is_empty() {
            return;
        }
        let mut body = serde_json::json!({ "note": note.get_untracked() });
        for (k, p) in [("open", open), ("due", due), ("late_due", late)] {
            if let Some(v) = value_of(&p.get_untracked(), from_input) {
                body[k] = v.into();
            }
        }
        kept.with_value(|kept| {
            for (k, v) in kept {
                body[k] = v.clone().into();
            }
        });
        own.with_value(|own| {
            for (k, p, _) in own {
                if let Some(v) = p.get_untracked() {
                    body[*k] = v.into();
                }
            }
        });
        let mine: serde_json::Map<String, serde_json::Value> = own_params.with_value(|ps| {
            ps.iter()
                .filter_map(|p| {
                    p.pick
                        .get_untracked()
                        .map(|v| (p.param.name.clone(), v.into()))
                })
                .collect()
        });
        // Only a save that changes a runtime param shows what it warns.
        let params_changed = had_params.with_value(|had| {
            mine.len() != had.len()
                || mine
                    .iter()
                    .any(|(k, v)| had.get(k).map(String::as_str) != v.as_str())
        });
        if !mine.is_empty() {
            body["params"] = mine.into();
        }
        let path = format!(
            "{base}/policy/students/{}",
            String::from(js_sys::encode_uri_component(&who))
        );
        busy.set(true);
        refused.set(None);
        leptos::task::spawn_local(async move {
            match crate::api::put::<StudentPolicyView>(&path, &body).await {
                Ok(d) => {
                    let warnings = if params_changed {
                        d.warnings
                    } else {
                        Vec::new()
                    };
                    saved_to.show(format!("{who} has their own policy now."), warnings);
                    done();
                }
                Err(p) => refused.set(Some(p.message)),
            }
            busy.set(false);
        });
    };
    let any = move || {
        [open, due, late]
            .iter()
            .any(|p| !p.with(|p| matches!(p, Pick::Below)))
            || own.with_value(|own| own.iter().any(|(_, p, _)| p.with(Option::is_some)))
            || own_params.with_value(|ps| ps.iter().any(|p| p.pick.with(Option::is_some)))
            || kept.with_value(|kept| !kept.is_empty())
    };
    let layers = StoredValue::new(Layers::of(d));
    let warning = move || {
        let dates = [open, due, late].map(|p| value_of(&p.get(), from_input));
        let limits: Vec<(String, String)> = own.with_value(|own| {
            own.iter()
                .filter_map(|(k, p, _)| p.get().map(|v| ((*k).to_owned(), v)))
                .collect()
        });
        let mine = kept.with_value(|kept| {
            edits(
                dates,
                kept.iter()
                    .chain(&limits)
                    .map(|(k, v)| (k.as_str(), v.as_str())),
            )
        })?;
        layers.with_value(|l| l.as_ref()?.misfit(Some(&mine)).map(own_warning))
    };
    let body = view! {
        {if adding {
            view! {
                <StudentPick email=email students=Signal::derive(move || students.get().and_then(Result::ok).unwrap_or_default())/>
            }.into_any()
        } else {
            let name = editing.as_ref().map(|e| e.name.clone()).unwrap_or_default();
            view! { <div class="stack g-1 small">"Student"<Picked name=name email=email.get_untracked()/></div> }.into_any()
        }}
        <p class="small muted">"Each setting is the assignment’s unless changed here. Click one to change it."</p>
        <div class="lrows">
            <PickRow label="Opens" icon="calendar" pick=open below=a_open.clone() whose="The assignment’s" say=said specials=OPENS open=open_limit/>
            <PickRow label="Due" icon="clock" pick=due below=a_due.clone() whose="The assignment’s" say=said specials=DUE open=open_limit/>
            <PickRow label="Late until" icon="late" pick=late below=a_late.clone() whose="The assignment’s" say=said_late specials=LATE open=open_limit/>
            {own.with_value(|own| own.iter().map(|(k, pick, below)| view! {
                <LimitRow key=k pick=*pick below=below.clone() whose="The assignment’s" open=open_limit times=true/>
            }).collect_view())}
            {param_lines.into_iter().map(|line| view! {
                <ParamRow line=line whose="The assignment’s" open=open_limit/>
            }).collect_view()}
        </div>
        <label class="stack g-1 small">"Note (staff see it)"
            <input class="input" placeholder="e.g. DRC accommodation" prop:value=move || note.get() on:input=move |e| note.set(event_target_value(&e))/>
        </label>
        {own_note(warning)}
    }
    .into_any();
    let go = view! {
        <button class="btn btn-primary" type="button" disabled=move || busy.get() || !any() || email.with(|e| !e.contains('@'))
            on:click=save>"Save"</button>
    }
    .into_any();
    (
        if adding {
            "Give a student their own policy"
        } else {
            "Change their policy"
        }
        .to_owned(),
        body,
        go,
    )
}

fn import(
    base: &str,
    busy: RwSignal<bool>,
    said_back: RwSignal<Option<String>>,
    refused: RwSignal<Option<String>>,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> (String, AnyView, AnyView) {
    let file = RwSignal::new_local(None::<web_sys::File>);
    let preview = RwSignal::new(None::<PolicyImport>);
    let path = format!("{base}/policy/students/import");
    let send = move |dry: bool| {
        let Some(f) = file.get_untracked() else {
            return;
        };
        let path = format!("{path}{}", if dry { "?dry_run=true" } else { "" });
        busy.set(true);
        refused.set(None);
        leptos::task::spawn_local(async move {
            match crate::api::post_file::<PolicyImport>(&path, "text/csv", &f).await {
                Ok(r) if dry => preview.set(Some(r)),
                Ok(r) => {
                    said_back.set(Some(import_line(&r, false)));
                    done();
                }
                Err(p) => refused.set(Some(p.message)),
            }
            busy.set(false);
        });
    };
    let send = StoredValue::new(send);
    let take = move |f: Option<web_sys::File>| {
        file.set(f);
        preview.set(None);
        refused.set(None);
    };
    let body = view! {
        {move || match file.get() {
            None => view! {
                <Dropzone title="Drop the CSV file here" hint="a .csv file" takes=Takes::OneFile accept=".csv,text/csv"
                    compact=true on_files=Callback::new(move |p: Vec<crate::upload::Picked>| take(p.first().map(|p| (*p.file).clone())))/>
            }.into_any(),
            Some(f) => view! {
                <ul class="filelist">
                    <li>
                        <span class="fn">{f.name()}</span>
                        <span class="row g-2 nw">
                            <span class="xs faint">{crate::describe::size(f.size() as u64)}</span>
                            <button class="btn-link small" type="button" on:click=move |_| take(None)>"Choose another"</button>
                        </span>
                    </li>
                </ul>
            }.into_any(),
        }}
        <details class="fmt" open>
            <summary class="small">"The file’s format"</summary>
            <div class="stack g-2 small">
                <span>"A CSV with a header row: "<span class="mono">"email"</span>", then any of "<span class="mono">"open"</span>", "<span class="mono">"due"</span>", "<span class="mono">"late_due"</span>" and "<span class="mono">"note"</span>". Dates are RFC 3339 times with an offset; "<span class="mono">"none"</span>" takes a deadline away; an empty cell keeps the assignment’s."</span>
                <span>"Limits may have columns too: "<span class="mono">"attempts"</span>" (a number or "<span class="mono">"unlimited"</span>"), and for a workspace "<span class="mono">"time_limit"</span>" (a length like "<span class="mono">"90m"</span>", or a multiple of the assignment’s like "<span class="mono">"1.5x"</span>"), "<span class="mono">"warnings"</span>" and the rest."</span>
                <pre class="code small">"email,due,late_due,note\nl.nguyen@ufl.edu,2026-12-22T23:59:00-05:00,2026-12-24T23:59:00-05:00,DRC\nf.acosta@ufl.edu,none,,"</pre>
                <span>"A student listed again gets this policy instead of their old one."</span>
            </div>
        </details>
        {move || preview.get().map(|p| view! {
            <div class="stack g-1"><span class="small strong">"Preview"</span>
                <ul class="hist-list small" role="status">
                    <li>{import_line(&p, true)}</li>
                    {p.skipped.iter().map(|s| view! { <li>{format!("Line {} skipped: {}", s.line, s.why)}</li> }).collect_view()}
                    {p.fit.iter().map(|f| view! { <li>{format!("{}: {}", f.email, misfit_line(f))}</li> }).collect_view()}
                </ul>
            </div>
        })}
    }
    .into_any();
    let go = view! {
        {move || if preview.with(Option::is_none) {
            view! { <button class="btn btn-primary" type="button" disabled=move || busy.get() || file.with(Option::is_none)
                on:click=move |_| send.with_value(|s| s(true))><Icon name="eye" small=true/>"Preview"</button> }.into_any()
        } else {
            view! { <button class="btn btn-primary" type="button" disabled=move || busy.get()
                on:click=move |_| send.with_value(|s| s(false))><Icon name="upload" small=true/>"Import"</button> }.into_any()
        }}
    }
    .into_any();
    ("Import students’ own policies".to_owned(), body, go)
}

/// The limits a student's own policy popup changes: attempts, and a
/// workspace assignment's time limit.
pub fn own_keys(workspace: bool) -> Vec<&'static str> {
    if workspace {
        vec!["attempts", "time_limit"]
    } else {
        vec!["attempts"]
    }
}

/// Why someone's time limit won't fit, in words.
pub fn misfit_line(f: &pedagog_core::api::FitWarning) -> String {
    format!(
        "a time limit of {} won’t fit in their window of {}",
        f.limit, f.window
    )
}

/// What an import did (or would do), in a line.
pub fn import_line(r: &PolicyImport, dry: bool) -> String {
    let people = |n: usize| format!("{n} {}", if n == 1 { "student" } else { "students" });
    match dry {
        true => format!(
            "{} would get their own policy; {} would have theirs replaced",
            people(r.set),
            people(r.replaced)
        ),
        false => format!(
            "{} got their own policy; {} had theirs replaced",
            people(r.set),
            people(r.replaced)
        ),
    }
}

fn remove(
    base: &str,
    email: String,
    busy: RwSignal<bool>,
    said_back: RwSignal<Option<String>>,
    refused: RwSignal<Option<String>>,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> (String, AnyView, AnyView) {
    let path = format!(
        "{base}/policy/students/{}",
        String::from(js_sys::encode_uri_component(&email))
    );
    let who = email.clone();
    let go = move |_| {
        let (path, who) = (path.clone(), who.clone());
        busy.set(true);
        refused.set(None);
        leptos::task::spawn_local(async move {
            match crate::api::delete::<serde_json::Value>(&path).await {
                Ok(_) => {
                    said_back.set(Some(format!(
                        "{who} follows the assignment’s policy again."
                    )));
                    done();
                }
                Err(p) => refused.set(Some(p.message)),
            }
            busy.set(false);
        });
    };
    let body =
        view! { <p>{format!("{email} will follow the assignment’s policy again.")}</p> }.into_any();
    let go = view! { <button class="btn btn-danger" type="button" disabled=move || busy.get() on:click=go>"Remove"</button> }.into_any();
    ("Remove their own policy?".to_owned(), body, go)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_become_what_the_api_wants() {
        let conv = |v: &str| Some(format!("{v}Z"));
        assert_eq!(value_of(&Pick::Below, conv), None);
        assert_eq!(
            value_of(&Pick::Special("always".into()), conv).as_deref(),
            Some("always")
        );
        assert_eq!(
            value_of(&Pick::At("2026-12-22T23:59".into()), conv).as_deref(),
            Some("2026-12-22T23:59Z")
        );
        assert_eq!(
            pick_of(Some("none"), |v| v.to_owned()),
            Pick::Special("none".into())
        );
        assert_eq!(pick_of(None, |v| v.to_owned()), Pick::Below);
    }

    #[test]
    fn a_later_due_date_takes_the_late_window_along() {
        let day = 86_400_000.0;
        let below = (Some(10.0 * day), Some(12.0 * day));
        assert_eq!(
            grace_fill(below, 15.0 * day),
            Some(17.0 * day),
            "two days' grace kept"
        );
        assert_eq!(
            grace_fill(below, 11.0 * day),
            None,
            "still inside the late window"
        );
        assert_eq!(
            grace_fill((Some(10.0 * day), None), 15.0 * day),
            None,
            "no late window to keep"
        );
    }

    #[test]
    fn a_new_time_starts_at_the_date_below() {
        let conv = |v: &str| Some(format!("in {v}"));
        let now = || "now".to_owned();
        assert_eq!(start_at(Some("D"), conv, now), "in D");
        assert_eq!(start_at(Some("none"), conv, now), "now");
        assert_eq!(start_at(Some("always"), conv, now), "now");
        assert_eq!(start_at(None, conv, now), "now");
    }

    #[test]
    fn students_match_by_name_or_email() {
        let m = |name: &str, email: &str| Member {
            email: email.into(),
            name: name.into(),
            given: None,
            family: None,
            preferred: None,
            role: "student".into(),
            source: "manual".into(),
            added_by: None,
            joined_at: String::new(),
            dropped_at: None,
        };
        let list = [
            m("Linh Tran", "lt@x.edu"),
            m("Ana Ruiz", "ar@x.edu"),
            m("", "q@x.edu"),
        ];
        let emails = |s: &str, most| {
            matching(&list, s, most)
                .iter()
                .map(|m| m.email.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(emails("linh", 8), ["lt@x.edu"]);
        assert_eq!(emails("ar@", 8), ["ar@x.edu"]);
        assert_eq!(emails("", 2), ["lt@x.edu", "ar@x.edu"], "capped");
    }

    #[test]
    fn an_import_reads_as_a_line() {
        let r = PolicyImport {
            set: 1,
            replaced: 2,
            skipped: vec![],
            fit: vec![],
        };
        assert_eq!(
            import_line(&r, true),
            "1 student would get their own policy; 2 students would have theirs replaced"
        );
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use leptos_router::components::Router;
    use pedagog_core::api::DatesView;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::testing::{all, mount, settle, text, until};

    wasm_bindgen_test_configure!(run_in_browser);

    fn assignment() -> PolicyShown {
        let f = |v: &str| {
            Some(DateField {
                value: v.into(),
                from: "file".into(),
            })
        };
        PolicyShown {
            open: None,
            due: f("2026-12-10T23:59:00Z"),
            late_due: f("2026-12-12T23:59:00Z"),
            status: "closed".into(),
            file: DatesView::default(),
            ..Default::default()
        }
    }

    #[wasm_bindgen_test]
    async fn a_later_due_date_fills_in_late_until() {
        let page = mount(|| {
            view! {
                <Router>
                    <PolicyPopup which=Which::Student(None) base="/courses/c/assignments/a".into() policy=Some(assignment())
                        close=|| () done=|| ()/>
                </Router>
            }
        });
        until("the lines", || labels(&page).len() >= 3).await;
        assert_eq!(labels(&page)[..3], ["Opens", "Due", "Late until"]);
        open(&page, "Late until").await;
        assert_eq!(
            choices(&page).0[1..],
            ["A time", "Never", "Always"],
            "late until offers never and always"
        );
        open(&page, "Due").await;
        pick(&page, "A time");
        until("the due time", || {
            has(&page, "input[aria-label='Due: time']")
        })
        .await;
        let due: web_sys::HtmlInputElement = page
            .query_selector("input[aria-label='Due: time']")
            .unwrap()
            .unwrap()
            .unchecked_into();
        assert_eq!(
            Some(due.value()),
            crate::time::to_input("2026-12-10T23:59:00Z"),
            "a new time starts at the assignment's"
        );
        let later = crate::time::to_input("2026-12-20T23:59:00Z").unwrap();
        due.set_value(&later);
        due.dispatch_event(&web_sys::Event::new("input").unwrap())
            .unwrap();
        open(&page, "Late until").await;
        until("late-until moved to a time", || {
            has(&page, "input[aria-label='Late until: time']")
        })
        .await;
        let late: web_sys::HtmlInputElement = page
            .query_selector("input[aria-label='Late until: time']")
            .unwrap()
            .expect("late-until moved to a time")
            .unchecked_into();
        assert_eq!(
            Some(late.value()),
            crate::time::to_input("2026-12-22T23:59:00Z"),
            "two days' grace kept"
        );
    }

    fn workspace() -> PolicyShown {
        let s = |key: &str, value: &str, from: &str| pedagog_core::api::Setting {
            key: key.into(),
            value: value.into(),
            from: from.into(),
            file: value.into(),
        };
        PolicyShown {
            limits: vec![
                s("attempts", "2", "file"),
                s("which_attempt_counts", "latest", "default"),
                s("time_limit", "75m", "file"),
                s("pausable", "false", "default"),
                s("new_attempt", "fresh", "default"),
                s("submissions_per_attempt", "unlimited", "default"),
                s("which_submission_counts", "latest", "default"),
                s("warnings", "15m,5m,1m", "default"),
                s("view_files", "visible", "default"),
                s("snapshot_limit", "200MB", "default"),
                s("terminal_output_limit", "10MB", "default"),
            ],
            workspace: true,
            ..assignment()
        }
    }

    fn labels(page: &web_sys::HtmlElement) -> Vec<String> {
        all(page, ".lrow-name")
            .iter()
            .map(|e| e.text_content().unwrap_or_default())
            .collect()
    }

    /// The line named `name` (or, failing that, the first that mentions it).
    fn line(page: &web_sys::HtmlElement, name: &str) -> web_sys::HtmlElement {
        let lines = all(page, ".lrow");
        let named = |e: &web_sys::Element| {
            e.query_selector(".lrow-name")
                .unwrap()
                .is_some_and(|n| n.text_content().unwrap_or_default() == name)
        };
        let mentions = |e: &web_sys::Element| e.text_content().unwrap_or_default().contains(name);
        lines
            .iter()
            .find(|e| named(e))
            .or_else(|| lines.iter().find(|e| mentions(e)))
            .cloned()
            .expect("the line")
            .unchecked_into()
    }

    /// The open line's choices, and the one picked.
    fn choices(page: &web_sys::HtmlElement) -> (Vec<String>, Option<String>) {
        let picks = all(page, ".lrow-edit .lrow-pick");
        let words = picks
            .iter()
            .map(|e| e.text_content().unwrap_or_default())
            .collect();
        let picked = picks
            .iter()
            .find(|e| {
                e.query_selector("input[type=radio]")
                    .unwrap()
                    .is_some_and(|i| i.unchecked_into::<web_sys::HtmlInputElement>().checked())
            })
            .map(|e| e.text_content().unwrap_or_default());
        (words, picked)
    }

    fn has(page: &web_sys::HtmlElement, css: &str) -> bool {
        page.query_selector(css).unwrap().is_some()
    }

    /// Open `name`'s line and wait for it.
    async fn open(page: &web_sys::HtmlElement, name: &str) {
        line(page, name).click();
        until(&format!("the {name} line open"), || {
            line(page, name).get_attribute("aria-expanded").as_deref() == Some("true")
        })
        .await;
    }

    fn pick(page: &web_sys::HtmlElement, word: &str) {
        let label = all(page, ".lrow-edit .lrow-pick")
            .into_iter()
            .find(|e| e.text_content().unwrap_or_default().starts_with(word))
            .expect("the choice");
        let radio: web_sys::HtmlInputElement = label
            .query_selector("input[type=radio]")
            .unwrap()
            .unwrap()
            .unchecked_into();
        radio.set_checked(true);
        radio
            .dispatch_event(&web_sys::Event::new("change").unwrap())
            .unwrap();
    }

    #[wasm_bindgen_test]
    async fn the_workspace_group_shows_only_for_workspace_assignments() {
        let page = mount(|| {
            view! {
                <Router>
                    <PolicyPopup which=Which::Limits base="/courses/c/assignments/a".into() policy=Some(workspace())
                        close=|| () done=|| ()/>
                </Router>
            }
        });
        until("the lines", || labels(&page).len() == 11).await;
        let shown = labels(&page);
        assert_eq!(shown.len(), 11, "{shown:?}");
        assert!(shown.contains(&"Time limit".to_owned()));
        assert!(
            all(&page, ".lrow-edit").is_empty(),
            "every line starts closed"
        );

        let upload = PolicyShown {
            limits: workspace().limits.into_iter().take(2).collect(),
            workspace: false,
            ..assignment()
        };
        let page = mount(move || {
            view! {
                <Router>
                    <PolicyPopup which=Which::Limits base="/courses/c/assignments/a".into() policy=Some(upload)
                        close=|| () done=|| ()/>
                </Router>
            }
        });
        until("the lines", || {
            labels(&page) == ["Attempts", "Which attempt counts"]
        })
        .await;
        assert_eq!(labels(&page), ["Attempts", "Which attempt counts"]);
        let groups: Vec<String> = all(&page, "h3")
            .iter()
            .map(|e| e.text_content().unwrap_or_default())
            .collect();
        assert_eq!(groups, ["Attempts"], "no workspace group");
    }

    #[wasm_bindgen_test]
    async fn save_with_nothing_changed_just_closes() {
        for which in [Which::Limits, Which::Course] {
            let closed = RwSignal::new(false);
            let name = format!("{which:?}");
            let page = mount(move || {
                view! {
                    <Router>
                        <PolicyPopup which=which.clone() base="/courses/c/assignments/a".into() policy=Some(workspace())
                            close=move || closed.set(true) done=|| ()/>
                    </Router>
                }
            });
            until("save", || has(&page, ".dialog-f .btn-primary")).await;
            let save: web_sys::HtmlElement = all(&page, ".dialog-f .btn-primary")[0]
                .clone()
                .unchecked_into();
            assert_eq!(save.text_content().as_deref(), Some("Save"));
            save.click();
            until("the close", || closed.get_untracked()).await;
            // A render for a saved message that shouldn't come.
            settle(10).await;
            assert!(closed.get_untracked(), "{name}");
            assert!(all(&page, "[role=status]").is_empty(), "no saved message");
        }
    }

    #[wasm_bindgen_test]
    async fn a_line_opens_its_choices_and_marks_an_edit() {
        let page = mount(|| {
            view! {
                <Router>
                    <PolicyPopup which=Which::Limits base="/courses/c/assignments/a".into() policy=Some(workspace())
                        close=|| () done=|| ()/>
                </Router>
            }
        });
        until("the lines", || !labels(&page).is_empty()).await;
        let pausing = line(&page, "Pausing");
        assert_eq!(
            pausing.get_attribute("aria-expanded").as_deref(),
            Some("false")
        );
        pausing.click();
        until("pausing open", || {
            pausing.get_attribute("aria-expanded").as_deref() == Some("true")
        })
        .await;
        assert_eq!(
            pausing.get_attribute("aria-expanded").as_deref(),
            Some("true")
        );
        let (words, picked) = choices(&page);
        assert_eq!(
            words,
            ["The file’s (not allowed)", "Allowed", "Not allowed"]
        );
        assert_eq!(picked.as_deref(), Some("The file’s (not allowed)"));
        assert!(all(&page, ".edit-dot").is_empty(), "nothing edited yet");

        pick(&page, "Not allowed");
        until("the edit", || all(&page, ".edit-dot").len() == 1).await;
        assert_eq!(choices(&page).1.as_deref(), Some("Not allowed"));
        assert_eq!(
            all(&page, ".edit-dot").len(),
            1,
            "the file’s value, picked by name, is an edit"
        );
        let was: Vec<String> = all(&page, ".lrow-was s")
            .iter()
            .map(|e| e.text_content().unwrap_or_default())
            .collect();
        assert_eq!(was, ["Not allowed"], "the file’s value, struck through");

        open(&page, "Attempts").await;
        assert_eq!(
            pausing.get_attribute("aria-expanded").as_deref(),
            Some("false"),
            "one line open at a time"
        );
        pick(&page, "The file’s");
        // Already the file's: a render for an edit that shouldn't come.
        settle(10).await;
        assert_eq!(
            all(&page, ".edit-dot").len(),
            1,
            "attempts follows the file"
        );
    }

    /// [`workspace`] with the workspace platform's runtime params: file
    /// transfer (off by default) and the terminal (the file turns it off).
    fn with_params() -> PolicyShown {
        let p = |name: &str, label: &str, group: Option<&str>, from: &str| {
            pedagog_core::api::ParamSetting {
                name: name.into(),
                label: label.into(),
                group: group.map(Into::into),
                info: (name == "terminal").then(|| "whether students get a shell".into()),
                kind: pedagog_core::recipe::runtime::RuntimeKind::Bool,
                value: "false".into(),
                from: from.into(),
                file: "false".into(),
            }
        };
        PolicyShown {
            params: vec![
                p("file_uploads", "Uploads", Some("File transfer"), "default"),
                p(
                    "file_downloads",
                    "Downloads",
                    Some("File transfer"),
                    "default",
                ),
                p("terminal", "Terminal", None, "file"),
            ],
            ..workspace()
        }
    }

    fn texts(page: &web_sys::HtmlElement, selector: &str) -> Vec<String> {
        all(page, selector)
            .iter()
            .map(|e| e.text_content().unwrap_or_default())
            .collect()
    }

    #[wasm_bindgen_test]
    async fn runtime_params_list_generically_a_group_to_a_line() {
        let page = mount(|| {
            view! {
                <Router>
                    <PolicyPopup which=Which::Limits base="/courses/c/assignments/a".into() policy=Some(with_params())
                        close=|| () done=|| ()/>
                </Router>
            }
        });
        until("the lines", || labels(&page).len() == 13).await;
        let shown = labels(&page);
        assert_eq!(shown.len(), 13, "{shown:?}");
        assert_eq!(shown[11..], ["File transfer", "Terminal"]);
        let transfer = line(&page, "File transfer");
        assert!(
            transfer
                .text_content()
                .unwrap_or_default()
                .contains("Uploads off, Downloads off"),
            "each of the group's values"
        );
        transfer.click();
        until("file transfer open", || {
            transfer.get_attribute("aria-expanded").as_deref() == Some("true")
        })
        .await;
        assert_eq!(
            texts(&page, ".lrow-edit .lrow-sub"),
            ["Uploads", "Downloads"]
        );
        let (words, picked) = choices(&page);
        assert_eq!(
            words,
            [
                "The file’s (off)",
                "On",
                "Off",
                "The file’s (off)",
                "On",
                "Off"
            ]
        );
        assert_eq!(picked.as_deref(), Some("The file’s (off)"));
        assert!(all(&page, ".edit-dot").is_empty(), "nothing edited yet");

        pick(&page, "On");
        until("the edit", || all(&page, ".edit-dot").len() == 1).await;
        assert_eq!(all(&page, ".edit-dot").len(), 1, "the line is edited");
        assert!(
            transfer
                .text_content()
                .unwrap_or_default()
                .starts_with("File transfer (edited)Uploads on, Downloads off"),
            "{:?}",
            transfer.text_content()
        );
        assert_eq!(
            texts(&page, ".lrow-was s"),
            ["Uploads off, Downloads off"],
            "the file’s values, struck through"
        );

        open(&page, "Terminal").await;
        assert_eq!(
            transfer.get_attribute("aria-expanded").as_deref(),
            Some("false"),
            "one line open at a time"
        );
        assert!(
            all(&page, ".lrow-edit .lrow-sub").is_empty(),
            "a param of its own"
        );
        assert_eq!(
            texts(&page, ".lrow-edit .xs.faint"),
            ["whether students get a shell"],
            "its info"
        );
        assert_eq!(choices(&page).0, ["The file’s (off)", "On", "Off"]);
    }

    #[wasm_bindgen_test]
    async fn a_student_gets_their_own_runtime_params() {
        let own = StudentPolicyView {
            email: "l@x".into(),
            name: "Linh".into(),
            params: [("terminal".to_owned(), "true".to_owned())].into(),
            ..Default::default()
        };
        let page = mount(move || {
            view! {
                <Router>
                    <PolicyPopup which=Which::Student(Some(Box::new(own))) base="/courses/c/assignments/a".into()
                        policy=Some(with_params()) close=|| () done=|| ()/>
                </Router>
            }
        });
        until("their own terminal", || all(&page, ".edit-dot").len() == 1).await;
        let terminal = line(&page, "Terminal");
        assert_eq!(all(&page, ".edit-dot").len(), 1, "their own terminal");
        assert!(
            terminal
                .text_content()
                .unwrap_or_default()
                .contains("On· Off"),
            "{:?}",
            terminal.text_content()
        );
        terminal.click();
        until("the terminal open", || {
            terminal.get_attribute("aria-expanded").as_deref() == Some("true")
        })
        .await;
        let (words, picked) = choices(&page);
        assert_eq!(words, ["The assignment’s (off)", "On", "Off"]);
        assert_eq!(picked.as_deref(), Some("On"));
        pick(&page, "The assignment’s");
        until("back to the assignment’s", || {
            all(&page, ".edit-dot").is_empty()
        })
        .await;
        assert!(
            all(&page, ".edit-dot").is_empty(),
            "back to the assignment’s"
        );
    }

    const PREVIEW: &str = "the course's policy turns Web preview on, so they get around these limits:\n- Downloads off (`file_downloads`): a file server\n- Terminal off (`terminal`): a web terminal\n  help: leave `web_preview` off for exams";

    /// The popup kept open after a save, saying `said` and the warning: its
    /// limits a list, its help on a line of its own.
    async fn shows_the_saves_warning(page: &web_sys::HtmlElement, said: &str) {
        until("the warning", || has(page, ".dialog .alert-warn")).await;
        assert_eq!(text(page, "[role=status]"), said);
        assert_eq!(text(page, ".dialog .alert-warn .strong"), "1 warning");
        let texts = |css: &str| -> Vec<String> {
            all(page, css)
                .iter()
                .map(|e| e.text_content().unwrap_or_default())
                .collect()
        };
        assert_eq!(
            texts(".dialog .alert-warn span.small"),
            [
                "the course's policy turns Web preview on, so they get around these limits:",
                "help: leave web_preview off for exams",
            ]
        );
        assert_eq!(
            texts(".dialog .alert-warn ul li"),
            [
                "Downloads off (file_downloads): a file server",
                "Terminal off (terminal): a web terminal",
            ],
            "one item per limit"
        );
        assert_eq!(
            texts(".dialog .alert-warn code.inline"),
            ["file_downloads", "terminal", "web_preview"]
        );
        assert_eq!(
            text(page, ".dialog-f .btn-primary"),
            "Done",
            "it waits to be read"
        );
    }

    fn click_save(page: &web_sys::HtmlElement) {
        let save: web_sys::HtmlElement = all(page, ".dialog-f .btn-primary")[0]
            .clone()
            .unchecked_into();
        save.click();
    }

    #[wasm_bindgen_test]
    async fn a_limits_save_that_turns_a_limit_back_on_warns() {
        let saved = serde_json::to_string(&PolicyShown {
            warnings: vec![PREVIEW.into()],
            ..with_params()
        })
        .unwrap();
        let api = crate::testing::FakeApi::new(&[(
            "PUT /api/courses/c/assignments/a/policy",
            200,
            &saved,
        )]);
        let closed = RwSignal::new(false);
        let page = mount(move || {
            view! {
                <Router>
                    <PolicyPopup which=Which::Limits base="/courses/c/assignments/a".into() policy=Some(with_params())
                        close=move || closed.set(true) done=|| ()/>
                </Router>
            }
        });
        until("the terminal", || {
            labels(&page).iter().any(|l| l == "Terminal")
        })
        .await;
        open(&page, "Terminal").await;
        pick(&page, "Off");
        click_save(&page);
        shows_the_saves_warning(&page, "Saved.").await;
        assert_eq!(
            api.calls("/courses/c/assignments/a/policy"),
            ["PUT /api/courses/c/assignments/a/policy"]
        );
        assert!(!closed.get_untracked(), "kept open");
    }

    #[wasm_bindgen_test]
    async fn a_date_only_save_closes_without_the_warning() {
        let saved = serde_json::to_string(&PolicyShown {
            warnings: vec![PREVIEW.into()],
            ..with_params()
        })
        .unwrap();
        let api = crate::testing::FakeApi::new(&[(
            "PUT /api/courses/c/assignments/a/policy",
            200,
            &saved,
        )]);
        let closed = RwSignal::new(false);
        let page = mount(move || {
            view! {
                <Router>
                    <PolicyPopup which=Which::Course base="/courses/c/assignments/a".into() policy=Some(with_params())
                        close=move || closed.set(true) done=|| ()/>
                </Router>
            }
        });
        until("the lines", || !labels(&page).is_empty()).await;
        open(&page, "Due").await;
        pick(&page, "No deadline");
        click_save(&page);
        until("the close", || closed.get_untracked()).await;
        assert_eq!(
            api.calls("/courses/c/assignments/a/policy"),
            ["PUT /api/courses/c/assignments/a/policy"]
        );
        settle(10).await;
        assert!(!has(&page, ".dialog .alert-warn"), "no warning");
        assert!(all(&page, "[role=status]").is_empty(), "no saved message");
    }

    /// Linh's popup, her own terminal on, and a save that replies `PREVIEW`.
    fn linh(page_api: &mut Option<crate::testing::FakeApi>) -> web_sys::HtmlElement {
        let own = StudentPolicyView {
            email: "l@x".into(),
            name: "Linh".into(),
            params: [("terminal".to_owned(), "true".to_owned())].into(),
            ..Default::default()
        };
        let saved = serde_json::to_string(&StudentPolicyView {
            warnings: vec![PREVIEW.into()],
            ..own.clone()
        })
        .unwrap();
        *page_api = Some(crate::testing::FakeApi::new(&[(
            "PUT /api/courses/c/assignments/a/policy/students/l%40x",
            200,
            &saved,
        )]));
        mount(move || {
            view! {
                <Router>
                    <PolicyPopup which=Which::Student(Some(Box::new(own))) base="/courses/c/assignments/a".into()
                        policy=Some(with_params()) close=|| () done=|| ()/>
                </Router>
            }
        })
    }

    #[wasm_bindgen_test]
    async fn a_students_save_that_turns_a_limit_back_on_warns() {
        let mut api = None;
        let page = linh(&mut api);
        until("her own terminal", || all(&page, ".edit-dot").len() == 1).await;
        open(&page, "Terminal").await;
        pick(&page, "Off");
        click_save(&page);
        shows_the_saves_warning(&page, "l@x has their own policy now.").await;
    }

    #[wasm_bindgen_test]
    async fn a_students_save_without_a_param_change_has_no_warning() {
        let mut api = None;
        let page = linh(&mut api);
        until("save", || has(&page, ".dialog-f .btn-primary")).await;
        click_save(&page);
        until("saved", || !all(&page, "[role=status]").is_empty()).await;
        assert_eq!(
            text(&page, "[role=status]"),
            "l@x has their own policy now."
        );
        settle(10).await;
        assert!(!has(&page, ".dialog .alert-warn"), "no warning");
    }

    #[wasm_bindgen_test]
    async fn a_students_own_time_limit_may_be_a_multiple() {
        let page = mount(|| {
            view! {
                <Router>
                    <PolicyPopup which=Which::Student(None) base="/courses/c/assignments/a".into() policy=Some(workspace())
                        close=|| () done=|| ()/>
                </Router>
            }
        });
        until("the lines", || !labels(&page).is_empty()).await;
        open(&page, "Time limit").await;
        assert_eq!(
            choices(&page).0,
            [
                "The assignment’s (1 hour 15 minutes)",
                "A length",
                "A multiple",
                "No time limit"
            ]
        );
        pick(&page, "A multiple");
        until("the multiple's input", || {
            has(&page, "input[aria-label='Time limit: value']")
        })
        .await;
        let factor: web_sys::HtmlInputElement = page
            .query_selector("input[aria-label='Time limit: value']")
            .unwrap()
            .expect("the multiple's input")
            .unchecked_into();
        assert_eq!(factor.value(), "1.5");
    }

    /// An exam open 9:00–11:00 (the file's), timed at an hour.
    fn exam() -> PolicyShown {
        let f = |v: &str| {
            Some(DateField {
                value: v.into(),
                from: "file".into(),
            })
        };
        let mut d = PolicyShown {
            open: f("2026-12-01T09:00:00Z"),
            due: f("2026-12-01T11:00:00Z"),
            late_due: None,
            file: DatesView {
                open: Some("2026-12-01T09:00:00Z".into()),
                due: Some("2026-12-01T11:00:00Z".into()),
                late_due: None,
            },
            ..workspace()
        };
        for s in d.limits.iter_mut().filter(|s| s.key == "time_limit") {
            (s.value, s.file) = ("60m".into(), "60m".into());
        }
        d
    }

    fn extension(name: &str, due: Option<&str>, time_limit: Option<&str>) -> StudentPolicyView {
        StudentPolicyView {
            name: name.into(),
            email: format!("{}@x.edu", name.to_lowercase()),
            due: due.map(Into::into),
            limits: time_limit
                .map(|t| [("time_limit".to_owned(), t.to_owned())].into())
                .unwrap_or_default(),
            ..Default::default()
        }
    }

    /// The warning above the footer: its heading's and lines' text.
    fn warned(page: &web_sys::HtmlElement) -> Vec<String> {
        all(
            page,
            ".dialog-b .alert-warn .body > span, .dialog-b .alert-warn li",
        )
        .iter()
        .map(|e| e.text_content().unwrap_or_default())
        .collect()
    }

    fn type_into(page: &web_sys::HtmlElement, label: &str, value: &str) {
        let input: web_sys::HtmlInputElement = page
            .query_selector(&format!("input[aria-label='{label}']"))
            .unwrap()
            .expect("the input")
            .unchecked_into();
        input.set_value(value);
        input
            .dispatch_event(&web_sys::Event::new("input").unwrap())
            .unwrap();
    }

    fn local(iso: &str) -> String {
        crate::time::to_input(iso).unwrap()
    }

    fn save_enabled(page: &web_sys::HtmlElement) -> bool {
        !all(page, ".dialog-f .btn-primary")[0]
            .clone()
            .unchecked_into::<web_sys::HtmlButtonElement>()
            .disabled()
    }

    #[wasm_bindgen_test]
    async fn a_students_popup_warns_while_their_limit_wont_fit() {
        let page = mount(|| {
            view! {
                <Router>
                    <PolicyPopup which=Which::Student(Some(Box::new(extension("Linh", None, None))))
                        base="/courses/c/assignments/a".into() policy=Some(exam()) close=|| () done=|| ()/>
                </Router>
            }
        });
        until("the lines", || !labels(&page).is_empty()).await;
        assert!(warned(&page).is_empty(), "an hour fits two");
        open(&page, "Due").await;
        pick(&page, "A time");
        until("the due time", || {
            has(&page, "input[aria-label='Due: time']")
        })
        .await;
        type_into(&page, "Due: time", &local("2026-12-01T09:01:00Z"));
        let wont_fit = ["A time limit of 1 hour won’t fit in their window of 1 minute."];
        until("the warning", || warned(&page) == wont_fit).await;
        assert_eq!(warned(&page), wont_fit);
        assert!(save_enabled(&page), "a warning, not a block");

        open(&page, "Time limit").await;
        pick(&page, "A multiple");
        until("the multiple's input", || {
            has(&page, "input[aria-label='Time limit: value']")
        })
        .await;
        type_into(&page, "Time limit: value", "0.5");
        let half = ["A time limit of 30 minutes won’t fit in their window of 1 minute."];
        until("the warning", || warned(&page) == half).await;
        assert_eq!(warned(&page), half, "half the assignment's");
        open(&page, "Due").await;
        type_into(&page, "Due: time", &local("2026-12-01T09:45:00Z"));
        until("the warning gone", || warned(&page).is_empty()).await;
        assert!(warned(&page).is_empty(), "30 minutes fit in 45");
    }

    #[wasm_bindgen_test]
    async fn changing_limits_warns_whose_limit_stops_fitting() {
        let own = vec![
            extension("Linh", Some("2026-12-01T11:30:00Z"), Some("1.5x")),
            extension("Ana", None, None),
        ];
        let page = mount(move || {
            view! {
                <Router>
                    <PolicyPopup which=Which::Limits base="/courses/c/assignments/a".into() policy=Some(exam())
                        own=own close=|| () done=|| ()/>
                </Router>
            }
        });
        until("the lines", || !labels(&page).is_empty()).await;
        assert!(warned(&page).is_empty(), "everyone fits");
        open(&page, "Time limit").await;
        pick(&page, "A length");
        until("the length's input", || {
            has(&page, "input[aria-label='Time limit: value']")
        })
        .await;
        type_into(&page, "Time limit: value", "110m");
        let linh = [
            "With these changes:",
            "Linh (extension): 2 hours 45 minutes won’t fit in 2 hours 30 minutes",
        ];
        until("the warning", || warned(&page) == linh).await;
        assert_eq!(warned(&page), linh, "1.5 × 110 minutes; everyone else fits");
        assert!(save_enabled(&page), "a warning, not a block");
        type_into(&page, "Time limit: value", "150m");
        let everyone = [
            "With these changes:",
            "students without an extension: 2 hours 30 minutes won’t fit in their window of 2 hours",
            "Linh (extension): 3 hours 45 minutes won’t fit in 2 hours 30 minutes",
            "Ana (extension): 2 hours 30 minutes won’t fit in 2 hours",
        ];
        until("the warning", || warned(&page) == everyone).await;
        assert_eq!(warned(&page), everyone);
        pick(&page, "The file’s");
        until("the warning gone", || warned(&page).is_empty()).await;
        assert!(warned(&page).is_empty(), "back to the file's hour");
    }

    #[wasm_bindgen_test]
    async fn changing_dates_warns_who_wont_fit() {
        let own = vec![
            extension("Linh", Some("2026-12-01T11:30:00Z"), None),
            extension("Ana", None, Some("2x")),
        ];
        let page = mount(move || {
            view! {
                <Router>
                    <PolicyPopup which=Which::Course base="/courses/c/assignments/a".into() policy=Some(exam())
                        own=own close=|| () done=|| ()/>
                </Router>
            }
        });
        until("the lines", || !labels(&page).is_empty()).await;
        assert!(warned(&page).is_empty(), "Ana's two hours just fit");
        open(&page, "Due").await;
        pick(&page, "A time");
        until("the due time", || {
            has(&page, "input[aria-label='Due: time']")
        })
        .await;
        type_into(&page, "Due: time", &local("2026-12-01T09:30:00Z"));
        let wont_fit = [
            "With these changes:",
            "students without an extension: 1 hour won’t fit in their window of 30 minutes",
            "Ana (extension): 2 hours won’t fit in 30 minutes",
        ];
        until("the warning", || warned(&page) == wont_fit).await;
        assert_eq!(warned(&page), wont_fit, "Linh's own due date stays");
        assert!(save_enabled(&page), "a warning, not a block");
        pick(&page, "No deadline");
        until("the warning gone", || warned(&page).is_empty()).await;
        assert!(warned(&page).is_empty(), "no close, nothing to fit");
    }

    fn choose(page: &web_sys::HtmlElement, name: &str, body: &str) {
        let file =
            web_sys::File::new_with_str_sequence(&js_sys::Array::of1(&body.into()), name).unwrap();
        let picked = web_sys::DataTransfer::new().unwrap();
        picked.items().add_with_file(&file).unwrap();
        let input: web_sys::HtmlInputElement =
            all(page, "input[type=file]")[0].clone().unchecked_into();
        input.set_files(Some(&picked.files().unwrap()));
        input
            .dispatch_event(&web_sys::Event::new("change").unwrap())
            .unwrap();
    }

    fn buttons(page: &web_sys::HtmlElement) -> Vec<String> {
        all(page, "button")
            .iter()
            .filter(|b| !b.closest(".is-hidden").unwrap().is_some())
            .map(|b| b.text_content().unwrap_or_default())
            .collect()
    }

    fn click(page: &web_sys::HtmlElement, words: &str) {
        all(page, "button")
            .into_iter()
            .find(|b| b.text_content().as_deref() == Some(words))
            .unwrap_or_else(|| panic!("no {words} button"))
            .unchecked_into::<web_sys::HtmlElement>()
            .click();
    }

    #[wasm_bindgen_test]
    async fn choosing_a_csv_shows_it_and_its_preview() {
        let dry = "POST /api/courses/c/assignments/a/policy/students/import?dry_run=true";
        let api = crate::testing::FakeApi::new(&[(
            dry,
            200,
            r#"{"set": 2, "replaced": 1, "skipped": [{"line": 4, "why": "no email"}], "fit": []}"#,
        )]);
        let page = mount(|| {
            view! {
                <PolicyPopup which=Which::Import base="/courses/c/assignments/a".into() policy=None
                    close=|| () done=|| ()/>
            }
        });
        until("the drop zone", || has(&page, ".drop .strong")).await;
        assert_eq!(
            crate::testing::text(&page, ".drop .strong"),
            "Drop the CSV file here"
        );
        assert_eq!(
            all(&page, ".drop input[type=file]")[0]
                .get_attribute("accept")
                .as_deref(),
            Some(".csv,text/csv")
        );
        assert_eq!(buttons(&page), ["Choose file", "Cancel", "Preview"]);
        assert!(
            all(&page, "details.fmt[open]").len() == 1,
            "the format shows"
        );

        choose(&page, "dates.csv", "email,due\nl.nguyen@ufl.edu,none\n");
        until("the file", || {
            crate::testing::text(&page, ".filelist .fn") == "dates.csv"
        })
        .await;
        assert!(
            all(&page, ".drop").is_empty(),
            "the zone gives way to the file"
        );
        assert_eq!(crate::testing::text(&page, ".filelist .fn"), "dates.csv");
        assert!(
            crate::testing::text(&page, ".filelist").contains(" B"),
            "its size"
        );
        assert_eq!(buttons(&page), ["Choose another", "Cancel", "Preview"]);
        assert!(api.calls("/courses/c").is_empty(), "nothing sent yet");

        click(&page, "Preview");
        until("the preview", || {
            !all(&page, "[role=status] li").is_empty()
                && buttons(&page) == ["Choose another", "Cancel", "Import"]
        })
        .await;
        assert_eq!(api.calls("/courses/c"), [dry]);
        let lines: Vec<String> = all(&page, "[role=status] li")
            .iter()
            .map(|l| l.text_content().unwrap_or_default())
            .collect();
        assert_eq!(
            lines,
            [
                "2 students would get their own policy; 1 student would have theirs replaced",
                "Line 4 skipped: no email",
            ]
        );
        assert_eq!(buttons(&page), ["Choose another", "Cancel", "Import"]);

        click(&page, "Choose another");
        until("the zone", || all(&page, ".drop").len() == 1).await;
        assert_eq!(all(&page, ".drop").len(), 1, "back to the zone");
        assert!(
            all(&page, "[role=status]").is_empty(),
            "the preview goes too"
        );
        assert_eq!(buttons(&page), ["Choose file", "Cancel", "Preview"]);
    }
}
