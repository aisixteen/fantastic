//! THE KERNEL LIST FOLLOWS THE KERNEL, as the agent: from its `boot` on it taps the kernel's
//! state stream and publishes `tree_changed {}` on ITS OWN inbox when a kernel connected to this
//! one came or went (a leg's `peer_connected` / `socket_closed`, a bridge's `bridge_up` /
//! `bridge_down`). Its views read the list again on it ([`super::kernels`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use fantastic_kernel::{AgentId, Kernel, SubscriberToken};
use serde_json::{json, Value};

/// The event the kernel list publishes on its own inbox (the agent list's name for a change of
/// what it lists: one word for the views of both).
pub const TREE_CHANGED: &str = crate::kern::agents::follow::TREE_CHANGED;

/// The events of other agents that say a connected kernel came or went.
pub const KERNEL_EMITS: [&str; 4] = ["peer_connected", "socket_closed", "bridge_up", "bridge_down"];

/// Whether one published kernel event is a kernel that came or went.
#[must_use]
pub fn is_change(ev: &Value) -> bool {
    ev.get("agent_id").and_then(Value::as_str).is_some()
        && ev.get("kind").and_then(Value::as_str) == Some("emit")
        && ev
            .pointer("/payload/type")
            .and_then(Value::as_str)
            .is_some_and(|t| KERNEL_EMITS.contains(&t))
}

/// Each kernel list's tap on this kernel.
#[derive(Default)]
pub struct Follow {
    taps: Mutex<HashMap<String, SubscriberToken>>,
}

fn follow(kernel: &Kernel) -> Arc<Follow> {
    kernel.extension::<Follow>("kernels.follow")
}

/// Start following the kernel for kernel list `me`; a second call is a no-op.
pub fn start(kernel: &Arc<Kernel>, me: &AgentId) {
    let f = follow(kernel);
    let mut taps = f.taps.lock().expect("taps poisoned");
    if taps.contains_key(me.as_str()) {
        return;
    }
    let token = kernel.publish_changes(me.clone(), |ev| is_change(ev).then_some(()), |_, ()| {
        Some(json!({"type": TREE_CHANGED}))
    });
    taps.insert(me.as_str().to_string(), token);
}

/// Stop following (the kernel list is deleted, or the kernel stops).
pub fn stop(kernel: &Arc<Kernel>, me: &AgentId) {
    if let Some(token) = follow(kernel).taps.lock().expect("taps poisoned").remove(me.as_str()) {
        kernel.remove_state_subscriber(token);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emit(at: &str, payload: Value) -> Value {
        json!({"agent_id": at, "kind": "emit", "backlog": 0, "sender": null, "summary": "", "payload": payload})
    }

    #[test]
    fn a_kernel_that_came_or_went_is_a_change_and_nothing_else_is() {
        for ty in KERNEL_EMITS {
            assert!(is_change(&emit("web", json!({"type": ty, "guid": "g"}))), "{ty}");
        }
        assert!(!is_change(&json!({"agent_id": "c1", "kind": "added", "parent_id": "k"})), "an agent: the agent list's");
        assert!(!is_change(&emit("c1", json!({"type": "status", "source": "c1", "phase": "thinking"}))));
        assert!(!is_change(&json!({"agent_id": "web", "kind": "send", "payload": {"type": "peer_connected"}})), "a copy of a call");
        assert!(!is_change(&emit("kernels", json!({"type": TREE_CHANGED}))), "its own publication");
    }
}
