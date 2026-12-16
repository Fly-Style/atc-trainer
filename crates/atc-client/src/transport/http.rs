use std::io::{self, Write as _};
use std::net::Ipv6Addr;

use atc_shared::protocol::JoinStudentResponse;
use serde::de::DeserializeOwned;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub(crate) const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const SCHEME_HTTP: &str = "http";
const SCHEME_HTTPS: &str = "https";
const HTTP_10_PREFIX: &str = "HTTP/1.0 ";
const HTTP_11_PREFIX: &str = "HTTP/1.1 ";
const HEADER_TRANSFER_ENCODING: &str = "transfer-encoding";
const ENCODING_CHUNKED: &str = "chunked";
const HEADER_TERMINATOR: &[u8] = b"\r\n\r\n";
const CRLF_BYTES: &[u8] = b"\r\n";
const CRLF: &str = "\r\n";

#[derive(Debug, Error)]
pub enum HttpError {
    #[error("HTTPS is not supported; use an http:// address")]
    UnsupportedScheme,
    #[error("invalid host address: {0}")]
    InvalidAddress(String),
    #[error("transport: {0}")]
    Transport(#[from] io::Error),
    #[error("response exceeded {MAX_RESPONSE_BYTES} bytes")]
    ResponseTooLarge,
    #[error("invalid HTTP response: {0}")]
    InvalidResponse(&'static str),
    #[error("status {status}: {body}")]
    Status { status: u16, body: String },
    #[error("parse: {0}")]
    Parse(#[from] serde_json::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HttpOrigin {
    host: String,
    port: u16,
    is_ipv6: bool,
}

impl HttpOrigin {
    pub(crate) fn connect_host(&self) -> &str {
        &self.host
    }

    pub(crate) fn host_header(&self) -> String {
        match (self.is_ipv6, self.port) {
            (true, 80) => format!("[{}]", self.host),
            (true, port) => format!("[{}]:{port}", self.host),
            (false, 80) => self.host.clone(),
            (false, port) => format!("{}:{port}", self.host),
        }
    }

    pub(crate) fn origin_string(&self) -> String {
        format!("http://{}", self.host_header())
    }
}

pub(crate) fn parse_http_origin(raw: &str, require_scheme: bool) -> Result<HttpOrigin, HttpError> {
    let trimmed = raw.trim();
    let rest = if let Some((scheme, rest)) = trimmed.split_once("://") {
        if scheme.eq_ignore_ascii_case(SCHEME_HTTP) {
            rest
        } else if scheme.eq_ignore_ascii_case(SCHEME_HTTPS) {
            return Err(HttpError::UnsupportedScheme);
        } else {
            return Err(HttpError::InvalidAddress(trimmed.to_owned()));
        }
    } else if require_scheme {
        return Err(HttpError::InvalidAddress(trimmed.to_owned()));
    } else {
        trimmed
    };

    let authority = rest.strip_suffix('/').unwrap_or(rest);
    if authority.is_empty()
        || authority.bytes().any(|byte| {
            matches!(byte, b'/' | b'?' | b'#' | b'@')
                || byte.is_ascii_whitespace()
                || byte.is_ascii_control()
        })
    {
        return Err(HttpError::InvalidAddress(trimmed.to_owned()));
    }

    if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6_text, tail)) = after_open.split_once(']') else {
            return Err(HttpError::InvalidAddress(trimmed.to_owned()));
        };
        let ipv6 = ipv6_text
            .parse::<Ipv6Addr>()
            .map_err(|_| HttpError::InvalidAddress(trimmed.to_owned()))?;
        let port = match tail {
            "" => 80,
            _ => parse_port(tail.strip_prefix(':'), trimmed)?,
        };
        return Ok(HttpOrigin {
            host: ipv6.to_string(),
            port,
            is_ipv6: true,
        });
    }

    if authority.contains(['[', ']']) {
        return Err(HttpError::InvalidAddress(trimmed.to_owned()));
    }

    let (host_part, port) = if let Some((host, port_text)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return Err(HttpError::InvalidAddress(trimmed.to_owned()));
        }
        (host, parse_port(Some(port_text), trimmed)?)
    } else {
        (authority, 80)
    };

    if !is_valid_host(host_part) {
        return Err(HttpError::InvalidAddress(trimmed.to_owned()));
    }

    Ok(HttpOrigin {
        host: host_part.to_ascii_lowercase(),
        port,
        is_ipv6: false,
    })
}

