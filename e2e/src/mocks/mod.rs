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
//! reply answers [`DONE`] (a text with no call), so an agent's loop always ends. What each
//! provider serves beyond its pass path (the probes a backend makes when its record leaves a
//! field to the server): vLLM `GET /v1/models` and `/metrics`, ollama `GET /api/tags`,
//! anthropic `GET /v1/models/<model>`, responses none. Any other path is recorded and
//! answered 404. A vLLM answer starting with [`vllm::CUT`] streams the rest and ends
//! `finish_reason: length`.
//!
//! One module per provider ([`vllm`], [`ollama`], [`responses`], [`anthropic`]); the
//! transport is [`httpd`].

pub mod httpd;
pub mod mail;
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

/// The NEWEST message of a chat body as a scripted model reads it: the text as sent, or the
/// message's JSON when it is not a string.
#[must_use]
pub fn newest_message(req: &Value) -> String {
    let Some(last) = req["messages"].as_array().and_then(|m| m.last()) else {
        return String::new();
    };
    match &last["content"] {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// What a pass with nothing queued answers: a text with no call, which ends the work.
pub const DONE: &str = "finished";

/// How the chat begins the note that its answer held no call (#1527): a request that ends with
/// it asks about the answer before, and is no pass of the scenario.
pub const ABOUT_HEAD: &str = "Your answer called no agent, so nothing ran.";

/// Whether the newest message of `req` asks about an answer with no call.
fn asks_about(req: &Value) -> bool {
    let list = req["messages"]
        .as_array()
        .or_else(|| req["input"].as_array());
    list.and_then(|m| m.last())
        .is_some_and(|m| m.to_string().contains(ABOUT_HEAD))
}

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

/// The system text opening of a large reply's own summary (ai-core `strategies::summarize_reply`).
pub const SUMMARY_TASK_HEAD: &str = "Summarize the conversation excerpt below concisely";
/// A compaction's ask (ai-core `strategies::fold::ask_summary`, `compact`'s and `fold`'s), at the
/// end of the chat's own request: a scenario's own scripted answer, never a pre-send summary task.
pub const FOLD_ASK_HEAD: &str = "Write a summary of a part of our conversation";
/// What the mock answers a summary task with.
pub const TASK_SUMMARY: &str = "SUMMARY-BY-TASK";

/// What a recorded request was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A pass (the provider's pass path, answered).
    Pass,
    /// A GET the backend makes to read the server.
    Probe,
    /// A summary task the chat asks before it sends a large reply folded (ai-core #868):
    /// answered with [`TASK_SUMMARY`] by the mock itself, outside the scripted replies.
    Task,
    /// The question about an answer with no call (#1527): answered with [`DONE`] by the mock
    /// itself, outside the scripted replies.
    About,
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
    /// When it arrived.
    pub at: std::time::Instant,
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
        Self {
            context_window: 262_144,
            max_tokens: 262_144,
            kv_slots: 4,
            block_size: 16,
            sized: false,
            pace: std::time::Duration::ZERO,
            gap: std::time::Duration::ZERO,
            frame_chars: 0,
        }
    }
}

/// How ONE pass is held back or cut (vLLM; anthropic: `stall_mid` inside a thinking block;
/// a plan names no text, the reply does): the
/// stall before the first byte, the pause between the first answer line and the rest, a
/// stream that ends with no finish and no `[DONE]`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Plan {
    /// Held open before the first byte.
    pub stall: std::time::Duration,
    /// Held between the first line of the answer and the rest.
    pub stall_mid: std::time::Duration,
    /// The stream dies without a finish.
    pub cut: bool,
    /// The input tokens the server says its cache served, beside the prompt's (Anthropic); 0: it says nothing.
    pub cached: u64,
}

impl Plan {
    /// A pass held `secs` before its first byte.
    #[must_use]
    pub fn stalled(secs: f64) -> Self {
        Self {
            stall: std::time::Duration::from_secs_f64(secs),
            ..Self::default()
        }
    }

    /// A pass whose rest comes `secs` after its first line.
    #[must_use]
    pub fn stalled_mid(secs: f64) -> Self {
        Self {
            stall_mid: std::time::Duration::from_secs_f64(secs),
            ..Self::default()
        }
    }

    /// A stream that dies.
    #[must_use]
    pub fn cut() -> Self {
        Self {
            cut: true,
            ..Self::default()
        }
    }
}

/// `responder(request body) -> Some(text)` answers a pass before the queue; `None` falls
/// through to the queue.
pub type Responder = Arc<dyn Fn(&Value) -> Option<String> + Send + Sync>;

/// `script(request body) -> (text, plan)`: what a pass answers and how it is held back or cut.
pub type Script = Arc<dyn Fn(&Value) -> (String, Plan) + Send + Sync>;

