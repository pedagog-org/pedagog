//! Live “won’t fit” warnings in the Policies tab’s popups: a workspace
//! assignment’s time limit against someone’s window, with the popup’s unsaved
//! values layered as the server layers them (core’s `Clock::layered`).

use leptos::prelude::*;
use pedagog_core::api::{DateField, DatesView, PolicyShown, StudentPolicyView};
use pedagog_core::clock::{Clock, Misfit};
use pedagog_core::recipe::policy::{
    AssignmentPolicy, DateEdits, Dates, Deadline, Instant, Late, LateEdit, Open, PolicyEdits,
    WorkspacePolicy, spoken,
};

/// An assignment's policy below a student's own: the file's dates and time
/// limit, and the course's edits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layers {
    pub file: AssignmentPolicy,
    pub course: PolicyEdits,
}

impl Layers {
    /// A workspace assignment's layers, from what its tab shows; `None` for
    /// any other assignment (there are no time limits), or values that
    /// don't read.
    pub fn of(d: &PolicyShown) -> Option<Layers> {
        if !d.workspace {
            return None;
        }
        let time_limit = match d.limit("time_limit").map(|s| s.file.as_str()) {
            None | Some("none") => None,
            Some(v) => Some(v.parse().ok()?),
        };
        let file = AssignmentPolicy {
            dates: file_dates(&d.file)?,
            workspace: Some(WorkspacePolicy {
                time_limit,
                ..WorkspacePolicy::default()
            }),
            ..AssignmentPolicy::default()
        };
        let course_value = |f: &Option<DateField>| {
            f.as_ref()
                .filter(|f| f.from == "course")
                .map(|f| f.value.clone())
        };
        let course = edits(
            [
                course_value(&d.open),
                course_value(&d.due),
                course_value(&d.late_due),
            ],
            d.limits
                .iter()
                .filter(|s| s.from == "course")
                .map(|s| (s.key.as_str(), s.value.as_str())),
        )?;
        Some(Layers { file, course })
    }

    /// With the course's dates as `dates`.
    pub fn with_dates(&self, dates: DateEdits) -> Layers {
        let mut l = self.clone();
        l.course.dates = dates;
        l
    }

    /// With the course's limits as picked: a value, or `None` for the file's.
    pub fn with_limits<'a>(
        &self,
        picks: impl IntoIterator<Item = (&'a str, Option<String>)>,
    ) -> Option<Layers> {
        let mut l = self.clone();
        for (k, v) in picks {
            match v {
                Some(v) => l.course.set_key(k, &v).ok()?,
                None => {
                    l.course.clear_key(k);
                }
            }
        }
        Some(l)
    }

    /// Whether the time limit of someone with `own` (a student's own
    /// policy), or without, won't fit their window.
    pub fn misfit(&self, own: Option<&PolicyEdits>) -> Option<Misfit> {
        Clock::layered(&self.file, &self.course, own).misfit()
    }
}

fn file_dates(f: &DatesView) -> Option<Dates> {
    Some(Dates {
        open: f.open.clone().map(Open::try_from).transpose().ok()?,
        due: f.due.clone().map(Instant::try_from).transpose().ok()?,
        late_due: f.late_due.clone().map(Late::try_from).transpose().ok()?,
    })
}

/// Edits from dates as text (`[open, due, late_due]`: a time, `always` or
/// `none`) and limits by key; `None` if any doesn't read.
pub fn edits<'a>(
    dates: [Option<String>; 3],
    limits: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<PolicyEdits> {
    let [open, due, late_due] = dates;
    let mut e = PolicyEdits {
        dates: DateEdits {
            open: open.map(Open::try_from).transpose().ok()?,
            due: due.map(Deadline::try_from).transpose().ok()?,
            late_due: late_due.map(LateEdit::try_from).transpose().ok()?,
        },
        ..PolicyEdits::default()
    };
    for (k, v) in limits {
        e.set_key(k, v).ok()?;
    }
    Some(e)
}

