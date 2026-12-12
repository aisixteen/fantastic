//! The kernel list's record: no field of its own beside the ones every record has.

use schemars::JsonSchema;
use serde::Deserialize;

/// The kernel list's own record fields: none.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Record {}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
