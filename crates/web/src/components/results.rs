//! A student's results: the score over the tests shown, each test with its
//! feedback, printed output and error as far as they may see them, and a
//! note on what's still hidden.

use leptos::prelude::*;
use pedagog_core::api::{PartShown, StaffTest};
use pedagog_core::results::{Status, Step, StepResult, Visibility};
use pedagog_core::view::{HiddenGroup, ShownItem, ShownTest, StudentView};

use crate::describe::{Badge as Words, points};

use super::Badge;
use super::ansi;
use super::icons::Icon;

/// What the tests noted about a run that isn't a test's result (e.g. a module
/// of the student's they ignored); nothing when there's none.
#[component]
pub fn RunNotes(notes: Vec<String>, heading: &'static str) -> impl IntoView {
    (!notes.is_empty()).then(|| {
        view! {
            <div class="alert alert-info run-notes" role="note"><span class="ic" aria-hidden="true">"●"</span><div class="body">
                <span class="strong">{heading}</span>
                {notes.into_iter().map(|n| view! { <span><super::Coded text=n/></span> }).collect_view()}
            </div></div>
        }
    })
}

/// A test's outcome as a badge.
pub fn status_badge(s: Status) -> Words {
    let (class, glyph, text) = match s {
        Status::Pass => ("b-pass", "✓", "Pass"),
        Status::Fail => ("b-fail", "✕", "Fail"),
        Status::Error => ("b-fail", "✕", "Error"),
        Status::Skip => ("", "–", "Skipped"),
    };
    Words {
        class,
        glyph,
        text: text.into(),
    }
}

/// Points for extra credit: `+1 extra` once earned, else `+0 of 1`.
pub fn extra_points(score: f64, worth: f64) -> String {
    if score > 0.0 {
        format!("+{} extra", points(score))
    } else {
        format!("+0 of {}", points(worth))
    }
}

/// A test's badge: its outcome, or that it's extra credit (never a failure).
pub fn test_badge(t: &ShownTest) -> Words {
    match t.extra_credit {
        Some(_) => Words {
            class: "",
            glyph: "+",
            text: "Extra credit".into(),
        },
        None => status_badge(t.status),
    }
}

/// A sanitized error's summary and the rest (the call chain), split at the
/// first blank line.
pub fn split_error(error: &str) -> (&str, Option<&str>) {
    match error.split_once("\n\n") {
        Some((summary, rest)) if !rest.trim().is_empty() => (summary, Some(rest.trim_end())),
        _ => (error.trim_end(), None),
    }
}

/// A rubric step: its class (`pass`, `fail`, `award`), glyph, screen-reader
/// word and points (`+2`, `0 / 1`).
pub fn step_parts(s: &Step) -> (&'static str, &'static str, &'static str, String) {
    match s.result {
        Some(StepResult::Pass) => ("pass", "✓", "passed", format!("+{}", points(s.points))),
        Some(StepResult::Fail) => (
            "fail",
            "✕",
            "failed",
            format!(
                "{} / {}",
                points(s.points),
                points(s.worth.unwrap_or(s.points))
            ),
        ),
        None => ("award", "+", "award", format!("+{}", points(s.points))),
    }
}

/// `text` around its words "the deadline", if it says them.
pub fn split_deadline(text: &str) -> Option<(&str, &str)> {
    text.split_once("the deadline")
}

/// `text` with its words "the deadline" carrying the date (when known) as a
/// tooltip that keyboard focus shows too.
pub fn with_deadline(text: String, deadline: Option<String>) -> AnyView {
    match (split_deadline(&text), deadline) {
        (Some((before, after)), Some(d)) => {
            let (before, after) = (before.to_owned(), after.to_owned());
            view! { {before}<span class="tip-term" data-tip=d tabindex="0">"the deadline"</span>{after} }
                .into_any()
        }
        _ => text.into_any(),
    }
}

/// Inside a test whose details are hidden: "Details after the deadline.",
/// "Score only.".
pub fn withheld_sentence(said: &str) -> String {
    let mut c = said.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect::<String>() + ".")
        .unwrap_or_default()
}

/// How many levels of a test's items and parts indent; deeper ones show
/// their path instead, so they stay readable on a phone.
pub const INDENT_LEVELS: usize = 4;

