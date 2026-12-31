//! responses_backend — OpenAI Responses-API LLM bundle.
//! Thin shell over `fantastic-ai-core`: this crate supplies only the Responses
//! `Provider` (HTTPS + `Authorization: Bearer` + event-typed SSE, RAW TEXT) plus a
//! `Bundle` that dispatches every verb through ai-core. The FIFO lock, prompt
//! assembly, the one-pass loop (incl. RAW tool-call parsing), status phase
//! machine and history persistence live in ai-core.
//!
//! Responses-local extras:
//!
//! - the key is read before EACH request from the record's `credentials: {store,
//!   ref}` — a ref in a `credential_store`, sent only to the ref's host
//!   (`fantastic_ai::credentials`) — never from the environment or the
//!   record. `credentials` is REQUIRED; a refused read fails the pass, naming
//!   the store and the ref. No key-storage verb, no sidecar.
//! - NO guessed host and NO guessed model: `endpoint` (the full `…/v1/responses`
//!   URL, used verbatim) and `model` must be on the record; the sentinels exist
//!   only so `reflect` can say what is true.
//!
//! Wire translation: ai-core's plain messages → `instructions` (the system block)
//! and typed `message` input items (`input_text` for the user, `output_text` for
//! the assistant). STATELESS: `store:false`, the whole conversation every pass. NO
//! native tools — a `function_call` output item is a loud error. The stream's
//! `response.reasoning_text` / `reasoning_summary_text` deltas are wrapped once per
//! pass in `<think>…</think>`; `response.output_text` deltas are the output. A `reasoning`
//! output item is thinking whether it streams text or not (#973): the span opens when the
//! item is added and closes when it is done.
//!
//! THE EFFORT (#965): the pass's effort is sent as `reasoning: {effort}` (`low|medium|high`;
//! our `max` is its `high`); no effort, none is sent. `sampling` may not set `reasoning`.
//!
//! IMAGES (#622): a request's image bytes come on the binary path
//! ([`fantastic_ai::image_bytes`]); a user message with images is sent with an
//! `input_image` part per image (a `data:` URL) before its `input_text`.

#![deny(missing_docs)]

use async_trait::async_trait;
use fantastic_ai::constants::DEFAULT_PASS_TOKENS;
use fantastic_ai::context::prompt_bound;
use fantastic_ai::credentials::KeySource;
use fantastic_ai::declared::metered;
use fantastic_ai::provider::{
    stream_idle_of, within, Provider, ProviderError, ProviderEvent, ProviderReport, ProviderStream,
    ReportCell, Unconfigured,
};
use fantastic_ai::record::{effort_of, knobs_of, Credentials, Effort, ProviderRecord};
use fantastic_ai::{agent_loop::BackendConfig, helpers, verbs};
use fantastic_bundle::py_repr_value;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel, TaskId};
use futures_util::StreamExt;
use schemars::JsonSchema;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// `handler_module` key under which this bundle registers.
pub const HANDLER_MODULE: &str = "responses_backend.tools";

/// The name a required-field refusal carries.
const BACKEND: &str = "responses_backend";

/// EDGE TRANSPORT FAILURES. A 4xx, or any 5xx
/// carrying a JSON body, is the endpoint deliberately answering and stays loud;
/// these codes with a NON-JSON body are a CDN/proxy error page and are retried,
/// bounded.
const TRANSPORT_CODES: [u16; 8] = [502, 503, 504, 520, 521, 522, 523, 524];

/// Attempts spent on a transport code before giving up.
const RETRIES: u32 = 2;

/// Seconds slept between transport attempts, times the attempt number.
const BACKOFF: f64 = 1.5;

/// Reasoning deltas: raw chain of thought (an open-weights model behind a proxy)
/// or OpenAI's own summary — both the thought channel, wrapped, never output.
const REASONING_DELTAS: [&str; 2] = [
    "response.reasoning_text.delta",
    "response.reasoning_summary_text.delta",
];

/// Output deltas. A refusal is text the model produced; dropping it would return
/// a refused pass as an EMPTY completion.
const TEXT_DELTAS: [&str; 2] = ["response.output_text.delta", "response.refusal.delta"];

/// Per-backend config: per-client-inbox routing; serial dispatch.
const CFG: BackendConfig = BackendConfig {
    name: "responses_backend",
    // A server's window is the record's to name (`context_window`); the kernel
    // cannot read it.
    model_window: fantastic_ai::constants::DEFAULT_CONTEXT_WINDOW,
};

// ── HTTP client cache (the key rides each request, never the client) ─

/// Per agent: its client.
type ClientMap = HashMap<AgentId, Arc<reqwest::Client>>;

