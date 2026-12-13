//! The Members page's popups: adding people (one or many emails, a role, and
//! names for one), and importing a roster (preview first, then import).

use leptos::prelude::*;
use pedagog_core::api::{ImportPreview, Imported, MemberChange};

use super::members::change_line;
use crate::components::icons::Icon;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Add,
    Import,
}

/// Emails typed one per line, or separated by commas, semicolons or spaces;
/// lowercased, each once.
pub fn split_emails(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for e in text
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .map(|e| e.trim().to_lowercase())
        .filter(|e| !e.is_empty())
    {
        if !out.contains(&e) {
            out.push(e);
        }
    }
    out
}

fn people(n: usize) -> String {
    format!("{n} {}", if n == 1 { "person" } else { "people" })
}

/// What an import would do, line by line.
pub fn preview_lines(p: &ImportPreview, sync: bool) -> Vec<String> {
    let mut lines = vec![format!("{} listed", people(p.listed))];
    for (n, what) in [
        (p.would_add, "would be added"),
        (p.would_restore, "would be restored"),
        (p.already, "already enrolled"),
    ] {
        if n > 0 {
            lines.push(format!("{} {what}", people(n)));
        }
    }
    if !p.staff.is_empty() {
        lines.push(format!(
            "{} on staff, left alone: {}",
            people(p.staff.len()),
            p.staff.join(", ")
        ));
    }
    if sync {
        lines.push(match p.would_drop.len() {
            0 => "Nobody would be dropped".to_owned(),
            n => format!(
                "{} not in the file would be dropped: {}",
                people(n),
                p.would_drop.join(", ")
            ),
        });
    }
    lines.extend(
        p.skipped
            .iter()
            .map(|s| format!("Line {} skipped: {}", s.line, s.why)),
    );
    lines
}

/// What an import did, line by line.
pub fn imported_lines(i: &Imported) -> Vec<String> {
    let mut lines: Vec<String> = [
        (i.added, "added"),
        (i.restored, "restored"),
        (i.already, "already enrolled"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, what)| format!("{} {what}", people(n)))
    .collect();
    if !i.staff.is_empty() {
        lines.push(format!("{} on staff, left alone", people(i.staff.len())));
    }
    if !i.dropped.is_empty() {
        lines.push(format!(
            "{} dropped: {}",
            people(i.dropped.len()),
            i.dropped.join(", ")
        ));
    }
    lines.extend(
        i.skipped
            .iter()
            .map(|s| format!("Line {} skipped: {}", s.line, s.why)),
    );
    lines.push(format!("{} students now", i.students));
    lines
}

#[component]
pub fn MembersPopup(
    which: Which,
    course: String,
    close: impl Fn() + Copy + Send + Sync + 'static,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let (title, body, go) = match which {
        Which::Add => add(course, done),
        Which::Import => import(course, done),
    };
    view! {
        <div class="backdrop">
            <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="mp-h">
                <h2 class="dialog-h" id="mp-h">{title}</h2>
                <div class="dialog-b stack g-4">{body}</div>
                <div class="dialog-f">
                    <button class="btn btn-ghost" type="button" on:click=move |_| close()>"Close"</button>
                    {go}
                </div>
            </div>
        </div>
    }
}

fn lines_view(lines: Vec<String>) -> AnyView {
    view! { <ul class="hist-list small" role="status">{lines.into_iter().map(|l| view! { <li>{l}</li> }).collect_view()}</ul> }.into_any()
}

