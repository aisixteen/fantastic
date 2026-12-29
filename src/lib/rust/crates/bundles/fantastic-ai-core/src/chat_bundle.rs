//! `ai_chat.tools` — THE AI AGENT, apart from any provider: the [`fantastic_ai::chat`]
//! agent registered as a bundle, drawn by its renderer.

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_ai::chat::{self, Call};
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Kernel};
use serde_json::Value;

/// The handler module this bundle registers under.
pub const HANDLER_MODULE: &str = "ai_chat.tools";

/// THE CHAT'S RENDERER (an ES module, plain JS): the page mounts it in the chat's frame
/// and it reaches the chat only by its own verbs.
const CHAT_RENDERER: &str = include_str!("chat_renderer.js");

/// THE CHAT VIEW'S STATE (plain JS, no DOM): its model and the steps on it, put in front of the
/// renderer's text (one module reaches the page; the unit tests read this file on its own).
const CHAT_STATE: &str = include_str!("chat_state.js");

/// THE CHAT'S RATATUI VIEW: its conversation rows, a one-line composer, and the `watch`
/// a terminal front end sends when it shows the chat (`subscribe`), so the chat's row
/// events reach that front end's row inbox.
const CHAT_RATATUI: &str = include_str!("chat_ratatui.json");

/// The `ai_chat.tools` bundle.
pub struct AiChatBundle;

#[async_trait]
impl Handler for AiChatBundle {
    type Call = Call;

    fn name(&self) -> &str {
        chat::NAME
    }

    fn man(&self) -> &'static str {
        chat::MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        chat::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &chat::RECORD
    }

    /// Drawn by its renderer, compiled in (no record field holds it).
    fn renderer(&self, _record: &serde_json::Map<String, Value>) -> Option<String> {
        Some(format!("{CHAT_STATE}\n{CHAT_RENDERER}"))
    }

    /// Drawn in a terminal by its ratatui view, compiled in.
    fn ratatui(&self, _record: &serde_json::Map<String, Value>) -> Option<String> {
        Some(CHAT_RATATUI.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        Ok(Some(chat::handle(agent_id, call, kernel).await?))
    }

    async fn on_delete(&self, agent_id: &AgentId, kernel: &Arc<Kernel>) -> Result<(), BundleError> {
        chat::on_delete(agent_id, kernel).await;
        Ok(())
    }

    /// A message the chat stored and no pass has read yet.
    fn unread(
        &self,
        agent_id: &AgentId,
        from: &AgentId,
        payload: &Value,
        kernel: &Kernel,
    ) -> Option<bool> {
        chat::unread(agent_id, from, payload, kernel)
    }

    /// A cancel of one of this chat's tasks: a pass is none, and the cancel of its
    /// request ends it through the request's settle.
    async fn on_cancel(
        &self,
        agent_id: &AgentId,
        task_id: &fantastic_kernel::TaskId,
        kernel: &Arc<Kernel>,
    ) -> Result<(), BundleError> {
        chat::on_cancel(agent_id, task_id, kernel).await
    }
}
