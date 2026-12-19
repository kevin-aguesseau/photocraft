//! The OpenAI Responses API: the request body, the streamed reply and its errors.
//!
//! The reply's final state comes from its `response.completed` event, which carries the whole
//! response (every output item and the token usage); `response.output_text.delta` events are only
//! used to show the text as it arrives. Requests use `store: false` and send the conversation's
//! items every time, with the reasoning items' encrypted content, so OpenAI keeps no conversation.

use std::io::Read as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::time::Duration;

use serde_json::{Value, json};

use crate::sse;

/// The Responses API endpoint (override for tests: `PHOTOCRAFT_ASSISTANT_ENDPOINT`).
pub const DEFAULT_ENDPOINT: &str = "https://api.openai.com/v1/responses";

/// Token counts of one reply (reasoning tokens are counted in `output`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
}

impl Usage {
    pub fn add(&mut self, o: Usage) {
        self.input = self.input.saturating_add(o.input);
        self.cached = self.cached.saturating_add(o.cached);
        self.output = self.output.saturating_add(o.output);
    }

    fn of(v: &Value) -> Usage {
        let n = |v: &Value| v.as_u64().unwrap_or(0);
        Usage { input: n(&v["input_tokens"]), cached: n(&v["input_tokens_details"]["cached_tokens"]), output: n(&v["output_tokens"]) }
    }
}

/// One finished reply: its output items (messages, function calls, reasoning) and usage.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    pub output: Vec<Value>,
    pub usage: Usage,
}

/// Why a request failed, worded for the person using the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ApiError {
    NoKey,
    Auth,
    RateLimited(String),
    Server(u16),
    Http {
        status: u16,
        message: String,
    },
    Network(String),
    /// The image model's safety rules turned the request down.
    Blocked,
    Cancelled,
    Protocol(String),
    Failed(String),
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ApiError::NoKey => write!(f, "Add your OpenAI API key in the Assistant panel's settings first."),
            ApiError::Auth => write!(f, "OpenAI didn't accept the API key. Check it in the Assistant panel's settings."),
            ApiError::RateLimited(m) => write!(f, "OpenAI is limiting requests right now (or the account is out of credit): {m}"),
            ApiError::Server(s) => write!(f, "OpenAI had a problem (HTTP {s}). Try again in a moment."),
            ApiError::Http { status, message } => write!(f, "OpenAI refused the request (HTTP {status}): {message}"),
            ApiError::Network(e) => write!(f, "Couldn't reach OpenAI: {e}"),
            ApiError::Blocked => write!(f, "OpenAI's safety rules blocked this picture. Describe it differently."),
            ApiError::Cancelled => write!(f, "Stopped."),
            ApiError::Protocol(e) => write!(f, "Unexpected reply from OpenAI: {e}"),
            ApiError::Failed(e) => write!(f, "OpenAI couldn't finish the reply: {e}"),
        }
    }
}

/// Something that sends a request body and streams the reply back.
pub trait Transport: Send {
    /// Send `body`; call `on_text` with each piece of reply text as it arrives.
    fn respond(&mut self, body: &Value, on_text: &mut dyn FnMut(&str), cancel: &AtomicBool) -> Result<Reply, ApiError>;
}

/// The request body for one model call. The instructions go first in `input`, as a developer
/// message: from GPT-6.2 on, the API puts the top-level `instructions` field after the input, where
/// prompt caching can't reuse it.
pub fn request_body(model: &str, instructions: &str, input: &[Value], tools: &[Value]) -> Value {
    let mut items = Vec::with_capacity(input.len().saturating_add(1));
    items.push(json!({"role": "developer", "content": [{"type": "input_text", "text": instructions}]}));
    items.extend_from_slice(input);
    json!({
        "model": model,
        "input": items,
        "tools": tools,
        "tool_choice": "auto",
        "parallel_tool_calls": true,
        "reasoning": {"effort": "medium"},
        "store": false,
        "include": ["reasoning.encrypted_content"],
        "stream": true,
    })
}

