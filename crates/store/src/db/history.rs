//! `submission_history`: a staff-only audit log per student per assignment.
//! Every entry is written in the same transaction as the change it records.

use std::str::FromStr;

use sqlx::{PgConnection, PgPool};

/// What an entry records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, strum_macros::Display, strum_macros::EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum HistoryKind {
    /// A submission arrived (`actor`: staff who sent it for the student).
    Arrived,
    /// Its counted time changed (`details`: `from`, `to`).
    Retimed,
    /// Staff made it count (`details.via`: how, when not directly).
    Activated,
    /// Staff went back to the latest.
    Deactivated,
    /// A newer submission arrived, so an activation stopped counting.
    ActivationEnded,
    /// A regrade finished (`details`: `before`, `after`, `build`, `tell`).
    Regraded,
    /// Staff added (or took away) time from a workspace attempt
    /// (`details`: `minutes`, `from`, `to`, `note`).
    TimeAdded,
    /// Staff set a workspace attempt's end (`details`: `from`, `to`, `note`).
    EndSet,
    /// Staff stopped a workspace attempt for later (`details`: `left`, `message`).
    Stopped,
    /// Staff continued one (`details`: what they gave).
    Continued,
    /// A workspace attempt ended (`details`: `how`, `message`; `actor`: staff
    /// who ended it).
    Ended,
    /// Staff restarted a workspace attempt's workspace.
    Restarted,
    /// An admin deleted a workspace attempt's files: its snapshots, final
    /// files and checkpoint (`details`: `attempt`, `copies`, `reason`).
    FilesDeleted,
}

/// One entry, as staff read it.
#[derive(Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub id: i64,
    /// RFC 3339, UTC.
    pub at: String,
    /// Who did it (`None`: the student, or the system).
    pub actor: Option<String>,
    pub kind: HistoryKind,
    pub submission_id: Option<i64>,
    /// JSON text.
    pub details: String,
}

/// Record an entry (call inside the transaction making the change).
pub(crate) async fn record(
    conn: &mut PgConnection,
    assignment_id: i64,
    user_id: i64,
    submission_id: Option<i64>,
    actor_id: Option<i64>,
    kind: HistoryKind,
    details: &str,
) -> sqlx::Result<()> {
    sqlx::query!(
        "INSERT INTO submission_history (assignment_id, user_id, submission_id, actor_id, kind, details)
         VALUES ($1, $2, $3, $4, $5, $6::text::jsonb)",
        assignment_id,
        user_id,
        submission_id,
        actor_id,
        kind.to_string(),
        details
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// A student's entries for an assignment, newest first.
pub async fn for_student(
    pool: &PgPool,
    assignment_id: i64,
    user_id: i64,
) -> sqlx::Result<Vec<HistoryEntry>> {
    let rows = sqlx::query!(
        r#"SELECT h.id, to_char(h.at AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS"Z"') AS "at!",
                  u.email AS "actor?", h.kind, h.submission_id, h.details::text AS "details!"
             FROM submission_history h LEFT JOIN users u ON u.id = h.actor_id
            WHERE h.assignment_id = $1 AND h.user_id = $2
            ORDER BY h.at DESC, h.id DESC"#,
        assignment_id,
        user_id
    )
    .fetch_all(pool)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(HistoryEntry {
                id: r.id,
                at: r.at,
                actor: r.actor,
                kind: HistoryKind::from_str(&r.kind).map_err(|e| sqlx::Error::Decode(e.into()))?,
                submission_id: r.submission_id,
                details: r.details,
            })
        })
        .collect()
}

/// Who last changed each submission's counted time (submissions never
/// changed are left out).
pub async fn retimed_by(
    pool: &PgPool,
    submissions: &[i64],
) -> sqlx::Result<std::collections::HashMap<i64, String>> {
    let rows = sqlx::query!(
        r#"SELECT DISTINCT ON (h.submission_id) h.submission_id AS "submission!", u.email AS "email!"
             FROM submission_history h JOIN users u ON u.id = h.actor_id
            WHERE h.kind = 'retimed' AND h.submission_id = ANY($1)
            ORDER BY h.submission_id, h.at DESC, h.id DESC"#,
        submissions
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.submission, r.email)).collect())
}

/// A JSON object from string or raw (already JSON) values, for `details`.
pub(crate) fn object(fields: &[(&str, Value<'_>)]) -> String {
    let body: Vec<String> = fields
        .iter()
        .map(|(k, v)| format!("{}:{}", quoted(k), v.json()))
        .collect();
    format!("{{{}}}", body.join(","))
}

/// A `details` value.
pub(crate) enum Value<'a> {
    Str(&'a str),
    Num(f64),
    Int(i64),
    Null,
}

impl Value<'_> {
    fn json(&self) -> String {
        match self {
            Value::Str(s) => quoted(s),
            Value::Num(n) if n.is_finite() => format!("{n}"),
            Value::Int(n) => n.to_string(),
            Value::Num(_) | Value::Null => "null".to_owned(),
        }
    }
}

fn quoted(s: &str) -> String {
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_are_json() {
        assert_eq!(
            object(&[
                ("from", Value::Str("a\"b")),
                ("n", Value::Int(3)),
                ("x", Value::Num(f64::NAN)),
                ("none", Value::Null),
            ]),
            r#"{"from":"a\"b","n":3,"x":null,"none":null}"#
        );
    }
}
