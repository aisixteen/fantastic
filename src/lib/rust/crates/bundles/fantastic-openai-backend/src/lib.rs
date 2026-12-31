//! openai_backend — a provider on any OpenAI-compatible `/chat/completions`
//! server (llama.cpp's llama-server, LM Studio, …). Streams raw text tokens.
//! Thin shell over `fantastic-ai-core`, as `ollama_backend` is: this crate
//! supplies only the `Provider` (SSE transport) + a `Bundle` that dispatches
//! every verb through ai-core.
//!
//! ### HTTP
//!
//! `POST {endpoint}/chat/completions` with `{model, messages, stream:true,
//! stream_options:{include_usage:true}, max_tokens, temperature?, top_p?, stop?,
//! reasoning_effort?}` and the record's other sampling knobs (`stop`: the provider's knob, #632; `reasoning_effort`: the pass's effort,
//! #965, `low|medium|high`, our `max` its `high`) → SSE; each
//! `data:` line carries `{choices:[{delta:{content?, reasoning_content?}}]}`
//! and the last one the `usage`. BOTH text channels are read (a reasoning model
//! streams its deliberation as `reasoning_content`, some servers as
//! `reasoning`); the deliberation is wrapped in `<think>…</think>` once per pass
//! (`fantastic_ai::think`). RAW MODE: NO `tools` array is sent and NO
//! `tool_calls` are read — ai-core reads the calls from the finished
//! content text through the dialect layer.
//!
//! IMAGES (#622): a request's image bytes come on the binary path
//! ([`fantastic_ai::image_bytes`]); a message with images is sent with `content` as
//! parts, each image an `image_url` with a `data:` URL before the text.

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
use fantastic_ai::think::ThinkWrap;
use fantastic_ai::{agent_loop::BackendConfig, helpers, verbs};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel, TaskId};
use futures_util::StreamExt;
use schemars::JsonSchema;
use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

/// `handler_module` key under which this bundle registers.
pub const HANDLER_MODULE: &str = "openai_backend.tools";

/// The name a required-field refusal carries.
const BACKEND: &str = "openai_backend";

const CFG: BackendConfig = BackendConfig {
    name: "openai_backend",
    // the server's window is the record's to name (`context_window`)
    model_window: fantastic_ai::constants::DEFAULT_CONTEXT_WINDOW,
};

/// The sampling knobs sent under their own names when the record sets them, beside
/// `temperature`, `top_p` and `stop`; one the server does not take is its refusal to say.
const SAMPLING: [&str; 7] = [
    "top_k",
    "min_p",
    "presence_penalty",
    "frequency_penalty",
    "repetition_penalty",
    "no_repeat_ngram_size",
    "seed",
];

// ── provider (SSE transport) ────────────────────────────────────────

struct OpenAiProvider {
    endpoint: String,
    model: String,
    /// The chat's `temperature` knob; `None` sends none, so the server's own setting applies.
    temperature: Option<f64>,
    /// The chat's `top_p` knob; `None` sends none, so the server's own setting applies.
    top_p: Option<f64>,
    max_tokens: u64,
    /// The record's `context_window`. A server may count the prompt AND the output against
    /// one window and refuse a cap the prompt leaves no room for: a pass whose `max_tokens`
    /// could overrun it ([`prompt_bound`]) sends none and gets the rest of the window.
    window: Option<i64>,
    /// The record's other sampling knobs ([`SAMPLING`]), sent as they are named.
    sampling: Map<String, Value>,
    /// The chat's `stop` knob (fantastic#632): strings that end the completion, sent as is.
    stop: Option<Value>,
    /// The pass's effort (#965); `None` sends none.
    effort: Option<Effort>,
    key: Arc<dyn KeySource>,
    report: ReportCell,
    /// The agent's counts: each answered request and its reply's `usage` add to them
    /// ([`fantastic_ai::usage`]).
    usage: fantastic_ai::usage::Counter,
    stream_idle: Duration,
}