/// An item's or part's points: `1.5 / 2`, or extra credit's `+1 extra`.
pub fn item_points(item: &ShownItem) -> String {
    if item.extra_credit {
        extra_points(item.score, item.max)
    } else {
        format!("{} / {}", points(item.score), points(item.max))
    }
}

/// Whether a check failed here or below: a failing branch opens on load.
pub fn has_failure(item: &ShownItem) -> bool {
    item.steps
        .iter()
        .any(|s| s.result == Some(StepResult::Fail))
        || item.parts.iter().any(has_failure)
}

fn steps_view(steps: Vec<Step>) -> AnyView {
    if steps.is_empty() {
        return ().into_any();
    }
    view! {
        <ul class="isteps">
            {steps.into_iter().map(|s| {
                let (class, glyph, sr, pts) = step_parts(&s);
                view! {
                    <li>
                        <span class=format!("sg {class}") role="img" aria-label=sr>{glyph}</span>
                        <span class="sp">{pts}</span>
                        <span>{s.reason.unwrap_or_default()}{s.message.map(|m| view! { <span class="msg">{m}</span> })}</span>
                    </li>
                }
            }).collect_view()}
        </ul>
    }
    .into_any()
}

/// The parts below an item, at `depth` (an item is 1): each a row that opens,
/// failing branches open on load, guide lines up to [`INDENT_LEVELS`], then
/// the path above the list instead.
fn parts_view(parts: Vec<ShownItem>, depth: usize, path: Vec<String>) -> AnyView {
    let deep = depth > INDENT_LEVELS;
    let rows = parts
        .into_iter()
        .map(|p| {
            let open = has_failure(&p);
            let pts = item_points(&p);
            let below = [path.clone(), vec![p.name.clone()]].concat();
            let text = (!p.text.is_empty()).then(|| view! { <p class="small">{p.text.clone()}</p> });
            let nested = (!p.parts.is_empty()).then(|| parts_view(p.parts, depth + 1, below));
            view! {
                <li>
                    <details class="sub" open=open>
                        <summary><span class="chev" aria-hidden="true">"›"</span><span>{p.name}</span><span class="pts">{pts}</span></summary>
                        {text}
                        {steps_view(p.steps)}
                        {nested}
                    </details>
                </li>
            }
        })
        .collect_view();
    view! {
        <ul class=if deep { "subs deep" } else { "subs" }>
            {deep.then(|| view! { <li class="path">{path.join(" › ")}</li> })}
            {rows}
        </ul>
    }
    .into_any()
}

/// The score card and the tests.
#[component]
pub fn Results(view: StudentView, deadline: Option<String>) -> impl IntoView {
    // Extra credit isn't owed, so it isn't counted as passed or not.
    let owed = || view.tests.iter().filter(|t| t.extra_credit.is_none());
    let passed = owed().filter(|t| t.status == Status::Pass).count();
    let tests = owed().count();
    let pct = if view.total > 0.0 {
        (view.score / view.total * 100.0).clamp(0.0, 100.0)
    } else {
        0.0
    };
    let hidden: Vec<String> = view.hidden.iter().flat_map(HiddenGroup::lines).collect();
    let label = format!("{} of {} points", points(view.score), points(view.total));
    let opened: Vec<RwSignal<bool>> = view
        .tests
        .iter()
        .map(|t| RwSignal::new(failed(t)))
        .collect();
    view! {
        <div class="card card-pad stack g-3">
            <div class="score"><span class="big">{points(view.score)}</span><span class="of">{match view.points_total {
                Some(all) => format!("/ {} now · {} point{} total", points(view.total), points(all), if (all - 1.0).abs() < f64::EPSILON { "" } else { "s" }),
                None => format!("/ {}", points(view.total)),
            }}</span></div>
            <div class="meter" role="img" aria-label=label><span style=format!("width: {pct:.0}%")></span></div>
            <span class="small muted">{format!("{passed} of {tests} tests shown passed")}</span>
        </div>
        <div class="tests">
            <div class="tests-head"><OpenAll tests=opened.clone()/><span>"Test"</span><span>"Result"</span><span style="text-align: right">"Points"</span></div>
            {view.tests.into_iter().zip(opened).map(|(t, o)| view! { <Test test=t open=o deadline=deadline.clone().unwrap_or_default()/> }).collect_view()}
            {hidden.into_iter().map(|line| view! {
                <div class="hidden-note">
                    <Icon name="lock"/>
                    <span>{with_deadline(line, deadline.clone())}</span>
                </div>
            }).collect_view()}
        </div>
    }
}

