//! ollama_backend — local LLM (ollama) bundle. Streams raw text tokens.
//! Thin shell over `fantastic-ai-core`: this crate supplies only the ollama
//! `Provider` (NDJSON transport) + a `Bundle` that dispatches every verb through
//! ai-core. The per-client chat threads, FIFO lock, menu cache, prompt assembly,
//! agentic loop (incl. RAW tool-call parsing), status phase machine, and history
//! persistence all live in ai-core.
//!
//! See `fantastic_ai`'s module header for the canonical LLM backend
//! contract (verbs + events).
//!
//! ### HTTP
//!
//! `POST {endpoint}/api/chat` with `{model, messages, stream:true}` →
//! line-delimited JSON; each line carries `{message:{content?, thinking?}}`.
//! BOTH text channels are read: a reasoning model streams its deliberation as
//! `thinking` and only its conclusion as `content`, so reading `content` alone
//! reports the whole pass as an empty completion. The deliberation is wrapped in
//! `<think>…</think>` once per pass (see `fantastic_ai::think`). NO `tools`
//! array is sent and NO `tool_calls` are read — tool-calling is RAW
//! prompt-and-parse owned by ai-core (the model writes its calls
//! in the content text).
//!
//! IMAGES (#622): a request's image bytes come on the binary path
//! ([`fantastic_ai::image_bytes`]); a message with images is sent with ollama's
//! `images` field, each image its base64 bytes, and its text as `content`.

#![deny(missing_docs)]

use async_trait::async_trait;
use fantastic_ai::constants::DEFAULT_PASS_TOKENS;
use fantastic_ai::credentials::KeySource;
use fantastic_ai::declared::metered;
use fantastic_ai::provider::{
    stream_idle_of, within, Provider, ProviderError, ProviderEvent, ProviderReport, ProviderStream,
    ReportCell, Unconfigured,
};
use fantastic_ai::record::{effort_of, Credentials, Effort, ProviderRecord};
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
pub const HANDLER_MODULE: &str = "ollama_backend.tools";

/// Hard ceiling per `send`.
pub const SEND_TIMEOUT_SECS: f64 = fantastic_ai::SEND_TIMEOUT_SECS;

/// The name a required-field refusal carries.
const BACKEND: &str = "ollama_backend";

pub mod server;

/// Per-backend config: cli round-trip routing, parallel tool dispatch.
const CFG: BackendConfig = BackendConfig {
    name: "ollama_backend",
    // A server's window is the record's to name (`num_ctx` / `context_window`);
    // the kernel cannot read it.
    model_window: fantastic_ai::constants::DEFAULT_CONTEXT_WINDOW,
};

/// The record's sampling knobs beside `temperature`, each with ollama's option name. ollama
/// has no option for `no_repeat_ngram_size`.
const SAMPLING: [(&str, &str); 8] = [
    ("top_p", "top_p"),
    ("top_k", "top_k"),
    ("min_p", "min_p"),
    ("presence_penalty", "presence_penalty"),
    ("frequency_penalty", "frequency_penalty"),
    ("repetition_penalty", "repeat_penalty"),
    ("seed", "seed"),
    ("stop", "stop"),
];

// ── ollama provider (NDJSON transport) ──────────────────────────────