#[async_trait]
impl Provider for OpenAiProvider {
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
        if self.model.is_empty() {
            return Err(ProviderError::raised(REFUSALS.text("no_model")));
        }
        // the agent's cache marks are anthropic's; the OpenAI wire takes role and content
        // only, a message's images as `image_url` parts of its content (#622)
        let messages: Vec<Value> = messages
            .iter()
            .map(|m| {
                let mut m = m.clone();
                if let Some(o) = m.as_object_mut() {
                    o.remove(fantastic_ai::caching::CACHE_MARK);
                }
                fantastic_ai::image_bytes::to_openai_content(&mut m);
                m
            })
            .collect();
        // A SIDE CALL'S OWN BOUND (a fold summary's budget) — else the record's.
        let cap = max_tokens
            .map(|n| n.max(1) as u64)
            .unwrap_or(self.max_tokens);
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
            "stream_options": {"include_usage": true},
        });
        let room = self.window.is_none_or(|w| {
            i64::try_from(cap)
                .unwrap_or(i64::MAX)
                .saturating_add(prompt_bound(&messages))
                <= w
        });
        if max_tokens.is_some() || room {
            body["max_tokens"] = json!(cap);
        }
        if let (Some(t), Some(obj)) = (self.temperature, body.as_object_mut()) {
            obj.insert("temperature".into(), json!(t));
        }
        if let (Some(p), Some(obj)) = (self.top_p, body.as_object_mut()) {
            obj.insert("top_p".into(), json!(p));
        }
        if let Some(obj) = body.as_object_mut() {
            obj.extend(self.sampling.clone());
        }
        if let (Some(stop), Some(obj)) = (&self.stop, body.as_object_mut()) {
            obj.insert("stop".into(), stop.clone());
        }
        // THE EFFORT (#965): the server's `reasoning_effort`, whose levels end at `high`
        if let (Some(e), Some(obj)) = (self.effort, body.as_object_mut()) {
            obj.insert(
                "reasoning_effort".into(),
                json!(e.at_most(Effort::High).name()),
            );
        }
        let url = format!("{}/chat/completions", self.endpoint.trim_end_matches('/'));
        let key = self
            .key
            .key(&self.endpoint)
            .await?
            .filter(|k| !k.is_empty());
        let mut req = reqwest::Client::new().post(&url).json(&body);
        if let Some(key) = &key {
            req = req.bearer_auth(key);
        }
        let sent = within(self.stream_idle, req.send())
            .await
            .map_err(|s| s.error(BACKEND, &self.endpoint))?;
        let resp = sent.map_err(|e| {
            ProviderError::transport(REFUSALS.render("request_failed", &[("e", &e.to_string())]))
        })?;
        if !resp.status().is_success() {
            let code = resp.status().as_u16();
            let stated = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let text = resp.text().await.unwrap_or_default();
            let error = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| {
                    let e = v.get("error")?;
                    e.get("message")
                        .and_then(Value::as_str)
                        .or_else(|| e.as_str())
                        .map(str::to_string)
                })
                .unwrap_or(text);
            return Err(ProviderError {
                message: REFUSALS.render(
                    "status_code",
                    &[("error", &error), ("code", &code.to_string())],
                ),
                kind: "ResponseError",
                // the shared classifier: a 5xx is the link, a 401 or 404 no retry mends
                class: fantastic_ai::provider::http_class(code),
                retry_after: None,
                text: None,
            }
            .stated_wait(stated.as_deref()));
        }
        self.usage.request();
        let st = SseState {
            buf: Vec::new(),
            wrap: ThinkWrap::new(fantastic_ai::grammar::Grammar::shipped()),
            saw_end: false,
            report: Arc::clone(&self.report),
            usage: self.usage.clone(),
            // a main pass runs at the record's bound; a side call names its own
            main_pass_max: max_tokens.is_none().then_some(cap),
        };
        Ok(consume_sse(
            resp,
            st,
            self.stream_idle,
            self.endpoint.clone(),
        ))
    }
}

/// The SSE body as a LIVE stream of content tokens, per `data:` line.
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
                        if !st.buf.is_empty() {
                            let line = std::mem::take(&mut st.buf);
                            decode_line(&line, &mut st, &mut pending);
                        }
                        if let Some(m) = st.wrap.close_marker() {
                            pending.push_back(Ok(ProviderEvent::Token(m.to_string())));
                        }
                        if !st.saw_end {
                            pending.push_back(Err(ProviderError::transport(
                                REFUSALS.render("no_finish_reason", &[("endpoint", &endpoint)]),
                            )));
                        } else if let Some(e) = main_pass_cut(&st) {
                            pending.push_back(Err(e));
                        }
                        continue;
                    };
                    match chunk_res {
                        Ok(bytes) => st.buf.extend_from_slice(&bytes),
                        Err(e) => {
                            finished = true;
                            pending.push_back(Err(ProviderError::transport(
                                REFUSALS.render("stream_error_in", &[("e", &e.to_string())]),
                            )));
                            continue;
                        }
                    }
                    while let Some(pos) = st.buf.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = st.buf.drain(..=pos).collect();
                        decode_line(&line[..line.len() - 1], &mut st, &mut pending);
                        if pending.back().is_some_and(Result::is_err) {
                            // An in-stream error ends the pass: nothing after it is read.
                            finished = true;
                            st.buf.clear();
                            break;
                        }
                    }
                }
            }
        },
    ))
}

