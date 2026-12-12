//! The sidebar's record: the order of its parts.

use schemars::JsonSchema;
use serde::Deserialize;

/// The sidebar's own record fields.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Record {
    /// The ids of its children, left to right: the order the page and the TUI draw them in.
    /// A child it does not name is not drawn.
    #[serde(default)]
    pub parts: Option<Vec<String>>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