/// Provider for ollama's `/api/chat`. PURE RAW TEXT — decodes the NDJSON stream
/// into `ProviderEvent::Token` content only. NO native tools array is sent and
/// NO `tool_calls` are read; ai-core reads the calls from the finished text through the dialect layer.
struct OllamaProvider {
    endpoint: String,
    model: String,
    /// The calling chat's `temperature` knob (#632); `None` sends none, so the server's own default applies.
    temperature: Option<f64>,
    /// The record's other sampling knobs, under ollama's option names ([`SAMPLING`]).
    sampling: serde_json::Map<String, Value>,
    /// ollama context window (`num_ctx`). ollama's RUNTIME default is a small
    /// 4096 regardless of what the model supports (gemma4:12b, e.g., supports
    /// 262144) — an agentic loop's context (docs + history) overflows that and
    /// silently TRUNCATES the oldest tokens, dropping the system prompt/task and
    /// leaving the model to flail. Measured: raising it costs no throughput. The
    /// record's `num_ctx` lifts it; `None` = leave ollama's default.
    num_ctx: Option<u64>,
    /// Generation cap (`num_predict`): the calling chat's `max_tokens` (#632). Unbounded,
    /// a weak model can ramble for thousands of tokens instead of emitting one action,
    /// blowing the send timeout. A chat that names none gets `DEFAULT_PASS_TOKENS`
    /// (#495). CAUTION on a
    /// THINKING model: the cap is spent on reasoning tokens first, so too small a
    /// value truncates mid-thought and yields an EMPTY completion — pair it with a
    /// `low` effort, or leave it unset.
    num_predict: Option<u64>,
    /// THE EFFORT (#965), sent as ollama's `think` toggle: `low` is `false`, a higher
    /// level `true`. A thinking model spends hundreds of hidden reasoning tokens before
    /// its answer — on gemma4:12b, ~250 tokens and ~11x the latency for the SAME
    /// one-line tool-call. `None` = don't send it (the model's default): a non-thinking
    /// model refuses `think: true`.
    effort: Option<Effort>,
    /// The key reader, awaited before each request — the record's `credentials`
    /// (a server behind a door); `None` from it = no `Authorization` header.
    key: Arc<dyn KeySource>,
    /// What the endpoint reported about the last pass — `prompt_eval_count`
    /// (ai_core calibrates its estimate with it) and `done_reason` (`length` ⇒
    /// the output stopped at its bound).
    report: ReportCell,
    /// The agent's counts: each reply's reported usage adds to them
    /// ([`fantastic_ai::usage`]).
    usage: fantastic_ai::usage::Counter,
    /// The read clock: the longest the server may go without a byte, headers
    /// included ([`within`]).
    stream_idle: Duration,
}

#[async_trait]
impl Provider for OllamaProvider {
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
    }

    fn clear_stop_reason(&self) {
        self.report.lock().expect("report poisoned").stop_reason = None;
    }

    async fn chat(
        &self,
        messages: &[Value],
        max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        // NO guessy default: fail loud before the wire if no model is named.
        if self.model.is_empty() {
            return Err(ProviderError::raised(REFUSALS.text("no_model")));
        }
        let mut options = serde_json::Map::new();
        if let Some(t) = self.temperature {
            options.insert("temperature".to_string(), json!(t));
        }
        options.extend(self.sampling.clone());
        if let Some(n) = self.num_ctx {
            options.insert("num_ctx".to_string(), json!(n));
        }
        // A SIDE CALL'S OWN BOUND (a fold summary's budget) — else the chat's.
        if let Some(n) = max_tokens {
            options.insert("num_predict".to_string(), json!(n));
        } else if let Some(n) = self.num_predict {
            options.insert("num_predict".to_string(), json!(n));
        }
        // the agent's cache marks are anthropic's; ollama takes role and content, and a
        // message's images as its `images` (#622)
        let messages: Vec<Value> = messages.iter().map(ollama_message).collect();
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
            "options": options,
        });
        // `think` is a TOP-LEVEL field (not an option), ollama's one reasoning control: a
        // toggle, so `low` turns thinking off and a higher effort on. Only sent with an
        // effort.
        if let (Some(e), Some(obj)) = (self.effort, body.as_object_mut()) {
            obj.insert("think".to_string(), json!(e > Effort::Low));
        }
        let client = reqwest::Client::new();
        let url = format!("{}/api/chat", self.endpoint.trim_end_matches('/'));
        let key = self
            .key
            .key(&self.endpoint)
            .await?
            .filter(|k| !k.is_empty());
        let mut req = client.post(&url).json(&body);
        if let Some(key) = &key {
            req = req.bearer_auth(key);
        }
        // The headers are part of the read clock too (#177).
        let sent = within(self.stream_idle, req.send())
            .await
            .map_err(|s| s.error(BACKEND, &self.endpoint))?;
        let resp = sent.map_err(|e| {
            ProviderError::transport(REFUSALS.render("request_failed", &[("e", &e.to_string())]))
        })?;
        if !resp.status().is_success() {
            // THE TEXT: the ollama SDK raises `ResponseError(body,
            // status)`, which reads the body's `error` field (the raw body when
            // it is not JSON or has none) and renders `<error> (status code:
            // <n>)` — e.g. `ResponseError: stub blew up (status code: 500)`.
            let code = resp.status().as_u16();
            let stated = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let text = resp.text().await.unwrap_or_default();
            let error = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_string))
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
        Ok(consume_ndjson(
            resp,
            NdjsonState::new(
                std::sync::Arc::clone(&self.report),
                self.usage.clone(),
                // the bound of a MAIN pass: a side call passed its own
                max_tokens.is_none().then_some(self.num_predict).flatten(),
            ),
            self.stream_idle,
            self.endpoint.clone(),
        ))
    }
}