fn add(
    course: String,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> (String, AnyView, AnyView) {
    let emails = RwSignal::new(String::new());
    let role = RwSignal::new("student");
    let given = RwSignal::new(String::new());
    let family = RwSignal::new(String::new());
    let busy = RwSignal::new(false);
    let results = RwSignal::new(None::<Vec<String>>);
    let one = move || emails.with(|e| split_emails(e).len() == 1);
    let go = move |_| {
        let list = split_emails(&emails.get_untracked());
        if list.is_empty() {
            return;
        }
        let single = list.len() == 1;
        let names = (given.get_untracked(), family.get_untracked());
        let (course, r) = (course.clone(), role.get_untracked());
        busy.set(true);
        leptos::task::spawn_local(async move {
            let mut lines = Vec::new();
            for email in &list {
                let mut body = serde_json::json!({ "role": r });
                if single {
                    for (k, v) in [("given", &names.0), ("family", &names.1)] {
                        if !v.trim().is_empty() {
                            body[k] = serde_json::json!(v.trim());
                        }
                    }
                }
                let path = format!(
                    "/courses/{course}/members/{}",
                    String::from(js_sys::encode_uri_component(email))
                );
                lines.push(match crate::api::put::<MemberChange>(&path, &body).await {
                    Ok(c) => change_line(&c),
                    Err(p) => format!("{email}: {}", p.message),
                });
            }
            results.set(Some(lines));
            busy.set(false);
            done();
        });
    };
    let body = view! {
        <label class="stack g-1 small">
            "Emails (one per line, or separated by commas)"
            <textarea class="input" rows="4" prop:value=move || emails.get() on:input=move |e| emails.set(event_target_value(&e))></textarea>
        </label>
        <div class="stack g-2">
            <span class="label" id="ap-role">"Role"</span>
            <div class="seg" role="group" aria-labelledby="ap-role">
                {["student", "grader", "instructor"].into_iter().map(|r| view! {
                    <button type="button" aria-pressed=move || (role.get() == r).to_string() on:click=move |_| role.set(r)>{r}</button>
                }).collect_view()}
            </div>
        </div>
        {move || one().then(|| view! {
            <div class="row g-2 nw">
                <input class="input" aria-label="Given name" placeholder="Given name (optional)" prop:value=move || given.get() on:input=move |e| given.set(event_target_value(&e))/>
                <input class="input" aria-label="Family name" placeholder="Family name (optional)" prop:value=move || family.get() on:input=move |e| family.set(event_target_value(&e))/>
            </div>
        })}
        {move || results.get().map(lines_view)}
    }
    .into_any();
    let go = view! {
        <button class="btn btn-primary" type="button" disabled=move || busy.get() || emails.with(|e| split_emails(e).is_empty()) on:click=go>
            {move || match emails.with(|e| split_emails(e).len()) { 0 | 1 => "Add".to_owned(), n => format!("Add {n}") }}
        </button>
    }
    .into_any();
    ("Add people".to_owned(), body, go)
}

fn import(
    course: String,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> (String, AnyView, AnyView) {
    let file = RwSignal::new_local(None::<web_sys::File>);
    let sync = RwSignal::new(false);
    let busy = RwSignal::new(false);
    let preview = RwSignal::new(None::<ImportPreview>);
    let result = RwSignal::new(None::<Vec<String>>);
    let refused = RwSignal::new(None::<String>);
    let input = NodeRef::<leptos::html::Input>::new();
    let send = move |dry: bool| {
        let Some(f) = file.get_untracked() else {
            return;
        };
        let mut q = vec![];
        if sync.get_untracked() {
            q.push("sync=true");
        }
        if dry {
            q.push("dry_run=true");
        }
        let path = format!(
            "/courses/{course}/members/import{}",
            if q.is_empty() {
                String::new()
            } else {
                format!("?{}", q.join("&"))
            }
        );
        busy.set(true);
        refused.set(None);
        leptos::task::spawn_local(async move {
            if dry {
                match crate::api::post_file::<ImportPreview>(&path, "text/csv", &f).await {
                    Ok(p) => preview.set(Some(p)),
                    Err(p) => refused.set(Some(p.message)),
                }
            } else {
                match crate::api::post_file::<Imported>(&path, "text/csv", &f).await {
                    Ok(i) => {
                        result.set(Some(imported_lines(&i)));
                        done();
                    }
                    Err(p) => refused.set(Some(p.message)),
                }
            }
            busy.set(false);
        });
    };
    let send = StoredValue::new(send);
    let picked = move |_| {
        let f = input
            .get_untracked()
            .and_then(|i| i.files())
            .and_then(|l| l.get(0));
        file.set(f);
        preview.set(None);
        result.set(None);
    };
    let body = view! {
        <p class="small muted">"A CSV with an email column (and optionally a name), or Canvas’s gradebook export. Students are added; staff in the file are left alone."</p>
        <input class="input" type="file" accept=".csv,text/csv" aria-label="Roster file" node_ref=input on:change=picked/>
        <label class="check small">
            <input type="checkbox" prop:checked=move || sync.get() on:change=move |e| { sync.set(event_target_checked(&e)); preview.set(None); }/>
            <span>"Also drop students not in the file"</span>
        </label>
        {move || preview.get().filter(|_| result.with(Option::is_none)).map(|p| view! {
            <div class="stack g-1"><span class="small strong">"Preview"</span>{lines_view(preview_lines(&p, sync.get_untracked()))}</div>
        })}
        {move || result.get().map(|l| view! {
            <div class="stack g-1"><span class="small strong">"Imported"</span>{lines_view(l)}</div>
        })}
        {move || refused.get().map(|m| view! {
            <div class="alert alert-fail small" role="alert"><div class="body"><span>{m}</span></div></div>
        })}
    }
    .into_any();
    let go = view! {
        {move || if preview.with(Option::is_none) || result.with(Option::is_some) {
            view! {
                <button class="btn btn-primary" type="button" disabled=move || busy.get() || file.with(Option::is_none) || result.with(Option::is_some)
                    on:click=move |_| send.with_value(|s| s(true))><Icon name="eye" small=true/>"Preview"</button>
            }.into_any()
        } else {
            view! {
                <button class="btn btn-primary" type="button" disabled=move || busy.get()
                    on:click=move |_| send.with_value(|s| s(false))><Icon name="upload" small=true/>"Import"</button>
            }.into_any()
        }}
    }
    .into_any();
    ("Import roster".to_owned(), body, go)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pedagog_core::api::SkippedRow;

    #[test]
    fn emails_split_on_lines_commas_and_spaces() {
        assert_eq!(
            split_emails(" A@ufl.edu, b@ufl.edu\nc@ufl.edu; a@ufl.edu "),
            ["a@ufl.edu", "b@ufl.edu", "c@ufl.edu"]
        );
        assert!(split_emails(" \n").is_empty());
    }

    #[test]
    fn the_preview_and_the_result_read_as_lines() {
        let p = ImportPreview {
            listed: 3,
            would_add: 1,
            would_restore: 0,
            already: 1,
            staff: vec!["prof@x".into()],
            would_drop: vec!["bob@x".into()],
            skipped: vec![SkippedRow {
                line: 5,
                why: "no email".into(),
            }],
        };
        assert_eq!(
            preview_lines(&p, true),
            [
                "3 people listed",
                "1 person would be added",
                "1 person already enrolled",
                "1 person on staff, left alone: prof@x",
                "1 person not in the file would be dropped: bob@x",
                "Line 5 skipped: no email",
            ]
        );
        assert!(
            !preview_lines(&p, false)
                .iter()
                .any(|l| l.contains("dropped")),
            "no sync, no drops"
        );
        let i = Imported {
            added: 2,
            students: 12,
            ..Default::default()
        };
        assert_eq!(imported_lines(&i), ["2 people added", "12 students now"]);
    }
}