struct SseState {
    buf: Vec<u8>,
    wrap: ThinkWrap,
    /// The answer's end arrived (a `finish_reason`, or `[DONE]`): a body that closes
    /// without one was cut, and its text must never read as an answer.
    saw_end: bool,
    report: ReportCell,
    /// The agent's counts: the reply's `usage` adds to them.
    usage: fantastic_ai::usage::Counter,
    /// The bound of a MAIN pass (none for a side call, which passed its own).
    main_pass_max: Option<u64>,
}

/// A CUT: a bounded side call (a fold summary) that stopped at its bound got what it
/// asked for, and its caller reads the stop reason. A MAIN pass that stopped at the
/// record's `max_tokens` did not finish: it fails, naming the cut — the contract every
/// backend keeps. The error takes the text streamed before it with it
/// ([`ProviderError::cut`]): the chat runs its finished calls, or keeps it above the error.
fn main_pass_cut(st: &SseState) -> Option<ProviderError> {
    let cut = st
        .report
        .lock()
        .expect("report poisoned")
        .stop_reason
        .as_deref()
        == Some("max_tokens");
    let bound = st.main_pass_max.filter(|_| cut)?;
    Some(
        ProviderError::raised(REFUSALS.render(
            "cut_at_max_tokens",
            &[("backend", BACKEND), ("bound", &bound.to_string())],
        ))
        .cut(),
    )
}

/// One SSE line: `data: {json}` (or `data: [DONE]`); anything else is skipped.
fn decode_line(
    line: &[u8],
    st: &mut SseState,
    out: &mut VecDeque<Result<ProviderEvent, ProviderError>>,
) {
    let line = String::from_utf8_lossy(line);
    let line = line.trim_end_matches('\r');
    let Some(data) = line.strip_prefix("data:") else {
        return;
    };
    let data = data.trim_start();
    if data == "[DONE]" {
        st.saw_end = true;
        return;
    }
    if data.is_empty() {
        return;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(data) else {
        return;
    };
    // An `{"error": {..}}` line after the 200 is a failed pass, not an end of stream (issue #945).
    if let Some(err) = parsed.get("error").filter(|e| e.is_object()) {
        out.push_back(Err(ProviderError::in_stream_error(
            REFUSALS.text("stream_error"),
            err,
        )));
        return;
    }
    st.saw_end |= parsed["choices"][0]["finish_reason"].is_string();
    note_usage(&parsed, &st.report, &st.usage);
    decode_chunk_into(&parsed, &mut st.wrap, out);
}

/// `usage` (the last chunk, with `include_usage`), added to the agent's counts, and
/// `finish_reason` (`length` ⇒ `max_tokens`: the output stopped at its bound).
fn note_usage(chunk: &Value, report: &ReportCell, counts: &fantastic_ai::usage::Counter) {
    fantastic_ai::think::note_openai_usage(chunk, report);
    if let Some(u) = chunk.get("usage").filter(|u| u.is_object()) {
        counts.add_openai(u);
    }
}

/// One chunk's `choices[0].delta` into tokens, reading BOTH text channels.
fn decode_chunk_into(
    parsed: &Value,
    wrap: &mut ThinkWrap,
    out: &mut VecDeque<Result<ProviderEvent, ProviderError>>,
) {
    let Some(delta) = parsed
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("delta"))
    else {
        return;
    };
    let think = delta
        .get("reasoning_content")
        .and_then(Value::as_str)
        .or_else(|| delta.get("reasoning").and_then(Value::as_str))
        .unwrap_or("");
    if !think.is_empty() {
        if let Some(m) = wrap.open_marker() {
            out.push_back(Ok(ProviderEvent::Token(m.to_string())));
        }
        out.push_back(Ok(ProviderEvent::Token(think.to_string())));
    }
    // RAW: text only. ai-core reads any calls out of the finished text.
    let content = delta.get("content").and_then(Value::as_str).unwrap_or("");
    if !content.is_empty() {
        if let Some(m) = wrap.close_marker() {
            out.push_back(Ok(ProviderEvent::Token(m.to_string())));
        }
        out.push_back(Ok(ProviderEvent::Token(content.to_string())));
    }
}

// ── bundle impl ─────────────────────────────────────────────────────

const MAN: &str = include_str!("res/man.txt");

/// The fields an openai_backend record carries.
#[derive(Debug, JsonSchema)]
pub struct OpenAiRecord {
    /// The server's base URL, up to `/v1` (the provider appends `/chat/completions`).
    #[schemars(length(min = 1))]
    pub endpoint: String,
    /// The model name the server serves.
    pub model: Option<String>,
    /// The read clock of the answer stream.
    #[serde(flatten)]
    pub clock: fantastic_ai::record::StreamClock,
    /// How the conversation is kept in the model's view.
    pub caching: Option<fantastic_ai::record::CachingMode>,
    /// A door's key, when the server sits behind one — absent = no header.
    pub credentials: Option<Credentials>,
    /// The memory store agent that keeps this agent's settings (e.g. a ram_store).
    pub memory_store_id: String,
    /// The fields every provider takes.
    #[serde(flatten)]
    pub provider: ProviderRecord,
    /// The request knobs this provider sends with every pass, loaded from its own settings (#632).
    #[serde(flatten)]
    pub knobs: fantastic_ai::record::RequestKnobs,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; OpenAiRecord);

