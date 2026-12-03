//! HTTP transport abstraction with a reqwest implementation and a mock for tests.

use crate::network::cancel::CancellationToken;
use std::collections::HashMap;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;

/// HTTP methods used by the deliberately narrow API surface. `POST` is only
/// for read-only GraphQL queries; `PUT`/`DELETE` are only constructed by the
/// repository Starring adapter. No method is automatically replayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
}

/// A prepared outbound request. Headers are owned strings; the GitHub layer is
/// responsible for injecting Authorization only for trusted hosts.
///
/// `Debug` is hand-written and redacts credential-bearing headers. The
/// `Authorization` value is stored as a plain header string, so the redaction in
/// [`crate::auth::token::Pat`] alone would not stop it leaking through a derived
/// `Debug` in a log line, panic message or test assertion.
#[derive(Clone)]
pub struct HttpRequest {
    pub method: HttpMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// Optional request body. Used only by read-only GraphQL POST queries. It is
    /// never printed by `Debug`: variables may carry data that must not reach
    /// logs.
    pub body: Option<String>,
}

/// Headers whose values must never appear in diagnostics.
const SENSITIVE_HEADERS: &[&str] = &["authorization", "proxy-authorization", "cookie"];

fn redact_header_value(name: &str, value: &str) -> String {
    if SENSITIVE_HEADERS
        .iter()
        .any(|sensitive| name.eq_ignore_ascii_case(sensitive))
    {
        "<redacted>".to_string()
    } else {
        value.to_string()
    }
}

impl std::fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let headers: Vec<(&str, String)> = self
            .headers
            .iter()
            .map(|(name, value)| (name.as_str(), redact_header_value(name, value)))
            .collect();
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &self.url)
            .field("headers", &headers)
            // Presence only: the body may embed GraphQL variables with data
            // that should not appear in logs, panics or test output.
            .field("body", &self.body.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl HttpRequest {
    pub fn get(url: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Get,
            url: url.into(),
            headers: Vec::new(),
            body: None,
        }
    }

    /// A read-only POST (GraphQL query). There is deliberately no way to build
    /// a mutation: this layer only ever sends a caller-supplied body to the
    /// GraphQL endpoint, and the transport never auto-replays it.
    pub fn post(url: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Post,
            url: url.into(),
            headers: Vec::new(),
            body: Some(body.into()),
        }
    }

    /// An empty-body PUT, used only for the fixed Starring endpoint.
    pub fn put(url: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Put,
            url: url.into(),
            headers: Vec::new(),
            body: None,
        }
    }

    /// An empty-body DELETE, used only for the fixed Starring endpoint.
    pub fn delete(url: impl Into<String>) -> Self {
        Self {
            method: HttpMethod::Delete,
            url: url.into(),
            headers: Vec::new(),
            body: None,
        }
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

/// Rate-limit snapshot parsed from response headers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RateLimitHeaders {
    pub limit: Option<u32>,
    pub remaining: Option<u32>,
    pub reset: Option<u64>,
    pub retry_after: Option<u32>,
    pub resource: Option<String>,
}

/// A received HTTP response. Headers are lower-cased for case-insensitive lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

/// A bounded binary representation. Used by image blob reads only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpBytesResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}
impl HttpBytesResponse {
    fn into_text(self) -> Result<HttpResponse, TransportError> {
        Ok(HttpResponse {
            status: self.status,
            headers: self.headers,
            body: String::from_utf8(self.body).map_err(|_| TransportError::Network {
                message: "HTTP JSON body is not UTF-8".into(),
            })?,
        })
    }
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub(crate) fn prohibits_storage(&self) -> bool {
        self.headers
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case("cache-control"))
            .flat_map(|(_, value)| value.split(','))
            .any(|directive| {
                directive
                    .split('=')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .eq_ignore_ascii_case("no-store")
            })
    }

    pub fn rate_limit(&self) -> RateLimitHeaders {
        RateLimitHeaders {
            limit: self
                .header("x-ratelimit-limit")
                .and_then(|v| v.parse().ok()),
            remaining: self
                .header("x-ratelimit-remaining")
                .and_then(|v| v.parse().ok()),
            reset: self
                .header("x-ratelimit-reset")
                .and_then(|v| v.parse().ok()),
            retry_after: self.header("retry-after").and_then(|v| v.parse().ok()),
            resource: self.header("x-ratelimit-resource").map(|s| s.to_string()),
        }
    }
}

#[derive(Debug, Clone, Error, PartialEq, Eq)]
pub enum TransportError {
    #[error("network error: {message}")]
    Network { message: String },
    /// The request exceeded the configured timeout. Carries the duration that
    /// was actually configured so callers/UI do not have to report "0s".
    #[error("request timed out after {seconds}s")]
    Timeout { seconds: u32 },
    #[error("request cancelled")]
    Cancelled,
    #[error("HTTP response exceeds {limit} bytes")]
    ResponseTooLarge { limit: usize },
    #[error("transport does not support bounded reads")]
    BoundedReadUnsupported,
}

