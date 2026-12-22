//! Attempts' terminal records (`terminal_records`): what each attempt's
//! daemon last saved, whose record is in object storage. A checkpoint's
//! replaces the last; the final one, sent as the attempt ends, is kept.

use sqlx::PgPool;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordRow {
    pub attempt_id: i64,
    /// The record's object key.
    pub object: String,
    pub terminals: i32,
    pub commands: i32,
    pub outside: i32,
    pub output_bytes: i64,
    pub finished: bool,
    pub saved_ms: i64,
}

/// A record to save.
#[derive(Clone, Debug)]
pub struct NewRecord<'a> {
    pub attempt: i64,
    pub object: &'a str,
    pub terminals: i32,
    pub commands: i32,
    pub outside: i32,
    pub output_bytes: i64,
    pub finished: bool,
}

/// Save the attempt's record, unless its final one is saved already
/// (`None`).
pub async fn save(pool: &PgPool, r: &NewRecord<'_>) -> sqlx::Result<Option<RecordRow>> {
    sqlx::query_as!(
        RecordRow,
        r#"INSERT INTO terminal_records
                (attempt_id, object, terminals, commands, outside, output_bytes, finished)
           VALUES ($1, $2, $3, $4, $5, $6, $7)
           ON CONFLICT (attempt_id) DO UPDATE
              SET object = EXCLUDED.object, terminals = EXCLUDED.terminals,
                  commands = EXCLUDED.commands, outside = EXCLUDED.outside,
                  output_bytes = EXCLUDED.output_bytes, finished = EXCLUDED.finished,
                  saved_at = now()
            WHERE NOT terminal_records.finished
           RETURNING attempt_id, object, terminals, commands, outside, output_bytes, finished,
                     (extract(epoch FROM saved_at) * 1000)::int8 AS "saved_ms!""#,
        r.attempt,
        r.object,
        r.terminals,
        r.commands,
        r.outside,
        r.output_bytes,
        r.finished
    )
    .fetch_optional(pool)
    .await
}

/// The attempt's record, if one's been saved.
pub async fn get(pool: &PgPool, attempt: i64) -> sqlx::Result<Option<RecordRow>> {
    sqlx::query_as!(
        RecordRow,
        r#"SELECT attempt_id, object, terminals, commands, outside, output_bytes, finished,
                  (extract(epoch FROM saved_at) * 1000)::int8 AS "saved_ms!"
             FROM terminal_records WHERE attempt_id = $1"#,
        attempt
    )
    .fetch_optional(pool)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::snapshots::tests::running;

    fn record(attempt: i64, object: &str, finished: bool) -> NewRecord<'_> {
        NewRecord {
            attempt,
            object,
            terminals: 2,
            commands: 5,
            outside: 1,
            output_bytes: 300,
            finished,
        }
    }

    #[sqlx::test]
    async fn a_checkpoints_record_replaces_the_last_until_the_final_one(
        pool: PgPool,
    ) -> sqlx::Result<()> {
        let (_, _, attempt, _) = running(&pool, "alice", "aaaa").await?;
        assert_eq!(get(&pool, attempt).await?, None);
        save(&pool, &record(attempt, "c1", false)).await?.unwrap();
        let second = save(&pool, &record(attempt, "c2", false)).await?.unwrap();
        assert_eq!(get(&pool, attempt).await?, Some(second));
        let last = save(&pool, &record(attempt, "f", true)).await?.unwrap();
        assert!(last.finished);
        assert_eq!(save(&pool, &record(attempt, "c3", false)).await?, None);
        assert_eq!(save(&pool, &record(attempt, "f2", true)).await?, None);
        assert_eq!(get(&pool, attempt).await?.unwrap().object, "f", "kept");
        Ok(())
    }
}
