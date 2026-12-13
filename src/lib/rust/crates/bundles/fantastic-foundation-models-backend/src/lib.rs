//! foundation_models_backend — an LLM agent on Apple's on-device Foundation
//! Models system model.
//!
//! The FoundationModels calls live in ONE implementation, the swift
//! `FantasticFMCore` in this crate's `swift/` package; this crate links it as a
//! static library through `FantasticFMBridge`'s C ABI (`build.rs`, [`system`]).
//!
//! A thin shell over `fantastic-ai-core`, like every backend: this crate supplies
//! the [`Provider`] (messages -> one FMCore request, raw text out) and the
//! `Bundle`; the threads, FIFO lock, prompt assembly, call reading (the dialect layer), context
//! management and history all live in ai-core.
//!
//! On-device: no endpoint, no model choice, no credentials — a record naming one
//! is refused at the write rather than shown in reflect as if it meant something.
//!
//! RAW tool-calling: the session is given no tools and no schema; the provider
//! streams raw text and ai-core owns the call form (the dialect layer). Never FM's Tool
//! protocol, never guided generation.
//!
//! NO FALLBACKS: an unavailable model fails the pass LOUD, naming the reason
//! (device not eligible / Apple Intelligence not enabled / model not ready /
//! platform not macOS 26+) — checked FIRST in the pass ([`Provider::ready`]),
//! before the context is projected. Nothing is routed to another backend.
//!
//! THE WINDOW is the model's own, read from the SDK (`fm_context_size`): the
//! `context_window` default in the schema and in the context machinery
//! ([`BackendConfig::model_window`]), and a record may only name a smaller one.

#![deny(missing_docs)]
#![recursion_limit = "256"]

pub mod engine;
pub mod system;

use async_trait::async_trait;
use engine::{unavailable_message, FmEngine, FmEvent, FmMessage, FmRequest, FmStream};
use fantastic_ai::constants::default_max_tokens;
use fantastic_ai::provider::{
    Provider, ProviderError, ProviderEvent, ProviderReport, ProviderStream, ReportCell,
};
use fantastic_ai::declared::provider;
use fantastic_ai::{agent_loop::BackendConfig, verbs};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use schemars::JsonSchema;
use fantastic_kernel::{AgentId, Kernel, TaskId};
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// `handler_module` key under which this bundle registers.
pub const HANDLER_MODULE: &str = "foundation_models_backend.tools";

/// The bundle's name — the prefix of every refusal it raises.
pub const NAME: &str = "foundation_models_backend";

/// The model id the provider reports — swift's `FoundationModelsProvider.model`.
pub const MODEL: &str = "SystemLanguageModel.default";

/// The on-device backend bundle over an engine — the system model in a kernel
/// ([`FoundationModelsBackendBundle::system`]), a fake in the unit suite.
pub struct FoundationModelsBackendBundle {
    engine: Arc<dyn FmEngine>,
}

impl FoundationModelsBackendBundle {
    /// The bundle over `engine`.
    #[must_use]
    pub fn new(engine: Arc<dyn FmEngine>) -> Self {
        Self { engine }
    }

    /// The bundle over the system model ([`system::SystemEngine`]). Touches
    /// nothing until it is used — registering it costs no model call.
    #[must_use]
    pub fn system() -> Self {
        Self::new(Arc::new(system::SystemEngine::new()))
    }

    /// The ai-core config: this bundle's name and the model's REAL window.
    fn cfg(&self) -> BackendConfig {
        BackendConfig {
            name: NAME,
            model_window: self.engine.context_size(),
        }
    }

    /// The provider for one pass. An UNAVAILABLE model makes a provider that
    /// refuses the pass up front ([`Provider::ready`]) — naming the reason,
    /// before the context is projected — so the caller reads why, not a window
    /// failure on a model that could never have answered.
    /// The record is passed in (`complete` lays the pass's `model` over the agent's).
    fn build_provider_with(engine: &Arc<dyn FmEngine>, meta: &Map<String, Value>) -> Arc<dyn Provider> {
        let refusal = engine
            .availability()
            .reason()
            // an unavailable on-device model is not available on the next try either
            .map(|r| {
                ProviderError::permanent(
                    format!("{NAME}: {}", unavailable_message(r)),
                    fantastic_kernel::refusal::DISABLED,
                )
            });
        Arc::new(FoundationModelsProvider {
            engine: Arc::clone(engine),
            // the calling chat's knobs (#632); a chat that names no max_tokens gets the
            // bounded default, never above the model's window (#495)
            temperature: meta.get("temperature").and_then(Value::as_f64),
            max_tokens: Some(
                meta.get("max_tokens")
                    .and_then(Value::as_i64)
                    .unwrap_or_else(|| default_max_tokens(engine.context_size())),
            ),
            refusal,
            report: ReportCell::default(),
        })
    }