/// The OpenAI-compatible backend bundle.
pub struct OpenAiBackendBundle;

#[async_trait]
impl Handler for OpenAiBackendBundle {
    type Call = metered::Call;

    fn name(&self) -> &str {
        "openai_backend"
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
        Some(fantastic_ai::provider_renderer(&["endpoint", "model"]))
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
        fantastic_ai::remote_provider::handle(
            agent_id,
            call,
            kernel,
            Some(KEYS),
            None,
            move |meta, key, usage| build_provider_with(meta, key, usage),
            Some({
                let endpoint = endpoint_of(&helpers::agent_meta(agent_id, kernel));
                move |key: Arc<dyn KeySource>| async move {
                    let url = format!("{endpoint}/models");
                    served_models(&endpoint, &url, key.as_ref()).await
                }
            }),
            || reflect_reply(agent_id, kernel),
        )
        .await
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
        // this agent's counts go with it: an id re-created later starts clean
        fantastic_ai::usage::off(kernel, agent_id, fantastic_ai::usage::forget).await;
        verbs::on_delete(agent_id, kernel).await;
        Ok(())
    }

    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        verbs::on_cancel(agent_id, &task_id.0.to_string(), kernel).await
    }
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

/// The record's `endpoint`, with no `/` at its end.
fn endpoint_of(meta: &Map<String, Value>) -> String {
    let set = meta.get("endpoint").and_then(Value::as_str);
    set.unwrap_or("").trim_end_matches('/').to_string()
}

/// How this backend reads its key: a door's, optional.
const KEYS: fantastic_ai::remote_provider::Keys = fantastic_ai::remote_provider::Keys {
    backend: BACKEND,
    required: false,
};

/// The provider this agent is configured for, built per call with the key read for
/// it and the agent's counts. `endpoint` and `model` are REQUIRED — nothing is guessed.
fn build_provider_with(
    meta: Map<String, Value>,
    key: Arc<dyn KeySource>,
    usage: fantastic_ai::usage::Counter,
) -> Arc<dyn Provider> {
    let (endpoint, model) = match (
        helpers::required_meta(&meta, "endpoint", BACKEND),
        helpers::required_meta(&meta, "model", BACKEND),
    ) {
        (Ok(e), Ok(m)) => (e, m),
        (Err(e), _) | (_, Err(e)) => return Arc::new(Unconfigured(e)),
    };
    Arc::new(OpenAiProvider {
        endpoint,
        model,
        temperature: meta.get("temperature").and_then(Value::as_f64),
        top_p: meta.get("top_p").and_then(Value::as_f64),
        max_tokens: pass_tokens(&meta),
        window: meta.get("context_window").and_then(Value::as_i64),
        sampling: knobs_of(&meta)
            .into_iter()
            .filter(|(k, _)| SAMPLING.contains(&k.as_str()))
            .collect(),
        stop: stop_of(&meta),
        effort: effort_of(&meta),
        key,
        report: ReportCell::default(),
        usage,
        stream_idle: stream_idle_of(&meta),
    })
}

/// The provider's `stop` knob: a string or a list of
/// strings; anything else (or an empty list) sends none.
fn stop_of(meta: &Map<String, Value>) -> Option<Value> {
    match meta.get("stop")? {
        Value::String(s) if !s.is_empty() => Some(json!([s])),
        Value::Array(a) if !a.is_empty() && a.iter().all(Value::is_string) => {
            Some(Value::Array(a.clone()))
        }
        _ => None,
    }
}

fn reflect_reply(agent_id: &AgentId, kernel: &Kernel) -> Value {
    let mut out = verbs::reflect_base(agent_id, kernel, MAN, CFG.model_window);
    let meta = helpers::agent_meta(agent_id, kernel);
    out.insert(
        "temperature".into(),
        meta.get("temperature").cloned().unwrap_or(Value::Null),
    );
    out.insert("max_tokens".into(), json!(pass_tokens(&meta)));
    Value::Object(out)
}

/// A pass's output budget: the record's `max_tokens`, else [`DEFAULT_PASS_TOKENS`].
fn pass_tokens(meta: &Map<String, Value>) -> u64 {
    meta.get("max_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_PASS_TOKENS as u64)
}

#[cfg(test)]
mod tests;

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));