/// The NDJSON body as a LIVE stream of content tokens.
///
/// PER LINE, NOT PER BODY. Draining the whole response before handing it over
/// would keep anything from reaching `text_so_far`, the `token` events or the
/// `streaming` phase until the completion was already finished, and a long pass
/// would be indistinguishable from a stalled request. The provider is an
/// async generator over the response lines.
fn consume_ndjson(
    resp: reqwest::Response,
    st: NdjsonState,
    stream_idle: Duration,
    endpoint: String,
) -> ProviderStream {
    let inner = resp.bytes_stream();
    // `pending` holds the events decoded from ONE chunk: a chunk can carry
    // several lines, and each line several tokens.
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
                        // A trailing line with no newline is still a chunk.
                        if !st.buf.is_empty() {
                            if let Ok(parsed) = serde_json::from_slice::<Value>(&st.buf) {
                                st.saw_done |= parsed["done"] == json!(true);
                                note_usage(&parsed, &st.report, &st.usage);
                                decode_chunk_into(&parsed, &mut st.wrap, &mut pending);
                            }
                            st.buf.clear();
                        }
                        // The pass ended while still reasoning (content never
                        // started) — close the span exactly once so the
                        // deliberation is strippable.
                        if let Some(m) = st.wrap.close_marker() {
                            pending.push_back(Ok(ProviderEvent::Token(m.to_string())));
                        }
                        if !st.saw_done {
                            pending.push_back(Err(ProviderError::transport(
                                REFUSALS.render("no_done", &[("endpoint", &endpoint)]),
                            )));
                        } else if let Some(e) = main_pass_cut(&st) {
                            pending.push_back(Err(e));
                        }
                        continue;
                    };
                    match chunk_res {
                        Ok(bytes) => st.buf.extend_from_slice(&bytes),
                        Err(e) => {
                            // A span left open here stays unterminated on purpose:
                            // the stream was cut mid-thought, and `without_thinking`
                            // drops an unterminated tail rather than persisting a
                            // fragment.
                            finished = true;
                            pending.push_back(Err(ProviderError::transport(
                                REFUSALS.render("stream_error", &[("e", &e.to_string())]),
                            )));
                            continue;
                        }
                    }
                    while let Some(pos) = st.buf.iter().position(|b| *b == b'\n') {
                        let line: Vec<u8> = st.buf.drain(..=pos).collect();
                        let trimmed = &line[..line.len().saturating_sub(1)];
                        if trimmed.is_empty() {
                            continue;
                        }
                        let Ok(parsed) = serde_json::from_slice::<Value>(trimmed) else {
                            continue;
                        };
                        st.saw_done |= parsed["done"] == json!(true);
                        note_usage(&parsed, &st.report, &st.usage);
                        decode_chunk_into(&parsed, &mut st.wrap, &mut pending);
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

/// Per-line NDJSON decode state — the buffer plus the per-PASS reasoning span.
struct NdjsonState {
    buf: Vec<u8>,
    wrap: ThinkWrap,
    /// The `done` line arrived: a body that closes without it was cut, and its text must
    /// never read as an answer.
    saw_done: bool,
    /// The bound of a MAIN pass (none for a side call, which passed its own).
    main_pass_max: Option<u64>,
    report: ReportCell,
    /// The agent's counts: the final chunk's usage adds to them.
    usage: fantastic_ai::usage::Counter,
}

impl NdjsonState {
    fn new(
        report: ReportCell,
        usage: fantastic_ai::usage::Counter,
        main_pass_max: Option<u64>,
    ) -> Self {
        Self {
            buf: Vec::new(),
            wrap: ThinkWrap::new(fantastic_ai::grammar::Grammar::shipped()),
            saw_done: false,
            main_pass_max,
            report,
            usage,
        }
    }
}

/// A CUT: a bounded side call (a fold summary) that stopped at its bound got what it
/// asked for, and its caller reads the stop reason. A MAIN pass that stopped at its bound
/// (`done_reason: length`) did not finish: it fails, naming the cut — the contract every
/// backend keeps. The error takes the text streamed before it with it
/// ([`ProviderError::cut`]): the chat runs its finished calls, or keeps it above the error.
fn main_pass_cut(st: &NdjsonState) -> Option<ProviderError> {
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
            &[("name", BACKEND), ("bound", &bound.to_string())],
        ))
        .cut(),
    )
}

