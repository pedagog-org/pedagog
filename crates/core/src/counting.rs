//! Which of a student's submissions counts: the counting rules within each
//! attempt (`which_submission_counts`) and across attempts (`which_attempt_counts`),
//! unless staff activated another and nothing newer has arrived since.

use crate::recipe::limits::{Counting, Limit};

/// Where a submission's grading stands, for comparing scores.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Graded {
    /// No run of it has finished yet: it doesn't count under `highest` until
    /// one does.
    Pending,
    /// Its latest finished run's full score, hidden tests included.
    Scored { score: f64, total: f64 },
    /// Its latest finished run couldn't grade it: it counts as 0.
    Failed,
}

impl Graded {
    /// What `highest` compares: the fraction of the total (0 when it
    /// couldn't be graded), so results from builds with other totals compare.
    fn value(self) -> f64 {
        match self {
            Graded::Scored { score, total } if total > 0.0 => score / total,
            _ => 0.0,
        }
    }
}

/// One of a student's submissions.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub id: i64,
    /// Its attempt; `None` is an attempt of its own (an upload).
    pub attempt: Option<i64>,
    /// Its counted time, RFC 3339 in one fixed format, so it sorts as text.
    pub counted_at: String,
    pub graded: Graded,
}

impl Candidate {
    /// Later counted time, then later id, is later.
    fn order(&self) -> (&str, i64) {
        (&self.counted_at, self.id)
    }
}

/// The two counting rules a student's assignment has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    pub attempt: Counting,
    pub submission: Counting,
}

impl Rule {
    pub const LATEST: Rule = Rule {
        attempt: Counting::Latest,
        submission: Counting::Latest,
    };

    /// Whether it picks by score: `which_attempt_counts`, and in a workspace, whose
    /// attempts hold several submissions, `which_submission_counts` too. An
    /// upload is its own attempt, so only `which_attempt_counts` applies.
    pub fn by_score(self, workspace: bool) -> bool {
        self.attempt == Counting::Highest || (workspace && self.submission == Counting::Highest)
    }
}

/// The submission that counts, of `candidates`: `activated` if it's one of
/// them, else the rule's pick. Ties go to the later one; under `highest`, a
/// submission still being graded is passed over unless nothing has finished.
pub fn pick(candidates: &[Candidate], rule: Rule, activated: Option<i64>) -> Option<i64> {
    if let Some(a) = activated.filter(|a| candidates.iter().any(|c| c.id == *a)) {
        return Some(a);
    }
    let mut attempts: Vec<Vec<&Candidate>> = Vec::new();
    for c in candidates {
        match c
            .attempt
            .and_then(|a| attempts.iter_mut().find(|g| g[0].attempt == Some(a)))
        {
            Some(group) => group.push(c),
            None => attempts.push(vec![c]),
        }
    }
    // Each attempt is represented by the submission that counts within it,
    // and sorts by its latest submission.
    let picked: Vec<(&Candidate, &Candidate, Graded)> = attempts
        .iter()
        .filter_map(|g| {
            let own: Vec<_> = g.iter().map(|c| (*c, *c, c.graded)).collect();
            let counting = choose(&own, rule.submission)?;
            let latest = g.iter().copied().max_by(|a, b| a.order().cmp(&b.order()))?;
            Some((counting, latest, counting.graded))
        })
        .collect();
    choose(&picked, rule.attempt).map(|c| c.id)
}

/// The rule's pick of `items`: each with what it sorts by and its grading.
fn choose<T: Copy>(items: &[(T, &Candidate, Graded)], rule: Counting) -> Option<T> {
    let later =
        |a: &&(T, &Candidate, Graded), b: &&(T, &Candidate, Graded)| a.1.order().cmp(&b.1.order());
    let latest = items.iter().max_by(later).map(|i| i.0);
    match rule {
        Counting::Latest => latest,
        Counting::Highest => items
            .iter()
            .filter(|i| i.2 != Graded::Pending)
            .max_by(|a, b| {
                a.2.value()
                    .total_cmp(&b.2.value())
                    .then_with(|| later(a, b))
            })
            .map(|i| i.0)
            .or(latest),
    }
}

