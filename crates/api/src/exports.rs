//! A class's results as a CSV, and its submissions as one zip (staff).

use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use pedagog_core::api::{ResultRow, RunState};
use pedagog_core::results::{Results, TestResult};
use pedagog_core::view::tallies;
use pedagog_store::ErrorKind;
use pedagog_store::db::{assignments as builds_db, submissions as db};
use serde::Deserialize;
use time::OffsetDateTime;

use crate::assignments::find;
use crate::auth::CurrentUser;
use crate::courses::{Need, require};
use crate::error::{ApiError, internal, refused};
use crate::policy::policy_of;
use crate::results::{ListQuery, page, parsed, sentence};
use crate::state::AppState;

/// The most a class's zip may hold before it's refused (stored sizes).
const MAX_CLASS_BYTES: i64 = 2_000_000_000;

const STAGES: [&str; 4] = [
    "visible_now",
    "after_deadline",
    "after_release",
    "everything",
];

#[derive(Deserialize)]
pub struct WhoQuery {
    #[serde(default)]
    dropped: bool,
    #[serde(default)]
    staff: bool,
    /// The export: a points column per test of the current build.
    #[serde(default)]
    tests: bool,
}

fn today() -> String {
    let d = OffsetDateTime::now_utc().date();
    format!("{}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

/// Every member the eye covers: active students, plus dropped members and
/// staff when asked. Search and filters never narrow a download or export.
async fn rows(
    state: &AppState,
    a: &pedagog_store::Assignment,
    q: &WhoQuery,
) -> Result<Vec<ResultRow>, ApiError> {
    let p = policy_of(state, a).await?;
    let list = ListQuery {
        dropped: q.dropped,
        staff: q.staff,
        ..Default::default()
    };
    Ok(page(state, a, &p, &list).await?.rows)
}

fn kind(r: &ResultRow) -> &'static str {
    match r.role.as_deref() {
        Some("student") if r.dropped => "dropped",
        Some("student") => "student",
        _ => "staff",
    }
}

/// A row's test matching `test` (by id, else node).
fn matching<'a>(results: &'a Results, test: &TestResult) -> Option<&'a TestResult> {
    results.tests.iter().find(|t| match (&test.id, &t.id) {
        (Some(want), Some(have)) => want == have,
        _ => t.node == test.node,
    })
}

fn num(x: f64) -> String {
    format!("{x}")
}

/// `GET …/assignments/{a}/export.csv` (staff): one row per member the eye
/// covers, with the four stage scores and what's needed to grade from it.
pub async fn export_csv(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Query(q): Query<WhoQuery>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::See).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let rows = rows(&state, &a, &q).await?;
    // Maxima and test columns come from the current build's reference run.
    let reference: Option<Results> = match a.current_build_id {
        Some(b) => builds_db::build_by_id(&state.pool, b)
            .await
            .map_err(|e| internal("reading the current build", e))?
            .and_then(|b| b.results)
            .and_then(|r| serde_json::from_str(&r).ok()),
        None => None,
    };
    let maxima: Option<Vec<f64>> = reference.as_ref().map(|r| {
        tallies(r, &r.visibilities())
            .into_iter()
            .map(|(_, t)| t.total)
            .collect()
    });
    let tests: Vec<TestResult> = match (&reference, q.tests) {
        (Some(r), true) => r.tests.clone(),
        _ => vec![],
    };
    let ids: Vec<i64> = rows.iter().filter_map(|r| r.submission).collect();
    let results: std::collections::HashMap<i64, Results> = if q.tests {
        db::latest_runs(&state.pool, &ids)
            .await
            .map_err(|e| internal("reading the runs", e))?
            .iter()
            .filter_map(|run| parsed(run).map(|res| (run.submission_id, res)))
            .collect()
    } else {
        Default::default()
    };

    let mut header = vec![
        "email".to_owned(),
        "name".into(),
        "family_name".into(),
        "given_name".into(),
        "kind".into(),
        "status".into(),
    ];
    for (i, stage) in STAGES.iter().enumerate() {
        header.push(match maxima.as_ref().and_then(|m| m.get(i)) {
            Some(max) => format!("{stage} ({})", num(*max)),
            None => (*stage).to_owned(),
        });
    }
    for col in [
        "counted_at",
        "arrived_at",
        "late_minutes",
        "submission",
        "build",
        "outdated",
        "activated_by",
        "sent_by",
        "failure",
    ] {
        header.push(col.to_owned());
    }
    for t in &tests {
        header.push(format!(
            "{} ({})",
            t.id.as_deref().unwrap_or(&t.node),
            num(t.max)
        ));
    }
    let mut out = csv::Writer::from_writer(vec![]);
    out.write_record(&header)
        .map_err(|e| internal("writing the export", e))?;
    for r in &rows {
        let graded = r.status == Some(RunState::Graded) && !r.regrading;
        let status = match (r.submission, r.status) {
            (None, _) => "not submitted",
            (_, Some(RunState::Graded)) if !r.regrading => "graded",
            (_, Some(RunState::Error)) if !r.regrading => "couldn't be graded",
            _ => "grading",
        };
        let mut line = vec![
            r.email.clone(),
            r.name.clone(),
            r.family.clone().unwrap_or_default(),
            r.given.clone().unwrap_or_default(),
            kind(r).to_owned(),
            status.to_owned(),
        ];
        for i in 0..STAGES.len() {
            line.push(
                r.stages
                    .as_ref()
                    .and_then(|s| s.get(i))
                    .filter(|_| graded)
                    .map(|s| num(s.score))
                    .unwrap_or_default(),
            );
        }
        let failure = r
            .error_kind
            .as_deref()
            .filter(|_| status == "couldn't be graded")
            .and_then(|k| k.parse::<ErrorKind>().ok())
            .map(|k| sentence(Some(k)).to_owned());
        line.extend([
            r.counted_at.clone().unwrap_or_default(),
            r.arrived_at.clone().unwrap_or_default(),
            r.late_minutes.map(|m| m.to_string()).unwrap_or_default(),
            r.submission.map(|s| s.to_string()).unwrap_or_default(),
            r.build.map(|b| b.to_string()).unwrap_or_default(),
            if r.submission.is_some() {
                if r.outdated { "yes" } else { "no" }.to_owned()
            } else {
                String::new()
            },
            r.activated_by.clone().unwrap_or_default(),
            r.submitted_by.clone().unwrap_or_default(),
            failure.unwrap_or_default(),
        ]);
        let theirs = r
            .submission
            .and_then(|s| results.get(&s))
            .filter(|_| graded);
        for t in &tests {
            line.push(
                theirs
                    .and_then(|res| matching(res, t))
                    .map(|mine| num(mine.score))
                    .unwrap_or_default(),
            );
        }
        out.write_record(&line)
            .map_err(|e| internal("writing the export", e))?;
    }
    let body = out
        .into_inner()
        .map_err(|e| internal("writing the export", e))?;
    let name = format!("{}-results-{}.csv", a.slug, today());
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        body,
    )
        .into_response())
}

