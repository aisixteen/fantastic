//! The skin agent's record: the stock skin it shows, by name.

use schemars::JsonSchema;
use serde::Deserialize;

/// The skin agent's own record field.
#[derive(Debug, Deserialize, JsonSchema)]
#[allow(dead_code)]
pub struct Record {
    /// The stock skin shown, by name; absent, the stock skin of the page's backdrop.
    pub skin: Option<String>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
