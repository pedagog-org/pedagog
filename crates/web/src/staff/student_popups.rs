//! The student page's popups: submitting for them (with the file check,
//! "Send anyway" and when it counts), changing a counted time, and making an
//! outdated submission count (it's regraded first; whom to tell).

use crate::components::dropzone::{Dropzone, Takes};
use leptos::prelude::*;
use pedagog_core::api::{
    Activated, Attempts, Retimed, StaffStudentPage, SubmissionRow, SubmitReply,
};

use super::make_current::{Tell, TellChoice};
use super::student::display;
use crate::components::Said;
use crate::components::icons::Icon;
use crate::describe::size;
use crate::upload::{Picked, check};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pop {
    SubmitFor,
    Retime,
    ActivateOutdated,
}

/// When a submission sent for a student counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CountsAt {
    Now,
    /// Their latest submission's counted time.
    Last,
    /// A `datetime-local` value.
    Chosen(String),
}

/// The submit query: `?for=…&at=…`, `&skip=required,size` when sending anyway,
/// `&attempt=false` when it isn't one of their attempts, else
/// `&over_limit=true` when it goes over them. `email` and a chosen `at` are
/// already encoded.
pub fn submit_query(email: &str, at: &str, skip: bool, attempt: bool, over: bool) -> String {
    let skip = if skip { "&skip=required,size" } else { "" };
    let attempt = match (attempt, over) {
        (false, _) => "&attempt=false",
        (true, true) => "&over_limit=true",
        (true, false) => "",
    };
    format!("?for={email}&at={at}{skip}{attempt}")
}

/// Whether sending is allowed as far as their attempts go: they have one left,
/// it isn't one of their attempts, or staff chose to go over their limit.
pub fn limit_ok(limited: bool, attempt: bool, over: bool) -> bool {
    !limited || !attempt || over
}

/// "This would be attempt 4 of their 3", when they have none left.
pub fn over_their_limit(attempts: Option<Attempts>) -> Option<String> {
    attempts
        .filter(|a| a.left() == 0)
        .map(|a| format!("This would be attempt {} of their {}", a.used + 1, a.limit))
}

/// How late a time is against the deadline, in a few words (`None`: on time).
pub fn late_words(at_ms: f64, due_ms: Option<f64>) -> Option<String> {
    let minutes = (at_ms - due_ms?) / 60_000.0;
    if minutes <= 0.0 {
        None
    } else if minutes < 60.0 {
        Some(format!("{} min", minutes.round()))
    } else if minutes < 1440.0 {
        Some(format!("{} h", (minutes / 60.0).round()))
    } else {
        Some(format!("{} d", (minutes / 1440.0).round()))
    }
}

fn late_said(at_ms: Option<f64>, due: &Option<String>) -> AnyView {
    let due_ms = due.as_deref().and_then(crate::time::millis);
    match at_ms.map(|a| late_words(a, due_ms)) {
        Some(Some(l)) => view! { <span class="c-warn">{format!("· late {l}")}</span> }.into_any(),
        Some(None) if due_ms.is_some() => {
            view! { <span class="faint">"· on time"</span> }.into_any()
        }
        _ => ().into_any(),
    }
}

fn when(s: &str) -> String {
    crate::time::moment(s).map_or(s.to_owned(), |m| m.text)
}

