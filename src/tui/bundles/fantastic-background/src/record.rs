//! The background agent's record: the stock background it draws, by name.

use schemars::JsonSchema;
use serde::Deserialize;

/// The background agent's own record field.
#[derive(Debug, Deserialize, JsonSchema)]
#[allow(dead_code)]
pub struct Record {
    /// The background drawn, by name (a stock scene in a colour set, `<scene>-<colour set>`, a plain shader or an image); absent, the first of the list.
    pub background: Option<String>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
