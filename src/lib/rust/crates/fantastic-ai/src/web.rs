//! THE CHAT'S WEB SIDE: what its renderer (`chat_renderer.js`, `ctx.agent.call(payload)` in
//! the page) calls is one of the chat's own verbs. One of them reaches past the chat:
//! `inquiries`, the questions this chat asked the person, which [`PERSON`] holds. The chat
//! sends it on AS ITSELF, under its own lines, and it lists only its own (`asker` is always
//! this chat). The person's answer is never the chat's: the page sends `answer_inquiry`
//! to [`PERSON`] as its own leg (#918).

use std::sync::Arc;

use fantastic_kernel::{AgentId, Item, Kernel};
use serde_json::{json, Value};

/// The agent that holds the questions asked of the person.
pub const PERSON: &str = "user";

/// `inquiries`: this chat's own open questions, asked of [`PERSON`] as the chat. Sent on
/// (#795): the forward's settle answers this call; nothing waits, and the reply here is
/// `Null` (deferred).
pub(crate) async fn inquiries(agent_id: &AgentId, kernel: &Arc<Kernel>) -> Value {
    let payload = json!({"type": "inquiries", "asker": agent_id.as_str()});
    let settle = crate::steps::deferred(kernel);
    crate::steps::call(
        kernel,
        Item::new(AgentId::from(PERSON), payload),
        settle,
        |settle, out| async move {
            settle.reply(out.result);
        },
    )
    .await;
    Value::Null
}
