//! SSE client for streaming remote `DashboardEvent` progress from `roko serve`.
//!
//! Connects to the `/api/events` SSE endpoint and prints each event as one
//! line: on stderr as text ([`super::event_format::format_dashboard_event`]),
//! or on stdout as the event's JSON ([`SseStreamClient::json_lines`]).
//!
//! The SSE protocol is trivially simple: each event is one or more `data:` lines
//! separated by a blank line. We also handle `id:` for reconnection and ignore
//! `:` comment lines (keep-alives).
//!
//! A serve with auth on refuses a request without its credential. The client
//! sends the first credential it was given and, refused (401 or 403), the
//! next, and fails once none is left: a refusal is not retried. A connection
//! that fails or drops is tried again with backoff, `max_retries` times in a
//! row at most.

use std::io::Write as _;
use std::time::Duration;

use futures::StreamExt as _;
use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use roko_core::dashboard_snapshot::DashboardEvent;
use roko_core::obs::LogScrubber;
use roko_core::sse::parse_sse_text;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

use super::event_format::format_dashboard_event;

/// SSE client that streams `DashboardEvent`s from a `roko serve` instance
/// and prints a line per event.
pub struct SseStreamClient {
    /// Base URL of the roko serve instance (e.g. `http://localhost:6677`).
    url: String,
    /// Whether to emit ANSI color codes.
    color: bool,
    /// Print each event as one line of JSON on stdout, rather than as text
    /// on stderr.
    json: bool,
    /// The credentials to send, the first first: the next replaces one the
    /// serve refuses. None: requests carry no credential.
    credentials: Vec<HeaderMap>,
    /// Maximum number of reconnection attempts before giving up.
    max_retries: u32,
    /// Scrubber for redacting secrets from SSE payloads before rendering.
    scrubber: LogScrubber,
}

impl SseStreamClient {
    /// Create a new SSE client pointing at the given `roko serve` base URL.
    pub fn new(url: &str, color: bool) -> Self {
        Self {
            url: url.trim_end_matches('/').to_string(),
            color,
            json: false,
            credentials: Vec::new(),
            max_retries: 3,
            scrubber: LogScrubber::new(),
        }
    }

    /// Send `credentials`, the first first, moving to the next when the
    /// serve refuses one.
    #[must_use]
    pub fn with_credentials(mut self, credentials: Vec<HeaderMap>) -> Self {
        self.credentials = credentials;
        self
    }

    /// With `json`, print each event as one line of JSON on stdout: the
    /// event as the serve sent it, scrubbed.
    #[must_use]
    pub fn json_lines(mut self, json: bool) -> Self {
        self.json = json;
        self
    }

