//! MAIL — the verbs the program a job runs declared for its agent.
//!
//! The running program declares verbs of its own (`declare_verbs`, sent over its
//! control fd to its own agent). The agent's bundle checks a call of one of them by
//! the schema the program declared, and the relay's inbox drain delivers to the
//! program only mail the bundle accepts. This module keeps the declared lists.

use fantastic_kernel::{AgentId, DynRegistry, DynVerb, Kernel, Verb};
use serde_json::Value;

/// The declared verbs of every agent's running program on this kernel: one list per
/// agent, replaced by each declaration and dropped when the program ends.
fn registry(kernel: &Kernel) -> std::sync::Arc<DynRegistry> {
    kernel.extension::<DynRegistry>("exec.mail")
}

/// The verbs `owner`'s program declared (empty before it declared any).
pub fn declared(kernel: &Kernel, owner: &AgentId) -> Vec<DynVerb> {
    registry(kernel).of(owner.as_str())
}

/// The program's end: its verbs go with it.
pub fn forget(kernel: &Kernel, owner: &AgentId) {
    registry(kernel).forget(owner.as_str());
}

/// Replace `owner`'s declared verbs with `list`; `reserved` are the verbs the agent
/// already answers, which a program cannot redeclare. `Err` is the refusal.
pub fn declare(
    kernel: &Kernel,
    owner: &AgentId,
    list: &Value,
    reserved: &[&[Verb]],
) -> Result<(), Value> {
    registry(kernel).declare(owner.as_str(), list, reserved)
}
