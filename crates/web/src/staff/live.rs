//! Live updates for the results pages: events are collected for about a
//! second, then only the students they name are fetched again (or the whole
//! table, past [`MOST_ROWS`] or when the assignment itself changed).

use std::collections::{BTreeSet, HashMap};

use leptos::prelude::*;
use pedagog_core::api::{ResultRow, ResultsPage};

use crate::events::Live;

/// Past this many changed students, the whole table is fetched instead.
pub const MOST_ROWS: usize = 50;
const WAIT_MS: u64 = 1000;

/// What a second of events changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Batch {
    pub users: BTreeSet<i64>,
    /// Run events name the student by email.
    pub emails: BTreeSet<String>,
    /// The assignment changed (release, dates, current build): everyone.
    pub all: bool,
}

impl Batch {
    /// Note what `live` changed; whether it changed anything here.
    pub fn add(&mut self, live: &Live) -> bool {
        match live {
            Live::Student { user, .. } => {
                self.users.insert(*user);
                true
            }
            Live::Run {
                student: Some(email),
                ..
            } => {
                self.emails.insert(email.clone());
                true
            }
            Live::Assignment { .. } | Live::Current { .. } => {
                self.all = true;
                true
            }
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refetch {
    Nothing,
    All,
    Rows(Vec<i64>),
}

/// What to fetch for `batch`, given the rows shown.
pub fn plan(batch: &Batch, rows: &[ResultRow]) -> Refetch {
    if batch.all {
        return Refetch::All;
    }
    let by_email: HashMap<&str, i64> = rows.iter().map(|r| (r.email.as_str(), r.user)).collect();
    let mut users = batch.users.clone();
    for e in &batch.emails {
        match by_email.get(e.as_str()) {
            Some(u) => {
                users.insert(*u);
            }
            // Someone not shown yet (a new member): fetch everyone.
            None => return Refetch::All,
        }
    }
    match users.len() {
        0 => Refetch::Nothing,
        n if n > MOST_ROWS => Refetch::All,
        _ => Refetch::Rows(users.into_iter().collect()),
    }
}

/// Put `fresh` rows (fetched for `asked`) into `page`: replaced in place,
/// added, or dropped when asked for and no longer shown; the totals follow.
pub fn merge(page: &mut ResultsPage, asked: &[i64], fresh: ResultsPage) {
    let mut fresh_rows: HashMap<i64, ResultRow> =
        fresh.rows.into_iter().map(|r| (r.user, r)).collect();
    page.rows.retain_mut(|r| match fresh_rows.remove(&r.user) {
        Some(new) => {
            *r = new;
            true
        }
        None => !asked.contains(&r.user),
    });
    page.rows.extend(fresh_rows.into_values());
    page.submitted = fresh.submitted;
    page.students = fresh.students;
    page.outdated = fresh.outdated;
    page.current_build = fresh.current_build;
    page.student_stage = fresh.student_stage;
}

/// An event handler that collects events for about a second, then calls
/// `flush` with what they changed.
pub fn batched(flush: impl Fn(Batch) + 'static) -> impl Fn(Live) + 'static {
    let batch = StoredValue::new_local(Batch::default());
    let waiting = StoredValue::new_local(false);
    let flush = StoredValue::new_local(flush);
    move |live| {
        if !batch.try_update_value(|b| b.add(&live)).unwrap_or(false) || waiting.get_value() {
            return;
        }
        waiting.set_value(true);
        set_timeout(
            move || {
                waiting.set_value(false);
                if let Some(b) = batch.try_update_value(std::mem::take) {
                    flush.with_value(|f| f(b));
                }
            },
            std::time::Duration::from_millis(WAIT_MS),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::staff::table::tests::row;
    use pedagog_core::api::RunState;
    use pedagog_core::view::Stage;

    fn people(n: i64) -> Vec<ResultRow> {
        (1..=n)
            .map(|i| {
                let mut r = row(&format!("S{i}"), &format!("s{i}@x"));
                r.user = i;
                r
            })
            .collect()
    }

    fn run(email: &str) -> Live {
        Live::Run {
            submission: 1,
            status: RunState::Graded,
            student: Some(email.into()),
            score: None,
            total: None,
        }
    }

    #[test]
    fn a_batch_names_the_students_or_everyone() {
        let rows = people(3);
        let mut b = Batch::default();
        assert!(
            !b.add(&Live::Position {
                submission: 1,
                queue_position: 2
            }),
            "nothing for the table"
        );
        assert_eq!(plan(&b, &rows), Refetch::Nothing);
        b.add(&Live::Student {
            user: 2,
            what: Some("activated".into()),
        });
        b.add(&run("s3@x"));
        b.add(&run("s3@x"));
        assert_eq!(plan(&b, &rows), Refetch::Rows(vec![2, 3]));
        b.add(&run("new@x"));
        assert_eq!(plan(&b, &rows), Refetch::All, "someone not shown yet");
        let mut b = Batch::default();
        b.add(&Live::Assignment { released: true });
        assert_eq!(plan(&b, &rows), Refetch::All);
    }

    #[test]
    fn past_fifty_students_the_whole_table_is_fetched() {
        let rows = people(60);
        let mut b = Batch::default();
        for u in 1..=50 {
            b.add(&Live::Student {
                user: u,
                what: None,
            });
        }
        assert!(matches!(plan(&b, &rows), Refetch::Rows(r) if r.len() == 50));
        b.add(&Live::Student {
            user: 51,
            what: None,
        });
        assert_eq!(plan(&b, &rows), Refetch::All);
    }

    #[test]
    fn fresh_rows_replace_add_and_drop() {
        let mut page = ResultsPage {
            rows: people(3),
            submitted: 3,
            students: 3,
            student_stage: Stage::Visible,
            current_build: Some(1),
            outdated: 0,
        };
        let mut two = people(2).remove(1);
        two.regrading = true;
        let mut four = people(4).remove(3);
        four.status = None;
        let fresh = ResultsPage {
            rows: vec![two, four],
            submitted: 4,
            students: 4,
            student_stage: Stage::AfterRelease,
            current_build: Some(2),
            outdated: 1,
        };
        merge(&mut page, &[2, 3, 4], fresh);
        let users: Vec<i64> = page.rows.iter().map(|r| r.user).collect();
        assert_eq!(users, [1, 2, 4], "3 is no longer shown; 4 joins");
        assert!(page.rows[1].regrading, "2 replaced in place");
        assert_eq!(
            (page.submitted, page.outdated, page.student_stage),
            (4, 1, Stage::AfterRelease)
        );
    }
}