/// The students with their own policy: who each is (name, else email) and
/// their edits. Any that don't read are left out.
pub fn extensions(list: &[StudentPolicyView]) -> Vec<(String, PolicyEdits)> {
    list.iter()
        .filter_map(|v| {
            let own = edits(
                [v.open.clone(), v.due.clone(), v.late_due.clone()],
                v.limits.iter().map(|(k, v)| (k.as_str(), v.as_str())),
            )?;
            let who = if v.name.trim().is_empty() {
                v.email.clone()
            } else {
                v.name.clone()
            };
            Some((who, own))
        })
        .collect()
}

/// One student's misfit, as their popup says it.
pub fn own_warning(m: Misfit) -> String {
    format!(
        "A time limit of {} won’t fit in their window of {}.",
        spoken(m.limit),
        spoken(m.window)
    )
}

/// Who won't fit with an assignment-wide change: those without an
/// extension, then each extension.
pub fn wide_warnings(l: &Layers, own: &[(String, PolicyEdits)]) -> Vec<String> {
    let rest = l.misfit(None).map(|m| {
        format!(
            "students without an extension: {} won’t fit in their window of {}",
            spoken(m.limit),
            spoken(m.window)
        )
    });
    let each = own.iter().filter_map(|(who, o)| {
        l.misfit(Some(o)).map(|m| {
            format!(
                "{who} (extension): {} won’t fit in {}",
                spoken(m.limit),
                spoken(m.window)
            )
        })
    });
    rest.into_iter().chain(each).collect()
}

/// A student popup's warning, above its footer, while there is one.
pub fn own_note(line: impl Fn() -> Option<String> + Send + Sync + 'static) -> impl IntoView {
    move || {
        line().map(|l| {
            view! {
                <div class="alert alert-warn" role="status">
                    <span class="ic" aria-hidden="true">"!"</span>
                    <div class="body"><span>{l}</span></div>
                </div>
            }
        })
    }
}

