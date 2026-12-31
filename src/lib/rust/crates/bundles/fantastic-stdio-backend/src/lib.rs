//! stdio_backend — a local engine driven over its stdin and stdout (#863), for the
//! model's RAW native output: an engine's own HTTP server parses the special-token call
//! markers into `tool_calls` and drops them; this backend reads every token.
//!
//! Thin shell over `fantastic-ai-core`, as `ollama_backend` is: this crate supplies the
//! `Provider` (messages in, raw text out) and the `Bundle`; every verb is answered by the
//! shared provider verbs of `fantastic_ai::remote_provider`.
//!
//! ### A pass
//!
//! 1. The messages are written with the model's bundled chat template
//!    ([`fantastic_ai::dialect::prompt::render`]), ending with the generation prompt.
//! 2. The text is encoded with the engine's exported tokenizer (the record's
//!    `tokenizer`, a `tokenizer.json`), special tokens matched as special tokens.
//! 3. The engine (the record's `command`, one process per agent, see [`engine`]) gets
//!    `GEN <max_new> [k=v ...] <ids>` and answers `T <id>` lines up to `DONE`.
//! 4. Each id is decoded with special tokens kept and streamed as a token; the chat's
//!    `stop` strings end the text before the first one.
//!
//! `max_new` is the pass's `max_tokens`, else the provider's, else
//! [`DEFAULT_PASS_TOKENS`]. The `k=v` pairs are the provider's sampling knobs among
//! [`SAMPLING`] (#632), each only when its record sets it. The effort (#965) has no control here:
//! it is ignored, and `reflect` says so.

#![deny(missing_docs)]

use async_trait::async_trait;
use fantastic_ai::constants::DEFAULT_PASS_TOKENS;
use fantastic_ai::credentials::KeySource;
use fantastic_ai::declared::provider;
use fantastic_ai::provider::{
    stream_idle_of, Provider, ProviderError, ProviderEvent, ProviderReport, ProviderStream,
    ReportCell, Unconfigured,
};
use fantastic_ai::record::ProviderRecord;
use fantastic_ai::{helpers, verbs};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel, TaskId};
use schemars::JsonSchema;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::OwnedMutexGuard;

mod engine;

use engine::{Detok, Line, Session, Stops};

/// `handler_module` key under which this bundle registers.
pub const HANDLER_MODULE: &str = "stdio_backend.tools";

/// The name every refusal and error carries.
pub(crate) const BACKEND: &str = "stdio_backend";

/// The provider's knobs sent to the engine as `k=v` pairs, in this order, each only when set.
pub const SAMPLING: [&str; 5] = ["temperature", "top_p", "top_k", "min_p", "seed"];

/// What `reflect` says of a pass's effort (#965): this backend sends none.
pub fn effort_ignored() -> &'static str {
    REFUSALS.text("effort_ignored")
}

/// What the bundle is for — its one short man text.
const MAN: &str = include_str!("res/man.txt");

// ── the engines of a kernel ─────────────────────────────────────────

/// One agent's engine and tokenizer, held for the length of a request: a second request
/// of the same agent waits for the first reply to end.
#[derive(Default)]
struct Slot {
    /// The running engine and the command it was started with.
    session: Option<(Vec<String>, Session)>,
    /// The loaded tokenizer and the path it was read from.
    tokenizer: Option<(String, Arc<tokenizers::Tokenizer>)>,
}

/// What this backend keeps for the agents of ONE kernel ([`Kernel::extension`]): agent
/// id → its slot.
#[derive(Default)]
struct Shared {
    slots: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Slot>>>>,
}

/// This backend's state on `kernel`.
fn shared(kernel: &Kernel) -> Arc<Shared> {
    kernel.extension::<Shared>("stdio.state")
}

/// `agent`'s slot on `kernel`, made on first use.
fn slot_of(kernel: &Kernel, agent: &AgentId) -> Arc<tokio::sync::Mutex<Slot>> {
    let shared = shared(kernel);
    let mut slots = shared.slots.lock().expect("stdio slots poisoned");
    Arc::clone(slots.entry(agent.as_str().to_string()).or_default())
}

/// Drop `agent`'s slot: its engine is killed once no request holds it.
fn forget(kernel: &Kernel, agent: &AgentId) {
    shared(kernel)
        .slots
        .lock()
        .expect("stdio slots poisoned")
        .remove(agent.as_str());
}

// ── the provider ────────────────────────────────────────────────────