/// Longest silence accepted while the model thinks, writes or paints: a picture comes in one piece.
const STALL: Duration = Duration::from_secs(300);
/// How often a waiting request looks at the Stop button.
const POLL: Duration = Duration::from_millis(100);
/// Most bytes of an error reply kept.
const MAX_ERROR_BODY: usize = 64 * 1024;
/// Most bytes of a picture's reply.
const MAX_PICTURE: usize = 64 * 1024 * 1024;

/// HTTPS to the Responses API. The key is only ever put in the `Authorization` header and is
/// scrubbed from any error text.
#[derive(Clone)]
pub struct HttpTransport {
    agent: ureq::Agent,
    url: String,
    key: String,
}

/// Whether `url` is plain http to this computer.
fn loopback(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    let host = match authority.rsplit_once(':') {
        Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => authority,
    };
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

impl HttpTransport {
    /// The default endpoint, or `PHOTOCRAFT_ASSISTANT_ENDPOINT` (plain `http://` only to this
    /// computer, so the key never crosses the network unencrypted).
    pub fn new(key: String) -> Result<HttpTransport, ApiError> {
        let endpoint = std::env::var("PHOTOCRAFT_ASSISTANT_ENDPOINT").ok().filter(|e| !e.trim().is_empty());
        Self::with_endpoint(endpoint.as_deref().unwrap_or(DEFAULT_ENDPOINT), key)
    }

    pub fn with_endpoint(endpoint: &str, key: String) -> Result<HttpTransport, ApiError> {
        if key.trim().is_empty() {
            return Err(ApiError::NoKey);
        }
        let local = loopback(endpoint);
        if !local && !endpoint.starts_with("https://") {
            return Err(ApiError::Network("the endpoint must use https, or be on this computer".into()));
        }
        let config = ureq::Agent::config_builder();
        // A request to this computer never goes through an environment proxy.
        let config = if local { config.proxy(None) } else { config };
        let config = config
            .https_only(!local)
            .user_agent("PhotoCraft")
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_per_read(Some(STALL))
            .build();
        Ok(HttpTransport { agent: ureq::Agent::new_with_config(config), url: endpoint.to_string(), key })
    }

    fn scrub(&self, s: &str) -> String {
        if self.key.len() >= 8 { s.replace(&self.key, "***") } else { s.to_string() }
    }
}

impl std::fmt::Debug for HttpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "HttpTransport({})", self.url)
    }
}

/// An error of its own for a status and body, where [`status_error`] would say the wrong thing.
pub(crate) type Refusal = fn(u16, &[u8]) -> Option<ApiError>;

/// What the thread that owns the connection sends back.
enum Chunk {
    Status(u16),
    Data(Vec<u8>),
    Failed(String),
    End,
}

/// Sends the request and reads the reply on its own thread, so Stop answers at once although the
/// client's reads block. It ends when the reply does, or when nobody listens any more.
fn fetch(agent: &ureq::Agent, url: &str, key: &str, body: &[u8], tx: &SyncSender<Chunk>) {
    let sent = agent
        .post(url)
        .header("Authorization", format!("Bearer {key}"))
        .header("Accept", "text/event-stream, application/json")
        .header("Content-Type", "application/json")
        .send(body);
    let reply = match sent {
        Ok(r) => r,
        Err(e) => {
            let _ = tx.send(Chunk::Failed(e.to_string()));
            return;
        }
    };
    if tx.send(Chunk::Status(reply.status().as_u16())).is_err() {
        return;
    }
    let mut reader = reply.into_body().into_reader();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let chunk = match reader.read(&mut buf) {
            Ok(0) => Chunk::End,
            Ok(n) => Chunk::Data(buf.get(..n).unwrap_or_default().to_vec()),
            Err(e) => Chunk::Failed(e.to_string()),
        };
        let last = !matches!(chunk, Chunk::Data(_));
        if tx.send(chunk).is_err() || last {
            return;
        }
    }
}

/// The next chunk, or `Cancelled` as soon as the person stops the turn.
fn next_chunk(rx: &Receiver<Chunk>, cancel: &AtomicBool) -> Result<Chunk, ApiError> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ApiError::Cancelled);
        }
        match rx.recv_timeout(POLL) {
            Ok(Chunk::Failed(e)) => return Err(ApiError::Network(e)),
            Ok(c) => return Ok(c),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(Chunk::End),
        }
    }
}

