//! MAIL — the verdict on what the program a job runs declared.
//!
//! The running program declares verbs of its own (`declare_verbs`, sent over its
//! control fd to its own agent; the list is kept by [`fantastic_exec::mail`]). The
//! agent's entry then checks a call of one of them by the schema the program
//! declared — the same engine as every other verb — and the relay's inbox drain
//! delivers to the program only mail the same entry accepts. There is no other mail:
//! a verb nobody declared is refused by name with the list the agent answers.

use fantastic_exec::{jobs, mail};
use fantastic_kernel::{AgentId, Kernel, Parse};
use serde_json::{json, Value};

use crate::verbs;

/// The verbs the agent already answers: a program cannot redeclare one.
const RESERVED: [&[fantastic_kernel::Verb]; 2] =
    [verbs::VERBS, fantastic_kernel::declared::common::VERBS];

/// `declare_verbs`: replace the program's declared verbs. Only a running program
/// declares; a verb the agent already answers cannot be redeclared.
pub(crate) fn declare_reply(kernel: &Kernel, owner: &AgentId, a: &verbs::DeclareVerbs) -> Value {
    if !jobs::has_running_job(kernel, owner) {
        return fantastic_kernel::refusal::refusal(
            fantastic_kernel::refusal::NOT_FOUND,
            "exec_bridge: declare_verbs needs a running job — the verbs are its program's",
        );
    }
    let list = serde_json::to_value(&a.verbs).unwrap_or_default();
    match mail::declare(kernel, owner, &list, &RESERVED) {
        Ok(()) => json!({"declared": a.verbs.iter().map(|v| v.name.as_str()).collect::<Vec<_>>()}),
        Err(refused) => refused,
    }
}

/// Whether the entry takes a queued payload for `owner`'s agent as mail: a call of a
/// verb the program declared, checked — not a verb the agent answers itself,
/// telemetry, or a call the entry refuses.
pub fn is_mail(kernel: &Kernel, owner: &AgentId, payload: &Value) -> bool {
    matches!(
        <verbs::Call as Parse>::parse(owner.as_str(), payload, &mail::declared(kernel, owner)),
        Ok(verbs::Call::Dynamic(_))
    )
}

/// A test's stand-in for the program: declare mail verbs of `owner` (each takes any
/// arguments an object can carry).
#[cfg(test)]
pub(crate) fn declare_for_test(kernel: &Kernel, owner: &AgentId, names: &[&str]) {
    let list: Vec<Value> = names
        .iter()
        .map(|n| json!({"name": n, "inputSchema": {"type": "object"}}))
        .collect();
    declare_for_test_result(kernel, owner, &Value::Array(list)).expect("declared");
}

/// The registry's own verdict on a declaration, with no job to host the program.
#[cfg(test)]
pub(crate) fn declare_for_test_result(
    kernel: &Kernel,
    owner: &AgentId,
    list: &Value,
) -> Result<(), Value> {
    mail::declare(kernel, owner, list, &RESERVED)
}