/// Whether a test failed, so it starts open (extra credit never fails).
fn failed(t: &ShownTest) -> bool {
    t.extra_credit.is_none() && matches!(t.status, Status::Fail | Status::Error)
}

/// The tests-head button that opens every test, or closes them all once
/// they're all open; an empty cell when there's nothing to open.
#[component]
pub fn OpenAll(tests: Vec<RwSignal<bool>>) -> impl IntoView {
    if tests.is_empty() {
        return view! { <span></span> }.into_any();
    }
    let tests = StoredValue::new(tests);
    let all_open = move || tests.with_value(|o| o.iter().all(|s| s.get()));
    let set_all = move |to: bool| tests.with_value(|o| o.iter().for_each(|s| s.set(to)));
    let words = move || if all_open() { "Close all" } else { "Open all" };
    view! {
        <button type="button" class="hbtn" data-tip=words aria-label=words on:click=move |_| set_all(!all_open())>
            {move || if all_open() { view! { <Icon name="collapse" small=true/> } } else { view! { <Icon name="expand" small=true/> } }}
        </button>
    }
    .into_any()
}

/// A test's `<details>`, kept open or closed as `open` says, and `open`
/// following it when it's toggled by hand.
fn follows(open: RwSignal<bool>) -> NodeRef<leptos::html::Details> {
    let details = NodeRef::<leptos::html::Details>::new();
    Effect::new(move || {
        let want = open.get();
        if let Some(d) = details.get() {
            d.set_open(want);
        }
    });
    details
}

fn toggled(details: NodeRef<leptos::html::Details>, open: RwSignal<bool>) {
    if let Some(d) = details.get_untracked()
        && d.open() != open.get_untracked()
    {
        open.set(d.open());
    }
}

/// A test; `open` is controlled by the page (open all / close all) and
/// starts open when it failed. `verdict` replaces its badge and `note` goes
/// under its name (a validation's "expected to pass · failed").
#[component]
pub fn Test(
    test: ShownTest,
    open: RwSignal<bool>,
    #[prop(optional)] verdict: Option<Words>,
    #[prop(optional)] note: Option<String>,
    /// When it is, in words, for "the deadline" in its label.
    #[prop(optional)]
    deadline: String,
) -> impl IntoView {
    let badge = verdict.unwrap_or_else(|| test_badge(&test));
    let pts = match test.extra_credit {
        Some(worth) => extra_points(test.score, worth),
        None => format!("{} / {}", points(test.score), points(test.max)),
    };
    let feedback = test.feedback.unwrap_or_default();
    let stdout = test.stdout.filter(|s| !s.is_empty());
    let error = test.error.filter(|s| !s.is_empty());
    let sanitized = test.error_sanitized;
    let nothing = feedback.is_empty() && stdout.is_none() && error.is_none();
    let withheld = test.withheld.map(|w| w.said());
    let deadline_tip = (!deadline.is_empty()).then_some(deadline);
    let details = follows(open);
    view! {
        <details class="test" node_ref=details open=open.get_untracked() on:toggle=move |_| toggled(details, open)>
            <summary>
                <svg class="i i-sm chev" viewBox="0 0 24 24" aria-hidden="true"><path d="m9 6 6 6-6 6"/></svg>
                <span class="stack" style="min-width: 0">
                    <span class="tname">{test.name}</span>
                    {note.map(|n| view! { <span class="small muted">{n}</span> })}
                    {withheld.map(|w| view! { <span class="small muted withheld">{with_deadline(w.to_owned(), deadline_tip.clone())}</span> })}
                </span>
                <Badge words=badge/>
                <span class="pts">{pts}</span>
            </summary>
            <div class="test-body">
                {(!feedback.is_empty()).then(|| view! {
                    <div class="part">
                        <div class="part-h">"Feedback"</div>
                        <ul class="items">
                            {feedback.into_iter().map(|item| {
                                let path = vec![item.name.clone()];
                                view! {
                                    <li class="item">
                                        <div class="item-h"><span>{item.name.clone()}</span><span class="pts">{item_points(&item)}</span></div>
                                        {(!item.text.is_empty()).then(|| view! { <p class="small">{item.text.clone()}</p> })}
                                        {steps_view(item.steps)}
                                        {(!item.parts.is_empty()).then(|| parts_view(item.parts, 2, path))}
                                    </li>
                                }
                            }).collect_view()}
                        </ul>
                    </div>
                })}
                {stdout.map(|out| view! {
                    <div class="part"><div class="part-h">"Printed output"</div><Printed out=out/></div>
                })}
                {error.map(|err| if sanitized {
                    let (summary, chain) = split_error(&err);
                    let (summary, chain) = (summary.to_owned(), chain.map(str::to_owned));
                    view! {
                        <div class="part">
                            <div class="part-h">"Error"</div>
                            <pre class="code" style="color: var(--fail)">{summary}</pre>
                            {chain.map(|c| view! {
                                <details class="chain">
                                    <summary class="small muted" style="cursor: pointer; margin-top: 6px">"How it got there"</summary>
                                    <pre class="code">{c}</pre>
                                </details>
                            })}
                        </div>
                    }
                    .into_any()
                } else {
                    view! { <div class="part"><div class="part-h">"Error"</div><pre class="code" style="color: var(--fail)">{err}</pre></div> }.into_any()
                })}
                {match withheld {
                    Some(w) => Some(view! { <p class="small faint">{with_deadline(withheld_sentence(w), deadline_tip.clone())}</p> }.into_any()),
                    None => nothing.then(|| view! { <p class="small faint">"No details for this test."</p> }.into_any()),
                }}
            </div>
        </details>
    }
}

