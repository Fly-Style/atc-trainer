use atc_shared::protocol::JoinStudentResponse;
use bytes::Bytes;
use http::header::CONTENT_TYPE;
use http::{Method, Request};
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde::de::DeserializeOwned;
use thiserror::Error;
use url::Url;

pub(crate) const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const SCHEME_HTTP: &str = "http";
const SCHEME_HTTPS: &str = "https";
const SCHEME_SEPARATOR: &str = "://";
const ROOT_PATH: &str = "/";
const APPLICATION_JSON: &str = "application/json";

#[derive(Debug, Error)]
pub enum HttpError {
    #[error("HTTPS is not supported; use an http:// address")]
    UnsupportedScheme,
    #[error("invalid host address: {0}")]
    InvalidAddress(String),
    #[error("request: {0}")]
    Request(#[from] http::Error),
    #[error("transport: {0}")]
    Connect(#[from] hyper_util::client::legacy::Error),
    #[error("response exceeded {MAX_RESPONSE_BYTES} bytes")]
    ResponseTooLarge,
    #[error("response body: {0}")]
    Body(Box<dyn std::error::Error + Send + Sync>),
    #[error("status {status}: {body}")]
    Status { status: u16, body: String },
    #[error("parse: {0}")]
    Parse(#[from] serde_json::Error),
}

pub(crate) fn parse_http_origin(raw: &str, require_scheme: bool) -> Result<String, HttpError> {
    let trimmed = raw.trim();
    let parsed = if trimmed.contains(SCHEME_SEPARATOR) {
        Url::parse(trimmed)
    } else if require_scheme {
        return Err(HttpError::InvalidAddress(trimmed.to_owned()));
    } else {
        Url::parse(&format!("{SCHEME_HTTP}{SCHEME_SEPARATOR}{trimmed}"))
    }
    .map_err(|_| HttpError::InvalidAddress(trimmed.to_owned()))?;

    if parsed.scheme().eq_ignore_ascii_case(SCHEME_HTTPS) {
        return Err(HttpError::UnsupportedScheme);
    }
    if !parsed.scheme().eq_ignore_ascii_case(SCHEME_HTTP)
        || !parsed.has_host()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != ROOT_PATH
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(HttpError::InvalidAddress(trimmed.to_owned()));
    }

    Ok(parsed.origin().ascii_serialization())
}

#[derive(Clone)]
pub struct HttpClient {
    base: String,
    inner: Client<HttpConnector, Full<Bytes>>,
}

impl HttpClient {
    #[must_use]
    pub fn new(base: String) -> Self {
        Self {
            base,
            inner: Client::builder(TokioExecutor::new()).build_http(),
        }
    }

    pub(crate) async fn join_student(
        &self,
        request: &impl serde::Serialize,
    ) -> Result<JoinStudentResponse, HttpError> {
        self.post_json("/api/v1/sessions/join-student", request)
            .await
    }

    async fn post_json<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl serde::Serialize,
    ) -> Result<T, HttpError> {
        let origin = parse_http_origin(&self.base, true)?;
        let payload = serde_json::to_vec(body)?;
        let request = Request::builder()
            .method(Method::POST)
            .uri(format!("{origin}{path}"))
            .header(CONTENT_TYPE, APPLICATION_JSON)
            .body(Full::new(Bytes::from(payload)))?;

        let response = self.inner.request(request).await?;
        let status = response.status();
        let bytes = Limited::new(response.into_body(), MAX_RESPONSE_BYTES)
            .collect()
            .await
            .map_err(|error| {
                if error.is::<LengthLimitError>() {
                    HttpError::ResponseTooLarge
                } else {
                    HttpError::Body(error)
                }
            })?
            .to_bytes();

        if !status.is_success() {
            return Err(HttpError::Status {
                status: status.as_u16(),
                body: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}

#[cfg(test)]
mod tests {
    use super::{parse_http_origin, HttpClient, HttpError, MAX_RESPONSE_BYTES};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn serve_once(response: Vec<u8>) -> (String, tokio::task::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf).await;
            let _ = socket.write_all(&response).await;
            let _ = socket.shutdown().await;
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn parse_http_origin_normalizes_http_and_rejects_https_and_malformed_addresses() {
        assert_eq!(
            parse_http_origin("  HTTP://LOCALHOST:8080/ ", true).unwrap(),
            "http://localhost:8080"
        );
        assert_eq!(
            parse_http_origin("http://Example.Test:80", true).unwrap(),
            "http://example.test"
        );
        assert_eq!(
            parse_http_origin("http://[::1]:8080/", true).unwrap(),
            "http://[::1]:8080"
        );

        for https in ["https://127.0.0.1:8080", "HTTPS://example.test/"] {
            assert!(
                matches!(
                    parse_http_origin(https, false),
                    Err(HttpError::UnsupportedScheme)
                ),
                "expected UnsupportedScheme for {https}"
            );
        }

        for invalid in [
            "",
            "ftp://example.test",
            "http://example.test/other",
            "http://example.test//",
            "http://user@example.test",
            "http://example.test?a=1",
            "http://example.test#frag",
            "http://::1:8080",
            "http://[not-ipv6]:8080",
        ] {
            assert!(
                matches!(
                    parse_http_origin(invalid, false),
                    Err(HttpError::InvalidAddress(_))
                ),
                "expected InvalidAddress for {invalid}"
            );
        }
    }

    #[tokio::test]
    async fn http_client_handles_http11_chunked_status_errors_https_rejection_and_size_cap() {
        let https_err = HttpClient::new("https://127.0.0.1:8080".into())
            .post_json::<serde_json::Value>("/api/v1/sessions/join-student", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(matches!(https_err, HttpError::UnsupportedScheme));

        // Supports standard HTTP/1.1 chunked responses.
        let (chunked_url, chunked_server) = serve_once(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: application/json\r\n\r\nb\r\n{\"ok\":true}\r\n0\r\n\r\n"
                .to_vec(),
        )
        .await;
        let ok: serde_json::Value = HttpClient::new(chunked_url)
            .post_json("/api/v1/sessions/join-student", &serde_json::json!({}))
            .await
            .unwrap();
        assert_eq!(ok["ok"], true);
        chunked_server.await.unwrap();

        // Surfaces non-2xx error bodies cleanly.
        let (err_url, err_server) = serve_once(
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 39\r\nConnection: close\r\n\r\n{\"error\":{\"code\":\"invalid_session_hash\"}}"
                .to_vec(),
        )
        .await;
        let status_err = HttpClient::new(err_url)
            .post_json::<serde_json::Value>("/api/v1/sessions/join-student", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(matches!(
            status_err,
            HttpError::Status { status: 401, ref body }
                if body.contains("invalid_session_hash")
        ));
        err_server.await.unwrap();

        // Rejects responses exceeding the 64 KiB cap.
        let mut oversized = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_RESPONSE_BYTES + 128
        )
        .into_bytes();
        oversized.resize(oversized.len() + MAX_RESPONSE_BYTES + 128, b'a');
        let (big_url, big_server) = serve_once(oversized).await;
        let cap_err = HttpClient::new(big_url)
            .post_json::<serde_json::Value>("/api/v1/sessions/join-student", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(
            matches!(cap_err, HttpError::ResponseTooLarge),
            "{cap_err:?}"
        );
        big_server.await.unwrap();
    }
}