    /// `reflect` — the shared base, then (in this order) whether the model can
    /// answer and why not, its real window, and that a pass's effort is ignored. Swift
    /// `reflectExtra`; the knobs are each chat's (#632).
    fn reflect_reply(&self, agent_id: &AgentId, kernel: &Kernel) -> Value {
        let mut out = verbs::reflect_base(agent_id, kernel, MAN, self.cfg().model_window);
        let a = self.engine.availability();
        out.insert("available".to_string(), json!(a.is_available()));
        out.insert(
            "unavailable_reason".to_string(),
            a.reason().map_or(Value::Null, |r| json!(r)),
        );
        out.insert(
            "context_size".to_string(),
            json!(self.engine.context_size()),
        );
        // THE EFFORT (#965): the on-device model has no reasoning control to map it to
        out.insert("effort".to_string(), json!(EFFORT_IGNORED));
        Value::Object(out)
    }
}

/// What `reflect` says of a pass's effort (#965): this backend sends none.
pub const EFFORT_IGNORED: &str = "ignored: the on-device model has no reasoning control";

/// What the bundle is for — its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// The fields an on-device record carries: no endpoint, no model choice, no key.
#[derive(Debug, JsonSchema)]
pub struct FoundationRecord {
    /// How the conversation is kept in the model's view.
    pub caching: Option<fantastic_ai::record::CachingMode>,
    /// Which of our own call forms a model with no native dialect is written in: `json` (absent) or `xml`.
    pub call_form: Option<fantastic_ai::record::CallForm>,
    /// The memory store agent that keeps this agent's settings (e.g. a ram_store).
    pub memory_store_id: String,
    /// The model's window (tokens), no larger than the on-device model's.
    #[schemars(range(min = 1))]
    pub context_window: Option<i64>,
    /// USD per million tokens by model: {<model>: {input, output, cache_read?, cache_write_5m?}}; a model with no entry is unpriced (never $0).
    pub prices: Option<std::collections::BTreeMap<String, fantastic_ai::record::ModelPrice>>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; FoundationRecord);

#[async_trait]
impl Handler for FoundationModelsBackendBundle {
    type Call = provider::Call;

    fn name(&self) -> &str {
        NAME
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

    /// Refuse, AT THE WRITE, a window larger than the on-device model's: the engine's
    /// window is known only at runtime, so no static declaration can state it.
    fn validate_meta(
        &self,
        meta: &Map<String, Value>,
        _record: &Map<String, Value>,
    ) -> Option<String> {
        let size = self.engine.context_size();
        meta.get("context_window")
            .and_then(Value::as_i64)
            .filter(|n| *n > size)
            .map(|_| {
                format!(
                    "context_window must be a positive int no larger than the on-device \
                     model's window ({size} tokens)"
                )
            })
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
        // THE PROVIDER VERBS (`complete`, `models`, `set_default_model`): an AI chat completes here
        fantastic_ai::remote_provider::handle(
            agent_id,
            call,
            kernel,
            // an on-device model takes no key
            None,
            None,
            {
                let engine = Arc::clone(&self.engine);
                move |m, _key| Self::build_provider_with(&engine, &m)
            },
            fantastic_ai::remote_provider::NO_LIVE,
            || self.reflect_reply(agent_id, kernel),
        )
        .await
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        verbs::on_delete(agent_id, kernel).await;
        Ok(())
    }

    /// The kernel is killing a task of this agent: close the pass out for the
    /// caller. The kernel then DROPS the generation's future, and with it the
    /// [`FmStream`], whose drop cancels the on-device session (`fm_cancel`).
    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        verbs::on_cancel(agent_id, &task_id.0.to_string(), kernel).await
    }
}

// ── the provider ────────────────────────────────────────────────────

