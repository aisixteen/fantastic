//! The view group's record: one field beside the ones every record has.

use schemars::JsonSchema;
use serde::Deserialize;

use crate::layout::Node;

/// A view group's own record field.
#[derive(Debug, Deserialize, JsonSchema)]
#[allow(dead_code)]
pub struct Record {
    /// The tree of the agents it shows: `leaf {id}`, `tabs {active, items}` or `split {dir, sizes, items}`.
    pub layout: Option<Node>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
