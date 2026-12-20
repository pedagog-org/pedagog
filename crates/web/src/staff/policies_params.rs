//! The Policies tab's runtime params: a workspace platform's settings that
//! take effect when a session starts (file transfer, the terminal, …). Each
//! line shows what the recipe declares (its type, label, group and info), so
//! the tab needn't know what a param means; params sharing a group share a
//! line.

use std::collections::BTreeMap;

use leptos::prelude::*;
use pedagog_core::api::{ParamSetting, PolicyShown};
use pedagog_core::recipe::runtime::RuntimeKind;

use crate::components::icons::Icon;

/// Every runtime param's line has this icon: the tab can't know what one is.
const ICON: &str = "layers";

/// A value as people read it: "On" or "Off", a number, or one of its words.
pub fn said(kind: &RuntimeKind, value: &str) -> String {
    match (kind, value) {
        (RuntimeKind::Bool, "true") => "On".to_owned(),
        (RuntimeKind::Bool, "false") => "Off".to_owned(),
        (_, v) => v.to_owned(),
    }
}

/// A line's name: its group's, else its param's label.
pub fn line_name(line: &[&ParamSetting]) -> String {
    line.first()
        .map(|p| p.group.clone().unwrap_or_else(|| p.label.clone()))
        .unwrap_or_default()
}

