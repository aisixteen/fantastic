//! MOCK MODEL SERVERS — one per provider, loopback only, NO model (#779, the Rust twin of
//! `e2e/mocks/`): a scripted, recording HTTP server an AI provider agent's record can name
//! as its `endpoint`.
//!
//! ```ignore
//! let m = Mock::start(Provider::Vllm, "mock-model").await?;   // url …/v1
//! m.reply(&["hello"]);             // the next pass answers this text
//! m.error(500, None, Some(1));     // the next pass answers HTTP 500
//! m.error(503, None, None);        // every pass, until `m.clear_error()`
//! m.require_key(Some("sk-1"));     // a request without it: the provider's 401
//! m.set_prompt_tokens(1234);       // the usage every pass reports (default 100)
//! m.set_completion_tokens(Some(56)); // default: len(answer) / 4, at least 1
//! ```
//!
//! Every switch is per mock and takes effect on the next request. A pass with no queued
//! reply answers [`DONE`] (a `done` call), so an agent's loop always ends. What each
//! provider serves beyond its pass path (the probes a backend makes when its record leaves a
//! field to the server): vLLM `GET /v1/models` and `/metrics`, ollama `GET /api/tags`,
//! anthropic `GET /v1/models/<model>`, responses none. Any other path is recorded and
//! answered 404. A vLLM answer starting with [`vllm::CUT`] streams the rest and ends
//! `finish_reason: length`.
//!
//! One module per provider ([`vllm`], [`ollama`], [`responses`], [`anthropic`]); the
//! transport is [`httpd`].

pub mod httpd;
pub mod mcp;

mod anthropic;
mod ollama;
mod responses;
pub mod vllm;

use crate::Result;
use httpd::{Conn, Handled, Request as HttpRequest, Server};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

/// What a pass with nothing queued answers: a `done` call.
pub const DONE: &str = r#"<call name="done"></call>"#;

/// The provider a mock plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// vLLM (OpenAI-compatible chat) over SSE.
    Vllm,
    /// vLLM with its thought channel: `<think>T</think>A` streams T as `reasoning_content`.
    VllmThinking,
    /// ollama native, newline-delimited JSON.
    Ollama,
    /// OpenAI Responses over SSE.
    Responses,
    /// Anthropic Messages over SSE.
    Anthropic,
}

/// What a recorded request was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A pass (the provider's pass path, answered).
    Pass,
    /// A GET the backend makes to read the server.
    Probe,
    /// Refused for a missing or wrong key.
    Refused,
    /// Anything else (answered 404).
    Other,
}

/// One recorded request.
#[derive(Debug, Clone)]
pub struct Request {
    /// The HTTP method.
    pub method: String,
    /// The path, without a query.
    pub path: String,
    /// The headers, names lowercased.
    pub headers: HashMap<String, String>,
    /// The body as JSON (`None` when it was none or not JSON).
    pub body: Option<Value>,
    /// The raw body.
    pub raw: Vec<u8>,
    /// The key the request carried.
    pub key: Option<String>,
    /// What it was.
    pub kind: Kind,
    /// The status it was answered with (0 until answered).
    pub answered: u16,
    /// The text a pass answered.
    pub reply: Option<String>,
}

impl Request {
    /// The pass body, as the mock itself reads it (`{}` when it was not a map).
    #[must_use]
    pub fn body_or_empty(&self) -> Value {
        match &self.body {
            Some(b) if b.is_object() => b.clone(),
            _ => json!({}),
        }
    }
}

/// What a mock is made with beyond its provider and model.
#[derive(Debug, Clone)]
pub struct Opts {
    /// The context window it serves (vllm `max_model_len`, anthropic `max_input_tokens`).
    pub context_window: u64,
    /// Anthropic's `max_tokens`.
    pub max_tokens: u64,
    /// vllm's KV slots.
    pub kv_slots: u64,
    /// vllm's KV block size.
    pub block_size: u64,
    /// Report a prompt a quarter of the request's characters, not the fixed count (vllm).
    pub sized: bool,
    /// How long a pass takes to answer: a model thinks for seconds, and a script that
    /// loops at wire speed floods the kernel with passes before a drive loop's poll can
    /// cut it. Zero answers at once.
    pub pace: std::time::Duration,
    /// A SLOW STREAM: the time between the frames of one pass's stream (zero sends them
    /// at once). With `frame_chars` it makes a long generation a probe can cancel
    /// mid-stream.
    pub gap: std::time::Duration,
    /// The characters per content frame of a vllm answer (0 = two halves).
    pub frame_chars: usize,
}