/// ai-core's chat messages -> one FMCore request, streamed as RAW TEXT.
///
/// THE SPLIT (swift's `FoundationModelsProvider.request`, exactly):
///   * every `system` message -> `instructions`, joined with a blank line, in order;
///   * the LAST non-system message must be `user` -> `prompt`;
///   * every other non-system message, in order -> `messages` (`user`/`assistant`).
pub struct FoundationModelsProvider {
    engine: Arc<dyn FmEngine>,
    temperature: Option<f64>,
    max_tokens: Option<i64>,
    /// Set when the model was unavailable as the provider was built.
    refusal: Option<ProviderError>,
    /// The model's own count of the last prompt (macOS 27+), for ai-core's
    /// calibration. FM reports no stop reason, so none is claimed.
    report: ReportCell,
}

impl FoundationModelsProvider {
    /// The request for `messages`, or the refusal for a list the session cannot
    /// answer.
    ///
    /// # Errors
    /// A list whose last non-system message is not a `user` message.
    pub fn request(
        messages: &[Value],
        temperature: Option<f64>,
        max_tokens: Option<i64>,
    ) -> Result<FmRequest, ProviderError> {
        let role = |m: &Value| m.get("role").cloned().unwrap_or(Value::Null);
        let content = |m: &Value| m.get("content").map_or_else(String::new, fantastic_ai::helpers::shown);
        let is_system = |m: &Value| m.get("role").and_then(Value::as_str) == Some("system");
        let instructions: Vec<String> = messages
            .iter()
            .filter(|m| is_system(m))
            .map(content)
            .collect();
        let rest: Vec<&Value> = messages.iter().filter(|m| !is_system(m)).collect();
        let Some((last, earlier)) = rest
            .split_last()
            .filter(|(last, _)| last.get("role").and_then(Value::as_str) == Some("user"))
        else {
            let r = rest
                .last()
                .map_or_else(|| "none".to_string(), |m| fantastic_ai::helpers::shown(&role(m)));
            return Err(ProviderError::raised(format!(
                "{NAME}: the last message is not a user message (role {r}) — the on-device \
                 session answers a prompt"
            )));
        };
        Ok(FmRequest {
            instructions: instructions.join("\n\n"),
            messages: earlier
                .iter()
                .map(|m| FmMessage {
                    role: fantastic_ai::helpers::shown(&role(m)),
                    content: content(m),
                })
                .collect(),
            prompt: content(last),
            temperature,
            max_tokens,
        })
    }
}

#[async_trait]
impl Provider for FoundationModelsProvider {
    fn model(&self) -> String {
        MODEL.to_string()
    }

    fn ready(&self) -> Result<(), ProviderError> {
        self.refusal.clone().map_or(Ok(()), Err)
    }

    fn report(&self) -> ProviderReport {
        self.report.lock().expect("report poisoned").clone()
    }

    fn clear_prompt_tokens(&self) {
        let mut r = self.report.lock().expect("report poisoned");
        r.prompt_tokens = None;
        r.completion_tokens = None;
    }

    /// `max_tokens` bounds a side call (a fold summary); `None`, the record's
    /// `max_tokens` (or the model's own) bounds the pass.
    async fn chat(
        &self,
        messages: &[Value],
        max_tokens: Option<i64>,
    ) -> Result<ProviderStream, ProviderError> {
        self.ready()?;
        let request = Self::request(messages, self.temperature, max_tokens.or(self.max_tokens))?;
        Ok(events(
            self.engine.stream(&request),
            Arc::clone(&self.report),
        ))
    }
}

/// The engine's events as ai-core's token stream. A failure is raised under this
/// bundle's name with the bridge's words — what swift raises from FMCore. The
/// model's prompt count is kept only from a generation that finished.
fn events(stream: FmStream, report: ReportCell) -> ProviderStream {
    Box::pin(futures_util::stream::unfold(
        Some((stream, report)),
        |state| async move {
            let (mut stream, report) = state?;
            let failed =
                |e: String| Some((Err(ProviderError::raised(format!("{NAME}: {e}"))), None));
            match stream.next().await {
                Some(FmEvent::Text(t)) => {
                    Some((Ok(ProviderEvent::Token(t)), Some((stream, report))))
                }
                Some(FmEvent::Done {
                    error: None,
                    prompt_tokens,
                }) => {
                    if prompt_tokens >= 0 {
                        report.lock().expect("report poisoned").prompt_tokens = Some(prompt_tokens);
                    }
                    None
                }
                Some(FmEvent::Done { error: Some(e), .. } | FmEvent::Broken(e)) => failed(e),
                None => failed("the on-device stream ended without a result".to_string()),
            }
        },
    ))
}

#[cfg(test)]
mod tests;
#[cfg(all(test, target_os = "macos"))]
mod tests_bridge;
#[cfg(test)]
mod tests_fake;

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));