struct Fail {
    status: u16,
    body: Option<Value>,
    left: Option<u32>,
    /// Headers the error answer carries beside the provider's own (`Retry-After`).
    headers: Vec<(String, String)>,
}

#[derive(Default)]
struct State {
    requests: Vec<Request>,
    replies: VecDeque<String>,
    error: Option<Fail>,
    key: Option<String>,
    responder: Option<Responder>,
    script: Option<Script>,
    prompt_tokens: u64,
    completion_tokens: Option<u64>,
    /// What a summary task is answered with, when not [`TASK_SUMMARY`].
    task_answer: Option<String>,
    /// The scripted replies answer the question about an answer with no call too.
    about_scripted: bool,
    /// The next summary task's answer waits for this.
    task_gate: Option<Arc<tokio::sync::Notify>>,
    /// Answers whose rest waits, after their first line, for a gate ([`Mock::hold_rest`]).
    held: Vec<(String, Arc<tokio::sync::Notify>)>,
    /// Answers that stop for a gate once a part of them is sent ([`Mock::hold_at`]).
    stops: Vec<(String, Vec<Stop>)>,
}

/// A part of an answer, and the gate its stream waits for once that part is sent.
type Stop = (String, Arc<tokio::sync::Notify>);

pub(crate) struct Inner {
    provider: Provider,
    model: String,
    opts: Opts,
    created: u64,
    request_id: String,
    state: Mutex<State>,
    /// Woken on every request that arrives and every answer recorded: a wait on the
    /// mock's log moves the moment it changes, never on a poll.
    landed: tokio::sync::Notify,
}

