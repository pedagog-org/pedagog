//! Students' own policies for an assignment (migration 0023): edits over the
//! course's policy, kept as JSON (see `pedagog_core::recipe::policy::PolicyEdits`).

use sqlx::PgPool;

/// One student's own policy, as staff read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StudentPolicy {
    pub user_id: i64,
    pub email: String,
    pub name: String,
    /// The edits, as JSON.
    pub policy: String,
    pub note: String,
    pub set_by: Option<String>,
    /// RFC 3339, UTC.
    pub set_at: String,
}

/// Every student with their own policy for `assignment`, by email.
pub async fn of_assignment(pool: &PgPool, assignment: i64) -> sqlx::Result<Vec<StudentPolicy>> {
    sqlx::query_as!(
        StudentPolicy,
        r#"SELECT p.user_id, u.email, u.name, p.policy::text AS "policy!", p.note,
                  b.email AS "set_by?",
                  to_char(p.set_at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "set_at!"
             FROM student_policies p
             JOIN users u ON u.id = p.user_id
             LEFT JOIN users b ON b.id = p.set_by
            WHERE p.assignment_id = $1
            ORDER BY u.email"#,
        assignment
    )
    .fetch_all(pool)
    .await
}

/// Set a student's own policy (replacing any they had).
pub async fn set(
    pool: &PgPool,
    assignment: i64,
    user: i64,
    policy: &str,
    note: &str,
    by: i64,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO student_policies (assignment_id, user_id, policy, note, set_by)
         VALUES ($1, $2, $3::text::jsonb, $4, $5)
         ON CONFLICT (assignment_id, user_id) DO UPDATE
           SET policy = EXCLUDED.policy, note = EXCLUDED.note,
               set_by = EXCLUDED.set_by, set_at = now()",
        assignment,
        user,
        policy,
        note.trim(),
        by
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Remove a student's own policy; whether they had one.
pub async fn clear(pool: &PgPool, assignment: i64, user: i64) -> sqlx::Result<bool> {
    let done = sqlx::query!(
        "DELETE FROM student_policies WHERE assignment_id = $1 AND user_id = $2",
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
    async fn a_students_policy_is_set_replaced_and_cleared(pool: PgPool) -> sqlx::Result<()> {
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
            r#"{"dates":{"due":"2026-10-22T23:59:00Z"}}"#,
            " DRC ",
            ta.id,
        )
        .await?;
        set(
            &pool,
            a.id,
            linh.id,
            r#"{"dates":{"due":"2026-10-23T23:59:00Z"}}"#,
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
        assert!(all[0].policy.contains("2026-10-23"));
        assert!(clear(&pool, a.id, linh.id).await?);
        assert!(!clear(&pool, a.id, linh.id).await?);
        assert!(of_assignment(&pool, a.id).await?.is_empty());
        Ok(())
    }

    /// The course's date edits as 0022 left them, after 0023 and after its down.
    #[sqlx::test(migrations = false)]
    async fn the_policies_migration_moves_the_courses_dates(pool: PgPool) -> sqlx::Result<()> {
        let migrator = sqlx::migrate!("./migrations");
        let run = |version: i64, up: bool| {
            let m = migrator
                .iter()
                .find(|m| m.version == version && m.migration_type.is_up_migration() == up)
                .unwrap();
            sqlx::raw_sql(m.sql.clone())
        };
        for m in migrator
            .iter()
            .filter(|m| m.version < 23 && m.migration_type.is_up_migration())
        {
            sqlx::raw_sql(m.sql.clone()).execute(&pool).await?;
        }
        sqlx::raw_sql(
            r#"INSERT INTO courses (id, name) VALUES ('c', 'C');
               INSERT INTO assignments (course_id, slug, name, date_overrides) VALUES
                 ('c', 'edited', 'E', '{"due": "2026-10-22T23:59:00Z", "late_due": "none"}'),
                 ('c', 'plain', 'P', '{}')"#,
        )
        .execute(&pool)
        .await?;
        let overrides = |sql: &'static str| sqlx::query_as::<_, (String, String)>(sql);
        let dates = "SELECT slug, date_overrides::text FROM assignments ORDER BY slug";
        let policies = "SELECT slug, policy_overrides::text FROM assignments ORDER BY slug";
        let before = overrides(dates).fetch_all(&pool).await?;

        run(23, true).execute(&pool).await?;
        let after = overrides(policies).fetch_all(&pool).await?;
        assert_eq!(
            after,
            [
                (
                    "edited".to_owned(),
                    r#"{"dates": {"due": "2026-10-22T23:59:00Z", "late_due": "none"}}"#.to_owned()
                ),
                ("plain".to_owned(), "{}".to_owned()),
            ]
        );
        // The event trigger reads the renamed column.
        sqlx::query("UPDATE assignments SET policy_overrides = '{}' WHERE slug = 'edited'")
            .execute(&pool)
            .await?;
        sqlx::query("UPDATE assignments SET policy_overrides = $1::jsonb WHERE slug = 'edited'")
            .bind(&after[0].1)
            .execute(&pool)
            .await?;

        run(23, false).execute(&pool).await?;
        assert_eq!(
            overrides(dates).fetch_all(&pool).await?,
            before,
            "down undoes it"
        );
        sqlx::query("UPDATE assignments SET date_overrides = '{}' WHERE slug = 'edited'")
            .execute(&pool)
            .await?;
        Ok(())
    }
}
