//! The sidebar's record: no fields of its own. Its parts are its children, by position
//! (#920): it names none of them.

use schemars::JsonSchema;
use serde::Deserialize;

/// The sidebar's own record fields: none.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Record {}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