/// A line's values in words, each from `value`: "Off" for a param of its
/// own, "Uploads off, Downloads on" for a group's.
pub fn line_said(line: &[&ParamSetting], value: impl Fn(&ParamSetting) -> String) -> String {
    match line {
        [p] if p.group.is_none() => said(&p.kind, &value(p)),
        _ => line
            .iter()
            .map(|p| format!("{} {}", p.label, said(&p.kind, &value(p)).to_lowercase()))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// A student's own params, in words for their line, in the recipe's order.
pub fn own_params(own: &BTreeMap<String, String>, params: &[ParamSetting]) -> Vec<String> {
    params
        .iter()
        .filter_map(|p| own.get(&p.name).map(|v| (p, v)))
        .map(|(p, v)| {
            format!(
                "{}: {}",
                p.label.to_lowercase(),
                said(&p.kind, v).to_lowercase()
            )
        })
        .collect()
}

/// How a pick reads: what's below (`below`), `number`, or the word picked.
pub fn mode(kind: &RuntimeKind, pick: Option<&str>) -> String {
    match (kind, pick) {
        (_, None) => "below".to_owned(),
        (RuntimeKind::Int, Some(_)) => "number".to_owned(),
        (_, Some(v)) => v.to_owned(),
    }
}

/// The pick when someone chooses `chosen`: what's below again (`None`), or a
/// value, a number starting from the one below.
pub fn pick_for(kind: &RuntimeKind, chosen: &str, below: &str) -> Option<String> {
    match (kind, chosen) {
        (_, "below") => None,
        (RuntimeKind::Int, _) => Some(below.to_owned()),
        (_, w) => Some(w.to_owned()),
    }
}

/// A param's choices besides what's below, and how each reads.
fn choices(kind: &RuntimeKind) -> Vec<(String, String)> {
    match kind {
        RuntimeKind::Bool => vec![("true".into(), "On".into()), ("false".into(), "Off".into())],
        RuntimeKind::Int => vec![("number".into(), "A number".into())],
        RuntimeKind::Choice { values } => values.iter().map(|v| (v.clone(), v.clone())).collect(),
    }
}

/// One param of a line, and its pick: what's below (`None`) or a value of its
/// own, as text.
#[derive(Clone)]
pub struct ParamPick {
    pub param: ParamSetting,
    pub pick: RwSignal<Option<String>>,
    /// The value below, as text.
    pub below: String,
    /// The pick it started with.
    pub start: Option<String>,
}

/// The runtime params of `d` by line, each picked first from `start`, with
/// `below` under it.
pub fn picks(
    d: &PolicyShown,
    start: impl Fn(&ParamSetting) -> Option<String>,
    below: impl Fn(&ParamSetting) -> String,
) -> Vec<Vec<ParamPick>> {
    d.param_lines()
        .into_iter()
        .map(|line| {
            line.into_iter()
                .map(|p| {
                    let first = start(p);
                    ParamPick {
                        param: p.clone(),
                        pick: RwSignal::new(first.clone()),
                        below: below(p),
                        start: first,
                    }
                })
                .collect()
        })
        .collect()
}

/// One line of runtime params in a `.lrows` list, like a limit's: its name
/// and values, marked when edited (a dot, and what's below struck through).
/// Clicking it opens each param's choices: what's below, or a value of its
/// own.
#[component]
pub fn ParamRow(
    line: Vec<ParamPick>,
    /// Whose values are below: "The file’s", "The assignment’s".
    whose: &'static str,
    /// The line whose choices are open; one at a time.
    open: RwSignal<Option<String>>,
) -> impl IntoView {
    let key = format!(
        "param:{}",
        line.first().map(|p| p.param.name.as_str()).unwrap_or("")
    );
    let grouped = line.len() > 1 || line.iter().any(|p| p.param.group.is_some());
    let line = StoredValue::new(line);
    let refs = move |f: &dyn Fn(&[&ParamSetting], &[&ParamPick]) -> String| {
        line.with_value(|l| {
            let params: Vec<&ParamSetting> = l.iter().map(|p| &p.param).collect();
            let picks: Vec<&ParamPick> = l.iter().collect();
            f(&params, &picks)
        })
    };
    let name = refs(&|params, _| line_name(params));
    let below_said = move || {
        refs(&|params, picks| {
            line_said(params, |p| {
                picks
                    .iter()
                    .find(|x| x.param.name == p.name)
                    .map(|x| x.below.clone())
                    .unwrap_or_default()
            })
        })
    };
    let now_said = move || {
        refs(&|params, picks| {
            line_said(params, |p| {
                picks
                    .iter()
                    .find(|x| x.param.name == p.name)
                    .map(|x| x.pick.get().unwrap_or_else(|| x.below.clone()))
                    .unwrap_or_default()
            })
        })
    };
    let edited = move || line.with_value(|l| l.iter().any(|p| p.pick.with(Option::is_some)));
    let key = StoredValue::new(key);
    let is_open = move || key.with_value(|k| open.with(|o| o.as_deref() == Some(k.as_str())));
    let toggle = move |_| {
        let k = key.get_value();
        open.update(|o| {
            *o = if o.as_deref() == Some(k.as_str()) {
                None
            } else {
                Some(k)
            }
        });
    };
    let member = move |i: usize| {
        let (param, pick, below) =
            line.with_value(|l| (l[i].param.clone(), l[i].pick, l[i].below.clone()));
        let kind = StoredValue::new(param.kind.clone());
        let below = StoredValue::new(below);
        let now = move || kind.with_value(|k| mode(k, pick.get().as_deref()));
        let choose =
            move |m: &str| pick.set(kind.with_value(|k| below.with_value(|b| pick_for(k, m, b))));
        let label = param.label.clone();
        let number = move || {
            let v = pick.get()?;
            (now() == "number").then(|| {
                view! {
                    <input class="input sel lrow-val" type="number" aria-label=format!("{label}: value") prop:value=v
                        on:input=move |e| pick.set(Some(event_target_value(&e).trim().to_owned()))/>
                }
            })
        };
        let number = StoredValue::new(number);
        let group = format!("param-{}", param.name);
        let radio = move |m: String, text: String| {
            let (m2, group) = (m.clone(), group.clone());
            let numeric = m == "number";
            view! {
                <label class="lrow-pick">
                    <input type="radio" name=group prop:checked=move || now() == m2 on:change=move |_| choose(&m)/>
                    <span>{text}</span>
                    {numeric.then_some(move || number.with_value(|n| n()))}
                </label>
            }
        };
        let below_text = kind.with_value(|k| {
            below.with_value(|b| format!("{whose} ({})", said(k, b).to_lowercase()))
        });
        view! {
            {grouped.then(|| view! { <span class="lrow-sub">{param.label.clone()}</span> })}
            {param.info.clone().map(|i| view! { <span class="xs faint">{i}</span> })}
            {radio("below".to_owned(), below_text)}
            {kind.with_value(choices).into_iter().map(|(m, s)| radio(m, s)).collect_view()}
        }
    };
    let count = line.with_value(Vec::len);
    let label = name.clone();
    view! {
        <button type="button" class="lrow" aria-expanded=move || is_open().to_string() on:click=toggle>
            <span class="lrow-ic"><Icon name=ICON/></span>
            <span class="lrow-name">
                {move || edited().then(|| view! { <span class="edit-dot" aria-hidden="true"></span> })}
                {name}
                {move || edited().then(|| view! { <span class="sr-only">" (edited)"</span> })}
            </span>
            <span class="lrow-now">
                <span>{now_said}</span>
                {move || edited().then(|| view! { <span class="lrow-was">"· "<s>{below_said()}</s></span> })}
                <span class="lrow-chev" aria-hidden="true">{move || if is_open() { "▾" } else { "›" }}</span>
            </span>
        </button>
        {move || is_open().then(|| view! {
            <div class="lrow-edit" role="group" aria-label=label.clone()>
                {(0..count).map(member).collect_view()}
            </div>
        })}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn param(name: &str, label: &str, group: Option<&str>, kind: RuntimeKind) -> ParamSetting {
        ParamSetting {
            name: name.into(),
            label: label.into(),
            group: group.map(Into::into),
            info: None,
            kind,
            value: "false".into(),
            from: "default".into(),
            file: "false".into(),
        }
    }

    #[test]
    fn values_read_by_their_kind() {
        assert_eq!(said(&RuntimeKind::Bool, "true"), "On");
        assert_eq!(said(&RuntimeKind::Bool, "false"), "Off");
        assert_eq!(said(&RuntimeKind::Int, "4"), "4");
        let theme = RuntimeKind::Choice {
            values: vec!["light".into(), "dark".into()],
        };
        assert_eq!(said(&theme, "dark"), "dark");
    }

    #[test]
    fn a_line_reads_as_its_param_or_its_groups() {
        let up = param(
            "file_uploads",
            "Uploads",
            Some("File transfer"),
            RuntimeKind::Bool,
        );
        let down = param(
            "file_downloads",
            "Downloads",
            Some("File transfer"),
            RuntimeKind::Bool,
        );
        let term = param("terminal", "Terminal", None, RuntimeKind::Bool);
        let on = |p: &ParamSetting| {
            if p.name == "file_downloads" {
                "true"
            } else {
                "false"
            }
            .to_owned()
        };
        assert_eq!(line_name(&[&up, &down]), "File transfer");
        assert_eq!(line_said(&[&up, &down], on), "Uploads off, Downloads on");
        assert_eq!(line_name(&[&term]), "Terminal");
        assert_eq!(line_said(&[&term], |_| "true".into()), "On");
    }

    #[test]
    fn own_params_read_in_the_recipes_order() {
        let params = [
            param(
                "file_uploads",
                "Uploads",
                Some("File transfer"),
                RuntimeKind::Bool,
            ),
            param("terminal", "Terminal", None, RuntimeKind::Bool),
        ];
        let own = BTreeMap::from([
            ("terminal".to_owned(), "false".to_owned()),
            ("file_uploads".to_owned(), "true".to_owned()),
            ("gone".to_owned(), "true".to_owned()),
        ]);
        assert_eq!(own_params(&own, &params), ["uploads: on", "terminal: off"]);
    }

    #[test]
    fn picks_read_as_their_mode_and_start_from_whats_below() {
        let int = RuntimeKind::Int;
        assert_eq!(mode(&int, None), "below");
        assert_eq!(mode(&int, Some("3")), "number");
        assert_eq!(mode(&RuntimeKind::Bool, Some("false")), "false");
        assert_eq!(pick_for(&int, "number", "2").as_deref(), Some("2"));
        assert_eq!(
            pick_for(&RuntimeKind::Bool, "true", "false").as_deref(),
            Some("true")
        );
        assert_eq!(pick_for(&RuntimeKind::Bool, "below", "false"), None);
    }
}
