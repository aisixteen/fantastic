//! The background agent's record: the stock background it draws, by name.

use schemars::JsonSchema;
use serde::Deserialize;

/// The background agent's own record field.
#[derive(Debug, Deserialize, JsonSchema)]
#[allow(dead_code)]
pub struct Record {
    /// The stock background drawn, by name (`<scene>-<colour set>`); absent, isoline-ember.
    pub background: Option<String>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
