//! The verbs the agent list declares (issue #642): `boot`, which the kernel sends when it
//! creates or loads the agent, `web_call`, the one way in from its renderer, and the `reflect`
//! every agent answers.

use schemars::JsonSchema;
use serde::Deserialize;

pub use fantastic_kernel::declared::web::WebCall;

/// The kernel starts the agent list: from here on it follows the kernel (agents created, deleted and updated, each chat's call phase, the person's open questions, the project's files added and removed) and publishes each change on its own inbox. Idempotent. Answers {following: true}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boot {}

fantastic_kernel::verbs! {
    texts: crate::SCHEMA_TEXTS;
    "boot" => Boot,
    "web_call" => WebCall,
}
