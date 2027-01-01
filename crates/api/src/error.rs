//! What the api answers when it refuses a request: a status and a message,
//! as `{"error": "..."}`.

use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Json, Response};
use pedagog_core::recipe::problem::reworded;

#[derive(Debug, PartialEq, Eq)]
pub struct ApiError {
    pub status: StatusCode,
    pub error: String,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(serde_json::json!({ "error": self.error })),
        )
            .into_response()
    }
}

pub fn refused(status: StatusCode, error: impl Into<String>) -> ApiError {
    ApiError {
        status,
        error: error.into(),
    }
}

pub fn unauthorized(error: impl Into<String>) -> ApiError {
    refused(StatusCode::UNAUTHORIZED, error)
}

/// A failure on our side (logged; the message names what failed).
pub fn internal(what: &str, e: impl std::fmt::Display) -> ApiError {
    tracing::error!(error = %e, "{what} failed");
    refused(StatusCode::INTERNAL_SERVER_ERROR, format!("{what} failed"))
}

/// The fix for a body or URL the api couldn't read: the client sent it, so
/// it's likely from another version of pedagog.
const UPDATE: &str = "help: the app that sent it is likely from another version of pedagog; reload the page, or update hammer or the workspace image";

/// A JSON body a handler read itself that isn't what it expects.
pub fn unreadable_body(e: &serde_json::Error) -> ApiError {
    refused(
        StatusCode::BAD_REQUEST,
        format!(
            "this request's body isn't what the api expects: {}\n{UPDATE}",
            pedagog_core::recipe::problem::json_said(e)
        ),
    )
}

/// axum's own refusals (a body, query or path its extractors couldn't read)
/// come as plain text in serde's words; they leave as `{"error": …}` in ours.
pub async fn friendly_rejections(response: Response) -> Response {
    let plain = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|t| t.starts_with("text/plain"));
    // A path that doesn't fit its handler is axum's 500.
    let axums = response.status().is_client_error()
        || response.status() == StatusCode::INTERNAL_SERVER_ERROR;
    if !axums || !plain {
        return response;
    }
    let (parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, 64 << 10).await else {
        return Response::from_parts(parts, Body::empty());
    };
    match rejection_said(&String::from_utf8_lossy(&bytes)) {
        Some(error) => refused(parts.status, error).into_response(),
        None => Response::from_parts(parts, Body::from(bytes)),
    }
}

/// axum's refusal `text` in our words, if it's one of axum's.
fn rejection_said(text: &str) -> Option<String> {
    let detail = |said: &str| {
        let said = match said.rsplit_once(" at line ") {
            Some((said, at))
                if at
                    .split(" column ")
                    .all(|n| n.trim().parse::<u64>().is_ok()) =>
            {
                said
            }
            _ => said,
        };
        reworded(said).0
    };
    if let Some(said) =
        text.strip_prefix("Failed to deserialize the JSON body into the target type: ")
    {
        return Some(format!(
            "this request's body isn't what the api expects: {}\n{UPDATE}",
            detail(said)
        ));
    }
    if text.starts_with("Failed to parse the request body as JSON") {
        return Some(format!("this request's body isn't JSON\n{UPDATE}"));
    }
    if text.starts_with("Expected request with `Content-Type: application/json`") {
        return Some(format!(
            "this request's body isn't marked as JSON (`Content-Type: application/json`)\n{UPDATE}"
        ));
    }
    if let Some(said) = text.strip_prefix("Failed to deserialize query string: ") {
        return Some(format!(
            "this URL's query (after `?`) isn't what the api expects: {}\n{UPDATE}",
            detail(said)
        ));
    }
    if let Some(said) = text.strip_prefix("Invalid URL: ") {
        let what = path_value_said(said).map_or_else(
            || {
                tracing::info!(axum = said, "a URL's path didn't parse");
                String::new()
            },
            |what| format!(": {what}"),
        );
        return Some(format!(
            "this URL isn't one the api has{what}\nhelp: check the link; if you followed one in pedagog, reload the page"
        ));
    }
    if [
        "Wrong number of path arguments for `Path`",
        "Unsupported type `",
        "No paths parameters found for matched route",
    ]
    .iter()
    .any(|bug| text.starts_with(bug))
    {
        tracing::error!(axum = text, "a route's path doesn't fit its handler");
        return Some(
            "the api couldn't read this URL; that's a bug in the api, not the link\nhelp: tell your installation's admin; the api's log has the details"
                .to_owned(),
        );
    }
    if text.starts_with("Failed to buffer the request body: length limit exceeded") {
        return Some(
            "this request is larger than the api takes\nhelp: send less at once (a smaller file or archive); an installation's admin sets the limit"
                .to_owned(),
        );
    }
    None
}