/// PROVIDER-REPORTED USAGE off one NDJSON chunk — `prompt_eval_count` (ai_core
/// calibrates its estimate with it) and `eval_count`, added to the agent's `counts` (the
/// final chunk carries them), and `done_reason` (`length` ⇒ `max_tokens`: the output
/// stopped at its bound).
fn note_usage(chunk: &Value, report: &ReportCell, counts: &fantastic_ai::usage::Counter) {
    let mut r = report.lock().expect("report poisoned");
    let prompt = chunk.get("prompt_eval_count").and_then(Value::as_i64);
    let output = chunk.get("eval_count").and_then(Value::as_i64);
    if let Some(n) = prompt {
        r.prompt_tokens = Some(n);
    }
    if let Some(n) = output {
        r.completion_tokens = Some(n);
    }
    if prompt.is_some() || output.is_some() {
        counts.add(prompt.unwrap_or(0), output.unwrap_or(0));
    }
    if let Some(dr) = chunk.get("done_reason").and_then(Value::as_str) {
        r.stop_reason = Some(if dr == "length" {
            "max_tokens".to_string()
        } else {
            dr.to_string()
        });
    }
}

/// Decode ONE ollama NDJSON chunk into content tokens, reading BOTH text
/// channels. `wrap` carries the per-PASS reasoning span across chunks.
///
/// THINKING MODELS SPLIT THEIR OUTPUT — read every text field, not just one.
/// ollama streams a reasoning model's tokens as `message.thinking` and only its
/// conclusion as `message.content`. Reading `content` alone silently drops whole
/// passes — a model that spends all its generated tokens reasoning yields an EMPTY
/// completion, and the chain ends with no tool call and no error while ollama's
/// own log shows the request answered normally, so it looks like the server
/// wedged.
///
/// Same defect and same fix as vllm's `reasoning_content`. A raw text protocol
/// reads the text the model produced; it does not let the provider decide which
/// of its fields counts as output. (Non-string / explicit `null` normalizes to
/// empty — protocol shape, not bug masking.) The reasoning is WRAPPED once, so
/// ai-core can parse it but not persist it (`fantastic_ai::think`): opened
/// on the first thinking chunk, closed when content starts or the stream ends —
/// not per chunk, or the text would be a confetti of tags.
fn decode_chunk_into(
    parsed: &Value,
    wrap: &mut ThinkWrap,
    out: &mut VecDeque<Result<ProviderEvent, ProviderError>>,
) {
    // An `{"error": "..."}` line after the 200 is a failed pass, not an end of stream (issue #945).
    if let Some(e) = parsed.get("error").and_then(Value::as_str) {
        out.push_back(Err(ProviderError::transport(
            REFUSALS.render("stream_error", &[("e", &e.to_string())]),
        )));
        return;
    }
    let Some(msg) = parsed.get("message") else {
        return;
    };
    let think = msg.get("thinking").and_then(Value::as_str).unwrap_or("");
    if !think.is_empty() {
        if let Some(m) = wrap.open_marker() {
            out.push_back(Ok(ProviderEvent::Token(m.to_string())));
        }
        out.push_back(Ok(ProviderEvent::Token(think.to_string())));
    }
    // RAW: text only. ai-core reads any calls out of the finished text.
    let content = msg.get("content").and_then(Value::as_str).unwrap_or("");
    if !content.is_empty() {
        if let Some(m) = wrap.close_marker() {
            out.push_back(Ok(ProviderEvent::Token(m.to_string())));
        }
        out.push_back(Ok(ProviderEvent::Token(content.to_string())));
    }
}

// ── bundle impl ─────────────────────────────────────────────────────

/// What the bundle is for — its one short man text.
/// A pass's message in ollama's `/api/chat` form: role and content, with no cache
/// mark; a message with images (#622) carries them as `images`, each its base64 bytes
/// ([`fantastic_ai::image_bytes::parts`]), its text staying `content`. A message with
/// none has no `images`.
fn ollama_message(m: &Value) -> Value {
    let images: Vec<Value> = fantastic_ai::image_bytes::parts(m)
        .into_iter()
        .map(|(_, b64)| json!(b64))
        .collect();
    let mut m = m.clone();
    if let Some(o) = m.as_object_mut() {
        o.remove(fantastic_ai::caching::CACHE_MARK);
        o.remove("images");
        if !images.is_empty() {
            o.insert("images".into(), Value::Array(images));
        }
    }
    m
}

const MAN: &str = include_str!("res/man.txt");

/// The fields an ollama_backend record carries.
#[derive(Debug, JsonSchema)]
pub struct OllamaRecord {
    /// The ollama server URL.
    #[schemars(length(min = 1))]
    pub endpoint: String,
    /// The model name; left out, read from the server before a pass and written here (the one model `GET /api/tags` lists).
    pub model: Option<String>,
    /// The context window ollama loads the model with.
    #[schemars(range(min = 1))]
    pub num_ctx: Option<i64>,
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

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; OllamaRecord);