/// Trait-object-friendly transport. The returned future is `Send` so it can be
/// driven by the background executor.
pub trait Transport: Send + Sync {
    fn execute_bytes_bounded<'a>(
        &'a self,
        _request: HttpRequest,
        _cancel: CancellationToken,
        _max_body_bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<HttpBytesResponse, TransportError>> + Send + 'a>> {
        Box::pin(async { Err(TransportError::BoundedReadUnsupported) })
    }

    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>>;

    /// Fail closed by default: an existing/custom transport must explicitly
    /// implement a receive-time bound. Falling back to `execute` would buffer
    /// an unbounded body before inspecting its size.
    fn execute_bounded<'a>(
        &'a self,
        _request: HttpRequest,
        _cancel: CancellationToken,
        _max_body_bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async { Err(TransportError::BoundedReadUnsupported) })
    }
}

/// reqwest-backed production transport.
///
/// Redirects are **not** followed by reqwest (`Policy::none`). We follow them
/// manually and only when the target keeps the same scheme and host as the
/// original request, so an `Authorization` header can never be forwarded to a
/// different origin or downgraded from HTTPS to HTTP.
pub struct ReqwestTransport {
    client: reqwest::Client,
    timeout: Duration,
    max_redirects: usize,
    bounded_reads_supported: bool,
}

impl ReqwestTransport {
    pub fn new(timeout: Duration) -> Result<Self, TransportError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| TransportError::Network {
                message: e.to_string(),
            })?;
        Ok(Self {
            client,
            timeout,
            max_redirects: 5,
            bounded_reads_supported: true,
        })
    }

    /// Legacy injection path. A supplied client's redirect policy cannot be
    /// inspected, so bounded reads require `new` and fail closed on this path.
    pub fn with_client(client: reqwest::Client, timeout: Duration) -> Self {
        Self {
            client,
            timeout,
            max_redirects: 5,
            bounded_reads_supported: false,
        }
    }
}

impl ReqwestTransport {
    /// The configured timeout expressed in whole seconds, rounded **up**.
    ///
    /// Rounding up guarantees a configured timeout never surfaces as `0s`: a
    /// 600 ms timeout reports 1 s rather than claiming the request timed out
    /// "after 0s".
    fn timeout_seconds(&self) -> u32 {
        let millis = self.timeout.as_millis();
        let seconds = millis.div_ceil(1000);
        u32::try_from(seconds).unwrap_or(u32::MAX)
    }
}

