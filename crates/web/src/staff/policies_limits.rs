//! The Policies tab's limits: attempts and counting for every assignment, and
//! a workspace assignment's workspace group. How each reads, and the rows
//! that change them (a choice of what's below, or a value of its own).

use std::collections::BTreeMap;

use leptos::prelude::*;
use pedagog_core::recipe::limits::{Length, Size};
use pedagog_core::recipe::policy::{KEYS, spoken};
use pedagog_core::snapshot::spoken_size;

use crate::components::icons::Icon;

/// A limit's name on the tab.
pub fn label(key: &str) -> &'static str {
    match key {
        "attempts" => "Attempts",
        "which_attempt_counts" => "Which attempt counts",
        "time_limit" => "Time limit",
        "pausable" => "Pausing",
        "new_attempt" => "A new attempt starts from",
        "submissions_per_attempt" => "Submissions per attempt",
        "which_submission_counts" => "Which submission counts",
        "warnings" => "Warnings before the end",
        "view_files" => "Students see their earlier files",
        "snapshot_limit" => "Largest workspace copy",
        "terminal_output_limit" => "Terminal output kept",
        _ => "",
    }
}

/// The values a limit takes from a fixed set, and how each reads.
fn words(key: &str) -> &'static [(&'static str, &'static str)] {
    match key {
        "which_attempt_counts" | "which_submission_counts" => {
            &[("latest", "The latest"), ("highest", "The highest-scoring")]
        }
        "pausable" => &[("true", "Allowed"), ("false", "Not allowed")],
        "new_attempt" => &[
            ("fresh", "The starter files"),
            ("continue", "The last attempt’s files"),
        ],
        "view_files" => &[
            ("visible", "Always"),
            ("after_attempt", "After each attempt"),
            ("after_end", "After the assignment ends"),
            ("after_publish", "Once results are released"),
            ("hidden", "Never"),
        ],
        _ => &[],
    }
}

/// A length as people read it: "1 hour 30 minutes".
fn length(v: &str) -> String {
    v.parse::<Length>()
        .map_or_else(|_| v.to_owned(), |l| spoken(l.duration()))
}

/// A size as people read it: "200 MB".
fn size(v: &str) -> String {
    v.parse::<Size>()
        .map_or_else(|_| v.to_owned(), |s| spoken_size(s.get()))
}

/// A limit's value as people read it.
pub fn said(key: &str, value: &str) -> String {
    match (key, value) {
        ("attempts" | "submissions_per_attempt", "unlimited") => "Unlimited".to_owned(),
        ("time_limit", "none") => "No time limit".to_owned(),
        ("time_limit", v) if v.ends_with('x') => {
            format!("{}× the assignment’s", v.trim_end_matches('x'))
        }
        ("time_limit", v) => length(v),
        ("snapshot_limit" | "terminal_output_limit", v) => size(v),
        ("warnings", "none") => "None".to_owned(),
        ("warnings", v) => {
            let each: Vec<String> = v.split(',').map(length).collect();
            each.join(", ")
        }
        (k, v) => words(k)
            .iter()
            .find(|(w, _)| *w == v)
            .map_or_else(|| v.to_owned(), |(_, s)| (*s).to_owned()),
    }
}

/// A student's own limits, in words for their line.
pub fn own_limits(limits: &BTreeMap<String, String>) -> Vec<String> {
    KEYS.iter()
        .filter_map(|&k| limits.get(k).map(|v| (k, v.as_str())))
        .map(|(k, v)| match (k, v) {
            ("attempts", "unlimited") => "unlimited attempts".to_owned(),
            ("attempts", "1") => "1 attempt".to_owned(),
            ("attempts", n) => format!("{n} attempts"),
            ("time_limit", v) if v.ends_with('x') => {
                format!("{}× the time", v.trim_end_matches('x'))
            }
            ("time_limit", "none") => "no time limit".to_owned(),
            ("time_limit", v) => format!("a time limit of {}", length(v)),
            (k, v) => format!("{}: {}", label(k).to_lowercase(), said(k, v).to_lowercase()),
        })
        .collect()
}

/// How a row's pick reads: what's below (`below`), or the kind of value.
pub fn mode(key: &str, pick: Option<&str>) -> &'static str {
    let Some(v) = pick else { return "below" };
    match key {
        "attempts" | "submissions_per_attempt" if v == "unlimited" => "unlimited",
        "attempts" | "submissions_per_attempt" => "number",
        "time_limit" if v == "none" => "none",
        "time_limit" if v.ends_with('x') => "times",
        "time_limit" => "length",
        "warnings" if v == "none" => "none",
        "warnings" => "set",
        "snapshot_limit" | "terminal_output_limit" => "size",
        k => words(k)
            .iter()
            .find(|(w, _)| *w == v)
            .map_or("below", |(w, _)| w),
    }
}