/// Whether a part of a test reaches the student, in a few words: `(yes, words)`.
pub fn seen_words(part: &PartShown) -> (bool, &'static str) {
    match (part.shown, part.value) {
        (true, _) => (true, "student sees now"),
        (false, Visibility::Hidden) => (false, "staff only"),
        (false, Visibility::AfterPublish) => (false, "shown on release"),
        (false, _) => (false, "shown after the deadline"),
    }
}

/// Whether the student sees a test's name, in a few words.
pub fn name_words(part: &PartShown) -> (bool, &'static str) {
    match (part.shown, part.value) {
        (true, _) => (true, "name shown"),
        (false, Visibility::Hidden) => (false, "name hidden"),
        (false, Visibility::AfterPublish) => (false, "name on release"),
        (false, _) => (false, "name after the deadline"),
    }
}

/// The label staff see beside a test's name, with why on hover.
pub fn name_seen(part: &PartShown) -> AnyView {
    let (yes, words) = name_words(part);
    view! {
        <span class=if yes { "seen yes" } else { "seen no" } data-tip=part.why.clone()>
            <Icon name=if yes { "eye" } else { "eyeoff" } small=true/>{words}
        </span>
    }
    .into_any()
}

/// The label staff see beside a part, with why on hover.
pub fn seen(part: &PartShown) -> AnyView {
    let (yes, words) = seen_words(part);
    view! {
        <span class=if yes { "seen yes" } else { "seen no" } data-tip=part.why.clone()>
            <Icon name=if yes { "eye" } else { "eyeoff" } small=true/>{words}
        </span>
    }
    .into_any()
}

fn staff_only() -> AnyView {
    view! { <span class="seen no"><Icon name="eyeoff" small=true/>"staff only"</span> }.into_any()
}

/// A staff test has something to open: parts, printed output, an error or a score trace.
pub fn opens(t: &StaffTest) -> bool {
    t.shown.feedback.as_ref().is_some_and(|f| !f.is_empty())
        || !t.stdout.is_empty()
        || !t.error.is_empty()
        || !t.error_sanitized.is_empty()
        || !t.trace.is_empty()
}