    /// Stream events until cancelled or disconnected (with retries exhausted).
    ///
    /// Returns `Ok(())` on clean cancellation, `Err` when the serve cannot be
    /// reached, refuses every credential, or keeps answering with an error.
    pub async fn stream(&self, cancel: CancellationToken) -> anyhow::Result<()> {
        let client = reqwest::Client::new();
        let mut attempt = 0u32;
        let mut credential = 0usize;
        let mut last_event_id: Option<String> = None;

        loop {
            if cancel.is_cancelled() {
                return Ok(());
            }

            let endpoint = format!("{}/api/events", self.url);
            debug!(url = %endpoint, attempt, "connecting to SSE endpoint");

            let mut req = client.get(&endpoint);
            if let Some(headers) = self.credentials.get(credential) {
                req = req.headers(headers.clone());
            }
            if let Some(ref id) = last_event_id {
                req = req.header("Last-Event-ID", id.as_str());
            }

            let response = match req.send().await {
                Ok(resp) if resp.status().is_success() => {
                    attempt = 0; // Reset on successful connect.
                    resp
                }
                Ok(resp)
                    if matches!(
                        resp.status(),
                        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                    ) =>
                {
                    credential += 1;
                    if credential < self.credentials.len() {
                        debug!(status = %resp.status(), "credential refused; trying the next");
                        continue;
                    }
                    anyhow::bail!(
                        "roko serve at {} refused the event stream: {}",
                        self.url,
                        resp.status()
                    );
                }
                Ok(resp) => {
                    let status = resp.status();
                    warn!(status = %status, "SSE endpoint returned non-success status");
                    attempt += 1;
                    if attempt > self.max_retries {
                        anyhow::bail!(
                            "SSE connection failed after {} retries (last status: {status})",
                            self.max_retries
                        );
                    }
                    let backoff = exponential_backoff(attempt);
                    tokio::select! {
                        _ = tokio::time::sleep(backoff) => continue,
                        _ = cancel.cancelled() => return Ok(()),
                    }
                }
                Err(err) => {
                    warn!(error = %err, "SSE connection error");
                    attempt += 1;
                    if attempt > self.max_retries {
                        return Err(anyhow::Error::new(err).context(format!(
                            "failed to connect to roko serve at {} after {} retries",
                            self.url, self.max_retries
                        )));
                    }
                    let backoff = exponential_backoff(attempt);
                    tokio::select! {
                        _ = tokio::time::sleep(backoff) => continue,
                        _ = cancel.cancelled() => return Ok(()),
                    }
                }
            };

            // Stream the response body as bytes, accumulating complete SSE
            // frames and dispatching them via the shared parser.
            let mut stream = response.bytes_stream();
            let mut buffer = String::new();

            loop {
                let chunk = tokio::select! {
                    chunk = stream.next() => chunk,
                    _ = cancel.cancelled() => return Ok(()),
                };

                let Some(chunk_result) = chunk else {
                    // Stream ended; try reconnecting.
                    debug!("SSE stream ended, will attempt reconnect");
                    break;
                };

                let bytes = match chunk_result {
                    Ok(b) => b,
                    Err(err) => {
                        warn!(error = %err, "SSE read error");
                        break;
                    }
                };

                buffer.push_str(&String::from_utf8_lossy(&bytes));

                // Consume all complete SSE frames (terminated by a blank line)
                // from the buffer, leaving any partial frame for the next chunk.
                while let Some(frame_end) = find_sse_frame_end(&buffer) {
                    let frame_text = buffer[..frame_end].to_string();
                    buffer = buffer[frame_end..].to_string();

                    for frame in parse_sse_text(&frame_text) {
                        if let Some(ref id) = frame.id {
                            last_event_id = Some(id.clone());
                        }
                        self.handle_sse_data(&frame.data);
                    }
                }
            }

            // If we got here, the stream ended. Try reconnecting.
            attempt += 1;
            if attempt > self.max_retries {
                anyhow::bail!(
                    "SSE stream disconnected after {} reconnection attempts",
                    self.max_retries
                );
            }
            let backoff = exponential_backoff(attempt);
            debug!(
                attempt,
                backoff_ms = backoff.as_millis(),
                "reconnecting after stream end"
            );
            tokio::select! {
                _ = tokio::time::sleep(backoff) => {},
                _ = cancel.cancelled() => return Ok(()),
            }
        }
    }

    /// Print the line of one `data:` payload ([`Self::render`]): JSON on
    /// stdout, text on stderr.
    fn handle_sse_data(&self, data: &str) {
        let Some(line) = self.render(data) else {
            return;
        };
        if self.json {
            let _ = writeln!(std::io::stdout().lock(), "{line}");
        } else {
            let _ = writeln!(std::io::stderr().lock(), "{line}");
        }
    }

