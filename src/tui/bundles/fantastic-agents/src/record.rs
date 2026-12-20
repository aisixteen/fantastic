//! The agent list's record: the agent it reads, named (issue #642, #920).

use schemars::JsonSchema;
use serde::Deserialize;

/// The agent list's own record fields.
#[derive(Debug, Deserialize, JsonSchema)]
#[allow(dead_code)]
pub struct Record {
    /// The files agent whose folder the tree shows and watches (an agent id).
    #[schemars(length(min = 1))]
    pub files_id: Option<String>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