/// Provider over one agent's engine. PURE RAW TEXT: the decoded tokens, special tokens
/// included; ai-core reads the calls from the finished text through the dialect layer.
struct StdioProvider {
    slot: Arc<tokio::sync::Mutex<Slot>>,
    command: Vec<String>,
    tokenizer: String,
    model: String,
    /// The pass's `call_form` (the calling chat's, sent with its `complete`, #1149): which of our own forms a model with no native dialect is
    /// written in (such a model has no bundled template, and its pass is refused).
    call_form: Option<String>,
    /// The `k=v` pairs of every request: the provider's knobs among [`SAMPLING`].
    params: Vec<(String, String)>,
    /// The chat's stop strings.
    stop: Vec<String>,
    /// A pass's output bound when the call names none.
    max_new: u64,
    report: ReportCell,
    /// The read clock: the longest the engine may go without a line, its start included.
    stream_idle: Duration,
}

#[async_trait]
impl Provider for StdioProvider {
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
        let prompt =
            fantastic_ai::dialect::prompt::render(&self.model, self.call_form.as_deref(), messages)
                .map_err(|e| ProviderError::raised(format!("{BACKEND}: {e}")))?;
        let mut slot = Arc::clone(&self.slot).lock_owned().await;
        let tok = self.tokenizer_in(&mut slot).await?;
        let ids = {
            let tok = Arc::clone(&tok);
            tokio::task::spawn_blocking(move || {
                tok.encode(prompt.as_str(), true)
                    .map(|e| e.get_ids().to_vec())
            })
            .await
            .map_err(|e| {
                ProviderError::raised(REFUSALS.render(
                    "encoding_failed",
                    &[("backend", BACKEND), ("e", &e.to_string())],
                ))
            })?
            .map_err(|e| {
                ProviderError::raised(REFUSALS.render(
                    "encoding_failed",
                    &[("backend", BACKEND), ("e", &e.to_string())],
                ))
            })?
        };
        let max_new = max_tokens
            .and_then(|n| u64::try_from(n).ok())
            .unwrap_or(self.max_new);
        let line = engine::gen_line(max_new, &self.params, &ids);
        // a session that cannot take the request is dropped (its engine killed) and a new
        // one started, once
        let mut fresh = false;
        loop {
            match self.session_in(&mut slot, fresh).await {
                Ok(()) => {}
                Err(e) if !fresh && e.is_transient() => {
                    slot.session = None;
                    fresh = true;
                    continue;
                }
                Err(e) => {
                    slot.session = None;
                    return Err(e);
                }
            }
            let (_, session) = slot.session.as_mut().expect("a session is running");
            match session.send(&self.command, &line).await {
                Ok(()) => break,
                Err(_) if !fresh => {
                    slot.session = None;
                    fresh = true;
                }
                Err(e) => {
                    slot.session = None;
                    return Err(e);
                }
            }
        }
        {
            let mut r = self.report.lock().expect("report poisoned");
            r.prompt_tokens = i64::try_from(ids.len()).ok();
            r.completion_tokens = None;
            r.stop_reason = None;
        }
        Ok(reply_stream(Reading {
            slot,
            tok,
            detok: Detok::new(),
            stops: Stops::new(self.stop.clone()),
            max_new,
            read: 0,
            idle: self.stream_idle,
            report: Arc::clone(&self.report),
            command: self.command.clone(),
            pending: VecDeque::new(),
            finished: false,
        }))
    }
}

impl StdioProvider {
    /// The record's tokenizer, loaded once per path.
    async fn tokenizer_in(
        &self,
        slot: &mut Slot,
    ) -> Result<Arc<tokenizers::Tokenizer>, ProviderError> {
        if let Some((path, tok)) = &slot.tokenizer {
            if *path == self.tokenizer {
                return Ok(Arc::clone(tok));
            }
        }
        let path = self.tokenizer.clone();
        let tok = tokio::task::spawn_blocking(move || tokenizers::Tokenizer::from_file(&path))
            .await
            .map_err(|e| {
                ProviderError::raised(REFUSALS.render(
                    "tokenizer_read_failed",
                    &[("backend", BACKEND), ("e", &e.to_string())],
                ))
            })?
            .map_err(|e| {
                ProviderError::permanent(
                    REFUSALS.render(
                        "tokenizer_unreadable",
                        &[
                            ("backend", BACKEND),
                            ("tokenizer", &self.tokenizer),
                            ("e", &e.to_string()),
                        ],
                    ),
                    fantastic_kernel::refusal::NOT_FOUND,
                )
            })?;
        let tok = Arc::new(tok);
        slot.tokenizer = Some((self.tokenizer.clone(), Arc::clone(&tok)));
        Ok(tok)
    }

    /// A running engine of the record's command, with nothing owed: the one running when
    /// it is that command's (an owed reply read off first), else a new one (`fresh`: always
    /// a new one).
    async fn session_in(&self, slot: &mut Slot, fresh: bool) -> Result<(), ProviderError> {
        let reuse = !fresh
            && slot
                .session
                .as_ref()
                .is_some_and(|(cmd, _)| *cmd == self.command);
        if reuse {
            let (_, session) = slot.session.as_mut().expect("checked");
            return session.settle(&self.command, self.stream_idle).await;
        }
        // the old engine (another command, or one being replaced) is killed first
        slot.session = None;
        let session = Session::spawn(&self.command, self.stream_idle).await?;
        slot.session = Some((self.command.clone(), session));
        Ok(())
    }
}