    /// The line a `data:` payload prints: in JSON mode the event's JSON, on
    /// one line, as the serve sent it (its `ts_millis` kept); else its text
    /// line. `None` for a payload that is no `DashboardEvent` (a keep-alive,
    /// a gap frame) or that the text view leaves out.
    ///
    /// Scrubs secrets from the raw payload before deserialisation so that even
    /// if the server-side scrubbing is bypassed the CLI never renders secrets.
    fn render(&self, data: &str) -> Option<String> {
        let trimmed = data.trim();
        if trimmed.is_empty() {
            return None;
        }
        let scrubbed = self.scrubber.scrub(trimmed);
        let event = match serde_json::from_str::<DashboardEvent>(&scrubbed) {
            Ok(event) => event,
            Err(err) => {
                debug!(error = %err, data = %scrubbed, "failed to parse SSE DashboardEvent");
                return None;
            }
        };
        if self.json {
            return serde_json::from_str::<serde_json::Value>(&scrubbed)
                .ok()
                .map(|value| value.to_string());
        }
        format_dashboard_event(&event, self.color)
    }
}

/// Exponential backoff: 1s, 2s, 4s, capped at 8s.
fn exponential_backoff(attempt: u32) -> Duration {
    let secs = (1u64 << attempt.min(3)).min(8);
    Duration::from_secs(secs)
}

