//! The fields an MCP leg's record carries, beside the ones every record has (issue #642).

use schemars::JsonSchema;
use serde::Deserialize;

/// An MCP leg's own record fields.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Record {
    /// The file bridge the leg reads and writes the client's MCP config through; absent, the config is left alone.
    #[schemars(length(min = 1))]
    pub file_bridge_id: Option<String>,
    /// The config's path on that bridge (e.g. `.mcp.json`); required when `file_bridge_id` is set.
    #[schemars(length(min = 1))]
    pub mcp_config_file: Option<String>,
    /// The credential store this agent's key flows use (an agent id, `kern/keys`).
    #[schemars(length(min = 1))]
    pub credential_store_id: Option<String>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