/// What's wrong with a path's value, from axum's `Cannot parse …` words
/// (one value, one at an index, or one at a key), if they name a type we
/// can put in the user's terms.
fn path_value_said(said: &str) -> Option<String> {
    let rest = said.strip_prefix("Cannot parse ")?;
    let rest = match rest.split_once(" with value `") {
        Some((_, rest)) => rest,
        None => rest.strip_prefix('`')?,
    };
    let (value, kind) = rest.rsplit_once("` to a `")?;
    let what = match kind.strip_suffix('`')? {
        "i8" | "i16" | "i32" | "i64" | "i128" => "a whole number",
        "u8" | "u16" | "u32" | "u64" | "u128" => "a whole number (0 or more)",
        "f32" | "f64" => "a number",
        "bool" => "`true` or `false`",
        "char" => "a single character",
        _ => return None,
    };
    Some(format!("`{value}` isn't {what}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::extract::{Path, Query};
    use axum::routing::post;

    #[derive(Debug, serde::Deserialize)]
    #[allow(dead_code)]
    struct Body {
        name: String,
        count: u32,
    }

    #[derive(Debug, serde::Deserialize)]
    #[allow(dead_code)]
    struct Named {
        course: String,
        id: i64,
    }

    async fn serve() -> String {
        let app = Router::new()
            .route(
                "/pair/{course}/{id}",
                post(|Path(_): Path<(String, i64)>| async { "ok" }),
            )
            .route(
                "/named/{course}/{id}",
                post(|Path(_): Path<Named>| async { "ok" }),
            )
            .route(
                "/too-few/{id}",
                post(|Path(_): Path<(i64, i64)>| async { "ok" }),
            )
            .route(
                "/unsupported/{id}",
                post(|Path(_): Path<Option<i64>>| async { "ok" }),
            )
            .route(
                "/things/{id}",
                post(
                    |Path(_): Path<i64>, Query(_): Query<Body>, Json(_): Json<Body>| async { "ok" },
                ),
            )
            .route(
                "/refused",
                post(|| async { refused(StatusCode::CONFLICT, "already done") }),
            )
            .route(
                "/plain",
                post(|| async { (StatusCode::BAD_REQUEST, "our own words") }),
            )
            .layer(axum::middleware::map_response(friendly_rejections));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await });
        format!("http://{addr}")
    }

    async fn said(r: reqwest::RequestBuilder) -> (u16, String) {
        let r = r.send().await.unwrap();
        let status = r.status().as_u16();
        let body: serde_json::Value = r.json().await.unwrap_or_default();
        (
            status,
            body["error"].as_str().unwrap_or("(not ours)").to_owned(),
        )
    }

    #[tokio::test]
    async fn axums_refusals_are_said_in_our_words() {
        let base = serve().await;
        let c = reqwest::Client::new();
        let ok = format!("{base}/things/1?name=a&count=1");
        let json = |body: &str| {
            c.post(&ok)
                .header("content-type", "application/json")
                .body(body.to_owned())
        };
        assert_eq!(
            said(json(r#"{"name": "a"}"#)).await,
            (
                422,
                format!(
                    "this request's body isn't what the api expects: `count` is missing\n{UPDATE}"
                )
            )
        );
        assert_eq!(
            said(json(r#"{"name": "a", "count": "x"}"#)).await,
            (
                422,
                format!(
                    "this request's body isn't what the api expects: count: expected a whole number, found the text \"x\"\n{UPDATE}"
                )
            )
        );
        assert_eq!(
            said(json("{name")).await,
            (400, format!("this request's body isn't JSON\n{UPDATE}"))
        );
        assert_eq!(
            said(c.post(&ok).body("{}")).await,
            (
                415,
                format!(
                    "this request's body isn't marked as JSON (`Content-Type: application/json`)\n{UPDATE}"
                )
            )
        );
        assert_eq!(
            said(
                c.post(format!("{base}/things/1?name=a"))
                    .header("content-type", "application/json")
                    .body(r#"{"name": "a", "count": 1}"#)
            )
            .await,
            (
                400,
                format!(
                    "this URL's query (after `?`) isn't what the api expects: `count` is missing\n{UPDATE}"
                )
            )
        );
        assert_eq!(
            said(
                c.post(format!("{base}/things/abc?name=a&count=1"))
                    .header("content-type", "application/json")
                    .body(r#"{"name": "a", "count": 1}"#)
            )
            .await,
            (
                400,
                format!("this URL isn't one the api has: `abc` isn't a whole number\n{LINK}")
            )
        );
        assert_eq!(
            said(c.post(format!("{base}/pair/review/abc"))).await,
            (
                400,
                format!("this URL isn't one the api has: `abc` isn't a whole number\n{LINK}")
            ),
            "two parameters"
        );
        assert_eq!(
            said(c.post(format!("{base}/named/review/abc"))).await,
            (
                400,
                format!("this URL isn't one the api has: `abc` isn't a whole number\n{LINK}")
            ),
            "named parameters"
        );
        assert_eq!(
            said(
                c.post(format!("{base}/things/%FF?name=a&count=1"))
                    .header("content-type", "application/json")
                    .body(r#"{"name": "a", "count": 1}"#)
            )
            .await,
            (400, format!("this URL isn't one the api has\n{LINK}")),
            "not UTF-8"
        );
        for bug in ["too-few", "unsupported"] {
            assert_eq!(
                said(c.post(format!("{base}/{bug}/1"))).await,
                (500, BUG.to_owned()),
                "{bug}"
            );
        }
        assert_eq!(
            said(c.post(format!("{base}/refused"))).await,
            (409, "already done".to_owned()),
            "our own refusals pass as they are"
        );
        let plain = c.post(format!("{base}/plain")).send().await.unwrap();
        assert_eq!(plain.status().as_u16(), 400);
        assert_eq!(plain.text().await.unwrap(), "our own words");
    }

    const LINK: &str = "help: check the link; if you followed one in pedagog, reload the page";
    const BUG: &str = "the api couldn't read this URL; that's a bug in the api, not the link\nhelp: tell your installation's admin; the api's log has the details";

    #[test]
    fn each_of_axums_path_wordings_is_said_in_ours() {
        let url = |what: &str| Some(format!("this URL isn't one the api has{what}\n{LINK}"));
        let cases = [
            (
                "Invalid URL: Cannot parse `abc` to a `i64`",
                url(": `abc` isn't a whole number"),
            ),
            (
                "Invalid URL: Cannot parse value at index 1 with value `abc` to a `i64`",
                url(": `abc` isn't a whole number"),
            ),
            (
                "Invalid URL: Cannot parse `id` with value `abc` to a `i64`",
                url(": `abc` isn't a whole number"),
            ),
            (
                "Invalid URL: Cannot parse `-1` to a `u32`",
                url(": `-1` isn't a whole number (0 or more)"),
            ),
            (
                "Invalid URL: Cannot parse `x` to a `f64`",
                url(": `x` isn't a number"),
            ),
            (
                "Invalid URL: Cannot parse `yes` to a `bool`",
                url(": `yes` isn't `true` or `false`"),
            ),
            (
                "Invalid URL: Cannot parse `ab` to a `char`",
                url(": `ab` isn't a single character"),
            ),
            (
                "Invalid URL: Cannot parse `kind` with value `x`: unknown variant `x`, expected `a` or `b`",
                url(""),
            ),
            ("Invalid URL: Unexpected key type", url("")),
            ("Invalid URL: Invalid UTF-8 in `id`", url("")),
            (
                "Wrong number of path arguments for `Path`. Expected 1 but got 2. Note that multiple parameters must be extracted with a tuple `Path<(_, _)>` or a struct `Path<YourParams>`",
                Some(BUG.to_owned()),
            ),
            (
                "Unsupported type `core::option::Option<i64>`",
                Some(BUG.to_owned()),
            ),
            (
                "No paths parameters found for matched route",
                Some(BUG.to_owned()),
            ),
        ];
        for (axums, ours) in cases {
            assert_eq!(rejection_said(axums), ours, "{axums}");
        }
    }

    #[test]
    fn a_body_a_handler_reads_itself_says_whats_wrong() {
        let e = serde_json::from_str::<Body>(r#"{"name": "a"}"#).unwrap_err();
        assert_eq!(
            unreadable_body(&e),
            refused(
                StatusCode::BAD_REQUEST,
                format!(
                    "this request's body isn't what the api expects: `count` is missing\n{UPDATE}"
                )
            )
        );
    }

    #[test]
    fn a_body_over_the_limit_says_so() {
        assert_eq!(
            rejection_said("Failed to buffer the request body: length limit exceeded").as_deref(),
            Some(
                "this request is larger than the api takes\nhelp: send less at once (a smaller file or archive); an installation's admin sets the limit"
            )
        );
        assert_eq!(rejection_said("no such course"), None);
    }
}