/// A test as staff see it: everything, each part labelled with whether the
/// student sees it; `open` is controlled by the page (open all / close all).
#[component]
pub fn StaffTestView(test: StaffTest, open: RwSignal<bool>) -> impl IntoView {
    let shown = test.shown.clone();
    let badge = test_badge(&shown);
    let pts = match shown.extra_credit {
        Some(worth) => extra_points(shown.score, worth),
        None => format!("{} / {}", points(shown.score), points(shown.max)),
    };
    let label = view! {
        <span class="stack" style="min-width: 0">
            <span class="tname">{shown.name.clone()}</span>
            <span class="row g-2"><span class="tid">{test.id.clone().unwrap_or_else(|| test.node.clone())}</span>{seen(&test.visibility.score)}{name_seen(&test.visibility.name)}</span>
        </span>
        <Badge words=badge/>
        <span class="pts">{pts}</span>
    };
    if !opens(&test) {
        return view! { <div class="test flat"><div class="tsum"><span></span>{label}</div></div> }
            .into_any();
    }
    let feedback = shown.feedback.clone().unwrap_or_default();
    // What the student gets when they may see an error: the helper's version, else the raw one.
    let theirs = if test.error_sanitized.is_empty() {
        test.error.clone()
    } else {
        test.error_sanitized.clone()
    };
    let raw =
        (!test.error_sanitized.is_empty() && !test.error.is_empty()).then(|| test.error.clone());
    let v = test.visibility.clone();
    let details = follows(open);
    view! {
        <details class="test" node_ref=details open=open.get_untracked() on:toggle=move |_| toggled(details, open)>
            <summary><svg class="i i-sm chev" viewBox="0 0 24 24" aria-hidden="true"><path d="m9 6 6 6-6 6"/></svg>{label}</summary>
            <div class="test-body">
                {(!feedback.is_empty()).then(|| view! {
                    <div class="part">
                        <div class="part-h">"Feedback "{seen(&v.feedback)}</div>
                        <ul class="items">
                            {feedback.into_iter().map(|item| {
                                let path = vec![item.name.clone()];
                                view! {
                                    <li class="item">
                                        <div class="item-h"><span>{item.name.clone()}</span><span class="pts">{item_points(&item)}</span></div>
                                        {(!item.text.is_empty()).then(|| view! { <p class="small">{item.text.clone()}</p> })}
                                        {steps_view(item.steps)}
                                        {(!item.parts.is_empty()).then(|| parts_view(item.parts, 2, path))}
                                    </li>
                                }
                            }).collect_view()}
                        </ul>
                    </div>
                })}
                {(!test.stdout.is_empty()).then(|| view! {
                    <div class="part"><div class="part-h">"Printed output "{seen(&v.stdout)}</div><Printed out=test.stdout.clone()/></div>
                })}
                {(!theirs.is_empty()).then(|| view! {
                    <div class="part">
                        <div class="part-h">"The error the student sees "{seen(&v.error)}
                            {(test.students_get.as_deref() == Some("raw")).then(|| view! { <span class="xs c-warn">"the framework’s report, test source included"</span> })}
                        </div>
                        <pre class="code" style="color: var(--fail)">{theirs.clone()}</pre>
                    </div>
                })}
                {raw.map(|r| view! {
                    <div class="part"><div class="part-h">"The raw error "{staff_only()}</div><pre class="code">{r}</pre></div>
                })}
                {(!test.trace.is_empty()).then(|| view! {
                    <details class="part trace">
                        <summary class="part-h">"How the score was calculated "{staff_only()}</summary>
                        <pre class="code">{test.trace.clone()}</pre>
                    </details>
                })}
            </div>
        </details>
    }
    .into_any()
}

/// A test's printed output, its colour codes drawn as colours; Copy copies
/// its text without them.
#[component]
fn Printed(out: String) -> impl IntoView {
    let spans = ansi::spans(&out);
    let text = ansi::plain(&spans);
    view! {
        <div class="codewrap"><pre class="code">{ansi::styled(&spans)}</pre><Copy text=text/></div>
    }
}

