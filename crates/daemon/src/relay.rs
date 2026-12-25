//! What the `pedagog` command asks of the api through the daemon (end,
//! attempts, results): passed on with the session's token, and the api's
//! answer passed back as it is, status and all.

use std::path::PathBuf;

use axum::body::Bytes;
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Response};

#[derive(Clone, Debug)]
pub struct Relay {
    base: String,
    token_file: PathBuf,
    http: reqwest::Client,
}

fn said(status: StatusCode, error: String) -> Response {
    (status, axum::Json(serde_json::json!({ "error": error }))).into_response()
}

impl Relay {
    pub fn new(base: &str, token_file: impl Into<PathBuf>, http: reqwest::Client) -> Self {
        Relay {
            base: base.trim_end_matches('/').to_owned(),
            token_file: token_file.into(),
            http,
        }
    }

    /// `method /api/session{path}`, with `body` as JSON if there is one.
    pub async fn ask(&self, method: Method, path: &str, body: Bytes) -> Response {
        // A few bytes on a mounted Secret.
        let token = match std::fs::read_to_string(&self.token_file) {
            Ok(t) => t.trim().to_owned(),
            Err(e) => {
                return said(
                    StatusCode::SERVICE_UNAVAILABLE,
                    format!("the session's token can't be read: {e}"),
                );
            }
        };
        let mut request = self
            .http
            .request(method, format!("{}/api/session{path}", self.base))
            .bearer_auth(token);
        if !body.is_empty() {
            request = request
                .header(header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        let answer = match request.send().await {
            Ok(a) => a,
            Err(e) => {
                return said(
                    StatusCode::BAD_GATEWAY,
                    format!("Pedagog's server couldn't be reached: {e}"),
                );
            }
        };
        let status = StatusCode::from_u16(answer.status().as_u16())
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        match answer.bytes().await {
            Ok(bytes) => {
                (status, [(header::CONTENT_TYPE, "application/json")], bytes).into_response()
            }
            Err(e) => said(
                StatusCode::BAD_GATEWAY,
                format!("Pedagog's server's answer was cut off: {e}"),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::extract::State;
    use axum::http::{HeaderMap, Uri};

    use crate::Shared;
    use crate::walk::tests::Temp;

    type Asked = Arc<Mutex<Vec<(String, String, String)>>>;

    /// A stand-in api that says what it was asked (path and query, token,
    /// body), refusing `/api/session/end` as ended.
    async fn api(asked: Asked) -> String {
        async fn any(
            State(asked): State<Asked>,
            uri: Uri,
            headers: HeaderMap,
            body: String,
        ) -> axum::response::Response {
            use axum::response::IntoResponse;
            let token = headers
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_owned();
            asked.lock().unwrap().push((uri.to_string(), token, body));
            if uri.path() == "/api/session/end" {
                let refusal = serde_json::json!({"error": "this attempt has already ended"});
                return (axum::http::StatusCode::CONFLICT, axum::Json(refusal)).into_response();
            }
            axum::Json(serde_json::json!({"submission": 7})).into_response()
        }
        let app = axum::Router::new().fallback(any).with_state(asked);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        url
    }

    async fn serve(router: axum::Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await });
        url
    }

    #[tokio::test]
    async fn the_commands_asks_go_to_the_api_with_the_token_and_come_back_as_they_are() {
        let t = Temp::new("relay");
        std::fs::write(t.0.join("token"), "s3cret\n").unwrap();
        let asked = Asked::default();
        let base = api(asked.clone()).await;
        let relay = super::Relay::new(&base, t.0.join("token"), reqwest::Client::new());
        let local = serve(crate::local::router(
            Shared::default(),
            None,
            None,
            Some(relay),
        ))
        .await;
        let client = reqwest::Client::new();

        let r = client
            .get(format!("{local}/v1/results?submission=7"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        assert_eq!(r.text().await.unwrap(), r#"{"submission":7}"#);
        let r = client
            .get(format!("{local}/v1/attempts"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 200);
        let r = client
            .post(format!("{local}/v1/end"))
            .body(r#"{"submitted":7}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 409, "the api's refusal, as it is");
        assert!(r.text().await.unwrap().contains("already ended"));
        let r = client
            .get(format!("{local}/v1/results?submission=x"))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), 400, "only a number");

        let asked = asked.lock().unwrap().clone();
        let bearer = "Bearer s3cret".to_owned();
        assert_eq!(
            asked,
            [
                (
                    "/api/session/results?submission=7".to_owned(),
                    bearer.clone(),
                    String::new()
                ),
                (
                    "/api/session/attempts".to_owned(),
                    bearer.clone(),
                    String::new()
                ),
                (
                    "/api/session/end".to_owned(),
                    bearer,
                    r#"{"submitted":7}"#.to_owned()
                ),
            ]
        );
    }

    #[tokio::test]
    async fn without_the_api_the_command_is_told_why() {
        let t = Temp::new("relay-down");
        std::fs::write(t.0.join("token"), "s3cret").unwrap();
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", free.local_addr().unwrap());
        drop(free);
        let relay = super::Relay::new(&base, t.0.join("token"), reqwest::Client::new());
        let local = serve(crate::local::router(
            Shared::default(),
            None,
            None,
            Some(relay),
        ))
        .await;
        let r = reqwest::get(format!("{local}/v1/attempts")).await.unwrap();
        assert_eq!(r.status(), 502);
        let said: serde_json::Value = serde_json::from_str(&r.text().await.unwrap()).unwrap();
        assert!(
            said["error"]
                .as_str()
                .unwrap()
                .starts_with("Pedagog's server couldn't be reached"),
            "{said}"
        );
        let none = serve(crate::local::router(Shared::default(), None, None, None)).await;
        let r = reqwest::get(format!("{none}/v1/attempts")).await.unwrap();
        assert_eq!(r.status(), 503);
    }
}
