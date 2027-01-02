//! Live updates: a trigger (migration 0015) announces every grading run's and
//! build's status change on [`CHANNEL`] as JSON: `{"kind":"run", run,
//! submission, assignment, user, email, status, score, total}`, `{"kind":"build",
//! build, assignment, build_status, validation_status}`, or (migration 0017)
//! `{"kind":"current", assignment, build}` when an assignment's current build changes,
//! and (migration 0021) `{"kind":"student", assignment, user, what}` for every
//! History entry (`what` is its kind) and `{"kind":"assignment", assignment,
//! released}` when results are released or taken back, or dates are edited.

/// The Postgres `NOTIFY` channel the api listens on.
pub const CHANNEL: &str = "pedagog_events";

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use sqlx::PgPool;
    use sqlx::postgres::PgListener;

    use super::*;
    use crate::db::assignments::finish_build;
    use crate::db::submissions::tests::{current_build, submit};
    use crate::db::submissions::{RunOutcome, finish_run, start_grading};

    async fn next_any(listener: &mut PgListener) -> String {
        tokio::time::timeout(Duration::from_secs(5), listener.recv())
            .await
            .expect("an event")
            .expect("a notification")
            .payload()
            .to_owned()
    }

    /// The next event that isn't about a student's History (runs, builds).
    async fn next(listener: &mut PgListener) -> String {
        loop {
            let event = next_any(listener).await;
            if !event.contains(r#""kind" : "student""#) {
                return event;
            }
        }
    }

    #[sqlx::test]
    async fn students_and_releases_are_announced(pool: PgPool) -> sqlx::Result<()> {
        use crate::db::assignments::set_released;
        use crate::db::submissions::{activate, get_submission};

        let build = current_build(&pool, "ll", "img-a").await?;
        let first = submit(&pool, "s1", build).await?;
        submit(&pool, "s1", build).await?;
        let s = get_submission(&pool, first.submission_id).await?.unwrap();
        let ta = crate::db::accounts::upsert_user(&pool, "ta@ufl.edu", "").await?;
        let mut listener = PgListener::connect_with(&pool).await?;
        listener.listen(CHANNEL).await?;

        activate(&pool, &s, ta.id).await?;
        let student = next_any(&mut listener).await;
        assert!(
            student.contains(r#""kind" : "student""#)
                && student.contains(&format!(r#""user" : {}"#, s.user_id.unwrap()))
                && student.contains(r#""what" : "activated""#),
            "{student}"
        );
        set_released(&pool, s.assignment_id, true).await?;
        let released = next(&mut listener).await;
        assert!(
            released.contains(r#""kind" : "assignment""#)
                && released.contains(r#""released" : true"#),
            "{released}"
        );
        Ok(())
    }

    #[sqlx::test]
    async fn status_changes_are_announced(pool: PgPool) -> sqlx::Result<()> {
        let build = current_build(&pool, "ll", "img-a").await?;
        let mut listener = PgListener::connect_with(&pool).await?;
        listener.listen(CHANNEL).await?;

        let acc = submit(&pool, "s1", build).await?;
        let queued = next(&mut listener).await;
        assert!(
            queued.contains(r#""kind" : "run""#) && queued.contains(r#""status" : "queued""#),
            "{queued}"
        );
        assert!(
            queued.contains(&format!(r#""submission" : {}"#, acc.submission_id)),
            "{queued}"
        );

        let mut conn = pool.acquire().await?;
        start_grading(
            &mut conn,
            acc.run_id,
            "job",
            pedagog_core::recipe::assignment::Isolation::Isolated,
        )
        .await?;
        assert!(
            next(&mut listener)
                .await
                .contains(r#""status" : "grading""#)
        );
        finish_run(
            &pool,
            acc.run_id,
            &RunOutcome {
                score: Some((9.0, 10.0)),
                ..Default::default()
            },
        )
        .await?;
        let finished = next(&mut listener).await;
        // No results here, so it finishes as an error; the score still rides along.
        assert!(
            finished.contains(r#""status" : "error""#) && finished.contains(r#""score" : 9"#),
            "{finished}"
        );

        // A change that isn't a status (here a no-op re-finish) says nothing.
        sqlx::query("UPDATE grading_runs SET log_tail = 'x' WHERE id = $1")
            .bind(acc.run_id)
            .execute(&pool)
            .await?;
        assert!(
            tokio::time::timeout(Duration::from_millis(300), listener.recv())
                .await
                .is_err()
        );

        let other = current_build(&pool, "ll2", "img-b").await?;
        let _ = finish_build(&pool, other, true, None).await?;
        let mut kinds = Vec::new();
        while let Ok(Ok(n)) =
            tokio::time::timeout(Duration::from_millis(500), listener.recv()).await
        {
            kinds.push(n.payload().to_owned());
        }
        assert!(
            kinds.iter().any(|k| k.contains(r#""kind" : "build""#)),
            "{kinds:?}"
        );
        Ok(())
    }

    #[sqlx::test]
    async fn a_new_current_build_is_announced(pool: PgPool) -> sqlx::Result<()> {
        let first = current_build(&pool, "ll", "img-a").await?;
        let second = current_build(&pool, "ll", "img-b").await?;
        let a = crate::db::assignments::assignment(&pool, "c", "ll")
            .await?
            .unwrap();
        let mut listener = PgListener::connect_with(&pool).await?;
        listener.listen(CHANNEL).await?;

        crate::db::assignments::make_current(&mut *pool.acquire().await?, a.id, first, None)
            .await?;
        let made = next(&mut listener).await;
        assert!(
            made.contains(r#""kind" : "current""#)
                && made.contains(&format!(r#""assignment" : {}"#, a.id))
                && made.contains(&format!(r#""build" : {first}"#)),
            "{made}"
        );
        assert_ne!(first, second);
        Ok(())
    }
}