/// The clients of the agents of `kernel` ([`Kernel::extension`]): two kernels in one
/// process never share a client.
fn http_clients(kernel: &Kernel) -> Arc<Mutex<ClientMap>> {
    kernel.extension::<Mutex<ClientMap>>("responses.http_clients")
}

/// An error WITH ITS CAUSES — reqwest's `Display` prints only the outer layer.
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut cur = e.source();
    while let Some(c) = cur {
        out.push_str(" ← ");
        out.push_str(&c.to_string());
        cur = c.source();
    }
    out
}

fn build_client() -> Result<reqwest::Client, String> {
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert(
        reqwest::header::ACCEPT,
        reqwest::header::HeaderValue::from_static("text/event-stream"),
    );
    reqwest::Client::builder()
        .default_headers(headers)
        .connect_timeout(Duration::from_secs(15))
        // A fresh connection per request and HTTP/1.1 only: a new
        // client per pass, since a pooled or h2 connection through the
        // CloudFront proxy can die mid-request.
        .pool_max_idle_per_host(0)
        .http1_only()
        .build()
        .map_err(|e| REFUSALS.render("build_client", &[("e", &e.to_string())]))
}

/// The cached client for this agent — the transport only: the key is read per
/// request and rides that request's headers.
fn get_or_build_client(kernel: &Kernel, self_id: &AgentId) -> Result<Arc<reqwest::Client>, String> {
    let clients = http_clients(kernel);
    if let Some(c) = clients
        .lock()
        .expect("http clients poisoned")
        .get(self_id)
        .cloned()
    {
        return Ok(c);
    }
    let client = Arc::new(build_client()?);
    clients
        .lock()
        .expect("http clients poisoned")
        .insert(self_id.clone(), Arc::clone(&client));
    Ok(client)
}

fn drop_cached_client(kernel: &Kernel, self_id: &AgentId) {
    http_clients(kernel)
        .lock()
        .expect("http clients poisoned")
        .remove(self_id);
}

// ── plain messages → Responses translation ──────────────────────────

/// ai-core's messages →
/// (`instructions`, typed input items).
///
/// The LAST system message wins and a falsy one means
/// no `instructions` key at all; a falsy user/assistant content becomes
/// `(no content)`; every other role is dropped. Tool calls and replies are already
/// inline text, so there is no function_call/function_call_output translation. A user
/// message's images (#622) are `input_image` parts, a `data:` URL each, before its text,
/// which is left out when empty.
fn to_responses(messages: &[Value]) -> (Option<Value>, Vec<Value>) {
    let mut instructions: Option<String> = None;
    let mut items: Vec<Value> = Vec::new();
    for m in messages {
        let role = m.get("role").and_then(Value::as_str).unwrap_or("");
        let content = m.get("content").and_then(Value::as_str).unwrap_or("");
        match role {
            "system" => instructions = Some(content.to_string()),
            "user" | "assistant" => {
                let part = if role == "user" {
                    "input_text"
                } else {
                    "output_text"
                };
                let mut parts: Vec<Value> = if role == "user" {
                    fantastic_ai::image_bytes::parts(m)
                        .into_iter()
                        .map(|(media, b64)| {
                            json!({"type": "input_image", "image_url": fantastic_ai::image_bytes::data_url(media, b64)})
                        })
                        .collect()
                } else {
                    Vec::new()
                };
                if !content.is_empty() {
                    parts.push(json!({"type": part, "text": content}));
                } else if parts.is_empty() {
                    parts.push(json!({"type": part, "text": REFUSALS.text("no_content")}));
                }
                items.push(json!({
                    "type": "message",
                    "role": role,
                    "content": parts,
                }));
            }
            _ => {}
        }
    }
    (
        instructions.filter(|s| !s.is_empty()).map(Value::String),
        items,
    )
}

// ── the provider ────────────────────────────────────────────────────

struct ResponsesProvider {
    /// The kernel whose client cache this provider uses.
    kernel: Arc<Kernel>,
    self_id: AgentId,
    /// The pass's usage counter (its model and calling chat).
    usage: fantastic_ai::usage::Counter,
    endpoint: String,
    model: String,
    /// The key reader, awaited before EACH request.
    key: Arc<dyn KeySource>,
    max_tokens: i64,
    /// The record's `context_window`. A server may count the prompt AND the output against
    /// one window and refuse a cap the prompt leaves no room for: a pass whose `max_tokens`
    /// could overrun it ([`prompt_bound`]) sends none and gets the rest of the window.
    window: Option<i64>,
    /// The record's `temperature` and `top_p`, then its `sampling` object, merged VERBATIM
    /// into the body after the fixed fields; `sampling` may not name a
    /// key the provider sets itself ([`OWNED_KEYS`]).
    sampling: Map<String, Value>,
    /// The pass's effort (#965); `None` sends none.
    effort: Option<Effort>,
    /// The endpoint's reported prompt size and the last stop reason — ai_core
    /// calibrates on the first and refuses a cut fold summary on the second.
    report: ReportCell,
    /// The read clock: the longest the endpoint may go without a byte, headers
    /// included ([`within`]).
    stream_idle: Duration,
}

