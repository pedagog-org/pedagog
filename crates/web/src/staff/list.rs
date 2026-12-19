//! A course's assignments for staff: each one's window, due and late-until
//! dates, current and latest build, and how many students have submitted;
//! sorted by any column (by due date at first).

use std::cmp::Ordering;

use leptos::prelude::*;
use leptos_router::components::A;
use pedagog_core::api::{StaffAssignment, Window};

use crate::cache::{Kind, use_cached};
use crate::components::icons::Icon;
use crate::components::{Badge, Failed, Loading, moments};
use crate::describe::window_badge;

use super::describe::{build_badge, validation_badge};

/// The columns the table sorts by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Col {
    Name,
    Window,
    Due,
    LateDue,
    Current,
    Latest,
    Submitted,
}

/// What each column sorts on, worked out once per row.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Keys {
    pub name: String,
    pub window: u8,
    pub due: Option<f64>,
    pub late_due: Option<f64>,
    pub current: Option<i64>,
    pub latest: Option<i64>,
    pub submitted: i64,
}

fn window_rank(w: Window) -> u8 {
    match w {
        Window::Open => 0,
        Window::OpenLate => 1,
        Window::Upcoming => 2,
        Window::Closed => 3,
        Window::NoDates => 4,
    }
}

/// The rows' order for `col` (`reverse` flips it); rows without a value stay
/// last either way, and ties go by name.
pub fn order(keys: &[Keys], col: Col, reverse: bool) -> Vec<usize> {
    fn opt<T: PartialOrd>(a: &Option<T>, b: &Option<T>, reverse: bool) -> Ordering {
        match (a, b) {
            (Some(x), Some(y)) => {
                let o = x.partial_cmp(y).unwrap_or(Ordering::Equal);
                if reverse { o.reverse() } else { o }
            }
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        }
    }
    let flip = |o: Ordering| if reverse { o.reverse() } else { o };
    let mut idx: Vec<usize> = (0..keys.len()).collect();
    idx.sort_by(|&i, &j| {
        let (a, b) = (&keys[i], &keys[j]);
        let o = match col {
            Col::Name => flip(a.name.cmp(&b.name)),
            Col::Window => flip(a.window.cmp(&b.window)),
            Col::Due => opt(&a.due, &b.due, reverse),
            Col::LateDue => opt(&a.late_due, &b.late_due, reverse),
            Col::Current => opt(&a.current, &b.current, reverse),
            Col::Latest => opt(&a.latest, &b.latest, reverse),
            // Most submitted first.
            Col::Submitted => flip(b.submitted.cmp(&a.submitted)),
        };
        o.then_with(|| a.name.cmp(&b.name))
    });
    idx
}

fn keys_of(a: &StaffAssignment) -> Keys {
    let m = moments(&a.dates);
    Keys {
        name: a.name.to_lowercase(),
        window: window_rank(a.window),
        due: m.due.as_ref().map(|d| d.ms),
        late_due: m
            .late_due
            .as_ref()
            .map(|d| d.ms)
            .or(m.late_always.then_some(f64::INFINITY)),
        current: a.current_build,
        latest: a.latest_build.as_ref().map(|b| b.id),
        submitted: a.counts.submitted,
    }
}

