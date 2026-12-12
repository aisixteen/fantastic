//! The fields `user`'s record carries, beside the ones every record has (issue #642).

use schemars::JsonSchema;
use serde::Deserialize;

use fantastic_kernel::inquiry::Held;

/// `user`'s own record fields.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Record {
    /// The questions held for the person, open until answered (written by `user`).
    pub open_inquiries: Option<Vec<Held>>,
    /// The credential store this agent's key flows use (an agent id, `kern/keys`).
    #[schemars(length(min = 1))]
    pub credential_store_id: Option<String>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