#[async_trait]
impl Provider for ResponsesProvider {
    fn model(&self) -> String {
        self.model.clone()
    }

    fn report(&self) -> ProviderReport {
        self.report.lock().expect("report poisoned").clone()
    }

    fn clear_prompt_tokens(&self) {
        let mut r = self.report.lock().expect("report poisoned");
        r.prompt_tokens = None;
        r.completion_tokens = None;
        r.cache_read = None;
        r.cache_write = None;
    }

    fn clear_stop_reason(&self) {
        self.report.lock().expect("report poisoned").stop_reason = None;
    }

    async fn chat(
        &self,
        messages: &[Value],
        max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        // The order: the endpoint, then the model, then the key (read
        // inside the pass, before the request).
        if self.endpoint.is_empty() {
            return Err(ProviderError::raised(REFUSALS.text("no_endpoint")));
        }
        if self.model.is_empty() {
            return Err(ProviderError::raised(REFUSALS.text("no_model")));
        }
        // THE KEY ORDER — `model, input, max_output_tokens, stream, store,
        // instructions, reasoning`, then the record's sampling knobs.
        let (instructions, items) = to_responses(messages);
        let mut body = Map::new();
        body.insert("model".into(), json!(self.model));
        body.insert("input".into(), json!(items));
        // A SIDE CALL'S OWN BOUND (a fold summary's budget) — else the chat's.
        let room = self
            .window
            .is_none_or(|w| self.max_tokens.saturating_add(prompt_bound(messages)) <= w);
        if let Some(n) = max_tokens
            .filter(|n| *n != 0)
            .or(room.then_some(self.max_tokens))
        {
            body.insert("max_output_tokens".into(), json!(n));
        }
        body.insert("stream".into(), json!(true));
        // STATELESS: the conversation is ai-core's, never the endpoint's.
        body.insert("store".into(), json!(false));
        if let Some(ins) = instructions {
            body.insert("instructions".into(), ins);
        }
        // THE EFFORT (#965): the API's reasoning effort, whose levels end at `high`
        if let Some(e) = self.effort {
            body.insert(
                "reasoning".into(),
                json!({"effort": e.at_most(Effort::High).name()}),
            );
        }
        for (k, v) in &self.sampling {
            body.insert(k.clone(), v.clone());
        }
        let body = Value::Object(body);
        // THE KEY, read before EACH request
        // in the headers; a refused read raises inside the pass.
        let key = self.key.key(&self.endpoint).await?.unwrap_or_default();
        let mut auth =
            reqwest::header::HeaderValue::from_str(&format!("Bearer {key}")).map_err(|e| {
                ProviderError::raised(REFUSALS.render("illegal_header", &[("e", &e.to_string())]))
            })?;
        auth.set_sensitive(true);
        if wire_on() {
            fantastic_kernel::elog!("{}", wire_request_line(&body, items.len()));
        }

        let mut attempt: u32 = 0;
        let resp = loop {
            let client =
                get_or_build_client(&self.kernel, &self.self_id).map_err(ProviderError::raised)?;
            let req = client
                .post(&self.endpoint)
                .header(reqwest::header::AUTHORIZATION, auth.clone())
                .json(&body);
            // The headers are part of the read clock too (#177).
            let sent = within(self.stream_idle, req.send())
                .await
                .map_err(|s| s.error(BACKEND, &self.endpoint))?;
            let resp =
                sent.map_err(|e| ProviderError::transport(format!("http: {}", error_chain(&e))))?;
            let code = resp.status().as_u16();
            if code < 400 {
                break resp;
            }
            let stated = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let ctype = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            let detail = match resp.bytes().await {
                Ok(b) => String::from_utf8_lossy(&b).into_owned(),
                Err(e) => {
                    return Err(ProviderError::transport(format!(
                        "http: {}",
                        error_chain(&e)
                    )))
                }
            };
            if !(TRANSPORT_CODES.contains(&code)
                && !ctype.to_lowercase().contains("json")
                && attempt < RETRIES)
            {
                // the shared classifier: a 5xx is the link, a 401 or 404 no retry mends
                return Err(ProviderError::raised(format!("responses {code}: {detail}"))
                    .for_status(code)
                    .stated_wait(stated.as_deref()));
            }
            attempt += 1;
            let ctype_shown = if ctype.is_empty() {
                REFUSALS.text("no_content_type")
            } else {
                ctype.as_str()
            };
            fantastic_kernel::elog!(
                "[responses] {code} ({ctype_shown}) — transport error, retry {attempt}/{RETRIES}"
            );
            tokio::time::sleep(Duration::from_secs_f64(BACKOFF * f64::from(attempt))).await;
        };

        self.usage.request();
        Ok(consume_sse(
            resp,
            SseState::new(
                Arc::clone(&self.report),
                self.usage.clone(),
                max_tokens.is_some(),
            ),
            self.stream_idle,
            self.endpoint.clone(),
        ))
    }
}