/// The `error.message` of an error body, else its first 300 characters.
fn error_message(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_else(|| text.chars().take(300).collect())
}

/// Map an HTTP error status and body to an [`ApiError`].
pub fn status_error(status: u16, body: &[u8]) -> ApiError {
    let message = error_message(body);
    match status {
        401 | 403 => ApiError::Auth,
        429 => ApiError::RateLimited(message),
        500..=599 => ApiError::Server(status),
        _ => ApiError::Http { status, message },
    }
}

/// Reads a reply's SSE stream: text deltas to `on_text`, the final response from
/// `response.completed` (or `response.incomplete`), failures as errors.
#[derive(Default)]
pub struct ReplyReader {
    parser: sse::Parser,
    done: Option<Reply>,
}

impl ReplyReader {
    pub fn feed(&mut self, bytes: &[u8], on_text: &mut dyn FnMut(&str)) -> Result<(), ApiError> {
        for ev in self.parser.feed(bytes).map_err(ApiError::Protocol)? {
            if ev.data.trim() == "[DONE]" {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(&ev.data) else {
                return Err(ApiError::Protocol("an event that isn't JSON".into()));
            };
            let kind = v["type"].as_str().or(ev.event.as_deref()).unwrap_or_default();
            match kind {
                "response.output_text.delta" => {
                    if let Some(d) = v["delta"].as_str() {
                        on_text(d);
                    }
                }
                "response.completed" | "response.incomplete" => {
                    let r = &v["response"];
                    let output = r["output"].as_array().cloned().unwrap_or_default();
                    self.done = Some(Reply { output, usage: Usage::of(&r["usage"]) });
                }
                "response.failed" => {
                    let m = v["response"]["error"]["message"].as_str().unwrap_or("unknown error");
                    return Err(ApiError::Failed(m.to_string()));
                }
                "error" => {
                    let m = v["message"].as_str().or(v["error"]["message"].as_str()).unwrap_or("unknown error");
                    return Err(ApiError::Failed(m.to_string()));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn finish(self) -> Result<Reply, ApiError> {
        self.done.ok_or_else(|| ApiError::Protocol("the reply ended before it was complete".into()))
    }
}

impl HttpTransport {
    /// Send `body` to `url` and wait for the reply to start; a reply that isn't 200 is an error,
    /// worded by `refusal` where it knows better.
    fn send(&self, url: String, body: &Value, refusal: Refusal, cancel: &AtomicBool) -> Result<Receiver<Chunk>, ApiError> {
        let bytes = serde_json::to_vec(body).map_err(|e| ApiError::Protocol(e.to_string()))?;
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let (agent, key) = (self.agent.clone(), self.key.clone());
        std::thread::Builder::new()
            .name("assistant-http".into())
            .spawn(move || fetch(&agent, &url, &key, &bytes, &tx))
            .map_err(|e| ApiError::Network(e.to_string()))?;
        match next_chunk(&rx, cancel).map_err(|e| self.scrubbed(e))? {
            Chunk::Status(200) => Ok(rx),
            Chunk::Status(status) => Err(self.refused(status, &rx, refusal, cancel)),
            _ => Err(ApiError::Protocol("no reply".into())),
        }
    }

    /// Send `body` to `path`, beside the Responses endpoint, and read the whole reply.
    pub(crate) fn exchange(&self, path: &str, body: &Value, refusal: Refusal, cancel: &AtomicBool) -> Result<Vec<u8>, ApiError> {
        let base = self.url.rsplit_once('/').map_or(self.url.as_str(), |(base, _)| base);
        let rx = self.send(format!("{base}/{path}"), body, refusal, cancel)?;
        let mut reply = Vec::new();
        while let Chunk::Data(d) = next_chunk(&rx, cancel).map_err(|e| self.scrubbed(e))? {
            if reply.len().saturating_add(d.len()) > MAX_PICTURE {
                return Err(ApiError::Protocol("the reply is too large".into()));
            }
            reply.extend_from_slice(&d);
        }
        Ok(reply)
    }

    /// The error of a reply that isn't 200, from its body.
    fn refused(&self, status: u16, rx: &Receiver<Chunk>, refusal: Refusal, cancel: &AtomicBool) -> ApiError {
        let mut body = Vec::new();
        while body.len() < MAX_ERROR_BODY {
            match next_chunk(rx, cancel) {
                Ok(Chunk::Data(d)) => body.extend_from_slice(&d),
                Err(ApiError::Cancelled) => return ApiError::Cancelled,
                _ => break,
            }
        }
        self.scrubbed(refusal(status, &body).unwrap_or_else(|| status_error(status, &body)))
    }

    fn scrubbed(&self, e: ApiError) -> ApiError {
        match e {
            ApiError::Http { status, message } => ApiError::Http { status, message: self.scrub(&message) },
            ApiError::RateLimited(m) => ApiError::RateLimited(self.scrub(&m)),
            ApiError::Failed(m) => ApiError::Failed(self.scrub(&m)),
            ApiError::Network(m) => ApiError::Network(self.scrub(&m)),
            e => e,
        }
    }
}

impl Transport for HttpTransport {
    fn respond(&mut self, body: &Value, on_text: &mut dyn FnMut(&str), cancel: &AtomicBool) -> Result<Reply, ApiError> {
        let rx = self.send(self.url.clone(), body, |_, _| None, cancel)?;
        let mut reader = ReplyReader::default();
        while let Chunk::Data(d) = next_chunk(&rx, cancel).map_err(|e| self.scrubbed(e))? {
            reader.feed(&d, on_text).map_err(|e| self.scrubbed(e))?;
        }
        reader.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sse(events: &[Value]) -> String {
        events.iter().map(|e| format!("event: {}\ndata: {}\n\n", e["type"].as_str().unwrap_or(""), e)).collect()
    }

    #[test]
    fn reads_text_deltas_and_the_completed_response() {
        let stream = sse(&[
            json!({"type": "response.created", "response": {"id": "r1"}}),
            json!({"type": "response.output_text.delta", "delta": "Hel"}),
            json!({"type": "response.output_text.delta", "delta": "lo"}),
            json!({"type": "response.completed", "response": {"output": [{"type": "message", "content": [{"type": "output_text", "text": "Hello"}]}],
                "usage": {"input_tokens": 100, "input_tokens_details": {"cached_tokens": 40}, "output_tokens": 7}}}),
        ]);
        let mut r = ReplyReader::default();
        let mut text = String::new();
        // in awkward chunks
        for chunk in stream.as_bytes().chunks(5) {
            r.feed(chunk, &mut |t| text.push_str(t)).unwrap();
        }
        let reply = r.finish().unwrap();
        assert_eq!(text, "Hello");
        assert_eq!(reply.output.len(), 1);
        assert_eq!(reply.usage, Usage { input: 100, cached: 40, output: 7 });
    }

    #[test]
    fn failures_and_truncated_streams_are_errors() {
        let mut r = ReplyReader::default();
        let e = r.feed(sse(&[json!({"type": "response.failed", "response": {"error": {"message": "boom"}}})]).as_bytes(), &mut |_| {}).unwrap_err();
        assert_eq!(e, ApiError::Failed("boom".into()));
        let mut r = ReplyReader::default();
        r.feed(sse(&[json!({"type": "response.output_text.delta", "delta": "x"})]).as_bytes(), &mut |_| {}).unwrap();
        assert!(matches!(r.finish(), Err(ApiError::Protocol(_))));
        let mut r = ReplyReader::default();
        assert!(matches!(r.feed(b"data: {not json\n\n", &mut |_| {}), Err(ApiError::Protocol(_))));
    }

    #[test]
    fn http_statuses_map_to_readable_errors() {
        assert_eq!(status_error(401, b"{}"), ApiError::Auth);
        assert_eq!(status_error(429, br#"{"error":{"message":"slow down"}}"#), ApiError::RateLimited("slow down".into()));
        assert_eq!(status_error(503, b""), ApiError::Server(503));
        assert_eq!(status_error(400, br#"{"error":{"message":"bad tool"}}"#), ApiError::Http { status: 400, message: "bad tool".into() });
        assert!(ApiError::Auth.to_string().contains("API key"));
    }

    #[test]
    fn keys_stay_out_of_errors_and_debug_output() {
        let t = HttpTransport::with_endpoint("https://api.example.com/v1/responses", "sk-secret-123456".into()).unwrap();
        assert_eq!(t.scrub("Incorrect API key provided: sk-secret-123456."), "Incorrect API key provided: ***.");
        assert!(!format!("{t:?}").contains("sk-secret"));
    }

    #[test]
    fn endpoints_must_be_https_unless_local_and_a_key_is_needed() {
        assert!(HttpTransport::with_endpoint("http://api.example.com/v1/responses", "k".into()).is_err());
        assert!(HttpTransport::with_endpoint("http://127.0.0.1:9/v1/responses", "k".into()).is_ok());
        for disguised in ["http://127.0.0.1@evil.example/v1", "http://localhost.evil.example/v1", "http://127.0.0.1:80@evil.example/"] {
            assert!(HttpTransport::with_endpoint(disguised, "k".into()).is_err(), "{disguised}");
        }
        assert_eq!(HttpTransport::with_endpoint(DEFAULT_ENDPOINT, " ".into()).unwrap_err(), ApiError::NoKey);
    }

    /// A server on this computer that answers one request with `reply`, then holds the connection open for `hold`.
    fn serve(reply: String, hold: Duration) -> String {
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/v1/responses", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(reply.as_bytes());
            let _ = stream.flush();
            std::thread::sleep(hold);
        });
        url
    }

    #[test]
    fn a_reply_streams_over_http_and_an_error_never_shows_the_key() {
        let done = sse(&[
            json!({"type": "response.output_text.delta", "delta": "Hi"}),
            json!({"type": "response.completed", "response": {"output": [{"type": "message"}], "usage": {"input_tokens": 3}}}),
        ]);
        let http = |status: &str, body: &str| format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        let url = serve(http("200 OK", &done), Duration::ZERO);
        let mut text = String::new();
        let mut t = HttpTransport::with_endpoint(&url, "sk-secret-123456".into()).unwrap();
        let reply = t.respond(&json!({}), &mut |d| text.push_str(d), &AtomicBool::new(false)).unwrap();
        assert_eq!((text.as_str(), reply.usage.input), ("Hi", 3));

        let url = serve(http("400 Bad Request", r#"{"error":{"message":"bad key sk-secret-123456"}}"#), Duration::ZERO);
        let mut t = HttpTransport::with_endpoint(&url, "sk-secret-123456".into()).unwrap();
        let e = t.respond(&json!({}), &mut |_| {}, &AtomicBool::new(false)).unwrap_err();
        assert_eq!(e, ApiError::Http { status: 400, message: "bad key ***".into() });
    }

    #[test]
    fn stop_ends_a_request_the_server_never_answers() {
        let url = serve(String::new(), Duration::from_secs(20));
        let mut t = HttpTransport::with_endpoint(&url, "sk-secret-123456".into()).unwrap();
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            stop.store(true, Ordering::Relaxed);
        });
        // Well before the server gives up: the request doesn't wait for its blocked read.
        assert_eq!(t.respond(&json!({}), &mut |_| {}, &cancel).unwrap_err(), ApiError::Cancelled);
    }

    #[test]
    fn the_body_keeps_nothing_on_the_server() {
        let b = request_body("gpt-6.2-sol", "be nice", &[json!({"role": "user", "content": "hi"})], &[]);
        assert_eq!(b["store"], false);
        assert_eq!(b["stream"], true);
        assert_eq!(b["include"][0], "reasoning.encrypted_content");
    }

    #[test]
    fn the_instructions_are_the_first_input_item_so_they_can_be_cached() {
        let b = request_body("gpt-6.2-sol", "be nice", &[json!({"role": "user", "content": "hi"})], &[]);
        assert!(b.get("instructions").is_none());
        assert_eq!(b["input"][0]["role"], "developer");
        assert_eq!(b["input"][0]["content"][0]["text"], "be nice");
        assert_eq!(b["input"][1]["content"], "hi");
    }
}