/// Find the byte offset just past the end of the first complete SSE frame
/// (terminated by a blank line `\n\n` or `\r\n\r\n`) in `buf`.
///
/// Returns `None` when no complete frame is available yet.
fn find_sse_frame_end(buf: &str) -> Option<usize> {
    // A blank line is `\n\n` or `\r\n\r\n`; we look for the simpler `\n\n`
    // because `trim_end_matches('\r')` is applied per-line by `str::lines()`.
    buf.find("\n\n").map(|pos| pos + 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use roko_core::sse::parse_sse_text;

    #[test]
    fn parse_single_frame() {
        let input = "id: 1\ndata: {\"type\":\"plan_started\",\"plan_id\":\"p1\"}\n\n";
        let frames = parse_sse_text(input);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].id.as_deref(), Some("1"));
        assert!(frames[0].data.contains("plan_started"));
    }

    #[test]
    fn parse_multiple_frames() {
        let input = concat!(
            "id: 1\n",
            "data: {\"type\":\"plan_started\",\"plan_id\":\"p1\"}\n",
            "\n",
            "id: 2\n",
            "data: {\"type\":\"plan_completed\",\"plan_id\":\"p1\",\"success\":true}\n",
            "\n",
        );
        let frames = parse_sse_text(input);
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].id.as_deref(), Some("1"));
        assert_eq!(frames[1].id.as_deref(), Some("2"));
    }

    #[test]
    fn parse_multiline_data() {
        let input = "data: line1\ndata: line2\n\n";
        let frames = parse_sse_text(input);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].data, "line1\nline2");
    }

    #[test]
    fn parse_ignores_comments() {
        let input = ": keepalive\ndata: {\"type\":\"error\",\"message\":\"oops\"}\n\n";
        let frames = parse_sse_text(input);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].data.contains("error"));
    }

    #[test]
    fn parse_no_id() {
        let input = "data: hello\n\n";
        let frames = parse_sse_text(input);
        assert_eq!(frames.len(), 1);
        assert!(frames[0].id.is_none());
        assert_eq!(frames[0].data, "hello");
    }

    #[test]
    fn parse_invalid_json_prints_nothing() {
        let client = SseStreamClient::new("http://localhost:6677", false);
        assert_eq!(client.render("not valid json"), None);
        assert_eq!(client.render("  "), None);
    }

    #[test]
    fn parse_valid_event_formats() {
        let client = SseStreamClient::new("http://localhost:6677", false);
        let line = client
            .render(r#"{"type":"plan_started","plan_id":"test-plan"}"#)
            .expect("a plan's start prints a line");
        assert!(line.contains("[test-plan]"), "{line}");
        assert!(line.contains("Plan started"), "{line}");
    }

    #[test]
    fn exponential_backoff_values() {
        assert_eq!(exponential_backoff(0), Duration::from_secs(1));
        assert_eq!(exponential_backoff(1), Duration::from_secs(2));
        assert_eq!(exponential_backoff(2), Duration::from_secs(4));
        assert_eq!(exponential_backoff(3), Duration::from_secs(8));
        assert_eq!(exponential_backoff(4), Duration::from_secs(8)); // capped
        assert_eq!(exponential_backoff(100), Duration::from_secs(8)); // capped
    }

    #[test]
    fn parse_bulk_event_filtered() {
        let client = SseStreamClient::new("http://localhost:6677", false);
        let bulk = r#"{"type":"cascade_router_updated","snapshot_json":"{}"}"#;
        // The payload is an event, which prints nothing.
        assert!(serde_json::from_str::<DashboardEvent>(bulk).is_ok());
        assert_eq!(client.render(bulk), None);
    }

    /// A stand-in serve: it answers every request with `status` and no body,
    /// and records each request's `authorization` header, lowercased.
    async fn answering_serve(
        status: &'static str,
    ) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = std::sync::Arc::clone(&seen);
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buf = [0u8; 1024];
                while !request.windows(4).any(|end| end == b"\r\n\r\n") {
                    match socket.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => request.extend_from_slice(&buf[..n]),
                    }
                }
                let request = String::from_utf8_lossy(&request).to_lowercase();
                let auth = request
                    .lines()
                    .find_map(|line| line.strip_prefix("authorization: "))
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                record.lock().unwrap().push(auth);
                let answer =
                    format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        (url, seen)
    }

    fn bearer(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        let value = format!("Bearer {token}").parse().unwrap();
        headers.insert(reqwest::header::AUTHORIZATION, value);
        headers
    }

    /// CLI-06: a serve that refuses every credential ends the stream with an
    /// error that says so, at once: each credential is sent in turn, and a
    /// refusal is not retried.
    #[tokio::test]
    async fn refused_credentials_end_the_stream_with_an_error() {
        let (url, seen) = answering_serve("401 Unauthorized").await;
        let client = SseStreamClient::new(&url, false)
            .with_credentials(vec![bearer("first"), bearer("second")]);
        let started = std::time::Instant::now();

        let error = client.stream(CancellationToken::new()).await.unwrap_err();

        let message = format!("{error:#}");
        assert!(
            message.contains(&format!("roko serve at {url} refused")),
            "{message}"
        );
        assert!(message.contains("401"), "{message}");
        assert_eq!(*seen.lock().unwrap(), ["bearer first", "bearer second"]);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a refusal was retried"
        );
    }

    /// CLI-06: a serve that cannot be reached is an error that names it,
    /// which `main` prints with its hint, not a line in the log.
    #[tokio::test]
    async fn an_unreachable_serve_is_an_error_naming_it() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}");
        let mut client = SseStreamClient::new(&url, false);
        client.max_retries = 0;

        let error = client.stream(CancellationToken::new()).await.unwrap_err();

        let message = format!("{error:#}");
        assert!(
            message.contains(&format!("failed to connect to roko serve at {url}")),
            "{message}"
        );
    }

    /// CLI-06: in JSON mode an event is one line of JSON with the serve's
    /// own fields kept (`ts_millis`); in text mode it is the formatted line;
    /// a keep-alive prints nothing.
    #[test]
    fn json_mode_prints_each_event_as_one_line() {
        let frame = "{\"type\":\"plan_started\",\"plan_id\":\"p1\",\n\"ts_millis\":7}";
        let json = SseStreamClient::new("http://127.0.0.1:9", false).json_lines(true);

        let line = json.render(frame).expect("a line");
        assert!(!line.contains('\n'), "{line}");
        let value: serde_json::Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["type"], "plan_started");
        assert_eq!(value["ts_millis"], 7);
        assert_eq!(json.render("{}"), None);

        let text = SseStreamClient::new("http://127.0.0.1:9", false);
        let shown = text.render(frame).expect("a text line");
        assert!(shown.contains("p1"), "{shown}");
        assert!(
            serde_json::from_str::<serde_json::Value>(&shown).is_err(),
            "{shown}"
        );
    }
}