/// The ollama backend bundle.
pub struct OllamaBackendBundle;

#[async_trait]
impl Handler for OllamaBackendBundle {
    type Call = metered::Call;

    fn name(&self) -> &str {
        "ollama_backend"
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
        Some(fantastic_ai::provider_renderer(&["endpoint"]))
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
        // A verb that runs a pass first reads a `model` the record leaves out (with the
        // key read for it, a step); a server that does not answer refuses the verb,
        // naming it.
        let (id, k) = (agent_id.clone(), Arc::clone(kernel));
        let prepare: fantastic_ai::remote_provider::Prepare =
            Box::new(move |key, args, _chosen| {
                Box::pin(async move {
                    server::resolve(&id, &k, key.as_ref()).await.map(|write| {
                        fantastic_ai::remote_provider::Prepared {
                            args,
                            write,
                            pass: Map::new(),
                        }
                    })
                })
            });
        // THE PROVIDER VERBS (`complete`, `models`, `set_default_model`): an AI chat completes here
        fantastic_ai::remote_provider::handle(
            agent_id,
            call,
            kernel,
            Some(fantastic_ai::remote_provider::Keys {
                backend: BACKEND,
                required: false,
            }),
            Some(prepare),
            move |meta, key, usage| build_provider_with(meta, key, usage),
            Some({
                let meta = helpers::agent_meta(agent_id, kernel);
                let set = meta.get("endpoint").and_then(Value::as_str);
                let endpoint = set.unwrap_or("").to_string();
                move |key: Arc<dyn fantastic_ai::credentials::KeySource>| async move {
                    server::models(&endpoint, key.as_ref()).await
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

    /// The kernel is killing a task of this agent. If it is the in-flight
    /// generation, close the pass out for the caller before the substrate drops
    /// the future (which frees the HTTP stream + the FIFO guard by itself).
    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        verbs::on_cancel(agent_id, &task_id.0.to_string(), kernel).await
    }
}

/// The provider this agent is configured for. Built per call (it is cheap and the
/// record can change between passes), and shared by `send` and the verbs that need
/// a completion of their own — `context_recall` asks the model which rows to keep
/// in full.
///
/// `endpoint` and `model` are REQUIRED on the record — nothing is guessed; a
/// record without them builds a provider whose every pass raises, naming the
/// field. The record is passed in (`complete` lays the
/// pass's `model` over the agent's), with the key read for the pass and the agent's counts.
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
    let stream_idle = stream_idle_of(&meta);
    Arc::new(OllamaProvider {
        endpoint,
        model,
        temperature: temperature_of(&meta),
        sampling: SAMPLING
            .iter()
            .filter_map(|(k, option)| {
                let v = meta.get(*k).filter(|v| !v.is_null())?;
                Some(((*option).to_string(), v.clone()))
            })
            .collect(),
        num_ctx: meta.get("num_ctx").and_then(Value::as_u64),
        // a chat that names none is bounded (#495): ollama's own default is no
        // cap at all
        num_predict: Some(num_predict_of(&meta)),
        effort: effort_of(&meta),
        key,
        report: ReportCell::default(),
        usage,
        stream_idle,
    })
}

/// `reflect` —
/// the shared base body, then the server's own knobs (the
/// sampling is each chat's, #632).
fn reflect_reply(agent_id: &AgentId, kernel: &Kernel) -> Value {
    let mut out = verbs::reflect_base(agent_id, kernel, MAN, CFG.model_window);
    let meta = helpers::agent_meta(agent_id, kernel);
    // the record's values are typed by its declaration: what is named is shown as it is
    out.insert(
        "num_ctx".to_string(),
        meta.get("num_ctx").cloned().unwrap_or(Value::Null),
    );
    Value::Object(out)
}

/// The sampling temperature: the provider's knob (#632), else none (the server's default).
fn temperature_of(meta: &Map<String, Value>) -> Option<f64> {
    meta.get("temperature").and_then(Value::as_f64)
}

/// A pass's output bound (`num_predict`): the pass's `max_tokens` (the calling chat's
/// knob), else [`DEFAULT_PASS_TOKENS`].
fn num_predict_of(meta: &Map<String, Value>) -> u64 {
    meta.get("max_tokens")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_PASS_TOKENS.unsigned_abs())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tests_server;

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));
