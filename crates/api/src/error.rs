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
    if !response.status().is_client_error() || !plain {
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
        let said = match said.strip_prefix("Cannot parse `") {
            Some(rest) => match rest.split_once("` to a `") {
                Some((value, kind)) => format!(
                    "`{value}` isn't {}",
                    match kind.trim_end_matches('`') {
                        "u8" | "u16" | "u32" | "u64" | "i8" | "i16" | "i32" | "i64" | "usize" => {
                            "a number"
                        }
                        _ => "what goes there",
                    }
                ),
                None => said.to_owned(),
            },
            None => said.to_owned(),
        };
        return Some(format!(
            "this URL isn't one the api has: {said}\nhelp: check the link; if you followed one in pedagog, reload the page"
        ));
    }
    if text.starts_with("Failed to buffer the request body: length limit exceeded") {
        return Some(
            "this request is larger than the api takes\nhelp: send less at once (a smaller file or archive); an installation's admin sets the limit"
                .to_owned(),
        );
    }
    None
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

    async fn serve() -> String {
        let app = Router::new()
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
            said(c.post(format!("{base}/things/abc?name=a&count=1")).header("content-type", "application/json").body(r#"{"name": "a", "count": 1}"#)).await,
            (400, "this URL isn't one the api has: `abc` isn't a number\nhelp: check the link; if you followed one in pedagog, reload the page".to_owned())
        );
        assert_eq!(
            said(c.post(format!("{base}/refused"))).await,
            (409, "already done".to_owned()),
            "our own refusals pass as they are"
        );
        let plain = c.post(format!("{base}/plain")).send().await.unwrap();
        assert_eq!(plain.status().as_u16(), 400);
        assert_eq!(plain.text().await.unwrap(), "our own words");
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
