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
    /// The memory store its chats, kept dialogs and document live in (an agent id), named on
    /// each chat it makes.
    #[schemars(length(min = 1))]
    pub memory_store_id: Option<String>,
    /// The file view the system block of its chats is read through (an agent id), named
    /// on each chat it makes that names none of its own.
    #[schemars(length(min = 1))]
    pub file_bridge_id: Option<String>,
    /// The system block's file in that view, named with it.
    #[schemars(length(min = 1))]
    pub system_prompt_file: Option<String>,
    /// The person its chats ask their questions of (an agent id): their line on it.
    #[schemars(length(min = 1))]
    pub person_id: Option<String>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