impl Default for Opts {
    fn default() -> Self {
        Self { context_window: 262_144, max_tokens: 262_144, kv_slots: 4, block_size: 16, sized: false, pace: std::time::Duration::ZERO, gap: std::time::Duration::ZERO, frame_chars: 0 }
    }
}

/// `responder(request body) -> Some(text)` answers a pass before the queue; `None` falls
/// through to the queue.
pub type Responder = Arc<dyn Fn(&Value) -> Option<String> + Send + Sync>;

struct Fail {
    status: u16,
    body: Option<Value>,
    left: Option<u32>,
}

#[derive(Default)]
struct State {
    requests: Vec<Request>,
    replies: VecDeque<String>,
    error: Option<Fail>,
    key: Option<String>,
    responder: Option<Responder>,
    prompt_tokens: u64,
    completion_tokens: Option<u64>,
}

pub(crate) struct Inner {
    provider: Provider,
    model: String,
    opts: Opts,
    created: u64,
    request_id: String,
    state: Mutex<State>,
}

/// What a pass answers: the content type and the frames.
pub(crate) struct Wire {
    content_type: &'static str,
    chunks: Vec<Vec<u8>>,
}

/// What a probe answers.
pub(crate) enum Probed {
    Json(u16, Value),
    Text(u16, String),
}

/// A running mock server.
pub struct Mock {
    inner: Arc<Inner>,
    server: Server,
}

impl Mock {
    /// Start a mock of `provider` serving `model`, on a free port.
    ///
    /// # Errors
    /// A port that cannot be bound.
    pub async fn start(provider: Provider, model: &str) -> Result<Self> {
        Self::start_with(provider, model, Opts::default()).await
    }

    /// [`Mock::start`] with options.
    ///
    /// # Errors
    /// A port that cannot be bound.
    pub async fn start_with(provider: Provider, model: &str, opts: Opts) -> Result<Self> {
        let inner = Arc::new(Inner {
            provider,
            model: model.to_string(),
            opts,
            created: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
            request_id: format!("req_mock{}", hex(16)),
            state: Mutex::new(State { prompt_tokens: 100, ..State::default() }),
        });
        let i2 = inner.clone();
        let server = Server::start(None, move |req, conn| -> Handled {
            let i = i2.clone();
            Box::pin(async move { handle(&i, req, conn).await })
        })
        .await?;
        Ok(Self { inner, server })
    }

    /// The vLLM mock.
    ///
    /// # Errors
    /// A port that cannot be bound.
    pub async fn vllm(model: &str) -> Result<Self> {
        Self::start(Provider::Vllm, model).await
    }

    /// The vLLM mock with a thought channel.
    ///
    /// # Errors
    /// A port that cannot be bound.
    pub async fn thinking(model: &str) -> Result<Self> {
        Self::start(Provider::VllmThinking, model).await
    }

    /// The anthropic mock.
    ///
    /// # Errors
    /// A port that cannot be bound.
    pub async fn anthropic(model: &str) -> Result<Self> {
        Self::start(Provider::Anthropic, model).await
    }

    fn st(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().expect("mock state")
    }

    // ── switches ────────────────────────────────────────────────────────────
    /// Queue answer texts, one per pass, in order.
    pub fn reply(&self, texts: &[&str]) -> &Self {
        self.st().replies.extend(texts.iter().map(|t| (*t).to_string()));
        self
    }

    /// [`Mock::reply`] for owned texts.
    pub fn reply_all<I: IntoIterator<Item = String>>(&self, texts: I) -> &Self {
        self.st().replies.extend(texts);
        self
    }

    /// The next `times` passes answer HTTP `status` (`None` = every pass until
    /// [`Mock::clear_error`]). `body` replaces the provider's error body.
    pub fn error(&self, status: u16, body: Option<Value>, times: Option<u32>) -> &Self {
        self.st().error = Some(Fail { status, body, left: times });
        self
    }