#[component]
pub fn StaffList(course: Signal<String>) -> impl IntoView {
    let assignments = use_cached(
        move || format!("/courses/{}/assignments", course.get()),
        Kind::Revalidate,
        |path| async move { crate::api::get::<Vec<StaffAssignment>>(&path).await },
    );
    let sort = RwSignal::new((Col::Due, false));
    let head = move |col: Col, label: &'static str, num: bool| {
        let on = move || sort.with(|s| s.0 == col);
        view! {
            <th class:num=num aria-sort=move || match sort.get() {
                (c, false) if c == col => "ascending",
                (c, true) if c == col => "descending",
                _ => "none",
            }>
                <button type="button" class="th-sort" class:on=on
                    on:click=move |_| sort.update(|s| *s = if s.0 == col { (col, !s.1) } else { (col, false) })>
                    {label}
                    {move || on().then(|| if sort.with(|s| s.1) { view! { <Icon name="up" small=true/> } } else { view! { <Icon name="down" small=true/> } })}
                </button>
            </th>
        }
    };
    view! {
        {move || match assignments.get() {
            None => view! { <Loading/> }.into_any(),
            Some(Err(p)) => view! { <Failed problem=p/> }.into_any(),
            Some(Ok(list)) if list.is_empty() => view! {
                <div class="card"><div class="empty"><span class="h2">"No assignments yet"</span><span class="small">"Upload one to build it and check its reference solution."</span></div></div>
            }
            .into_any(),
            Some(Ok(list)) => {
                let keys: Vec<Keys> = list.iter().map(keys_of).collect();
                view! {
                    <div class="table-wrap">
                        <table class="dt alist">
                            <thead><tr>
                                {head(Col::Name, "Assignment", false)}
                                {head(Col::Window, "Window", false)}
                                {head(Col::Due, "Due", false)}
                                {head(Col::LateDue, "Late until", false)}
                                {head(Col::Current, "Current build", false)}
                                {head(Col::Latest, "Latest build", false)}
                                {head(Col::Submitted, "Submitted", true)}
                            </tr></thead>
                            <tbody>
                                {move || {
                                    let (col, rev) = sort.get();
                                    order(&keys, col, rev)
                                        .into_iter()
                                        .map(|i| view! { <Row course=course.get_untracked() a=list[i].clone()/> })
                                        .collect_view()
                                }}
                            </tbody>
                        </table>
                    </div>
                }
                .into_any()
            }
        }}
    }
}

#[component]
fn Row(course: String, a: StaffAssignment) -> impl IntoView {
    let m = moments(&a.dates);
    let window = window_badge(a.window, &m);
    let latest = a.latest_build.clone().filter(|b| !b.current);
    let submitted = format!("{} / {}", a.counts.submitted, a.counts.students);
    let date = |d: Option<crate::time::Moment>| match d {
        Some(d) => view! { <span title=d.zone.clone()>{d.text}</span> }.into_any(),
        None => view! { <span class="faint">"—"</span> }.into_any(),
    };
    view! {
        <tr>
            <td>
                <A href=format!("/courses/{course}/assignments/{}", a.slug) attr:class="rowlink strong">{a.name}</A>
                <div class="mono xs faint">{a.slug.clone()}</div>
            </td>
            <td><Badge words=window/></td>
            <td class="nowrap small">{date(m.due.clone())}</td>
            <td class="nowrap small">{if m.late_always { view! { <span>"always"</span> }.into_any() } else { date(m.late_due.clone()) }}</td>
            <td class="nowrap">{match a.current_build {
                Some(id) => view! { <span class="badge b-accent"><span class="gl" aria-hidden="true">"★"</span>{format!("build {id}")}</span> }.into_any(),
                None => view! { <span class="faint">"none yet"</span> }.into_any(),
            }}</td>
            <td class="nowrap">{latest.map(|b| view! {
                <span class="row g-2">
                    <span class="mono small">{format!("build {}", b.id)}</span>
                    <Badge words=build_badge(&b.build_status)/>
                    {validation_badge(&b).map(|v| view! { <Badge words=v/> })}
                </span>
            })}</td>
            <td class="num">{submitted}{(a.counts.not_graded > 0).then(|| view! {
                <div class="xs" style="color: var(--fail)">{format!("{} couldn’t be graded", a.counts.not_graded)}</div>
            })}</td>
        </tr>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(name: &str, due: Option<f64>, submitted: i64) -> Keys {
        Keys {
            name: name.into(),
            due,
            submitted,
            ..Default::default()
        }
    }

    #[test]
    fn assignments_sort_by_due_with_no_deadline_last_either_way() {
        let keys = [
            k("c", None, 5),
            k("b", Some(200.0), 9),
            k("a", Some(100.0), 1),
        ];
        assert_eq!(order(&keys, Col::Due, false), [2, 1, 0]);
        assert_eq!(
            order(&keys, Col::Due, true),
            [1, 2, 0],
            "no deadline stays last"
        );
        assert_eq!(order(&keys, Col::Name, false), [2, 1, 0]);
        assert_eq!(order(&keys, Col::Name, true), [0, 1, 2]);
        assert_eq!(order(&keys, Col::Submitted, false), [1, 0, 2], "most first");
    }
}