/// An assignment-wide popup's warning, above its footer, while anyone
/// won't fit.
pub fn wide_note(lines: impl Fn() -> Vec<String> + Send + Sync + 'static) -> impl IntoView {
    move || {
        let lines = lines();
        (!lines.is_empty()).then(|| {
            view! {
                <div class="alert alert-warn" role="status">
                    <span class="ic" aria-hidden="true">"!"</span>
                    <div class="body">
                        <span class="strong">"With these changes:"</span>
                        <ul class="small" style="padding-left: 18px">
                            {lines.into_iter().map(|l| view! { <li>{l}</li> }).collect_view()}
                        </ul>
                    </div>
                </div>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use pedagog_core::api::Setting;

    use super::*;

    fn field(value: &str, from: &str) -> Option<DateField> {
        Some(DateField {
            value: value.into(),
            from: from.into(),
        })
    }

    fn limit(value: &str, from: &str, file: &str) -> Setting {
        Setting {
            key: "time_limit".into(),
            value: value.into(),
            from: from.into(),
            file: file.into(),
        }
    }

    /// An exam open 9:00–11:00 (the file's), timed at an hour.
    fn exam() -> PolicyShown {
        PolicyShown {
            open: field("2026-12-01T09:00:00Z", "file"),
            due: field("2026-12-01T11:00:00Z", "file"),
            file: DatesView {
                open: Some("2026-12-01T09:00:00Z".into()),
                due: Some("2026-12-01T11:00:00Z".into()),
                late_due: None,
            },
            limits: vec![limit("60m", "file", "60m")],
            workspace: true,
            ..PolicyShown::default()
        }
    }

    fn own(
        name: &str,
        email: &str,
        due: Option<&str>,
        time_limit: Option<&str>,
    ) -> StudentPolicyView {
        StudentPolicyView {
            name: name.into(),
            email: email.into(),
            due: due.map(Into::into),
            limits: time_limit
                .map(|t| [("time_limit".to_owned(), t.to_owned())].into())
                .unwrap_or_default(),
            ..StudentPolicyView::default()
        }
    }

    #[test]
    fn only_a_workspace_assignment_has_layers() {
        assert!(Layers::of(&exam()).is_some());
        let upload = PolicyShown {
            workspace: false,
            ..exam()
        };
        assert_eq!(Layers::of(&upload), None);
    }

    #[test]
    fn the_layers_are_the_files_under_the_courses_edits() {
        let edited = PolicyShown {
            due: field("2026-12-01T09:30:00Z", "course"),
            limits: vec![limit("2h", "course", "60m")],
            ..exam()
        };
        let l = Layers::of(&edited).unwrap();
        assert_eq!(l.file.key("time_limit").as_deref(), Some("60m"));
        assert_eq!(l.course.key("time_limit").as_deref(), Some("2h"));
        assert!(l.course.dates.due.is_some() && l.course.dates.open.is_none());
        assert_eq!(
            l.misfit(None).map(own_warning).as_deref(),
            Some("A time limit of 2 hours won’t fit in their window of 30 minutes.")
        );
    }

    #[test]
    fn a_students_own_policy_layers_over_the_assignments() {
        let l = Layers::of(&exam()).unwrap();
        let mine = |due: Option<&str>, t: &[(&str, &str)]| {
            l.misfit(Some(
                &edits([None, due.map(Into::into), None], t.iter().copied()).unwrap(),
            ))
        };
        assert_eq!(mine(None, &[]), None, "an hour fits two");
        assert_eq!(
            mine(Some("2026-12-01T09:01:00Z"), &[])
                .map(own_warning)
                .as_deref(),
            Some("A time limit of 1 hour won’t fit in their window of 1 minute.")
        );
        assert_eq!(
            mine(None, &[("time_limit", "2.5x")])
                .map(own_warning)
                .as_deref(),
            Some("A time limit of 2 hours 30 minutes won’t fit in their window of 2 hours."),
            "a multiple of the assignment's"
        );
        assert_eq!(mine(None, &[("time_limit", "none")]), None, "untimed");
        assert!(
            edits([None, Some("soon".into()), None], []).is_none(),
            "a date that doesn't read"
        );
        assert!(edits([None, None, None], [("time_limit", "ax")]).is_none());
    }

    #[test]
    fn an_assignment_wide_change_names_who_wont_fit() {
        let l = Layers::of(&exam()).unwrap();
        let list = [
            own("", "e2e-burst1@x.edu", Some("2026-12-01T09:01:00Z"), None),
            own(
                "Linh",
                "l@x.edu",
                Some("2026-12-01T12:00:00Z"),
                Some("1.5x"),
            ),
        ];
        let ext = extensions(&list);
        assert_eq!(ext[0].0, "e2e-burst1@x.edu", "no name: their email");
        assert_eq!(ext[1].0, "Linh");
        assert_eq!(
            wide_warnings(&l, &ext),
            ["e2e-burst1@x.edu (extension): 1 hour won’t fit in 1 minute"]
        );
        let longer = l
            .with_limits([("time_limit", Some("150m".into()))])
            .unwrap();
        assert_eq!(
            wide_warnings(&longer, &ext),
            [
                "students without an extension: 2 hours 30 minutes won’t fit in their window of 2 hours",
                "e2e-burst1@x.edu (extension): 2 hours 30 minutes won’t fit in 1 minute",
                "Linh (extension): 3 hours 45 minutes won’t fit in 3 hours",
            ],
            "Linh's 1.5× follows the change and stops fitting"
        );
        let back = longer.with_limits([("time_limit", None)]).unwrap();
        assert_eq!(back, l, "back to the file's");
        let later = l.with_dates(
            edits([None, Some("2026-12-01T13:00:00Z".into()), None], [])
                .unwrap()
                .dates,
        );
        assert_eq!(
            wide_warnings(&later, &ext),
            ["e2e-burst1@x.edu (extension): 1 hour won’t fit in 1 minute"],
            "their own due date stays"
        );
        assert!(l.with_limits([("time_limit", Some("9q".into()))]).is_none());
    }
}
