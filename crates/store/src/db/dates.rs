//! Students' own dates for an assignment (migration 0023): edits over the
//! course's dates, kept as JSON (see `pedagog_core::recipe::policy::DateEdits`).

use sqlx::PgPool;

/// One student's own dates, as staff read them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StudentDates {
    pub user_id: i64,
    pub email: String,
    pub name: String,
    /// The edits, as JSON.
    pub dates: String,
    pub note: String,
    pub set_by: Option<String>,
    /// RFC 3339, UTC.
    pub set_at: String,
}

/// Every student with their own dates for `assignment`, by email.
pub async fn of_assignment(pool: &PgPool, assignment: i64) -> sqlx::Result<Vec<StudentDates>> {
    sqlx::query_as!(
        StudentDates,
        r#"SELECT d.user_id, u.email, u.name, d.dates::text AS "dates!", d.note,
                  b.email AS "set_by?",
                  to_char(d.set_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "set_at!"
             FROM student_dates d
             JOIN users u ON u.id = d.user_id
             LEFT JOIN users b ON b.id = d.set_by
            WHERE d.assignment_id = $1
            ORDER BY u.email"#,
        assignment
    )
    .fetch_all(pool)
    .await
}

/// Set a student's own dates (replacing any they had).
pub async fn set(
    pool: &PgPool,
    assignment: i64,
    user: i64,
    dates: &str,
    note: &str,
    by: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO student_dates (assignment_id, user_id, dates, note, set_by)
         VALUES ($1, $2, $3::text::jsonb, $4, $5)
         ON CONFLICT (assignment_id, user_id) DO UPDATE
           SET dates = EXCLUDED.dates, note = EXCLUDED.note,
               set_by = EXCLUDED.set_by, set_at = now()",
        assignment,
        user,
        dates,
        note.trim(),
        by
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Remove a student's own dates; whether they had any.
pub async fn clear(pool: &PgPool, assignment: i64, user: i64) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "DELETE FROM student_dates WHERE assignment_id = $1 AND user_id = $2",
        assignment,
        user
    )
    .execute(pool)
    .await?;
    Ok(done.rows_affected() == 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::submissions::tests::current_build;

    #[sqlx::test]
    async fn a_students_dates_are_set_replaced_and_cleared(pool: PgPool) -> sqlx::Result<()> {
        current_build(&pool, "ll", "img").await?;
        let a = crate::db::assignments::assignment(&pool, "c", "ll")
            .await?
            .unwrap();
        let linh = crate::db::accounts::upsert_user(&pool, "linh@ufl.edu", "Linh Nguyen").await?;
        let ta = crate::db::accounts::upsert_user(&pool, "ta@ufl.edu", "").await?;
        set(
            &pool,
            a.id,
            linh.id,
            r#"{"due":"2026-10-22T23:59:00Z"}"#,
            " DRC ",
            ta.id,
        )
        .await?;
        set(
            &pool,
            a.id,
            linh.id,
            r#"{"due":"2026-10-23T23:59:00Z"}"#,
            "DRC",
            ta.id,
        )
        .await?;
        let all = of_assignment(&pool, a.id).await?;
        assert_eq!(all.len(), 1, "replaced, not added");
        assert_eq!(
            (
                all[0].email.as_str(),
                all[0].note.as_str(),
                all[0].set_by.as_deref()
            ),
            ("linh@ufl.edu", "DRC", Some("ta@ufl.edu"))
        );
        assert!(all[0].dates.contains("2026-10-23"));
        assert!(clear(&pool, a.id, linh.id).await?);
        assert!(!clear(&pool, a.id, linh.id).await?);
        assert!(of_assignment(&pool, a.id).await?.is_empty());
        Ok(())
    }
}
