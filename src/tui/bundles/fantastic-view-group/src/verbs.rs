//! The verbs the view group declares: `dock` and `undock`, the two ways to change who is in it,
//! and the `web_call` its page view makes. `reflect` is declared once, in the kernel.

use schemars::JsonSchema;
use serde::Deserialize;

use crate::layout::Zone;

/// Dock agent `id` onto `target`, one of the group's members: the centre is a tab beside it, an edge a split on that side. An agent already among the target's tabs is only shown. The agent keeps its place in the agent tree. Answers {layout, alone}; `alone` is true when fewer than two members are left: the group is then no group, and the canvas deletes it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Dock {
    /// The agent to dock.
    #[schemars(length(min = 1))]
    pub id: String,
    /// The member it is dropped on.
    #[schemars(length(min = 1))]
    pub target: String,
    /// Where on the target: center, left, right, top or bottom.
    pub zone: Zone,
}

/// Take agent `id` out of the group; its own cell is drawn again. Answers {layout, alone}; `alone` is true when fewer than two members are left: the group is then no group, and the canvas deletes it.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Undock {
    /// The member to take out.
    #[schemars(length(min = 1))]
    pub id: String,
}

/// The web side: its page view's `agent.call(payload)`.
pub use fantastic_kernel::declared::web::WebCall;

fantastic_kernel::verbs! {
    texts: crate::SCHEMA_TEXTS;
    "dock" => Dock,
    "undock" => Undock,
    "web_call" => WebCall,
}
