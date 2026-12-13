//! The Results tab's peek at one student: links, status, the four stages and
//! what they missed (read from their results when it opens).

use leptos::prelude::*;
use leptos_router::components::A;
use pedagog_core::api::ResultRow;

use super::results::{Ctx, STAGES, badges, kind_chip, num};
use super::table::{Category, display_name, score};
use crate::cache::{Kind, use_cached};
use crate::components::icons::Icon;

#[component]
pub fn Peek(row: ResultRow, ctx: Ctx) -> impl IntoView {
    let base = ctx.base.get_value();
    let course = ctx.course.get_value();
    let star = ctx.star.get_untracked();
    let email: String = js_sys::encode_uri_component(&row.email).into();
    let student = format!("{base}/students/{email}");
    let cat = Category::of(&row);
    let graded = matches!(cat, Category::Graded | Category::Outdated);
    let missed = {
        let path = format!("{base}/results/{email}");
        use_cached(
            move || path.clone(),
            Kind::Revalidate,
            |path| async move { crate::api::get::<serde_json::Value>(&path).await },
        )
    };
    let download = row
        .submission
        .map(|s| crate::api::url(&format!("/courses/{course}/submissions/{s}/download")));
    let first = display_name(&row).to_owned();
    let r = row.clone();
    let chosen =
        move || score(&r, ctx.view.with(|v| v.stage)).map(|s| (ctx.view.with(|v| v.stage), s));
    view! {
        <div class="card-head">
            <span class="stack">
                <span class="strong">{display_name(&row).to_owned()}</span>
                {(!row.name.trim().is_empty()).then(|| view! { <span class="xs faint">{row.email.clone()}</span> })}
            </span>
            <span class="row g-1 nw">
                {kind_chip(&row)}
                <A href=format!("{student}?submit") attr:class="btn btn-sm btn-ghost icon-btn"
                    attr:data-tip=format!("Submit for {first}…") attr:aria-label=format!("Submit for {first}")><Icon name="upload"/></A>
                {download.map(|href| view! {
                    <a class="btn btn-sm btn-ghost icon-btn" href=href download=""
                        data-tip="Download the counting submission (.zip)" aria-label=format!("Download {first}’s submission")><Icon name="download"/></a>
                })}
            </span>
        </div>
        <div class="card-pad stack g-3">
            {match row.submission {
                None => view! {
                    <p class="small muted iconline"><Icon name="inbox"/><span>"No submission yet."</span></p>
                    <div class="row g-2"><A href=student.clone() attr:class="btn btn-primary btn-sm"><Icon name="open"/>"Open their page"</A></div>
                }.into_any(),
                Some(_) => view! {
                    <div class="row g-2">{badges(&row, cat, true)}</div>
                    {(cat == Category::Failed).then(|| view! {
                        <div class="alert alert-fail small"><div class="body"><span>{failure(row.error_kind.as_deref())}</span></div></div>
                    })}
                    {(cat == Category::Grading).then(|| view! {
                        <p class="small muted">{if row.regrading { "No score while it regrades. The earlier results are on their page." } else { "Being graded for the first time." }}</p>
                    })}
                    {move || chosen().map(|(i, (s, t))| view! {
                        <div class="stack g-1">
                            <span class="row between small"><span class="muted">{STAGES[i]}</span><span class="num strong">{format!("{} / {}", num(s), num(t))}</span></span>
                            <span class="pbar lg"><span style=format!("width: {}%", if t > 0.0 { s / t * 100.0 } else { 0.0 })></span></span>
                        </div>
                    })}
                    {row.stages.clone().filter(|_| graded).map(|stages| view! {
                        <dl class="kv pk-scores">
                            {stages.into_iter().enumerate().map(|(i, s)| view! {
                                <dt class:on=move || ctx.view.with(|v| v.stage == i)>{STAGES[i]}{(i == star).then_some(" ★")}</dt>
                                <dd class="num">{format!("{} / {}", num(s.score), num(s.total))}<span class="faint">{format!(" · {}/{} tests", s.passed, s.tests)}</span></dd>
                            }).collect_view()}
                        </dl>
                    })}
                    {move || graded.then(|| missed.get().and_then(Result::ok).and_then(|v| missed_list(&v, star))).flatten()}
                    <dl class="kv">
                        {row.counted_at.clone().map(|at| view! {
                            <dt><Icon name="clock" small=true/>"Counts"</dt>
                            <dd>{crate::time::moment(&at).map(|m| m.text).unwrap_or(at)}{row.late.clone().filter(|_| row.late_minutes.is_some_and(|m| m > 0)).map(|l| view! { " · "<span class="c-warn">{format!("late {l}")}</span> })}</dd>
                        })}
                        {row.activated_by.clone().map(|by| view! { <dt><Icon name="usercheck" small=true/>"Activated"</dt><dd>{format!("by {by}")}</dd> })}
                        {row.submitted_by.clone().map(|by| view! { <dt><Icon name="send" small=true/>"Sent"</dt><dd>{format!("by {by}")}</dd> })}
                    </dl>
                    <div class="row g-2"><A href=student.clone() attr:class="btn btn-primary btn-sm"><Icon name="open"/>"Open their results"</A></div>
                }.into_any(),
            }}
        </div>
    }
}

