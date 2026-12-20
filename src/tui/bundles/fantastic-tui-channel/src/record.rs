//! The TUI channel's record: no fields of its own. What it reaches is its `can` lines.

use schemars::JsonSchema;
use serde::Deserialize;

/// The TUI channel's own record fields: none.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Record {}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