impl ReqwestTransport {
    fn execute_with_limit<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: Option<usize>,
    ) -> Pin<Box<dyn Future<Output = Result<HttpBytesResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            // Deterministic early exit: an already-cancelled request must not
            // open a connection at all.
            if cancel.is_cancelled() {
                return Err(TransportError::Cancelled);
            }
            if max_body_bytes.is_some() && !self.bounded_reads_supported {
                return Err(TransportError::BoundedReadUnsupported);
            }
            let origin = Origin::parse(&request.url);
            let mut url = request.url.clone();
            let mut redirects = 0usize;

            loop {
                let method = match request.method {
                    HttpMethod::Get => reqwest::Method::GET,
                    HttpMethod::Post => reqwest::Method::POST,
                    HttpMethod::Put => reqwest::Method::PUT,
                    HttpMethod::Delete => reqwest::Method::DELETE,
                };
                let mut builder = self.client.request(method, &url).timeout(self.timeout);
                for (name, value) in &request.headers {
                    builder = builder.header(name.as_str(), value.as_str());
                }
                // Re-attach the body on every hop so the method/body semantics
                // are preserved. POST redirects are never followed (below), so
                // this body only ever goes to the original trusted origin.
                if let Some(body) = &request.body {
                    builder = builder.body(body.clone());
                }

                let send = builder.send();
                let mut response = tokio::select! {
                    r = send => r.map_err(|e| {
                        // Cancellation is reported as `Cancelled` even if tearing
                        // the request down also surfaces a connect/IO error. The
                        // caller asked to stop, so that is the meaningful result.
                        if cancel.is_cancelled() {
                            TransportError::Cancelled
                        } else if e.is_timeout() {
                            TransportError::Timeout {
                                seconds: self.timeout_seconds(),
                            }
                        } else {
                            TransportError::Network { message: e.without_url().to_string() }
                        }
                    })?,
                    _ = cancel.clone().cancelled() => return Err(TransportError::Cancelled),
                };

                let status = response.status().as_u16();
                let mut headers = Vec::new();
                for (name, value) in response.headers() {
                    if let Ok(v) = value.to_str() {
                        headers.push((name.as_str().to_lowercase(), v.to_string()));
                    }
                }

                if (300..400).contains(&status) {
                    // Conservative non-GET rule: never follow a redirect for a
                    // GraphQL query or a Star/Unstar write. A 301/302/303 could
                    // silently turn the method into GET, while 307/308 would
                    // re-send the original operation. Surface the 3xx so the
                    // caller rejects it; GET keeps same-origin follow behaviour.
                    if request.method != HttpMethod::Get {
                        return Ok(HttpBytesResponse {
                            status,
                            headers,
                            body: Vec::new(),
                        });
                    }
                    let location = headers
                        .iter()
                        .find(|(k, _)| k == "location")
                        .map(|(_, v)| v.clone());
                    if let Some(location) = location {
                        let next = match Origin::resolve(&url, &location) {
                            Some(next) => next,
                            None => {
                                return Ok(HttpBytesResponse {
                                    status,
                                    headers,
                                    body: Vec::new(),
                                });
                            }
                        };
                        if redirects >= self.max_redirects || Origin::parse(&next) != origin {
                            // Do not follow cross-origin / downgraded / looping
                            // redirects: return the 3xx so the caller rejects it
                            // rather than leaking the credential.
                            return Ok(HttpBytesResponse {
                                status,
                                headers,
                                body: Vec::new(),
                            });
                        }
                        redirects += 1;
                        url = next;
                        continue;
                    }
                }

                if let Some(limit) = max_body_bytes {
                    // Content-Length is only an early rejection hint. Always
                    // count actual chunks, including errors and chunked bodies.
                    if response
                        .content_length()
                        .is_some_and(|size| size > limit as u64)
                    {
                        return Err(TransportError::ResponseTooLarge { limit });
                    }
                    let mut bytes = Vec::new();
                    loop {
                        let chunk = tokio::select! {
                            biased;
                            _ = cancel.clone().cancelled() => return Err(TransportError::Cancelled),
                            chunk = response.chunk() => chunk.map_err(|e| {
                                if cancel.is_cancelled() {
                                    TransportError::Cancelled
                                } else if e.is_timeout() {
                                    TransportError::Timeout { seconds: self.timeout_seconds() }
                                } else {
                                    TransportError::Network { message: e.without_url().to_string() }
                                }
                            })?,
                        };
                        let Some(chunk) = chunk else { break };
                        if chunk.len() > limit.saturating_sub(bytes.len()) {
                            return Err(TransportError::ResponseTooLarge { limit });
                        }
                        bytes.reserve_exact(chunk.len());
                        bytes.extend_from_slice(&chunk);
                    }
                    return Ok(HttpBytesResponse {
                        status,
                        headers,
                        body: bytes,
                    });
                }

                // Cancellation must cover the body read too, not just the
                // header phase: a large or stalled body would otherwise keep
                // running until the request timeout even after the caller
                // cancelled.
                let body = tokio::select! {
                    body = response.text() => body.map_err(|e| {
                        if cancel.is_cancelled() {
                            TransportError::Cancelled
                        } else if e.is_timeout() {
                            // Body-phase timeouts must stay typed: the header
                            // phase already reports `Timeout`, and callers must
                            // not see a body stall as a generic network error.
                            TransportError::Timeout {
                                seconds: self.timeout_seconds(),
                            }
                        } else {
                            TransportError::Network { message: e.to_string() }
                        }
                    })?,
                    _ = cancel.clone().cancelled() => return Err(TransportError::Cancelled),
                };
                return Ok(HttpBytesResponse {
                    status,
                    headers,
                    body: body.into_bytes(),
                });
            }
        })
    }
}

impl Transport for ReqwestTransport {
    fn execute_bytes_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<HttpBytesResponse, TransportError>> + Send + 'a>> {
        self.execute_with_limit(request, cancel, Some(max_body_bytes))
    }

    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            self.execute_with_limit(request, cancel, None)
                .await?
                .into_text()
        })
    }

    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            self.execute_with_limit(request, cancel, Some(max_body_bytes))
                .await?
                .into_text()
        })
    }
}

/// Scheme + host + port tuple used to decide whether a redirect stays on the
/// same origin.
///
/// Both the current URL and the `Location` target are parsed with
/// [`reqwest::Url`] — the same standards-compliant parser reqwest uses to make
/// the actual connection — and `Location` is resolved against the current URL
/// with the standard join algorithm. A hand-rolled parser disagrees with reqwest
/// on inputs such as `https://evil.example\@api.github.com/steal` (WHATWG treats
/// `\` as a path separator for special schemes, so the real host is
/// `evil.example`), which would let the Authorization header be re-applied to a
/// foreign host on redirect.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Origin {
    scheme: String,
    host: String,
    port: Option<u16>,
}

impl Origin {
    fn parse(url: &str) -> Option<Self> {
        Self::from_url(&reqwest::Url::parse(url).ok()?)
    }

    fn from_url(url: &reqwest::Url) -> Option<Self> {
        Some(Self {
            scheme: url.scheme().to_string(),
            host: url.host_str()?.to_string(),
            port: url.port_or_known_default(),
        })
    }

    /// Resolve a `Location` header against the current URL using the standard
    /// URL join algorithm. Returns `None` when the location cannot be parsed,
    /// in which case the redirect is not followed.
    fn resolve(current: &str, location: &str) -> Option<String> {
        let base = reqwest::Url::parse(current).ok()?;
        let joined = base.join(location).ok()?;
        Some(joined.to_string())
    }
}