/// The pick when someone chooses `chosen`: what's below again (`None`), or
/// a value of that kind, starting from the one below where it fits.
pub fn pick_for(key: &str, chosen: &str, below: &str) -> Option<String> {
    let numeric = below.parse::<u32>().is_ok();
    Some(match (key, chosen) {
        (_, "below") => return None,
        ("attempts" | "submissions_per_attempt", "number") => {
            if numeric {
                below.to_owned()
            } else {
                "1".to_owned()
            }
        }
        ("time_limit", "length") if below != "none" && !below.ends_with('x') => below.to_owned(),
        ("time_limit", "length") => "60m".to_owned(),
        ("time_limit", "times") => "1.5x".to_owned(),
        ("warnings", "set") if below != "none" => below.to_owned(),
        ("warnings", "set") => "15m,5m,1m".to_owned(),
        ("snapshot_limit" | "terminal_output_limit", "size") => below.to_owned(),
        (_, w) => w.to_owned(),
    })
}

/// A limit's icon.
pub fn icon(key: &str) -> &'static str {
    match key {
        "attempts" => "refresh",
        "which_attempt_counts" | "which_submission_counts" => "star",
        "time_limit" => "clock",
        "pausable" => "pause",
        "new_attempt" => "files",
        "submissions_per_attempt" => "upload",
        "warnings" => "bell",
        "view_files" => "eye",
        "snapshot_limit" => "gauge",
        "terminal_output_limit" => "terminal",
        _ => "",
    }
}

/// A limit's choices besides what's below, and how each reads.
fn choices(key: &str, times: bool) -> Vec<(&'static str, String)> {
    match key {
        "attempts" | "submissions_per_attempt" => vec![
            ("unlimited", "Unlimited".into()),
            ("number", "A number".into()),
        ],
        "time_limit" => {
            let mut c = vec![("length", "A length".to_owned())];
            if times {
                c.push(("times", "A multiple".to_owned()));
            }
            c.push(("none", "No time limit".to_owned()));
            c
        }
        "warnings" => vec![("set", "At".into()), ("none", "None".into())],
        "snapshot_limit" | "terminal_output_limit" => vec![("size", "A size".into())],
        k => words(k).iter().map(|&(w, s)| (w, s.to_owned())).collect(),
    }
}