    /// Clear the standing error.
    pub fn clear_error(&self) -> &Self {
        self.st().error = None;
        self
    }

    /// Refuse (the provider's 401) every request — pass and probe — that does not carry
    /// `key`. `None` accepts any request.
    pub fn require_key(&self, key: Option<&str>) -> &Self {
        self.st().key = key.map(str::to_string);
        self
    }

    /// Forget the recorded requests and the queued replies.
    pub fn clear(&self) -> &Self {
        let mut s = self.st();
        s.requests.clear();
        s.replies.clear();
        drop(s);
        self
    }

    /// Answer passes by `f(request body)` before the queue.
    pub fn set_responder(&self, f: impl Fn(&Value) -> Option<String> + Send + Sync + 'static) -> &Self {
        self.st().responder = Some(Arc::new(f));
        self
    }

    /// Drop the responder.
    pub fn clear_responder(&self) -> &Self {
        self.st().responder = None;
        self
    }

    /// The prompt-token usage every pass reports (default 100).
    pub fn set_prompt_tokens(&self, n: u64) -> &Self {
        self.st().prompt_tokens = n;
        self
    }

    /// The completion-token usage every pass reports (default: `len(answer) / 4`, at least 1).
    pub fn set_completion_tokens(&self, n: Option<u64>) -> &Self {
        self.st().completion_tokens = n;
        self
    }

    // ── reading ─────────────────────────────────────────────────────────────
    /// What the AI record names as `endpoint`.
    #[must_use]
    pub fn url(&self) -> String {
        let path = match self.inner.provider {
            Provider::Vllm | Provider::VllmThinking => "/v1",
            Provider::Ollama => "",
            Provider::Responses => "/v1/responses",
            Provider::Anthropic => "/v1/messages",
        };
        format!("http://127.0.0.1:{}{path}", self.server.port)
    }

    /// `127.0.0.1:<port>` — what a credential ref pins its key to.
    #[must_use]
    pub fn host(&self) -> String {
        format!("127.0.0.1:{}", self.server.port)
    }

    /// The port.
    #[must_use]
    pub fn port(&self) -> u16 {
        self.server.port
    }

    /// The model it serves.
    #[must_use]
    pub fn model(&self) -> &str {
        &self.inner.model
    }

    /// Every request so far.
    #[must_use]
    pub fn requests(&self) -> Vec<Request> {
        self.st().requests.clone()
    }

    /// The pass requests alone (no probes, no 404s).
    #[must_use]
    pub fn passes(&self) -> Vec<Request> {
        self.st().requests.iter().filter(|r| r.kind == Kind::Pass).cloned().collect()
    }

    /// How many passes so far.
    #[must_use]
    pub fn pass_count(&self) -> usize {
        self.st().requests.iter().filter(|r| r.kind == Kind::Pass).count()
    }

    /// The key each request carried (`None` = none).
    #[must_use]
    pub fn keys(&self) -> Vec<Option<String>> {
        self.st().requests.iter().map(|r| r.key.clone()).collect()
    }

    /// Stop serving.
    pub fn stop(&self) {
        self.server.stop();
    }
}

// ── shared plumbing ─────────────────────────────────────────────────────────

static SEQ: AtomicU64 = AtomicU64::new(0);

/// `n` hex digits no other call returns (a uuid's role in a mock's ids).
#[must_use]
pub fn hex(n: usize) -> String {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut x = nanos ^ (u128::from(SEQ.fetch_add(1, Ordering::Relaxed)) << 64) ^ (u128::from(std::process::id()) << 96);
    let mut out = String::new();
    while out.len() < n {
        // splitmix-style scramble: distinct inputs give distinct, well-spread digits
        x = x.wrapping_mul(0x9E37_79B9_7F4A_7C15_F39C_C060_5CED_C835).rotate_left(29) ^ (x >> 7);
        out.push_str(&format!("{x:032x}"));
    }
    out.truncate(n);
    out
}

/// `text` in frames of `n` characters (`n == 0`: two halves, [`halves`]).
#[must_use]
pub fn frames(text: &str, n: usize) -> Vec<String> {
    if n == 0 {
        return halves(text);
    }
    text.chars().collect::<Vec<_>>().chunks(n).map(|c| c.iter().collect()).collect()
}