/// Why it couldn't be graded, in a sentence.
pub fn failure(kind: Option<&str>) -> &'static str {
    match kind {
        Some("load") => "The tests couldn’t run with their code (it may not load).",
        Some("timeout") => "It ran out of time.",
        Some("out_of_memory") => "It ran out of memory.",
        Some("out_of_disk") => "It used more disk than allowed.",
        Some("crash") => "It stopped unexpectedly.",
        Some("no_results") | Some("invalid") => "It ended without usable results.",
        _ => "Grading couldn’t start.",
    }
}

/// Failed tests by the stage their score shows in: `(stage, names, points lost)`.
pub fn missed_tests(v: &serde_json::Value) -> Vec<(usize, Vec<String>, f64)> {
    let stage = |t: &serde_json::Value| match t["visibility"]["score"]["value"].as_str() {
        Some("visible") => 0,
        Some("after_end") => 1,
        Some("after_publish") => 2,
        _ => 3,
    };
    let mut by: Vec<(usize, Vec<String>, f64)> = (0..4).map(|i| (i, vec![], 0.0)).collect();
    for t in v["tests"].as_array().into_iter().flatten() {
        let (score, max) = (
            t["score"].as_f64().unwrap_or(0.0),
            t["max"].as_f64().unwrap_or(0.0),
        );
        // As the stage tallies count them: anything but a pass is missed.
        if t["status"].as_str() != Some("pass") {
            let i = stage(t);
            let name = t["name"]
                .as_str()
                .or(t["id"].as_str())
                .unwrap_or("?")
                .to_owned();
            by[i].1.push(name);
            by[i].2 += (max - score).max(0.0);
        }
    }
    by.into_iter().filter(|b| !b.1.is_empty()).collect()
}

/// "Missed 2 of 5 tests (−4 points)"; no points when none were lost.
pub fn missed_line(n: usize, tests: usize, lost: f64) -> String {
    if lost > 0.0 {
        format!("Missed {n} of {tests} tests (−{} points)", num(lost))
    } else {
        format!("Missed {n} of {tests} tests")
    }
}

fn missed_list(v: &serde_json::Value, star: usize) -> Option<AnyView> {
    let tests = v["tests"].as_array().map_or(0, Vec::len);
    if tests == 0 {
        return None;
    }
    let by = missed_tests(v);
    if by.is_empty() {
        return Some(view! { <p class="small iconline c-pass"><Icon name="check"/><span>{format!("Passed all {tests} tests.")}</span></p> }.into_any());
    }
    let n: usize = by.iter().map(|b| b.1.len()).sum();
    let lost: f64 = by.iter().map(|b| b.2).sum();
    Some(view! {
        <div class="stack g-2">
            <span class="small strong">{missed_line(n, tests, lost)}</span>
            <ul class="missed">
                {by.into_iter().map(|(i, names, pts)| view! {
                    <li>
                        <span class="xs">{STAGES[i]}{(i > star).then(|| view! { " · "<Icon name="eyeoff" small=true/>" not shown to them yet" })}</span>
                        <span class="mono small">{names.join(", ")}</span>
                        {(pts > 0.0).then(|| view! { <span class="num small c-fail">{format!("−{}", num(pts))}</span> })}
                    </li>
                }).collect_view()}
            </ul>
        </div>
    }.into_any())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_they_missed_is_grouped_by_stage() {
        let v = serde_json::json!({"tests": [
            {"name": "push", "status": "pass", "score": 2.0, "max": 2.0, "visibility": {"score": {"value": "visible"}}},
            {"name": "pop", "status": "fail", "score": 0.0, "max": 3.0, "visibility": {"score": {"value": "visible"}}},
            {"name": "len", "status": "fail", "score": 1.0, "max": 2.0, "visibility": {"score": {"value": "after_end"}}},
            {"name": "big", "status": "error", "score": 0.0, "max": 4.0, "visibility": {"score": {"value": "hidden"}}}
        ]});
        assert_eq!(
            missed_tests(&v),
            [
                (0, vec!["pop".to_owned()], 3.0),
                (1, vec!["len".to_owned()], 1.0),
                (3, vec!["big".to_owned()], 4.0)
            ]
        );
        assert!(missed_tests(&serde_json::json!({"tests": null})).is_empty());
        let skipped = serde_json::json!({"tests": [{"name": "s", "status": "skip", "score": 0.0, "max": 0.0}]});
        assert_eq!(
            missed_tests(&skipped),
            [(3, vec!["s".to_owned()], 0.0)],
            "not passed, no points lost"
        );
        assert_eq!(failure(Some("timeout")), "It ran out of time.");
        assert_eq!(missed_line(1, 5, 0.0), "Missed 1 of 5 tests");
        assert_eq!(missed_line(2, 5, 4.5), "Missed 2 of 5 tests (−4.5 points)");
    }
}