fn parse_port(port_text: Option<&str>, raw: &str) -> Result<u16, HttpError> {
    let Some(text) = port_text else {
        return Err(HttpError::InvalidAddress(raw.to_owned()));
    };
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(HttpError::InvalidAddress(raw.to_owned()));
    }
    let port = text
        .parse::<u16>()
        .map_err(|_| HttpError::InvalidAddress(raw.to_owned()))?;
    if port == 0 {
        return Err(HttpError::InvalidAddress(raw.to_owned()));
    }
    Ok(port)
}

fn is_valid_host(host: &str) -> bool {
    !host.is_empty()
        && host != "."
        && !host.contains("..")
        && host
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'))
}

#[derive(Clone)]
pub struct HttpClient {
    base: String,
}

impl HttpClient {
    #[must_use]
    pub fn new(base: String) -> Self {
        Self { base }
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
        let host_header = origin.host_header();

        // HTTP/1.0 with Connection: close avoids chunked transfer-encoding and
        // signals EOF when the server finishes the response.
        let mut request_bytes =
            Vec::with_capacity(128 + path.len() + host_header.len() + payload.len());
        let _ = write!(
            request_bytes,
            "POST {path} HTTP/1.0\r\nHost: {host_header}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            payload.len()
        );
        request_bytes.extend_from_slice(&payload);

        let mut stream = TcpStream::connect((origin.connect_host(), origin.port)).await?;
        stream.write_all(&request_bytes).await?;
        stream.flush().await?;

        let mut raw = Vec::new();
        stream
            .take((MAX_RESPONSE_BYTES + 1) as u64)
            .read_to_end(&mut raw)
            .await?;
        if raw.len() > MAX_RESPONSE_BYTES {
            return Err(HttpError::ResponseTooLarge);
        }

        decode_response(&raw)
    }
}

fn decode_response<T: DeserializeOwned>(raw: &[u8]) -> Result<T, HttpError> {
    let (status, body) = split_response(raw)?;
    if !(200..300).contains(&status) {
        return Err(HttpError::Status {
            status,
            body: String::from_utf8_lossy(body).into_owned(),
        });
    }
    Ok(serde_json::from_slice(body)?)
}

