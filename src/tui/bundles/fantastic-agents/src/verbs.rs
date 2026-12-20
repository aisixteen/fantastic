//! The verbs the agent list declares (issue #642): `boot`, which the kernel sends when it
//! creates or loads the agent, its renderer's reads (`tree`, `chats`, `inquiries`, `list`,
//! `watch_path`, `unwatch_path`), each sent on as the agent list, and the `reflect` every
//! agent answers.

use schemars::JsonSchema;
use serde::Deserialize;

/// The kernel starts the agent list: from here on it follows the kernel (agents created, deleted and updated, each chat's call phase, the chats' open questions to the person, the project's files added and removed) and publishes each change on its own inbox. Idempotent. Answers {following: true}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Boot {}

/// The agent tree: the kernel's `reflect {detail: full}`, read as the agent list.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Tree {}

/// The AI chats' ids: the kernel's `reflect` of the `ai_chat.tools` agents, read as the agent list.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Chats {}

/// The questions the AI chats asked the person and hold open, oldest first: {inquiries:[{re, asker, text, kind, options, request_id, ts}]}.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Inquiries {}

/// A folder of the project: `list` on the agent `files_id` names, read as the agent list.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct List {
    /// The folder, in the files agent's own paths.
    pub path: String,
}

/// Watch a folder of the project: `watch_path` on the agent `files_id` names, as the agent list.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WatchPath {
    /// The folder, in the files agent's own paths.
    pub path: String,
}

/// Stop watching a folder of the project: `unwatch_path` on the agent `files_id` names, as the agent list.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UnwatchPath {
    /// The folder, in the files agent's own paths.
    pub path: String,
}

fantastic_kernel::verbs! {
    texts: crate::SCHEMA_TEXTS;
    "boot" => Boot,
    "tree" => Tree,
    "chats" => Chats,
    "inquiries" => Inquiries,
    "list" => List,
    "watch_path" => WatchPath,
    "unwatch_path" => UnwatchPath,
}
