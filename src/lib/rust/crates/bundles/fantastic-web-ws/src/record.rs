//! The fields a `web_ws` agent's record carries, beside the ones every record has
//! (issue #642).

use fantastic_kernel::inquiry::Held;
use schemars::JsonSchema;
use serde::Deserialize;

/// The fields a web_ws leg's record carries.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct Record {
    /// A literal mount path such as `/page_ws/ws` (starts with `/`, no `{` or `}`): the leg then mounts only that path; absent, the host's catch-all.
    #[schemars(length(min = 1), regex(pattern = r"^/[^{}]*$"))]
    pub route: Option<String>,
    /// The questions held for the person on this leg, open until answered (written by the leg).
    pub open_inquiries: Option<Vec<Held>>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
