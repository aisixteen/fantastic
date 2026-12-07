//! THE AI CHAT, apart from any provider: its record, and how it answers every verb.
//! The `ai_chat.tools` bundle (crate `fantastic-ai-core`) registers it and adds its
//! renderer; this crate holds the agent's work.
//!
//! It holds the conversation (memory, folds, history, the call parse and
//! route, fork, watch, embed: every ai_core verb) and completes each pass through
//! the provider agent its record names (`provider_id`), by a `complete` call whose
//! settle is the pass's next step ([`crate::remote_provider`]). It knows no provider's kind, endpoint or key:
//! those live on the provider agent. The request knobs are the chat's own
//! ([`crate::record::RequestKnobs`]), sent with each request (#632). A provider on a connected kernel
//! (`<guid>|<id>`) serves it the same way. Roles and other meta bundles extend
//! THIS bundle, never a provider.

use std::sync::Arc;

use fantastic_kernel::bundle::BundleError;
use fantastic_kernel::{AgentId, Kernel};
use schemars::JsonSchema;
use serde_json::{json, Value};

use crate::agent_loop::BackendConfig;
pub use crate::declared::chat::{dynamic_verbs, Call, VERBS};
use crate::record::AiRecord;
use crate::remote_provider::{chat_provider, PROVIDER_FIELD};
use crate::verbs;

/// The bundle's catalog name.
pub const NAME: &str = "ai_chat";
/// What the bundle is for — its one short man text.
pub const MAN: &str = "An AI agent: it holds a conversation in its memory store, folds and recalls it to fit the model's window, reads the calls the model writes and routes each to the agent it names, and completes every pass through the provider agent its record names.";

const CFG: BackendConfig = BackendConfig {
    name: NAME,
    model_window: crate::constants::DEFAULT_CONTEXT_WINDOW,

};

/// The fields a chat's record carries, beside the ones every record has.
#[derive(Debug, JsonSchema)]
pub struct ChatRecord {
    /// The provider agent that completes this chat's passes (`<guid>|<id>` on a connected kernel).
    pub provider_id: Option<String>,
    /// The model this chat asks its provider for.
    pub model: Option<String>,
    /// How the conversation is kept in the model's view; `provider_cache` asks the provider for its cache markers.
    pub caching: Option<crate::record::CachingMode>,
    /// `true` teaches the titles how-to: a stripped body keeps its title.
    #[schemars(default = "default_off")]
    pub context_titles: Option<bool>,
    /// `true` teaches the full-async how-to: replies arrive as rows.
    #[schemars(default = "default_off")]
    pub context_async: Option<bool>,
    /// `true` offers the `line_summary` call: the model says in one line what it is doing now; the latest line shows in the view and titles its stretch's fold.
    #[schemars(default = "default_off")]
    pub line_summaries: Option<bool>,
    /// Bytes of RAM this chat keeps of its rows rendered for its model's call format; above it the least recently used rows go and are rendered again when needed.
    #[schemars(range(min = 1), default = "default_render_cache_bytes")]
    pub render_cache_bytes: Option<i64>,
    /// The fields every ai_core agent takes.
    #[serde(flatten)]
    pub ai: AiRecord,
    /// The knobs this chat sends with each request (#632).
    #[serde(flatten)]
    pub knobs: crate::record::RequestKnobs,
}

fn default_off() -> Option<bool> {
    Some(false)
}

fn default_render_cache_bytes() -> Option<i64> {
    Some(crate::constants::RENDER_CACHE_BYTES as i64)
}

fantastic_kernel::record!(ChatRecord);

/// A chat record's knobs, checked against what its provider declares.
#[must_use]
pub fn validate_meta(meta: &serde_json::Map<String, Value>, record: &serde_json::Map<String, Value>) -> Option<String> {
    crate::record::knobs_refusal(meta, record)
}

/// EVERY VERB OF A CHAT, its renderer's `web_call` included ([`crate::web`]):
/// answered by [`verbs::handle`] with the chat's provider and its own `reflect` extras.
///
/// # Errors
/// The verb's own failure.
pub async fn handle(agent_id: &AgentId, call: Call, kernel: &Arc<Kernel>) -> Result<Value, BundleError> {
    let (me, k) = (agent_id.clone(), Arc::clone(kernel));
    let provider = move |_client: &str| chat_provider(&me, &k);
    let reflect = || {
        let mut out = verbs::reflect_base(agent_id, kernel, MAN, CFG.model_window);
        let meta = crate::helpers::agent_meta(agent_id, kernel);
        // the name the view shows in its head: the record's `display_name`, else the id
        let shown = meta.get("display_name").and_then(Value::as_str).filter(|n| !n.is_empty());
        out.insert("display_name".into(), json!(shown.unwrap_or(agent_id.as_str())));
        out.insert(
            PROVIDER_FIELD.into(),
            meta.get(PROVIDER_FIELD).cloned().unwrap_or(Value::Null),
        );
        Value::Object(out)
    };
    verbs::handle(agent_id, call, kernel, CFG, provider, reflect).await
}

/// The chat is deleted: its state goes with it.
pub async fn on_delete(agent_id: &AgentId, kernel: &Arc<Kernel>) {
    verbs::on_delete(agent_id, kernel).await;
}

/// A cancel of one of this chat's tasks: a pass is none, and the cancel of its
/// request ends it through the request's settle.
///
/// # Errors
/// The cancel's own failure.
pub async fn on_cancel(agent_id: &AgentId, task_id: &fantastic_kernel::TaskId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
    verbs::on_cancel(agent_id, &task_id.0.to_string(), kernel).await
}

/// TESTS: a chat handler with no renderer, registered by this crate's tests under the
/// name the shipped bundle uses.
#[cfg(test)]
pub(crate) mod test_chat {
    use super::*;
    use async_trait::async_trait;
    use fantastic_kernel::bundle::{Handler, Reply};

    /// The handler module the tests register the chat under.
    pub(crate) const HANDLER_MODULE: &str = "ai_chat.tools";

    /// The chat, as the tests register it.
    pub(crate) struct TestChat;

    #[async_trait]
    impl Handler for TestChat {
        type Call = Call;
        fn name(&self) -> &str {
            NAME
        }
        fn man(&self) -> &'static str {
            MAN
        }
        fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
            VERBS
        }
        fn dynamic_verbs(&self, agent: &fantastic_kernel::Agent) -> Vec<fantastic_kernel::DynVerb> {
            dynamic_verbs(agent)
        }
        fn record(&self) -> &'static fantastic_kernel::RecordDecl {
            &RECORD
        }
        fn validate_meta(&self, meta: &serde_json::Map<String, Value>, record: &serde_json::Map<String, Value>) -> Option<String> {
            validate_meta(meta, record)
        }
        async fn handle(&self, agent_id: &AgentId, call: Call, kernel: &Arc<Kernel>) -> Result<Reply, BundleError> {
            Ok(Some(handle(agent_id, call, kernel).await?))
        }
        async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
            on_delete(agent_id, kernel).await;
            Ok(())
        }
        async fn on_cancel(&self, agent_id: &AgentId, task_id: &fantastic_kernel::TaskId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
            on_cancel(agent_id, task_id, kernel).await
        }
    }
}