#[component]
fn Copy(text: String) -> impl IntoView {
    let copied = RwSignal::new(false);
    let copy = move |_| {
        if let Some(w) = web_sys::window() {
            let _ = w.navigator().clipboard().write_text(&text);
            copied.set(true);
        }
    };
    view! {
        <button class="btn btn-ghost btn-sm copy" type="button" aria-label="Copy printed output" on:click=copy>
            {move || if copied.get() { "Copied" } else { "Copy" }}
        </button>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staff_see_in_words_whether_a_part_reaches_the_student() {
        let part = |value, shown| PartShown {
            value,
            shown,
            why: String::new(),
        };
        assert_eq!(
            seen_words(&part(Visibility::AfterEnd, true)),
            (true, "student sees now")
        );
        assert_eq!(
            seen_words(&part(Visibility::Hidden, false)),
            (false, "staff only")
        );
        assert_eq!(
            seen_words(&part(Visibility::AfterPublish, false)),
            (false, "shown on release")
        );
        assert_eq!(
            seen_words(&part(Visibility::AfterEnd, false)),
            (false, "shown after the deadline")
        );
        assert_eq!(
            name_words(&part(Visibility::Hidden, false)),
            (false, "name hidden")
        );
        assert_eq!(
            name_words(&part(Visibility::AfterPublish, false)),
            (false, "name on release")
        );
        assert_eq!(
            name_words(&part(Visibility::AfterEnd, false)),
            (false, "name after the deadline")
        );
        assert_eq!(
            name_words(&part(Visibility::Visible, true)),
            (true, "name shown")
        );
    }

    fn step(result: Option<StepResult>, points: f64, worth: Option<f64>) -> Step {
        Step {
            id: None,
            result,
            points,
            worth,
            reason: None,
            message: None,
        }
    }

    fn shown(name: &str, steps: Vec<Step>, parts: Vec<ShownItem>) -> ShownItem {
        ShownItem {
            name: name.into(),
            score: 1.0,
            max: 2.0,
            extra_credit: false,
            steps,
            text: String::new(),
            parts,
        }
    }

    #[test]
    fn a_failing_branch_opens_down_to_the_failure() {
        let fail = step(Some(StepResult::Fail), 0.0, Some(1.0));
        let pass = step(Some(StepResult::Pass), 1.0, Some(1.0));
        let leaf = shown("Column 2", vec![pass.clone(), fail], vec![]);
        let tree = shown(
            "A4",
            vec![pass.clone()],
            vec![shown("Column space", vec![], vec![leaf])],
        );
        assert!(has_failure(&tree) && has_failure(&tree.parts[0]));
        assert!(!has_failure(&shown("A2", vec![pass], vec![])));
        assert_eq!(item_points(&tree), "1 / 2");
    }

    #[test]
    fn steps_read_as_checks_and_awards() {
        assert_eq!(
            step_parts(&step(Some(StepResult::Pass), 2.0, Some(2.0))).3,
            "+2"
        );
        assert_eq!(
            step_parts(&step(Some(StepResult::Fail), 0.0, Some(1.0))).3,
            "0 / 1"
        );
        assert_eq!(step_parts(&step(None, 1.0, None)).0, "award");
    }

    #[test]
    fn extra_credit_never_reads_as_a_failure() {
        let test = |extra_credit| ShownTest {
            name: "stretch goal".into(),
            number: None,
            status: Status::Fail,
            score: 0.0,
            max: 0.0,
            extra_credit,
            feedback: None,
            stdout: None,
            error: None,
            error_sanitized: false,
            withheld: None,
        };
        assert_eq!(test_badge(&test(Some(1.0))).text, "Extra credit");
        assert_eq!(test_badge(&test(None)).text, "Fail");
        assert_eq!(extra_points(0.0, 1.0), "+0 of 1");
        assert_eq!(extra_points(1.0, 1.0), "+1 extra");
    }

    #[test]
    fn a_sanitized_error_splits_into_summary_and_chain() {
        let err = "linked_list.py:42: AttributeError: oops\n\ntest.py:70, in test_find\n    items.find(3)\n";
        assert_eq!(
            split_error(err),
            (
                "linked_list.py:42: AttributeError: oops",
                Some("test.py:70, in test_find\n    items.find(3)")
            )
        );
        assert_eq!(split_error("just this\n"), ("just this", None));
    }

    #[test]
    fn a_withheld_label_reads_as_a_sentence_inside_the_test() {
        assert_eq!(
            withheld_sentence("details after the deadline"),
            "Details after the deadline."
        );
        assert_eq!(withheld_sentence("score only"), "Score only.");
    }

    #[test]
    fn the_deadline_is_found_where_a_line_says_it() {
        assert_eq!(
            split_deadline("2 hidden tests · 5 points · results after the deadline"),
            Some(("2 hidden tests · 5 points · results after ", ""))
        );
        assert_eq!(
            split_deadline("Details after the deadline."),
            Some(("Details after ", "."))
        );
        assert_eq!(split_deadline("details when results are released"), None);
    }
}

#[cfg(test)]
#[cfg(target_arch = "wasm32")]
mod browser {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_test::*;

    use super::*;
    use crate::testing::{mount, until};

    wasm_bindgen_test_configure!(run_in_browser);

    fn step(result: Option<StepResult>, points: f64, worth: Option<f64>) -> Step {
        Step {
            id: None,
            result,
            points,
            worth,
            reason: Some("returns the sum".into()),
            message: (result == Some(StepResult::Fail)).then(|| "expected 3, got 4".into()),
        }
    }

    /// `html` in a frame `width` px wide with pedagog.css (its media queries
    /// use the frame's width).
    async fn framed(html: &str, width: u32) -> web_sys::Document {
        let document = web_sys::window()
            .and_then(|w| w.document())
            .expect("a document");
        let frame = document.create_element("iframe").expect("an iframe");
        frame
            .set_attribute(
                "style",
                &format!("width: {width}px; height: 300px; border: 0"),
            )
            .expect("a style");
        frame
            .set_attribute(
                "srcdoc",
                &format!(
                    "<style>body {{ margin: 0 }} {}</style>{html}",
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
                && inner().query_selector(".isteps").ok().flatten().is_some()
        })
        .await;
        inner()
    }

    /// A failed check's `0 / 0.5` stays on one line, and every row's points
    /// and reasons line up, on a desktop and a phone.
    #[wasm_bindgen_test]
    async fn a_checks_points_stay_on_one_line_and_in_line() {
        let steps = vec![
            step(Some(StepResult::Pass), 2.0, Some(2.0)),
            step(Some(StepResult::Fail), 0.0, Some(0.5)),
            step(Some(StepResult::Fail), 0.0, Some(12.5)),
            step(None, 1.0, None),
        ];
        let root = mount(move || steps_view(steps));
        let html = root.inner_html();
        for width in [600, 360] {
            let page = framed(&html, width).await;
            let cells = |sel: &str| -> Vec<web_sys::HtmlElement> {
                let list = page.query_selector_all(sel).expect("a selector");
                (0..list.length())
                    .filter_map(|i| list.item(i))
                    .map(JsCast::unchecked_into)
                    .collect()
            };
            let points = cells(".isteps .sp");
            let said: Vec<String> = points.iter().filter_map(|p| p.text_content()).collect();
            assert_eq!(said, ["+2", "0 / 0.5", "0 / 12.5", "+1"]);
            let line = points[0].offset_height();
            for p in &points {
                let what = p.text_content().unwrap_or_default();
                assert_eq!(p.offset_height(), line, "{what} wraps at {width}px");
                assert!(
                    p.scroll_width() <= p.client_width(),
                    "{what} overflows its column at {width}px"
                );
                assert_eq!(
                    p.offset_width(),
                    points[0].offset_width(),
                    "{what}'s column differs at {width}px"
                );
            }
            let reasons = cells(".isteps li > span:last-child");
            for r in &reasons {
                assert_eq!(r.offset_left(), reasons[0].offset_left(), "reasons line up");
            }
            for m in cells(".isteps .msg") {
                assert_eq!(
                    m.offset_left(),
                    reasons[0].offset_left(),
                    "a message sits under its reason"
                );
            }
        }
    }

    /// A test's printed output shows its colours, never the codes.
    #[wasm_bindgen_test]
    async fn printed_output_shows_colours_without_their_codes() {
        let test = ShownTest {
            name: "test_sum".into(),
            number: None,
            status: Status::Fail,
            score: 0.0,
            max: 1.0,
            extra_credit: None,
            feedback: None,
            stdout: Some("\x1b[32mok\x1b[0m sum(1, 2)\n\x1b[1;31mwrong\x1b[0m\x1b[K\n".into()),
            error: None,
            error_sanitized: false,
            withheld: None,
        };
        let root = mount(move || view! { <Test test=test open=RwSignal::new(true)/> });
        until("the printed output", || {
            root.query_selector(".part pre.code")
                .ok()
                .flatten()
                .is_some()
        })
        .await;
        assert_eq!(
            crate::testing::text(&root, ".part pre.code"),
            "ok sum(1, 2)\nwrong\n"
        );
        let classes: Vec<String> = crate::testing::all(&root, ".part pre.code span")
            .iter()
            .map(|s| s.class_name())
            .collect();
        assert_eq!(classes, ["a-fg2", "a-fg1 a-b"]);
    }
}