/// `text` as two deltas (a stream, not one blob), by characters.
#[must_use]
pub fn halves(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mid = chars.len() / 2;
    [&chars[..mid], &chars[mid..]].iter().map(|p| p.iter().collect::<String>()).filter(|p| !p.is_empty()).collect()
}

pub(crate) fn sse(event: Option<&str>, obj: &Value) -> Vec<u8> {
    let head = event.map_or(String::new(), |e| format!("event: {e}\n"));
    format!("{head}data: {obj}\n\n").into_bytes()
}

/// A scripted `<think>T</think>A` split into its thought and its answer.
pub(crate) fn split_think(text: &str) -> (String, String) {
    if let Some(rest) = text.strip_prefix("<think>") {
        if let Some((t, a)) = rest.split_once("</think>") {
            return (t.to_string(), a.to_string());
        }
    }
    (String::new(), text.to_string())
}

fn key_of(p: Provider, headers: &HashMap<String, String>) -> Option<String> {
    if p == Provider::Anthropic {
        return headers.get("x-api-key").filter(|s| !s.is_empty()).cloned();
    }
    let auth = headers.get("authorization").map_or("", String::as_str);
    if auth.to_ascii_lowercase().starts_with("bearer ") {
        return Some(auth[7..].to_string());
    }
    (!auth.is_empty()).then(|| auth.to_string())
}

fn error_body(i: &Inner, status: u16, message: &str) -> Value {
    match i.provider {
        Provider::Vllm | Provider::VllmThinking => vllm::error_body(status, message),
        Provider::Ollama => ollama::error_body(message),
        Provider::Responses => responses::error_body(status, message),
        Provider::Anthropic => anthropic::error_body(i, status, message),
    }
}

fn probe(i: &Inner, path: &str) -> Option<Probed> {
    match i.provider {
        Provider::Vllm | Provider::VllmThinking => vllm::probe(i, path),
        Provider::Ollama => ollama::probe(i, path),
        Provider::Responses => None,
        Provider::Anthropic => anthropic::probe(i, path),
    }
}

fn pass_path(p: Provider) -> &'static str {
    match p {
        Provider::Vllm | Provider::VllmThinking => "/v1/chat/completions",
        Provider::Ollama => "/api/chat",
        Provider::Responses => "/v1/responses",
        Provider::Anthropic => "/v1/messages",
    }
}

fn extra_headers(i: &Inner) -> Vec<(String, String)> {
    if i.provider == Provider::Anthropic {
        vec![("request-id".into(), i.request_id.clone())]
    } else {
        Vec::new()
    }
}

fn on_pass(i: &Inner, req: &Value, text: &str, p: u64, c: u64) -> Wire {
    match i.provider {
        Provider::Vllm => vllm::on_pass(i, req, text, p, c, false),
        Provider::VllmThinking => vllm::on_pass(i, req, text, p, c, true),
        Provider::Ollama => ollama::on_pass(i, text, p, c),
        Provider::Responses => responses::on_pass(i, req, text, p, c),
        Provider::Anthropic => anthropic::on_pass(i, text, p, c),
    }
}

fn usage(i: &Inner, text: &str) -> (u64, u64) {
    let st = i.state.lock().expect("mock state");
    let out = st.completion_tokens.unwrap_or_else(|| ((text.chars().count() / 4) as u64).max(1));
    (st.prompt_tokens, out)
}

fn take_error(i: &Inner) -> Option<(u16, Option<Value>)> {
    let mut st = i.state.lock().expect("mock state");
    let e = st.error.as_mut()?;
    let out = (e.status, e.body.clone());
    if let Some(left) = e.left.as_mut() {
        *left = left.saturating_sub(1);
        if *left == 0 {
            st.error = None;
        }
    }
    Some(out)
}

fn next_text(i: &Inner, req: &Value) -> String {
    let responder = i.state.lock().expect("mock state").responder.clone();
    if let Some(f) = responder {
        if let Some(t) = f(req) {
            return t;
        }
    }
    i.state.lock().expect("mock state").replies.pop_front().unwrap_or_else(|| DONE.to_string())
}