#[derive(serde::Serialize)]
struct ArchiveItem<'a> {
    submission: i64,
    folder: &'a str,
}

/// `GET …/assignments/{a}/download` (staff): every counting submission the
/// eye covers, as one zip with a folder per email, streamed from jobs.
pub async fn download_all(
    State(state): State<AppState>,
    current: CurrentUser,
    Path((course, slug)): Path<(String, String)>,
    Query(q): Query<WhoQuery>,
) -> Result<Response, ApiError> {
    let access = require(&state, &course, &current, Need::See).await?;
    let a = find(&state, &access.course.id, &slug).await?;
    let rows = rows(&state, &a, &q).await?;
    let items: Vec<ArchiveItem> = rows
        .iter()
        .filter_map(|r| {
            r.submission.map(|s| ArchiveItem {
                submission: s,
                folder: &r.email,
            })
        })
        .collect();
    let ids: Vec<i64> = items.iter().map(|i| i.submission).collect();
    let total: i64 = db::submissions_by_id(&state.pool, &ids)
        .await
        .map_err(|e| internal("reading the submissions", e))?
        .iter()
        .map(|s| s.size_bytes)
        .sum();
    if total > MAX_CLASS_BYTES {
        return Err(refused(
            StatusCode::PAYLOAD_TOO_LARGE,
            format!(
                "those submissions come to {} MB, over the 2 GB a class download allows; \
                 download them per student (hammer download {slug} --for EMAIL)",
                total / 1_000_000
            ),
        ));
    }
    let reply = state
        .jobs
        .post(format!("{}/internal/archives", state.config.jobs_url))
        .header(header::CONTENT_TYPE, "application/json")
        .body(
            serde_json::to_vec(&serde_json::json!({ "items": items, "results": true }))
                .map_err(|e| internal("asking for the zip", e))?,
        )
        .send()
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "jobs is unreachable");
            refused(
                StatusCode::BAD_GATEWAY,
                "the grading service is unreachable",
            )
        })?;
    if !reply.status().is_success() {
        return Err(refused(
            StatusCode::BAD_GATEWAY,
            "the submissions couldn't be read; try again",
        ));
    }
    let stream = futures::stream::unfold(reply, |mut r| async move {
        match r.chunk().await {
            Ok(Some(chunk)) => Some((Ok::<_, std::io::Error>(chunk), r)),
            Ok(None) => None,
            Err(e) => {
                tracing::warn!(error = %e, "a class download stopped");
                None
            }
        }
    });
    let name = format!("{}-submissions-{}.zip", a.slug, today());
    tracing::info!(by = current.user.id, %course, assignment = %slug, submissions = ids.len(), "class downloaded");
    Ok((
        [
            (header::CONTENT_TYPE, "application/zip".to_owned()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        axum::body::Body::from_stream(stream),
    )
        .into_response())
}