/// Per-line SSE decode state.
struct SseState {
    buf: Vec<u8>,
    /// The terminal response object (`response.completed` / `.incomplete`) —
    /// `None` until one arrives. A stream that ends without one did not finish.
    final_response: Option<Value>,
    /// Set once the terminal event arrived: nothing after it is read.
    stop: bool,
    /// The `type` of every `response.output_item.added` item, in order.
    /// The one fact that tells "the model wrote a native call" from "the
    /// connection died before any content". A missing type appends `None`.
    kinds: Vec<Value>,
    wrap: fantastic_ai::think::ThinkWrap,
    report: ReportCell,
    /// The agent's counts: the terminal response's `usage` adds to them
    /// ([`fantastic_ai::usage`]).
    usage: fantastic_ai::usage::Counter,
    /// A BOUNDED side call (`max_tokens` given): stopping at the bound is an
    /// ANSWER, not a fault — the caller reads `stop_reason`.
    bounded: bool,
}

impl SseState {
    fn new(report: ReportCell, usage: fantastic_ai::usage::Counter, bounded: bool) -> Self {
        Self {
            buf: Vec::new(),
            final_response: None,
            stop: false,
            kinds: Vec::new(),
            wrap: fantastic_ai::think::ThinkWrap::new(fantastic_ai::grammar::Grammar::shipped()),
            report,
            usage,
            bounded,
        }
    }

    fn status(&self) -> Value {
        self.final_response
            .as_ref()
            .and_then(|r| r.get("status"))
            .cloned()
            .unwrap_or(Value::Null)
    }