/// Under a rule that picks by score, the submission it would pick on the
/// scores a student can see (`candidates` graded on those): "best you can
/// see", while which really counts isn't said. `None` without a score to go by.
/// `workspace`: see [`Rule::by_score`].
pub fn best_you_can_see(candidates: &[Candidate], rule: Rule, workspace: bool) -> Option<i64> {
    if !rule.by_score(workspace) {
        return None;
    }
    let id = pick(candidates, rule, None)?;
    candidates
        .iter()
        .any(|c| c.id == id && matches!(c.graded, Graded::Scored { .. }))
        .then_some(id)
}

/// Why a student can't send another submission: they've used every attempt.
pub fn out_of_attempts(limit: Limit, used: i64) -> Option<String> {
    match limit {
        Limit::Max(n) if used >= i64::from(n) => Some(if n == 1 {
            "you've used your one attempt".to_owned()
        } else {
            format!("you've used all {n} of your attempts")
        }),
        _ => None,
    }
}

/// Why a workspace attempt takes no more submissions: it has had its
/// `submissions_per_attempt`.
pub fn out_of_submissions(limit: Limit, used: i64) -> Option<String> {
    match limit {
        Limit::Max(n) if used >= i64::from(n) => Some(if n == 1 {
            "you've submitted once this attempt, which is all it takes".to_owned()
        } else {
            format!("you've submitted {n} times this attempt, which is all it takes")
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attempt_takes_its_submissions_and_no_more() {
        assert_eq!(out_of_submissions(Limit::Unlimited, 99), None);
        assert_eq!(out_of_submissions(Limit::Max(3), 2), None);
        assert_eq!(
            out_of_submissions(Limit::Max(3), 3).as_deref(),
            Some("you've submitted 3 times this attempt, which is all it takes")
        );
        assert!(
            out_of_submissions(Limit::Max(1), 1)
                .unwrap()
                .contains("once")
        );
    }

    fn c(id: i64, at: &str, graded: Graded) -> Candidate {
        Candidate {
            id,
            attempt: None,
            counted_at: format!("2026-09-0{at}T10:00:00.000000Z"),
            graded,
        }
    }

    fn scored(score: f64) -> Graded {
        Graded::Scored { score, total: 10.0 }
    }

    const HIGHEST: Rule = Rule {
        attempt: Counting::Highest,
        submission: Counting::Latest,
    };

    #[test]
    fn latest_takes_the_last_counted_and_highest_the_best_score() {
        let cs = [
            c(1, "1", scored(4.0)),
            c(2, "2", scored(9.0)),
            c(3, "3", scored(6.0)),
        ];
        assert_eq!(pick(&cs, Rule::LATEST, None), Some(3));
        assert_eq!(pick(&cs, HIGHEST, None), Some(2));
        assert_eq!(pick(&[], HIGHEST, None), None);
    }

    #[test]
    fn best_you_can_see_is_the_highest_pick_on_shown_scores() {
        let cs = [
            c(1, "1", scored(4.0)),
            c(2, "2", scored(9.0)),
            c(3, "3", Graded::Failed),
            c(4, "4", Graded::Pending),
        ];
        assert_eq!(best_you_can_see(&cs, HIGHEST, false), Some(2));
        assert_eq!(
            best_you_can_see(&cs, Rule::LATEST, false),
            None,
            "never under latest"
        );
        let within = Rule {
            attempt: Counting::Latest,
            submission: Counting::Highest,
        };
        assert_eq!(
            best_you_can_see(&cs, within, false),
            None,
            "an upload is its own attempt: the latest counts"
        );
        let tie = [c(1, "1", scored(9.0)), c(2, "2", scored(9.0))];
        assert_eq!(
            best_you_can_see(&tie, HIGHEST, false),
            Some(2),
            "ties: the later"
        );
        let none = [c(1, "1", Graded::Failed), c(2, "2", Graded::Pending)];
        assert_eq!(
            best_you_can_see(&none, HIGHEST, false),
            None,
            "no score to go by"
        );
        assert_eq!(best_you_can_see(&[], HIGHEST, false), None);
    }

    #[test]
    fn latest_is_by_counted_time_then_id() {
        let cs = [c(5, "3", scored(1.0)), c(6, "1", scored(1.0))];
        assert_eq!(pick(&cs, Rule::LATEST, None), Some(5), "counted later");
        let same = [c(5, "3", scored(1.0)), c(6, "3", scored(1.0))];
        assert_eq!(pick(&same, Rule::LATEST, None), Some(6), "a later id");
    }

    #[test]
    fn a_tie_goes_to_the_later_one() {
        let cs = [
            c(1, "1", scored(8.0)),
            c(2, "2", scored(8.0)),
            c(3, "3", scored(5.0)),
        ];
        assert_eq!(pick(&cs, HIGHEST, None), Some(2));
    }

    #[test]
    fn one_that_couldnt_be_graded_counts_as_zero() {
        let cs = [c(1, "1", Graded::Failed), c(2, "2", scored(0.0))];
        assert_eq!(pick(&cs, HIGHEST, None), Some(2), "a tie at 0: the later");
        let cs = [c(1, "1", scored(1.0)), c(2, "2", Graded::Failed)];
        assert_eq!(pick(&cs, HIGHEST, None), Some(1));
    }

    #[test]
    fn one_still_being_graded_waits_unless_nothing_has_finished() {
        let cs = [c(1, "1", scored(3.0)), c(2, "2", Graded::Pending)];
        assert_eq!(pick(&cs, HIGHEST, None), Some(1));
        let none = [c(1, "1", Graded::Pending), c(2, "2", Graded::Pending)];
        assert_eq!(
            pick(&none, HIGHEST, None),
            Some(2),
            "the latest, until graded"
        );
    }

    #[test]
    fn highest_compares_fractions_of_the_total() {
        let cs = [
            c(
                1,
                "1",
                Graded::Scored {
                    score: 9.0,
                    total: 20.0,
                },
            ),
            c(
                2,
                "2",
                Graded::Scored {
                    score: 5.0,
                    total: 10.0,
                },
            ),
        ];
        assert_eq!(pick(&cs, HIGHEST, None), Some(2));
    }

    #[test]
    fn an_activation_wins_when_it_is_one_of_them() {
        let cs = [c(1, "1", scored(2.0)), c(2, "2", scored(9.0))];
        assert_eq!(pick(&cs, HIGHEST, Some(1)), Some(1));
        assert_eq!(pick(&cs, HIGHEST, Some(7)), Some(2), "not theirs");
    }

    #[test]
    fn an_upload_picks_by_score_only_by_which_attempt_counts() {
        let submission_highest = Rule {
            attempt: Counting::Latest,
            submission: Counting::Highest,
        };
        assert!(!submission_highest.by_score(false), "an upload: latest");
        assert!(
            submission_highest.by_score(true),
            "a workspace: highest within"
        );
        assert!(HIGHEST.by_score(false) && HIGHEST.by_score(true));
        assert!(!Rule::LATEST.by_score(true));
        // Each upload its own attempt: the within-attempt rule changes nothing.
        let cs = [c(1, "1", scored(9.0)), c(2, "2", scored(3.0))];
        assert_eq!(pick(&cs, submission_highest, None), Some(2));
    }

    #[test]
    fn each_attempt_counts_by_its_own_rule_then_across() {
        let at = |id, attempt, day: &str, g| Candidate {
            attempt: Some(attempt),
            ..c(id, day, g)
        };
        // Attempt 10: 7 then 3; attempt 20: 5 then 6.
        let cs = [
            at(1, 10, "1", scored(7.0)),
            at(2, 10, "2", scored(3.0)),
            at(3, 20, "3", scored(5.0)),
            at(4, 20, "4", scored(6.0)),
        ];
        let rule = |attempt, submission| Rule {
            attempt,
            submission,
        };
        use Counting::{Highest as H, Latest as L};
        assert_eq!(pick(&cs, rule(L, L), None), Some(4));
        assert_eq!(pick(&cs, rule(L, H), None), Some(4), "attempt 20's best");
        assert_eq!(pick(&cs, rule(H, L), None), Some(4), "6 beats 3");
        assert_eq!(pick(&cs, rule(H, H), None), Some(1), "7 beats 6");
    }

    #[test]
    fn running_out_of_attempts_says_how_many() {
        assert_eq!(out_of_attempts(Limit::Unlimited, 40), None);
        assert_eq!(out_of_attempts(Limit::Max(3), 2), None);
        assert_eq!(
            out_of_attempts(Limit::Max(3), 3).as_deref(),
            Some("you've used all 3 of your attempts")
        );
        assert!(
            out_of_attempts(Limit::Max(1), 1)
                .unwrap()
                .contains("one attempt")
        );
    }
}
