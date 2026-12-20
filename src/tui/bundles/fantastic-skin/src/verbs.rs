//! The verbs the skin agent declares: `boot`, which the kernel sends when it creates or loads
//! the agent. `reflect` is declared once, in the kernel.

use schemars::JsonSchema;
use serde::Deserialize;

/// The kernel starts the skin agent: from here on it publishes agent_updated on its own inbox each time its record's `skin` changes. Idempotent. Answers {following: true}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boot {}

fantastic_kernel::verbs! {
    texts: crate::SCHEMA_TEXTS;
    "boot" => Boot,
}