    fn reason(&self) -> Value {
        self.final_response
            .as_ref()
            .and_then(|r| r.get("incomplete_details"))
            .and_then(|d| d.get("reason"))
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// Whether the stream stopped at its output bound ([`Self::finish`] recorded it).
    fn at_bound(&self) -> bool {
        self.report
            .lock()
            .expect("report poisoned")
            .stop_reason
            .as_deref()
            == Some("max_tokens")
    }

    /// The stream ended: record the stop reason, then the terminality verdict.
    /// The stop reason: `"max_tokens" if reason == "max_output_tokens" else (reason or
    /// status)`; a bounded side call cut at its bound is an answer; anything but
    /// `completed` is a loud error naming what the stream contained.
    fn finish(&self) -> Option<String> {
        let status = self.status();
        let reason = self.reason();
        let named = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let stop = if reason.as_str() == Some("max_output_tokens") {
            Some("max_tokens".to_string())
        } else {
            named(&reason).or_else(|| named(&status))
        };
        self.report.lock().expect("report poisoned").stop_reason = stop.clone();
        if self.bounded && stop.as_deref() == Some("max_tokens") {
            return None;
        }
        if status.as_str() == Some("completed") {
            return None;
        }
        let tail = if self.final_response.is_none() {
            REFUSALS.text("cut_mid_stream")
        } else {
            ""
        };
        Some(REFUSALS.render(
            "ended_without_completing",
            &[
                ("status", &py_repr_value(&status)),
                ("reason", &py_repr_value(&reason)),
                ("items", &py_repr_value(&Value::Array(self.kinds.clone()))),
                ("tail", tail),
            ],
        ))
    }
}

/// Decode ONE `data:` line into the events it produces. `Err` is terminal.
fn decode_sse_line(st: &mut SseState, line: &str) -> Result<Vec<ProviderEvent>, ProviderError> {
    let mut out: Vec<ProviderEvent> = Vec::new();
    if !line.starts_with("data:") {
        return Ok(out);
    }
    let data = line[5..].trim();
    if data.is_empty() {
        return Ok(out);
    }
    let Ok(obj) = serde_json::from_str::<Value>(data) else {
        return Ok(out);
    };
    let etype = obj.get("type").and_then(Value::as_str).unwrap_or("");
    if REASONING_DELTAS.contains(&etype) {
        // BOTH CHANNELS ARE READ: a pass spent thinking would otherwise arrive
        // EMPTY, and a call written mid-thought would be lost with it.
        if let Some(t) = obj.get("delta").and_then(Value::as_str) {
            if !t.is_empty() {
                if let Some(m) = st.wrap.open_marker() {
                    out.push(ProviderEvent::Token(m.to_string()));
                }
                out.push(ProviderEvent::Token(t.to_string()));
            }
        }
        return Ok(out);
    }
    if TEXT_DELTAS.contains(&etype) {
        if let Some(t) = obj.get("delta").and_then(Value::as_str) {
            if !t.is_empty() {
                if let Some(m) = st.wrap.close_marker() {
                    out.push(ProviderEvent::Token(m.to_string()));
                }
                out.push(ProviderEvent::Token(t.to_string()));
            }
        }
        return Ok(out);
    }
    match etype {
        // A NATIVE function_call ITEM IS A LOUD ERROR — JSON arguments this kernel
        // does not read; a silent drop would end the pass with the call lost.
        "response.output_item.added" => {
            let item = obj.get("item").cloned().unwrap_or(json!({}));
            let kind = item.get("type").cloned().unwrap_or(Value::Null);
            st.kinds.push(kind.clone());
            // A REASONING ITEM IS THINKING (#973), text or none: the span opens here
            if kind.as_str() == Some("reasoning") {
                if let Some(m) = st.wrap.open_marker() {
                    out.push(ProviderEvent::Token(m.to_string()));
                }
            }
            if kind.as_str() == Some("function_call") {
                let name = item.get("name").cloned().unwrap_or(Value::Null);
                return Err(ProviderError::raised(REFUSALS.render(
                    "native_function_call",
                    &[("name", &py_repr_value(&name))],
                )));
            }
        }
        // ... and closes when the item is done
        "response.output_item.done" => {
            if obj["item"]["type"].as_str() == Some("reasoning") {
                if let Some(m) = st.wrap.close_marker() {
                    out.push(ProviderEvent::Token(m.to_string()));
                }
            }
        }
        "response.completed" | "response.incomplete" => {
            let resp = obj.get("response").cloned().unwrap_or(json!({}));
            // PROVIDER-REPORTED USAGE — what the window really held.
            let n = resp
                .get("usage")
                .and_then(|u| u.get("input_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let output = resp
                .get("usage")
                .and_then(|u| u.get("output_tokens"))
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let cached = resp
                .get("usage")
                .and_then(|u| u.get("input_tokens_details"))
                .and_then(|d| d.get("cached_tokens"))
                .and_then(Value::as_i64);
            {
                let mut r = st.report.lock().expect("report poisoned");
                r.prompt_tokens = (n != 0).then_some(n);
                r.completion_tokens = (output != 0).then_some(output);
                r.cache_read = cached;
            }
            if resp.get("usage").is_some_and(Value::is_object) {
                st.usage.add_openai(&json!({
                    "prompt_tokens": n,
                    "completion_tokens": output,
                    "prompt_tokens_details": {"cached_tokens": cached},
                }));
            }
            st.final_response = Some(resp);
            // A pass spent ENTIRELY reasoning ends inside the span — balance it.
            if let Some(m) = st.wrap.close_marker() {
                out.push(ProviderEvent::Token(m.to_string()));
            }
            st.stop = true;
        }
        "response.failed" => {
            let err = obj
                .get("response")
                .and_then(|r| r.get("error"))
                .cloned()
                .unwrap_or(Value::Null);
            return Err(ProviderError::in_stream(
                REFUSALS.render(
                    "stream_failed",
                    &[("error", &fantastic_ai::helpers::shown(&err))],
                ),
                fantastic_ai::provider::in_stream_kind(&err),
            ));
        }
        "error" => {
            // The event's own `code`, else the nested error's `code` or `type`.
            let top = obj.get("code").and_then(Value::as_str).unwrap_or("");
            let code = if fantastic_ai::provider::in_stream_class(top)
                == fantastic_ai::provider::ErrorClass::Pass
            {
                obj.get("error")
                    .map_or(top, fantastic_ai::provider::in_stream_kind)
            } else {
                top
            };
            return Err(ProviderError::in_stream(
                REFUSALS.render(
                    "stream_error",
                    &[("error", &fantastic_ai::helpers::shown(&obj))],
                ),
                code,
            ));
        }
        _ => {} // created / in_progress / *.done / content_part.* — ignored
    }
    Ok(out)
}

/// `FANTASTIC_AI_WIRE=1` prints the outgoing budget and each completion's terminal
/// status with its item types — two lines, nothing else.
fn wire_on() -> bool {
    std::env::var("FANTASTIC_AI_WIRE").as_deref() == Ok("1")
}

/// The request line, `[wire] -> max_output_tokens={…} items={n}`.
fn wire_request_line(body: &Value, items: usize) -> String {
    format!(
        "[wire] -> max_output_tokens={} items={}",
        body["max_output_tokens"], items
    )
}

/// The reply line, `[wire] <- status=… reason=… items=…`.
fn wire_reply_line(st: &SseState) -> String {
    format!(
        "[wire] <- status={} reason={} items={}",
        py_repr_value(&st.status()),
        py_repr_value(&st.reason()),
        py_repr_value(&Value::Array(st.kinds.clone()))
    )
}

/// The SSE body as a LIVE stream of events — one per delta, the terminality
/// verdict last, so a cut completion fails loudly instead of reading as finished.
fn consume_sse(
    resp: reqwest::Response,
    st: SseState,
    stream_idle: Duration,
    endpoint: String,
) -> ProviderStream {
    let inner = resp.bytes_stream();
    let init = (inner, st, VecDeque::new(), false);
    Box::pin(futures_util::stream::unfold(
        init,
        move |(mut inner, mut st, mut pending, mut finished)| {
            let endpoint = endpoint.clone();
            async move {
                loop {
                    if let Some(ev) = pending.pop_front() {
                        return Some((ev, (inner, st, pending, finished)));
                    }
                    if finished {
                        return None;
                    }
                    // THE READ CLOCK: a body quiet for the idle window is a stalled
                    // stream, and the pass fails with its error row (#177).
                    let chunk = match within(stream_idle, inner.next()).await {
                        Ok(chunk) => chunk,
                        Err(stalled) => {
                            finished = true;
                            pending.push_back(Err(stalled.error(BACKEND, &endpoint)));
                            continue;
                        }
                    };
                    let Some(chunk_res) = chunk else {
                        finished = true;
                        // A span the stream never closed is balanced before the verdict.
                        if let Some(m) = st.wrap.close_marker() {
                            pending.push_back(Ok(ProviderEvent::Token(m.to_string())));
                        }
                        if wire_on() {
                            fantastic_kernel::elog!("{}", wire_reply_line(&st));
                        }
                        // no terminal event arrived: the link dropped
                        if let Some(why) = st.finish() {
                            pending.push_back(Err(ProviderError::transport(why)));
                        }
                        continue;
                    };
                    match chunk_res {
                        Ok(bytes) => st.buf.extend_from_slice(&bytes),
                        Err(e) => {
                            finished = true;
                            pending.push_back(Err(ProviderError::transport(format!(
                                "stream: {}",
                                error_chain(&e)
                            ))));
                            continue;
                        }
                    }
                    while let Some(nl) = st.buf.iter().position(|b| *b == b'\n') {
                        let line_bytes: Vec<u8> = st.buf.drain(..=nl).collect();
                        let line = String::from_utf8_lossy(&line_bytes[..line_bytes.len() - 1])
                            .trim_end_matches('\r')
                            .to_string();
                        match decode_sse_line(&mut st, &line) {
                            Ok(events) => pending.extend(events.into_iter().map(Ok)),
                            Err(e) => {
                                finished = true;
                                pending.push_back(Err(e));
                                break;
                            }
                        }
                        if st.stop {
                            finished = true;
                            if wire_on() {
                                fantastic_kernel::elog!("{}", wire_reply_line(&st));
                            }
                            if let Some(why) = st.finish() {
                                let e = ProviderError::raised(why);
                                // a main pass cut at its output bound: the error takes the
                                // text streamed before it with it ([`ProviderError::cut`])
                                pending.push_back(Err(if st.at_bound() { e.cut() } else { e }));
                            }
                            break;
                        }
                    }
                }
            }
        },
    ))
}

// ── bundle impl ─────────────────────────────────────────────────────

/// What the bundle is for — its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// `sampling`: the numbers the Responses API names, each a number; any other key is the
/// runner's own and goes as it is written.
#[derive(JsonSchema)]
#[allow(dead_code)]
struct Sampling {
    temperature: Option<f64>,
    top_p: Option<f64>,
    top_logprobs: Option<i64>,
    max_tool_calls: Option<i64>,
}

/// The fields a responses_backend record carries.
#[derive(Debug, JsonSchema)]
pub struct ResponsesRecord {
    /// The full Responses API URL (…/v1/responses).
    #[schemars(length(min = 1))]
    pub endpoint: String,
    /// The model name (absent: the call's `model`, else `default_model`).
    pub model: Option<String>,
    /// The read clock of the answer stream.
    #[serde(flatten)]
    pub clock: fantastic_ai::record::StreamClock,
    /// How the conversation is kept in the model's view.
    pub caching: Option<fantastic_ai::record::CachingMode>,
    /// Runner params merged verbatim into the request body.
    #[schemars(with = "Option<Sampling>")]
    pub sampling: Option<Map<String, Value>>,
    /// The credential store and ref holding the key, read at each request.
    pub credentials: Credentials,
    /// The memory store agent that keeps this agent's settings (e.g. a ram_store).
    pub memory_store_id: String,
    /// The fields every provider takes.
    #[serde(flatten)]
    pub provider: ProviderRecord,
    /// The request knobs this provider sends with every pass, loaded from its own settings (#632).
    #[serde(flatten)]
    pub knobs: fantastic_ai::record::RequestKnobs,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; ResponsesRecord);

/// The OpenAI Responses-API backend bundle.
pub struct ResponsesBundle;

#[async_trait]
impl Handler for ResponsesBundle {
    type Call = metered::Call;

    fn name(&self) -> &str {
        "responses_backend"
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        metered::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &RECORD
    }

    /// Drawn by the view every provider ships ([`fantastic_ai::provider_renderer`]).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(fantastic_ai::provider_renderer(&[
            "endpoint",
            "model",
            "credentials",
        ]))
    }

    /// The default model and the listed models (`fantastic_ai::PROVIDER_RATATUI`).
    fn ratatui(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(fantastic_ai::PROVIDER_RATATUI.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        // `usage` is this agent's counts; every other verb is a provider verb
        let call = match call.provider() {
            Ok(call) => call,
            Err(a) => {
                let reset = a.reset == Some(true);
                let counts = fantastic_ai::usage::off(kernel, agent_id, move |k, id| {
                    fantastic_ai::usage::reply(k, id, BACKEND, reset)
                });
                return Ok(Some(counts.await));
            }
        };
        // THE PROVIDER VERBS (`complete`, `models`, `set_default_model`): an AI chat completes here
        fantastic_ai::remote_provider::handle(
            agent_id,
            call,
            kernel,
            Some(fantastic_ai::remote_provider::Keys {
                backend: BACKEND,
                required: true,
            }),
            None,
            {
                let (id, k) = (agent_id.clone(), Arc::clone(kernel));
                move |m, key, usage| build_provider_with(&k, &id, m, key, usage)
            },
            Some({
                let meta = helpers::agent_meta(agent_id, kernel);
                let set = meta.get("endpoint").and_then(Value::as_str);
                let endpoint = set.unwrap_or("").trim_end_matches('/').to_string();
                move |key: Arc<dyn KeySource>| async move {
                    // the list stands beside `/responses`
                    let Some(base) = endpoint.strip_suffix("/responses") else {
                        return Err(REFUSALS.render("no_list_url", &[("endpoint", &endpoint)]));
                    };
                    served_models(&endpoint, &format!("{base}/models"), key.as_ref()).await
                }
            }),
            || reflect_reply(agent_id, kernel),
        )
        .await
    }

    /// The kernel is killing a task of this agent: close the in-flight pass out
    /// for the caller before the substrate drops the future.
    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        verbs::on_cancel(agent_id, &task_id.0.to_string(), kernel).await
    }

    /// An image's bytes for a request (#622): a `complete` with `image`, the bytes the
    /// body at `data`, kept for the `complete` of its `rid`
    /// ([`fantastic_ai::image_bytes::on_binary`]). Every other call is `handle`'s.
    async fn handle_binary(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        body: Option<fantastic_kernel::outcome::Blob>,
        kernel: &Arc<Kernel>,
    ) -> Result<(Reply, Option<fantastic_kernel::outcome::Blob>), BundleError> {
        if let metered::Call::Complete(a) = &call {
            let image = a.image.as_ref();
            if let Some(r) = fantastic_ai::image_bytes::on_binary(
                kernel,
                agent_id.as_str(),
                BACKEND,
                &a.rid,
                image,
                body,
            ) {
                return Ok((Some(r), None));
            }
        }
        Ok((Handler::handle(self, agent_id, call, kernel).await?, None))
    }

    /// A graceful stop writes the usage total its writer still owes (#1321).
    async fn on_shutdown(
        &self,
        agent_id: &AgentId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        fantastic_ai::usage::off(kernel, agent_id, fantastic_ai::usage::flush).await;
        Ok(())
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        drop_cached_client(kernel, agent_id);
        // this agent's counts go with it: an id re-created later starts clean
        fantastic_ai::usage::off(kernel, agent_id, fantastic_ai::usage::forget).await;
        verbs::on_delete(agent_id, kernel).await;
        Ok(())
    }
}