/// One reply being read: the slot stays held until the stream ends or is dropped.
struct Reading {
    slot: OwnedMutexGuard<Slot>,
    tok: Arc<tokenizers::Tokenizer>,
    detok: Detok,
    stops: Stops,
    max_new: u64,
    /// The `T` lines read so far.
    read: u64,
    idle: Duration,
    report: ReportCell,
    command: Vec<String>,
    pending: VecDeque<Result<ProviderEvent, ProviderError>>,
    finished: bool,
}

impl Reading {
    /// Queue `text` as a token, when there is any.
    fn out(&mut self, text: String) {
        if !text.is_empty() {
            self.pending.push_back(Ok(ProviderEvent::Token(text)));
        }
    }

    /// The reply ends at its `DONE`: what is held goes out (up to a stop string), then
    /// [`Self::end`].
    fn done(&mut self) {
        let why = if self.read >= self.max_new {
            "max_tokens"
        } else {
            "stop"
        };
        match self.detok.finish(&self.tok) {
            Ok(rest) => {
                let (text, hit) = self.stops.push(&rest);
                self.out(text);
                if !hit {
                    let rest = self.stops.finish();
                    self.out(rest);
                }
            }
            Err(e) => self
                .pending
                .push_back(Err(ProviderError::raised(REFUSALS.render(
                    "decoding_failed",
                    &[("backend", BACKEND), ("e", &e.to_string())],
                )))),
        }
        self.end(why);
    }

    /// The reply ends: the report gets the count and why.
    fn end(&mut self, why: &str) {
        let mut r = self.report.lock().expect("report poisoned");
        r.completion_tokens = i64::try_from(self.read).ok();
        r.stop_reason = Some(why.to_string());
        self.finished = true;
    }

    /// The reply fails: `e` is the last event; a session that broke is dropped.
    fn fail(&mut self, e: ProviderError) {
        self.pending.push_back(Err(e));
        self.finished = true;
    }

    /// Read lines until there is an event to give or the reply is over.
    async fn next_event(&mut self) {
        while self.pending.is_empty() && !self.finished {
            let Some((_, session)) = self.slot.session.as_mut() else {
                self.fail(ProviderError::transport(
                    REFUSALS.render("engine_gone", &[("backend", BACKEND)]),
                ));
                return;
            };
            let line = match session.next_line(&self.command, self.idle).await {
                Ok(Some(l)) => l,
                Ok(None) => {
                    let e = session.exited(&self.command);
                    self.slot.session = None;
                    self.fail(e);
                    return;
                }
                Err(e) => {
                    self.slot.session = None;
                    self.fail(e);
                    return;
                }
            };
            match engine::parse_line(&line) {
                Line::Token(id) => {
                    self.read += 1;
                    match self.detok.step(&self.tok, id) {
                        Ok(Some(text)) => {
                            let (text, hit) = self.stops.push(&text);
                            self.out(text);
                            if hit {
                                // the rest of the reply stays owed: the next request reads it off
                                self.end("stop");
                            }
                        }
                        Ok(None) => {}
                        Err(e) => self.fail(ProviderError::raised(REFUSALS.render(
                            "decoding_failed",
                            &[("backend", BACKEND), ("e", &e.to_string())],
                        ))),
                    }
                }
                Line::Done => {
                    if let Some((_, s)) = self.slot.session.as_mut() {
                        s.owed = false;
                    }
                    self.done();
                }
                Line::Other(o) => {
                    let e = session.broken(&self.command, &o);
                    self.slot.session = None;
                    self.fail(e);
                }
            }
        }
    }
}

/// The reply as a LIVE stream of tokens, one engine line at a time.
fn reply_stream(reply: Reading) -> ProviderStream {
    Box::pin(futures_util::stream::unfold(reply, |mut r| async move {
        r.next_event().await;
        r.pending.pop_front().map(|ev| (ev, r))
    }))
}

// ── bundle impl ─────────────────────────────────────────────────────

