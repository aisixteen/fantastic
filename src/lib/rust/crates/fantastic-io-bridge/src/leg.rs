//! THE LEG'S SIDE of the inbound verbs (`inbound_call`, `inbound_emit`, `inbound_watch`,
//! `inbound_state_subscribe`): their declarations, and what a wire leg (`web_ws`,
//! `web_rest`) does when the transport hands it an admitted frame ([`crate::inbound`]).
//!
//! IDENTITY COMES ONLY FROM DISPATCH. A transport's loop (the HTTP server, a
//! websocket's receive loop) runs outside every dispatch, so what it sends is the
//! operator's. It never sends a frame onward itself: it hands the admitted frame to
//! its LEG as one of these verbs ([`crate::inbound::hand_in`]), and the leg's handler
//! performs the onward call here — so that call is the leg's, gated as the leg (by the
//! leg's own lines).
//!
//! These verbs are gated like any other: the transport's hand-in is the operator's
//! (ungated); an agent calling them needs the grant on the leg like any verb.

use fantastic_kernel::{AgentId, Blob, Item, Kernel};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::sync::Arc;

/// One call a wire leg sends onward: where to, what, and the name of its execution.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OnwardCall {
    /// The agent the call goes to.
    #[schemars(length(min = 1))]
    pub target: String,
    /// The call: a verb frame with its own `type`.
    pub payload: Value,
    /// The name of the execution; the same name twice is one call.
    pub id: Option<String>,
    /// Paths into `payload` whose values are shown as `[secret]`.
    pub secret: Option<Vec<String>>,
}

/// Send `item` onward AS THIS LEG and return the onward call's reply: how an admitted inbound call frame becomes the leg's own call, gated as the leg.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InboundCall {
    /// The call to send onward.
    pub item: OnwardCall,
}

/// Emit `payload` on `target` AS THIS LEG (gated as the leg, verb `emit`): how an admitted inbound emit frame becomes the leg's own emit.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InboundEmit {
    /// The agent whose inbox gets the event.
    #[schemars(length(min = 1))]
    pub target: String,
    /// The event.
    pub payload: Map<String, Value>,
}

/// Mirror `src`'s traffic into `reader` AS THIS LEG (gated as the leg, verb `watch`). Returns {watching: src} or the refusal.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InboundWatch {
    /// The agent to watch.
    #[schemars(length(min = 1))]
    pub src: String,
    /// The registered inbox that receives its traffic.
    #[schemars(length(min = 1))]
    pub reader: String,
}

/// May THIS LEG watch the state stream of `node`'s subtree (gated as the leg, verb `watch` on `node`)? Returns {subscribed: true} or the refusal; the transport then wires the tap, cut to what the leg covers.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InboundStateSubscribe {
    /// The agent whose subtree's state is watched.
    #[schemars(length(min = 1))]
    pub node: String,
}

/// Send the item onward as the leg (#795): the leg's call DEFERS its settle and
/// the onward call goes out through [`Kernel::call`]; the onward settle — a
/// message to the leg — settles it, the raw body at its slot of the reply (an
/// onward call answering a chunk) and the onward reply's own secret paths (a
/// credential store's `get` fields), which the leg's settle row hides too. Nothing
/// waits. `None`: deferred; `Some`: the answer now (a dispatch that cannot defer).
pub async fn call(
    a: InboundCall,
    body: Option<Blob>,
    kernel: &Arc<Kernel>,
) -> Option<(Value, Option<Blob>)> {
    let item = a.item;
    let mut inner = item.payload;
    // The body rode at `item.payload.<slot>`; onward it sits at `<slot>` of the
    // item's own payload, the slot named again where the frame named it.
    let onward_body = body
        .and_then(|b| b.under("item"))
        .and_then(|b| b.under("payload"));
    if let Some(b) = &onward_body {
        let _ = b.place(&mut inner, Value::Null);
    }
    let mut onward = Item::new(AgentId::from(item.target.as_str()), inner);
    if let Some(id) = item.id {
        onward = onward.with_id(id);
    }
    if let Some(marks) = item.secret {
        onward = onward.with_secret(marks);
    }
    if let Some(b) = onward_body {
        onward = onward.with_binary(b.path, b.bytes);
    }
    let d = match kernel.defer() {
        Ok(d) => d,
        Err(refused) => return Some((refused, None)),
    };
    let k = Arc::clone(kernel);
    let ack = kernel
        .call(onward, move |out| async move {
            k.settle_deferred(d.pid(), as_reply(out));
        })
        .await;
    if ack.status != fantastic_kernel::Status::Accepted {
        // refused at launch: that refusal is the leg's answer
        kernel.settle_deferred(d.pid(), as_reply(ack));
    }
    None
}

/// The onward outcome as the leg's own reply: its result, body and secret marks,
/// settled as a handler's reply settles (`errored` when refusal-shaped).
fn as_reply(out: fantastic_kernel::Outcome) -> fantastic_kernel::Outcome {
    let status = if fantastic_kernel::is_refused(&out.result) {
        fantastic_kernel::Status::Errored
    } else {
        fantastic_kernel::Status::Completed
    };
    let marks = out.secret.clone();
    fantastic_kernel::Outcome::new(out.pid, status, out.result)
        .with_body(out.body)
        .with_secret(marks)
}

/// Emit the payload on the target as the leg.
pub async fn emit(a: InboundEmit, body: Option<Blob>, kernel: &Arc<Kernel>) -> Value {
    let mut inner = Value::Object(a.payload);
    let item = match body.and_then(|b| b.under("payload")) {
        Some(b) => {
            let _ = b.place(&mut inner, Value::Null);
            fantastic_kernel::inbox::InboxItem::binary(inner, b)
        }
        None => fantastic_kernel::inbox::InboxItem::text(inner),
    };
    kernel
        .emit_item(&AgentId::from(a.target.as_str()), item)
        .await;
    Value::Null
}

/// Mirror `src`'s traffic into `reader` as the leg.
pub async fn watch(a: InboundWatch, kernel: &Arc<Kernel>) -> Value {
    match kernel
        .watch(
            &AgentId::from(a.src.as_str()),
            AgentId::from(a.reader.as_str()),
        )
        .await
    {
        Some(denial) => denial,
        None => json!({"watching": a.src}),
    }
}

/// May the leg watch the state stream of the node's subtree?
pub fn state_subscribe(a: InboundStateSubscribe, leg: &AgentId, kernel: &Arc<Kernel>) -> Value {
    match kernel.authorize_state_watch(leg, &AgentId::from(a.node.as_str())) {
        Some(denial) => denial,
        None => json!({"subscribed": true}),
    }
}