async fn handle(i: &Inner, req: HttpRequest, mut conn: Conn) {
    let headers: HashMap<String, String> = req.headers.iter().cloned().collect();
    let key = key_of(i.provider, &headers);
    let body = req.json();
    let (idx, want) = {
        let mut st = i.state.lock().expect("mock state");
        st.requests.push(Request {
            method: req.method.clone(),
            path: req.path.clone(),
            headers,
            body: body.clone(),
            raw: req.body.clone(),
            key: key.clone(),
            kind: Kind::Other,
            answered: 0,
            reply: None,
        });
        (st.requests.len() - 1, st.key.clone())
    };
    let done = |status: u16, kind: Kind| {
        let mut st = i.state.lock().expect("mock state");
        // `clear()` may have emptied the log meanwhile: a late answer is not recorded
        if let Some(e) = st.requests.get_mut(idx) {
            e.answered = status;
            e.kind = kind;
        }
    };
    let extra = extra_headers(i);
    if want.is_some() && key != want {
        let why = if key.is_none() { "no key" } else { "invalid key" };
        done(401, Kind::Refused);
        let _ = conn.json(401, &error_body(i, 401, &format!("mock: {why}")), &extra).await;
        return;
    }
    if req.method == "GET" {
        match probe(i, &req.path) {
            None => {
                done(404, Kind::Other);
                let _ = conn.json(404, &json!({"error": format!("mock: no route {}", req.path)}), &extra).await;
            }
            Some(Probed::Json(status, obj)) => {
                done(status, Kind::Probe);
                let _ = conn.json(status, &obj, &extra).await;
            }
            Some(Probed::Text(status, text)) => {
                done(status, Kind::Probe);
                let _ = conn.bytes(status, Some("text/plain; version=0.0.4; charset=utf-8"), text.as_bytes(), &[]).await;
            }
        }
        return;
    }
    if req.path.trim_end_matches('/') != pass_path(i.provider) {
        done(404, Kind::Other);
        let _ = conn.json(404, &json!({"error": format!("mock: no route {}", req.path)}), &extra).await;
        return;
    }
    tokio::time::sleep(i.opts.pace).await;
    if let Some((status, ebody)) = take_error(i) {
        done(status, Kind::Pass);
        let b = ebody.unwrap_or_else(|| error_body(i, status, &format!("mock: HTTP {status}")));
        let _ = conn.json(status, &b, &extra).await;
        return;
    }
    let reqbody = body.filter(Value::is_object).unwrap_or_else(|| json!({}));
    let text = next_text(i, &reqbody);
    done(200, Kind::Pass);
    if let Some(e) = i.state.lock().expect("mock state").requests.get_mut(idx) {
        e.reply = Some(text.clone());
    }
    if i.opts.sized && i.provider == Provider::Vllm {
        // a prompt near the chat's own estimate: a quarter of the request's characters
        let msgs = reqbody.get("messages").cloned().unwrap_or(Value::Null);
        let n = crate::fixtures::py_dumps(&msgs).chars().count() / 4;
        i.state.lock().expect("mock state").prompt_tokens = (n as u64).max(1);
    }
    let (p, c) = usage(i, &text);
    let wire = on_pass(i, &reqbody, &text, p, c);
    if conn.stream_head(wire.content_type, &extra).await.is_err() {
        return;
    }
    for chunk in wire.chunks {
        tokio::time::sleep(i.opts.gap).await;
        if conn.write(&chunk).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    async fn call(m: &Mock, method: &str, path: &str, headers: &[(String, String)], body: &Value) -> crate::http::Response {
        let raw = if body.is_null() { Vec::new() } else { body.to_string().into_bytes() };
        crate::http::request(m.port(), method, path, headers, &raw, Duration::from_secs(5)).await.unwrap()
    }

    #[tokio::test]
    async fn a_slow_stream_takes_its_frames_apart() {
        let o = Opts { gap: Duration::from_millis(100), frame_chars: 2, ..Opts::default() };
        let m = Mock::start_with(Provider::Vllm, "m", o).await.unwrap();
        m.reply(&["abcdefgh"]);
        let t0 = std::time::Instant::now();
        let r = call(&m, "POST", "/v1/chat/completions", &[], &json!({})).await;
        let said: String = crate::ai::sse::parse_events(&String::from_utf8_lossy(&r.body))
            .iter()
            .filter_map(|e| e["choices"][0]["delta"]["content"].as_str().map(str::to_string))
            .collect();
        assert_eq!(said, "abcdefgh");
        assert!(t0.elapsed() >= Duration::from_millis(600), "role + 4 content + stop + done, 100 ms apart");
        assert_eq!(frames("abcde", 2), ["ab", "cd", "e"]);
        assert_eq!(frames("abcd", 0), ["ab", "cd"]);
    }

    #[test]
    fn halves_split_by_characters() {
        assert_eq!(halves("abcd"), ["ab", "cd"]);
        assert_eq!(halves("é"), ["é"]);
        assert!(halves("").is_empty());
        assert_ne!(hex(24), hex(24));
    }

    #[tokio::test]
    async fn a_vllm_pass_streams_its_text_and_usage() {
        let m = Mock::vllm("m").await.unwrap();
        m.reply(&["hello"]).set_prompt_tokens(7);
        let r = call(&m, "POST", "/v1/chat/completions", &[], &json!({"stream_options": {"include_usage": true}})).await;
        let text = String::from_utf8(r.body).unwrap();
        assert!(text.contains("\"content\":\"he\"") && text.contains("\"content\":\"llo\""), "{text}");
        assert!(text.contains("\"prompt_tokens\":7") && text.ends_with("data: [DONE]\n\n"), "{text}");
        assert_eq!(m.passes()[0].reply.as_deref(), Some("hello"));
        // nothing queued: the chain ends
        call(&m, "POST", "/v1/chat/completions", &[], &json!({})).await;
        assert_eq!(m.passes()[1].reply.as_deref(), Some(DONE));
        assert_eq!(m.pass_count(), 2);
    }

    #[tokio::test]
    async fn a_cut_answer_ends_on_length_without_usage() {
        let m = Mock::vllm("m").await.unwrap();
        m.reply_all(["<cut>abcd".to_string()]);
        let r = call(&m, "POST", "/v1/chat/completions", &[], &json!({"stream_options": {"include_usage": true}})).await;
        let text = String::from_utf8(r.body).unwrap();
        assert!(text.contains("\"finish_reason\":\"length\"") && !text.contains("\"usage\""), "{text}");
    }

    #[tokio::test]
    async fn errors_keys_and_probes() {
        let m = Mock::anthropic("mm").await.unwrap();
        m.require_key(Some("k"));
        assert_eq!(call(&m, "GET", "/v1/models/mm", &[], &Value::Null).await.status, 401);
        let h = [("x-api-key".to_string(), "k".to_string())];
        let r = call(&m, "GET", "/v1/models/mm", &h, &Value::Null).await;
        assert_eq!((r.status, serde_json::from_slice::<Value>(&r.body).unwrap()["id"].clone()), (200, json!("mm")));
        m.error(500, None, Some(1));
        assert_eq!(call(&m, "POST", "/v1/messages", &h, &json!({})).await.status, 500);
        assert_eq!(call(&m, "POST", "/v1/messages", &h, &json!({})).await.status, 200);
        m.error(503, None, None);
        assert_eq!(call(&m, "POST", "/v1/messages", &h, &json!({})).await.status, 503);
        m.clear_error();
        assert_eq!(call(&m, "GET", "/nope", &h, &Value::Null).await.status, 404);
        let kinds: Vec<Kind> = m.requests().into_iter().map(|e| e.kind).collect();
        assert_eq!(kinds, [Kind::Refused, Kind::Probe, Kind::Pass, Kind::Pass, Kind::Pass, Kind::Other]);
        assert!(m.keys()[1..].iter().all(|k| k.as_deref() == Some("k")));
        assert_eq!(m.model(), "mm");
    }

    #[tokio::test]
    async fn the_responder_goes_before_the_queue() {
        let m = Mock::start(Provider::Responses, "r").await.unwrap();
        m.reply(&["queued"]).set_responder(|req| req["instructions"].as_str().map(|s| format!("sys:{s}")));
        call(&m, "POST", "/v1/responses", &[], &json!({"instructions": "X"})).await;
        m.clear_responder();
        call(&m, "POST", "/v1/responses", &[], &json!({})).await;
        let replies: Vec<_> = m.passes().into_iter().map(|e| e.reply.unwrap()).collect();
        assert_eq!(replies, ["sys:X", "queued"]);
    }
}