pub(crate) fn split_response(raw: &[u8]) -> Result<(u16, &[u8]), HttpError> {
    if raw.len() > MAX_RESPONSE_BYTES {
        return Err(HttpError::ResponseTooLarge);
    }
    let Some(header_end) = raw
        .windows(HEADER_TERMINATOR.len())
        .position(|window| window == HEADER_TERMINATOR)
    else {
        return Err(HttpError::InvalidResponse("missing header terminator"));
    };
    let headers = &raw[..header_end];
    let body = &raw[header_end + HEADER_TERMINATOR.len()..];

    let status_end = headers
        .windows(CRLF_BYTES.len())
        .position(|window| window == CRLF_BYTES)
        .unwrap_or(headers.len());
    let status_line = std::str::from_utf8(&headers[..status_end])
        .map_err(|_| HttpError::InvalidResponse("status line is not valid UTF-8"))?;

    let after_version = status_line
        .strip_prefix(HTTP_10_PREFIX)
        .or_else(|| status_line.strip_prefix(HTTP_11_PREFIX))
        .ok_or(HttpError::InvalidResponse("unsupported HTTP version"))?;
    let status_code = after_version.split(' ').next().unwrap_or_default();
    if status_code.len() != 3 || !status_code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(HttpError::InvalidResponse("malformed HTTP status code"));
    }
    let status = status_code
        .parse::<u16>()
        .map_err(|_| HttpError::InvalidResponse("malformed HTTP status code"))?;
    if !(100..=599).contains(&status) {
        return Err(HttpError::InvalidResponse("HTTP status code out of range"));
    }

    if status_end < headers.len() {
        let rest = &headers[status_end + CRLF_BYTES.len()..];
        if let Ok(header_text) = std::str::from_utf8(rest) {
            for line in header_text.split(CRLF) {
                if let Some((name, value)) = line.split_once(':') {
                    if name.trim().eq_ignore_ascii_case(HEADER_TRANSFER_ENCODING)
                        && value
                            .split(',')
                            .any(|token| token.trim().eq_ignore_ascii_case(ENCODING_CHUNKED))
                    {
                        return Err(HttpError::InvalidResponse(
                            "chunked responses are not supported",
                        ));
                    }
                }
            }
        }
    }

    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    #[test]
    fn split_response_parses_valid_responses_and_rejects_malformed_or_oversized_frames() {
        let (status, body) = split_response(
            b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}",
        )
        .unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, br#"{"ok":true}"#);

        let (status, body) = split_response(b"HTTP/1.1 204\r\n\r\n").unwrap();
        assert_eq!(status, 204);
        assert!(body.is_empty());

        let err = decode_response::<serde_json::Value>(
            b"HTTP/1.0 401 Unauthorized\r\nContent-Type: application/json\r\n\r\n{\"error\":{\"code\":\"invalid_session_hash\"}}",
        )
        .unwrap_err();
        assert!(matches!(
            err,
            HttpError::Status { status: 401, ref body }
                if body.contains("invalid_session_hash")
        ));

        for malformed in [
            b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n".as_slice(),
            b"NOT_HTTP 200 OK\r\n\r\n".as_slice(),
            b"HTTP/2.0 200 OK\r\n\r\n".as_slice(),
            b"HTTP/1.0 20 OK\r\n\r\n".as_slice(),
            b"HTTP/1.0 abc OK\r\n\r\n".as_slice(),
            b"HTTP/1.0 099 Low\r\n\r\n".as_slice(),
            b"HTTP/1.0 600 High\r\n\r\n".as_slice(),
            b"HTTP/1.0 200 \xff\r\n\r\n".as_slice(),
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n".as_slice(),
        ] {
            assert!(
                matches!(
                    split_response(malformed),
                    Err(HttpError::InvalidResponse(_))
                ),
                "expected InvalidResponse for {malformed:?}"
            );
        }

        let mut oversized = b"HTTP/1.0 200 OK\r\n\r\n".to_vec();
        oversized.resize(MAX_RESPONSE_BYTES + 1, b'x');
        assert!(matches!(
            split_response(&oversized),
            Err(HttpError::ResponseTooLarge)
        ));
    }

    #[test]
    fn parse_http_origin_normalizes_http_and_rejects_https_and_malformed_addresses() {
        let local = parse_http_origin("  HTTP://LOCALHOST:8080/ ", true).unwrap();
        assert_eq!(local.connect_host(), "localhost");
        assert_eq!(local.host_header(), "localhost:8080");
        assert_eq!(local.origin_string(), "http://localhost:8080");

        let default_port = parse_http_origin("http://Example.Test:80", true).unwrap();
        assert_eq!(default_port.host_header(), "example.test");
        assert_eq!(default_port.origin_string(), "http://example.test");

        let ipv6 = parse_http_origin("http://[::1]:8080/", true).unwrap();
        assert_eq!(ipv6.connect_host(), "::1");
        assert_eq!(ipv6.host_header(), "[::1]:8080");
        assert_eq!(ipv6.origin_string(), "http://[::1]:8080");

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
            "http://127.0.0.1:0",
            "http://127.0.0.1:+80",
            "http://127.0.0.1:",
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
    async fn http_client_rejects_https_and_enforces_response_size_cap() {
        let https_err = HttpClient::new("https://127.0.0.1:8080".into())
            .post_json::<serde_json::Value>("/api/v1/sessions/join-student", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(matches!(https_err, HttpError::UnsupportedScheme));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut body = b"HTTP/1.0 200 OK\r\n\r\n".to_vec();
            body.resize(MAX_RESPONSE_BYTES + 128, b'a');
            let _ = socket.write_all(&body).await;
            let _ = socket.shutdown().await;
        });

        let err = HttpClient::new(format!("http://{addr}"))
            .post_json::<serde_json::Value>("/api/v1/sessions/join-student", &serde_json::json!({}))
            .await
            .unwrap_err();
        assert!(matches!(err, HttpError::ResponseTooLarge), "{err:?}");
        server.await.unwrap();
    }
}
