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
    let email = RwSignal::new(String::new());
    let given = RwSignal::new(String::new());
    let family = RwSignal::new(String::new());
    let role = RwSignal::new("student".to_owned());
    let busy = RwSignal::new(false);
    let said = RwSignal::new(None::<String>);
    let refused = RwSignal::new(None::<String>);
    let ready = move || {
        split_emails(&email.get()).len() == 1
            && email.with(|e| e.contains('@'))
            && given.with(|g| !g.trim().is_empty())
            && family.with(|f| !f.trim().is_empty())
    };
    let go = move |_| {
        if !ready() {
            return;
        }
        let address = split_emails(&email.get_untracked()).remove(0);
        let body = serde_json::json!({
            "role": role.get_untracked(),
            "given": given.get_untracked().trim(),
            "family": family.get_untracked().trim(),
        });
        let path = format!(
            "/courses/{course}/members/{}",
            String::from(js_sys::encode_uri_component(&address))
        );
        busy.set(true);
        refused.set(None);
        leptos::task::spawn_local(async move {
            match crate::api::put::<MemberChange>(&path, &body).await {
                Ok(c) => {
                    said.set(Some(change_line(&c)));
                    email.set(String::new());
                    given.set(String::new());
                    family.set(String::new());
                    done();
                }
                Err(p) => refused.set(Some(p.message)),
            }
            busy.set(false);
        });
    };
    let body = view! {
        <label class="stack g-1 small">"Email"
            <input class="input" type="email" autocomplete="off" prop:value=move || email.get() on:input=move |e| email.set(event_target_value(&e))/>
        </label>
        <div class="grid2">
            <label class="stack g-1 small">"Given name"
                <input class="input" prop:value=move || given.get() on:input=move |e| given.set(event_target_value(&e))/>
            </label>
            <label class="stack g-1 small">"Family name"
                <input class="input" prop:value=move || family.get() on:input=move |e| family.set(event_target_value(&e))/>
            </label>
        </div>
        <label class="stack g-1 small">"Role"
            <select class="input sel" prop:value=move || role.get() on:change=move |e| role.set(event_target_value(&e))>
                {["student", "grader", "instructor"].into_iter().map(|r| view! {
                    <option value=r selected=move || role.with(|x| x == r)>{r}</option>
                }).collect_view()}
            </select>
        </label>
        <span class="hint">"Someone already in the course gets this role; someone dropped is restored."</span>
        {move || said.get().map(|s| view! { <p class="small" role="status">{s}". Add another, or close."</p> })}
        {move || refused.get().map(|m| view! {
            <div class="alert alert-fail small" role="alert"><div class="body"><span>{m}</span></div></div>
        })}
    }
    .into_any();
    let go = view! {
        <button class="btn btn-primary" type="button" disabled=move || busy.get() || !ready() on:click=go>"Add"</button>
    }
    .into_any();
    ("Add a person".to_owned(), body, go)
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
    let over = RwSignal::new(false);
    let take = move |f: Option<web_sys::File>| {
        file.set(f);
        preview.set(None);
        result.set(None);
        refused.set(None);
    };
    let picked = move |_| {
        take(
            input
                .get_untracked()
                .and_then(|i| i.files())
                .and_then(|l| l.get(0)),
        )
    };
    let body = view! {
        {move || match file.get() {
            None => view! {
                <div class=move || if over.get() { "drop is-over" } else { "drop" }
                    on:dragover=move |e: web_sys::DragEvent| { e.prevent_default(); over.set(true); }
                    on:dragleave=move |_| over.set(false)
                    on:drop=move |e: web_sys::DragEvent| {
                        e.prevent_default();
                        over.set(false);
                        take(e.data_transfer().and_then(|d| d.files()).and_then(|l| l.get(0)));
                    }>
                    <span class="dz-ic" aria-hidden="true"><Icon name="upload"/></span>
                    <span class="strong">"Drop the roster here"</span>
                    <span class="small muted">"a .csv file"</span>
                    <button class="btn btn-sm" type="button" on:click=move |_| { if let Some(i) = input.get() { i.click(); } }>"Choose file"</button>
                </div>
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
        <input type="file" accept=".csv,text/csv" class="sr-only" tabindex="-1" aria-hidden="true" node_ref=input on:change=picked/>
        <details class="fmt" open>
            <summary class="small">"The file’s format"</summary>
            <div class="stack g-2 small">
                <span>"A CSV with a header row and an "<span class="mono">"email"</span>" column; a "<span class="mono">"name"</span>" column is optional (“Last, First” or “First Last”):"</span>
                <pre class="code small">"email,name\nf.acosta@ufl.edu,\"Acosta, Farah\"\nl.nguyen@ufl.edu,Linh Nguyen"</pre>
                <span>"Or Canvas’s gradebook export as it downloads: its SIS login becomes the email, and its points row and test student are skipped."</span>
            </div>
        </details>
        <label class="check small">
            <input type="checkbox" prop:checked=move || sync.get() on:change=move |e| { sync.set(event_target_checked(&e)); preview.set(None); }/>
            <span>"Also drop students not in the file"</span>
        </label>
        <span class="hint">"Students are added or restored; staff in the file are left alone."</span>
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