/// What a pass answers: the content type and the frames.
pub(crate) struct Wire {
    content_type: &'static str,
    chunks: Vec<Vec<u8>>,
    /// Hold the stream this long before the chunk at this index.
    pause_at: Option<(usize, std::time::Duration)>,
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
            created: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
            request_id: format!("req_mock{}", hex(16)),
            state: Mutex::new(State {
                prompt_tokens: 100,
                ..State::default()
            }),
            landed: tokio::sync::Notify::new(),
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
        self.st()
            .replies
            .extend(texts.iter().map(|t| (*t).to_string()));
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
        self.st().error = Some(Fail {
            status,
            body,
            left: times,
            headers: Vec::new(),
        });
        self
    }

    /// [`Mock::error`] whose answer states when to ask again: it carries `Retry-After:
    /// <secs>`, as a provider's 429 or 503 does.
    pub fn error_retry_after(&self, status: u16, secs: u64, times: Option<u32>) -> &Self {
        self.st().error = Some(Fail {
            status,
            body: None,
            left: times,
            headers: vec![("Retry-After".into(), secs.to_string())],
        });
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

    /// Answer every summary task with `text` instead of [`TASK_SUMMARY`].
    pub fn task_answer(&self, text: &str) -> &Self {
        self.st().task_answer = Some(text.to_string());
        self
    }

    /// From here on the scripted replies answer the question about an answer with no call
    /// ([`Kind::About`]) too: it is a pass like any other.
    pub fn script_about(&self) -> &Self {
        self.st().about_scripted = true;
        self
    }

    /// Hold the next summary task's answer until the returned gate is notified: a message can
    /// then arrive while the summary is written.
    #[must_use]
    pub fn hold_task(&self) -> Arc<tokio::sync::Notify> {
        let gate = Arc::new(tokio::sync::Notify::new());
        self.st().task_gate = Some(Arc::clone(&gate));
        gate
    }

    /// Hold the next pass that answers `text` after the first line of it, until the returned
    /// gate is notified (vLLM): the first part of a stream then stands for as long as the
    /// probe needs to read it, with no time set. With [`Opts::frame_chars`] that line comes
    /// in such frames.
    #[must_use]
    pub fn hold_rest(&self, text: &str) -> Arc<tokio::sync::Notify> {
        let gate = Arc::new(tokio::sync::Notify::new());
        self.st().held.push((text.to_string(), Arc::clone(&gate)));
        gate
    }

    /// Stop the next pass that answers `text` once each of `parts` is sent (vLLM, the parts in their
    /// order in the text), until that part's gate is notified: with [`Opts::frame_chars`] a state the
    /// page draws only while the answer is written then stands until the probe has seen it. The frame
    /// that ends a part may carry some of the text after it.
    #[must_use]
    pub fn hold_at<const N: usize>(
        &self,
        text: &str,
        parts: [&str; N],
    ) -> [Arc<tokio::sync::Notify>; N] {
        let gates = std::array::from_fn(|_| Arc::new(tokio::sync::Notify::new()));
        let stops = parts.iter().map(|p| (*p).to_string()).zip(gates.clone());
        self.st().stops.push((text.to_string(), stops.collect()));
        gates
    }

    /// Answer passes by `f(request body)` before the queue.
    pub fn set_responder(
        &self,
        f: impl Fn(&Value) -> Option<String> + Send + Sync + 'static,
    ) -> &Self {
        self.st().responder = Some(Arc::new(f));
        self
    }

    /// Answer each pass by `f(request body) -> (text, plan)` before the responder and the
    /// queue: the text, and how the pass is held back or cut (vLLM: [`Plan`]).
    pub fn set_script(
        &self,
        f: impl Fn(&Value) -> (String, Plan) + Send + Sync + 'static,
    ) -> &Self {
        self.st().script = Some(Arc::new(f));
        self
    }

    /// Write every POST so far under `dir`: `req_NNN.bin` (the raw body, whole) and
    /// `requests.json` (n, path, headers, body_len, answered).
    ///
    /// # Errors
    /// A file cannot be written.
    pub fn write_requests(&self, dir: &std::path::Path) -> crate::Result<()> {
        std::fs::create_dir_all(dir)?;
        let mut index = Vec::new();
        for (n, r) in self
            .requests()
            .iter()
            .filter(|r| r.method == "POST")
            .enumerate()
        {
            let n = n + 1;
            std::fs::write(dir.join(format!("req_{n:03}.bin")), &r.raw)?;
            let headers: Vec<Value> = r.headers.iter().map(|(k, v)| json!([k, v])).collect();
            index.push(json!({"n": n, "path": r.path, "headers": headers, "body_len": r.raw.len(), "answered": r.answered}));
        }
        std::fs::write(dir.join("requests.json"), serde_json::to_string(&index)?)?;
        Ok(())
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
        self.st()
            .requests
            .iter()
            .filter(|r| r.kind == Kind::Pass)
            .cloned()
            .collect()
    }

    /// How many passes so far.
    #[must_use]
    pub fn pass_count(&self) -> usize {
        self.st()
            .requests
            .iter()
            .filter(|r| r.kind == Kind::Pass)
            .count()
    }

    /// Wait (bounded) until `pred` holds over this mock: re-read the moment a request
    /// arrives or an answer is recorded. `bound` is the failure guard, never the
    /// normal path. The last read's verdict.
    pub async fn until(&self, pred: impl Fn(&Self) -> bool, bound: std::time::Duration) -> bool {
        let end = tokio::time::Instant::now() + bound;
        loop {
            // ARMED BEFORE THE READ: a request landing between the read and the wait
            // still wakes it
            let landed = self.inner.landed.notified();
            tokio::pin!(landed);
            landed.as_mut().enable();
            if pred(self) {
                return true;
            }
            if tokio::time::timeout_at(end, landed).await.is_err() {
                return pred(self);
            }
        }
    }

    /// How many POSTs have arrived (a pass is counted when it arrives, held or not), the
    /// questions about an answer with no call ([`Kind::About`]) apart.
    #[must_use]
    pub fn posts(&self) -> usize {
        self.st()
            .requests
            .iter()
            .filter(|r| r.method == "POST" && r.kind != Kind::About)
            .count()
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
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let mut x = nanos
        ^ (u128::from(SEQ.fetch_add(1, Ordering::Relaxed)) << 64)
        ^ (u128::from(std::process::id()) << 96);
    let mut out = String::new();
    while out.len() < n {
        // splitmix-style scramble: distinct inputs give distinct, well-spread digits
        x = x
            .wrapping_mul(0x9E37_79B9_7F4A_7C15_F39C_C060_5CED_C835)
            .rotate_left(29)
            ^ (x >> 7);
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
    text.chars()
        .collect::<Vec<_>>()
        .chunks(n)
        .map(|c| c.iter().collect())
        .collect()
}

/// `text` as two deltas (a stream, not one blob), by characters.
#[must_use]
pub fn halves(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mid = chars.len() / 2;
    [&chars[..mid], &chars[mid..]]
        .iter()
        .map(|p| p.iter().collect::<String>())
        .filter(|p| !p.is_empty())
        .collect()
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

fn on_pass(i: &Inner, req: &Value, text: &str, p: u64, c: u64, plan: Plan) -> Wire {
    match i.provider {
        Provider::Vllm => vllm::on_pass(i, req, text, p, c, false, plan),
        Provider::VllmThinking => vllm::on_pass(i, req, text, p, c, true, plan),
        Provider::Ollama => ollama::on_pass(i, text, p, c),
        Provider::Responses => responses::on_pass(i, req, text, p, c),
        Provider::Anthropic => anthropic::on_pass(i, text, p, c, plan),
    }
}

fn usage(i: &Inner, text: &str) -> (u64, u64) {
    let st = i.state.lock().expect("mock state");
    let out = st
        .completion_tokens
        .unwrap_or_else(|| ((text.chars().count() / 4) as u64).max(1));
    (st.prompt_tokens, out)
}

fn take_error(i: &Inner) -> Option<(u16, Option<Value>, Vec<(String, String)>)> {
    let mut st = i.state.lock().expect("mock state");
    let e = st.error.as_mut()?;
    let out = (e.status, e.body.clone(), e.headers.clone());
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
    i.state
        .lock()
        .expect("mock state")
        .replies
        .pop_front()
        .unwrap_or_else(|| DONE.to_string())
}

/// The gate a pass answering `text` is held on, taken once ([`Mock::hold_rest`]).
fn take_held(i: &Inner, text: &str) -> Option<Arc<tokio::sync::Notify>> {
    let mut st = i.state.lock().expect("mock state");
    let at = st.held.iter().position(|(t, _)| t == text)?;
    Some(st.held.remove(at).1)
}

/// The stops of a pass answering `text`, taken once ([`Mock::hold_at`]).
fn take_stops(i: &Inner, text: &str) -> std::collections::VecDeque<Stop> {
    let mut st = i.state.lock().expect("mock state");
    let at = st.stops.iter().position(|(t, _)| t == text);
    at.map(|at| st.stops.remove(at).1.into())
        .unwrap_or_default()
}

/// The answer text a vLLM frame carries.
fn frame_text(chunk: &[u8]) -> String {
    let data = chunk.strip_prefix(b"data: ").unwrap_or_default();
    let v: Value = serde_json::from_slice(data).unwrap_or_default();
    v["choices"][0]["delta"]["content"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

async fn handle(i: &Inner, req: HttpRequest, mut conn: Conn) {
    let headers: HashMap<String, String> = req.headers.iter().cloned().collect();
    let key = key_of(i.provider, &headers);
    let body = req.json();
    let about = body.as_ref().is_some_and(asks_about);
    let (idx, want, about) = {
        let mut st = i.state.lock().expect("mock state");
        let about = about && !st.about_scripted;
        st.requests.push(Request {
            method: req.method.clone(),
            path: req.path.clone(),
            headers,
            body: body.clone(),
            raw: req.body.clone(),
            key: key.clone(),
            kind: if about { Kind::About } else { Kind::Other },
            answered: 0,
            reply: None,
            at: std::time::Instant::now(),
        });
        (st.requests.len() - 1, st.key.clone(), about)
    };
    i.landed.notify_waiters();
    let done = |status: u16, kind: Kind| {
        let mut st = i.state.lock().expect("mock state");
        // `clear()` may have emptied the log meanwhile: a late answer is not recorded
        if let Some(e) = st.requests.get_mut(idx) {
            e.answered = status;
            e.kind = kind;
        }
        drop(st);
        i.landed.notify_waiters();
    };
    let extra = extra_headers(i);
    if want.is_some() && key != want {
        let why = if key.is_none() {
            "no key"
        } else {
            "invalid key"
        };
        done(401, Kind::Refused);
        let _ = conn
            .json(401, &error_body(i, 401, &format!("mock: {why}")), &extra)
            .await;
        return;
    }
    if req.method == "GET" {
        match probe(i, &req.path) {
            None => {
                done(404, Kind::Other);
                let _ = conn
                    .json(
                        404,
                        &json!({"error": format!("mock: no route {}", req.path)}),
                        &extra,
                    )
                    .await;
            }
            Some(Probed::Json(status, obj)) => {
                done(status, Kind::Probe);
                let _ = conn.json(status, &obj, &extra).await;
            }
            Some(Probed::Text(status, text)) => {
                done(status, Kind::Probe);
                let _ = conn
                    .bytes(
                        status,
                        Some("text/plain; version=0.0.4; charset=utf-8"),
                        text.as_bytes(),
                        &[],
                    )
                    .await;
            }
        }
        return;
    }
    if req.path.trim_end_matches('/') != pass_path(i.provider) {
        done(404, Kind::Other);
        let _ = conn
            .json(
                404,
                &json!({"error": format!("mock: no route {}", req.path)}),
                &extra,
            )
            .await;
        return;
    }
    // ASKED ABOUT AN ANSWER WITH NO CALL: answered here, with no call again, so the script's
    // answer stands. It takes no scripted reply, no planned error and no think time.
    if let Some(b) = body.as_ref().filter(|_| about) {
        done(200, Kind::About);
        let (p, c) = usage(i, DONE);
        let wire = on_pass(i, b, DONE, p, c, Plan::default());
        if conn.stream_head(wire.content_type, &extra).await.is_ok() {
            for chunk in wire.chunks {
                if conn.write(&chunk).await.is_err() {
                    return;
                }
            }
        }
        return;
    }
    // NOT A WAIT: the mock PLAYS a model's think time (`Opts::pace`, zero by default),
    // the scenario's subject
    if !i.opts.pace.is_zero() {
        tokio::time::sleep(i.opts.pace).await;
    }
    if let Some((status, ebody, stated)) = take_error(i) {
        done(status, Kind::Pass);
        let b = ebody.unwrap_or_else(|| error_body(i, status, &format!("mock: HTTP {status}")));
        let headers: Vec<(String, String)> = extra.iter().cloned().chain(stated).collect();
        let _ = conn.json(status, &b, &headers).await;
        return;
    }
    let reqbody = body.filter(Value::is_object).unwrap_or_else(|| json!({}));
    // A SUMMARY TASK (ai-core #868: a large reply is summarised before its first send) is
    // answered here: it takes no scripted reply and is no pass of the scenario. A compaction's ask
    // stays the scenario's own pass.
    let text_of_req = reqbody.to_string();
    let task = text_of_req.contains(SUMMARY_TASK_HEAD) && !text_of_req.contains(FOLD_ASK_HEAD);
    let script = i.state.lock().expect("mock state").script.clone();
    let (text, plan) = if task {
        let answer = i.state.lock().expect("mock state").task_answer.clone();
        (
            answer.unwrap_or_else(|| TASK_SUMMARY.to_string()),
            Plan::default(),
        )
    } else {
        match script {
            Some(f) => f(&reqbody),
            None => (next_text(i, &reqbody), Plan::default()),
        }
    };
    done(200, if task { Kind::Task } else { Kind::Pass });
    if let Some(e) = i.state.lock().expect("mock state").requests.get_mut(idx) {
        e.reply = Some(text.clone());
    }
    if task {
        let gate = i.state.lock().expect("mock state").task_gate.take();
        if let Some(g) = gate {
            g.notified().await;
        }
    }
    if i.opts.sized && i.provider == Provider::Vllm {
        // a prompt near the chat's own estimate: a quarter of the request's characters
        let msgs = reqbody.get("messages").cloned().unwrap_or(Value::Null);
        let n = crate::fixtures::py_dumps(&msgs).chars().count() / 4;
        i.state.lock().expect("mock state").prompt_tokens = (n as u64).max(1);
    }
    let (p, c) = usage(i, &text);
    if !plan.stall.is_zero() {
        // NOT A WAIT: the planned stall before the first byte is the scenario's subject
        tokio::time::sleep(plan.stall).await;
    }
    let gate = if task { None } else { take_held(i, &text) };
    let plan = if gate.is_some() {
        // paused where a planned pause is, for as long as the gate is shut
        Plan {
            stall_mid: std::time::Duration::MAX,
            ..plan
        }
    } else {
        plan
    };
    let mut stops = if task {
        std::collections::VecDeque::new()
    } else {
        take_stops(i, &text)
    };
    let mut sent = String::new();
    let wire = on_pass(i, &reqbody, &text, p, c, plan);
    if conn.stream_head(wire.content_type, &extra).await.is_err() {
        return;
    }
    for (n, chunk) in wire.chunks.into_iter().enumerate() {
        if let Some((at, hold)) = wire.pause_at {
            if n == at {
                match &gate {
                    Some(g) => g.notified().await,
                    // NOT A WAIT: the planned mid-stream pause is the scenario's subject
                    None => tokio::time::sleep(hold).await,
                }
            }
        }
        if !i.opts.gap.is_zero() {
            // NOT A WAIT: a SLOW STREAM's frame gap (`Opts::gap`) is the scenario's subject
            tokio::time::sleep(i.opts.gap).await;
        }
        if conn.write(&chunk).await.is_err() {
            return;
        }
        if !stops.is_empty() {
            sent.push_str(&frame_text(&chunk));
        }
        while let Some((_, gate)) = stops.pop_front_if(|(part, _)| sent.contains(part.as_str())) {
            gate.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// The anthropic mock's frames of `text` under `plan`, each `(type, block or delta type)`, and its pause.
    async fn anthropic_frames(
        text: &str,
        plan: Plan,
    ) -> (Vec<(String, String)>, Option<(usize, Duration)>) {
        let m = Mock::anthropic("mm").await.unwrap();
        let w = anthropic::on_pass(&m.inner, text, 3, 2, plan);
        m.stop();
        let f = w
            .chunks
            .iter()
            .map(|c| {
                let s = String::from_utf8(c.clone()).unwrap();
                let d: Value =
                    serde_json::from_str(s.split("data: ").nth(1).unwrap().trim()).unwrap();
                if d["type"] == "content_block_start" && d["content_block"]["type"] == "thinking" {
                    assert_eq!(d["content_block"]["thinking"], json!(""));
                }
                let sub = d["content_block"]["type"]
                    .as_str()
                    .or_else(|| d["delta"]["type"].as_str())
                    .unwrap_or("");
                (
                    d["type"].as_str().unwrap_or("").to_string(),
                    sub.to_string(),
                )
            })
            .collect();
        (f, w.pause_at)
    }

    #[tokio::test]
    async fn anthropic_an_empty_think_is_an_empty_block_held_right_after_its_start() {
        for text in ["<think></think>A", "<think> \n </think>A"] {
            let (f, pause) = anthropic_frames(text, Plan::stalled_mid(1.5)).await;
            assert_eq!(
                (f[2].0.as_str(), f[2].1.as_str()),
                ("content_block_start", "thinking"),
                "{text}: {f:?}"
            );
            assert_eq!(
                (f[3].0.as_str(), f[3].1.as_str()),
                ("content_block_stop", ""),
                "{text}: {f:?}"
            );
            assert!(
                !f.iter().any(|(_, s)| s == "thinking_delta"),
                "{text}: {f:?}"
            );
            assert_eq!(pause, Some((3, Duration::from_secs_f64(1.5))), "{text}");
        }
    }

    #[tokio::test]
    async fn anthropic_a_non_empty_or_absent_think_streams_as_before_its_plan_ignored() {
        for text in ["<think>Tea</think>A", "A"] {
            let (plain, p0) = anthropic_frames(text, Plan::default()).await;
            let (held, p1) = anthropic_frames(text, Plan::stalled_mid(1.5)).await;
            assert_eq!((p0, p1), (None, None), "{text}");
            assert_eq!(plain, held, "{text}");
            let thinking = plain.iter().any(|(_, s)| s == "thinking");
            assert_eq!(thinking, text.starts_with("<think>"), "{text}: {plain:?}");
            assert_eq!(
                plain.iter().any(|(_, s)| s == "thinking_delta"),
                thinking,
                "{text}: {plain:?}"
            );
        }
    }

    async fn call(
        m: &Mock,
        method: &str,
        path: &str,
        headers: &[(String, String)],
        body: &Value,
    ) -> crate::http::Response {
        let raw = if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        };
        crate::http::request(
            m.port(),
            method,
            path,
            headers,
            &raw,
            Duration::from_secs(5),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_slow_stream_takes_its_frames_apart() {
        let o = Opts {
            gap: Duration::from_millis(100),
            frame_chars: 2,
            ..Opts::default()
        };
        let m = Mock::start_with(Provider::Vllm, "m", o).await.unwrap();
        m.reply(&["abcdefgh"]);
        let t0 = std::time::Instant::now();
        let r = call(&m, "POST", "/v1/chat/completions", &[], &json!({})).await;
        let said: String = crate::ai::sse::parse_events(&String::from_utf8_lossy(&r.body))
            .iter()
            .filter_map(|e| {
                e["choices"][0]["delta"]["content"]
                    .as_str()
                    .map(str::to_string)
            })
            .collect();
        assert_eq!(said, "abcdefgh");
        assert!(
            t0.elapsed() >= Duration::from_millis(600),
            "role + 4 content + stop + done, 100 ms apart"
        );
        assert_eq!(frames("abcde", 2), ["ab", "cd", "e"]);
        assert_eq!(frames("abcd", 0), ["ab", "cd"]);
    }

    #[test]
    fn the_newest_message_is_returned_whole() {
        let req =
            json!({"messages": [{"content": "old"}, {"content": "[reply to 3]\nhello there"}]});
        assert_eq!(newest_message(&req), "[reply to 3]\nhello there");
        assert_eq!(newest_message(&json!({})), "");
    }

    #[tokio::test]
    async fn the_requests_are_written_whole() {
        let m = Mock::vllm("m").await.unwrap();
        call(&m, "POST", "/v1/chat/completions", &[], &json!({"a": 1})).await;
        let d = crate::oslayer::mkdtemp("e2e-unit-req-").unwrap();
        m.write_requests(&d).unwrap();
        assert_eq!(std::fs::read(d.join("req_001.bin")).unwrap(), br#"{"a":1}"#);
        assert!(std::fs::read_to_string(d.join("requests.json"))
            .unwrap()
            .contains("\"body_len\":7"));
        let _ = std::fs::remove_dir_all(d);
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
        let r = call(
            &m,
            "POST",
            "/v1/chat/completions",
            &[],
            &json!({"stream_options": {"include_usage": true}}),
        )
        .await;
        let text = String::from_utf8(r.body).unwrap();
        assert!(
            text.contains("\"content\":\"he\"") && text.contains("\"content\":\"llo\""),
            "{text}"
        );
        assert!(
            text.contains("\"prompt_tokens\":7") && text.ends_with("data: [DONE]\n\n"),
            "{text}"
        );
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
        let r = call(
            &m,
            "POST",
            "/v1/chat/completions",
            &[],
            &json!({"stream_options": {"include_usage": true}}),
        )
        .await;
        let text = String::from_utf8(r.body).unwrap();
        assert!(
            text.contains("\"finish_reason\":\"length\"") && !text.contains("\"usage\""),
            "{text}"
        );
    }

    #[tokio::test]
    async fn errors_keys_and_probes() {
        let m = Mock::anthropic("mm").await.unwrap();
        m.require_key(Some("k"));
        assert_eq!(
            call(&m, "GET", "/v1/models/mm", &[], &Value::Null)
                .await
                .status,
            401
        );
        let h = [("x-api-key".to_string(), "k".to_string())];
        let r = call(&m, "GET", "/v1/models/mm", &h, &Value::Null).await;
        assert_eq!(
            (
                r.status,
                serde_json::from_slice::<Value>(&r.body).unwrap()["id"].clone()
            ),
            (200, json!("mm"))
        );
        m.error(500, None, Some(1));
        assert_eq!(
            call(&m, "POST", "/v1/messages", &h, &json!({}))
                .await
                .status,
            500
        );
        assert_eq!(
            call(&m, "POST", "/v1/messages", &h, &json!({}))
                .await
                .status,
            200
        );
        m.error(503, None, None);
        assert_eq!(
            call(&m, "POST", "/v1/messages", &h, &json!({}))
                .await
                .status,
            503
        );
        m.clear_error();
        assert_eq!(call(&m, "GET", "/nope", &h, &Value::Null).await.status, 404);
        let kinds: Vec<Kind> = m.requests().into_iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            [
                Kind::Refused,
                Kind::Probe,
                Kind::Pass,
                Kind::Pass,
                Kind::Pass,
                Kind::Other
            ]
        );
        assert!(m.keys()[1..].iter().all(|k| k.as_deref() == Some("k")));
        assert_eq!(m.model(), "mm");
    }

    #[tokio::test]
    async fn a_plan_stalls_pauses_or_cuts_one_pass() {
        let m = Mock::vllm("m").await.unwrap();
        m.set_script(|req| match req["n"].as_i64() {
            Some(1) => ("a".into(), Plan::stalled(0.3)),
            Some(2) => ("head\nrest".into(), Plan::stalled_mid(0.3)),
            Some(3) => ("half".into(), Plan::cut()),
            _ => ("whole".into(), Plan::default()),
        });
        let run = |n: i64| {
            let m = &m;
            async move {
                let t0 = std::time::Instant::now();
                let r = call(m, "POST", "/v1/chat/completions", &[], &json!({"n": n})).await;
                (String::from_utf8(r.body).unwrap(), t0.elapsed())
            }
        };
        let (_, took) = run(1).await;
        assert!(took >= Duration::from_millis(300));
        let (text, took) = run(2).await;
        assert!(
            took >= Duration::from_millis(300)
                && text.contains("head\\n")
                && text.contains("rest")
                && text.contains("[DONE]"),
            "{text}"
        );
        let (text, _) = run(3).await;
        assert!(
            text.contains("\"ha\"")
                && !text.contains("[DONE]")
                && !text.contains("finish_reason\":\"stop"),
            "{text}"
        );
        let (text, took) = run(4).await;
        assert!(
            took < Duration::from_millis(300) && text.contains("[DONE]"),
            "{text}"
        );
    }

    /// A held answer's first line is on the wire, and nothing more comes until its gate
    /// opens; the next pass with the same text is not held.
    #[tokio::test]
    async fn a_held_answer_sends_its_rest_when_its_gate_opens() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let o = Opts {
            frame_chars: 2,
            ..Opts::default()
        };
        let m = Mock::start_with(Provider::Vllm, "m", o).await.unwrap();
        m.reply(&["abcd\nrest", "abcd\nrest"]);
        let gate = m.hold_rest("abcd\nrest");
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", m.port()))
            .await
            .unwrap();
        s.write_all(
            b"POST /v1/chat/completions HTTP/1.1\r\nHost: mock\r\nContent-Length: 2\r\n\r\n{}",
        )
        .await
        .unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        let first = async {
            while !String::from_utf8_lossy(&got).contains(r#""content":"\n""#) {
                let n = s.read(&mut buf).await.unwrap();
                assert_ne!(n, 0, "the stream ended before its first line did");
                got.extend_from_slice(&buf[..n]);
            }
        };
        tokio::time::timeout(Duration::from_secs(5), first)
            .await
            .expect("the first line is sent before the gate opens");
        let text = String::from_utf8_lossy(&got).to_string();
        assert!(
            text.contains(r#""content":"ab""#) && text.contains(r#""content":"cd""#),
            "the first line comes in frames: {text}"
        );
        assert!(!text.contains("rest"), "{text}");
        let more = tokio::time::timeout(Duration::from_millis(200), s.read(&mut buf)).await;
        assert!(more.is_err(), "more was sent while the gate was shut");
        gate.notify_one();
        tokio::time::timeout(Duration::from_secs(5), s.read_to_end(&mut got))
            .await
            .expect("the rest is sent once the gate opens")
            .unwrap();
        let text = String::from_utf8_lossy(&got).to_string();
        assert!(text.contains("rest") && text.contains("[DONE]"), "{text}");
        let r = call(&m, "POST", "/v1/chat/completions", &[], &json!({})).await;
        assert!(String::from_utf8_lossy(&r.body).contains("[DONE]"));
    }

    /// #893: a fold's ask is a pass of the scenario, answered by its script, even when the
    /// conversation before it holds a summary task's words; a summary task alone is answered by
    /// the mock and takes no scripted reply. The asks are the product's own texts: a head
    /// reworded there fails here.
    #[tokio::test]
    async fn a_fold_ask_takes_the_scripts_reply_and_a_summary_task_takes_none() {
        let task = include_str!("../../../src/lib/rust/crates/fantastic-ai/src/res/refusals.txt")
            .lines()
            .find(|l| l.starts_with(SUMMARY_TASK_HEAD))
            .expect("the product's summary task opens with the head the mock looks for");
        let titled =
            include_str!("../../../src/lib/rust/crates/fantastic-ai/src/res/fold_head_titled.txt");
        let body =
            include_str!("../../../src/lib/rust/crates/fantastic-ai/src/res/fold_head_body.txt");
        let m = Mock::vllm("m").await.unwrap();
        m.reply(&["TITLE AND BODY", "BODY ALONE"]);
        for asked in [vec![task], vec![task, titled], vec![task, body]] {
            let messages: Vec<Value> = asked
                .iter()
                .map(|t| json!({"role": "user", "content": t}))
                .collect();
            call(
                &m,
                "POST",
                "/v1/chat/completions",
                &[],
                &json!({"messages": messages}),
            )
            .await;
        }
        let got: Vec<(Kind, String)> = m
            .requests()
            .into_iter()
            .map(|r| (r.kind, r.reply.unwrap()))
            .collect();
        assert_eq!(
            got,
            [
                (Kind::Task, TASK_SUMMARY.to_string()),
                (Kind::Pass, "TITLE AND BODY".to_string()),
                (Kind::Pass, "BODY ALONE".to_string()),
            ]
        );
    }

    #[tokio::test]
    async fn an_answer_held_at_a_part_waits_there_for_its_gate_once() {
        let opts = Opts {
            frame_chars: 3,
            ..Opts::default()
        };
        let m = Arc::new(Mock::start_with(Provider::Vllm, "v", opts).await.unwrap());
        m.reply(&["one two three", "one two three"]);
        let [two, three] = m.hold_at("one two three", ["two", "thr"]);
        let ask = |m: Arc<Mock>| async move {
            call(&m, "POST", "/v1/chat/completions", &[], &json!({})).await;
        };
        let mut asked = tokio::spawn(ask(Arc::clone(&m)));
        for gate in [two, three] {
            let held = tokio::time::timeout(Duration::from_millis(200), &mut asked).await;
            assert!(held.is_err(), "the answer waits for this gate");
            gate.notify_one();
        }
        asked.await.unwrap();
        ask(m).await; // the next one like it is not held
    }

    #[tokio::test]
    async fn the_responder_goes_before_the_queue() {
        let m = Mock::start(Provider::Responses, "r").await.unwrap();
        m.reply(&["queued"])
            .set_responder(|req| req["instructions"].as_str().map(|s| format!("sys:{s}")));
        call(
            &m,
            "POST",
            "/v1/responses",
            &[],
            &json!({"instructions": "X"}),
        )
        .await;
        m.clear_responder();
        call(&m, "POST", "/v1/responses", &[], &json!({})).await;
        let replies: Vec<_> = m.passes().into_iter().map(|e| e.reply.unwrap()).collect();
        assert_eq!(replies, ["sys:X", "queued"]);
    }
}
