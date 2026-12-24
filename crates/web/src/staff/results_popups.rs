//! The Results tab's popups: regrading the outdated (with whom to tell),
//! Download all, and the CSV export.

use leptos::prelude::*;
use pedagog_core::api::{RegradesQueued, ResultsPage};

use super::make_current::{Tell, TellChoice};
use super::results::who_query;
use super::table::Category;
use crate::components::Said;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Popup {
    RegradeOutdated,
    DownloadAll,
    Export,
}

/// Who the download and export cover: the eye's choice, never the search.
pub fn covers(dropped: bool, staff: bool) -> String {
    let also: Vec<&str> = [(dropped, "dropped students"), (staff, "staff submissions")]
        .into_iter()
        .filter_map(|(on, s)| on.then_some(s))
        .collect();
    if also.is_empty() {
        "Covers active students only; the search and filters don’t narrow it.".to_owned()
    } else {
        format!(
            "Covers the active students plus {}; the search and filters don’t narrow it.",
            also.join(" and ")
        )
    }
}

/// Rows whose scores the export leaves empty (graded or regraded right now).
pub fn busy(page: &ResultsPage) -> usize {
    page.rows
        .iter()
        .filter(|r| Category::of(r) == Category::Grading)
        .count()
}

#[component]
pub fn Popups(
    which: Popup,
    base: String,
    page: ResultsPage,
    dropped: bool,
    staff: bool,
    close: impl Fn() + Copy + Send + Sync + 'static,
    done: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let submitted = page.rows.iter().filter(|r| r.submission.is_some()).count();
    let n = page.outdated;
    let build = page.current_build;
    let tell = RwSignal::new(Tell::Changed);
    let tests = RwSignal::new(false);
    let busy_n = busy(&page);
    let working = RwSignal::new(false);
    let said = RwSignal::new(None::<Result<String, String>>);
    let regrade_path = format!("{base}/regrade");
    let go = move |_| {
        working.set(true);
        let path = regrade_path.clone();
        let body =
            serde_json::json!({ "scope": "outdated", "tell": tell.get_untracked().as_str() });
        leptos::task::spawn_local(async move {
            match crate::api::post::<RegradesQueued>(&path, &body).await {
                Ok(q) => {
                    said.set(Some(Ok(format!(
                        "Queued {} regrades on build {}.",
                        q.runs, q.build
                    ))));
                    done();
                }
                Err(p) => said.set(Some(Err(p.message))),
            }
            working.set(false);
        });
    };
    let zip = crate::api::url(&format!(
        "{base}/download{}",
        who_query(dropped, staff, false)
    ));
    let csv = move || {
        crate::api::url(&format!(
            "{base}/export.csv{}",
            who_query(dropped, staff, tests.get())
        ))
    };
    let (title, body, action): (String, AnyView, AnyView) = match which {
        Popup::RegradeOutdated => (
            format!("Regrade the {n} outdated"),
            view! {
                <p>{format!("Grades {n} submissions again on {}: each student’s that counts, or under highest each of their graded ones. Until each finishes, its row shows “Regrading” with no score, for staff and for the student.",
                    build.map_or("the current build".to_owned(), |b| format!("build {b}")))}</p>
                <div class="stack g-2"><span class="label" id="tell-l">"Tell students"</span><TellChoice tell=tell/></div>
            }.into_any(),
            view! { <button class="btn btn-primary" type="button" disabled=move || working.get() on:click=go.clone()>{format!("Regrade {n}")}</button> }.into_any(),
        ),
        Popup::DownloadAll => (
            format!("Download {submitted} submissions"),
            view! {
                <p>"Saves a .zip with a folder per student, named by email, with their files and, where graded, "<span class="mono">".pedagog/results.yaml"</span>"."</p>
                <p class="small muted">{covers(dropped, staff)}</p>
            }.into_any(),
            view! { <a class="btn btn-primary" href=zip download="" on:click=move |_| close()>"Download"</a> }.into_any(),
        ),
        Popup::Export => (
            "Export results".to_owned(),
            view! {
                <p>"A CSV with a row per student: status, the four stage scores, counted and arrival times, lateness, and who activated or sent it."</p>
                <label class="check">
                    <input type="checkbox" prop:checked=move || tests.get() on:change=move |e| tests.set(event_target_checked(&e))/>
                    <span class="stack"><span class="strong">"A points column per test"</span><span class="hint">"The current build’s tests, parts rolled into their test."</span></span>
                </label>
                {(busy_n > 0).then(|| view! {
                    <div class="alert alert-warn"><span class="ic" aria-hidden="true">"!"</span><div class="body">
                        <span class="strong">"Some scores will be empty"</span>
                        <span class="small">{format!("{busy_n} {} being graded or regraded; their scores are empty, with status “grading”.", if busy_n == 1 { "student is" } else { "students are" })}</span>
                    </div></div>
                })}
                <p class="small muted">{covers(dropped, staff)}</p>
            }.into_any(),
            view! { <a class="btn btn-primary" href=csv download="" on:click=move |_| close()>{if busy_n > 0 { "Export anyway" } else { "Export" }}</a> }.into_any(),
        ),
    };
    view! {
        <div class="backdrop">
            <div class="dialog" role="dialog" aria-modal="true" aria-labelledby="rp-h">
                <h2 class="dialog-h" id="rp-h">{title}</h2>
                <div class="dialog-b stack g-4">
                    {move || match said.get() {
                        Some(Ok(m)) => view! { <p role="status">{m}</p> }.into_any(),
                        _ => ().into_any(),
                    }}
                    <div class="stack g-4" class:is-hidden=move || matches!(said.get(), Some(Ok(_)))>{body}</div>
                    {move || match said.get() {
                        Some(Err(m)) => Some(view! { <div class="alert alert-fail" role="alert"><span class="ic" aria-hidden="true">"✕"</span><div class="body"><Said text=m/></div></div> }),
                        _ => None,
                    }}
                </div>
                <div class="dialog-f">
                    {move || if matches!(said.get(), Some(Ok(_))) {
                        view! { <button class="btn btn-primary" type="button" on:click=move |_| close()>"Done"</button> }.into_any()
                    } else {
                        view! { <button class="btn btn-ghost" type="button" on:click=move |_| close()>"Cancel"</button> }.into_any()
                    }}
                    <span class:is-hidden=move || matches!(said.get(), Some(Ok(_)))>{action}</span>
                </div>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::staff::table::tests::row;
    use pedagog_core::api::RunState;
    use pedagog_core::view::Stage;

    #[test]
    fn the_popups_say_who_they_cover_and_what_is_empty() {
        assert!(covers(false, false).starts_with("Covers active students only"));
        assert!(covers(true, true).contains("dropped students and staff submissions"));
        let mut grading = row("G", "g@x");
        grading.status = Some(RunState::Grading);
        let page = ResultsPage {
            rows: vec![row("A", "a@x"), grading],
            submitted: 2,
            students: 2,
            student_stage: Stage::Visible,
            current_build: Some(14),
            outdated: 0,
        };
        assert_eq!(busy(&page), 1);
    }
}
