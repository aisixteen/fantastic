//! The verbs the kernel list declares: `boot`, which the kernel sends when it creates or loads
//! the agent, and the `reflect` every agent answers, which returns the list and its html view.

use schemars::JsonSchema;
use serde::Deserialize;

/// The kernel starts the kernel list: from here on it follows the kernels connected to this one (a leg's peer_connected / socket_closed, a bridge's bridge_up / bridge_down) and publishes each change on its own inbox. Idempotent. Answers {following: true}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boot {}

fantastic_kernel::verbs! {
    texts: crate::SCHEMA_TEXTS;
    "boot" => Boot,
}