#[component]
pub fn StudentPopups(
    which: Pop,
    page: StaffStudentPage,
    subs: Vec<SubmissionRow>,
    base: String,
    course: String,
    due: Option<String>,
    late_due: Option<String>,
    close: impl Fn() + Copy + Send + Sync + 'static,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let said = RwSignal::new(None::<String>);
    let refused = RwSignal::new(None::<String>);
    let working = RwSignal::new(false);
    let name = display(&page);
    let first = name
        .split([' ', ','])
        .find(|w| !w.is_empty())
        .unwrap_or(&name)
        .to_owned();
    let (title, body, go): (String, AnyView, AnyView) = match which {
        Pop::SubmitFor => submit_for(
            &page, &subs, &base, &first, due, late_due, said, refused, working, done,
        ),
        Pop::Retime => retime(&page, &course, &first, due, said, refused, working, done),
        Pop::ActivateOutdated => activate_outdated(&page, &course, said, refused, working, done),
    };
    view! {
        <div class="backdrop">
            <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="sp-h">
                <h2 class="dialog-h" id="sp-h">{title}</h2>
                <div class="dialog-b stack g-4">
                    {move || said.get().map(|m| view! { <p role="status">{m}</p> })}
                    <div class="stack g-4" class:is-hidden=move || said.with(Option::is_some)>{body}</div>
                    {move || refused.get().map(|m| view! {
                        <div class="alert alert-fail" role="alert"><span class="ic" aria-hidden="true">"✕"</span><div class="body"><Said text=m/></div></div>
                    })}
                </div>
                <div class="dialog-f">
                    {move || if said.with(Option::is_some) {
                        view! { <button class="btn btn-primary" type="button" on:click=move |_| close()>"Done"</button> }.into_any()
                    } else {
                        view! { <button class="btn btn-ghost" type="button" on:click=move |_| close()>"Cancel"</button> }.into_any()
                    }}
                    <span class:is-hidden=move || said.with(Option::is_some)>{go}</span>
                </div>
            </div>
        </div>
    }
}

