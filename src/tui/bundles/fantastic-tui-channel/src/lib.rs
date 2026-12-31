//! THE TUI CHANNEL (`tui_channel.tools`, #1260): the terminal UI's counterpart of the page's
//! socket leg, and nothing of the web. Each UI composes its views and speaks through a
//! channel; the page's is its websocket leg, the TUI's is this agent, in the same process.
//!
//! WHAT THE PERSON DOES goes through it: the TUI hands each act in as one `inbound_call`
//! (the hand-in is the operator's, from outside every dispatch), and this agent's handler
//! sends the call onward AS ITSELF. So the onward call is gated by this agent's own `can`
//! lines, and a message it carries reaches a chat under the kernel's `[from <channel> · re N]`
//! line: an answer with `re` closes the chat's open question, as a page's does. Nothing
//! sends "as" it; identity comes only from its dispatch.
//!
//! EVERYTHING ASYNC (#795): the hand-in DEFERS its settle and the onward call goes out with
//! a continuation; the onward settle, a message, settles the hand-in with the onward reply.
//! Nothing waits.
//!
//! The TUI finds it by its bundle; no root field names it.

#![deny(missing_docs)]

pub mod record;
pub mod verbs;

use std::sync::Arc;

use async_trait::async_trait;
use fantastic_kernel::bundle::{BundleError, Handler, Reply};
use fantastic_kernel::{AgentId, Item, Kernel, Outcome, Status};
use serde_json::{json, Map, Value};

/// The `handler_module` this bundle answers to.
pub const HANDLER_MODULE: &str = "tui_channel.tools";

/// The verb an act is handed in with.
pub const HAND_IN: &str = "inbound_call";

/// What the bundle is for: its one short man text.
const MAN: &str = include_str!("res/man.txt");

/// The agent's renderer (an ES module, `export const mount`): the rights it holds, by agent (#1468).
const RENDERER: &str = include_str!("tui_renderer.js");

/// The hand-in payload of one act: `payload` to `target`, sent onward by the channel.
#[must_use]
pub fn hand_in(target: &str, payload: Value) -> Value {
    json!({"type": HAND_IN, "item": {"target": target, "payload": payload}})
}

/// Send the item onward as this channel: the hand-in defers, the onward settle settles it.
/// `Some`: the answer now (a dispatch that cannot defer); `None`: deferred.
async fn onward(a: verbs::InboundCall, kernel: &Arc<Kernel>) -> Option<Value> {
    let item = Item::new(AgentId::from(a.item.target.as_str()), a.item.payload);
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return Some(refused),
    };
    let k = Arc::clone(kernel);
    let ack = kernel
        .call(item, move |out| async move {
            k.settle_deferred(d.pid(), as_reply(out));
        })
        .await;
    if ack.status != Status::Accepted {
        // refused at launch: that refusal is the channel's answer
        kernel.settle_deferred(d.pid(), as_reply(ack));
    }
    None
}

/// The onward outcome as the channel's own reply: its result and secret marks, settled as a
/// handler's reply settles (`errored` when refusal-shaped).
fn as_reply(out: Outcome) -> Outcome {
    let status = if fantastic_kernel::is_refused(&out.result) {
        Status::Errored
    } else {
        Status::Completed
    };
    let marks = out.secret.clone();
    Outcome::new(out.pid, status, out.result)
        .with_body(out.body)
        .with_secret(marks)
}

/// The bundle.
pub struct TuiChannelBundle;

#[async_trait]
impl Handler for TuiChannelBundle {
    type Call = verbs::Call;

    fn name(&self) -> &str {
        HANDLER_MODULE
    }

    fn man(&self) -> &'static str {
        MAN
    }

    fn verbs(&self) -> &'static [fantastic_kernel::Verb] {
        verbs::VERBS
    }

    fn record(&self) -> &'static fantastic_kernel::RecordDecl {
        &record::RECORD
    }

    /// The channel's rights drawn (`tui_renderer.js`).
    fn renderer(&self, _record: &Map<String, Value>) -> Option<String> {
        Some(RENDERER.to_string())
    }

    async fn handle(
        &self,
        agent_id: &AgentId,
        call: Self::Call,
        kernel: &Arc<Kernel>,
    ) -> Result<Reply, BundleError> {
        match call {
            verbs::Call::InboundCall(a) => Ok(Some(
                // deferred: the onward settle settles the hand-in
                onward(a, kernel).await.unwrap_or(Value::Null),
            )),
            verbs::Call::Reflect(_) => Ok(Some(json!({
                "id": agent_id.as_str(),
                "handler_module": HANDLER_MODULE,
                "sentence": MAN,
            }))),
        }
    }
}

/// The descriptions of this crate's verb and record schemas, by key (#760).
pub(crate) static SCHEMA_TEXTS: fantastic_kernel::texts::Texts =
    fantastic_kernel::texts::Texts::new(include_str!("res/schema.txt"));

#[cfg(test)]
mod tests;