/// One limit's line in a `.lrows` list: its icon, name and value, marked
/// when edited (a dot, and what's below struck through). Clicking it opens
/// its choices: what's below, or a value of its own, even one equal to
/// what's below (it stays if that changes). `times` offers a multiple of the
/// time limit below (a student's own).
#[component]
pub fn LimitRow(
    key: &'static str,
    pick: RwSignal<Option<String>>,
    /// The value below, as text.
    below: String,
    /// Whose value is below: "The file’s", "The assignment’s".
    whose: &'static str,
    /// The line whose choices are open; one at a time.
    open: RwSignal<Option<String>>,
    #[prop(optional)] times: bool,
) -> impl IntoView {
    let below = StoredValue::new(below);
    let below_said = move || below.with_value(|b| said(key, b));
    let now = move || mode(key, pick.get().as_deref());
    let choose = move |m: &str| pick.set(below.with_value(|b| pick_for(key, m, b)));
    let edited = move || pick.with(Option::is_some);
    let is_open = move || open.with(|o| o.as_deref() == Some(key));
    let input = move || {
        let v = pick.get()?;
        let (kind, shown, hint) = match now() {
            "number" => ("number", v, ""),
            "length" => ("text", v, "e.g. 90m or 1h30m"),
            "times" => (
                "text",
                v.trim_end_matches('x').to_owned(),
                "× the assignment’s, e.g. 1.5",
            ),
            "set" => ("text", v, "before the end, e.g. 15m,5m,1m"),
            "size" => ("text", v, "e.g. 200MB or 1GB"),
            _ => return None,
        };
        let multiple = now() == "times";
        Some(view! {
            <input class="input sel lrow-val" type=kind min="1" aria-label=format!("{}: value", label(key)) prop:value=shown
                on:input=move |e| {
                    let t = event_target_value(&e);
                    pick.set(Some(if multiple { format!("{}x", t.trim()) } else { t.trim().to_owned() }));
                }/>
            <span class="xs faint">{hint}</span>
        })
    };
    let radio = move |m: &'static str, text: String| {
        view! {
            <label class="lrow-pick">
                <input type="radio" name=format!("limit-{key}") prop:checked=move || now() == m on:change=move |_| choose(m)/>
                <span>{text}</span>
                {move || (now() == m).then(input)}
            </label>
        }
    };
    let picks = StoredValue::new(choices(key, times));
    view! {
        <button type="button" class="lrow" aria-expanded=move || is_open().to_string()
            on:click=move |_| open.update(|o| *o = if o.as_deref() == Some(key) { None } else { Some(key.to_owned()) })>
            <span class="lrow-ic"><Icon name=icon(key)/></span>
            <span class="lrow-name">
                {move || edited().then(|| view! { <span class="edit-dot" aria-hidden="true"></span> })}
                {label(key)}
                {move || edited().then(|| view! { <span class="sr-only">" (edited)"</span> })}
            </span>
            <span class="lrow-now">
                <span>{move || pick.get().map_or_else(below_said, |v| said(key, &v))}</span>
                {move || edited().then(|| view! { <span class="lrow-was">"· "<s>{below_said()}</s></span> })}
                <span class="lrow-chev" aria-hidden="true">{move || if is_open() { "▾" } else { "›" }}</span>
            </span>
        </button>
        {move || is_open().then(|| view! {
            <div class="lrow-edit" role="radiogroup" aria-label=label(key)>
                {radio("below", format!("{whose} ({})", below_said().to_lowercase()))}
                {picks.with_value(|ps| ps.iter().map(|(m, s)| radio(m, s.clone())).collect_view())}
            </div>
        })}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_read_in_words() {
        assert_eq!(said("attempts", "unlimited"), "Unlimited");
        assert_eq!(said("attempts", "2"), "2");
        assert_eq!(said("time_limit", "90m"), "1 hour 30 minutes");
        assert_eq!(said("time_limit", "none"), "No time limit");
        assert_eq!(said("time_limit", "1.5x"), "1.5× the assignment’s");
        assert_eq!(
            said("warnings", "15m,5m,1m"),
            "15 minutes, 5 minutes, 1 minute"
        );
        assert_eq!(
            said("which_attempt_counts", "highest"),
            "The highest-scoring"
        );
        assert_eq!(said("view_files", "after_end"), "After the assignment ends");
        assert_eq!(said("pausable", "false"), "Not allowed");
        assert_eq!(said("snapshot_limit", "200MB"), "200 MB");
        assert_eq!(said("snapshot_limit", "1500MB"), "1.5 GB");
        assert_eq!(said("terminal_output_limit", "10MB"), "10 MB");
        assert_eq!(label("terminal_output_limit"), "Terminal output kept");
        assert_eq!(mode("terminal_output_limit", Some("20MB")), "size");
    }

    #[test]
    fn own_limits_read_in_a_line() {
        let own: BTreeMap<String, String> = [
            ("time_limit", "1.5x"),
            ("attempts", "3"),
            ("pausable", "true"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        assert_eq!(
            own_limits(&own),
            ["3 attempts", "1.5× the time", "pausing: allowed"],
            "in the keys' order"
        );
        let fixed = BTreeMap::from([("time_limit".to_owned(), "2h".to_owned())]);
        assert_eq!(own_limits(&fixed), ["a time limit of 2 hours"]);
    }

    #[test]
    fn a_pick_reads_as_its_mode() {
        assert_eq!(mode("attempts", None), "below");
        assert_eq!(mode("attempts", Some("unlimited")), "unlimited");
        assert_eq!(mode("attempts", Some("3")), "number");
        assert_eq!(mode("time_limit", Some("1.5x")), "times");
        assert_eq!(mode("time_limit", Some("90m")), "length");
        assert_eq!(mode("time_limit", Some("none")), "none");
        assert_eq!(mode("warnings", Some("5m")), "set");
        assert_eq!(mode("which_attempt_counts", Some("highest")), "highest");
        assert_eq!(mode("snapshot_limit", Some("1GB")), "size");
    }

    #[test]
    fn a_new_choice_starts_from_whats_below() {
        assert_eq!(pick_for("attempts", "below", "2"), None);
        assert_eq!(pick_for("attempts", "number", "2").as_deref(), Some("2"));
        assert_eq!(
            pick_for("attempts", "number", "unlimited").as_deref(),
            Some("1")
        );
        assert_eq!(
            pick_for("time_limit", "length", "75m").as_deref(),
            Some("75m")
        );
        assert_eq!(
            pick_for("time_limit", "length", "none").as_deref(),
            Some("60m")
        );
        assert_eq!(
            pick_for("time_limit", "times", "75m").as_deref(),
            Some("1.5x")
        );
        assert_eq!(
            pick_for("time_limit", "none", "75m").as_deref(),
            Some("none")
        );
        assert_eq!(
            pick_for("warnings", "set", "none").as_deref(),
            Some("15m,5m,1m")
        );
        assert_eq!(
            pick_for("snapshot_limit", "size", "200MB").as_deref(),
            Some("200MB")
        );
        assert_eq!(
            pick_for("which_attempt_counts", "highest", "latest").as_deref(),
            Some("highest")
        );
    }
}