/// Type alias for shared transports.
pub type SharedTransport = Arc<dyn Transport>;

/// Scripted mock transport for tests. Each call consumes the next programmed
/// response. It records requests so tests can assert Authorization injection and
/// redirect handling without any real network.
pub struct MockTransport {
    responses: tokio::sync::Mutex<Vec<MockResponse>>,
    recorded: tokio::sync::Mutex<Vec<HttpRequest>>,
}

pub type MockResponse = Result<HttpResponse, MockFailure>;

#[derive(Debug, Clone)]
pub enum MockFailure {
    Timeout,
    Network(String),
}

impl MockTransport {
    pub fn new() -> Self {
        Self {
            responses: tokio::sync::Mutex::new(Vec::new()),
            recorded: tokio::sync::Mutex::new(Vec::new()),
        }
    }

    pub async fn enqueue(&self, response: MockResponse) {
        self.responses.lock().await.push(response);
    }

    pub async fn enqueue_many(&self, responses: Vec<MockResponse>) {
        self.responses.lock().await.extend(responses);
    }

    pub async fn recorded(&self) -> Vec<(String, Vec<(String, String)>)> {
        self.recorded
            .lock()
            .await
            .iter()
            .map(|r| (r.url.clone(), r.headers.clone()))
            .collect()
    }

    /// Full recorded requests, including method and body, for tests that verify
    /// the exact GraphQL POST encoding.
    pub async fn recorded_requests(&self) -> Vec<HttpRequest> {
        self.recorded.lock().await.clone()
    }

    async fn next_response(&self) -> Option<MockResponse> {
        self.responses.lock().await.pop()
    }

    /// Responses are consumed FIFO from the front (index 0).
    async fn next_response_fifo(&self) -> Option<MockResponse> {
        let mut guard = self.responses.lock().await;
        if guard.is_empty() {
            None
        } else {
            Some(guard.remove(0))
        }
    }
}

impl Transport for MockTransport {
    fn execute_bounded<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
        max_body_bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            let response = self.execute(request, cancel).await?;
            if response.body.len() > max_body_bytes {
                return Err(TransportError::ResponseTooLarge {
                    limit: max_body_bytes,
                });
            }
            Ok(response)
        })
    }

    fn execute<'a>(
        &'a self,
        request: HttpRequest,
        cancel: CancellationToken,
    ) -> Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>> {
        Box::pin(async move {
            // Deterministic: an already-cancelled request fails without
            // consuming a scripted response, matching the real transport (which
            // returns before opening a connection). This also keeps scripted
            // response ordering stable across runs.
            if cancel.is_cancelled() {
                self.recorded.lock().await.push(request);
                return Err(TransportError::Cancelled);
            }

            self.recorded.lock().await.push(request.clone());
            let programmed = self.next_response_fifo().await;
            tokio::select! {
                biased;
                _ = cancel.clone().cancelled() => Err(TransportError::Cancelled),
                _ = tokio::time::sleep(Duration::from_millis(0)) => {
                    match programmed {
                        None => Err(TransportError::Network { message: "no mock response queued".to_string() }),
                        Some(Ok(resp)) => Ok(resp),
                        Some(Err(MockFailure::Timeout)) => Err(TransportError::Timeout { seconds: 0 }),
                        Some(Err(MockFailure::Network(m))) => Err(TransportError::Network { message: m }),
                    }
                }
            }
        })
    }
}

/// Helper used by tests that need a simple JSON body.
pub fn json_response(status: u16, body: &str) -> HttpResponse {
    HttpResponse {
        status,
        headers: vec![
            ("content-type".to_string(), "application/json".to_string()),
            ("x-ratelimit-limit".to_string(), "5000".to_string()),
            ("x-ratelimit-remaining".to_string(), "4999".to_string()),
        ],
        body: body.to_string(),
    }
}