/// The provider this agent is configured for — built per call from the record
/// with the key read for the pass from the record's
/// `credentials` (a step before it, #795).
/// The record is passed in (`complete` lays the pass's `model` over the agent's).
fn build_provider_with(
    kernel: &Arc<Kernel>,
    agent_id: &AgentId,
    meta: Map<String, Value>,
    key: Arc<dyn KeySource>,
    usage: fantastic_ai::usage::Counter,
) -> Arc<dyn Provider> {
    // The argument order: `endpoint`, `model`, `max_tokens`, then the
    // provider's own check of `sampling`.
    // `endpoint` and `model` are REQUIRED on the record — nothing is guessed.
    let (endpoint, model) = match (
        helpers::required_meta(&meta, "endpoint", BACKEND),
        helpers::required_meta(&meta, "model", BACKEND),
    ) {
        (Ok(e), Ok(m)) => (e, m),
        (Err(e), _) | (_, Err(e)) => return Arc::new(Unconfigured(e)),
    };
    // the provider's knob (#632), else the default
    let max_tokens = meta
        .get("max_tokens")
        .and_then(Value::as_i64)
        .unwrap_or(DEFAULT_PASS_TOKENS);
    let raw_sampling = meta.get("sampling").and_then(Value::as_object);
    let mut owned: Vec<&str> = raw_sampling
        .map(|m| {
            m.keys()
                .map(String::as_str)
                .filter(|k| OWNED_KEYS.contains(k))
                .collect()
        })
        .unwrap_or_default();
    if !owned.is_empty() {
        owned.sort_unstable();
        return Arc::new(Unconfigured(ProviderError::value_error(
            REFUSALS.render("sampling_owned", &[("keys", &owned.join(", "))]),
        )));
    }
    // the record's knobs the API takes, then `sampling`: a key it names too stands
    let mut sampling: Map<String, Value> = knobs_of(&meta)
        .into_iter()
        .filter(|(k, _)| ["temperature", "top_p"].contains(&k.as_str()))
        .collect();
    sampling.extend(
        raw_sampling
            .into_iter()
            .flatten()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    let stream_idle = stream_idle_of(&meta);
    Arc::new(ResponsesProvider {
        kernel: Arc::clone(kernel),
        self_id: agent_id.clone(),
        usage,
        endpoint,
        model,
        key,
        max_tokens,
        window: meta.get("context_window").and_then(Value::as_i64),
        sampling,
        effort: effort_of(&meta),
        report: ReportCell::default(),
        stream_idle,
    })
}

/// THE MODELS THE SERVER SERVES: `GET {url}` with the key of `endpoint`.
///
/// # Errors
/// Why there is no list: the key, the link, the server's status, a body that is none.
async fn served_models(
    endpoint: &str,
    url: &str,
    key: &dyn KeySource,
) -> Result<Vec<String>, String> {
    let secret = key.key(endpoint).await.map_err(|e| e.to_string())?;
    let client = reqwest::Client::builder()
        .connect_timeout(LIST_CONNECT)
        .timeout(LIST_READ)
        .build()
        .map_err(|e| e.to_string())?;
    let mut req = client.get(url);
    if let Some(k) = secret.filter(|k| !k.is_empty()) {
        req = req.bearer_auth(k);
    }
    let unreachable = || REFUSALS.render("list_unreachable", &[("url", url)]);
    let resp = req.send().await.map_err(|_| unreachable())?;
    let code = resp.status().as_u16();
    if code != 200 {
        return Err(REFUSALS.render("list_status", &[("url", url), ("code", &code.to_string())]));
    }
    let body = resp.text().await.map_err(|_| unreachable())?;
    fantastic_ai::remote_provider::listed_in(&body, "data", "id")
        .ok_or_else(|| REFUSALS.render("no_list", &[("url", url)]))
}

/// How long the model list may take: to reach the server, and as a whole.
const LIST_CONNECT: std::time::Duration = std::time::Duration::from_secs(5);
const LIST_READ: std::time::Duration = std::time::Duration::from_secs(30);

/// Request-body keys this provider sets itself; `sampling` may not touch them.
const OWNED_KEYS: [&str; 7] = [
    "model",
    "input",
    "instructions",
    "max_output_tokens",
    "stream",
    "store",
    "reasoning",
];

/// `reflect` with no extra fields.
fn reflect_reply(agent_id: &AgentId, kernel: &Kernel) -> Value {
    Value::Object(verbs::reflect_base(agent_id, kernel, MAN, CFG.model_window))
}

#[cfg(test)]
mod tests;

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));
