//! The verbs a py_agent declares (issue #642). `boot`, `shutdown` and `result` (the
//! program's answer, #935) are the ones every py_agent answers; the program's own verbs are its dynamic verbs, read from
//! the agent's record (its renderer calls them too).
//! `reflect` is declared once, in the kernel.

use schemars::JsonSchema;
use serde::Deserialize;

/// Start the instance's program (the kernel sends it when the instance is created); idempotent while the program runs.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boot {}

/// Stop the instance's program and answer every call still in flight with the reason; the kernel's stop sends it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Shutdown {
    /// Why the program stops; it is said to the calls in flight.
    #[serde(default = "stopped")]
    #[schemars(length(min = 1))]
    pub reason: String,
}

fn stopped() -> String {
    crate::TEXTS.text("stopped_default").to_string()
}

/// The program's answer to the call `rid`; the program sends it, as the exec agent that runs it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    /// The call's `rid`.
    #[schemars(length(min = 1))]
    pub rid: String,
    /// The answer.
    #[serde(default)]
    pub result: serde_json::Value,
}

fantastic_kernel::verbs! {
    texts: crate::SCHEMA_TEXTS;
    dynamic;
    "boot" => Boot,
    "shutdown" => Shutdown,
    "result" => Answer,
}