#[allow(clippy::too_many_arguments)]
fn submit_for(
    page: &StaffStudentPage,
    subs: &[SubmissionRow],
    base: &str,
    first: &str,
    due: Option<String>,
    late_due: Option<String>,
    said: RwSignal<Option<String>>,
    refused: RwSignal<Option<String>>,
    working: RwSignal<bool>,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> (String, AnyView, AnyView) {
    let rules = page.rules.clone().unwrap_or_default();
    let files = RwSignal::new_local(Vec::<Picked>::new());
    let anyway = RwSignal::new(false);
    let attempt = RwSignal::new(true);
    let over = RwSignal::new(false);
    let over_text = over_their_limit(page.attempts);
    let limited = over_text.is_some();
    let at = RwSignal::new(CountsAt::Now);
    let progress = RwSignal::new(None::<f64>);
    let checked = {
        let rules = rules.clone();
        Memo::new(move |_| {
            let list: Vec<(String, u64)> =
                files.with(|f| f.iter().map(|p| (p.path.clone(), p.size)).collect());
            check(&list, &rules)
        })
    };
    let latest = subs.iter().map(|s| s.counted_at.clone()).max_by(|a, b| {
        crate::time::millis(a)
            .unwrap_or(0.0)
            .total_cmp(&crate::time::millis(b).unwrap_or(0.0))
    });
    let on_files = Callback::new(move |picked: Vec<Picked>| {
        files.set(picked);
        anyway.set(false);
    });
    let can = move || {
        files.with(|f| !f.is_empty())
            && (checked.get().ok() || anyway.get())
            && !working.get()
            && limit_ok(limited, attempt.get(), over.get())
            && !matches!(at.get(), CountsAt::Chosen(ref v) if crate::time::from_input(v).is_none())
    };
    let email = String::from(js_sys::encode_uri_component(&page.email));
    let path = format!("{base}/submissions");
    let who = first.to_owned();
    let send = move |_| {
        if !can() {
            return;
        }
        let when = match at.get_untracked() {
            CountsAt::Now => "now".to_owned(),
            CountsAt::Last => "last".to_owned(),
            CountsAt::Chosen(v) => match crate::time::from_input(&v) {
                Some(t) => String::from(js_sys::encode_uri_component(&t)),
                None => return,
            },
        };
        let url = format!(
            "{path}{}",
            submit_query(
                &email,
                &when,
                !checked.get_untracked().ok(),
                attempt.get_untracked(),
                over.get_untracked(),
            )
        );
        let list = files.get_untracked();
        let who = who.clone();
        working.set(true);
        refused.set(None);
        leptos::task::spawn_local(async move {
            match crate::upload::send::<SubmitReply>(&url, &list, move |p| progress.set(Some(p)))
                .await
            {
                Ok(_) => {
                    said.set(Some(format!(
                        "Sent. It counts for {who} as soon as it’s graded."
                    )));
                    done();
                }
                Err(p) => refused.set(Some(p.message)),
            }
            working.set(false);
            progress.set(None);
        });
    };
    let now_ms = crate::time::now_millis();
    let quick = [("Due", due.clone()), ("Late until", late_due)]
        .into_iter()
        .filter_map(|(l, d)| Some((l, d?)))
        .collect::<Vec<_>>();
    let rules_line = {
        let mut parts = vec![];
        if !rules.required.is_empty() {
            parts.push(format!("must include {}", rules.required.join(", ")));
        }
        if let Some(m) = rules.max_bytes {
            parts.push(format!("up to {} in all", size(m)));
        }
        if rules.unpack_archives {
            parts.push("one .zip is unpacked".to_owned());
        }
        (!parts.is_empty()).then(|| format!("Their rules: {}.", parts.join("; ")))
    };
    let due_for_choose = due.clone();
    let due_for_now = due;
    let body = view! {
        <div class="stack g-2">
            <span class="label">"Files"</span>
            {move || if files.with(Vec::is_empty) {
                view! {
                    <Dropzone title="Drop their files or folder here" hint="or one .zip / .tar.gz archive"
                        takes=Takes::FilesOrFolder compact=true on_files=on_files/>
                }.into_any()
            } else {
                view! {
                    <ul class="filelist">{files.with(|f| f.iter().map(|p| view! { <li><span class="fn">{p.path.clone()}</span><span class="xs faint">{size(p.size)}</span></li> }).collect_view())}</ul>
                    <button class="btn-link small" type="button" style="align-self: flex-start" on:click=move |_| { files.set(Vec::new()); anyway.set(false); }>"Choose other files"</button>
                }.into_any()
            }}
            {rules_line.map(|r| view! { <span class="xs faint">{r}</span> })}
            {move || {
                let c = checked.get();
                (files.with(|f| !f.is_empty()) && !c.ok()).then(|| {
                    let mut skips = vec![];
                    if !c.missing.is_empty() { skips.push("the required files rule"); }
                    if c.over_limit { skips.push("the size limit"); }
                    view! {
                        <div class="alert alert-warn small"><div class="body stack g-2">
                            {(!c.missing.is_empty()).then(|| view! { <span class="iconline"><Icon name="alert" small=true/>{format!("Missing required files: {}", c.missing.join(", "))}</span> })}
                            {c.over_limit.then(|| view! { <span class="iconline"><Icon name="alert" small=true/>{format!("Over the size limit ({})", size(c.total))}</span> })}
                            <label class="check small">
                                <input type="checkbox" prop:checked=move || anyway.get() on:change=move |e| anyway.set(event_target_checked(&e))/>
                                <span>{format!("Send anyway (skips {})", skips.join(" and "))}</span>
                            </label>
                        </div></div>
                    }
                })
            }}
        </div>
        <fieldset class="stack g-2 fs">
            <legend class="small strong">"Counts at"</legend>
            <label class="check small">
                <input type="radio" name="sf-at" prop:checked=move || at.get() == CountsAt::Now on:change=move |_| at.set(CountsAt::Now)/>
                <span>"Now "{late_said(Some(now_ms), &due_for_now)}</span>
            </label>
            {latest.map(|l| {
                let ms = crate::time::millis(&l);
                let d = due_for_choose.clone();
                view! {
                    <label class="check small">
                        <input type="radio" name="sf-at" prop:checked=move || at.get() == CountsAt::Last on:change=move |_| at.set(CountsAt::Last)/>
                        <span>"Their last time "<span class="faint">{format!("· {} ", when(&l))}</span>{late_said(ms, &d)}</span>
                    </label>
                }
            })}
            <label class="check small">
                <input type="radio" name="sf-at" prop:checked=move || matches!(at.get(), CountsAt::Chosen(_))
                    on:change=move |_| at.set(CountsAt::Chosen(crate::time::to_input(&crate::time::iso_now()).unwrap_or_default()))/>
                <span>"Choose a time "{
                    let d = due_for_choose.clone();
                    move || match at.get() {
                        CountsAt::Chosen(v) => late_said(crate::time::from_input(&v).and_then(|t| crate::time::millis(&t)), &d),
                        _ => ().into_any(),
                    }
                }</span>
            </label>
            {move || match at.get() {
                CountsAt::Chosen(v) => Some(view! {
                    <div class="choose stack g-2">
                        <input class="input" type="datetime-local" aria-label="Counts at" prop:value=v.clone()
                            max=crate::time::to_input(&crate::time::iso_now()).unwrap_or_default()
                            on:input=move |e| at.set(CountsAt::Chosen(event_target_value(&e)))/>
                        <span class="row g-1 chips">
                            {quick.iter().map(|(label, d)| {
                                let value = crate::time::to_input(d).unwrap_or_default();
                                let ahead = crate::time::millis(d).is_some_and(|ms| ms > now_ms);
                                let on = value == v;
                                let set = value.clone();
                                view! {
                                    <button type="button" class="chipbtn" class:on=on disabled=ahead
                                        data-tip=ahead.then_some("That’s still ahead; a counted time can’t be in the future.")
                                        on:click=move |_| at.set(CountsAt::Chosen(set.clone()))>
                                        <span class="faint">{*label}</span>" "{when(d)}
                                    </button>
                                }
                            }).collect_view()}
                        </span>
                    </div>
                }),
                _ => None,
            }}
        </fieldset>
        <label class="check small">
            <input type="checkbox" prop:checked=move || attempt.get() on:change=move |e| attempt.set(event_target_checked(&e))/>
            <span class="stack"><span>"Count toward their attempts"</span>
                <span class="hint">"Unticked, it doesn’t use one of their attempts."</span></span>
        </label>
        {move || over_text.clone().filter(|_| attempt.get()).map(|text| view! {
            <div class="alert alert-warn small over-limit"><div class="body stack g-2">
                <span class="iconline"><Icon name="alert" small=true/>{format!("{text}.")}</span>
                <label class="check small">
                    <input type="checkbox" prop:checked=move || over.get() on:change=move |e| over.set(event_target_checked(&e))/>
                    <span>"Go over their limit"</span>
                </label>
            </div></div>
        })}
        <span class="xs faint">{format!("It counts for {first} as soon as it’s graded.")}</span>
        {move || progress.get().map(|p| view! { <div class="meter" role="progressbar"><span style=format!("width: {:.0}%", p * 100.0)></span></div> })}
    }
    .into_any();
    let go = view! {
        <button class="btn btn-primary" type="button" disabled=move || !can() on:click=send>
            <Icon name="upload"/>{format!("Submit for {first}")}
        </button>
    }
    .into_any();
    (format!("Submit for {first}"), body, go)
}

#[allow(clippy::too_many_arguments)]
fn retime(
    page: &StaffStudentPage,
    course: &str,
    first: &str,
    due: Option<String>,
    said: RwSignal<Option<String>>,
    refused: RwSignal<Option<String>>,
    working: RwSignal<bool>,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> (String, AnyView, AnyView) {
    let value = RwSignal::new(crate::time::to_input(&page.counted_at).unwrap_or_default());
    let path = format!(
        "/courses/{course}/submissions/{}/counted-at",
        page.submission
    );
    let counts = page.counts;
    let put = move |at: String| {
        let path = path.clone();
        working.set(true);
        refused.set(None);
        leptos::task::spawn_local(async move {
            match crate::api::put::<Retimed>(&path, &serde_json::json!({ "at": at })).await {
                Ok(r) => {
                    let late = r.late.map_or("on time".to_owned(), |l| format!("late {l}"));
                    let also = if r.activated { "; it counts now" } else { "" };
                    said.set(Some(format!(
                        "It counts at {} now ({late}){also}.",
                        when(&r.to)
                    )));
                    done();
                }
                Err(p) => refused.set(Some(p.message)),
            }
            working.set(false);
        });
    };
    let put = StoredValue::new(put);
    let body = view! {
        <dl class="kv small">
            <dt>"Arrived"</dt><dd>{when(&page.created_at)}</dd>
            <dt>"Counts at"</dt><dd>{when(&page.counted_at)}</dd>
        </dl>
        <label class="small stack g-1">
            "New counted time"
            <input class="input" type="datetime-local" prop:value=move || value.get()
                max=crate::time::to_input(&crate::time::iso_now()).unwrap_or_default()
                on:input=move |e| value.set(event_target_value(&e))/>
        </label>
        <span class="small">{move || late_said(crate::time::from_input(&value.get()).and_then(|t| crate::time::millis(&t)), &due)}</span>
        {(!counts).then(|| view! { <span class="small muted">{format!("It will count for {first} (made to count).")}</span> })}
        <div>
            <button type="button" class="btn btn-sm btn-ghost" disabled=move || working.get()
                on:click=move |_| put.with_value(|p| p("arrived".to_owned()))>
                <Icon name="undo" small=true/>"Back to when it arrived"
            </button>
        </div>
    }
    .into_any();
    let go = view! {
        <button class="btn btn-primary" type="button" disabled=move || working.get() || crate::time::from_input(&value.get()).is_none()
            on:click=move |_| if let Some(t) = crate::time::from_input(&value.get_untracked()) { put.with_value(|p| p(t)) }>
            "Change"
        </button>
    }
    .into_any();
    ("Change counted time".to_owned(), body, go)
}

fn activate_outdated(
    page: &StaffStudentPage,
    course: &str,
    said: RwSignal<Option<String>>,
    refused: RwSignal<Option<String>>,
    working: RwSignal<bool>,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> (String, AnyView, AnyView) {
    let tell = RwSignal::new(Tell::Changed);
    let build = page.run.as_ref().map(|r| r.build).unwrap_or_default();
    let current = page.current_build.unwrap_or_default();
    let path = format!("/courses/{course}/submissions/{}/activate", page.submission);
    let go = move |_| {
        let path = path.clone();
        working.set(true);
        refused.set(None);
        leptos::task::spawn_local(async move {
            let body = serde_json::json!({ "tell": tell.get_untracked().as_str() });
            match crate::api::post::<Activated>(&path, &body).await {
                Ok(_) => {
                    said.set(Some(format!(
                        "It counts now, and is being regraded on build {current}."
                    )));
                    done();
                }
                Err(p) => refused.set(Some(p.message)),
            }
            working.set(false);
        });
    };
    let body = view! {
        <p>{format!("Its results are from build {build}, so it has to be regraded on build {current}. It counts at once, showing “Regrading” until the new results are in.")}</p>
        <div class="stack g-2"><span class="label" id="tell-l">"Tell the student"</span><TellChoice tell=tell/></div>
    }
    .into_any();
    let go = view! { <button class="btn btn-primary" type="button" disabled=move || working.get() on:click=go>"Make it count"</button> }.into_any();
    ("Make this submission count?".to_owned(), body, go)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_query_says_for_whom_when_and_what_to_skip() {
        assert_eq!(
            submit_query("a%40x", "now", false, true, false),
            "?for=a%40x&at=now"
        );
        assert_eq!(
            submit_query("a%40x", "last", true, true, false),
            "?for=a%40x&at=last&skip=required,size"
        );
        assert_eq!(
            submit_query("a%40x", "now", false, false, true),
            "?for=a%40x&at=now&attempt=false",
            "not one of their attempts, so not over"
        );
        assert_eq!(
            submit_query("a%40x", "now", false, true, true),
            "?for=a%40x&at=now&over_limit=true"
        );
        assert!(limit_ok(false, true, false), "an attempt left");
        assert!(!limit_ok(true, true, false), "none left: held back");
        assert!(limit_ok(true, true, true), "going over");
        assert!(limit_ok(true, false, false), "not one of their attempts");
        assert_eq!(over_their_limit(None), None);
        assert_eq!(over_their_limit(Some(Attempts { used: 2, limit: 3 })), None);
        assert_eq!(
            over_their_limit(Some(Attempts { used: 3, limit: 3 })).as_deref(),
            Some("This would be attempt 4 of their 3")
        );
    }

    #[test]
    fn lateness_reads_in_minutes_hours_or_days() {
        let due = Some(0.0);
        assert_eq!(late_words(-1.0, due), None);
        assert_eq!(late_words(0.0, due), None, "on the dot is on time");
        assert_eq!(late_words(5.0 * 60_000.0, due).as_deref(), Some("5 min"));
        assert_eq!(late_words(3.0 * 3_600_000.0, due).as_deref(), Some("3 h"));
        assert_eq!(late_words(2.0 * 86_400_000.0, due).as_deref(), Some("2 d"));
        assert_eq!(late_words(1.0, None), None, "no deadline");
    }
}