/// The fields a stdio_backend record carries.
#[derive(Debug, JsonSchema)]
pub struct StdioRecord {
    /// The engine to start: its program, then its arguments. It prints READY, reads GEN lines and answers T lines up to DONE.
    #[schemars(length(min = 1))]
    pub command: Vec<String>,
    /// The tokenizer the engine exported (a tokenizer.json).
    #[schemars(length(min = 1))]
    pub tokenizer: String,
    /// The model name: it picks the chat template the prompt is written with.
    pub model: Option<String>,
    /// The read clock of the engine's output.
    #[serde(flatten)]
    pub clock: fantastic_ai::record::StreamClock,
    /// How the conversation is kept in the model's view.
    pub caching: Option<fantastic_ai::record::CachingMode>,
    /// The memory store agent that keeps this agent's settings (e.g. a ram_store).
    pub memory_store_id: String,
    /// The fields every provider takes.
    #[serde(flatten)]
    pub provider: ProviderRecord,
    /// The request knobs this provider sends with every pass, loaded from its own settings (#632).
    #[serde(flatten)]
    pub knobs: fantastic_ai::record::RequestKnobs,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; StdioRecord);

/// The stdio backend bundle.
pub struct StdioBackendBundle;

#[async_trait]
impl Handler for StdioBackendBundle {
    type Call = provider::Call;

    fn name(&self) -> &str {
        BACKEND
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        provider::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &RECORD
    }

    /// Drawn by the view every provider ships ([`fantastic_ai::provider_renderer`]).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(fantastic_ai::provider_renderer(&[
            "command",
            "tokenizer",
            "model",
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
        let slot = slot_of(kernel, agent_id);
        fantastic_ai::remote_provider::handle(
            agent_id,
            call,
            kernel,
            None,
            None,
            move |meta, key, _usage| build_provider_with(slot, meta, key),
            fantastic_ai::remote_provider::NO_LIVE,
            || reflect_reply(agent_id, kernel),
        )
        .await
    }

    /// The agent is deleted: its engine is killed (once no request holds it).
    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        forget(kernel, agent_id);
        verbs::on_delete(agent_id, kernel).await;
        Ok(())
    }

    /// The kernel is killing a task of this agent. If it is the in-flight generation,
    /// close the pass out for the caller before the substrate drops the future; the reply
    /// left unread is read off by the next request.
    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        verbs::on_cancel(agent_id, &task_id.0.to_string(), kernel).await
    }
}

/// The provider this agent is configured for, over its slot. Built per call (the record
/// can change between passes); the engine outlives it in the slot.
///
/// `command`, `tokenizer` and `model` are REQUIRED — nothing is guessed; a record without
/// them builds a provider whose every pass raises, naming the field.
fn build_provider_with(
    slot: Arc<tokio::sync::Mutex<Slot>>,
    meta: Map<String, Value>,
    _key: Arc<dyn KeySource>,
) -> Arc<dyn Provider> {
    let command: Vec<String> = meta
        .get("command")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if command.first().is_none_or(|p| p.trim().is_empty()) {
        return Arc::new(Unconfigured(ProviderError::value_error(
            REFUSALS.render("command_required", &[("backend", BACKEND)]),
        )));
    }
    let (tokenizer, model) = match (
        helpers::required_meta(&meta, "tokenizer", BACKEND),
        helpers::required_meta(&meta, "model", BACKEND),
    ) {
        (Ok(t), Ok(m)) => (t, m),
        (Err(e), _) | (_, Err(e)) => return Arc::new(Unconfigured(e)),
    };
    Arc::new(StdioProvider {
        slot,
        command,
        tokenizer,
        model,
        call_form: meta
            .get(fantastic_ai::dialect::CALL_FORM)
            .and_then(Value::as_str)
            .map(str::to_string),
        params: params_of(&meta),
        stop: meta
            .get("stop")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        max_new: meta
            .get("max_tokens")
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_PASS_TOKENS.unsigned_abs()),
        report: ReportCell::default(),
        stream_idle: stream_idle_of(&meta),
    })
}

/// The `k=v` pairs of a request: each of [`SAMPLING`] the chat sets, as its JSON text.
fn params_of(meta: &Map<String, Value>) -> Vec<(String, String)> {
    SAMPLING
        .iter()
        .filter_map(|k| {
            meta.get(*k)
                .filter(|v| v.is_number())
                .map(|v| ((*k).to_string(), v.to_string()))
        })
        .collect()
}

/// `reflect` — the shared base body, then the engine's command and tokenizer, and that a
/// pass's effort is ignored.
fn reflect_reply(agent_id: &AgentId, kernel: &Kernel) -> Value {
    let mut out = verbs::reflect_base(
        agent_id,
        kernel,
        MAN,
        fantastic_ai::constants::DEFAULT_CONTEXT_WINDOW,
    );
    let meta = helpers::agent_meta(agent_id, kernel);
    for k in ["command", "tokenizer"] {
        out.insert(k.to_string(), meta.get(k).cloned().unwrap_or(Value::Null));
    }
    out.insert("effort".to_string(), json!(effort_ignored()));
    Value::Object(out)
}

/// The descriptions of this crate's record schema, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

/// This crate's refusal and error texts, by key (#760).
pub(crate) static REFUSALS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/refusals.txt"));

#[cfg(test)]
mod tests;

#[cfg(test)]
mod tests_engine;
