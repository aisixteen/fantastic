//! MAIL — the verbs the program a job runs declared for its agent.
//!
//! The running program declares verbs of its own (`declare_verbs`, sent over its
//! control fd to its own agent). The agent's bundle checks a call of one of them by
//! the schema the program declared, and the relay's inbox drain delivers to the
//! program only mail the bundle accepts. This module keeps the declared lists.

use std::sync::LazyLock;

use fantastic_kernel::{AgentId, DynRegistry, DynVerb, Verb};
use serde_json::Value;

/// The declared verbs of every agent's running program: one list per agent, replaced
/// by each declaration and dropped when the program ends. It is process-wide because
/// a bundle's `dynamic_verbs` is asked with no kernel in hand.
static REGISTRY: LazyLock<DynRegistry> = LazyLock::new(DynRegistry::new);

/// The verbs `owner`'s program declared (empty before it declared any).
pub fn declared(owner: &AgentId) -> Vec<DynVerb> {
    REGISTRY.of(owner.as_str())
}

/// The program's end: its verbs go with it.
pub fn forget(owner: &AgentId) {
    REGISTRY.forget(owner.as_str());
}

/// Replace `owner`'s declared verbs with `list`; `reserved` are the verbs the agent
/// already answers, which a program cannot redeclare. `Err` is the refusal.
pub fn declare(owner: &AgentId, list: &Value, reserved: &[&[Verb]]) -> Result<(), Value> {
    REGISTRY.declare(owner.as_str(), list, reserved)
}
