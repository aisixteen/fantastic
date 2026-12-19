//! The fields the canvas's host node (`canvas.tools`) record carries, beside the ones
//! every record has (issue #642).

use schemars::JsonSchema;
use serde::Deserialize;

/// The canvas node's own record fields.
#[derive(Debug, Deserialize, JsonSchema)]
#[allow(dead_code)]
pub struct Record {
    /// `true` marks the main canvas, listed first.
    pub main: Option<bool>,
    /// The credential store this agent's key flows use (an agent id, `kern/keys`).
    #[schemars(length(min = 1))]
    pub credential_store_id: Option<String>,
    /// The memory store its chats, kept dialogs and document live in (an agent id), named on
    /// each chat it makes.
    #[schemars(length(min = 1))]
    pub memory_store_id: Option<String>,
    /// The file view the system block of its chats is read through (an agent id), named
    /// on each chat it makes that names none of its own.
    #[schemars(length(min = 1))]
    pub file_bridge_id: Option<String>,
    /// The system block's file in that view, named with it.
    #[schemars(length(min = 1))]
    pub system_prompt_file: Option<String>,
    /// The agent whose renderer is the page's left column beside it (an agent id, #920).
    #[schemars(length(min = 1))]
    pub sidebar_id: Option<String>,
    /// The agent that finds the coding agents on the person's login PATH (an agent id): the
    /// page's '+' popup runs its one line when it first opens.
    #[schemars(length(min = 1))]
    pub programs_id: Option<String>,
    /// The project's file bridge a dropped file's view sits on (an agent id).
    #[schemars(length(min = 1))]
    pub files_id: Option<String>,
    /// The skin agent the page that opens it shows (an agent id, `skin.tools`).
    #[schemars(length(min = 1))]
    pub skin_id: Option<String>,
    /// The background agent the page that opens it draws (an agent id, `background.tools`).
    #[schemars(length(min = 1))]
    pub background_id: Option<String>,
    /// The web host that serves its page (an agent id, `web.tools`): its URL is that host's,
    /// the canvas page it holds and `?canvas=<id>` (#1271).
    #[schemars(length(min = 1))]
    pub web_id: Option<String>,
}

fantastic_kernel::record!(texts: crate::SCHEMA_TEXTS; Record);
