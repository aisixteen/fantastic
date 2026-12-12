//! The fields a `web_rest` agent's record carries, beside the ones every record has
//! (issue #642).

use schemars::JsonSchema;

/// The fields a web_rest leg's record carries: none of its own (its `can` lines
/// are what it may reach).
#[derive(Debug, JsonSchema)]
pub struct Record {}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