/// Header-map helper for constructing responses in tests.
pub fn headers(map: HashMap<&str, &str>) -> Vec<(String, String)> {
    map.into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

#[cfg(test)]
mod bounded_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::test_server::{LocalHttpServer, ScriptedResponse};

    fn json_user() -> String {
        serde_json::json!({
            "id": 4242,
            "login": "localmock",
            "avatar_url": "https://example.invalid/a.png",
            "html_url": "https://example.invalid/localmock"
        })
        .to_string()
    }

    /// Real socket round-trip against a localhost mock. Confirms the production
    /// reqwest transport sends the fixed headers, the Authorization header and
    /// reads a JSON body without touching GitHub.
    #[tokio::test]
    async fn real_localhost_request_carries_authorization() {
        let server = LocalHttpServer::start(vec![ScriptedResponse::json(200, &json_user())]);
        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");

        let base = server.base_url().to_string();
        let client = crate::github::client::GitHubClient::new(
            crate::github::client::GitHubConfig {
                base_url: base.clone(),
                ..Default::default()
            },
            Arc::new(crate::network::transport::MockTransport::new()),
        );
        let pat = crate::auth::token::Pat::from_str("ghp_local_mock_token");
        let request = client.build_get("user", &pat);

        let response = transport
            .execute(request, CancellationToken::default())
            .await
            .expect("request should succeed");
        assert_eq!(response.status, 200);
        let parsed: serde_json::Value = serde_json::from_str(&response.body).expect("json");
        assert_eq!(parsed["id"], 4242);

        let recorded = server.recorded();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0].header("authorization"),
            Some("Bearer ghp_local_mock_token")
        );
        assert_eq!(
            recorded[0].header("user-agent"),
            Some("githux/0.1 (+https://github.com/nocpiun/githux)")
        );
        assert_eq!(
            recorded[0].header("x-github-api-version"),
            Some("2022-11-28")
        );
        assert_eq!(
            recorded[0].header("accept"),
            Some("application/vnd.github+json")
        );
    }

    /// Regression: `HttpRequest`'s Debug must redact credential headers. The
    /// Authorization value is a plain header string, so a derived Debug would
    /// print the PAT in logs, panics and test assertions.
    #[test]
    fn request_debug_redacts_credentials() {
        let request = HttpRequest::get("https://api.github.com/user")
            .with_header("Authorization", "Bearer ghp_debug_leak_canary")
            .with_header("User-Agent", "githux/test")
            .with_header("Cookie", "session=secret-cookie-value");

        let rendered = format!("{request:?}");
        assert!(
            !rendered.contains("ghp_debug_leak_canary"),
            "Debug must not print the Authorization value: {rendered}"
        );
        assert!(
            !rendered.contains("secret-cookie-value"),
            "Debug must not print cookie values: {rendered}"
        );
        // Non-sensitive headers stay visible for debugging.
        assert!(rendered.contains("githux/test"));
        assert!(rendered.contains("api.github.com"));
        assert!(rendered.contains("<redacted>"));
    }

    /// Real socket round-trip: a same-origin redirect is followed and the
    /// credential stays on the trusted origin.
    #[tokio::test]
    async fn same_origin_redirect_is_followed() {
        let server = LocalHttpServer::start(vec![
            ScriptedResponse::json(301, "{}").with_header("Location", "/user/repos"),
            ScriptedResponse::json(200, "[]"),
        ]);
        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
        let request = HttpRequest::get(format!("{}user", server.base_url()))
            .with_header("Authorization", "Bearer ghp_local_mock_token");

        let response = transport
            .execute(request, CancellationToken::default())
            .await
            .expect("request should succeed");
        assert_eq!(response.status, 200);
        let recorded = server.recorded();
        assert_eq!(recorded.len(), 2);
        // Credential is still injected on the second same-origin hop.
        assert_eq!(
            recorded[1].header("authorization"),
            Some("Bearer ghp_local_mock_token")
        );
    }

    /// Real socket round-trip: a POST is sent with its method and JSON body.
    #[tokio::test]
    async fn post_request_carries_method_and_body() {
        let server = LocalHttpServer::start(vec![ScriptedResponse::json(200, "{}")]);
        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
        let request = HttpRequest::post(
            format!("{}graphql", server.base_url()),
            r#"{"query":"{viewer{login}}"}"#,
        )
        .with_header("Content-Type", "application/json")
        .with_header("Authorization", "Bearer ghp_local_mock_token");

        let response = transport
            .execute(request, CancellationToken::default())
            .await
            .expect("request");
        assert_eq!(response.status, 200);
        let recorded = server.recorded();
        assert_eq!(recorded.len(), 1);
        assert!(recorded[0].request_line.starts_with("POST /graphql"));
        assert_eq!(recorded[0].body, r#"{"query":"{viewer{login}}"}"#);
        assert_eq!(recorded[0].header("content-type"), Some("application/json"));
        assert_eq!(
            recorded[0].header("authorization"),
            Some("Bearer ghp_local_mock_token")
        );
    }

    /// A bounded POST response is rejected at receive time, before the body is
    /// buffered.
    #[tokio::test]
    async fn bounded_post_response_is_rejected_over_the_limit() {
        let server = LocalHttpServer::start(vec![ScriptedResponse::json(200, "0123456789")]);
        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
        let request = HttpRequest::post(format!("{}graphql", server.base_url()), "{}");
        let result = transport
            .execute_bounded(request, CancellationToken::default(), 4)
            .await;
        assert_eq!(result, Err(TransportError::ResponseTooLarge { limit: 4 }));
    }

    /// A POST that never receives a response is classified as a timeout with
    /// the configured duration.
    #[tokio::test]
    async fn post_timeout_is_classified() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = std::thread::spawn(move || {
            let _keep = listener.accept();
            std::thread::sleep(Duration::from_secs(3));
        });

        let transport = ReqwestTransport::new(Duration::from_millis(600)).expect("client");
        let result = transport
            .execute(
                HttpRequest::post(format!("http://{addr}/graphql"), "{}"),
                CancellationToken::default(),
            )
            .await;
        assert_eq!(result, Err(TransportError::Timeout { seconds: 1 }));
        let _ = handle.join();
    }

    /// Conservative GraphQL rule: a POST redirect is never followed, even on
    /// the same origin, so the query body cannot be re-sent.
    #[tokio::test]
    async fn post_redirect_is_not_followed_even_same_origin() {
        let server = LocalHttpServer::start(vec![
            ScriptedResponse::json(307, "").with_header("Location", "/graphql-elsewhere"),
        ]);
        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
        let request = HttpRequest::post(
            format!("{}graphql", server.base_url()),
            r#"{"query":"{viewer{login}}"}"#,
        );
        let response = transport
            .execute(request, CancellationToken::default())
            .await
            .expect("transport returns the 3xx");
        assert_eq!(response.status, 307);
        let recorded = server.recorded();
        assert_eq!(recorded.len(), 1, "the redirect must not be followed");
        assert!(recorded[0].request_line.starts_with("POST /graphql"));
    }

    /// Star/Unstar writes reach localhost with their exact method and no body;
    /// neither same-origin nor cross-origin redirects are followed.
    #[tokio::test]
    async fn starring_write_methods_and_redirect_policy() {
        for (request, expected) in [
            (HttpRequest::put("unused"), "PUT"),
            (HttpRequest::delete("unused"), "DELETE"),
        ] {
            let server = LocalHttpServer::start(vec![
                ScriptedResponse::json(307, "redirect must not be followed")
                    .with_header("Location", "/user/starred/octo/ledger"),
            ]);
            let mut request = request;
            request.url = format!("{}user/starred/octo/ledger", server.base_url());
            request = request.with_header("Authorization", "Bearer ghp_star_secret");
            let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
            let response = transport
                .execute_bounded(request, CancellationToken::default(), 16 * 1024)
                .await
                .expect("write response");
            assert_eq!(response.status, 307, "a write redirect is never followed");
            assert_eq!(server.recorded().len(), 1);
            assert!(
                server.recorded()[0]
                    .request_line
                    .starts_with(&format!("{expected} /user/starred/octo/ledger"))
            );
            assert!(server.recorded()[0].body.is_empty());
        }
    }

    /// A cross-origin POST redirect target is never contacted, so neither the
    /// credential nor the query body can leak.
    #[tokio::test]
    async fn cross_origin_post_redirect_is_not_followed() {
        let target = LocalHttpServer::start(vec![ScriptedResponse::json(200, "stolen")]);
        let server = LocalHttpServer::start(vec![
            ScriptedResponse::json(302, "").with_header("Location", target.base_url()),
        ]);
        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
        let request = HttpRequest::post(format!("{}graphql", server.base_url()), "{}")
            .with_header("Authorization", "Bearer ghp_post_secret");
        let response = transport
            .execute(request, CancellationToken::default())
            .await
            .expect("transport returns the 3xx");
        assert_eq!(response.status, 302);
        assert_eq!(server.recorded().len(), 1);
        assert!(target.recorded().is_empty());
        // Let the target's drop wake-up exit without consuming a fixture.
        target.script(vec![]);
    }

    /// A cancelled POST does not open a connection at all.
    #[tokio::test]
    async fn cancelled_post_does_not_open_a_connection() {
        let server = LocalHttpServer::start(vec![]);
        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
        let (cancel, source) = CancellationToken::new();
        source.cancel();
        let result = transport
            .execute(
                HttpRequest::post(format!("{}graphql", server.base_url()), "{}"),
                cancel,
            )
            .await;
        assert_eq!(result, Err(TransportError::Cancelled));
        assert!(server.recorded().is_empty());
    }

    /// Real socket round-trip: a cross-origin redirect is NOT followed. The 3xx
    /// is surfaced so the GitHub layer rejects it instead of leaking the token.
    #[tokio::test]
    async fn cross_origin_redirect_is_not_followed() {
        let server = LocalHttpServer::start(vec![
            ScriptedResponse::json(302, "{}")
                .with_header("Location", "http://127.0.0.1:1/other-host"),
        ]);
        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
        let request = HttpRequest::get(format!("{}user", server.base_url()))
            .with_header("Authorization", "Bearer ghp_local_mock_token");

        let response = transport
            .execute(request, CancellationToken::default())
            .await
            .expect("transport returns the 3xx");
        assert_eq!(response.status, 302);
        // Only the original request was made; we never hit the redirect target.
        assert_eq!(server.recorded().len(), 1);
    }

    /// Regression: a crafted absolute `Location` must not be able to smuggle the
    /// credential to another host. WHATWG parses
    /// `https://evil.example\\@api.github.com/steal` with host `evil.example`
    /// (the backslash is a path separator for special schemes), while a naive
    /// "host is after the last @" split reads `api.github.com`. Because the
    /// origin comparison now uses `reqwest::Url`, this redirect is not followed
    /// and the PAT is not re-sent.
    #[tokio::test]
    async fn redirect_with_backslash_does_not_forward_credentials() {
        // A first "server" on a trusted-looking origin that answers with a
        // hostile Location header. The redirect target is never contacted.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (hits_tx, hits_rx) = std::sync::mpsc::channel::<usize>();

        let handle = std::thread::spawn(move || {
            let mut hits = 0usize;
            // Only accept the first connection; nothing may follow.
            if let Ok((mut stream, _)) = listener.accept() {
                hits += 1;
                use std::io::Write;
                let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone"));
                loop {
                    let mut line = String::new();
                    if std::io::BufRead::read_line(&mut reader, &mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let done = line == "\r\n" || line == "\n";
                    if done {
                        break;
                    }
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 302 Found\r\nLocation: https://evil.example\\@api.github.com/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
                let _ = stream.flush();
                // Detect whether anything connects again in the next moment.
                listener.set_nonblocking(true).ok();
                let deadline = std::time::Instant::now() + Duration::from_millis(400);
                while std::time::Instant::now() < deadline {
                    match listener.accept() {
                        Ok(_) => hits += 1,
                        Err(_) => std::thread::sleep(Duration::from_millis(10)),
                    }
                }
            }
            let _ = hits_tx.send(hits);
        });

        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
        let base = format!("http://{addr}/");
        let client = crate::github::client::GitHubClient::new(
            crate::github::client::GitHubConfig {
                base_url: base,
                ..Default::default()
            },
            Arc::new(MockTransport::new()),
        );
        let pat = crate::auth::token::Pat::from_str("ghp_redirect_secret");
        let request = client.build_get("user", &pat);

        let response = transport
            .execute(request, CancellationToken::default())
            .await
            .expect("transport returns the 3xx");
        // The 3xx is surfaced rather than followed.
        assert_eq!(response.status, 302);
        // Only the original request was made; the hostile host was never hit.
        let hits = hits_rx.recv_timeout(Duration::from_secs(5)).expect("hits");
        assert_eq!(hits, 1, "redirect must not be followed to a foreign host");
        let _ = handle.join();
    }

    /// Unit-level guard for the same rule: origin comparison uses the same URL
    /// parser as reqwest, including backslash normalization and default ports.
    #[test]
    fn origin_comparison_uses_reqwest_url_semantics() {
        let current = "https://api.github.com/user";
        let origin = Origin::parse(current).expect("origin");

        // Same origin: relative and absolute forms that truly stay on the host.
        for same in [
            "https://api.github.com/login",
            "https://api.github.com:443/login",
            "/user/repos",
            "repos?page=2",
        ] {
            let next = Origin::resolve(current, same).expect("resolve");
            assert_eq!(
                Origin::parse(&next),
                Some(origin.clone()),
                "{same} should stay on the same origin (resolved {next})"
            );
        }

        // Hostile or genuinely different origins.
        for hostile in [
            "https://evil.example\\@api.github.com/steal",
            "https://evil.example/steal",
            "http://api.github.com/user",
            "https://api.github.com:8443/user",
            "https://api.github.com.evil.example/user",
        ] {
            let resolved = Origin::resolve(current, hostile).expect("resolve");
            assert_ne!(
                Origin::parse(&resolved),
                Some(origin.clone()),
                "{hostile} must not compare equal to the original origin (resolved {resolved})"
            );
        }
    }

    /// Real socket round-trip: server-side failure is classified from headers.
    #[tokio::test]
    async fn rate_limited_response_is_classified() {
        let server = LocalHttpServer::start(vec![
            ScriptedResponse::json(403, r#"{"message":"API rate limit exceeded"}"#)
                .with_header("X-RateLimit-Remaining", "0")
                .with_header("X-RateLimit-Reset", "1700000000")
                .with_header("Retry-After", "120"),
        ]);
        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
        let request = HttpRequest::get(format!("{}user", server.base_url()));
        let response = transport
            .execute(request, CancellationToken::default())
            .await
            .expect("transport ok");

        let err = crate::github::error::classify_status(&response).expect("must classify");
        match err {
            crate::domain::GitHubError::RateLimited { retry } => {
                assert_eq!(retry.seconds, Some(120));
                assert_eq!(retry.kind, crate::domain::error::RateLimitKind::Primary);
            }
            other => panic!("expected RateLimited, got {other:?}"),
        }
        let snapshot = response.rate_limit();
        assert_eq!(snapshot.remaining, Some(0));
        assert_eq!(snapshot.reset, Some(1_700_000_000));
    }

    /// Real socket round-trip: SSO partial-results header is detected on a 200.
    #[tokio::test]
    async fn sso_header_parsed_from_real_response() {
        let server = LocalHttpServer::start(vec![
            ScriptedResponse::json(200, "[]")
                .with_header("X-GitHub-SSO", "partial-results; organizations=acme"),
        ]);
        let transport = ReqwestTransport::new(Duration::from_secs(5)).expect("client");
        let request = HttpRequest::get(format!("{}user/repos", server.base_url()));
        let response = transport
            .execute(request, CancellationToken::default())
            .await
            .expect("transport ok");
        assert_eq!(
            crate::github::headers::parse_sso_header(response.header("x-github-sso")),
            Some(vec!["acme".to_string()])
        );
    }

    /// Real socket round-trip: cancellation stops the request without waiting
    /// for the server, and an independent request still completes.
    #[tokio::test]
    async fn cancelled_request_does_not_affect_independent_request() {
        let server = LocalHttpServer::start(vec![ScriptedResponse::json(200, "[]")]);
        let transport = Arc::new(ReqwestTransport::new(Duration::from_secs(5)).expect("client"));
        let url = format!("{}user", server.base_url());

        let (cancel, source) = CancellationToken::new();
        source.cancel();
        let cancelled = transport
            .clone()
            .execute(HttpRequest::get(&url), cancel)
            .await;
        assert_eq!(cancelled, Err(TransportError::Cancelled));

        let ok = transport
            .execute(HttpRequest::get(&url), CancellationToken::default())
            .await
            .expect("independent request succeeds");
        assert_eq!(ok.status, 200);
    }

    /// Real socket round-trip: timeout classification.
    #[tokio::test]
    async fn timeout_is_classified() {
        // A server that accepts but never answers drives the client timeout.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = std::thread::spawn(move || {
            let _keep = listener.accept();
            // Hold the connection well past the client timeout so the failure is
            // a timeout rather than a dropped connection.
            std::thread::sleep(Duration::from_secs(3));
        });

        let transport = ReqwestTransport::new(Duration::from_millis(600)).expect("client");
        let response = transport
            .execute(
                HttpRequest::get(format!("http://{addr}/user")),
                CancellationToken::default(),
            )
            .await;
        assert_eq!(
            response,
            Err(TransportError::Timeout { seconds: 1 }),
            "a 600ms timeout must be reported as at least 1s, never 0s"
        );
        let _ = handle.join();
    }

    /// Regression: a timeout that expires while reading the body must stay a
    /// typed `Timeout`, and must report the **configured** duration rather than
    /// zero.
    #[tokio::test]
    async fn body_phase_timeout_is_typed_and_reports_the_configured_duration() {
        use std::io::Write;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone"));
                loop {
                    let mut line = String::new();
                    if std::io::BufRead::read_line(&mut reader, &mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let done = line == "\r\n" || line == "\n";
                    if done {
                        break;
                    }
                }
                // Headers promise a body, then the body stalls forever.
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 100\r\nConnection: close\r\n\r\n[",
                );
                let _ = stream.flush();
                std::thread::sleep(Duration::from_secs(10));
            }
        });

        // 1 second so the reported value is a real, non-zero duration.
        let transport = ReqwestTransport::new(Duration::from_secs(1)).expect("client");
        let outcome = transport
            .execute(
                HttpRequest::get(format!("http://{addr}/user")),
                CancellationToken::default(),
            )
            .await;
        assert_eq!(
            outcome,
            Err(TransportError::Timeout { seconds: 1 }),
            "body-phase timeout must be Timeout with the configured duration"
        );
        drop(handle);
    }

    /// Regression: cancelling after the headers arrive but *while the body is
    /// still streaming* must stop the read. A server that sends headers with a
    /// large `Content-Length` and then stalls drives this path.
    ///
    /// Deterministic: the server signals over a channel once the headers are on
    /// the wire, and only then does the test cancel, so the cancel lands in the
    /// body-read phase rather than racing the connect.
    #[tokio::test]
    async fn cancellation_stops_a_stalled_body_read() {
        use std::io::Write;

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (headers_sent_tx, headers_sent_rx) = std::sync::mpsc::channel::<()>();

        let handle = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                // Read the request head first, like a real HTTP/1.1 server, so
                // the client is not racing a response that arrives before it has
                // finished writing the request.
                let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone stream"));
                let mut request_head = String::new();
                loop {
                    let mut line = String::new();
                    if std::io::BufRead::read_line(&mut reader, &mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let done = line == "\r\n" || line == "\n";
                    request_head.push_str(&line);
                    if done {
                        break;
                    }
                }
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 1000000\r\nConnection: close\r\n\r\n[",
                );
                let _ = stream.flush();
                // Tell the test the headers are on the wire and the body is
                // stalled, then hold the connection open.
                let _ = headers_sent_tx.send(());
                std::thread::sleep(Duration::from_secs(10));
            }
        });

        let transport = ReqwestTransport::new(Duration::from_secs(30)).expect("client");
        let (cancel, source) = CancellationToken::new();

        let request = tokio::spawn(async move {
            transport
                .execute(HttpRequest::get(format!("http://{addr}/user")), cancel)
                .await
        });

        // Wait until the server has actually written the headers, so the client
        // is blocked on the body, then cancel.
        tokio::task::spawn_blocking(move || headers_sent_rx.recv())
            .await
            .expect("join")
            .expect("headers sent signal");
        source.cancel();

        let outcome = tokio::time::timeout(Duration::from_secs(5), request)
            .await
            .expect("cancellation must resolve well before the request timeout")
            .expect("join request task");
        assert_eq!(outcome, Err(TransportError::Cancelled));

        // The server thread sleeps for 10s; detach it (it holds no shared state).
        drop(handle);
    }
}
