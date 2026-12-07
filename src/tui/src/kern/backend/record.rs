//! The fields the canvas's host node (`canvas.tools`) record carries, beside the ones
//! every record has (issue #642).

use schemars::JsonSchema;
use serde::Deserialize;

/// The canvas node's own record fields.
#[derive(Debug, Deserialize, JsonSchema)]
#[allow(dead_code)]
pub struct Record {
    /// `true` marks the main canvas, listed first.
    pub main: Option<bool>,
    /// The credential store this agent's key flows use (an agent id, `kern/keys`).
    #[schemars(length(min = 1))]
    pub credential_store_id: Option<String>,
}

fantastic_kernel::record!(Record);
